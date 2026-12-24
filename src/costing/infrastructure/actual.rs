//! Persistência do custo real (Ciclo 22, research R3/R4/R9/R10). Os fatos da ordem vêm do
//! adapter de Production, os valores das saídas de material do Inventory e as taxas de
//! overhead das próprias tabelas; Costing nunca lê tabelas de Production.

use super::{map_database_error, overhead_entries};
use crate::{
    catalog::{VariantId, VariantReference, infrastructure::variant_references_on_connection},
    costing::{
        CivilDate, OverheadSchedule, StandardCostId,
        actual::{
            ActualComponents, ActualCostComponent, ActualCostIssue, ActualCostIssueCode,
            ActualCostLine, ActualCostResult, ActualCostSource as LineSource, OrderCostFacts,
            OrderStage, OverheadRateOnDate, StandardUnitCost, average_unit_cost,
        },
        application::{
            ActualCostSource, CostingRepositoryError, OrderCostReportRow, ReportPage,
            VariantCostReportRow,
        },
    },
    identity::{TenantId, UserId},
    inventory::valuation_infrastructure::material_movement_values_on_connection,
    materials::MaterialId,
    production::infrastructure::order_cost_facts_on_connection,
    resources::{EmployeeId, MachineId, ReportPeriod},
};
use rust_decimal::Decimal;
use sqlx::{PgConnection, Row};
use std::collections::HashMap;
use uuid::Uuid;

/// Taxa de overhead vigente em cada data de trabalho dos apontamentos de mão de obra.
async fn overhead_by_date_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    dates: &[CivilDate],
) -> Result<HashMap<CivilDate, OverheadRateOnDate>, CostingRepositoryError> {
    if dates.is_empty() {
        return Ok(HashMap::new());
    }
    let entries = overhead_entries(connection, tenant_id).await?;
    let rates: HashMap<Uuid, Decimal> =
        sqlx::query("SELECT id, hourly_rate FROM costing_overhead_rates WHERE tenant_id = $1")
            .bind(tenant_id.0)
            .fetch_all(&mut *connection)
            .await
            .map_err(map_database_error)?
            .iter()
            .map(|row| Ok((row.try_get("id")?, row.try_get("hourly_rate")?)))
            .collect::<Result<_, sqlx::Error>>()
            .map_err(map_database_error)?;
    let mut by_date = HashMap::new();
    for date in dates {
        if let Some(rate_id) = OverheadSchedule::effective_on(&entries, *date) {
            let hourly_rate = rates
                .get(&rate_id.0)
                .copied()
                .ok_or(CostingRepositoryError::Storage)?;
            by_date.insert(
                *date,
                OverheadRateOnDate {
                    id: rate_id,
                    hourly_rate,
                },
            );
        }
    }
    Ok(by_date)
}

/// Fatos atuais da ordem com os valores e taxas para o cálculo provisório (ou do congelamento).
pub(super) async fn live_source_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    facts: OrderCostFacts,
) -> Result<ActualCostSource, CostingRepositoryError> {
    let movement_values =
        material_movement_values_on_connection(connection, tenant_id, &facts.movement_ids())
            .await
            .map_err(map_database_error)?;
    let overhead_by_date =
        overhead_by_date_on_connection(connection, tenant_id, &facts.labor_dates()).await?;
    let standard_unit = match facts.standard_cost_id {
        Some(standard_cost_id) => Some(
            standard_unit_row(connection, tenant_id, standard_cost_id.0)
                .await?
                .unit(),
        ),
        None => None,
    };
    Ok(ActualCostSource::Live {
        facts,
        movement_values,
        overhead_by_date,
        standard_unit,
    })
}

/// Custo real da ordem: snapshot, se encerrada; senão, fatos atuais.
pub(super) async fn actual_cost_source_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
) -> Result<ActualCostSource, CostingRepositoryError> {
    if let Some(frozen) = frozen_source_on_connection(connection, tenant_id, order_id).await? {
        return Ok(frozen);
    }
    let facts = order_cost_facts_on_connection(connection, tenant_id, order_id)
        .await
        .map_err(map_database_error)?
        .ok_or(CostingRepositoryError::NotFound)?;
    live_source_on_connection(connection, tenant_id, facts).await
}

/// Componentes unitários do custo padrão congelado na liberação.
struct StandardUnitRow {
    direct_material: Decimal,
    packaging: Decimal,
    labor: Decimal,
    machine: Decimal,
    overhead: Decimal,
    total: Decimal,
}

impl StandardUnitRow {
    const fn unit(&self) -> StandardUnitCost {
        StandardUnitCost {
            direct_material: self.direct_material,
            packaging: self.packaging,
            labor: self.labor,
            machine: self.machine,
            overhead: self.overhead,
        }
    }
}

async fn standard_unit_row(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    standard_cost_id: Uuid,
) -> Result<StandardUnitRow, CostingRepositoryError> {
    let row = sqlx::query(
        "SELECT direct_material_cost, packaging_cost, labor_cost, machine_cost, overhead_cost, \
         total_cost FROM costing_standard_costs WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.0)
    .bind(standard_cost_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    .ok_or(CostingRepositoryError::Storage)?;
    let get = |column: &str| -> Result<Decimal, CostingRepositoryError> {
        row.try_get(column).map_err(map_database_error)
    };
    Ok(StandardUnitRow {
        direct_material: get("direct_material_cost")?,
        packaging: get("packaging_cost")?,
        labor: get("labor_cost")?,
        machine: get("machine_cost")?,
        overhead: get("overhead_cost")?,
        total: get("total_cost")?,
    })
}

fn quantity_i32(value: u32) -> Result<i32, CostingRepositoryError> {
    i32::try_from(value).map_err(|_| CostingRepositoryError::Storage)
}

/// Congela o custo real da ordem no encerramento (research R8/R9), na transação de Production:
/// calcula com `ActualCostResult::compute` sobre os fatos, os valores das saídas de material e
/// as taxas de overhead, e grava cabeçalho, linhas e pendências (imutáveis por gatilho). Os
/// fatos já trazem a ordem encerrada (instantes de conclusão e encerramento).
pub(crate) async fn freeze_actual_cost_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    facts: OrderCostFacts,
    actor_user_id: UserId,
) -> Result<(), CostingRepositoryError> {
    let standard_cost_id = facts
        .standard_cost_id
        .ok_or(CostingRepositoryError::Storage)?
        .0;
    let (completed_at, closed_at) = match (&facts.completed_at, &facts.closed_at) {
        (Some(completed), Some(closed)) => (completed.clone(), closed.clone()),
        _ => return Err(CostingRepositoryError::Storage),
    };
    let ActualCostSource::Live {
        facts,
        movement_values,
        overhead_by_date,
        ..
    } = live_source_on_connection(connection, tenant_id, facts).await?
    else {
        return Err(CostingRepositoryError::Storage);
    };
    let result = ActualCostResult::compute(&facts, &movement_values, &overhead_by_date)
        .map_err(CostingRepositoryError::Domain)?;
    let standard = standard_unit_row(connection, tenant_id, standard_cost_id).await?;
    let actual_cost_id = Uuid::new_v4();
    let components = result.components;
    sqlx::query(
        "INSERT INTO costing_actual_costs (id, tenant_id, order_id, order_number, variant_id, \
         standard_cost_id, planned_quantity, good_quantity, scrap_quantity, completed_at, \
         closed_at, direct_material_cost, packaging_cost, material_loss_cost, labor_cost, \
         machine_cost, overhead_cost, total_cost, unit_cost, is_complete, rework_cost, \
         planned_setup_minutes, standard_unit_direct_material_cost, \
         standard_unit_packaging_cost, standard_unit_labor_cost, standard_unit_machine_cost, \
         standard_unit_overhead_cost, standard_unit_total, frozen_by_user_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10::timestamptz, $11::timestamptz, $12, \
         $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24, $25, $26, $27, $28, $29)",
    )
    .bind(actual_cost_id)
    .bind(tenant_id.0)
    .bind(facts.order_id)
    .bind(quantity_i32(facts.order_number)?)
    .bind(facts.variant_id.0)
    .bind(standard_cost_id)
    .bind(quantity_i32(facts.planned_quantity)?)
    .bind(quantity_i32(facts.good_quantity)?)
    .bind(quantity_i32(facts.scrap_quantity)?)
    .bind(completed_at)
    .bind(closed_at)
    .bind(components.direct_material)
    .bind(components.packaging)
    .bind(components.material_loss)
    .bind(components.labor)
    .bind(components.machine)
    .bind(components.overhead)
    .bind(components.total)
    .bind(result.unit_cost)
    .bind(components.total.is_some())
    .bind(result.rework_cost)
    .bind(facts.planned_setup_minutes)
    .bind(standard.direct_material)
    .bind(standard.packaging)
    .bind(standard.labor)
    .bind(standard.machine)
    .bind(standard.overhead)
    .bind(standard.total)
    .bind(actor_user_id.0)
    .execute(&mut *connection)
    .await
    .map_err(map_database_error)?;
    for (index, line) in result.lines.iter().enumerate() {
        sqlx::query(
            "INSERT INTO costing_actual_cost_lines (tenant_id, actual_cost_id, position, \
             component, source_kind, source_id, material_id, movement_id, base_quantity, \
             over_planned_quantity, employee_id, machine_id, hours, work_date, rate_id, rate, \
             is_rework, value) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, \
             $14::date, $15, $16, $17, $18)",
        )
        .bind(tenant_id.0)
        .bind(actual_cost_id)
        .bind(i32::try_from(index + 1).map_err(|_| CostingRepositoryError::Storage)?)
        .bind(line.component.key())
        .bind(line.source_kind.key())
        .bind(line.source_id)
        .bind(line.material_id.map(|id| id.0))
        .bind(line.movement_id)
        .bind(line.base_quantity)
        .bind(line.over_planned_quantity)
        .bind(line.employee_id.map(|id| id.0))
        .bind(line.machine_id.map(|id| id.0))
        .bind(line.hours)
        .bind(line.work_date.map(|date| date.to_string()))
        .bind(line.rate_id)
        .bind(line.rate)
        .bind(line.is_rework)
        .bind(line.value)
        .execute(&mut *connection)
        .await
        .map_err(map_database_error)?;
    }
    for (index, issue) in result.issues.iter().enumerate() {
        sqlx::query(
            "INSERT INTO costing_actual_cost_issues (tenant_id, actual_cost_id, position, code, \
             source_id, reference_id, work_date) VALUES ($1, $2, $3, $4, $5, $6, $7::date)",
        )
        .bind(tenant_id.0)
        .bind(actual_cost_id)
        .bind(i32::try_from(index + 1).map_err(|_| CostingRepositoryError::Storage)?)
        .bind(issue.code.key())
        .bind(issue.source_id)
        .bind(issue.reference_id)
        .bind(issue.work_date.map(|date| date.to_string()))
        .execute(&mut *connection)
        .await
        .map_err(map_database_error)?;
    }
    Ok(())
}

fn stored<T>(row: &sqlx::postgres::PgRow, column: &str) -> Result<T, CostingRepositoryError>
where
    T: for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres>,
{
    row.try_get(column).map_err(map_database_error)
}

fn stored_u32(row: &sqlx::postgres::PgRow, column: &str) -> Result<u32, CostingRepositoryError> {
    u32::try_from(stored::<i32>(row, column)?).map_err(|_| CostingRepositoryError::Storage)
}

fn stored_civil_date(
    row: &sqlx::postgres::PgRow,
    column: &str,
) -> Result<Option<CivilDate>, CostingRepositoryError> {
    stored::<Option<String>>(row, column)?
        .map(|text| CivilDate::parse(&text).map_err(|_| CostingRepositoryError::Storage))
        .transpose()
}

/// Snapshot congelado da ordem, se houver.
async fn frozen_source_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
) -> Result<Option<ActualCostSource>, CostingRepositoryError> {
    let Some(header) = sqlx::query(
        "SELECT id, order_number, variant_id, standard_cost_id, planned_quantity, \
         good_quantity, scrap_quantity, direct_material_cost, packaging_cost, \
         material_loss_cost, labor_cost, machine_cost, overhead_cost, total_cost, unit_cost, \
         rework_cost, planned_setup_minutes, standard_unit_direct_material_cost, \
         standard_unit_packaging_cost, standard_unit_labor_cost, standard_unit_machine_cost, \
         standard_unit_overhead_cost, \
         to_char(completed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
         AS completed_at, \
         to_char(closed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
         AS closed_at, \
         to_char(frozen_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
         AS frozen_at \
         FROM costing_actual_costs WHERE tenant_id = $1 AND order_id = $2",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    else {
        return Ok(None);
    };
    let actual_cost_id: Uuid = stored(&header, "id")?;
    let lines = sqlx::query(
        "SELECT component, source_kind, source_id, material_id, movement_id, base_quantity, \
         over_planned_quantity, employee_id, machine_id, hours, \
         to_char(work_date, 'YYYY-MM-DD') AS work_date, rate_id, rate, is_rework, value \
         FROM costing_actual_cost_lines WHERE tenant_id = $1 AND actual_cost_id = $2 \
         ORDER BY position",
    )
    .bind(tenant_id.0)
    .bind(actual_cost_id)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?
    .iter()
    .map(|row| {
        Ok(ActualCostLine {
            component: ActualCostComponent::from_key(&stored::<String>(row, "component")?)
                .ok_or(CostingRepositoryError::Storage)?,
            source_kind: LineSource::from_key(&stored::<String>(row, "source_kind")?)
                .ok_or(CostingRepositoryError::Storage)?,
            source_id: stored(row, "source_id")?,
            material_id: stored::<Option<Uuid>>(row, "material_id")?.map(MaterialId),
            movement_id: stored(row, "movement_id")?,
            base_quantity: stored(row, "base_quantity")?,
            over_planned_quantity: stored(row, "over_planned_quantity")?,
            employee_id: stored::<Option<Uuid>>(row, "employee_id")?.map(EmployeeId),
            machine_id: stored::<Option<Uuid>>(row, "machine_id")?.map(MachineId),
            hours: stored(row, "hours")?,
            work_date: stored_civil_date(row, "work_date")?,
            rate_id: stored(row, "rate_id")?,
            rate: stored(row, "rate")?,
            is_rework: stored(row, "is_rework")?,
            value: stored(row, "value")?,
        })
    })
    .collect::<Result<Vec<_>, CostingRepositoryError>>()?;
    let issues = sqlx::query(
        "SELECT code, source_id, reference_id, to_char(work_date, 'YYYY-MM-DD') AS work_date \
         FROM costing_actual_cost_issues WHERE tenant_id = $1 AND actual_cost_id = $2 \
         ORDER BY position",
    )
    .bind(tenant_id.0)
    .bind(actual_cost_id)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?
    .iter()
    .map(|row| {
        Ok(ActualCostIssue {
            code: ActualCostIssueCode::from_key(&stored::<String>(row, "code")?)
                .ok_or(CostingRepositoryError::Storage)?,
            source_id: stored(row, "source_id")?,
            reference_id: stored(row, "reference_id")?,
            work_date: stored_civil_date(row, "work_date")?,
        })
    })
    .collect::<Result<Vec<_>, CostingRepositoryError>>()?;
    let facts = OrderCostFacts {
        order_id,
        order_number: stored_u32(&header, "order_number")?,
        variant_id: VariantId(stored(&header, "variant_id")?),
        status: OrderStage::Closed,
        planned_quantity: stored_u32(&header, "planned_quantity")?,
        standard_cost_id: Some(StandardCostId(stored(&header, "standard_cost_id")?)),
        completed_at: stored(&header, "completed_at")?,
        closed_at: stored(&header, "closed_at")?,
        good_quantity: stored_u32(&header, "good_quantity")?,
        scrap_quantity: stored_u32(&header, "scrap_quantity")?,
        planned_setup_minutes: stored(&header, "planned_setup_minutes")?,
        material_kinds: Vec::new(),
        consumptions: Vec::new(),
        losses: Vec::new(),
        labor: Vec::new(),
        machine: Vec::new(),
    };
    let result = ActualCostResult {
        components: ActualComponents {
            direct_material: stored(&header, "direct_material_cost")?,
            packaging: stored(&header, "packaging_cost")?,
            material_loss: stored(&header, "material_loss_cost")?,
            labor: stored(&header, "labor_cost")?,
            machine: stored(&header, "machine_cost")?,
            overhead: stored(&header, "overhead_cost")?,
            total: stored(&header, "total_cost")?,
        },
        unit_cost: stored(&header, "unit_cost")?,
        rework_cost: stored(&header, "rework_cost")?,
        lines,
        issues,
    };
    Ok(Some(ActualCostSource::Frozen {
        facts,
        result,
        frozen_at: stored(&header, "frozen_at")?,
        standard_unit: StandardUnitCost {
            direct_material: stored(&header, "standard_unit_direct_material_cost")?,
            packaging: stored(&header, "standard_unit_packaging_cost")?,
            labor: stored(&header, "standard_unit_labor_cost")?,
            machine: stored(&header, "standard_unit_machine_cost")?,
            overhead: stored(&header, "standard_unit_overhead_cost")?,
        },
    }))
}

/// Filtro do período de encerramento (datas UTC, fim inclusivo).
const CLOSED_IN_PERIOD: &str = "closed_at >= ($2::date)::timestamp AT TIME ZONE 'UTC' \
     AND closed_at < ($3::date + 1)::timestamp AT TIME ZONE 'UTC'";

fn stored_u64(row: &sqlx::postgres::PgRow, column: &str) -> Result<u64, CostingRepositoryError> {
    u64::try_from(stored::<i64>(row, column)?).map_err(|_| CostingRepositoryError::Storage)
}

/// SKU e produto atuais das variantes da página, numa única consulta pela porta do Catalog
/// (ADR-025), na mesma transação de leitura do relatório.
async fn page_variant_references(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    rows: &[sqlx::postgres::PgRow],
) -> Result<HashMap<VariantId, VariantReference>, CostingRepositoryError> {
    let ids = rows
        .iter()
        .map(|row| stored(row, "variant_id").map(VariantId))
        .collect::<Result<Vec<_>, CostingRepositoryError>>()?;
    variant_references_on_connection(connection, tenant_id, &ids)
        .await
        .map_err(map_database_error)
}

/// Rótulo da variante da linha; a FK composta garante que exista no tenant, então a ausência
/// é estado inconsistente.
fn reference_of(
    references: &HashMap<VariantId, VariantReference>,
    row: &sqlx::postgres::PgRow,
) -> Result<VariantReference, CostingRepositoryError> {
    let variant_id = VariantId(stored(row, "variant_id")?);
    references
        .get(&variant_id)
        .cloned()
        .ok_or(CostingRepositoryError::Storage)
}

/// Relatório de custo por ordem encerrada, só dos snapshots do Costing.
pub(super) async fn order_cost_report_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    period: ReportPeriod,
    variant_id: Option<VariantId>,
    limit: u32,
    offset: u32,
) -> Result<ReportPage<OrderCostReportRow>, CostingRepositoryError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT order_id, order_number, variant_id, good_quantity, scrap_quantity, \
         is_complete, total_cost, unit_cost, \
         to_char(closed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
         AS closed_text, standard_unit_total * good_quantity AS standard_total, \
         CASE WHEN total_cost IS NOT NULL AND good_quantity > 0 \
         THEN total_cost - standard_unit_total * good_quantity END AS variance_total \
         FROM costing_actual_costs WHERE tenant_id = $1 AND {CLOSED_IN_PERIOD} \
         AND ($4::uuid IS NULL OR variant_id = $4) \
         ORDER BY closed_at DESC, id LIMIT $5 OFFSET $6"
    )))
    .bind(tenant_id.0)
    .bind(period.from().to_string())
    .bind(period.to().to_string())
    .bind(variant_id.map(|id| id.0))
    .bind(i64::from(limit))
    .bind(i64::from(offset))
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?;
    let references = page_variant_references(connection, tenant_id, &rows).await?;
    let items = rows
        .iter()
        .map(|row| {
            Ok(OrderCostReportRow {
                order_id: stored(row, "order_id")?,
                order_number: stored_u32(row, "order_number")?,
                variant: reference_of(&references, row)?,
                closed_at: stored(row, "closed_text")?,
                good_quantity: stored_u32(row, "good_quantity")?,
                scrap_quantity: stored_u32(row, "scrap_quantity")?,
                is_complete: stored(row, "is_complete")?,
                actual_total: stored(row, "total_cost")?,
                unit_cost: stored(row, "unit_cost")?,
                standard_total: stored(row, "standard_total")?,
                variance_total: stored(row, "variance_total")?,
            })
        })
        .collect::<Result<Vec<_>, CostingRepositoryError>>()?;
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM costing_actual_costs WHERE tenant_id = $1 AND {CLOSED_IN_PERIOD} \
         AND ($4::uuid IS NULL OR variant_id = $4)"
    )))
    .bind(tenant_id.0)
    .bind(period.from().to_string())
    .bind(period.to().to_string())
    .bind(variant_id.map(|id| id.0))
    .fetch_one(&mut *connection)
    .await
    .map_err(map_database_error)?;
    Ok(ReportPage {
        items,
        total: u64::try_from(total).map_err(|_| CostingRepositoryError::Storage)?,
    })
}

/// Relatório de custo por variante: contagens de todas as ordens encerradas no período; somas,
/// média ponderada e variação só das completas; padrão vigente do cabeçalho do Costing.
pub(super) async fn variant_cost_report_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    period: ReportPeriod,
    limit: u32,
    offset: u32,
) -> Result<ReportPage<VariantCostReportRow>, CostingRepositoryError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT a.variant_id, count(*) AS orders, \
         count(*) FILTER (WHERE NOT a.is_complete) AS incomplete_orders, \
         COALESCE(sum(a.good_quantity) FILTER (WHERE a.is_complete), 0)::int8 AS good_quantity, \
         sum(a.total_cost) FILTER (WHERE a.is_complete) AS actual_total, \
         sum(a.total_cost - a.standard_unit_total * a.good_quantity) \
         FILTER (WHERE a.is_complete AND a.good_quantity > 0) AS variance_total, \
         (SELECT s.total_cost FROM costing_variant_cost_headers h \
         JOIN costing_standard_costs s \
         ON s.tenant_id = h.tenant_id AND s.id = h.current_standard_cost_id \
         WHERE h.tenant_id = a.tenant_id AND h.variant_id = a.variant_id) AS current_standard \
         FROM costing_actual_costs a WHERE a.tenant_id = $1 AND {CLOSED_IN_PERIOD} \
         GROUP BY a.tenant_id, a.variant_id ORDER BY a.variant_id LIMIT $4 OFFSET $5"
    )))
    .bind(tenant_id.0)
    .bind(period.from().to_string())
    .bind(period.to().to_string())
    .bind(i64::from(limit))
    .bind(i64::from(offset))
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?;
    let references = page_variant_references(connection, tenant_id, &rows).await?;
    let items = rows
        .iter()
        .map(|row| {
            let good_quantity = stored_u64(row, "good_quantity")?;
            let actual_total: Option<Decimal> = stored(row, "actual_total")?;
            Ok(VariantCostReportRow {
                variant: reference_of(&references, row)?,
                orders: stored_u64(row, "orders")?,
                incomplete_orders: stored_u64(row, "incomplete_orders")?,
                good_quantity,
                average_unit_cost: average_unit_cost(actual_total, good_quantity)
                    .map_err(CostingRepositoryError::Domain)?,
                actual_total,
                current_standard_unit_cost: stored(row, "current_standard")?,
                variance_total: stored(row, "variance_total")?,
            })
        })
        .collect::<Result<Vec<_>, CostingRepositoryError>>()?;
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(DISTINCT variant_id) FROM costing_actual_costs \
         WHERE tenant_id = $1 AND {CLOSED_IN_PERIOD}"
    )))
    .bind(tenant_id.0)
    .bind(period.from().to_string())
    .bind(period.to().to_string())
    .fetch_one(&mut *connection)
    .await
    .map_err(map_database_error)?;
    Ok(ReportPage {
        items,
        total: u64::try_from(total).map_err(|_| CostingRepositoryError::Storage)?,
    })
}
