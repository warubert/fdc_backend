use super::{
    Notification, NotificationEventType, NotificationResource,
    application::{NotificationRepository, NotificationRepositoryError},
};
use crate::identity::{TenantId, UserId, infrastructure::tenant_member_ids_on_connection};
use async_trait::async_trait;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone)]
pub struct PgNotificationRepository {
    pool: PgPool,
}

impl PgNotificationRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum NotificationEventWriteError {
    #[error("notification event persistence failed")]
    Storage,
    #[error("notification event key conflicts with a different event")]
    IdempotencyConflict,
}

pub(crate) async fn record_event_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    event_key: &str,
    event_type: NotificationEventType,
    resource: NotificationResource,
    title: &str,
    body: &str,
) -> Result<(), NotificationEventWriteError> {
    let inserted = sqlx::query(
        "INSERT INTO admin_notification_events \
         (tenant_id, event_key, event_type, resource_type, resource_id, title, body) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT (tenant_id, event_key) DO NOTHING RETURNING id",
    )
    .bind(tenant_id.0)
    .bind(event_key)
    .bind(event_type.key())
    .bind(resource.kind())
    .bind(resource.id())
    .bind(title)
    .bind(body)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|_| NotificationEventWriteError::Storage)?;

    let event_id: Uuid = if let Some(row) = inserted {
        row.get("id")
    } else {
        let row = sqlx::query(
            "SELECT id, event_type, resource_type, resource_id, title, body \
             FROM admin_notification_events WHERE tenant_id = $1 AND event_key = $2 \
             FOR UPDATE",
        )
        .bind(tenant_id.0)
        .bind(event_key)
        .fetch_optional(&mut *connection)
        .await
        .map_err(|_| NotificationEventWriteError::Storage)?
        .ok_or(NotificationEventWriteError::Storage)?;
        let matches = row.get::<String, _>("event_type") == event_type.key()
            && row.get::<String, _>("resource_type") == resource.kind()
            && row.get::<Uuid, _>("resource_id") == resource.id()
            && row.get::<String, _>("title") == title
            && row.get::<String, _>("body") == body;
        if !matches {
            return Err(NotificationEventWriteError::IdempotencyConflict);
        }
        row.get("id")
    };

    let recipient_ids = tenant_member_ids_on_connection(connection, tenant_id)
        .await
        .map_err(|_| NotificationEventWriteError::Storage)?
        .into_iter()
        .map(|user_id| user_id.0)
        .collect::<Vec<_>>();
    sqlx::query(
        "INSERT INTO admin_notifications (tenant_id, event_id, recipient_user_id) \
         SELECT $1, $2, recipient_id FROM UNNEST($3::uuid[]) AS recipients(recipient_id) \
         ON CONFLICT (tenant_id, event_id, recipient_user_id) DO NOTHING",
    )
    .bind(tenant_id.0)
    .bind(event_id)
    .bind(recipient_ids)
    .execute(&mut *connection)
    .await
    .map_err(|_| NotificationEventWriteError::Storage)?;
    Ok(())
}

#[async_trait]
impl NotificationRepository for PgNotificationRepository {
    async fn list(
        &self,
        tenant_id: TenantId,
        recipient_user_id: UserId,
        unread: Option<bool>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Notification>, NotificationRepositoryError> {
        let rows = sqlx::query(
            "SELECT n.id, e.event_type, e.resource_type, e.resource_id, e.title, e.body, \
             CASE WHEN n.read_at IS NULL THEN NULL ELSE \
                 to_char(n.read_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
             END AS read_at, \
             to_char(n.created_at AT TIME ZONE 'UTC', \
                 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at \
             FROM admin_notifications n \
             JOIN admin_notification_events e \
               ON e.tenant_id = n.tenant_id AND e.id = n.event_id \
             WHERE n.tenant_id = $1 AND n.recipient_user_id = $2 \
               AND ($3::boolean IS NULL OR (n.read_at IS NULL) = $3) \
             ORDER BY n.created_at DESC, n.id DESC LIMIT $4 OFFSET $5",
        )
        .bind(tenant_id.0)
        .bind(recipient_user_id.0)
        .bind(unread)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(|_| NotificationRepositoryError::Storage)?;
        rows.into_iter().map(parse_notification_row).collect()
    }

    async fn mark_read(
        &self,
        tenant_id: TenantId,
        recipient_user_id: UserId,
        notification_id: Uuid,
    ) -> Result<Notification, NotificationRepositoryError> {
        let row = sqlx::query(
            "UPDATE admin_notifications SET read_at = COALESCE(read_at, now()) \
             WHERE tenant_id = $1 AND recipient_user_id = $2 AND id = $3 \
             RETURNING id",
        )
        .bind(tenant_id.0)
        .bind(recipient_user_id.0)
        .bind(notification_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| NotificationRepositoryError::Storage)?
        .ok_or(NotificationRepositoryError::NotFound)?;
        let id: Uuid = row.get("id");
        let row = sqlx::query(
            "SELECT n.id, e.event_type, e.resource_type, e.resource_id, e.title, e.body, \
             CASE WHEN n.read_at IS NULL THEN NULL ELSE \
                 to_char(n.read_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
             END AS read_at, \
             to_char(n.created_at AT TIME ZONE 'UTC', \
                 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at \
             FROM admin_notifications n \
             JOIN admin_notification_events e \
               ON e.tenant_id = n.tenant_id AND e.id = n.event_id \
             WHERE n.tenant_id = $1 AND n.recipient_user_id = $2 AND n.id = $3",
        )
        .bind(tenant_id.0)
        .bind(recipient_user_id.0)
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .map_err(|_| NotificationRepositoryError::Storage)?;
        parse_notification_row(row)
    }
}

fn parse_notification_row(row: PgRow) -> Result<Notification, NotificationRepositoryError> {
    let event_type = match row.get::<String, _>("event_type").as_str() {
        "inventory.low_stock" => NotificationEventType::LowStock,
        "procurement.receipt_recorded" => NotificationEventType::PurchaseReceiptRecorded,
        "sales.order_placed" => NotificationEventType::OrderPlaced,
        "sales.order_cancelled" => NotificationEventType::OrderCancelled,
        _ => return Err(NotificationRepositoryError::Storage),
    };
    let resource_id: Uuid = row.get("resource_id");
    let resource = match row.get::<String, _>("resource_type").as_str() {
        "variant" => NotificationResource::Variant(resource_id),
        "material" => NotificationResource::Material(resource_id),
        "purchase_receipt" => NotificationResource::PurchaseReceipt(resource_id),
        "order" => NotificationResource::Order(resource_id),
        _ => return Err(NotificationRepositoryError::Storage),
    };
    Ok(Notification {
        id: row.get("id"),
        event_type,
        resource,
        title: row.get("title"),
        body: row.get("body"),
        read_at: row.get("read_at"),
        created_at: row.get("created_at"),
    })
}
