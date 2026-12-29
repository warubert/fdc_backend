//! Persistência da expedição e do rastreio (ADR-035). Só tabelas `shipping_*`; o histórico só
//! recebe acréscimos.

use crate::{
    identity::{TenantId, UserId},
    sales::{
        admin::{ShipmentEventView, ShipmentView, ShipmentViewReader},
        checkout::OrderStorageError,
    },
    shipping::{
        shipment::{ShipmentState, ShipmentStatus, TrackingEventKind},
        shipments::{
            AppendTracking, DispatchShipment, KeyedEvent, Shipment, ShipmentError, ShipmentReader,
            TrackingEvent,
        },
    },
};
use async_trait::async_trait;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use uuid::Uuid;

fn storage(_: sqlx::Error) -> ShipmentError {
    ShipmentError::Storage
}

/// A chave é única por loja: repetida, é de outra requisição que venceu.
fn write(error: sqlx::Error) -> ShipmentError {
    let repeated = error
        .as_database_error()
        .and_then(|error| error.constraint())
        == Some("shipping_tracking_events_tenant_id_idempotency_key_key");
    if repeated {
        ShipmentError::IdempotencyConflict
    } else {
        ShipmentError::Storage
    }
}

const EVENT_COLUMNS: &str = "position, kind, description, carrier, tracking_code, actor_user_id, \
     extract(epoch FROM occurred_at)::bigint AS occurred_unix, \
     to_char(occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS occurred, \
     to_char(recorded_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS recorded";

fn parse_event(row: &PgRow) -> Result<TrackingEvent, ShipmentError> {
    Ok(TrackingEvent {
        position: u16::try_from(row.get::<i16, _>("position"))
            .map_err(|_| ShipmentError::Storage)?,
        kind: TrackingEventKind::from_key(&row.get::<String, _>("kind"))
            .ok_or(ShipmentError::Storage)?,
        occurred_at: row.get("occurred"),
        occurred_at_unix: row.get("occurred_unix"),
        recorded_at: row.get("recorded"),
        description: row.get("description"),
        carrier: row.get("carrier"),
        tracking_code: row.get("tracking_code"),
        actor_user_id: UserId(row.get("actor_user_id")),
    })
}

async fn insert_event_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    shipment_id: Uuid,
    position: u16,
    event: NewEvent<'_>,
) -> Result<(), ShipmentError> {
    let position = i16::try_from(position).map_err(|_| ShipmentError::Storage)?;
    sqlx::query(
        "INSERT INTO shipping_tracking_events \
         (tenant_id, shipment_id, position, kind, occurred_at, recorded_at, description, \
          carrier, tracking_code, actor_user_id, idempotency_key) \
         VALUES ($1, $2, $3, $4, to_timestamp($5), to_timestamp($6), $7, $8, $9, $10, $11)",
    )
    .bind(tenant_id.0)
    .bind(shipment_id)
    .bind(position)
    .bind(event.kind.key())
    .bind(event.occurred_at)
    .bind(event.recorded_at)
    .bind(event.description)
    .bind(event.carrier)
    .bind(event.tracking_code)
    .bind(event.actor.0)
    .bind(event.idempotency_key)
    .execute(connection)
    .await
    .map_err(write)?;
    Ok(())
}

struct NewEvent<'a> {
    kind: TrackingEventKind,
    occurred_at: i64,
    recorded_at: i64,
    description: Option<&'a str>,
    carrier: Option<&'a str>,
    tracking_code: Option<&'a str>,
    actor: UserId,
    idempotency_key: &'a str,
}

/// A expedição do pedido e o seu primeiro acontecimento.
pub async fn insert_shipment_on_connection(
    connection: &mut PgConnection,
    command: &DispatchShipment,
    shipped_at: i64,
) -> Result<(), ShipmentError> {
    let id = Uuid::new_v4();
    let dispatch = &command.dispatch;
    sqlx::query(
        "INSERT INTO shipping_shipments \
         (id, tenant_id, order_id, status, carrier, tracking_code, shipped_at, created_at) \
         VALUES ($1, $2, $3, 'shipped', $4, $5, to_timestamp($6), to_timestamp($7))",
    )
    .bind(id)
    .bind(command.tenant_id.0)
    .bind(command.order_id)
    .bind(dispatch.carrier())
    .bind(dispatch.tracking_code())
    .bind(shipped_at)
    .bind(command.now_unix)
    .execute(&mut *connection)
    .await
    .map_err(storage)?;
    insert_event_on_connection(
        connection,
        command.tenant_id,
        id,
        1,
        NewEvent {
            kind: TrackingEventKind::Shipped,
            occurred_at: shipped_at,
            recorded_at: command.now_unix,
            description: None,
            carrier: dispatch.carrier(),
            tracking_code: dispatch.tracking_code(),
            actor: command.actor,
            idempotency_key: &command.idempotency_key,
        },
    )
    .await
}

/// Trava a expedição, deixa o domínio decidir e acrescenta o acontecimento. Devolve a situação
/// resultante.
pub async fn append_event_on_connection(
    connection: &mut PgConnection,
    command: &AppendTracking,
) -> Result<ShipmentStatus, ShipmentError> {
    let shipment = sqlx::query(
        "SELECT id, status, carrier, tracking_code FROM shipping_shipments \
         WHERE tenant_id = $1 AND order_id = $2 FOR UPDATE",
    )
    .bind(command.tenant_id.0)
    .bind(command.order_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(storage)?
    .ok_or(ShipmentError::NotFound)?;
    let id: Uuid = shipment.get("id");
    // Lido depois do lock: enxerga o que quem o segurava gravou.
    let last = sqlx::query(
        "SELECT position, extract(epoch FROM occurred_at)::bigint AS occurred_unix \
         FROM shipping_tracking_events WHERE tenant_id = $1 AND shipment_id = $2 \
         ORDER BY position DESC LIMIT 1",
    )
    .bind(command.tenant_id.0)
    .bind(id)
    .fetch_one(&mut *connection)
    .await
    .map_err(storage)?;
    let state = ShipmentState {
        status: ShipmentStatus::from_key(&shipment.get::<String, _>("status"))
            .ok_or(ShipmentError::Storage)?,
        carrier: shipment.get("carrier"),
        tracking_code: shipment.get("tracking_code"),
        last_occurred_at: last.get("occurred_unix"),
        events: u16::try_from(last.get::<i16, _>("position"))
            .map_err(|_| ShipmentError::Storage)?,
    };
    let (next, position) = state.apply(&command.event, command.now_unix)?;
    let event = &command.event;
    insert_event_on_connection(
        &mut *connection,
        command.tenant_id,
        id,
        position,
        NewEvent {
            kind: event.kind(),
            occurred_at: event.occurred_at(),
            recorded_at: command.now_unix,
            description: event.description(),
            carrier: event.carrier(),
            tracking_code: event.tracking_code(),
            actor: command.actor,
            idempotency_key: &command.idempotency_key,
        },
    )
    .await?;
    sqlx::query(
        "UPDATE shipping_shipments SET status = $3, carrier = $4, tracking_code = $5 \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(command.tenant_id.0)
    .bind(id)
    .bind(next.status.key())
    .bind(next.carrier)
    .bind(next.tracking_code)
    .execute(connection)
    .await
    .map_err(storage)?;
    Ok(next.status)
}

#[derive(Clone)]
pub struct PgShipmentRepository {
    pool: PgPool,
}

impl PgShipmentRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ShipmentReader for PgShipmentRepository {
    async fn by_order(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
    ) -> Result<Option<Shipment>, ShipmentError> {
        // Uma leitura consistente da expedição e do histórico.
        let mut transaction = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(storage)?;
        let Some(row) = sqlx::query(
            "SELECT id, status, carrier, tracking_code, \
             to_char(shipped_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS shipped \
             FROM shipping_shipments WHERE tenant_id = $1 AND order_id = $2",
        )
        .bind(tenant_id.0)
        .bind(order_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(storage)?
        else {
            return Ok(None);
        };
        let id: Uuid = row.get("id");
        let query = format!(
            "SELECT {EVENT_COLUMNS} FROM shipping_tracking_events \
             WHERE tenant_id = $1 AND shipment_id = $2 ORDER BY position"
        );
        // Só fragmentos constantes são interpolados.
        let events = sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(tenant_id.0)
            .bind(id)
            .fetch_all(&mut *transaction)
            .await
            .map_err(storage)?
            .iter()
            .map(parse_event)
            .collect::<Result<_, _>>()?;
        transaction.commit().await.map_err(storage)?;
        Ok(Some(Shipment {
            id,
            status: ShipmentStatus::from_key(&row.get::<String, _>("status"))
                .ok_or(ShipmentError::Storage)?,
            carrier: row.get("carrier"),
            tracking_code: row.get("tracking_code"),
            shipped_at: row.get("shipped"),
            events,
        }))
    }

    async fn event_by_key(
        &self,
        tenant_id: TenantId,
        idempotency_key: &str,
    ) -> Result<Option<KeyedEvent>, ShipmentError> {
        let query = format!(
            "SELECT s.order_id, e.* FROM (SELECT shipment_id, {EVENT_COLUMNS} \
             FROM shipping_tracking_events WHERE tenant_id = $1 AND idempotency_key = $2) e \
             JOIN shipping_shipments s ON s.tenant_id = $1 AND s.id = e.shipment_id"
        );
        // Só fragmentos constantes são interpolados.
        sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(tenant_id.0)
            .bind(idempotency_key)
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)?
            .map(|row| {
                Ok(KeyedEvent {
                    order_id: row.get("order_id"),
                    event: parse_event(&row)?,
                })
            })
            .transpose()
    }
}

impl From<Shipment> for ShipmentView {
    fn from(shipment: Shipment) -> Self {
        Self {
            id: shipment.id,
            status: shipment.status.key().to_owned(),
            carrier: shipment.carrier,
            tracking_code: shipment.tracking_code,
            shipped_at: shipment.shipped_at,
            events: shipment
                .events
                .into_iter()
                .map(|event| ShipmentEventView {
                    position: event.position,
                    kind: event.kind.key().to_owned(),
                    occurred_at: event.occurred_at,
                    recorded_at: event.recorded_at,
                    description: event.description,
                    carrier: event.carrier,
                    tracking_code: event.tracking_code,
                    actor_user_id: event.actor_user_id.0,
                })
                .collect(),
        }
    }
}

/// Porta do Sales para o detalhe do pedido.
#[async_trait]
impl ShipmentViewReader for PgShipmentRepository {
    async fn shipment_of_order(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
    ) -> Result<Option<ShipmentView>, OrderStorageError> {
        self.by_order(tenant_id, order_id)
            .await
            .map(|shipment| shipment.map(Into::into))
            .map_err(|_| OrderStorageError)
    }
}
