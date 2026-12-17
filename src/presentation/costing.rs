//! Rotas administrativas de Costing em `/api/v1/admin/costing` (ADR-022). Os handlers só
//! traduzem HTTP: autenticam (401), delegam a autorização (403), a validação (422) e as
//! regras (404/409) ao `CostingService`. Valores monetários e quantidades saem como texto
//! decimal exato (D15): custos, taxas e minutos com 6 casas; preço e margens com 2.

use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    catalog::{ProductId, VariantId, VariantStatus},
    costing::{
        COST_SCALE, ComponentTotals, CostEstimate, ItemCostLine, MARGIN_SCALE, MachineRateInput,
        Margin, OperationCostLine, OverheadLine, OverheadRateId, Pendency, RateInput,
        StandardCostId,
        application::{
            ConflictKind, CostingApplicationError, CostingOperation, EffectiveOverheadRate,
            OverheadRateRecord, PriceRecord, ProductCostSummaryView, StandardCostRecord,
            StandardCostSummaryRecord, VariantCostRowView, VariantCostView,
        },
    },
    identity::application::AuthenticatedSession,
    presentation::{api_error::ApiError, identity::authenticated_session},
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

mod production_costs;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/costing/variants/{variant_id}/cost",
            get(variant_cost),
        )
        .route(
            "/api/v1/admin/costing/variants/{variant_id}/standard-costs",
            get(list_standard_costs).post(fix_standard_cost),
        )
        .route(
            "/api/v1/admin/costing/standard-costs/{standard_cost_id}",
            get(get_standard_cost),
        )
        .route(
            "/api/v1/admin/costing/products/{product_id}/cost-summary",
            get(product_cost_summary),
        )
        .route(
            "/api/v1/admin/costing/overhead-rates",
            get(list_overhead_rates).post(add_overhead_rate),
        )
        .route(
            "/api/v1/admin/costing/overhead-rates/effective",
            get(effective_overhead_rate),
        )
        .route(
            "/api/v1/admin/costing/overhead-rates/{rate_id}/cancel",
            post(cancel_overhead_rate),
        )
        .route(
            "/api/v1/admin/costing/production-orders/{order_id}/actual-cost",
            get(production_costs::actual_cost),
        )
        .route(
            "/api/v1/admin/costing/production-orders/{order_id}/variance",
            get(production_costs::variance),
        )
        .route(
            "/api/v1/admin/costing/reports/production-orders",
            get(production_costs::order_cost_report),
        )
        .route(
            "/api/v1/admin/costing/reports/variants",
            get(production_costs::variant_cost_report),
        )
}

#[derive(Deserialize)]
struct PageQuery {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

#[derive(Deserialize)]
struct EffectiveQuery {
    date: Option<String>,
}

/// Taxa como texto decimal exato (no máximo 6 casas), nunca número JSON; campos extras são
/// recusados (`additionalProperties: false`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OverheadRateRequest {
    hourly_rate: String,
    effective_from: String,
}

#[derive(Serialize)]
struct OverheadRateResponse {
    id: Uuid,
    hourly_rate: String,
    effective_from: String,
    status: &'static str,
    created_by_user_id: Uuid,
    created_at: String,
    cancelled_by_user_id: Option<Uuid>,
    cancelled_at: Option<String>,
}

#[derive(Serialize)]
struct EffectiveOverheadRateResponse {
    date: String,
    rate: Option<OverheadRateResponse>,
}

#[derive(Serialize)]
struct AppliedRateResponse {
    rate_id: Uuid,
    hourly_rate: String,
    effective_from: String,
}

#[derive(Serialize)]
struct AppliedMachineRateResponse {
    rate_id: Uuid,
    hourly_rate: String,
    effective_from: String,
    depreciation_per_hour: String,
    energy_per_hour: String,
    maintenance_per_hour: String,
}

#[derive(Serialize)]
struct ItemLineResponse {
    position: u16,
    material_id: Uuid,
    kind: &'static str,
    base_quantity: String,
    base_unit: &'static str,
    planned_loss_percent: String,
    gross_quantity: String,
    average_unit_cost: Option<String>,
    cost: Option<String>,
}

#[derive(Serialize)]
struct OperationLineResponse {
    sequence: u16,
    name: String,
    work_center_id: Uuid,
    machine_id: Option<Uuid>,
    setup_minutes: String,
    per_unit_minutes: String,
    labor_rate: Option<AppliedRateResponse>,
    labor_cost: Option<String>,
    machine_rate: Option<AppliedMachineRateResponse>,
    machine_cost: Option<String>,
}

#[derive(Serialize)]
struct OverheadLineResponse {
    direct_labor_minutes: String,
    direct_labor_hours: String,
    rate: Option<AppliedRateResponse>,
    cost: Option<String>,
}

#[derive(Serialize)]
struct TotalsResponse {
    direct_material: Option<String>,
    packaging: Option<String>,
    labor: Option<String>,
    machine: Option<String>,
    overhead: Option<String>,
    total: Option<String>,
}

#[derive(Serialize)]
struct PendencyResponse {
    kind: &'static str,
    material_id: Option<Uuid>,
    work_center_id: Option<Uuid>,
    machine_id: Option<Uuid>,
}

#[derive(Serialize)]
struct EstimateResponse {
    status: &'static str,
    reference_date: String,
    specification_version_id: Option<Uuid>,
    specification_version_number: Option<u32>,
    items: Option<Vec<ItemLineResponse>>,
    operations: Option<Vec<OperationLineResponse>>,
    overhead: Option<OverheadLineResponse>,
    totals: Option<TotalsResponse>,
    pendencies: Vec<PendencyResponse>,
}

#[derive(Serialize)]
struct StandardCostSummaryResponse {
    id: Uuid,
    variant_id: Uuid,
    specification_version_id: Uuid,
    specification_version_number: u32,
    specification_version_is_current: bool,
    is_current: bool,
    reference_date: String,
    total_cost: String,
    created_by_user_id: Uuid,
    created_at: String,
}

/// Snapshot completo: o resumo mais a composição gravada.
#[derive(Serialize)]
struct StandardCostResponse {
    #[serde(flatten)]
    summary: StandardCostSummaryResponse,
    items: Vec<ItemLineResponse>,
    operations: Vec<OperationLineResponse>,
    overhead: OverheadLineResponse,
    totals: TotalsResponse,
}

#[derive(Serialize)]
struct PriceResponse {
    amount: String,
    currency: &'static str,
}

#[derive(Serialize)]
struct MarginResponse {
    amount: Option<String>,
    percent: Option<String>,
}

#[derive(Serialize)]
struct VariantCostResponse {
    variant_id: Uuid,
    product_id: Uuid,
    variant_status: &'static str,
    estimate: EstimateResponse,
    current_standard_cost: Option<StandardCostSummaryResponse>,
    price: Option<PriceResponse>,
    estimated_margin: MarginResponse,
    standard_margin: MarginResponse,
}

#[derive(Serialize)]
struct VariantCostRowResponse {
    variant_id: Uuid,
    sku: String,
    variant_status: &'static str,
    estimate_status: &'static str,
    estimated_cost: Option<String>,
    standard_cost: Option<String>,
    price: Option<PriceResponse>,
    estimated_margin: MarginResponse,
    standard_margin: MarginResponse,
}

#[derive(Serialize)]
struct ProductCostSummaryResponse {
    product_id: Uuid,
    reference_date: String,
    variants: Vec<VariantCostRowResponse>,
    min_estimated_cost: Option<String>,
    max_estimated_cost: Option<String>,
    min_standard_cost: Option<String>,
    max_standard_cost: Option<String>,
    incomplete_count: usize,
    without_specification_count: usize,
    without_standard_count: usize,
    truncated: bool,
}

fn default_limit() -> u32 {
    25
}

/// Corpo ou consulta malformados: responde `403` quando falta permissão e `422` caso
/// contrário, preservando a ordem 401 → 403 → 422.
async fn rejected(
    state: &AppState,
    actor: &AuthenticatedSession,
    operation: CostingOperation,
) -> ApiError {
    match state.costing.authorize(actor, operation).await {
        Ok(_) => ApplicationError::Validation.into(),
        Err(error) => map_costing_error(error),
    }
}

/// `Idempotency-Key` ausente ou que não é UUID vira `None`; o caso de uso responde `422`
/// depois da autorização.
fn idempotency_key(headers: &HeaderMap) -> Option<Uuid> {
    headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value).ok())
}

fn format_fixed(value: Decimal, places: u32) -> String {
    let mut value = value;
    value.rescale(places);
    value.to_string()
}

/// Custos, taxas e minutos: sempre 6 casas fixas.
fn format_cost(value: Decimal) -> String {
    format_fixed(value, COST_SCALE)
}

/// Preço e margens: sempre 2 casas fixas.
fn format_money(value: Decimal) -> String {
    format_fixed(value, MARGIN_SCALE)
}

/// Quantidades e perda planejada: sem zeros à direita (D15).
fn format_quantity(value: Decimal) -> String {
    value.normalize().to_string()
}

const fn variant_status_key(status: VariantStatus) -> &'static str {
    match status {
        VariantStatus::Active => "active",
        VariantStatus::Archived => "archived",
    }
}

fn applied_rate<Id>(rate: &RateInput<Id>, id: impl Fn(&Id) -> Uuid) -> AppliedRateResponse {
    AppliedRateResponse {
        rate_id: id(&rate.rate_id),
        hourly_rate: format_cost(rate.hourly_rate),
        effective_from: rate.effective_from.to_string(),
    }
}

fn applied_machine_rate(rate: &MachineRateInput) -> AppliedMachineRateResponse {
    AppliedMachineRateResponse {
        rate_id: rate.rate.rate_id.0,
        hourly_rate: format_cost(rate.rate.hourly_rate),
        effective_from: rate.rate.effective_from.to_string(),
        depreciation_per_hour: format_cost(rate.depreciation_per_hour),
        energy_per_hour: format_cost(rate.energy_per_hour),
        maintenance_per_hour: format_cost(rate.maintenance_per_hour),
    }
}

fn item_line_response(line: &ItemCostLine) -> ItemLineResponse {
    ItemLineResponse {
        position: line.item.position,
        material_id: line.item.material_id.0,
        kind: line.item.kind.key(),
        base_quantity: format_quantity(line.item.base_quantity),
        base_unit: line.item.base_unit.code(),
        planned_loss_percent: format_quantity(line.item.planned_loss_percent),
        gross_quantity: format_quantity(line.gross_quantity),
        average_unit_cost: line.item.average_unit_cost.map(format_cost),
        cost: line.cost.map(format_cost),
    }
}

fn operation_line_response(line: &OperationCostLine) -> OperationLineResponse {
    let operation = &line.operation;
    OperationLineResponse {
        sequence: operation.sequence,
        name: operation.name.clone(),
        work_center_id: operation.work_center_id.0,
        machine_id: operation.machine_id.map(|machine| machine.0),
        setup_minutes: format_cost(operation.setup_minutes),
        per_unit_minutes: format_cost(operation.per_unit_minutes),
        labor_rate: operation
            .labor_rate
            .as_ref()
            .map(|rate| applied_rate(rate, |id| id.0)),
        labor_cost: line.labor_cost.map(format_cost),
        machine_rate: operation.machine_rate.as_ref().map(applied_machine_rate),
        machine_cost: line.machine_cost.map(format_cost),
    }
}

fn overhead_line_response(line: &OverheadLine) -> OverheadLineResponse {
    OverheadLineResponse {
        direct_labor_minutes: format_cost(line.direct_labor_minutes),
        direct_labor_hours: format_cost(line.direct_labor_hours),
        rate: line.rate.as_ref().map(|rate| applied_rate(rate, |id| id.0)),
        cost: line.cost.map(format_cost),
    }
}

fn totals_response(totals: &ComponentTotals) -> TotalsResponse {
    TotalsResponse {
        direct_material: totals.direct_material.map(format_cost),
        packaging: totals.packaging.map(format_cost),
        labor: totals.labor.map(format_cost),
        machine: totals.machine.map(format_cost),
        overhead: totals.overhead.map(format_cost),
        total: totals.total.map(format_cost),
    }
}

fn pendency_response(pendency: &Pendency) -> PendencyResponse {
    let (material_id, work_center_id, machine_id) = match pendency {
        Pendency::MaterialWithoutCost(material) => (Some(material.0), None, None),
        Pendency::LaborRateMissing(center) => (None, Some(center.0), None),
        Pendency::MachineRateMissing(machine) => (None, None, Some(machine.0)),
        Pendency::OverheadRateMissing => (None, None, None),
    };
    PendencyResponse {
        kind: pendency.kind(),
        material_id,
        work_center_id,
        machine_id,
    }
}

fn estimate_response(estimate: &CostEstimate) -> EstimateResponse {
    let composition = estimate.composition.as_ref();
    EstimateResponse {
        status: estimate.status.key(),
        reference_date: estimate.reference_date.to_string(),
        specification_version_id: composition.map(|composition| composition.version_id.0),
        specification_version_number: composition.map(|composition| composition.version_number),
        items: composition
            .map(|composition| composition.items.iter().map(item_line_response).collect()),
        operations: composition.map(|composition| {
            composition
                .operations
                .iter()
                .map(operation_line_response)
                .collect()
        }),
        overhead: composition.map(|composition| overhead_line_response(&composition.overhead)),
        totals: composition.map(|composition| totals_response(&composition.totals)),
        pendencies: estimate.pendencies.iter().map(pendency_response).collect(),
    }
}

fn standard_summary_response(record: &StandardCostSummaryRecord) -> StandardCostSummaryResponse {
    StandardCostSummaryResponse {
        id: record.id.0,
        variant_id: record.variant_id.0,
        specification_version_id: record.specification_version_id.0,
        specification_version_number: record.specification_version_number,
        specification_version_is_current: record.specification_version_is_current,
        is_current: record.is_current,
        reference_date: record.reference_date.to_string(),
        total_cost: format_cost(record.total_cost),
        created_by_user_id: record.created_by_user_id.0,
        created_at: record.created_at.clone(),
    }
}

fn standard_cost_response(record: &StandardCostRecord) -> StandardCostResponse {
    let composition = &record.standard.composition;
    StandardCostResponse {
        summary: standard_summary_response(&record.summary),
        items: composition.items.iter().map(item_line_response).collect(),
        operations: composition
            .operations
            .iter()
            .map(operation_line_response)
            .collect(),
        overhead: overhead_line_response(&composition.overhead),
        totals: totals_response(&composition.totals),
    }
}

fn price_response(price: &PriceRecord) -> PriceResponse {
    PriceResponse {
        amount: format_money(price.amount),
        currency: price.currency.code(),
    }
}

fn margin_response(margin: &Margin) -> MarginResponse {
    MarginResponse {
        amount: margin.amount.map(format_money),
        percent: margin.percent.map(format_money),
    }
}

fn variant_row_response(row: &VariantCostRowView) -> VariantCostRowResponse {
    VariantCostRowResponse {
        variant_id: row.variant_id.0,
        sku: row.sku.clone(),
        variant_status: variant_status_key(row.variant_status),
        estimate_status: row.estimate_status.key(),
        estimated_cost: row.estimated_cost.map(format_cost),
        standard_cost: row.standard_cost.map(format_cost),
        price: row.price.as_ref().map(price_response),
        estimated_margin: margin_response(&row.estimated_margin),
        standard_margin: margin_response(&row.standard_margin),
    }
}

fn product_summary_response(view: &ProductCostSummaryView) -> ProductCostSummaryResponse {
    let totals = &view.totals;
    ProductCostSummaryResponse {
        product_id: view.product_id.0,
        reference_date: view.reference_date.to_string(),
        variants: view.rows.iter().map(variant_row_response).collect(),
        min_estimated_cost: totals.min_estimated_cost.map(format_cost),
        max_estimated_cost: totals.max_estimated_cost.map(format_cost),
        min_standard_cost: totals.min_standard_cost.map(format_cost),
        max_standard_cost: totals.max_standard_cost.map(format_cost),
        incomplete_count: totals.incomplete_count,
        without_specification_count: totals.without_specification_count,
        without_standard_count: totals.without_standard_count,
        truncated: view.truncated,
    }
}

fn variant_cost_response(view: &VariantCostView) -> VariantCostResponse {
    VariantCostResponse {
        variant_id: view.variant_id.0,
        product_id: view.product_id.0,
        variant_status: variant_status_key(view.variant_status),
        estimate: estimate_response(&view.estimate),
        current_standard_cost: view
            .current_standard_cost
            .as_ref()
            .map(standard_summary_response),
        price: view.price.as_ref().map(price_response),
        estimated_margin: margin_response(&view.estimated_margin),
        standard_margin: margin_response(&view.standard_margin),
    }
}

fn overhead_rate_response(record: OverheadRateRecord) -> OverheadRateResponse {
    OverheadRateResponse {
        id: record.id.0,
        hourly_rate: format_cost(record.hourly_rate.value()),
        effective_from: record.effective_from.to_string(),
        status: if record.cancelled_at.is_some() {
            "cancelled"
        } else {
            "active"
        },
        created_by_user_id: record.created_by_user_id.0,
        created_at: record.created_at,
        cancelled_by_user_id: record.cancelled_by_user_id.map(|user| user.0),
        cancelled_at: record.cancelled_at,
    }
}

fn effective_response(effective: EffectiveOverheadRate) -> EffectiveOverheadRateResponse {
    EffectiveOverheadRateResponse {
        date: effective.date.to_string(),
        rate: effective.rate.map(overhead_rate_response),
    }
}

async fn variant_cost(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<VariantCostResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let view = state
        .costing
        .variant_cost(&actor, VariantId(variant_id))
        .await
        .map_err(map_costing_error)?;
    Ok(Json(variant_cost_response(&view)))
}

async fn fix_standard_cost(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<StandardCostResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let record = state
        .costing
        .fix_standard_cost(&actor, idempotency_key(&headers), VariantId(variant_id))
        .await
        .map_err(map_costing_error)?;
    Ok((StatusCode::CREATED, Json(standard_cost_response(&record))))
}

async fn list_standard_costs(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Vec<StandardCostSummaryResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(query)) = query else {
        return Err(rejected(&state, &actor, CostingOperation::Read).await);
    };
    let records = state
        .costing
        .list_standard_costs(&actor, VariantId(variant_id), query.limit, query.offset)
        .await
        .map_err(map_costing_error)?;
    Ok(Json(
        records.iter().map(standard_summary_response).collect(),
    ))
}

async fn get_standard_cost(
    State(state): State<AppState>,
    Path(standard_cost_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<StandardCostResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let record = state
        .costing
        .get_standard_cost(&actor, StandardCostId(standard_cost_id))
        .await
        .map_err(map_costing_error)?;
    Ok(Json(standard_cost_response(&record)))
}

async fn product_cost_summary(
    State(state): State<AppState>,
    Path(product_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<ProductCostSummaryResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let view = state
        .costing
        .product_cost_summary(&actor, ProductId(product_id))
        .await
        .map_err(map_costing_error)?;
    Ok(Json(product_summary_response(&view)))
}

async fn list_overhead_rates(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Vec<OverheadRateResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(query)) = query else {
        return Err(rejected(&state, &actor, CostingOperation::Read).await);
    };
    let records = state
        .costing
        .list_overhead_rates(&actor, query.limit, query.offset)
        .await
        .map_err(map_costing_error)?;
    Ok(Json(
        records.into_iter().map(overhead_rate_response).collect(),
    ))
}

async fn add_overhead_rate(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<OverheadRateRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<OverheadRateResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, CostingOperation::Manage).await);
    };
    let record = state
        .costing
        .add_overhead_rate(
            &actor,
            idempotency_key(&headers),
            &payload.hourly_rate,
            &payload.effective_from,
        )
        .await
        .map_err(map_costing_error)?;
    Ok((StatusCode::CREATED, Json(overhead_rate_response(record))))
}

async fn effective_overhead_rate(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<EffectiveQuery>, QueryRejection>,
) -> Result<Json<EffectiveOverheadRateResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(query)) = query else {
        return Err(rejected(&state, &actor, CostingOperation::Read).await);
    };
    let effective = state
        .costing
        .effective_overhead_rate(&actor, query.date.as_deref())
        .await
        .map_err(map_costing_error)?;
    Ok(Json(effective_response(effective)))
}

async fn cancel_overhead_rate(
    State(state): State<AppState>,
    Path(rate_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<OverheadRateResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let record = state
        .costing
        .cancel_overhead_rate(&actor, OverheadRateId(rate_id))
        .await
        .map_err(map_costing_error)?;
    Ok(Json(overhead_rate_response(record)))
}

fn map_costing_error(error: CostingApplicationError) -> ApiError {
    let error = match error {
        CostingApplicationError::Validation => ApplicationError::Validation,
        CostingApplicationError::Unauthenticated => ApplicationError::Unauthenticated,
        CostingApplicationError::Forbidden => ApplicationError::Forbidden,
        CostingApplicationError::NotFound => ApplicationError::NotFound,
        CostingApplicationError::Storage => ApplicationError::Unavailable,
        CostingApplicationError::Conflict(kind) => {
            let (code, message) = conflict_detail(kind);
            return ApiError::refined(ApplicationError::Conflict, code, message);
        }
    };
    error.into()
}

const fn conflict_detail(kind: ConflictKind) -> (&'static str, &'static str) {
    match kind {
        ConflictKind::IncompleteEstimate => (
            "incomplete_estimate",
            "The estimate is incomplete; see the pendencies of the variant cost.",
        ),
        ConflictKind::NoCurrentSpecification => (
            "no_current_specification",
            "The variant has no current approved specification version.",
        ),
        ConflictKind::ArchivedVariant => (
            "archived_variant",
            "An archived variant cannot receive a new standard cost.",
        ),
        ConflictKind::IdempotencyKeyReused => (
            "idempotency_key_reused",
            "This Idempotency-Key was already used with different data.",
        ),
        ConflictKind::RateNotAfterLatest => (
            "rate_not_after_latest",
            "The rate must start after the latest non-cancelled rate.",
        ),
        ConflictKind::RateBeforeToday => (
            "rate_before_today",
            "A rate adjustment cannot start before today (UTC).",
        ),
        ConflictKind::RateAlreadyEffective => (
            "rate_already_effective",
            "A rate that is already in effect cannot be cancelled.",
        ),
        ConflictKind::NotStarted => (
            "not_started",
            "The production order has not started; it has no actual cost.",
        ),
    }
}
