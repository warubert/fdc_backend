//! Persistência PostgreSQL do contexto Costing. Variantes, produtos, versões da ficha, custos
//! médios, unidades-base, taxas e preços são lidos só pelos adapters `*_on_connection` dos
//! contextos donos (research R2); a auditoria usa `record_audit_event_on_connection` do
//! Identity, na mesma transação da mutação. Costing nunca escreve em tabelas de outro contexto.

use super::{
    CivilDate, ComponentTotals, CostEstimate, EstimateComposition, EstimateInputs, ItemCostLine,
    ItemInput, ItemKind, MachineRateInput, OperationCostLine, OperationInput, OverheadHourlyRate,
    OverheadLine, OverheadRateEntry, OverheadRateId, OverheadSchedule, RateInput,
    SpecificationInput, StandardCost, StandardCostId, StandardTotals,
    application::{
        ActualCostSource, ConflictKind, CostingRepository, CostingRepositoryError, NewOverheadRate,
        NewStandardCost, OrderCostReportRow, OverheadRateRecord, PriceRecord, ProductCostSources,
        ReportPage, StandardCostRecord, StandardCostSummaryRecord, VariantCostReportRow,
        VariantCostSource,
    },
    direct_labor_hours,
};
use crate::{
    catalog::{
        ProductId, VariantId, VariantStatus,
        infrastructure::{product_variants_on_connection, variant_cost_profile_on_connection},
    },
    engineering::{
        SpecificationVersionId,
        infrastructure::{
            CurrentSpecification, current_specification_on_connection,
            current_specifications_on_connection,
        },
    },
    identity::{TenantId, UserId, infrastructure::record_audit_event_on_connection},
    inventory::valuation_infrastructure::material_average_costs_on_connection,
    materials::{MaterialId, UnitOfMeasure, infrastructure::material_base_units_on_connection},
    pricing::infrastructure::{current_price_on_connection, current_prices_on_connection},
    resources::{
        LaborRateId, MachineId, MachineRateId, ReportPeriod, WorkCenterId,
        infrastructure::{
            EffectiveLaborRate, EffectiveMachineRate, labor_rates_effective_on_connection,
            machine_rates_effective_on_connection,
        },
    },
};
use async_trait::async_trait;

mod actual;
pub(crate) use actual::freeze_actual_cost_on_connection;
use rust_decimal::Decimal;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Clone)]
pub struct PgCostingRepository {
    pool: PgPool,
}

impl PgCostingRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Custo padrão vigente da variante do tenant (só o identificador, sem valores), lido na
/// transação de quem chama, sem lock (porta de leitura para Production, ADR-023); `None` quando
/// a variante não tem padrão fixado.
pub(crate) async fn current_standard_cost_id_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
) -> Result<Option<StandardCostId>, sqlx::Error> {
    let current: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT current_standard_cost_id FROM costing_variant_cost_headers \
         WHERE tenant_id = $1 AND variant_id = $2",
    )
    .bind(tenant_id.0)
    .bind(variant_id.0)
    .fetch_optional(&mut *connection)
    .await?;
    Ok(current.flatten().map(StandardCostId))
}

/// Custo padrão unitário total de um snapshot do tenant (6 casas), lido na transação de quem
/// chama (porta de leitura para a entrada de acabado de Production, research R6); `None` quando
/// o snapshot não existe na loja.
pub(crate) async fn standard_cost_unit_total_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    standard_cost_id: StandardCostId,
) -> Result<Option<Decimal>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT total_cost FROM costing_standard_costs WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.0)
    .bind(standard_cost_id.0)
    .fetch_optional(&mut *connection)
    .await
}

/// Traduz violações de constraint para os conflitos do contrato; qualquer outra falha vira
/// `Storage`, sem expor SQL nem valores.
fn map_database_error(error: sqlx::Error) -> CostingRepositoryError {
    let Some(database_error) = error.as_database_error() else {
        return CostingRepositoryError::Storage;
    };
    match (
        database_error.code().as_deref(),
        database_error.constraint(),
    ) {
        (Some("23505"), Some("costing_overhead_rates_active_start_unique")) => {
            CostingRepositoryError::Conflict(ConflictKind::RateNotAfterLatest)
        }
        (
            Some("23505"),
            Some(
                "costing_overhead_rates_tenant_idempotency_unique"
                | "costing_standard_costs_tenant_idempotency_unique",
            ),
        ) => CostingRepositoryError::Conflict(ConflictKind::IdempotencyKeyReused),
        _ => CostingRepositoryError::Storage,
    }
}

/// Registra um evento de auditoria só com IDs, na transação da mutação.
async fn record_audit(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor_user_id: UserId,
    action: &str,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), CostingRepositoryError> {
    record_audit_event_on_connection(
        connection,
        tenant_id,
        actor_user_id,
        action,
        entity_type,
        entity_id,
    )
    .await
    .map_err(map_database_error)
}

fn stored_date(value: &str) -> Result<CivilDate, CostingRepositoryError> {
    CivilDate::parse(value).map_err(|_| CostingRepositoryError::Storage)
}

/// Colunas da taxa de overhead: datas civis como `AAAA-MM-DD` e instantes em UTC (ISO 8601).
macro_rules! overhead_rate_select {
    () => {
        concat!(
            "SELECT r.id, r.hourly_rate, r.created_by_user_id, r.cancelled_by_user_id, ",
            "to_char(r.effective_from, 'YYYY-MM-DD') AS effective_from, ",
            "to_char(r.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, ",
            "to_char(r.cancelled_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS cancelled_at",
            " FROM costing_overhead_rates r"
        )
    };
}

fn overhead_rate_record(row: &PgRow) -> Result<OverheadRateRecord, CostingRepositoryError> {
    let hourly_rate: Decimal = row.try_get("hourly_rate").map_err(map_database_error)?;
    let cancelled_by: Option<Uuid> = row
        .try_get("cancelled_by_user_id")
        .map_err(map_database_error)?;
    Ok(OverheadRateRecord {
        id: OverheadRateId(row.try_get("id").map_err(map_database_error)?),
        hourly_rate: OverheadHourlyRate::new(hourly_rate)
            .map_err(|_| CostingRepositoryError::Storage)?,
        effective_from: stored_date(row.try_get("effective_from").map_err(map_database_error)?)?,
        created_by_user_id: UserId(
            row.try_get("created_by_user_id")
                .map_err(map_database_error)?,
        ),
        created_at: row.try_get("created_at").map_err(map_database_error)?,
        cancelled_by_user_id: cancelled_by.map(UserId),
        cancelled_at: row.try_get("cancelled_at").map_err(map_database_error)?,
    })
}

async fn fetch_overhead_rate(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    rate_id: OverheadRateId,
    lock: bool,
) -> Result<OverheadRateRecord, CostingRepositoryError> {
    let statement = if lock {
        concat!(
            overhead_rate_select!(),
            " WHERE r.tenant_id = $1 AND r.id = $2 FOR UPDATE"
        )
    } else {
        concat!(
            overhead_rate_select!(),
            " WHERE r.tenant_id = $1 AND r.id = $2"
        )
    };
    let row = sqlx::query(statement)
        .bind(tenant_id.0)
        .bind(rate_id.0)
        .fetch_optional(&mut *connection)
        .await
        .map_err(map_database_error)?
        .ok_or(CostingRepositoryError::NotFound)?;
    overhead_rate_record(&row)
}

/// Garante e trava o cabeçalho da loja que serializa as inclusões de taxa de overhead
/// (research R8): `ON CONFLICT DO NOTHING` seguido de `FOR UPDATE`.
async fn lock_overhead_schedule(
    connection: &mut PgConnection,
    tenant_id: TenantId,
) -> Result<(), CostingRepositoryError> {
    sqlx::query(
        "INSERT INTO costing_overhead_schedules (tenant_id) VALUES ($1) ON CONFLICT DO NOTHING",
    )
    .bind(tenant_id.0)
    .execute(&mut *connection)
    .await
    .map_err(map_database_error)?;
    sqlx::query("SELECT tenant_id FROM costing_overhead_schedules WHERE tenant_id = $1 FOR UPDATE")
        .bind(tenant_id.0)
        .fetch_one(&mut *connection)
        .await
        .map_err(map_database_error)?;
    Ok(())
}

/// Entradas de vigência das taxas da loja (início e cancelamento), em ordem de início.
async fn overhead_entries(
    connection: &mut PgConnection,
    tenant_id: TenantId,
) -> Result<Vec<OverheadRateEntry>, CostingRepositoryError> {
    let rows = sqlx::query(
        "SELECT id, to_char(effective_from, 'YYYY-MM-DD') AS effective_from, \
         cancelled_at IS NOT NULL AS cancelled \
         FROM costing_overhead_rates WHERE tenant_id = $1 ORDER BY effective_from, id",
    )
    .bind(tenant_id.0)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?;
    rows.iter()
        .map(|row| {
            Ok(OverheadRateEntry {
                id: OverheadRateId(row.try_get("id").map_err(map_database_error)?),
                effective_from: stored_date(
                    row.try_get("effective_from").map_err(map_database_error)?,
                )?,
                cancelled: row.try_get("cancelled").map_err(map_database_error)?,
            })
        })
        .collect()
}

/// Taxa de overhead vigente na data (`OverheadSchedule::effective_on`), se houver.
async fn effective_overhead_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    date: CivilDate,
) -> Result<Option<OverheadRateRecord>, CostingRepositoryError> {
    let entries = overhead_entries(connection, tenant_id).await?;
    match OverheadSchedule::effective_on(&entries, date) {
        Some(rate_id) => fetch_overhead_rate(connection, tenant_id, rate_id, false)
            .await
            .map(Some),
        None => Ok(None),
    }
}

/// Custos médios, unidades-base e taxas vigentes na data para um conjunto de versões, lidos em
/// lote pelos adapters dos contextos donos (research R2/R12).
struct InputCatalog {
    date: CivilDate,
    overhead_rate: Option<RateInput<OverheadRateId>>,
    average_costs: HashMap<MaterialId, Decimal>,
    base_units: HashMap<MaterialId, UnitOfMeasure>,
    labor_rates: HashMap<WorkCenterId, EffectiveLaborRate>,
    machine_rates: HashMap<MachineId, EffectiveMachineRate>,
}

async fn input_catalog_on_connection<'a>(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    specifications: impl Iterator<Item = &'a CurrentSpecification>,
    date: CivilDate,
) -> Result<InputCatalog, CostingRepositoryError> {
    let mut material_ids = Vec::new();
    let mut center_ids = Vec::new();
    let mut machine_ids = Vec::new();
    for specification in specifications {
        material_ids.extend(specification.items.iter().map(|item| item.material_id));
        for operation in &specification.operations {
            center_ids.push(operation.work_center_id);
            machine_ids.extend(operation.machine_id);
        }
    }
    let overhead_rate = effective_overhead_on_connection(connection, tenant_id, date)
        .await?
        .map(|record| RateInput {
            rate_id: record.id,
            hourly_rate: record.hourly_rate.value(),
            effective_from: record.effective_from,
        });
    Ok(InputCatalog {
        date,
        overhead_rate,
        average_costs: material_average_costs_on_connection(connection, tenant_id, &material_ids)
            .await
            .map_err(map_database_error)?,
        base_units: material_base_units_on_connection(connection, tenant_id, &material_ids)
            .await
            .map_err(map_database_error)?,
        labor_rates: labor_rates_effective_on_connection(connection, tenant_id, &center_ids, date)
            .await
            .map_err(map_database_error)?,
        machine_rates: machine_rates_effective_on_connection(
            connection,
            tenant_id,
            &machine_ids,
            date,
        )
        .await
        .map_err(map_database_error)?,
    })
}

impl InputCatalog {
    /// Entradas do domínio para uma variante (sem versão vigente → sem especificação).
    fn inputs(
        &self,
        specification: Option<CurrentSpecification>,
    ) -> Result<EstimateInputs, CostingRepositoryError> {
        let Some(specification) = specification else {
            return Ok(EstimateInputs {
                reference_date: self.date,
                specification: None,
                overhead_rate: self.overhead_rate,
            });
        };
        let items = specification
            .items
            .iter()
            .map(|item| {
                Ok(ItemInput {
                    position: item.position,
                    material_id: item.material_id,
                    kind: ItemKind::from_key(item.kind.key())
                        .ok_or(CostingRepositoryError::Storage)?,
                    base_quantity: item.base_quantity,
                    base_unit: *self
                        .base_units
                        .get(&item.material_id)
                        .ok_or(CostingRepositoryError::Storage)?,
                    planned_loss_percent: item.planned_loss_percent,
                    average_unit_cost: self.average_costs.get(&item.material_id).copied(),
                })
            })
            .collect::<Result<Vec<_>, CostingRepositoryError>>()?;
        let operations = specification
            .operations
            .into_iter()
            .map(|operation| OperationInput {
                labor_rate: self
                    .labor_rates
                    .get(&operation.work_center_id)
                    .map(|rate| RateInput {
                        rate_id: rate.rate_id,
                        hourly_rate: rate.hourly_rate,
                        effective_from: rate.effective_from,
                    }),
                machine_rate: operation
                    .machine_id
                    .and_then(|machine_id| self.machine_rates.get(&machine_id))
                    .map(|rate| MachineRateInput {
                        rate: RateInput {
                            rate_id: rate.rate_id,
                            hourly_rate: rate.hourly_rate,
                            effective_from: rate.effective_from,
                        },
                        depreciation_per_hour: rate.depreciation_per_hour,
                        energy_per_hour: rate.energy_per_hour,
                        maintenance_per_hour: rate.maintenance_per_hour,
                    }),
                sequence: operation.sequence,
                name: operation.name,
                work_center_id: operation.work_center_id,
                machine_id: operation.machine_id,
                setup_minutes: operation.setup_minutes,
                per_unit_minutes: operation.run_minutes_per_unit,
            })
            .collect();
        Ok(EstimateInputs {
            reference_date: self.date,
            specification: Some(SpecificationInput {
                version_id: specification.version_id,
                version_number: specification.version_number,
                items,
                operations,
            }),
            overhead_rate: self.overhead_rate,
        })
    }
}

/// Entradas do cálculo de uma variante na data.
async fn estimate_inputs_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
    date: CivilDate,
) -> Result<EstimateInputs, CostingRepositoryError> {
    let specification = current_specification_on_connection(connection, tenant_id, variant_id)
        .await
        .map_err(map_database_error)?;
    let catalog =
        input_catalog_on_connection(connection, tenant_id, specification.iter(), date).await?;
    catalog.inputs(specification)
}

/// Resumo dos padrões: `is_current` pelo ponteiro do cabeçalho da variante.
macro_rules! standard_summary_select {
    () => {
        concat!(
            "SELECT s.id, s.variant_id, s.specification_version_id, ",
            "s.specification_version_number, s.total_cost, s.created_by_user_id, ",
            "to_char(s.reference_date, 'YYYY-MM-DD') AS reference_date, ",
            "to_char(s.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, ",
            "COALESCE(h.current_standard_cost_id = s.id, false) AS is_current ",
            "FROM costing_standard_costs s ",
            "JOIN costing_variant_cost_headers h ",
            "ON h.tenant_id = s.tenant_id AND h.variant_id = s.variant_id"
        )
    };
}

fn standard_summary_record(
    row: &PgRow,
    current_version: Option<SpecificationVersionId>,
) -> Result<StandardCostSummaryRecord, CostingRepositoryError> {
    let version_id = SpecificationVersionId(
        row.try_get("specification_version_id")
            .map_err(map_database_error)?,
    );
    let version_number: i32 = row
        .try_get("specification_version_number")
        .map_err(map_database_error)?;
    Ok(StandardCostSummaryRecord {
        id: StandardCostId(row.try_get("id").map_err(map_database_error)?),
        variant_id: VariantId(row.try_get("variant_id").map_err(map_database_error)?),
        specification_version_id: version_id,
        specification_version_number: u32::try_from(version_number)
            .map_err(|_| CostingRepositoryError::Storage)?,
        specification_version_is_current: current_version == Some(version_id),
        is_current: row.try_get("is_current").map_err(map_database_error)?,
        reference_date: stored_date(row.try_get("reference_date").map_err(map_database_error)?)?,
        total_cost: row.try_get("total_cost").map_err(map_database_error)?,
        created_by_user_id: UserId(
            row.try_get("created_by_user_id")
                .map_err(map_database_error)?,
        ),
        created_at: row.try_get("created_at").map_err(map_database_error)?,
    })
}

/// Padrão vigente da variante, se houver.
async fn current_standard_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
    current_version: Option<SpecificationVersionId>,
) -> Result<Option<StandardCostSummaryRecord>, CostingRepositoryError> {
    let row = sqlx::query(concat!(
        standard_summary_select!(),
        " WHERE s.tenant_id = $1 AND s.variant_id = $2 AND h.current_standard_cost_id = s.id"
    ))
    .bind(tenant_id.0)
    .bind(variant_id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?;
    row.map(|row| standard_summary_record(&row, current_version))
        .transpose()
}

/// Padrões vigentes das variantes, em lote.
async fn current_standards_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_ids: &[VariantId],
    current_versions: &HashMap<VariantId, SpecificationVersionId>,
) -> Result<HashMap<VariantId, StandardCostSummaryRecord>, CostingRepositoryError> {
    let ids: Vec<Uuid> = variant_ids.iter().map(|id| id.0).collect();
    let rows = sqlx::query(concat!(
        standard_summary_select!(),
        " WHERE s.tenant_id = $1 AND s.variant_id = ANY($2) AND h.current_standard_cost_id = s.id"
    ))
    .bind(tenant_id.0)
    .bind(&ids)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?;
    rows.iter()
        .map(|row| {
            let variant_id = VariantId(row.try_get("variant_id").map_err(map_database_error)?);
            let record = standard_summary_record(row, current_versions.get(&variant_id).copied())?;
            Ok((variant_id, record))
        })
        .collect()
}

fn current_version_of(inputs: &EstimateInputs) -> Option<SpecificationVersionId> {
    inputs
        .specification
        .as_ref()
        .map(|specification| specification.version_id)
}

/// Padrão gravado com a chave na loja: `(id, variante)`.
async fn standard_by_key(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    idempotency_key: Uuid,
) -> Result<Option<(StandardCostId, VariantId)>, CostingRepositoryError> {
    let row = sqlx::query(
        "SELECT id, variant_id FROM costing_standard_costs \
         WHERE tenant_id = $1 AND idempotency_key = $2",
    )
    .bind(tenant_id.0)
    .bind(idempotency_key)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?;
    row.map(|row| {
        Ok((
            StandardCostId(row.try_get("id").map_err(map_database_error)?),
            VariantId(row.try_get("variant_id").map_err(map_database_error)?),
        ))
    })
    .transpose()
}

/// Versão vigente da ficha da variante (para `specification_version_is_current`).
async fn current_version_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
) -> Result<Option<SpecificationVersionId>, CostingRepositoryError> {
    Ok(
        current_specification_on_connection(connection, tenant_id, variant_id)
            .await
            .map_err(map_database_error)?
            .map(|specification| specification.version_id),
    )
}

/// Grava o snapshot e suas linhas exatamente como calculados (imutáveis por gatilho).
async fn insert_standard_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    request: &NewStandardCost,
    standard: &StandardCost,
    actor_user_id: UserId,
) -> Result<(), CostingRepositoryError> {
    let composition = &standard.composition;
    let totals = standard.totals;
    sqlx::query(
        "INSERT INTO costing_standard_costs \
         (id, tenant_id, variant_id, specification_version_id, specification_version_number, \
          reference_date, overhead_rate_id, overhead_hourly_rate, overhead_effective_from, \
          direct_labor_minutes, direct_material_cost, packaging_cost, labor_cost, machine_cost, \
          overhead_cost, total_cost, idempotency_key, created_by_user_id) \
         VALUES ($1, $2, $3, $4, $5, $6::date, $7, $8, $9::date, $10, $11, $12, $13, $14, $15, \
          $16, $17, $18)",
    )
    .bind(request.id.0)
    .bind(tenant_id.0)
    .bind(request.variant_id.0)
    .bind(composition.version_id.0)
    .bind(i32::try_from(composition.version_number).map_err(|_| CostingRepositoryError::Storage)?)
    .bind(standard.reference_date.to_string())
    .bind(standard.overhead_rate.rate_id.0)
    .bind(standard.overhead_rate.hourly_rate)
    .bind(standard.overhead_rate.effective_from.to_string())
    .bind(composition.overhead.direct_labor_minutes)
    .bind(totals.direct_material)
    .bind(totals.packaging)
    .bind(totals.labor)
    .bind(totals.machine)
    .bind(totals.overhead)
    .bind(totals.total)
    .bind(request.idempotency_key)
    .bind(actor_user_id.0)
    .execute(&mut *connection)
    .await
    .map_err(map_database_error)?;
    for line in &composition.items {
        let item = &line.item;
        sqlx::query(
            "INSERT INTO costing_standard_cost_items \
             (tenant_id, standard_cost_id, position, material_id, kind, base_quantity, base_unit, \
              planned_loss_percent, gross_quantity, average_unit_cost, cost) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(tenant_id.0)
        .bind(request.id.0)
        .bind(i32::from(item.position))
        .bind(item.material_id.0)
        .bind(item.kind.key())
        .bind(item.base_quantity)
        .bind(item.base_unit.code())
        .bind(item.planned_loss_percent)
        .bind(line.gross_quantity)
        .bind(
            item.average_unit_cost
                .ok_or(CostingRepositoryError::Storage)?,
        )
        .bind(line.cost.ok_or(CostingRepositoryError::Storage)?)
        .execute(&mut *connection)
        .await
        .map_err(map_database_error)?;
    }
    for line in &composition.operations {
        let operation = &line.operation;
        let labor = operation.labor_rate;
        let machine = operation.machine_rate;
        sqlx::query(
            "INSERT INTO costing_standard_cost_operations \
             (tenant_id, standard_cost_id, sequence, name, work_center_id, machine_id, \
              setup_minutes, per_unit_minutes, labor_rate_id, labor_hourly_rate, \
              labor_effective_from, labor_cost, machine_rate_id, machine_hourly_rate, \
              machine_depreciation_per_hour, machine_energy_per_hour, \
              machine_maintenance_per_hour, machine_effective_from, machine_cost) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::date, $12, $13, $14, $15, $16, \
              $17, $18::date, $19)",
        )
        .bind(tenant_id.0)
        .bind(request.id.0)
        .bind(i32::from(operation.sequence))
        .bind(&operation.name)
        .bind(operation.work_center_id.0)
        .bind(operation.machine_id.map(|machine| machine.0))
        .bind(operation.setup_minutes)
        .bind(operation.per_unit_minutes)
        .bind(labor.map(|rate| rate.rate_id.0))
        .bind(labor.map(|rate| rate.hourly_rate))
        .bind(labor.map(|rate| rate.effective_from.to_string()))
        .bind(line.labor_cost.ok_or(CostingRepositoryError::Storage)?)
        .bind(machine.map(|rate| rate.rate.rate_id.0))
        .bind(machine.map(|rate| rate.rate.hourly_rate))
        .bind(machine.map(|rate| rate.depreciation_per_hour))
        .bind(machine.map(|rate| rate.energy_per_hour))
        .bind(machine.map(|rate| rate.maintenance_per_hour))
        .bind(machine.map(|rate| rate.rate.effective_from.to_string()))
        .bind(line.machine_cost)
        .execute(&mut *connection)
        .await
        .map_err(map_database_error)?;
    }
    Ok(())
}

fn decimal(row: &PgRow, column: &str) -> Result<Decimal, CostingRepositoryError> {
    row.try_get(column).map_err(map_database_error)
}

fn optional_date(row: &PgRow, column: &str) -> Result<Option<CivilDate>, CostingRepositoryError> {
    let value: Option<String> = row.try_get(column).map_err(map_database_error)?;
    value.as_deref().map(stored_date).transpose()
}

/// Snapshot completo do tenant, relido das tabelas imutáveis.
async fn standard_record_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    standard_cost_id: StandardCostId,
) -> Result<StandardCostRecord, CostingRepositoryError> {
    let row = sqlx::query(concat!(
        standard_summary_select!(),
        " WHERE s.tenant_id = $1 AND s.id = $2"
    ))
    .bind(tenant_id.0)
    .bind(standard_cost_id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    .ok_or(CostingRepositoryError::NotFound)?;
    let variant_id = VariantId(row.try_get("variant_id").map_err(map_database_error)?);
    let current_version = current_version_on_connection(connection, tenant_id, variant_id).await?;
    let summary = standard_summary_record(&row, current_version)?;
    let detail = sqlx::query(
        "SELECT overhead_rate_id, overhead_hourly_rate, \
         to_char(overhead_effective_from, 'YYYY-MM-DD') AS overhead_effective_from, \
         direct_labor_minutes, direct_material_cost, packaging_cost, labor_cost, machine_cost, \
         overhead_cost, total_cost \
         FROM costing_standard_costs WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.0)
    .bind(standard_cost_id.0)
    .fetch_one(&mut *connection)
    .await
    .map_err(map_database_error)?;
    let items = sqlx::query(
        "SELECT position, material_id, kind, base_quantity, base_unit, planned_loss_percent, \
         gross_quantity, average_unit_cost, cost FROM costing_standard_cost_items \
         WHERE tenant_id = $1 AND standard_cost_id = $2 ORDER BY position",
    )
    .bind(tenant_id.0)
    .bind(standard_cost_id.0)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?
    .iter()
    .map(|row| {
        let position: i32 = row.try_get("position").map_err(map_database_error)?;
        let kind: String = row.try_get("kind").map_err(map_database_error)?;
        let unit: String = row.try_get("base_unit").map_err(map_database_error)?;
        Ok(ItemCostLine {
            item: ItemInput {
                position: u16::try_from(position).map_err(|_| CostingRepositoryError::Storage)?,
                material_id: MaterialId(row.try_get("material_id").map_err(map_database_error)?),
                kind: ItemKind::from_key(&kind).ok_or(CostingRepositoryError::Storage)?,
                base_quantity: decimal(row, "base_quantity")?,
                base_unit: UnitOfMeasure::from_code(&unit)
                    .ok_or(CostingRepositoryError::Storage)?,
                planned_loss_percent: decimal(row, "planned_loss_percent")?,
                average_unit_cost: Some(decimal(row, "average_unit_cost")?),
            },
            gross_quantity: decimal(row, "gross_quantity")?,
            cost: Some(decimal(row, "cost")?),
        })
    })
    .collect::<Result<Vec<_>, CostingRepositoryError>>()?;
    let operations = sqlx::query(
        "SELECT sequence, name, work_center_id, machine_id, setup_minutes, per_unit_minutes, \
         labor_rate_id, labor_hourly_rate, \
         to_char(labor_effective_from, 'YYYY-MM-DD') AS labor_effective_from, labor_cost, \
         machine_rate_id, machine_hourly_rate, machine_depreciation_per_hour, \
         machine_energy_per_hour, machine_maintenance_per_hour, \
         to_char(machine_effective_from, 'YYYY-MM-DD') AS machine_effective_from, machine_cost \
         FROM costing_standard_cost_operations \
         WHERE tenant_id = $1 AND standard_cost_id = $2 ORDER BY sequence",
    )
    .bind(tenant_id.0)
    .bind(standard_cost_id.0)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?
    .iter()
    .map(|row| {
        let sequence: i32 = row.try_get("sequence").map_err(map_database_error)?;
        let machine_id: Option<Uuid> = row.try_get("machine_id").map_err(map_database_error)?;
        let labor_rate_id: Option<Uuid> =
            row.try_get("labor_rate_id").map_err(map_database_error)?;
        let labor_rate = match labor_rate_id {
            Some(rate_id) => Some(RateInput {
                rate_id: LaborRateId(rate_id),
                hourly_rate: decimal(row, "labor_hourly_rate")?,
                effective_from: optional_date(row, "labor_effective_from")?
                    .ok_or(CostingRepositoryError::Storage)?,
            }),
            None => None,
        };
        let machine_rate_id: Option<Uuid> =
            row.try_get("machine_rate_id").map_err(map_database_error)?;
        let machine_rate = match machine_rate_id {
            Some(rate_id) => Some(MachineRateInput {
                rate: RateInput {
                    rate_id: MachineRateId(rate_id),
                    hourly_rate: decimal(row, "machine_hourly_rate")?,
                    effective_from: optional_date(row, "machine_effective_from")?
                        .ok_or(CostingRepositoryError::Storage)?,
                },
                depreciation_per_hour: decimal(row, "machine_depreciation_per_hour")?,
                energy_per_hour: decimal(row, "machine_energy_per_hour")?,
                maintenance_per_hour: decimal(row, "machine_maintenance_per_hour")?,
            }),
            None => None,
        };
        Ok(OperationCostLine {
            operation: OperationInput {
                sequence: u16::try_from(sequence).map_err(|_| CostingRepositoryError::Storage)?,
                name: row.try_get("name").map_err(map_database_error)?,
                work_center_id: WorkCenterId(
                    row.try_get("work_center_id").map_err(map_database_error)?,
                ),
                machine_id: machine_id.map(MachineId),
                setup_minutes: decimal(row, "setup_minutes")?,
                per_unit_minutes: decimal(row, "per_unit_minutes")?,
                labor_rate,
                machine_rate,
            },
            labor_cost: Some(decimal(row, "labor_cost")?),
            machine_cost: row.try_get("machine_cost").map_err(map_database_error)?,
        })
    })
    .collect::<Result<Vec<_>, CostingRepositoryError>>()?;
    let overhead_rate = RateInput {
        rate_id: OverheadRateId(
            detail
                .try_get("overhead_rate_id")
                .map_err(map_database_error)?,
        ),
        hourly_rate: decimal(&detail, "overhead_hourly_rate")?,
        effective_from: optional_date(&detail, "overhead_effective_from")?
            .ok_or(CostingRepositoryError::Storage)?,
    };
    let totals = StandardTotals {
        direct_material: decimal(&detail, "direct_material_cost")?,
        packaging: decimal(&detail, "packaging_cost")?,
        labor: decimal(&detail, "labor_cost")?,
        machine: decimal(&detail, "machine_cost")?,
        overhead: decimal(&detail, "overhead_cost")?,
        total: decimal(&detail, "total_cost")?,
    };
    let minutes = decimal(&detail, "direct_labor_minutes")?;
    let composition = EstimateComposition {
        version_id: summary.specification_version_id,
        version_number: summary.specification_version_number,
        items,
        operations,
        overhead: OverheadLine {
            direct_labor_minutes: minutes,
            direct_labor_hours: direct_labor_hours(minutes)
                .map_err(CostingRepositoryError::Domain)?,
            rate: Some(overhead_rate),
            cost: Some(totals.overhead),
        },
        totals: ComponentTotals {
            direct_material: Some(totals.direct_material),
            packaging: Some(totals.packaging),
            labor: Some(totals.labor),
            machine: Some(totals.machine),
            overhead: Some(totals.overhead),
            total: Some(totals.total),
        },
    };
    Ok(StandardCostRecord {
        standard: StandardCost {
            reference_date: summary.reference_date,
            composition,
            overhead_rate,
            totals,
        },
        summary,
    })
}

#[async_trait]
impl CostingRepository for PgCostingRepository {
    async fn list_overhead_rates(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<OverheadRateRecord>, CostingRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        let rows = sqlx::query(concat!(
            overhead_rate_select!(),
            " WHERE r.tenant_id = $1 ORDER BY r.effective_from, r.created_at, r.id \
             LIMIT $2 OFFSET $3"
        ))
        .bind(tenant_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&mut *connection)
        .await
        .map_err(map_database_error)?;
        rows.iter().map(overhead_rate_record).collect()
    }

    async fn effective_overhead_rate(
        &self,
        tenant_id: TenantId,
        date: CivilDate,
    ) -> Result<Option<OverheadRateRecord>, CostingRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        effective_overhead_on_connection(&mut connection, tenant_id, date).await
    }

    async fn append_overhead_rate(
        &self,
        tenant_id: TenantId,
        rate: &NewOverheadRate,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<OverheadRateRecord, CostingRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        lock_overhead_schedule(&mut transaction, tenant_id).await?;
        // A chave é resolvida sob o lock e antes das regras de vigência: a repetição devolve a
        // taxa original mesmo que hoje ela já não pudesse ser incluída.
        let original = sqlx::query(concat!(
            overhead_rate_select!(),
            " WHERE r.tenant_id = $1 AND r.idempotency_key = $2"
        ))
        .bind(tenant_id.0)
        .bind(rate.idempotency_key)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        if let Some(row) = original {
            let original = overhead_rate_record(&row)?;
            return if rate.matches(&original) {
                Ok(original)
            } else {
                Err(CostingRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                ))
            };
        }
        let starts: Vec<CivilDate> = overhead_entries(&mut transaction, tenant_id)
            .await?
            .into_iter()
            .filter(|entry| !entry.cancelled)
            .map(|entry| entry.effective_from)
            .collect();
        OverheadSchedule::validate_new_rate(&starts, rate.effective_from, today)
            .map_err(CostingRepositoryError::Domain)?;
        sqlx::query(
            "INSERT INTO costing_overhead_rates \
             (id, tenant_id, hourly_rate, effective_from, idempotency_key, created_by_user_id) \
             VALUES ($1, $2, $3, $4::date, $5, $6)",
        )
        .bind(rate.id.0)
        .bind(tenant_id.0)
        .bind(rate.hourly_rate.value())
        .bind(rate.effective_from.to_string())
        .bind(rate.idempotency_key)
        .bind(actor_user_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        record_audit(
            &mut transaction,
            tenant_id,
            actor_user_id,
            "costing.overhead_rate.created",
            "overhead_rate",
            rate.id.0,
        )
        .await?;
        let record = fetch_overhead_rate(&mut transaction, tenant_id, rate.id, false).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn cancel_overhead_rate(
        &self,
        tenant_id: TenantId,
        rate_id: OverheadRateId,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<OverheadRateRecord, CostingRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        // Mesma ordem de travas da inclusão: cabeçalho da loja e depois a taxa.
        let schedule = sqlx::query(
            "SELECT tenant_id FROM costing_overhead_schedules WHERE tenant_id = $1 FOR UPDATE",
        )
        .bind(tenant_id.0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        if schedule.is_none() {
            return Err(CostingRepositoryError::NotFound);
        }
        let record = fetch_overhead_rate(&mut transaction, tenant_id, rate_id, true).await?;
        if record.cancelled_at.is_some() {
            return Ok(record);
        }
        OverheadSchedule::ensure_cancellable(record.effective_from, today)
            .map_err(CostingRepositoryError::Domain)?;
        sqlx::query(
            "UPDATE costing_overhead_rates SET cancelled_at = now(), cancelled_by_user_id = $3 \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(rate_id.0)
        .bind(actor_user_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        record_audit(
            &mut transaction,
            tenant_id,
            actor_user_id,
            "costing.overhead_rate.cancelled",
            "overhead_rate",
            rate_id.0,
        )
        .await?;
        let record = fetch_overhead_rate(&mut transaction, tenant_id, rate_id, false).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn variant_cost_source(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        date: CivilDate,
    ) -> Result<VariantCostSource, CostingRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let profile = variant_cost_profile_on_connection(&mut transaction, tenant_id, variant_id)
            .await
            .map_err(map_database_error)?
            .ok_or(CostingRepositoryError::NotFound)?;
        let inputs =
            estimate_inputs_on_connection(&mut transaction, tenant_id, variant_id, date).await?;
        let current_standard = current_standard_on_connection(
            &mut transaction,
            tenant_id,
            variant_id,
            current_version_of(&inputs),
        )
        .await?;
        let price = current_price_on_connection(&mut transaction, tenant_id, variant_id)
            .await
            .map_err(map_database_error)?
            .map(|(amount, currency)| PriceRecord { amount, currency });
        transaction.commit().await.map_err(map_database_error)?;
        Ok(VariantCostSource {
            variant_id,
            product_id: profile.product_id,
            sku: profile.sku,
            status: profile.status,
            inputs,
            current_standard,
            price,
        })
    }

    async fn fix_standard_cost(
        &self,
        tenant_id: TenantId,
        request: &NewStandardCost,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<StandardCostRecord, CostingRepositoryError> {
        let result = self
            .fix_in_transaction(tenant_id, request, today, actor_user_id)
            .await;
        match result {
            // Corrida entre variantes diferentes com a mesma chave: o índice único decide e a
            // chave é relida, como sob o lock (research R7); nunca erro interno.
            Err(CostingRepositoryError::Conflict(ConflictKind::IdempotencyKeyReused)) => {
                let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
                match standard_by_key(&mut connection, tenant_id, request.idempotency_key).await? {
                    Some((id, variant_id)) if variant_id == request.variant_id => {
                        standard_record_on_connection(&mut connection, tenant_id, id).await
                    }
                    _ => Err(CostingRepositoryError::Conflict(
                        ConflictKind::IdempotencyKeyReused,
                    )),
                }
            }
            other => other,
        }
    }

    async fn list_standard_costs(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<StandardCostSummaryRecord>, CostingRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        variant_cost_profile_on_connection(&mut transaction, tenant_id, variant_id)
            .await
            .map_err(map_database_error)?
            .ok_or(CostingRepositoryError::NotFound)?;
        let current_version =
            current_version_on_connection(&mut transaction, tenant_id, variant_id).await?;
        let rows = sqlx::query(concat!(
            standard_summary_select!(),
            " WHERE s.tenant_id = $1 AND s.variant_id = $2 \
             ORDER BY s.created_at DESC, s.id DESC LIMIT $3 OFFSET $4"
        ))
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        let records = rows
            .iter()
            .map(|row| standard_summary_record(row, current_version))
            .collect::<Result<Vec<_>, _>>()?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(records)
    }

    async fn get_standard_cost(
        &self,
        tenant_id: TenantId,
        standard_cost_id: StandardCostId,
    ) -> Result<StandardCostRecord, CostingRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let record =
            standard_record_on_connection(&mut transaction, tenant_id, standard_cost_id).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn product_cost_sources(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        date: CivilDate,
        limit: usize,
    ) -> Result<ProductCostSources, CostingRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        // Um a mais que o limite para detectar o truncamento.
        let mut profiles = product_variants_on_connection(
            &mut transaction,
            tenant_id,
            product_id,
            limit.saturating_add(1),
        )
        .await
        .map_err(map_database_error)?
        .ok_or(CostingRepositoryError::NotFound)?;
        let truncated = profiles.len() > limit;
        profiles.truncate(limit);
        let variant_ids: Vec<VariantId> =
            profiles.iter().map(|profile| profile.variant_id).collect();
        let mut specifications =
            current_specifications_on_connection(&mut transaction, tenant_id, &variant_ids)
                .await
                .map_err(map_database_error)?;
        let catalog =
            input_catalog_on_connection(&mut transaction, tenant_id, specifications.values(), date)
                .await?;
        let current_versions: HashMap<VariantId, SpecificationVersionId> = specifications
            .iter()
            .map(|(variant_id, specification)| (*variant_id, specification.version_id))
            .collect();
        let mut standards = current_standards_on_connection(
            &mut transaction,
            tenant_id,
            &variant_ids,
            &current_versions,
        )
        .await?;
        let mut prices = current_prices_on_connection(&mut transaction, tenant_id, &variant_ids)
            .await
            .map_err(map_database_error)?;
        transaction.commit().await.map_err(map_database_error)?;
        let variants = profiles
            .into_iter()
            .map(|profile| {
                let variant_id = profile.variant_id;
                Ok(VariantCostSource {
                    inputs: catalog.inputs(specifications.remove(&variant_id))?,
                    current_standard: standards.remove(&variant_id),
                    price: prices
                        .remove(&variant_id)
                        .map(|(amount, currency)| PriceRecord { amount, currency }),
                    variant_id,
                    product_id: profile.product_id,
                    sku: profile.sku,
                    status: profile.status,
                })
            })
            .collect::<Result<Vec<_>, CostingRepositoryError>>()?;
        Ok(ProductCostSources {
            variants,
            truncated,
        })
    }

    async fn actual_cost_source(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
    ) -> Result<ActualCostSource, CostingRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        let source =
            actual::actual_cost_source_on_connection(&mut transaction, tenant_id, order_id).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(source)
    }

    async fn order_cost_report(
        &self,
        tenant_id: TenantId,
        period: ReportPeriod,
        variant_id: Option<VariantId>,
        limit: u32,
        offset: u32,
    ) -> Result<ReportPage<OrderCostReportRow>, CostingRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        let page = actual::order_cost_report_on_connection(
            &mut transaction,
            tenant_id,
            period,
            variant_id,
            limit,
            offset,
        )
        .await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(page)
    }

    async fn variant_cost_report(
        &self,
        tenant_id: TenantId,
        period: ReportPeriod,
        limit: u32,
        offset: u32,
    ) -> Result<ReportPage<VariantCostReportRow>, CostingRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        let page = actual::variant_cost_report_on_connection(
            &mut transaction,
            tenant_id,
            period,
            limit,
            offset,
        )
        .await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(page)
    }
}

impl PgCostingRepository {
    /// Uma tentativa de fixação numa transação (research R6): cabeçalho travado, chave sob o
    /// lock, estado da variante relido depois do lock, cálculo, snapshot, ponteiro e auditoria.
    async fn fix_in_transaction(
        &self,
        tenant_id: TenantId,
        request: &NewStandardCost,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<StandardCostRecord, CostingRepositoryError> {
        let variant_id = request.variant_id;
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        variant_cost_profile_on_connection(&mut transaction, tenant_id, variant_id)
            .await
            .map_err(map_database_error)?
            .ok_or(CostingRepositoryError::NotFound)?;
        sqlx::query(
            "INSERT INTO costing_variant_cost_headers (tenant_id, variant_id) VALUES ($1, $2) \
             ON CONFLICT DO NOTHING",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        sqlx::query(
            "SELECT variant_id FROM costing_variant_cost_headers \
             WHERE tenant_id = $1 AND variant_id = $2 FOR UPDATE",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .fetch_one(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        if let Some((id, original_variant)) =
            standard_by_key(&mut transaction, tenant_id, request.idempotency_key).await?
        {
            if original_variant != variant_id {
                return Err(CostingRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                ));
            }
            let record = standard_record_on_connection(&mut transaction, tenant_id, id).await?;
            transaction.commit().await.map_err(map_database_error)?;
            return Ok(record);
        }
        let profile = variant_cost_profile_on_connection(&mut transaction, tenant_id, variant_id)
            .await
            .map_err(map_database_error)?
            .ok_or(CostingRepositoryError::NotFound)?;
        if profile.status == VariantStatus::Archived {
            return Err(CostingRepositoryError::Conflict(
                ConflictKind::ArchivedVariant,
            ));
        }
        let inputs =
            estimate_inputs_on_connection(&mut transaction, tenant_id, variant_id, today).await?;
        let estimate = CostEstimate::calculate(inputs).map_err(CostingRepositoryError::Domain)?;
        let standard = StandardCost::fix_from(estimate).map_err(CostingRepositoryError::Domain)?;
        insert_standard_on_connection(
            &mut transaction,
            tenant_id,
            request,
            &standard,
            actor_user_id,
        )
        .await?;
        sqlx::query(
            "UPDATE costing_variant_cost_headers SET current_standard_cost_id = $3, \
             updated_at = now() WHERE tenant_id = $1 AND variant_id = $2",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .bind(request.id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        record_audit(
            &mut transaction,
            tenant_id,
            actor_user_id,
            "costing.standard_cost.fixed",
            "standard_cost",
            request.id.0,
        )
        .await?;
        let record = standard_record_on_connection(&mut transaction, tenant_id, request.id).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }
}
