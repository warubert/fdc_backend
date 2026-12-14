use super::{
    Coupon, CouponDiscount, CouponStatus,
    application::{PromotionsRepository, PromotionsRepositoryError},
};
use crate::identity::{TenantId, UserId, application::AuthenticatedSession};
use async_trait::async_trait;
use rust_decimal::Decimal;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use uuid::Uuid;

#[derive(Clone)]
pub struct PgPromotionsRepository {
    pool: PgPool,
}

impl PgPromotionsRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn map_database_error(error: sqlx::Error) -> PromotionsRepositoryError {
    if error
        .as_database_error()
        .and_then(|database_error| database_error.code())
        .as_deref()
        == Some("23505")
    {
        PromotionsRepositoryError::Conflict
    } else {
        PromotionsRepositoryError::Storage
    }
}

async fn insert_coupon_audit(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor_user_id: UserId,
    action: &str,
    coupon_id: Uuid,
) -> Result<(), PromotionsRepositoryError> {
    sqlx::query(
        "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
         VALUES ($1, $2, $3, 'coupon', $4)",
    )
    .bind(tenant_id.0)
    .bind(actor_user_id.0)
    .bind(action)
    .bind(coupon_id)
    .execute(&mut *connection)
    .await
    .map_err(map_database_error)?;
    Ok(())
}

#[async_trait]
impl PromotionsRepository for PgPromotionsRepository {
    async fn list_coupons(
        &self,
        tenant_id: TenantId,
        status: Option<CouponStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Coupon>, PromotionsRepositoryError> {
        let rows = sqlx::query(
            "SELECT id, tenant_id, code, discount_type, discount_value, \
             extract(epoch FROM starts_at)::bigint AS starts_at, \
             extract(epoch FROM expires_at)::bigint AS expires_at, \
             usage_limit, per_customer_limit, priority, status \
             FROM promotions_coupons \
             WHERE tenant_id = $1 AND ($2::text IS NULL OR status = $2) \
             ORDER BY priority DESC, created_at DESC, id \
             LIMIT $3 OFFSET $4",
        )
        .bind(tenant_id.0)
        .bind(status.map(CouponStatus::key))
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_database_error)?;
        rows.into_iter().map(parse_coupon_row).collect()
    }

    async fn get_coupon(
        &self,
        tenant_id: TenantId,
        coupon_id: Uuid,
    ) -> Result<Coupon, PromotionsRepositoryError> {
        let row = sqlx::query(
            "SELECT id, tenant_id, code, discount_type, discount_value, \
             extract(epoch FROM starts_at)::bigint AS starts_at, \
             extract(epoch FROM expires_at)::bigint AS expires_at, \
             usage_limit, per_customer_limit, priority, status \
             FROM promotions_coupons WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(coupon_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_database_error)?
        .ok_or(PromotionsRepositoryError::NotFound)?;
        parse_coupon_row(row)
    }

    async fn create_coupon(
        &self,
        actor: &AuthenticatedSession,
        coupon: Coupon,
    ) -> Result<(), PromotionsRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        insert_coupon(&mut transaction, actor.user_id, &coupon).await?;
        insert_coupon_audit(
            &mut transaction,
            coupon.tenant_id(),
            actor.user_id,
            "promotions.coupon.created",
            coupon.id(),
        )
        .await?;
        transaction.commit().await.map_err(map_database_error)
    }

    async fn update_coupon(
        &self,
        actor: &AuthenticatedSession,
        coupon: Coupon,
    ) -> Result<(), PromotionsRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let updated = sqlx::query(
            "UPDATE promotions_coupons SET code = $3, discount_type = $4, \
             discount_value = $5, starts_at = CASE WHEN $6::bigint IS NULL THEN NULL \
                 ELSE TIMESTAMPTZ 'epoch' + $6 * INTERVAL '1 second' END, \
             expires_at = CASE WHEN $7::bigint IS NULL THEN NULL \
                 ELSE TIMESTAMPTZ 'epoch' + $7 * INTERVAL '1 second' END, \
             usage_limit = $8, per_customer_limit = $9, priority = $10, status = $11, \
             updated_at = now() \
             WHERE tenant_id = $1 AND id = $2 AND status <> 'archived'",
        )
        .bind(coupon.tenant_id().0)
        .bind(coupon.id())
        .bind(coupon.code())
        .bind(coupon.discount().kind())
        .bind(coupon.discount().value())
        .bind(coupon.starts_at())
        .bind(coupon.expires_at())
        .bind(
            coupon
                .usage_limit()
                .map(i32::try_from)
                .transpose()
                .map_err(|_| PromotionsRepositoryError::Storage)?,
        )
        .bind(
            coupon
                .per_customer_limit()
                .map(i32::try_from)
                .transpose()
                .map_err(|_| PromotionsRepositoryError::Storage)?,
        )
        .bind(coupon.priority())
        .bind(coupon.status().key())
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        if updated.rows_affected() != 1 {
            return Err(PromotionsRepositoryError::NotFound);
        }
        insert_coupon_audit(
            &mut transaction,
            coupon.tenant_id(),
            actor.user_id,
            "promotions.coupon.updated",
            coupon.id(),
        )
        .await?;
        transaction.commit().await.map_err(map_database_error)
    }

    async fn archive_coupon(
        &self,
        actor: &AuthenticatedSession,
        tenant_id: TenantId,
        coupon_id: Uuid,
    ) -> Result<Coupon, PromotionsRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let current = sqlx::query(
            "SELECT id, tenant_id, code, discount_type, discount_value, \
             extract(epoch FROM starts_at)::bigint AS starts_at, \
             extract(epoch FROM expires_at)::bigint AS expires_at, \
             usage_limit, per_customer_limit, priority, status \
             FROM promotions_coupons WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
        )
        .bind(tenant_id.0)
        .bind(coupon_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_database_error)?
        .ok_or(PromotionsRepositoryError::NotFound)?;
        let current = parse_coupon_row(current)?;
        if current.status() != CouponStatus::Archived {
            sqlx::query(
                "UPDATE promotions_coupons SET status = 'archived', updated_at = now() \
                 WHERE tenant_id = $1 AND id = $2",
            )
            .bind(tenant_id.0)
            .bind(coupon_id)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
            insert_coupon_audit(
                &mut transaction,
                tenant_id,
                actor.user_id,
                "promotions.coupon.archived",
                coupon_id,
            )
            .await?;
        }
        transaction.commit().await.map_err(map_database_error)?;
        Coupon::new(
            current.id(),
            current.tenant_id(),
            current.code(),
            current.discount(),
            current.starts_at(),
            current.expires_at(),
            current.usage_limit(),
            current.per_customer_limit(),
            current.priority(),
            CouponStatus::Archived,
        )
        .map_err(|_| PromotionsRepositoryError::Storage)
    }
}

async fn insert_coupon(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    actor_user_id: UserId,
    coupon: &Coupon,
) -> Result<(), PromotionsRepositoryError> {
    sqlx::query(
        "INSERT INTO promotions_coupons \
         (id, tenant_id, code, discount_type, discount_value, starts_at, expires_at, \
          usage_limit, per_customer_limit, priority, status, created_by_user_id) \
         VALUES ($1, $2, $3, $4, $5, \
             CASE WHEN $6::bigint IS NULL THEN NULL \
                 ELSE TIMESTAMPTZ 'epoch' + $6 * INTERVAL '1 second' END, \
             CASE WHEN $7::bigint IS NULL THEN NULL \
                 ELSE TIMESTAMPTZ 'epoch' + $7 * INTERVAL '1 second' END, \
             $8, $9, $10, $11, $12)",
    )
    .bind(coupon.id())
    .bind(coupon.tenant_id().0)
    .bind(coupon.code())
    .bind(coupon.discount().kind())
    .bind(coupon.discount().value())
    .bind(coupon.starts_at())
    .bind(coupon.expires_at())
    .bind(
        coupon
            .usage_limit()
            .map(i32::try_from)
            .transpose()
            .map_err(|_| PromotionsRepositoryError::Storage)?,
    )
    .bind(
        coupon
            .per_customer_limit()
            .map(i32::try_from)
            .transpose()
            .map_err(|_| PromotionsRepositoryError::Storage)?,
    )
    .bind(coupon.priority())
    .bind(coupon.status().key())
    .bind(actor_user_id.0)
    .execute(&mut **transaction)
    .await
    .map_err(map_database_error)?;
    Ok(())
}

fn parse_coupon_row(row: PgRow) -> Result<Coupon, PromotionsRepositoryError> {
    let discount_value: Decimal = row.get("discount_value");
    let discount = match row.get::<String, _>("discount_type").as_str() {
        "percentage" => CouponDiscount::percentage(discount_value),
        "fixed_brl" => CouponDiscount::fixed_brl(discount_value),
        _ => return Err(PromotionsRepositoryError::Storage),
    }
    .map_err(|_| PromotionsRepositoryError::Storage)?;
    let status = match row.get::<String, _>("status").as_str() {
        "draft" => CouponStatus::Draft,
        "active" => CouponStatus::Active,
        "inactive" => CouponStatus::Inactive,
        "archived" => CouponStatus::Archived,
        _ => return Err(PromotionsRepositoryError::Storage),
    };
    Coupon::new(
        row.get("id"),
        TenantId(row.get("tenant_id")),
        row.get::<String, _>("code").as_str(),
        discount,
        row.get("starts_at"),
        row.get("expires_at"),
        row.get::<Option<i32>, _>("usage_limit")
            .map(u32::try_from)
            .transpose()
            .map_err(|_| PromotionsRepositoryError::Storage)?,
        row.get::<Option<i32>, _>("per_customer_limit")
            .map(u32::try_from)
            .transpose()
            .map_err(|_| PromotionsRepositoryError::Storage)?,
        row.get("priority"),
        status,
    )
    .map_err(|_| PromotionsRepositoryError::Storage)
}
