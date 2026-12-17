//! Persistência da execução da ordem (Ciclo 21, research R6/R10): início, pausas e retomadas da
//! ordem e transições das operações. Toda mutação trava a ordem (`FOR UPDATE`), aplica a regra
//! do domínio e grava a auditoria na mesma transação; repetições não gravam nada.

use super::{domain, locked_order, map_database_error, record_audit, reload, stamp, to_i32, utc};
use crate::{
    identity::{TenantId, UserId, infrastructure::record_audit_event_on_connection},
    production::{
        ExecutionReason, OperationTransition, ProductionOperationId, ProductionOrderId,
        TransitionOutcome,
        application::{OrderPauseRecord, ProductionOrderRecord, ProductionRepositoryError},
    },
};
use sqlx::{PgConnection, PgPool, Row};
use uuid::Uuid;

const ACTION_STARTED: &str = "production.order.started";
const ACTION_PAUSED: &str = "production.order.paused";
const ACTION_RESUMED: &str = "production.order.resumed";
const OPERATION_ENTITY_TYPE: &str = "production_operation";

/// Pausas da ordem em ordem cronológica.
pub(super) async fn order_pauses(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: ProductionOrderId,
) -> Result<Vec<OrderPauseRecord>, ProductionRepositoryError> {
    let rows = sqlx::query(concat!(
        "SELECT paused_by_user_id, ",
        utc!("paused_at"),
        ", reason, resumed_by_user_id, ",
        utc!("resumed_at"),
        " FROM production_order_pauses WHERE tenant_id = $1 AND order_id = $2 \
         ORDER BY paused_at, id",
    ))
    .bind(tenant_id.0)
    .bind(order_id.0)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?;
    rows.iter()
        .map(|row| {
            let reason: String = row
                .try_get("reason")
                .map_err(|_| ProductionRepositoryError::Storage)?;
            Ok(OrderPauseRecord {
                paused: stamp(row, "paused_by_user_id", "paused_at")?
                    .ok_or(ProductionRepositoryError::Storage)?,
                reason: ExecutionReason::new(&reason)
                    .map_err(|_| ProductionRepositoryError::Storage)?,
                resumed: stamp(row, "resumed_by_user_id", "resumed_at")?,
            })
        })
        .collect()
}

/// Grava estado, revisão e (no início) a autoria do início da ordem.
async fn update_order_status(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    record: &ProductionOrderRecord,
    started_by: Option<UserId>,
) -> Result<(), ProductionRepositoryError> {
    sqlx::query(
        "UPDATE production_orders SET status = $3, revision = $4, \
         started_by_user_id = COALESCE($5, started_by_user_id), \
         started_at = CASE WHEN $5::uuid IS NULL THEN started_at ELSE clock_timestamp() END, \
         updated_at = clock_timestamp() WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.0)
    .bind(record.order.id.0)
    .bind(record.order.status.key())
    .bind(to_i32(record.order.revision)?)
    .bind(started_by.map(|user| user.0))
    .execute(&mut *connection)
    .await
    .map_err(map_database_error)?;
    Ok(())
}

pub(super) async fn start_order(
    pool: &PgPool,
    tenant_id: TenantId,
    order_id: ProductionOrderId,
    actor_user_id: UserId,
) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
    let mut transaction = pool.begin().await.map_err(map_database_error)?;
    let mut record = locked_order(&mut transaction, tenant_id, order_id).await?;
    if record.order.start().map_err(domain)? == TransitionOutcome::AlreadyInState {
        transaction.commit().await.map_err(map_database_error)?;
        return Ok(record);
    }
    update_order_status(&mut transaction, tenant_id, &record, Some(actor_user_id)).await?;
    record_audit(
        &mut transaction,
        tenant_id,
        actor_user_id,
        ACTION_STARTED,
        order_id,
    )
    .await?;
    let record = reload(&mut transaction, tenant_id, order_id).await?;
    transaction.commit().await.map_err(map_database_error)?;
    Ok(record)
}

pub(super) async fn pause_order(
    pool: &PgPool,
    tenant_id: TenantId,
    order_id: ProductionOrderId,
    reason: &ExecutionReason,
    actor_user_id: UserId,
) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
    let mut transaction = pool.begin().await.map_err(map_database_error)?;
    let mut record = locked_order(&mut transaction, tenant_id, order_id).await?;
    if record.order.pause().map_err(domain)? == TransitionOutcome::AlreadyInState {
        transaction.commit().await.map_err(map_database_error)?;
        return Ok(record);
    }
    update_order_status(&mut transaction, tenant_id, &record, None).await?;
    sqlx::query(
        "INSERT INTO production_order_pauses (id, tenant_id, order_id, paused_by_user_id, reason) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id.0)
    .bind(order_id.0)
    .bind(actor_user_id.0)
    .bind(reason.as_str())
    .execute(&mut *transaction)
    .await
    .map_err(map_database_error)?;
    record_audit(
        &mut transaction,
        tenant_id,
        actor_user_id,
        ACTION_PAUSED,
        order_id,
    )
    .await?;
    let record = reload(&mut transaction, tenant_id, order_id).await?;
    transaction.commit().await.map_err(map_database_error)?;
    Ok(record)
}

pub(super) async fn resume_order(
    pool: &PgPool,
    tenant_id: TenantId,
    order_id: ProductionOrderId,
    actor_user_id: UserId,
) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
    let mut transaction = pool.begin().await.map_err(map_database_error)?;
    let mut record = locked_order(&mut transaction, tenant_id, order_id).await?;
    if record.order.resume().map_err(domain)? == TransitionOutcome::AlreadyInState {
        transaction.commit().await.map_err(map_database_error)?;
        return Ok(record);
    }
    update_order_status(&mut transaction, tenant_id, &record, None).await?;
    sqlx::query(
        "UPDATE production_order_pauses SET resumed_by_user_id = $3, \
         resumed_at = clock_timestamp() \
         WHERE tenant_id = $1 AND order_id = $2 AND resumed_at IS NULL",
    )
    .bind(tenant_id.0)
    .bind(order_id.0)
    .bind(actor_user_id.0)
    .execute(&mut *transaction)
    .await
    .map_err(map_database_error)?;
    record_audit(
        &mut transaction,
        tenant_id,
        actor_user_id,
        ACTION_RESUMED,
        order_id,
    )
    .await?;
    let record = reload(&mut transaction, tenant_id, order_id).await?;
    transaction.commit().await.map_err(map_database_error)?;
    Ok(record)
}

pub(super) async fn change_operation_status(
    pool: &PgPool,
    tenant_id: TenantId,
    order_id: ProductionOrderId,
    operation_id: ProductionOperationId,
    transition: OperationTransition,
    actor_user_id: UserId,
) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
    let mut transaction = pool.begin().await.map_err(map_database_error)?;
    let mut record = locked_order(&mut transaction, tenant_id, order_id).await?;
    let index = record
        .operation_ids
        .iter()
        .position(|id| *id == operation_id)
        .ok_or(ProductionRepositoryError::NotFound)?;
    if record
        .order
        .transition_operation(index, transition)
        .map_err(domain)?
        == TransitionOutcome::AlreadyInState
    {
        transaction.commit().await.map_err(map_database_error)?;
        return Ok(record);
    }
    let completed = transition == OperationTransition::Complete;
    sqlx::query(
        "UPDATE production_order_operations SET status = $4, \
         started_by_user_id = COALESCE(started_by_user_id, $5), \
         started_at = COALESCE(started_at, clock_timestamp()), \
         completed_by_user_id = CASE WHEN $6 THEN $5 ELSE completed_by_user_id END, \
         completed_at = CASE WHEN $6 THEN clock_timestamp() ELSE completed_at END, \
         status_changed_by_user_id = $5, status_changed_at = clock_timestamp() \
         WHERE tenant_id = $1 AND order_id = $2 AND id = $3",
    )
    .bind(tenant_id.0)
    .bind(order_id.0)
    .bind(operation_id.0)
    .bind(transition.target().key())
    .bind(actor_user_id.0)
    .bind(completed)
    .execute(&mut *transaction)
    .await
    .map_err(map_database_error)?;
    let action = format!("production.operation.{}", transition.action_key());
    record_audit_event_on_connection(
        &mut transaction,
        tenant_id,
        actor_user_id,
        &action,
        OPERATION_ENTITY_TYPE,
        operation_id.0,
    )
    .await
    .map_err(map_database_error)?;
    let record = reload(&mut transaction, tenant_id, order_id).await?;
    transaction.commit().await.map_err(map_database_error)?;
    Ok(record)
}
