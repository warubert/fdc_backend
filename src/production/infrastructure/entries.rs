//! Persistência dos apontamentos da ordem e dos seus estornos (Ciclo 21, research R5 a R7).
//! Sequência de locks de cada gravação: advisory lock da chave → replay → ordem `FOR UPDATE`
//! (`in_progress`) → leituras dos donos (`FOR SHARE`) → porta do Inventory (saldo e reserva) →
//! apontamento e auditoria. Production só obtém o `movement_id` devolvido pela porta do
//! Inventory; nunca escreve em tabelas de estoque.

use super::{domain, locked_order, map_database_error, read_snapshot, stamp, utc};
use crate::{
    identity::{TenantId, UserId, infrastructure::record_audit_event_on_connection},
    inventory::{
        reservation::ReservationOrigin,
        reservation_infrastructure::{
            ProductionStockError, ProductionStockInput, consume_for_origin_on_connection,
            record_production_loss_on_connection, return_to_origin_on_connection,
        },
    },
    materials::{
        MaterialId, UnitOfMeasure,
        infrastructure::{material_base_units_on_connection, material_unit_profile_on_connection},
    },
    production::{
        CivilDate, ExecutionReason, MaterialQuantity, ProductionError, ProductionOperationId,
        ProductionOrderId, ScrapQuantity, WorkDate, WorkHours,
        application::{
            ConflictKind, EntryHeader, EntryKind, EntryPage, EntryReversal,
            MaterialConsumptionRecord, MaterialEntryTotals, MaterialLossRecord,
            MaterialUsageSource, NewEntryReversal, NewMaterialConsumption, NewMaterialLoss,
            NewScrapEntry, NewTimeEntry, ProductionEntryRecord, ProductionOrderRecord,
            ProductionRepositoryError, ScrapEntryRecord, TimeEntryRecord, TimeResource,
        },
    },
    resources::{
        EmployeeId, MachineId, ResourceStatus, WorkCenterId,
        infrastructure::{
            employee_profile_on_connection, labor_rates_effective_on_connection,
            machine_profile_on_connection, machine_rates_effective_on_connection,
            work_center_status_on_connection,
        },
    },
};
use rust_decimal::Decimal;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use uuid::Uuid;

fn corrupt<T>(_: T) -> ProductionRepositoryError {
    ProductionRepositoryError::Storage
}

/// Tabela, tipo de entidade da auditoria e colunas próprias de cada tipo de apontamento.
const fn table(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::MaterialConsumption => "production_material_consumptions",
        EntryKind::Labor => "production_labor_entries",
        EntryKind::Machine => "production_machine_entries",
        EntryKind::MaterialLoss => "production_material_losses",
        EntryKind::Scrap => "production_scrap_entries",
    }
}

const fn entity_type(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::MaterialConsumption => "production_material_consumption",
        EntryKind::Labor => "production_labor_entry",
        EntryKind::Machine => "production_machine_entry",
        EntryKind::MaterialLoss => "production_material_loss",
        EntryKind::Scrap => "production_scrap_entry",
    }
}

const fn specific_columns(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::MaterialConsumption => {
            "material_id, input_quantity, unit_code, base_quantity, from_reservation_quantity, \
             over_planned_quantity, reason, is_rework, movement_id, return_movement_id"
        }
        EntryKind::Labor => {
            "operation_id, employee_id AS resource_id, work_center_id, hours, \
             to_char(work_date, 'YYYY-MM-DD') AS work_date, is_rework, \
             (labor_rate_id IS NOT NULL) AS has_rate"
        }
        EntryKind::Machine => {
            "operation_id, machine_id AS resource_id, work_center_id, hours, \
             to_char(work_date, 'YYYY-MM-DD') AS work_date, is_rework, \
             (machine_rate_id IS NOT NULL) AS has_rate"
        }
        EntryKind::MaterialLoss => {
            "material_id, input_quantity, unit_code, base_quantity, reason, movement_id, \
             return_movement_id"
        }
        EntryKind::Scrap => "operation_id, quantity, reason",
    }
}

const COMMON_COLUMNS: &str = concat!(
    "id, order_id, recorded_by_user_id, ",
    utc!("recorded_at"),
    ", reversed_by_user_id, ",
    utc!("reversed_at"),
    ", reversal_reason, reversal_idempotency_key"
);

fn select_entries(kind: EntryKind, filter: &str) -> String {
    format!(
        "SELECT {COMMON_COLUMNS}, {} FROM {} WHERE tenant_id = $1 AND {filter}",
        specific_columns(kind),
        table(kind)
    )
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

async fn audit(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor_user_id: UserId,
    kind: EntryKind,
    verb: &str,
    entry_id: Uuid,
) -> Result<(), ProductionRepositoryError> {
    let action = format!("production.{}.{verb}", kind.key());
    record_audit_event_on_connection(
        connection,
        tenant_id,
        actor_user_id,
        &action,
        entity_type(kind),
        entry_id,
    )
    .await
    .map_err(map_database_error)
}

fn parse_header(row: &PgRow) -> Result<EntryHeader, ProductionRepositoryError> {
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
    Ok(EntryHeader {
        id: row.try_get("id").map_err(corrupt)?,
        order_id: ProductionOrderId(row.try_get("order_id").map_err(corrupt)?),
        recorded: stamp(row, "recorded_by_user_id", "recorded_at")?
            .ok_or(ProductionRepositoryError::Storage)?,
        reversal,
    })
}

fn decimal(row: &PgRow, column: &str) -> Result<Decimal, ProductionRepositoryError> {
    Ok(row
        .try_get::<Decimal, _>(column)
        .map_err(corrupt)?
        .normalize())
}

fn unit(row: &PgRow) -> Result<UnitOfMeasure, ProductionRepositoryError> {
    let code: String = row.try_get("unit_code").map_err(corrupt)?;
    UnitOfMeasure::from_code(&code).ok_or(ProductionRepositoryError::Storage)
}

fn optional_reason(row: &PgRow) -> Result<Option<ExecutionReason>, ProductionRepositoryError> {
    row.try_get::<Option<String>, _>("reason")
        .map_err(corrupt)?
        .as_deref()
        .map(ExecutionReason::new)
        .transpose()
        .map_err(corrupt)
}

fn parse_consumption(row: &PgRow) -> Result<MaterialConsumptionRecord, ProductionRepositoryError> {
    Ok(MaterialConsumptionRecord {
        header: parse_header(row)?,
        material_id: MaterialId(row.try_get("material_id").map_err(corrupt)?),
        input_quantity: decimal(row, "input_quantity")?,
        unit: unit(row)?,
        base_quantity: decimal(row, "base_quantity")?,
        from_reservation: decimal(row, "from_reservation_quantity")?,
        over_planned: decimal(row, "over_planned_quantity")?,
        reason: optional_reason(row)?,
        is_rework: row.try_get("is_rework").map_err(corrupt)?,
        movement_id: row.try_get("movement_id").map_err(corrupt)?,
        return_movement_id: row.try_get("return_movement_id").map_err(corrupt)?,
    })
}

fn required_reason(row: &PgRow) -> Result<ExecutionReason, ProductionRepositoryError> {
    optional_reason(row)?.ok_or(ProductionRepositoryError::Storage)
}

fn parse_loss(row: &PgRow) -> Result<MaterialLossRecord, ProductionRepositoryError> {
    Ok(MaterialLossRecord {
        header: parse_header(row)?,
        material_id: MaterialId(row.try_get("material_id").map_err(corrupt)?),
        input_quantity: decimal(row, "input_quantity")?,
        unit: unit(row)?,
        base_quantity: decimal(row, "base_quantity")?,
        reason: required_reason(row)?,
        movement_id: row.try_get("movement_id").map_err(corrupt)?,
        return_movement_id: row.try_get("return_movement_id").map_err(corrupt)?,
    })
}

fn parse_scrap(row: &PgRow) -> Result<ScrapEntryRecord, ProductionRepositoryError> {
    let operation: Option<Uuid> = row.try_get("operation_id").map_err(corrupt)?;
    let quantity: i32 = row.try_get("quantity").map_err(corrupt)?;
    Ok(ScrapEntryRecord {
        header: parse_header(row)?,
        operation_id: operation.map(ProductionOperationId),
        quantity: u32::try_from(quantity)
            .map_err(corrupt)
            .and_then(|quantity| ScrapQuantity::new(quantity).map_err(corrupt))?,
        reason: required_reason(row)?,
    })
}

fn parse_time(row: &PgRow, kind: EntryKind) -> Result<TimeEntryRecord, ProductionRepositoryError> {
    let resource: Uuid = row.try_get("resource_id").map_err(corrupt)?;
    let work_date: String = row.try_get("work_date").map_err(corrupt)?;
    Ok(TimeEntryRecord {
        header: parse_header(row)?,
        operation_id: ProductionOperationId(row.try_get("operation_id").map_err(corrupt)?),
        resource: if kind == EntryKind::Machine {
            TimeResource::Machine(MachineId(resource))
        } else {
            TimeResource::Employee(EmployeeId(resource))
        },
        work_center_id: WorkCenterId(row.try_get("work_center_id").map_err(corrupt)?),
        hours: WorkHours::new(decimal(row, "hours")?).map_err(corrupt)?,
        work_date: CivilDate::parse(&work_date).map_err(corrupt)?,
        is_rework: row.try_get("is_rework").map_err(corrupt)?,
        has_rate: row.try_get("has_rate").map_err(corrupt)?,
    })
}

fn parse_entry(
    kind: EntryKind,
    row: &PgRow,
) -> Result<ProductionEntryRecord, ProductionRepositoryError> {
    match kind {
        EntryKind::MaterialConsumption => {
            parse_consumption(row).map(ProductionEntryRecord::MaterialConsumption)
        }
        EntryKind::Labor => parse_time(row, kind).map(ProductionEntryRecord::Labor),
        EntryKind::Machine => parse_time(row, kind).map(ProductionEntryRecord::Machine),
        EntryKind::MaterialLoss => parse_loss(row).map(ProductionEntryRecord::MaterialLoss),
        EntryKind::Scrap => parse_scrap(row).map(ProductionEntryRecord::Scrap),
    }
}

async fn fetch_entry(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    kind: EntryKind,
    filter: &str,
    value: Uuid,
) -> Result<Option<ProductionEntryRecord>, ProductionRepositoryError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(select_entries(kind, filter)))
        .bind(tenant_id.0)
        .bind(value)
        .fetch_optional(&mut *connection)
        .await
        .map_err(map_database_error)?;
    row.as_ref().map(|row| parse_entry(kind, row)).transpose()
}

/// Recusas da porta do Inventory traduzidas para o contrato.
fn stock_error(error: ProductionStockError) -> ProductionRepositoryError {
    match error {
        ProductionStockError::NotFound => ProductionRepositoryError::NotFound,
        ProductionStockError::InactiveMaterial => {
            ProductionRepositoryError::Conflict(ConflictKind::InactiveReference)
        }
        ProductionStockError::ReasonRequired => domain(ProductionError::ReasonRequired),
        ProductionStockError::Insufficient => {
            ProductionRepositoryError::Conflict(ConflictKind::InsufficientAvailability)
        }
        ProductionStockError::Storage => ProductionRepositoryError::Storage,
    }
}

/// Material da loja na unidade informada (`FOR SHARE`): inexistente → 404; unidade não
/// habilitada ou conversão inexata → 422. Devolve a quantidade e se o material está ativo.
async fn material_quantity(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    material_id: MaterialId,
    quantity: Decimal,
    unit: UnitOfMeasure,
) -> Result<(MaterialQuantity, bool), ProductionRepositoryError> {
    let profile = material_unit_profile_on_connection(connection, tenant_id, material_id, unit)
        .await
        .map_err(map_database_error)?
        .ok_or(ProductionRepositoryError::NotFound)?;
    if !profile.unit_allowed {
        return Err(domain(ProductionError::Validation));
    }
    let quantity = MaterialQuantity::new(quantity, unit, profile.base_unit).map_err(domain)?;
    Ok((quantity, profile.active))
}

fn inactive() -> ProductionRepositoryError {
    ProductionRepositoryError::Conflict(ConflictKind::InactiveReference)
}

const fn stock_input(material_id: MaterialId, quantity: MaterialQuantity) -> ProductionStockInput {
    ProductionStockInput {
        material_id,
        base_quantity: quantity.base_quantity(),
        input_quantity: quantity.input_quantity(),
        input_unit: quantity.input_unit(),
        base_unit: quantity.base_unit(),
    }
}

pub(super) async fn record_material_consumption(
    pool: &PgPool,
    tenant_id: TenantId,
    request: &NewMaterialConsumption,
    actor_user_id: UserId,
) -> Result<MaterialConsumptionRecord, ProductionRepositoryError> {
    let kind = EntryKind::MaterialConsumption;
    let mut transaction = pool.begin().await.map_err(map_database_error)?;
    lock_scope(
        &mut transaction,
        format!(
            "{}:production:{}:{}",
            tenant_id.0,
            kind.key(),
            request.idempotency_key
        ),
    )
    .await?;
    if let Some(ProductionEntryRecord::MaterialConsumption(existing)) = fetch_entry(
        &mut transaction,
        tenant_id,
        kind,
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
    let record = locked_order(&mut transaction, tenant_id, request.order_id).await?;
    let (quantity, active) = material_quantity(
        &mut transaction,
        tenant_id,
        request.material_id,
        request.quantity,
        request.unit,
    )
    .await?;
    record.order.ensure_in_progress().map_err(domain)?;
    if !active {
        return Err(inactive());
    }
    let consumed = consume_for_origin_on_connection(
        &mut transaction,
        tenant_id,
        ReservationOrigin::ProductionOrder(request.order_id.0),
        actor_user_id,
        request.id,
        &stock_input(request.material_id, quantity),
        request.reason.is_some(),
    )
    .await
    .map_err(stock_error)?;
    sqlx::query(
        "INSERT INTO production_material_consumptions (id, tenant_id, order_id, \
         idempotency_key, material_id, input_quantity, unit_code, base_quantity, \
         from_reservation_quantity, over_planned_quantity, reason, is_rework, movement_id, \
         recorded_by_user_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
    )
    .bind(request.id)
    .bind(tenant_id.0)
    .bind(request.order_id.0)
    .bind(request.idempotency_key)
    .bind(request.material_id.0)
    .bind(quantity.input_quantity())
    .bind(quantity.input_unit().code())
    .bind(quantity.base_quantity())
    .bind(consumed.from_reservation)
    .bind(consumed.over_planned)
    .bind(request.reason.as_ref().map(ExecutionReason::as_str))
    .bind(request.is_rework)
    .bind(consumed.movement_id)
    .bind(actor_user_id.0)
    .execute(&mut *transaction)
    .await
    .map_err(map_database_error)?;
    audit(
        &mut transaction,
        tenant_id,
        actor_user_id,
        kind,
        "recorded",
        request.id,
    )
    .await?;
    let Some(ProductionEntryRecord::MaterialConsumption(created)) =
        fetch_entry(&mut transaction, tenant_id, kind, "id = $2", request.id).await?
    else {
        return Err(ProductionRepositoryError::Storage);
    };
    transaction.commit().await.map_err(map_database_error)?;
    Ok(created)
}

/// Unidade-base atual do material; só serve para reconstruir a quantidade gravada.
async fn base_unit(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    material_id: MaterialId,
) -> Result<UnitOfMeasure, ProductionRepositoryError> {
    material_base_units_on_connection(connection, tenant_id, &[material_id])
        .await
        .map_err(map_database_error)?
        .get(&material_id)
        .copied()
        .ok_or(ProductionRepositoryError::Storage)
}

/// Efeito inverso no Inventory de um apontamento ainda não estornado; devolve o movimento de
/// devolução, quando houver.
async fn reverse_stock_effect(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    entry: &ProductionEntryRecord,
    request: &NewEntryReversal,
    actor_user_id: UserId,
) -> Result<Option<Uuid>, ProductionRepositoryError> {
    match entry {
        ProductionEntryRecord::MaterialConsumption(record) => {
            let base = base_unit(connection, tenant_id, record.material_id).await?;
            let input = ProductionStockInput {
                material_id: record.material_id,
                base_quantity: record.base_quantity,
                input_quantity: record.input_quantity,
                input_unit: record.unit,
                base_unit: base,
            };
            return_to_origin_on_connection(
                connection,
                tenant_id,
                ReservationOrigin::ProductionOrder(record.header.order_id.0),
                actor_user_id,
                record.movement_id,
                request.return_movement_key,
                &input,
                record.from_reservation,
            )
            .await
            .map(Some)
            .map_err(stock_error)
        }
        ProductionEntryRecord::MaterialLoss(record) => {
            let base = base_unit(connection, tenant_id, record.material_id).await?;
            let input = ProductionStockInput {
                material_id: record.material_id,
                base_quantity: record.base_quantity,
                input_quantity: record.input_quantity,
                input_unit: record.unit,
                base_unit: base,
            };
            return_to_origin_on_connection(
                connection,
                tenant_id,
                ReservationOrigin::ProductionOrder(record.header.order_id.0),
                actor_user_id,
                record.movement_id,
                request.return_movement_key,
                &input,
                Decimal::ZERO,
            )
            .await
            .map(Some)
            .map_err(stock_error)
        }
        ProductionEntryRecord::Labor(_)
        | ProductionEntryRecord::Machine(_)
        | ProductionEntryRecord::Scrap(_) => Ok(None),
    }
}

pub(super) async fn reverse_entry(
    pool: &PgPool,
    tenant_id: TenantId,
    request: &NewEntryReversal,
    actor_user_id: UserId,
) -> Result<ProductionEntryRecord, ProductionRepositoryError> {
    let kind = request.kind;
    let mut transaction = pool.begin().await.map_err(map_database_error)?;
    lock_scope(
        &mut transaction,
        format!(
            "{}:production:{}_reversal:{}",
            tenant_id.0,
            kind.key(),
            request.idempotency_key
        ),
    )
    .await?;
    if let Some(existing) = fetch_entry(
        &mut transaction,
        tenant_id,
        kind,
        "reversal_idempotency_key = $2",
        request.idempotency_key,
    )
    .await?
    {
        transaction.commit().await.map_err(map_database_error)?;
        return if request.matches(existing.header()) {
            Ok(existing)
        } else {
            Err(ProductionRepositoryError::Conflict(
                ConflictKind::IdempotencyKeyReused,
            ))
        };
    }
    let order = locked_order(&mut transaction, tenant_id, request.order_id).await?;
    // Existência (404) antes das regras (409), como nos demais apontamentos (FR-027).
    let row = sqlx::query(sqlx::AssertSqlSafe(select_entries(
        kind,
        "id = $2 AND order_id = $3 FOR UPDATE",
    )))
    .bind(tenant_id.0)
    .bind(request.entry_id)
    .bind(request.order_id.0)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(map_database_error)?
    .ok_or(ProductionRepositoryError::NotFound)?;
    let entry = parse_entry(kind, &row)?;
    order.order.ensure_in_progress().map_err(domain)?;
    if entry.header().reversal.is_some() {
        return Err(domain(ProductionError::AlreadyReversed));
    }
    let return_movement =
        reverse_stock_effect(&mut transaction, tenant_id, &entry, request, actor_user_id).await?;
    let return_column = if return_movement.is_some() {
        ", return_movement_id = $6"
    } else {
        ""
    };
    let statement = format!(
        "UPDATE {} SET reversed_by_user_id = $3, reversed_at = clock_timestamp(), \
         reversal_reason = $4, reversal_idempotency_key = $5{return_column} \
         WHERE tenant_id = $1 AND id = $2",
        table(kind)
    );
    let mut update = sqlx::query(sqlx::AssertSqlSafe(statement))
        .bind(tenant_id.0)
        .bind(request.entry_id)
        .bind(actor_user_id.0)
        .bind(request.reason.as_str())
        .bind(request.idempotency_key);
    if let Some(movement) = return_movement {
        update = update.bind(movement);
    }
    update
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
    audit(
        &mut transaction,
        tenant_id,
        actor_user_id,
        kind,
        "reversed",
        request.entry_id,
    )
    .await?;
    let reversed = fetch_entry(
        &mut transaction,
        tenant_id,
        kind,
        "id = $2",
        request.entry_id,
    )
    .await?
    .ok_or(ProductionRepositoryError::Storage)?;
    transaction.commit().await.map_err(map_database_error)?;
    Ok(reversed)
}

pub(super) async fn list_entries(
    pool: &PgPool,
    tenant_id: TenantId,
    order_id: ProductionOrderId,
    kind: EntryKind,
    page: EntryPage,
) -> Result<Vec<ProductionEntryRecord>, ProductionRepositoryError> {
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
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{} ORDER BY recorded_at, id LIMIT $3 OFFSET $4",
        select_entries(kind, "order_id = $2")
    )))
    .bind(tenant_id.0)
    .bind(order_id.0)
    .bind(i64::from(page.limit))
    .bind(i64::from(page.offset))
    .fetch_all(&mut *transaction)
    .await
    .map_err(map_database_error)?;
    transaction.commit().await.map_err(map_database_error)?;
    rows.iter().map(|row| parse_entry(kind, row)).collect()
}

/// Totais líquidos de estornos (consumo excedente e perda) por material da ordem e unidade-base,
/// pelo dono, dos materiais apontados fora da ficha. Materiais só com apontamentos estornados
/// continuam listados, com totais zero, para rastreabilidade.
pub(super) async fn material_usage(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    record: ProductionOrderRecord,
) -> Result<MaterialUsageSource, ProductionRepositoryError> {
    let rows = sqlx::query(
        "SELECT material_id, \
         COALESCE(SUM(over_planned_quantity) FILTER (WHERE reversed_at IS NULL), 0) AS over_planned, \
         0::numeric AS lost \
         FROM production_material_consumptions WHERE tenant_id = $1 AND order_id = $2 \
         GROUP BY material_id \
         UNION ALL \
         SELECT material_id, 0::numeric, \
         COALESCE(SUM(base_quantity) FILTER (WHERE reversed_at IS NULL), 0) \
         FROM production_material_losses WHERE tenant_id = $1 AND order_id = $2 \
         GROUP BY material_id",
    )
    .bind(tenant_id.0)
    .bind(record.order.id.0)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?;
    let totals = rows
        .iter()
        .map(|row| {
            Ok(MaterialEntryTotals {
                material_id: MaterialId(row.try_get("material_id")?),
                over_planned: row.try_get("over_planned")?,
                lost: row.try_get("lost")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map_err(map_database_error)?;
    let mut outside: Vec<MaterialId> = totals
        .iter()
        .map(|item| item.material_id)
        .filter(|id| {
            !record
                .order
                .materials
                .iter()
                .any(|line| line.material_id == *id)
        })
        .collect();
    outside.sort_by_key(|id| id.0);
    outside.dedup();
    let outside_units = material_base_units_on_connection(connection, tenant_id, &outside)
        .await
        .map_err(map_database_error)?;
    Ok(MaterialUsageSource {
        record,
        totals,
        outside_units,
    })
}

/// Data de hoje e data de início da ordem, ambas civis em UTC (research R11).
async fn work_date_bounds(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: ProductionOrderId,
) -> Result<(CivilDate, Option<CivilDate>), ProductionRepositoryError> {
    let row = sqlx::query(
        "SELECT to_char((now() AT TIME ZONE 'UTC')::date, 'YYYY-MM-DD') AS today, \
         to_char((started_at AT TIME ZONE 'UTC')::date, 'YYYY-MM-DD') AS started_on \
         FROM production_orders WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.0)
    .bind(order_id.0)
    .fetch_one(&mut *connection)
    .await
    .map_err(map_database_error)?;
    let today: String = row.try_get("today").map_err(corrupt)?;
    let started: Option<String> = row.try_get("started_on").map_err(corrupt)?;
    Ok((
        CivilDate::parse(&today).map_err(corrupt)?,
        started
            .as_deref()
            .map(CivilDate::parse)
            .transpose()
            .map_err(corrupt)?,
    ))
}

/// Snapshot da taxa vigente na data de trabalho, gravado no apontamento (research R8).
enum RateSnapshot {
    Labor(Option<(Uuid, Decimal)>),
    Machine(Option<(Uuid, [Decimal; 4])>),
}

pub(super) async fn record_time_entry(
    pool: &PgPool,
    tenant_id: TenantId,
    request: &NewTimeEntry,
    actor_user_id: UserId,
) -> Result<TimeEntryRecord, ProductionRepositoryError> {
    let kind = request.resource.kind();
    let mut transaction = pool.begin().await.map_err(map_database_error)?;
    lock_scope(
        &mut transaction,
        format!(
            "{}:production:{}:{}",
            tenant_id.0,
            kind.key(),
            request.idempotency_key
        ),
    )
    .await?;
    if let Some(existing) = fetch_entry(
        &mut transaction,
        tenant_id,
        kind,
        "idempotency_key = $2",
        request.idempotency_key,
    )
    .await?
    {
        transaction.commit().await.map_err(map_database_error)?;
        return match existing {
            ProductionEntryRecord::Labor(existing) | ProductionEntryRecord::Machine(existing)
                if request.matches(&existing) =>
            {
                Ok(existing)
            }
            _ => Err(ProductionRepositoryError::Conflict(
                ConflictKind::IdempotencyKeyReused,
            )),
        };
    }
    let record = locked_order(&mut transaction, tenant_id, request.order_id).await?;
    let index = record
        .operation_ids
        .iter()
        .position(|id| *id == request.operation_id)
        .ok_or(ProductionRepositoryError::NotFound)?;
    let center = record
        .order
        .operations
        .get(index)
        .map(|operation| operation.work_center_id)
        .ok_or(ProductionRepositoryError::Storage)?;
    // Recurso da loja (404) antes das regras de estado (409).
    let (resource_active, machine_center) = match request.resource {
        TimeResource::Employee(employee) => {
            let profile = employee_profile_on_connection(&mut transaction, tenant_id, employee)
                .await
                .map_err(map_database_error)?
                .ok_or(ProductionRepositoryError::NotFound)?;
            (profile.is_active(), None)
        }
        TimeResource::Machine(machine) => {
            let profile = machine_profile_on_connection(&mut transaction, tenant_id, machine)
                .await
                .map_err(map_database_error)?
                .ok_or(ProductionRepositoryError::NotFound)?;
            (
                profile.status == ResourceStatus::Active,
                Some(profile.work_center_id),
            )
        }
    };
    let (today, started_on) =
        work_date_bounds(&mut transaction, tenant_id, request.order_id).await?;
    if let Some(started_on) = started_on {
        WorkDate::validate(request.work_date, started_on, today).map_err(domain)?;
    }
    record
        .order
        .ensure_time_entry_allowed(index)
        .map_err(domain)?;
    if machine_center.is_some_and(|machine_center| machine_center != center) {
        return Err(ProductionRepositoryError::Conflict(
            ConflictKind::MachineNotInWorkCenter,
        ));
    }
    let center_active = work_center_status_on_connection(&mut transaction, tenant_id, center)
        .await
        .map_err(map_database_error)?
        == Some(ResourceStatus::Active);
    if !resource_active || !center_active {
        return Err(inactive());
    }
    let rate = match request.resource {
        TimeResource::Employee(_) => RateSnapshot::Labor(
            labor_rates_effective_on_connection(
                &mut transaction,
                tenant_id,
                &[center],
                request.work_date,
            )
            .await
            .map_err(map_database_error)?
            .get(&center)
            .map(|rate| (rate.rate_id.0, rate.hourly_rate)),
        ),
        TimeResource::Machine(machine) => RateSnapshot::Machine(
            machine_rates_effective_on_connection(
                &mut transaction,
                tenant_id,
                &[machine],
                request.work_date,
            )
            .await
            .map_err(map_database_error)?
            .get(&machine)
            .map(|rate| {
                (
                    rate.rate_id.0,
                    [
                        rate.hourly_rate,
                        rate.depreciation_per_hour,
                        rate.energy_per_hour,
                        rate.maintenance_per_hour,
                    ],
                )
            }),
        ),
    };
    let work_date = request.work_date.to_string();
    match (request.resource, rate) {
        (TimeResource::Employee(employee), RateSnapshot::Labor(rate)) => {
            sqlx::query(
                "INSERT INTO production_labor_entries (id, tenant_id, order_id, \
                 idempotency_key, operation_id, employee_id, work_center_id, hours, work_date, \
                 is_rework, labor_rate_id, hourly_rate, recorded_by_user_id) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9::date, $10, $11, $12, $13)",
            )
            .bind(request.id)
            .bind(tenant_id.0)
            .bind(request.order_id.0)
            .bind(request.idempotency_key)
            .bind(request.operation_id.0)
            .bind(employee.0)
            .bind(center.0)
            .bind(request.hours.value())
            .bind(&work_date)
            .bind(request.is_rework)
            .bind(rate.map(|(id, _)| id))
            .bind(rate.map(|(_, hourly)| hourly))
            .bind(actor_user_id.0)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        }
        (TimeResource::Machine(machine), RateSnapshot::Machine(rate)) => {
            sqlx::query(
                "INSERT INTO production_machine_entries (id, tenant_id, order_id, \
                 idempotency_key, operation_id, machine_id, work_center_id, hours, work_date, \
                 is_rework, machine_rate_id, hourly_rate, depreciation_rate, energy_rate, \
                 maintenance_rate, recorded_by_user_id) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9::date, $10, $11, $12, $13, $14, \
                 $15, $16)",
            )
            .bind(request.id)
            .bind(tenant_id.0)
            .bind(request.order_id.0)
            .bind(request.idempotency_key)
            .bind(request.operation_id.0)
            .bind(machine.0)
            .bind(center.0)
            .bind(request.hours.value())
            .bind(&work_date)
            .bind(request.is_rework)
            .bind(rate.map(|(id, _)| id))
            .bind(rate.map(|(_, parts)| parts[0]))
            .bind(rate.map(|(_, parts)| parts[1]))
            .bind(rate.map(|(_, parts)| parts[2]))
            .bind(rate.map(|(_, parts)| parts[3]))
            .bind(actor_user_id.0)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        }
        _ => return Err(ProductionRepositoryError::Storage),
    }
    audit(
        &mut transaction,
        tenant_id,
        actor_user_id,
        kind,
        "recorded",
        request.id,
    )
    .await?;
    let created = fetch_entry(&mut transaction, tenant_id, kind, "id = $2", request.id).await?;
    transaction.commit().await.map_err(map_database_error)?;
    match created {
        Some(ProductionEntryRecord::Labor(record) | ProductionEntryRecord::Machine(record)) => {
            Ok(record)
        }
        _ => Err(ProductionRepositoryError::Storage),
    }
}

/// Advisory lock da chave e replay: devolve o apontamento original quando a chave já existe.
async fn replay(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    kind: EntryKind,
    idempotency_key: Uuid,
) -> Result<Option<ProductionEntryRecord>, ProductionRepositoryError> {
    lock_scope(
        connection,
        format!(
            "{}:production:{}:{idempotency_key}",
            tenant_id.0,
            kind.key()
        ),
    )
    .await?;
    fetch_entry(
        connection,
        tenant_id,
        kind,
        "idempotency_key = $2",
        idempotency_key,
    )
    .await
}

fn reused() -> ProductionRepositoryError {
    ProductionRepositoryError::Conflict(ConflictKind::IdempotencyKeyReused)
}

pub(super) async fn record_material_loss(
    pool: &PgPool,
    tenant_id: TenantId,
    request: &NewMaterialLoss,
    actor_user_id: UserId,
) -> Result<MaterialLossRecord, ProductionRepositoryError> {
    let kind = EntryKind::MaterialLoss;
    let mut transaction = pool.begin().await.map_err(map_database_error)?;
    if let Some(existing) =
        replay(&mut transaction, tenant_id, kind, request.idempotency_key).await?
    {
        transaction.commit().await.map_err(map_database_error)?;
        return match existing {
            ProductionEntryRecord::MaterialLoss(existing) if request.matches(&existing) => {
                Ok(existing)
            }
            _ => Err(reused()),
        };
    }
    let record = locked_order(&mut transaction, tenant_id, request.order_id).await?;
    let (quantity, active) = material_quantity(
        &mut transaction,
        tenant_id,
        request.material_id,
        request.quantity,
        request.unit,
    )
    .await?;
    record.order.ensure_in_progress().map_err(domain)?;
    if !active {
        return Err(inactive());
    }
    let movement_id = record_production_loss_on_connection(
        &mut transaction,
        tenant_id,
        actor_user_id,
        request.id,
        &stock_input(request.material_id, quantity),
    )
    .await
    .map_err(stock_error)?;
    sqlx::query(
        "INSERT INTO production_material_losses (id, tenant_id, order_id, idempotency_key, \
         material_id, input_quantity, unit_code, base_quantity, reason, movement_id, \
         recorded_by_user_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(request.id)
    .bind(tenant_id.0)
    .bind(request.order_id.0)
    .bind(request.idempotency_key)
    .bind(request.material_id.0)
    .bind(quantity.input_quantity())
    .bind(quantity.input_unit().code())
    .bind(quantity.base_quantity())
    .bind(request.reason.as_str())
    .bind(movement_id)
    .bind(actor_user_id.0)
    .execute(&mut *transaction)
    .await
    .map_err(map_database_error)?;
    audit(
        &mut transaction,
        tenant_id,
        actor_user_id,
        kind,
        "recorded",
        request.id,
    )
    .await?;
    let created = fetch_entry(&mut transaction, tenant_id, kind, "id = $2", request.id).await?;
    transaction.commit().await.map_err(map_database_error)?;
    match created {
        Some(ProductionEntryRecord::MaterialLoss(record)) => Ok(record),
        _ => Err(ProductionRepositoryError::Storage),
    }
}

pub(super) async fn record_scrap_entry(
    pool: &PgPool,
    tenant_id: TenantId,
    request: &NewScrapEntry,
    actor_user_id: UserId,
) -> Result<ScrapEntryRecord, ProductionRepositoryError> {
    let kind = EntryKind::Scrap;
    let mut transaction = pool.begin().await.map_err(map_database_error)?;
    if let Some(existing) =
        replay(&mut transaction, tenant_id, kind, request.idempotency_key).await?
    {
        transaction.commit().await.map_err(map_database_error)?;
        return match existing {
            ProductionEntryRecord::Scrap(existing) if request.matches(&existing) => Ok(existing),
            _ => Err(reused()),
        };
    }
    let record = locked_order(&mut transaction, tenant_id, request.order_id).await?;
    if let Some(operation) = request.operation_id
        && !record.operation_ids.contains(&operation)
    {
        return Err(ProductionRepositoryError::NotFound);
    }
    record.order.ensure_in_progress().map_err(domain)?;
    sqlx::query(
        "INSERT INTO production_scrap_entries (id, tenant_id, order_id, idempotency_key, \
         operation_id, quantity, reason, recorded_by_user_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(request.id)
    .bind(tenant_id.0)
    .bind(request.order_id.0)
    .bind(request.idempotency_key)
    .bind(request.operation_id.map(|operation| operation.0))
    .bind(i32::try_from(request.quantity.value()).map_err(corrupt)?)
    .bind(request.reason.as_str())
    .bind(actor_user_id.0)
    .execute(&mut *transaction)
    .await
    .map_err(map_database_error)?;
    audit(
        &mut transaction,
        tenant_id,
        actor_user_id,
        kind,
        "recorded",
        request.id,
    )
    .await?;
    let created = fetch_entry(&mut transaction, tenant_id, kind, "id = $2", request.id).await?;
    transaction.commit().await.map_err(map_database_error)?;
    match created {
        Some(ProductionEntryRecord::Scrap(record)) => Ok(record),
        _ => Err(ProductionRepositoryError::Storage),
    }
}
