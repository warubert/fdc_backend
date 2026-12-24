//! Persistência da conclusão da ordem (Ciclo 22, research R7/R8): entregas de peças boas com a
//! entrada de acabado pela porta do Inventory, estorno de entrega, conclusão declarada e
//! automática. Sequência de locks de cada gravação: advisory lock da chave → replay → ordem
//! `FOR UPDATE` → soma das entregas (consulta própria, depois do lock) → regras do domínio →
//! porta do Inventory → entrega e auditoria. Production só guarda o `movement_id` devolvido;
//! nunca escreve nem lê tabelas de estoque ou de custo.

use super::{
    domain, locked_order, map_database_error, read_snapshot, record_audit, reload, stamp, to_i32,
    utc,
};
use crate::catalog::{VariantId, infrastructure::variant_references_on_connection};
use crate::{
    costing::{
        CivilDate, ItemKind, StandardCostId,
        actual::{
            ConsumptionFact, LaborFact, LossFact, MachineFact, OrderCostFacts, OrderStage,
            RateSnapshot,
        },
        infrastructure::{
            freeze_actual_cost_on_connection, standard_cost_unit_total_on_connection,
        },
    },
    identity::{TenantId, UserId, infrastructure::record_audit_event_on_connection},
    inventory::{
        infrastructure::{
            ProductionOutputStockError, record_production_output_on_connection,
            reverse_production_output_on_connection,
        },
        reservation::ReservationOrigin,
        reservation_infrastructure::release_reservations_on_connection,
    },
    materials::MaterialId,
    production::{
        ClosingNote, CompletionReason, ExecutionReason, OutputProgress, OutputQuantity,
        ProductionError, ProductionOrderId, TransitionOutcome,
        application::{
            ConflictKind, EntryHeader, EntryPage, EntryReversal, NewOutputReversal,
            NewProductionOutput, OutputPage, OutputReportPage, OutputReportRow,
            ProductionOrderRecord, ProductionOutputRecord, ProductionRepositoryError,
        },
    },
    resources::{EmployeeId, MachineId, ReportPeriod, WorkCenterId},
};
use rust_decimal::Decimal;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use uuid::Uuid;

const OUTPUT_ENTITY_TYPE: &str = "production_output";
const ACTION_OUTPUT_RECORDED: &str = "production.output.recorded";
const ACTION_OUTPUT_REVERSED: &str = "production.output.reversed";
const ACTION_COMPLETED: &str = "production.order.completed";
const ACTION_CLOSED: &str = "production.order.closed";
/// Motivo da liberação das reservas quando o encerramento não traz nota.
const DEFAULT_RELEASE_REASON: &str = "production order closed";

const OUTPUT_COLUMNS: &str = concat!(
    "id, order_id, variant_id, quantity, movement_id, return_movement_id, recorded_by_user_id, ",
    utc!("recorded_at"),
    ", reversed_by_user_id, ",
    utc!("reversed_at"),
    ", reversal_reason, reversal_idempotency_key"
);

fn corrupt<T>(_: T) -> ProductionRepositoryError {
    ProductionRepositoryError::Storage
}

async fn lock_scope(
    connection: &mut PgConnection,
    scope: String,
) -> Result<(), ProductionRepositoryError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(scope)
        .execute(&mut *connection)
        .await
        .map_err(map_database_error)?;
    Ok(())
}

fn parse_output(row: &PgRow) -> Result<ProductionOutputRecord, ProductionRepositoryError> {
    let reversal = match (
        stamp(row, "reversed_by_user_id", "reversed_at")?,
        row.try_get::<Option<String>, _>("reversal_reason")
            .map_err(corrupt)?,
        row.try_get::<Option<Uuid>, _>("reversal_idempotency_key")
            .map_err(corrupt)?,
    ) {
        (Some(reversed), Some(reason), Some(idempotency_key)) => Some(EntryReversal {
            reversed,
            reason: ExecutionReason::new(&reason).map_err(corrupt)?,
            idempotency_key,
        }),
        (None, None, None) => None,
        _ => return Err(ProductionRepositoryError::Storage),
    };
    let quantity: i32 = row.try_get("quantity").map_err(corrupt)?;
    Ok(ProductionOutputRecord {
        header: EntryHeader {
            id: row.try_get("id").map_err(corrupt)?,
            order_id: ProductionOrderId(row.try_get("order_id").map_err(corrupt)?),
            recorded: stamp(row, "recorded_by_user_id", "recorded_at")?
                .ok_or(ProductionRepositoryError::Storage)?,
            reversal,
        },
        variant_id: VariantId(row.try_get("variant_id").map_err(corrupt)?),
        quantity: u32::try_from(quantity)
            .map_err(corrupt)
            .and_then(|quantity| OutputQuantity::new(quantity).map_err(corrupt))?,
        movement_id: row.try_get("movement_id").map_err(corrupt)?,
        return_movement_id: row.try_get("return_movement_id").map_err(corrupt)?,
    })
}

async fn fetch_output(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    filter: &str,
    value: Uuid,
) -> Result<Option<ProductionOutputRecord>, ProductionRepositoryError> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {OUTPUT_COLUMNS} FROM production_outputs WHERE tenant_id = $1 AND {filter}"
    )))
    .bind(tenant_id.0)
    .bind(value)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    .as_ref()
    .map(parse_output)
    .transpose()
}

/// Soma das entregas não estornadas da ordem, numa consulta própria feita depois do lock da
/// ordem (em `READ COMMITTED`, um novo snapshot vê as entregas confirmadas por quem tinha o
/// lock antes).
async fn delivered_quantity(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: ProductionOrderId,
) -> Result<u32, ProductionRepositoryError> {
    let delivered: i64 = sqlx::query_scalar(
        "SELECT COALESCE(sum(quantity), 0)::int8 FROM production_outputs \
         WHERE tenant_id = $1 AND order_id = $2 AND reversed_at IS NULL",
    )
    .bind(tenant_id.0)
    .bind(order_id.0)
    .fetch_one(&mut *connection)
    .await
    .map_err(map_database_error)?;
    u32::try_from(delivered).map_err(corrupt)
}

fn stock_error(error: ProductionOutputStockError) -> ProductionRepositoryError {
    match error {
        ProductionOutputStockError::Insufficient => {
            ProductionRepositoryError::Conflict(ConflictKind::InsufficientStock)
        }
        ProductionOutputStockError::NotFound | ProductionOutputStockError::Storage => {
            ProductionRepositoryError::Storage
        }
    }
}

async fn audit_output(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor_user_id: UserId,
    action: &str,
    output_id: Uuid,
) -> Result<(), ProductionRepositoryError> {
    record_audit_event_on_connection(
        connection,
        tenant_id,
        actor_user_id,
        action,
        OUTPUT_ENTITY_TYPE,
        output_id,
    )
    .await
    .map_err(map_database_error)
}

/// Grava a conclusão (`in_progress → completed`) já aplicada pelo domínio em `record`.
async fn store_completion(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    record: &ProductionOrderRecord,
    good_quantity: u32,
    reason: Option<&CompletionReason>,
    actor_user_id: UserId,
) -> Result<(), ProductionRepositoryError> {
    sqlx::query(
        "UPDATE production_orders SET status = $3, revision = $4, completed_by_user_id = $5, \
         completed_at = clock_timestamp(), good_quantity = $6, completion_reason = $7, \
         updated_at = clock_timestamp() WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.0)
    .bind(record.order.id.0)
    .bind(record.order.status.key())
    .bind(to_i32(record.order.revision)?)
    .bind(actor_user_id.0)
    .bind(to_i32(good_quantity)?)
    .bind(reason.map(CompletionReason::as_str))
    .execute(&mut *connection)
    .await
    .map_err(map_database_error)?;
    record_audit(
        connection,
        tenant_id,
        actor_user_id,
        ACTION_COMPLETED,
        record.order.id,
    )
    .await
}

pub(super) async fn record_output(
    pool: &PgPool,
    tenant_id: TenantId,
    request: &NewProductionOutput,
    actor_user_id: UserId,
) -> Result<ProductionOutputRecord, ProductionRepositoryError> {
    let mut transaction = pool.begin().await.map_err(map_database_error)?;
    lock_scope(
        &mut transaction,
        format!(
            "{}:production:output:{}",
            tenant_id.0, request.idempotency_key
        ),
    )
    .await?;
    if let Some(existing) = fetch_output(
        &mut transaction,
        tenant_id,
        "idempotency_key = $2",
        request.idempotency_key,
    )
    .await?
    {
        transaction.commit().await.map_err(map_database_error)?;
        return if request.matches(&existing) {
            Ok(existing)
        } else {
            Err(ProductionRepositoryError::Conflict(
                ConflictKind::IdempotencyKeyReused,
            ))
        };
    }
    let mut record = locked_order(&mut transaction, tenant_id, request.order_id).await?;
    let delivered = delivered_quantity(&mut transaction, tenant_id, request.order_id).await?;
    let progress = record
        .order
        .record_output(delivered, request.quantity)
        .map_err(domain)?;
    let standard = record
        .order
        .standard_cost_id
        .ok_or(ProductionRepositoryError::Storage)?;
    let unit_cost = standard_cost_unit_total_on_connection(
        &mut transaction,
        tenant_id,
        StandardCostId(standard.0),
    )
    .await
    .map_err(map_database_error)?
    .ok_or(ProductionRepositoryError::Storage)?;
    let movement_id = record_production_output_on_connection(
        &mut transaction,
        tenant_id,
        record.order.variant_id,
        actor_user_id,
        request.movement_key,
        request.quantity.value(),
        unit_cost,
    )
    .await
    .map_err(stock_error)?;
    sqlx::query(
        "INSERT INTO production_outputs \
         (id, tenant_id, order_id, idempotency_key, variant_id, quantity, movement_id, \
          recorded_by_user_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(request.id)
    .bind(tenant_id.0)
    .bind(request.order_id.0)
    .bind(request.idempotency_key)
    .bind(record.order.variant_id.0)
    .bind(to_i32(request.quantity.value())?)
    .bind(movement_id)
    .bind(actor_user_id.0)
    .execute(&mut *transaction)
    .await
    .map_err(map_database_error)?;
    audit_output(
        &mut transaction,
        tenant_id,
        actor_user_id,
        ACTION_OUTPUT_RECORDED,
        request.id,
    )
    .await?;
    if progress == OutputProgress::ReachesPlanned {
        let good = delivered
            .checked_add(request.quantity.value())
            .ok_or(ProductionRepositoryError::Storage)?;
        store_completion(
            &mut transaction,
            tenant_id,
            &record,
            good,
            None,
            actor_user_id,
        )
        .await?;
    }
    let output = fetch_output(&mut transaction, tenant_id, "id = $2", request.id)
        .await?
        .ok_or(ProductionRepositoryError::Storage)?;
    transaction.commit().await.map_err(map_database_error)?;
    Ok(output)
}

pub(super) async fn reverse_output(
    pool: &PgPool,
    tenant_id: TenantId,
    request: &NewOutputReversal,
    actor_user_id: UserId,
) -> Result<ProductionOutputRecord, ProductionRepositoryError> {
    let mut transaction = pool.begin().await.map_err(map_database_error)?;
    lock_scope(
        &mut transaction,
        format!(
            "{}:production:output_reversal:{}",
            tenant_id.0, request.idempotency_key
        ),
    )
    .await?;
    if let Some(existing) = fetch_output(
        &mut transaction,
        tenant_id,
        "reversal_idempotency_key = $2",
        request.idempotency_key,
    )
    .await?
    {
        transaction.commit().await.map_err(map_database_error)?;
        return if request.matches(&existing.header) {
            Ok(existing)
        } else {
            Err(ProductionRepositoryError::Conflict(
                ConflictKind::IdempotencyKeyReused,
            ))
        };
    }
    let record = locked_order(&mut transaction, tenant_id, request.order_id).await?;
    // Existência (404) antes das regras (409), como nos demais apontamentos.
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {OUTPUT_COLUMNS} FROM production_outputs \
         WHERE tenant_id = $1 AND id = $2 AND order_id = $3 FOR UPDATE"
    )))
    .bind(tenant_id.0)
    .bind(request.entry_id)
    .bind(request.order_id.0)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(map_database_error)?
    .ok_or(ProductionRepositoryError::NotFound)?;
    let output = parse_output(&row)?;
    record.order.ensure_in_progress().map_err(domain)?;
    if output.header.reversal.is_some() {
        return Err(domain(ProductionError::AlreadyReversed));
    }
    let return_movement = reverse_production_output_on_connection(
        &mut transaction,
        tenant_id,
        output.variant_id,
        actor_user_id,
        request.return_movement_key,
        output.quantity.value(),
    )
    .await
    .map_err(stock_error)?;
    sqlx::query(
        "UPDATE production_outputs SET reversed_by_user_id = $3, \
         reversed_at = clock_timestamp(), reversal_reason = $4, reversal_idempotency_key = $5, \
         return_movement_id = $6 WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.0)
    .bind(request.entry_id)
    .bind(actor_user_id.0)
    .bind(request.reason.as_str())
    .bind(request.idempotency_key)
    .bind(return_movement)
    .execute(&mut *transaction)
    .await
    .map_err(map_database_error)?;
    audit_output(
        &mut transaction,
        tenant_id,
        actor_user_id,
        ACTION_OUTPUT_REVERSED,
        request.entry_id,
    )
    .await?;
    let reversed = fetch_output(&mut transaction, tenant_id, "id = $2", request.entry_id)
        .await?
        .ok_or(ProductionRepositoryError::Storage)?;
    transaction.commit().await.map_err(map_database_error)?;
    Ok(reversed)
}

pub(super) async fn list_outputs(
    pool: &PgPool,
    tenant_id: TenantId,
    order_id: ProductionOrderId,
    page: EntryPage,
) -> Result<OutputPage, ProductionRepositoryError> {
    let mut transaction = read_snapshot(pool).await?;
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM production_orders WHERE tenant_id = $1 AND id = $2)",
    )
    .bind(tenant_id.0)
    .bind(order_id.0)
    .fetch_one(&mut *transaction)
    .await
    .map_err(map_database_error)?;
    if !exists {
        return Err(ProductionRepositoryError::NotFound);
    }
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM production_outputs WHERE tenant_id = $1 AND order_id = $2",
    )
    .bind(tenant_id.0)
    .bind(order_id.0)
    .fetch_one(&mut *transaction)
    .await
    .map_err(map_database_error)?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {OUTPUT_COLUMNS} FROM production_outputs \
         WHERE tenant_id = $1 AND order_id = $2 ORDER BY recorded_at, id LIMIT $3 OFFSET $4"
    )))
    .bind(tenant_id.0)
    .bind(order_id.0)
    .bind(i64::from(page.limit))
    .bind(i64::from(page.offset))
    .fetch_all(&mut *transaction)
    .await
    .map_err(map_database_error)?;
    transaction.commit().await.map_err(map_database_error)?;
    Ok(OutputPage {
        items: rows.iter().map(parse_output).collect::<Result<_, _>>()?,
        total: u64::try_from(total).map_err(corrupt)?,
    })
}

pub(super) async fn complete_order(
    pool: &PgPool,
    tenant_id: TenantId,
    order_id: ProductionOrderId,
    reason: &CompletionReason,
    actor_user_id: UserId,
) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
    let mut transaction = pool.begin().await.map_err(map_database_error)?;
    let mut record = locked_order(&mut transaction, tenant_id, order_id).await?;
    let delivered = delivered_quantity(&mut transaction, tenant_id, order_id).await?;
    let outcome = record
        .order
        .declare_completion(delivered, Some(reason))
        .map_err(domain)?;
    if outcome == TransitionOutcome::AlreadyInState {
        transaction.commit().await.map_err(map_database_error)?;
        return Ok(record);
    }
    let reason = (delivered < record.order.quantity.value()).then_some(reason);
    store_completion(
        &mut transaction,
        tenant_id,
        &record,
        delivered,
        reason,
        actor_user_id,
    )
    .await?;
    let record = reload(&mut transaction, tenant_id, order_id).await?;
    transaction.commit().await.map_err(map_database_error)?;
    Ok(record)
}

/// Encerramento (research R8): ordem `FOR UPDATE` → já encerrada devolve sem gravação →
/// `completed → closed` (domínio) → liberação das reservas remanescentes (porta do Inventory)
/// → campos de encerramento → fatos de custo → congelamento pelo Costing → auditoria. A ordem é
/// gravada como encerrada antes do congelamento para que os fatos tragam o instante de
/// encerramento (decisão D13); tudo na mesma transação.
pub(super) async fn close_order(
    pool: &PgPool,
    tenant_id: TenantId,
    order_id: ProductionOrderId,
    note: Option<&ClosingNote>,
    actor_user_id: UserId,
) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
    let mut transaction = pool.begin().await.map_err(map_database_error)?;
    let mut record = locked_order(&mut transaction, tenant_id, order_id).await?;
    if record.order.close().map_err(domain)? == TransitionOutcome::AlreadyInState {
        transaction.commit().await.map_err(map_database_error)?;
        return Ok(record);
    }
    release_reservations_on_connection(
        &mut transaction,
        tenant_id,
        ReservationOrigin::ProductionOrder(order_id.0),
        actor_user_id,
        note.map_or(DEFAULT_RELEASE_REASON, ClosingNote::as_str),
    )
    .await
    .map_err(map_database_error)?;
    sqlx::query(
        "UPDATE production_orders SET status = $3, revision = $4, closed_by_user_id = $5, \
         closed_at = clock_timestamp(), closing_note = $6, updated_at = clock_timestamp() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.0)
    .bind(order_id.0)
    .bind(record.order.status.key())
    .bind(to_i32(record.order.revision)?)
    .bind(actor_user_id.0)
    .bind(note.map(ClosingNote::as_str))
    .execute(&mut *transaction)
    .await
    .map_err(map_database_error)?;
    let facts = order_cost_facts_on_connection(&mut transaction, tenant_id, order_id.0)
        .await
        .map_err(map_database_error)?
        .ok_or(ProductionRepositoryError::Storage)?;
    freeze_actual_cost_on_connection(&mut transaction, tenant_id, facts, actor_user_id)
        .await
        .map_err(|_| ProductionRepositoryError::Storage)?;
    record_audit(
        &mut transaction,
        tenant_id,
        actor_user_id,
        ACTION_CLOSED,
        order_id,
    )
    .await?;
    let record = reload(&mut transaction, tenant_id, order_id).await?;
    transaction.commit().await.map_err(map_database_error)?;
    Ok(record)
}

/// Dado gravado que não respeita o contrato (não deveria ocorrer com as constraints).
fn corrupt_fact<T>(_: T) -> sqlx::Error {
    sqlx::Error::Protocol("production cost fact is inconsistent".to_owned())
}

fn fact_date(text: &str) -> Result<CivilDate, sqlx::Error> {
    CivilDate::parse(text).map_err(corrupt_fact)
}

fn fact_rate(id: Option<Uuid>, rate: Option<Decimal>) -> Option<RateSnapshot> {
    match (id, rate) {
        (Some(id), Some(hourly_rate)) => Some(RateSnapshot { id, hourly_rate }),
        _ => None,
    }
}

/// Fatos de custo da ordem para o Costing (research R2), lidos na transação de quem chama:
/// cabeçalho, materiais do snapshot, tempo de preparação planejado e os apontamentos **não
/// estornados**, com consultas agregadas por ordem (sem N+1). `None` se a ordem não existe na
/// loja.
pub(crate) async fn order_cost_facts_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
) -> Result<Option<OrderCostFacts>, sqlx::Error> {
    let Some(order) = sqlx::query(concat!(
        "SELECT number, variant_id, status, quantity, standard_cost_id, ",
        utc!("completed_at"),
        ", ",
        utc!("closed_at"),
        ", (SELECT COALESCE(SUM(o.quantity), 0)::int8 FROM production_outputs o \
         WHERE o.tenant_id = po.tenant_id AND o.order_id = po.id AND o.reversed_at IS NULL) \
         AS good_quantity, \
         (SELECT COALESCE(SUM(s.quantity), 0)::int8 FROM production_scrap_entries s \
         WHERE s.tenant_id = po.tenant_id AND s.order_id = po.id AND s.reversed_at IS NULL) \
         AS scrap_quantity, \
         (SELECT COALESCE(SUM(op.setup_minutes), 0) FROM production_order_operations op \
         WHERE op.tenant_id = po.tenant_id AND op.order_id = po.id) AS setup_minutes \
         FROM production_orders po WHERE po.tenant_id = $1 AND po.id = $2"
    ))
    .bind(tenant_id.0)
    .bind(order_id)
    .fetch_optional(&mut *connection)
    .await?
    else {
        return Ok(None);
    };
    let status: String = order.try_get("status")?;
    let number: i32 = order.try_get("number")?;
    let quantity: i32 = order.try_get("quantity")?;
    let good_quantity: i64 = order.try_get("good_quantity")?;
    let scrap_quantity: i64 = order.try_get("scrap_quantity")?;

    let material_kinds = sqlx::query(
        "SELECT material_id, kind FROM production_order_materials \
         WHERE tenant_id = $1 AND order_id = $2 ORDER BY material_id",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .fetch_all(&mut *connection)
    .await?
    .iter()
    .map(|row| {
        let kind: String = row.try_get("kind")?;
        Ok((
            MaterialId(row.try_get("material_id")?),
            ItemKind::from_key(&kind).ok_or_else(|| corrupt_fact(()))?,
        ))
    })
    .collect::<Result<Vec<_>, sqlx::Error>>()?;

    let consumptions = sqlx::query(
        "SELECT id, material_id, base_quantity, over_planned_quantity, is_rework, movement_id \
         FROM production_material_consumptions \
         WHERE tenant_id = $1 AND order_id = $2 AND reversed_at IS NULL \
         ORDER BY recorded_at, id",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .fetch_all(&mut *connection)
    .await?
    .iter()
    .map(|row| {
        Ok(ConsumptionFact {
            id: row.try_get("id")?,
            material_id: MaterialId(row.try_get("material_id")?),
            base_quantity: row.try_get("base_quantity")?,
            over_planned_quantity: row.try_get("over_planned_quantity")?,
            is_rework: row.try_get("is_rework")?,
            movement_id: row.try_get("movement_id")?,
        })
    })
    .collect::<Result<Vec<_>, sqlx::Error>>()?;

    let losses = sqlx::query(
        "SELECT id, material_id, base_quantity, movement_id FROM production_material_losses \
         WHERE tenant_id = $1 AND order_id = $2 AND reversed_at IS NULL \
         ORDER BY recorded_at, id",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .fetch_all(&mut *connection)
    .await?
    .iter()
    .map(|row| {
        Ok(LossFact {
            id: row.try_get("id")?,
            material_id: MaterialId(row.try_get("material_id")?),
            base_quantity: row.try_get("base_quantity")?,
            movement_id: row.try_get("movement_id")?,
        })
    })
    .collect::<Result<Vec<_>, sqlx::Error>>()?;

    let labor = sqlx::query(
        "SELECT id, employee_id, work_center_id, hours, \
         to_char(work_date, 'YYYY-MM-DD') AS work_date, is_rework, labor_rate_id, hourly_rate \
         FROM production_labor_entries \
         WHERE tenant_id = $1 AND order_id = $2 AND reversed_at IS NULL \
         ORDER BY recorded_at, id",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .fetch_all(&mut *connection)
    .await?
    .iter()
    .map(|row| {
        let work_date: String = row.try_get("work_date")?;
        Ok(LaborFact {
            id: row.try_get("id")?,
            employee_id: EmployeeId(row.try_get("employee_id")?),
            work_center_id: WorkCenterId(row.try_get("work_center_id")?),
            hours: row.try_get("hours")?,
            work_date: fact_date(&work_date)?,
            is_rework: row.try_get("is_rework")?,
            rate: fact_rate(row.try_get("labor_rate_id")?, row.try_get("hourly_rate")?),
        })
    })
    .collect::<Result<Vec<_>, sqlx::Error>>()?;

    let machine = sqlx::query(
        "SELECT id, machine_id, hours, to_char(work_date, 'YYYY-MM-DD') AS work_date, \
         is_rework, machine_rate_id, hourly_rate \
         FROM production_machine_entries \
         WHERE tenant_id = $1 AND order_id = $2 AND reversed_at IS NULL \
         ORDER BY recorded_at, id",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .fetch_all(&mut *connection)
    .await?
    .iter()
    .map(|row| {
        let work_date: String = row.try_get("work_date")?;
        Ok(MachineFact {
            id: row.try_get("id")?,
            machine_id: MachineId(row.try_get("machine_id")?),
            hours: row.try_get("hours")?,
            work_date: fact_date(&work_date)?,
            is_rework: row.try_get("is_rework")?,
            rate: fact_rate(row.try_get("machine_rate_id")?, row.try_get("hourly_rate")?),
        })
    })
    .collect::<Result<Vec<_>, sqlx::Error>>()?;

    Ok(Some(OrderCostFacts {
        order_id,
        order_number: u32::try_from(number).map_err(corrupt_fact)?,
        variant_id: VariantId(order.try_get("variant_id")?),
        status: OrderStage::from_key(&status).ok_or_else(|| corrupt_fact(()))?,
        planned_quantity: u32::try_from(quantity).map_err(corrupt_fact)?,
        standard_cost_id: order
            .try_get::<Option<Uuid>, _>("standard_cost_id")?
            .map(StandardCostId),
        completed_at: order.try_get("completed_at")?,
        closed_at: order.try_get("closed_at")?,
        good_quantity: u32::try_from(good_quantity).map_err(corrupt_fact)?,
        scrap_quantity: u32::try_from(scrap_quantity).map_err(corrupt_fact)?,
        planned_setup_minutes: order.try_get("setup_minutes")?,
        material_kinds,
        consumptions,
        losses,
        labor,
        machine,
    }))
}

/// Relatório de produção por dia UTC (`recorded_at`) e variante (research R11): entregas e
/// refugos não estornados, somados por dia e variante da ordem; só tabelas de Production.
pub(super) async fn output_report(
    pool: &PgPool,
    tenant_id: TenantId,
    period: ReportPeriod,
    variant_id: Option<VariantId>,
    limit: u32,
    offset: u32,
) -> Result<OutputReportPage, ProductionRepositoryError> {
    let mut transaction = read_snapshot(pool).await?;
    let grouped = "WITH facts AS ( \
         SELECT (o.recorded_at AT TIME ZONE 'UTC')::date AS day, o.variant_id, \
         o.quantity AS good, 0 AS scrap FROM production_outputs o \
         WHERE o.tenant_id = $1 AND o.reversed_at IS NULL \
         AND o.recorded_at >= ($2::date)::timestamp AT TIME ZONE 'UTC' \
         AND o.recorded_at < ($3::date + 1)::timestamp AT TIME ZONE 'UTC' \
         AND ($4::uuid IS NULL OR o.variant_id = $4) \
         UNION ALL \
         SELECT (s.recorded_at AT TIME ZONE 'UTC')::date, po.variant_id, 0, s.quantity \
         FROM production_scrap_entries s JOIN production_orders po \
         ON po.tenant_id = s.tenant_id AND po.id = s.order_id \
         WHERE s.tenant_id = $1 AND s.reversed_at IS NULL \
         AND s.recorded_at >= ($2::date)::timestamp AT TIME ZONE 'UTC' \
         AND s.recorded_at < ($3::date + 1)::timestamp AT TIME ZONE 'UTC' \
         AND ($4::uuid IS NULL OR po.variant_id = $4)), \
         grouped AS (SELECT day, variant_id, sum(good)::int8 AS good_quantity, \
         sum(scrap)::int8 AS scrap_quantity FROM facts GROUP BY day, variant_id) ";
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{grouped} SELECT to_char(day, 'YYYY-MM-DD') AS day, variant_id, good_quantity, \
         scrap_quantity FROM grouped ORDER BY day DESC, variant_id LIMIT $5 OFFSET $6"
    )))
    .bind(tenant_id.0)
    .bind(period.from().to_string())
    .bind(period.to().to_string())
    .bind(variant_id.map(|id| id.0))
    .bind(i64::from(limit))
    .bind(i64::from(offset))
    .fetch_all(&mut *transaction)
    .await
    .map_err(map_database_error)?;
    // SKU e produto atuais das variantes da página numa única consulta pela porta do Catalog,
    // na mesma transação de leitura (ADR-025); a FK composta garante a variante no tenant.
    let variant_ids = rows
        .iter()
        .map(|row| row.try_get("variant_id").map(VariantId).map_err(corrupt))
        .collect::<Result<Vec<_>, ProductionRepositoryError>>()?;
    let references = variant_references_on_connection(&mut transaction, tenant_id, &variant_ids)
        .await
        .map_err(map_database_error)?;
    let items = rows
        .iter()
        .zip(&variant_ids)
        .map(|(row, variant_id)| {
            let day: String = row.try_get("day").map_err(corrupt)?;
            let good: i64 = row.try_get("good_quantity").map_err(corrupt)?;
            let scrap: i64 = row.try_get("scrap_quantity").map_err(corrupt)?;
            Ok(OutputReportRow {
                day: CivilDate::parse(&day).map_err(corrupt)?,
                variant: references
                    .get(variant_id)
                    .cloned()
                    .ok_or(ProductionRepositoryError::Storage)?,
                good_quantity: u64::try_from(good).map_err(corrupt)?,
                scrap_quantity: u64::try_from(scrap).map_err(corrupt)?,
            })
        })
        .collect::<Result<Vec<_>, ProductionRepositoryError>>()?;
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "{grouped} SELECT count(*) FROM grouped"
    )))
    .bind(tenant_id.0)
    .bind(period.from().to_string())
    .bind(period.to().to_string())
    .bind(variant_id.map(|id| id.0))
    .fetch_one(&mut *transaction)
    .await
    .map_err(map_database_error)?;
    transaction.commit().await.map_err(map_database_error)?;
    Ok(OutputReportPage {
        items,
        total: u64::try_from(total).map_err(corrupt)?,
    })
}
