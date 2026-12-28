use super::{
    Coupon, CouponDiscount, CouponRedemption, CouponStatus,
    application::{
        CouponRedemptionRepository, CouponUsage, CouponUsageRepository, PromotionsRepository,
        PromotionsRepositoryError, RedemptionError, ValidRedemption,
    },
};
use crate::identity::{
    TenantId, UserId, application::AuthenticatedSession,
    infrastructure::record_audit_event_on_connection,
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use std::collections::HashMap;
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
    record_audit_event_on_connection(
        connection,
        tenant_id,
        actor_user_id,
        action,
        "coupon",
        coupon_id,
    )
    .await
    .map_err(map_database_error)?;
    Ok(())
}

const COUPON_BY_CODE: &str = "SELECT id, tenant_id, code, discount_type, discount_value, \
     extract(epoch FROM starts_at)::bigint AS starts_at, \
     extract(epoch FROM expires_at)::bigint AS expires_at, \
     usage_limit, per_customer_limit, priority, status \
     FROM promotions_coupons WHERE tenant_id = $1 AND code = $2";

async fn usage_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    coupon_id: Uuid,
    customer_id: Option<Uuid>,
) -> Result<CouponUsage, PromotionsRepositoryError> {
    let row = sqlx::query(
        "SELECT count(*) AS total, count(*) FILTER (WHERE customer_id = $3) AS by_customer \
         FROM promotions_coupon_redemptions \
         WHERE tenant_id = $1 AND coupon_id = $2 AND released_at IS NULL",
    )
    .bind(tenant_id.0)
    .bind(coupon_id)
    .bind(customer_id)
    .fetch_one(connection)
    .await
    .map_err(map_database_error)?;
    let count = |name: &str| u32::try_from(row.get::<i64, _>(name)).unwrap_or(u32::MAX);
    Ok(CouponUsage {
        total: count("total"),
        by_customer: customer_id.map(|_| count("by_customer")),
    })
}

fn redemption_storage<E>(_: E) -> RedemptionError {
    RedemptionError::Storage
}

/// O resgate já registrado sob a chave, se ela foi usada com os mesmos dados.
async fn replayed_redemption(
    connection: &mut PgConnection,
    redemption: &ValidRedemption,
) -> Result<Option<CouponRedemption>, RedemptionError> {
    let Some(row) = sqlx::query(
        "SELECT id, coupon_id, coupon_code, customer_id, idempotency_key, subtotal_amount, \
         discount_amount, discount_type, discount_value, \
         extract(epoch FROM redeemed_at)::bigint AS redeemed_at \
         FROM promotions_coupon_redemptions WHERE tenant_id = $1 AND idempotency_key = $2",
    )
    .bind(redemption.tenant_id().0)
    .bind(redemption.idempotency_key())
    .fetch_optional(connection)
    .await
    .map_err(redemption_storage)?
    else {
        return Ok(None);
    };
    let original = parse_redemption_row(&row, true)?;
    let same = original.coupon_code == redemption.code()
        && original.customer_id == redemption.customer_id()
        && original.subtotal == redemption.subtotal();
    same.then_some(Some(original))
        .ok_or(RedemptionError::IdempotencyConflict)
}

fn parse_redemption_row(row: &PgRow, replayed: bool) -> Result<CouponRedemption, RedemptionError> {
    let discount = parse_discount(row).map_err(redemption_storage)?;
    Ok(CouponRedemption {
        id: row.get("id"),
        coupon_id: row.get("coupon_id"),
        coupon_code: row.get("coupon_code"),
        customer_id: row.get("customer_id"),
        idempotency_key: row.get("idempotency_key"),
        subtotal: row.get("subtotal_amount"),
        discount_amount: row.get("discount_amount"),
        discount,
        redeemed_at: row.get("redeemed_at"),
        replayed,
    })
}

/// Devolve o uso registrado sob a chave, que deixa de contar nos limites (ADR-034). `false`
/// quando não há uso a devolver. A chave continua ocupada.
pub async fn release_redemption_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    idempotency_key: &str,
    now_unix: i64,
) -> Result<bool, RedemptionError> {
    sqlx::query(
        "UPDATE promotions_coupon_redemptions SET released_at = to_timestamp($3) \
         WHERE tenant_id = $1 AND idempotency_key = $2 AND released_at IS NULL",
    )
    .bind(tenant_id.0)
    .bind(idempotency_key)
    .bind(now_unix)
    .execute(connection)
    .await
    .map(|result| result.rows_affected() > 0)
    .map_err(redemption_storage)
}

/// Resgate dentro da transação do chamador (o checkout do Ciclo 7): o lock na linha do cupom
/// serializa os usos dele até o commit. Exige isolamento `READ COMMITTED`.
pub async fn redeem_on_connection(
    connection: &mut PgConnection,
    redemption: &ValidRedemption,
) -> Result<CouponRedemption, RedemptionError> {
    if let Some(original) = replayed_redemption(connection, redemption).await? {
        return Ok(original);
    }
    let coupon = sqlx::query(sqlx::AssertSqlSafe(format!("{COUPON_BY_CODE} FOR UPDATE")))
        .bind(redemption.tenant_id().0)
        .bind(redemption.code())
        .fetch_optional(&mut *connection)
        .await
        .map_err(redemption_storage)?;
    // Quem esperou o lock pode encontrar a própria chave já registrada pela repetição vencedora.
    if let Some(original) = replayed_redemption(connection, redemption).await? {
        return Ok(original);
    }
    let coupon = coupon
        .map(parse_coupon_row)
        .transpose()
        .map_err(redemption_storage)?
        .ok_or(RedemptionError::NotApplicable)?;
    let usage = usage_on_connection(
        connection,
        redemption.tenant_id(),
        coupon.id(),
        redemption.customer_id(),
    )
    .await
    .map_err(redemption_storage)?;
    if let Err(reason) = coupon.applicability(redemption.now_unix(), usage.total, usage.by_customer)
    {
        tracing::info!(reason = ?reason, "coupon redemption refused");
        return Err(RedemptionError::NotApplicable);
    }
    // A mesma chave em cupons diferentes não passa pelo mesmo lock: a unique decide.
    let inserted = sqlx::query(
        "INSERT INTO promotions_coupon_redemptions \
         (id, tenant_id, coupon_id, coupon_code, customer_id, idempotency_key, subtotal_amount, \
          discount_amount, discount_type, discount_value) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
         ON CONFLICT (tenant_id, idempotency_key) DO NOTHING \
         RETURNING id, coupon_id, coupon_code, customer_id, idempotency_key, subtotal_amount, \
         discount_amount, discount_type, discount_value, \
         extract(epoch FROM redeemed_at)::bigint AS redeemed_at",
    )
    .bind(Uuid::new_v4())
    .bind(redemption.tenant_id().0)
    .bind(coupon.id())
    .bind(coupon.code())
    .bind(redemption.customer_id())
    .bind(redemption.idempotency_key())
    .bind(redemption.subtotal())
    .bind(coupon.discount().amount_for(redemption.subtotal()))
    .bind(coupon.discount().kind())
    .bind(coupon.discount().value())
    .fetch_optional(&mut *connection)
    .await
    .map_err(redemption_storage)?;
    match inserted {
        Some(row) => parse_redemption_row(&row, false),
        None => replayed_redemption(connection, redemption)
            .await?
            .ok_or(RedemptionError::Storage),
    }
}

#[async_trait]
impl CouponRedemptionRepository for PgPromotionsRepository {
    async fn redeem(
        &self,
        redemption: &ValidRedemption,
    ) -> Result<CouponRedemption, RedemptionError> {
        let mut transaction = self.pool.begin().await.map_err(redemption_storage)?;
        let result = redeem_on_connection(&mut transaction, redemption).await?;
        transaction.commit().await.map_err(redemption_storage)?;
        Ok(result)
    }
}

#[async_trait]
impl CouponUsageRepository for PgPromotionsRepository {
    async fn coupon_by_code(
        &self,
        tenant_id: TenantId,
        code: &str,
    ) -> Result<Option<Coupon>, PromotionsRepositoryError> {
        sqlx::query(COUPON_BY_CODE)
            .bind(tenant_id.0)
            .bind(code)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_database_error)?
            .map(parse_coupon_row)
            .transpose()
    }

    async fn coupon_usage(
        &self,
        tenant_id: TenantId,
        coupon_id: Uuid,
        customer_id: Option<Uuid>,
    ) -> Result<CouponUsage, PromotionsRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        usage_on_connection(&mut connection, tenant_id, coupon_id, customer_id).await
    }
}

#[async_trait]
impl PromotionsRepository for PgPromotionsRepository {
    async fn redemption_counts(
        &self,
        tenant_id: TenantId,
        coupon_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, u64>, PromotionsRepositoryError> {
        let counts: Vec<(Uuid, i64)> = sqlx::query_as(
            "SELECT coupon_id, count(*) FROM promotions_coupon_redemptions \
             WHERE tenant_id = $1 AND coupon_id = ANY($2) AND released_at IS NULL \
             GROUP BY coupon_id",
        )
        .bind(tenant_id.0)
        .bind(coupon_ids)
        .fetch_all(&self.pool)
        .await
        .map_err(map_database_error)?;
        Ok(counts
            .into_iter()
            .map(|(id, count)| (id, u64::try_from(count).unwrap_or_default()))
            .collect())
    }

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

fn parse_discount(row: &PgRow) -> Result<CouponDiscount, PromotionsRepositoryError> {
    let discount_value: Decimal = row.get("discount_value");
    match row.get::<String, _>("discount_type").as_str() {
        "percentage" => CouponDiscount::percentage(discount_value),
        "fixed_brl" => CouponDiscount::fixed_brl(discount_value),
        _ => return Err(PromotionsRepositoryError::Storage),
    }
    .map_err(|_| PromotionsRepositoryError::Storage)
}

fn parse_coupon_row(row: PgRow) -> Result<Coupon, PromotionsRepositoryError> {
    let discount = parse_discount(&row)?;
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
