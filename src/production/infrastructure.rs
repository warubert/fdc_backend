//! Persistência PostgreSQL do contexto Production (ADR-023). Variante, versão vigente da ficha,
//! unidades-base, estado de materiais, centros e máquinas, custo padrão vigente e reservas são
//! lidos ou gravados só pelos adapters `*_on_connection` dos contextos donos (research R2); a
//! auditoria usa `record_audit_event_on_connection` do Identity, na mesma transação da mutação.
//! Production nunca escreve em tabelas de outro contexto.

use super::{
    CancellationReason, CivilDate, ClosingNote, CompletionReason, ExecutionReason, OperationStatus,
    OperationTransition, OrderNote, OrderNumber, OrderQuantity, OrderTerms, PlannedMaterial,
    PlannedOperation, ProductionError, ProductionOperationId, ProductionOrder, ProductionOrderId,
    ProductionOrderStatus, SourceItem, SourceOperation, SpecificationRef, SpecificationSource,
    StandardCostRef, TransitionOutcome,
    application::{
        ActorStamp, AvailabilitySourceLine, ClosingRecord, CompletionRecord, ConflictKind,
        EntryKind, EntryPage, MaterialConsumptionRecord, NewEntryReversal, NewMaterialConsumption,
        NewProductionOrder, NewTimeEntry, OperationExecution, OrderAvailabilitySource, OrderFilter,
        ProductionEntryRecord, ProductionOrderRecord, ProductionOrderSummaryRecord,
        ProductionRepository, ProductionRepositoryError, TimeEntryRecord,
    },
};

mod completion;
pub(crate) use completion::order_cost_facts_on_connection;
mod entries;
mod execution;

use super::application::{
    MaterialLossRecord, MaterialUsageSource, NewMaterialLoss, NewOutputReversal,
    NewProductionOutput, NewScrapEntry, OutputPage, OutputReportPage, ProductionOutputRecord,
    ScrapEntryRecord,
};
use crate::{
    catalog::{VariantId, VariantStatus, infrastructure::variant_status_on_connection},
    costing::infrastructure::current_standard_cost_id_on_connection,
    engineering::{
        ItemKind, SpecificationVersionId,
        infrastructure::{CurrentSpecification, current_specification_on_connection},
    },
    identity::{TenantId, UserId, infrastructure::record_audit_event_on_connection},
    inventory::{
        reservation::ReservationOrigin,
        reservation_infrastructure::{
            material_availability_on_connection, release_reservations_on_connection,
            reservations_by_origin_on_connection, reserve_materials_on_connection,
        },
    },
    materials::{
        MaterialId, UnitOfMeasure,
        infrastructure::{lock_material_active_on_connection, material_base_units_on_connection},
    },
    resources::{
        MachineId, ResourceStatus, WorkCenterId,
        infrastructure::{machine_profile_on_connection, work_center_status_on_connection},
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use uuid::Uuid;

const ENTITY_TYPE: &str = "production_order";
const ACTION_CREATED: &str = "production.order.created";
const ACTION_UPDATED: &str = "production.order.updated";
const ACTION_SPECIFICATION_REFRESHED: &str = "production.order.specification_refreshed";
const ACTION_PLANNED: &str = "production.order.planned";
const ACTION_RELEASED: &str = "production.order.released";
const ACTION_CANCELLED: &str = "production.order.cancelled";

/// Colunas da ordem, com instantes em UTC (ISO 8601) e datas `AAAA-MM-DD`.
const ORDER_COLUMNS: &str = "id, number, variant_id, specification_version_id, \
    specification_version_number, quantity, to_char(due_date, 'YYYY-MM-DD') AS due_date, note, \
    status, revision, standard_cost_id, created_by_user_id, \
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, \
    planned_by_user_id, \
    to_char(planned_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS planned_at, \
    released_by_user_id, \
    to_char(released_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS released_at, \
    cancelled_by_user_id, \
    to_char(cancelled_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS cancelled_at, \
    cancellation_reason, started_by_user_id, \
    to_char(started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS started_at, \
    completed_by_user_id, \
    to_char(completed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS completed_at, \
    good_quantity, completion_reason, closed_by_user_id, \
    to_char(closed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS closed_at, \
    closing_note, \
    (SELECT COALESCE(sum(quantity), 0)::int8 FROM production_outputs AS output \
     WHERE output.tenant_id = production_orders.tenant_id \
       AND output.order_id = production_orders.id AND output.reversed_at IS NULL) \
        AS delivered_quantity, \
    (SELECT COALESCE(sum(quantity), 0)::int8 FROM production_scrap_entries AS scrap \
     WHERE scrap.tenant_id = production_orders.tenant_id \
       AND scrap.order_id = production_orders.id AND scrap.reversed_at IS NULL) \
        AS scrapped_quantity";

/// Instante UTC em ISO 8601 a partir de uma coluna `timestamptz`.
macro_rules! utc {
    ($column:literal) => {
        concat!(
            "to_char(",
            $column,
            " AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS ",
            $column
        )
    };
}
pub(super) use utc;

#[derive(Clone)]
pub struct PgProductionRepository {
    pool: PgPool,
}

impl PgProductionRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Traduz violações de constraint para os conflitos do contrato; qualquer outra falha vira
/// `Storage`, sem expor SQL nem valores.
fn map_database_error(error: sqlx::Error) -> ProductionRepositoryError {
    let Some(database_error) = error.as_database_error() else {
        return ProductionRepositoryError::Storage;
    };
    match (
        database_error.code().as_deref(),
        database_error.constraint(),
    ) {
        (Some("23505"), Some("production_orders_tenant_idempotency_unique")) => {
            ProductionRepositoryError::Conflict(ConflictKind::IdempotencyKeyReused)
        }
        _ => ProductionRepositoryError::Storage,
    }
}

fn corrupt<T>(_: T) -> ProductionRepositoryError {
    ProductionRepositoryError::Storage
}

fn domain(error: ProductionError) -> ProductionRepositoryError {
    ProductionRepositoryError::Domain(error)
}

fn to_i32(value: u32) -> Result<i32, ProductionRepositoryError> {
    i32::try_from(value).map_err(corrupt)
}

fn to_u32(value: i32) -> Result<u32, ProductionRepositoryError> {
    u32::try_from(value).map_err(corrupt)
}

/// Data civil para o PostgreSQL (`DATE` via texto, sem dependência de crate de datas).
fn date_text(date: Option<CivilDate>) -> Option<String> {
    date.map(|date| date.to_string())
}

fn stamp(
    row: &PgRow,
    user_column: &str,
    at_column: &str,
) -> Result<Option<ActorStamp>, ProductionRepositoryError> {
    let user: Option<Uuid> = row.try_get(user_column).map_err(corrupt)?;
    let at: Option<String> = row.try_get(at_column).map_err(corrupt)?;
    Ok(match (user, at) {
        (Some(user_id), Some(at)) => Some(ActorStamp {
            user_id: UserId(user_id),
            at,
        }),
        _ => None,
    })
}

/// Ordem sem snapshot e autoria, a partir de uma linha com `ORDER_COLUMNS`.
struct OrderRow {
    order: ProductionOrder,
    created: ActorStamp,
    planned: Option<ActorStamp>,
    released: Option<ActorStamp>,
    cancelled: Option<ActorStamp>,
    started: Option<ActorStamp>,
    completion: Option<CompletionRecord>,
    closing: Option<ClosingRecord>,
    good_quantity: u32,
    scrap_quantity: u32,
}

/// Soma não negativa de quantidades inteiras de apontamentos.
fn sum_quantity(row: &PgRow, column: &str) -> Result<u32, ProductionRepositoryError> {
    let value: i64 = row.try_get(column).map_err(corrupt)?;
    u32::try_from(value).map_err(corrupt)
}

fn parse_completion(row: &PgRow) -> Result<Option<CompletionRecord>, ProductionRepositoryError> {
    let Some(completed) = stamp(row, "completed_by_user_id", "completed_at")? else {
        return Ok(None);
    };
    let good: Option<i32> = row.try_get("good_quantity").map_err(corrupt)?;
    let reason: Option<String> = row.try_get("completion_reason").map_err(corrupt)?;
    Ok(Some(CompletionRecord {
        completed,
        good_quantity: to_u32(good.ok_or(ProductionRepositoryError::Storage)?)?,
        reason: reason
            .as_deref()
            .map(CompletionReason::new)
            .transpose()
            .map_err(corrupt)?,
    }))
}

fn parse_closing(row: &PgRow) -> Result<Option<ClosingRecord>, ProductionRepositoryError> {
    let Some(closed) = stamp(row, "closed_by_user_id", "closed_at")? else {
        return Ok(None);
    };
    let note: Option<String> = row.try_get("closing_note").map_err(corrupt)?;
    Ok(Some(ClosingRecord {
        closed,
        note: note
            .as_deref()
            .map(ClosingNote::new)
            .transpose()
            .map_err(corrupt)?,
    }))
}

fn parse_order(row: &PgRow) -> Result<OrderRow, ProductionRepositoryError> {
    let number: i32 = row.try_get("number").map_err(corrupt)?;
    let quantity: i32 = row.try_get("quantity").map_err(corrupt)?;
    let due_date: Option<String> = row.try_get("due_date").map_err(corrupt)?;
    let note: Option<String> = row.try_get("note").map_err(corrupt)?;
    let status: String = row.try_get("status").map_err(corrupt)?;
    let revision: i32 = row.try_get("revision").map_err(corrupt)?;
    let version_number: i32 = row
        .try_get("specification_version_number")
        .map_err(corrupt)?;
    let standard_cost_id: Option<Uuid> = row.try_get("standard_cost_id").map_err(corrupt)?;
    let reason: Option<String> = row.try_get("cancellation_reason").map_err(corrupt)?;
    let created = stamp(row, "created_by_user_id", "created_at")?
        .ok_or(ProductionRepositoryError::Storage)?;
    let order = ProductionOrder {
        id: ProductionOrderId(row.try_get("id").map_err(corrupt)?),
        number: OrderNumber::new(to_u32(number)?).map_err(corrupt)?,
        variant_id: VariantId(row.try_get("variant_id").map_err(corrupt)?),
        quantity: OrderQuantity::new(to_u32(quantity)?).map_err(corrupt)?,
        due_date: due_date
            .as_deref()
            .map(CivilDate::parse)
            .transpose()
            .map_err(corrupt)?,
        note: note
            .as_deref()
            .map(OrderNote::new)
            .transpose()
            .map_err(corrupt)?,
        specification_version_id: SpecificationVersionId(
            row.try_get("specification_version_id").map_err(corrupt)?,
        ),
        specification_version_number: to_u32(version_number)?,
        revision: to_u32(revision)?,
        status: ProductionOrderStatus::from_key(&status)
            .ok_or(ProductionRepositoryError::Storage)?,
        materials: Vec::new(),
        operations: Vec::new(),
        standard_cost_id: standard_cost_id.map(StandardCostRef),
        cancellation_reason: reason
            .as_deref()
            .map(CancellationReason::new)
            .transpose()
            .map_err(corrupt)?,
    };
    let cancelled = stamp(row, "cancelled_by_user_id", "cancelled_at")?;
    Ok(OrderRow {
        order,
        created,
        planned: stamp(row, "planned_by_user_id", "planned_at")?,
        released: stamp(row, "released_by_user_id", "released_at")?,
        cancelled,
        started: stamp(row, "started_by_user_id", "started_at")?,
        completion: parse_completion(row)?,
        closing: parse_closing(row)?,
        good_quantity: sum_quantity(row, "delivered_quantity")?,
        scrap_quantity: sum_quantity(row, "scrapped_quantity")?,
    })
}

fn parse_summary(row: &PgRow) -> Result<ProductionOrderSummaryRecord, ProductionRepositoryError> {
    let number: i32 = row.try_get("number").map_err(corrupt)?;
    let quantity: i32 = row.try_get("quantity").map_err(corrupt)?;
    let due_date: Option<String> = row.try_get("due_date").map_err(corrupt)?;
    let status: String = row.try_get("status").map_err(corrupt)?;
    let version_number: i32 = row
        .try_get("specification_version_number")
        .map_err(corrupt)?;
    Ok(ProductionOrderSummaryRecord {
        id: ProductionOrderId(row.try_get("id").map_err(corrupt)?),
        number: to_u32(number)?,
        variant_id: VariantId(row.try_get("variant_id").map_err(corrupt)?),
        quantity: to_u32(quantity)?,
        due_date: due_date
            .as_deref()
            .map(CivilDate::parse)
            .transpose()
            .map_err(corrupt)?,
        status: ProductionOrderStatus::from_key(&status)
            .ok_or(ProductionRepositoryError::Storage)?,
        specification_version_id: SpecificationVersionId(
            row.try_get("specification_version_id").map_err(corrupt)?,
        ),
        specification_version_number: to_u32(version_number)?,
        created_at: row.try_get("created_at").map_err(corrupt)?,
    })
}

fn parse_material(row: &PgRow) -> Result<PlannedMaterial, ProductionRepositoryError> {
    let position: i32 = row.try_get("position").map_err(corrupt)?;
    let kind: String = row.try_get("kind").map_err(corrupt)?;
    let unit: String = row.try_get("base_unit_code").map_err(corrupt)?;
    let base_quantity: Decimal = row.try_get("base_quantity").map_err(corrupt)?;
    let loss: Decimal = row.try_get("planned_loss_percent").map_err(corrupt)?;
    let required: Decimal = row.try_get("required_quantity").map_err(corrupt)?;
    Ok(PlannedMaterial {
        position: u16::try_from(position).map_err(corrupt)?,
        material_id: MaterialId(row.try_get("material_id").map_err(corrupt)?),
        kind: ItemKind::from_key(&kind).ok_or(ProductionRepositoryError::Storage)?,
        base_quantity: base_quantity.normalize(),
        base_unit: UnitOfMeasure::from_code(&unit).ok_or(ProductionRepositoryError::Storage)?,
        planned_loss_percent: loss.normalize(),
        required_quantity: required.normalize(),
    })
}

fn parse_operation(
    row: &PgRow,
) -> Result<
    (
        ProductionOperationId,
        (PlannedOperation, OperationExecution),
    ),
    ProductionRepositoryError,
> {
    let sequence: i32 = row.try_get("sequence").map_err(corrupt)?;
    let status: String = row.try_get("status").map_err(corrupt)?;
    let machine: Option<Uuid> = row.try_get("machine_id").map_err(corrupt)?;
    let setup: Decimal = row.try_get("setup_minutes").map_err(corrupt)?;
    let per_unit: Decimal = row.try_get("per_unit_minutes").map_err(corrupt)?;
    let planned: Decimal = row.try_get("planned_minutes").map_err(corrupt)?;
    Ok((
        ProductionOperationId(row.try_get("id").map_err(corrupt)?),
        (
            PlannedOperation {
                sequence: to_u32(sequence)?,
                name: row.try_get("name").map_err(corrupt)?,
                work_center_id: WorkCenterId(row.try_get("work_center_id").map_err(corrupt)?),
                machine_id: machine.map(MachineId),
                setup_minutes: setup.normalize(),
                per_unit_minutes: per_unit.normalize(),
                planned_minutes: planned.normalize(),
                status: OperationStatus::from_key(&status)
                    .ok_or(ProductionRepositoryError::Storage)?,
            },
            OperationExecution {
                started: stamp(row, "started_by_user_id", "started_at")?,
                completed: stamp(row, "completed_by_user_id", "completed_at")?,
                status_changed: stamp(row, "status_changed_by_user_id", "status_changed_at")?,
            },
        ),
    ))
}

/// Ordem completa do tenant (snapshot, operações e reservas em lote); `FOR UPDATE` na linha da
/// ordem quando `lock` é verdadeiro. `None` quando a ordem não existe no tenant.
async fn load_order(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: ProductionOrderId,
    lock: bool,
) -> Result<Option<ProductionOrderRecord>, ProductionRepositoryError> {
    let suffix = if lock { " FOR UPDATE" } else { "" };
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ORDER_COLUMNS} FROM production_orders \
         WHERE tenant_id = $1 AND id = $2{suffix}"
    )))
    .bind(tenant_id.0)
    .bind(order_id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let parsed = parse_order(&row)?;
    let materials = sqlx::query(
        "SELECT position, material_id, kind, base_quantity, base_unit_code, \
         planned_loss_percent, required_quantity FROM production_order_materials \
         WHERE tenant_id = $1 AND order_id = $2 ORDER BY position",
    )
    .bind(tenant_id.0)
    .bind(order_id.0)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?
    .iter()
    .map(parse_material)
    .collect::<Result<Vec<_>, _>>()?;
    let operations = sqlx::query(concat!(
        "SELECT id, sequence, name, work_center_id, machine_id, setup_minutes, \
         per_unit_minutes, planned_minutes, status, started_by_user_id, ",
        utc!("started_at"),
        ", completed_by_user_id, ",
        utc!("completed_at"),
        ", status_changed_by_user_id, ",
        utc!("status_changed_at"),
        " FROM production_order_operations \
         WHERE tenant_id = $1 AND order_id = $2 ORDER BY sequence",
    ))
    .bind(tenant_id.0)
    .bind(order_id.0)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?
    .iter()
    .map(parse_operation)
    .collect::<Result<Vec<_>, _>>()?;
    let reservations = reservations_by_origin_on_connection(
        connection,
        tenant_id,
        ReservationOrigin::ProductionOrder(order_id.0),
    )
    .await
    .map_err(map_database_error)?;
    let pauses = execution::order_pauses(connection, tenant_id, order_id).await?;
    let mut order = parsed.order;
    order.materials = materials;
    let (operation_ids, operations): (Vec<_>, Vec<_>) = operations.into_iter().unzip();
    let (operations, operation_execution): (Vec<_>, Vec<_>) = operations.into_iter().unzip();
    order.operations = operations;
    Ok(Some(ProductionOrderRecord {
        order,
        operation_ids,
        reservations,
        created: parsed.created,
        planned: parsed.planned,
        released: parsed.released,
        cancelled: parsed.cancelled,
        started: parsed.started,
        pauses,
        operation_execution,
        completion: parsed.completion,
        closing: parsed.closing,
        good_quantity: parsed.good_quantity,
        scrap_quantity: parsed.scrap_quantity,
    }))
}

async fn locked_order(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: ProductionOrderId,
) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
    load_order(connection, tenant_id, order_id, true)
        .await?
        .ok_or(ProductionRepositoryError::NotFound)
}

async fn reload(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: ProductionOrderId,
) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
    load_order(connection, tenant_id, order_id, false)
        .await?
        .ok_or(ProductionRepositoryError::Storage)
}

/// Estado da variante (`FOR SHARE`); a FK da ordem garante a existência.
async fn order_variant_status(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
) -> Result<VariantStatus, ProductionRepositoryError> {
    variant_status_on_connection(connection, tenant_id, variant_id)
        .await
        .map_err(map_database_error)?
        .ok_or(ProductionRepositoryError::Storage)
}

async fn current_specification(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
) -> Result<Option<CurrentSpecification>, ProductionRepositoryError> {
    current_specification_on_connection(connection, tenant_id, variant_id)
        .await
        .map_err(map_database_error)
}

fn specification_ref(current: &CurrentSpecification) -> SpecificationRef {
    SpecificationRef {
        version_id: current.version_id,
        version_number: current.version_number,
    }
}

/// Fonte do snapshot: itens e operações da versão vigente com a unidade-base de cada material.
async fn specification_source(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    current: CurrentSpecification,
) -> Result<SpecificationSource, ProductionRepositoryError> {
    let material_ids: Vec<MaterialId> = current.items.iter().map(|item| item.material_id).collect();
    let units = material_base_units_on_connection(connection, tenant_id, &material_ids)
        .await
        .map_err(map_database_error)?;
    let items = current
        .items
        .into_iter()
        .map(|item| {
            Ok(SourceItem {
                position: item.position,
                material_id: item.material_id,
                kind: item.kind,
                base_quantity: item.base_quantity,
                base_unit: *units
                    .get(&item.material_id)
                    .ok_or(ProductionRepositoryError::Storage)?,
                planned_loss_percent: item.planned_loss_percent,
            })
        })
        .collect::<Result<Vec<_>, ProductionRepositoryError>>()?;
    let operations = current
        .operations
        .into_iter()
        .map(|operation| SourceOperation {
            sequence: u32::from(operation.sequence),
            name: operation.name,
            work_center_id: operation.work_center_id,
            machine_id: operation.machine_id,
            setup_minutes: operation.setup_minutes,
            per_unit_minutes: operation.run_minutes_per_unit,
        })
        .collect();
    Ok(SpecificationSource {
        version_id: current.version_id,
        version_number: current.version_number,
        items,
        operations,
    })
}

async fn record_audit(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor_user_id: UserId,
    action: &str,
    order_id: ProductionOrderId,
) -> Result<(), ProductionRepositoryError> {
    record_audit_event_on_connection(
        connection,
        tenant_id,
        actor_user_id,
        action,
        ENTITY_TYPE,
        order_id.0,
    )
    .await
    .map_err(map_database_error)
}

/// Grava os campos editáveis e de especificação de um rascunho já validado pelo domínio.
async fn update_draft_row(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order: &ProductionOrder,
) -> Result<(), ProductionRepositoryError> {
    sqlx::query(
        "UPDATE production_orders SET quantity = $3, due_date = $4::date, note = $5, \
         specification_version_id = $6, specification_version_number = $7, revision = $8, \
         updated_at = clock_timestamp() \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.0)
    .bind(order.id.0)
    .bind(to_i32(order.quantity.value())?)
    .bind(date_text(order.due_date))
    .bind(order.note.as_ref().map(OrderNote::as_str))
    .bind(order.specification_version_id.0)
    .bind(to_i32(order.specification_version_number)?)
    .bind(to_i32(order.revision)?)
    .execute(&mut *connection)
    .await
    .map_err(map_database_error)?;
    Ok(())
}

/// Transação de leitura com uma única fotografia (ordem, snapshot e reservas coerentes).
async fn read_snapshot(
    pool: &PgPool,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, ProductionRepositoryError> {
    let mut transaction = pool.begin().await.map_err(map_database_error)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
    Ok(transaction)
}

/// Materiais, centros e máquinas do snapshot precisam estar ativos na liberação; cada linha é
/// travada `FOR SHARE` (materiais em ordem de id) até o fim da transação (research R10).
async fn ensure_active_references(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order: &ProductionOrder,
) -> Result<(), ProductionRepositoryError> {
    let inactive = ProductionRepositoryError::Conflict(ConflictKind::InactiveReference);
    let mut materials: Vec<MaterialId> = order
        .materials
        .iter()
        .map(|material| material.material_id)
        .collect();
    materials.sort_by_key(|material| material.0);
    for material in materials {
        if lock_material_active_on_connection(connection, tenant_id, material)
            .await
            .map_err(map_database_error)?
            != Some(true)
        {
            return Err(inactive);
        }
    }
    let mut centers: Vec<WorkCenterId> = order
        .operations
        .iter()
        .map(|operation| operation.work_center_id)
        .collect();
    centers.sort_by_key(|center| center.0);
    centers.dedup();
    for center in centers {
        if work_center_status_on_connection(connection, tenant_id, center)
            .await
            .map_err(map_database_error)?
            != Some(ResourceStatus::Active)
        {
            return Err(inactive);
        }
    }
    let mut machines: Vec<MachineId> = order
        .operations
        .iter()
        .filter_map(|operation| operation.machine_id)
        .collect();
    machines.sort_by_key(|machine| machine.0);
    machines.dedup();
    for machine in machines {
        let profile = machine_profile_on_connection(connection, tenant_id, machine)
            .await
            .map_err(map_database_error)?;
        if profile.map(|profile| profile.status) != Some(ResourceStatus::Active) {
            return Err(inactive);
        }
    }
    Ok(())
}

#[async_trait]
impl ProductionRepository for PgProductionRepository {
    async fn record_output(
        &self,
        tenant_id: TenantId,
        request: &NewProductionOutput,
        actor_user_id: UserId,
    ) -> Result<ProductionOutputRecord, ProductionRepositoryError> {
        completion::record_output(&self.pool, tenant_id, request, actor_user_id).await
    }

    async fn reverse_output(
        &self,
        tenant_id: TenantId,
        request: &NewOutputReversal,
        actor_user_id: UserId,
    ) -> Result<ProductionOutputRecord, ProductionRepositoryError> {
        completion::reverse_output(&self.pool, tenant_id, request, actor_user_id).await
    }

    async fn list_outputs(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        page: EntryPage,
    ) -> Result<OutputPage, ProductionRepositoryError> {
        completion::list_outputs(&self.pool, tenant_id, order_id, page).await
    }

    async fn complete_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        reason: &CompletionReason,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        completion::complete_order(&self.pool, tenant_id, order_id, reason, actor_user_id).await
    }

    async fn output_report(
        &self,
        tenant_id: TenantId,
        period: crate::resources::ReportPeriod,
        variant_id: Option<VariantId>,
        limit: u32,
        offset: u32,
    ) -> Result<OutputReportPage, ProductionRepositoryError> {
        completion::output_report(&self.pool, tenant_id, period, variant_id, limit, offset).await
    }

    async fn close_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        note: Option<&ClosingNote>,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        completion::close_order(&self.pool, tenant_id, order_id, note, actor_user_id).await
    }

    async fn create_order(
        &self,
        tenant_id: TenantId,
        request: &NewProductionOrder,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let scope = format!(
            "{}:production_order:{}",
            tenant_id.0, request.idempotency_key
        );
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(scope)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        let existing: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM production_orders WHERE tenant_id = $1 AND idempotency_key = $2",
        )
        .bind(tenant_id.0)
        .bind(request.idempotency_key)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        if let Some(existing) = existing {
            let record = reload(&mut transaction, tenant_id, ProductionOrderId(existing)).await?;
            transaction.commit().await.map_err(map_database_error)?;
            return if request.matches(&record.order) {
                Ok(record)
            } else {
                Err(ProductionRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                ))
            };
        }

        match variant_status_on_connection(&mut transaction, tenant_id, request.variant_id)
            .await
            .map_err(map_database_error)?
        {
            None => return Err(ProductionRepositoryError::NotFound),
            Some(VariantStatus::Archived) => {
                return Err(ProductionRepositoryError::Conflict(
                    ConflictKind::ArchivedVariant,
                ));
            }
            Some(VariantStatus::Active) => {}
        }
        let current = current_specification(&mut transaction, tenant_id, request.variant_id)
            .await?
            .ok_or(ProductionRepositoryError::Conflict(
                ConflictKind::NoCurrentSpecification,
            ))?;

        sqlx::query(
            "INSERT INTO production_order_counters (tenant_id, next_number) VALUES ($1, 1) \
             ON CONFLICT (tenant_id) DO NOTHING",
        )
        .bind(tenant_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        let number: i32 = sqlx::query_scalar(
            "UPDATE production_order_counters SET next_number = next_number + 1 \
             WHERE tenant_id = $1 RETURNING next_number - 1",
        )
        .bind(tenant_id.0)
        .fetch_one(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        let order = ProductionOrder::draft(
            request.id,
            OrderNumber::new(to_u32(number)?).map_err(domain)?,
            request.variant_id,
            request.terms.clone(),
            specification_ref(&current),
        );
        sqlx::query(
            "INSERT INTO production_orders (id, tenant_id, number, variant_id, \
             specification_version_id, specification_version_number, quantity, due_date, note, \
             status, revision, idempotency_key, created_by_user_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8::date, $9, $10, $11, $12, $13)",
        )
        .bind(order.id.0)
        .bind(tenant_id.0)
        .bind(number)
        .bind(order.variant_id.0)
        .bind(order.specification_version_id.0)
        .bind(to_i32(order.specification_version_number)?)
        .bind(to_i32(order.quantity.value())?)
        .bind(date_text(order.due_date))
        .bind(order.note.as_ref().map(OrderNote::as_str))
        .bind(order.status.key())
        .bind(to_i32(order.revision)?)
        .bind(request.idempotency_key)
        .bind(actor_user_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        record_audit(
            &mut transaction,
            tenant_id,
            actor_user_id,
            ACTION_CREATED,
            order.id,
        )
        .await?;
        let record = reload(&mut transaction, tenant_id, order.id).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn update_draft(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        expected_revision: u32,
        terms: &OrderTerms,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let mut record = locked_order(&mut transaction, tenant_id, order_id).await?;
        record
            .order
            .edit(expected_revision, terms.clone())
            .map_err(domain)?;
        update_draft_row(&mut transaction, tenant_id, &record.order).await?;
        record_audit(
            &mut transaction,
            tenant_id,
            actor_user_id,
            ACTION_UPDATED,
            order_id,
        )
        .await?;
        let record = reload(&mut transaction, tenant_id, order_id).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn refresh_specification(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        expected_revision: u32,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let mut record = locked_order(&mut transaction, tenant_id, order_id).await?;
        let variant_id = record.order.variant_id;
        let status = order_variant_status(&mut transaction, tenant_id, variant_id).await?;
        let current = current_specification(&mut transaction, tenant_id, variant_id).await?;
        record
            .order
            .refresh_specification(
                expected_revision,
                status,
                current.as_ref().map(specification_ref),
            )
            .map_err(domain)?;
        update_draft_row(&mut transaction, tenant_id, &record.order).await?;
        record_audit(
            &mut transaction,
            tenant_id,
            actor_user_id,
            ACTION_SPECIFICATION_REFRESHED,
            order_id,
        )
        .await?;
        let record = reload(&mut transaction, tenant_id, order_id).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn plan_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        expected_revision: u32,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let mut record = locked_order(&mut transaction, tenant_id, order_id).await?;
        let variant_id = record.order.variant_id;
        let status = order_variant_status(&mut transaction, tenant_id, variant_id).await?;
        let source = match current_specification(&mut transaction, tenant_id, variant_id).await? {
            Some(current) => {
                Some(specification_source(&mut transaction, tenant_id, current).await?)
            }
            None => None,
        };
        record
            .order
            .plan(expected_revision, status, source.as_ref())
            .map_err(domain)?;
        let order = &record.order;
        for material in &order.materials {
            sqlx::query(
                "INSERT INTO production_order_materials (tenant_id, order_id, position, \
                 material_id, kind, base_quantity, base_unit_code, planned_loss_percent, \
                 required_quantity) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            )
            .bind(tenant_id.0)
            .bind(order_id.0)
            .bind(i32::from(material.position))
            .bind(material.material_id.0)
            .bind(material.kind.key())
            .bind(material.base_quantity)
            .bind(material.base_unit.code())
            .bind(material.planned_loss_percent)
            .bind(material.required_quantity)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        }
        for operation in &order.operations {
            sqlx::query(
                "INSERT INTO production_order_operations (id, tenant_id, order_id, sequence, \
                 name, work_center_id, machine_id, setup_minutes, per_unit_minutes, \
                 planned_minutes, status) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            )
            .bind(Uuid::new_v4())
            .bind(tenant_id.0)
            .bind(order_id.0)
            .bind(to_i32(operation.sequence)?)
            .bind(&operation.name)
            .bind(operation.work_center_id.0)
            .bind(operation.machine_id.map(|machine| machine.0))
            .bind(operation.setup_minutes)
            .bind(operation.per_unit_minutes)
            .bind(operation.planned_minutes)
            .bind(operation.status.key())
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        }
        sqlx::query(
            "UPDATE production_orders SET status = $3, revision = $4, \
             specification_version_number = $5, planned_by_user_id = $6, \
             planned_at = clock_timestamp(), updated_at = clock_timestamp() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(order_id.0)
        .bind(order.status.key())
        .bind(to_i32(order.revision)?)
        .bind(to_i32(order.specification_version_number)?)
        .bind(actor_user_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        record_audit(
            &mut transaction,
            tenant_id,
            actor_user_id,
            ACTION_PLANNED,
            order_id,
        )
        .await?;
        let record = reload(&mut transaction, tenant_id, order_id).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn release_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let mut record = locked_order(&mut transaction, tenant_id, order_id).await?;
        if record.order.status == ProductionOrderStatus::Released {
            transaction.commit().await.map_err(map_database_error)?;
            return Ok(record);
        }
        if !record
            .order
            .status
            .can_transition_to(ProductionOrderStatus::Released)
        {
            return Err(domain(ProductionError::InvalidTransition));
        }
        let variant_id = record.order.variant_id;
        if order_variant_status(&mut transaction, tenant_id, variant_id).await?
            == VariantStatus::Archived
        {
            return Err(ProductionRepositoryError::Conflict(
                ConflictKind::ArchivedVariant,
            ));
        }
        ensure_active_references(&mut transaction, tenant_id, &record.order).await?;
        let standard =
            current_standard_cost_id_on_connection(&mut transaction, tenant_id, variant_id)
                .await
                .map_err(map_database_error)?
                .ok_or(ProductionRepositoryError::Conflict(
                    ConflictKind::NoStandardCost,
                ))?;
        let requests: Vec<(MaterialId, Decimal)> = record
            .order
            .materials
            .iter()
            .map(|material| (material.material_id, material.required_quantity))
            .collect();
        if reserve_materials_on_connection(
            &mut transaction,
            tenant_id,
            ReservationOrigin::ProductionOrder(order_id.0),
            actor_user_id,
            &requests,
        )
        .await
        .map_err(map_database_error)?
        .is_err()
        {
            return Err(ProductionRepositoryError::Conflict(
                ConflictKind::InsufficientAvailability,
            ));
        }
        record
            .order
            .release(StandardCostRef(standard.0))
            .map_err(domain)?;
        sqlx::query(
            "UPDATE production_orders SET status = $3, revision = $4, standard_cost_id = $5, \
             released_by_user_id = $6, released_at = clock_timestamp(), \
             updated_at = clock_timestamp() WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(order_id.0)
        .bind(record.order.status.key())
        .bind(to_i32(record.order.revision)?)
        .bind(standard.0)
        .bind(actor_user_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        record_audit(
            &mut transaction,
            tenant_id,
            actor_user_id,
            ACTION_RELEASED,
            order_id,
        )
        .await?;
        let record = reload(&mut transaction, tenant_id, order_id).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn cancel_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        reason: &CancellationReason,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let mut record = locked_order(&mut transaction, tenant_id, order_id).await?;
        if record.order.cancel(reason.clone()).map_err(domain)? == TransitionOutcome::AlreadyInState
        {
            transaction.commit().await.map_err(map_database_error)?;
            return Ok(record);
        }
        release_reservations_on_connection(
            &mut transaction,
            tenant_id,
            ReservationOrigin::ProductionOrder(order_id.0),
            actor_user_id,
            reason.as_str(),
        )
        .await
        .map_err(map_database_error)?;
        sqlx::query(
            "UPDATE production_orders SET status = $3, revision = $4, \
             cancelled_by_user_id = $5, cancelled_at = clock_timestamp(), \
             cancellation_reason = $6, updated_at = clock_timestamp() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(order_id.0)
        .bind(record.order.status.key())
        .bind(to_i32(record.order.revision)?)
        .bind(actor_user_id.0)
        .bind(reason.as_str())
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        record_audit(
            &mut transaction,
            tenant_id,
            actor_user_id,
            ACTION_CANCELLED,
            order_id,
        )
        .await?;
        let record = reload(&mut transaction, tenant_id, order_id).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn get_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        let mut transaction = read_snapshot(&self.pool).await?;
        let record = load_order(&mut transaction, tenant_id, order_id, false)
            .await?
            .ok_or(ProductionRepositoryError::NotFound)?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn list_orders(
        &self,
        tenant_id: TenantId,
        filter: &OrderFilter,
    ) -> Result<Vec<ProductionOrderSummaryRecord>, ProductionRepositoryError> {
        let rows = sqlx::query(
            "SELECT id, number, variant_id, quantity, to_char(due_date, 'YYYY-MM-DD') AS due_date, \
             status, specification_version_id, specification_version_number, \
             to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
                 AS created_at \
             FROM production_orders \
             WHERE tenant_id = $1 \
             AND ($2::text IS NULL OR status = $2) \
             AND ($3::uuid IS NULL OR variant_id = $3) \
             AND ($4::date IS NULL OR due_date >= $4::date) \
             AND ($5::date IS NULL OR due_date <= $5::date) \
             ORDER BY number DESC LIMIT $6 OFFSET $7",
        )
        .bind(tenant_id.0)
        .bind(filter.status.map(ProductionOrderStatus::key))
        .bind(filter.variant_id.map(|variant| variant.0))
        .bind(date_text(filter.due_from))
        .bind(date_text(filter.due_to))
        .bind(i64::from(filter.limit))
        .bind(i64::from(filter.offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_database_error)?;
        rows.iter().map(parse_summary).collect()
    }

    async fn order_availability(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
    ) -> Result<OrderAvailabilitySource, ProductionRepositoryError> {
        let mut transaction = read_snapshot(&self.pool).await?;
        let record = load_order(&mut transaction, tenant_id, order_id, false)
            .await?
            .ok_or(ProductionRepositoryError::NotFound)?;
        let material_ids: Vec<MaterialId> = record
            .order
            .materials
            .iter()
            .map(|material| material.material_id)
            .collect();
        let snapshots = material_availability_on_connection(
            &mut transaction,
            tenant_id,
            &material_ids,
            Some(ReservationOrigin::ProductionOrder(order_id.0)),
        )
        .await
        .map_err(map_database_error)?;
        transaction.commit().await.map_err(map_database_error)?;
        let materials = record
            .order
            .materials
            .iter()
            .map(|material| {
                let snapshot = snapshots
                    .get(&material.material_id)
                    .copied()
                    .unwrap_or_default();
                AvailabilitySourceLine {
                    material_id: material.material_id,
                    required_quantity: material.required_quantity,
                    on_hand: snapshot.on_hand,
                    reserved_total: snapshot.reserved_total,
                    reserved_for_order: snapshot.reserved_for_origin,
                }
            })
            .collect();
        Ok(OrderAvailabilitySource {
            order_id,
            status: record.order.status,
            materials,
        })
    }

    async fn record_material_consumption(
        &self,
        tenant_id: TenantId,
        request: &NewMaterialConsumption,
        actor_user_id: UserId,
    ) -> Result<MaterialConsumptionRecord, ProductionRepositoryError> {
        entries::record_material_consumption(&self.pool, tenant_id, request, actor_user_id).await
    }

    async fn record_material_loss(
        &self,
        tenant_id: TenantId,
        request: &NewMaterialLoss,
        actor_user_id: UserId,
    ) -> Result<MaterialLossRecord, ProductionRepositoryError> {
        entries::record_material_loss(&self.pool, tenant_id, request, actor_user_id).await
    }

    async fn record_scrap_entry(
        &self,
        tenant_id: TenantId,
        request: &NewScrapEntry,
        actor_user_id: UserId,
    ) -> Result<ScrapEntryRecord, ProductionRepositoryError> {
        entries::record_scrap_entry(&self.pool, tenant_id, request, actor_user_id).await
    }

    async fn record_time_entry(
        &self,
        tenant_id: TenantId,
        request: &NewTimeEntry,
        actor_user_id: UserId,
    ) -> Result<TimeEntryRecord, ProductionRepositoryError> {
        entries::record_time_entry(&self.pool, tenant_id, request, actor_user_id).await
    }

    async fn reverse_entry(
        &self,
        tenant_id: TenantId,
        request: &NewEntryReversal,
        actor_user_id: UserId,
    ) -> Result<ProductionEntryRecord, ProductionRepositoryError> {
        entries::reverse_entry(&self.pool, tenant_id, request, actor_user_id).await
    }

    async fn list_entries(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        kind: EntryKind,
        page: EntryPage,
    ) -> Result<Vec<ProductionEntryRecord>, ProductionRepositoryError> {
        entries::list_entries(&self.pool, tenant_id, order_id, kind, page).await
    }

    async fn material_usage(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
    ) -> Result<MaterialUsageSource, ProductionRepositoryError> {
        let mut transaction = read_snapshot(&self.pool).await?;
        let record = load_order(&mut transaction, tenant_id, order_id, false)
            .await?
            .ok_or(ProductionRepositoryError::NotFound)?;
        let source = entries::material_usage(&mut transaction, tenant_id, record).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(source)
    }

    async fn start_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        execution::start_order(&self.pool, tenant_id, order_id, actor_user_id).await
    }

    async fn pause_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        reason: &ExecutionReason,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        execution::pause_order(&self.pool, tenant_id, order_id, reason, actor_user_id).await
    }

    async fn resume_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        execution::resume_order(&self.pool, tenant_id, order_id, actor_user_id).await
    }

    async fn change_operation_status(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        operation_id: ProductionOperationId,
        transition: OperationTransition,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        execution::change_operation_status(
            &self.pool,
            tenant_id,
            order_id,
            operation_id,
            transition,
            actor_user_id,
        )
        .await
    }
}
