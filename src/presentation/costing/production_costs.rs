//! Custo real, variação e relatórios de custo das ordens de produção (Ciclo 22, ADR-022).
//! Exigem `costing.read` e `production.read`; valores saem como texto decimal com 6 casas
//! (percentuais com 2). Linhas de mão de obra trazem só o `employee_id`.

use super::{format_cost, format_money, map_costing_error, rejected};
use crate::{
    bootstrap::AppState,
    catalog::VariantId,
    costing::{
        CivilDate,
        actual::{ActualComponents, ActualCostIssue, ActualCostLine},
        application::{
            ActualCostView, CostReportQuery, CostingOperation, OrderCostReportRow, ReportPage,
            VarianceView, VariantCostReportRow,
        },
    },
    presentation::{
        api_error::ApiError, catalog::VariantReferenceResponse, identity::authenticated_session,
    },
};
use axum::{
    Json,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::HeaderMap,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Serialize)]
pub(super) struct ComponentsResponse {
    direct_material: Option<String>,
    packaging: Option<String>,
    material_loss: Option<String>,
    labor: Option<String>,
    machine: Option<String>,
    overhead: Option<String>,
    total: Option<String>,
}

fn cost(value: Option<rust_decimal::Decimal>) -> Option<String> {
    value.map(format_cost)
}

fn date(value: Option<CivilDate>) -> Option<String> {
    value.map(|date| date.to_string())
}

pub(super) fn components_response(
    components: &ActualComponents,
    format: fn(rust_decimal::Decimal) -> String,
) -> ComponentsResponse {
    ComponentsResponse {
        direct_material: components.direct_material.map(format),
        packaging: components.packaging.map(format),
        material_loss: components.material_loss.map(format),
        labor: components.labor.map(format),
        machine: components.machine.map(format),
        overhead: components.overhead.map(format),
        total: components.total.map(format),
    }
}

#[derive(Serialize)]
struct ActualCostLineResponse {
    component: &'static str,
    source_kind: &'static str,
    source_id: Uuid,
    material_id: Option<Uuid>,
    movement_id: Option<Uuid>,
    base_quantity: Option<String>,
    over_planned_quantity: Option<String>,
    employee_id: Option<Uuid>,
    machine_id: Option<Uuid>,
    hours: Option<String>,
    work_date: Option<String>,
    rate_id: Option<Uuid>,
    rate: Option<String>,
    is_rework: bool,
    value: Option<String>,
}

fn quantity(value: Option<rust_decimal::Decimal>) -> Option<String> {
    value.map(|value| value.normalize().to_string())
}

fn line_response(line: &ActualCostLine) -> ActualCostLineResponse {
    ActualCostLineResponse {
        component: line.component.key(),
        source_kind: line.source_kind.key(),
        source_id: line.source_id,
        material_id: line.material_id.map(|id| id.0),
        movement_id: line.movement_id,
        base_quantity: quantity(line.base_quantity),
        over_planned_quantity: quantity(line.over_planned_quantity),
        employee_id: line.employee_id.map(|id| id.0),
        machine_id: line.machine_id.map(|id| id.0),
        hours: quantity(line.hours),
        work_date: date(line.work_date),
        rate_id: line.rate_id,
        rate: cost(line.rate),
        is_rework: line.is_rework,
        value: cost(line.value),
    }
}

#[derive(Serialize)]
struct ActualCostIssueResponse {
    code: &'static str,
    source_id: Uuid,
    reference_id: Option<Uuid>,
    work_date: Option<String>,
}

fn issue_response(issue: &ActualCostIssue) -> ActualCostIssueResponse {
    ActualCostIssueResponse {
        code: issue.code.key(),
        source_id: issue.source_id,
        reference_id: issue.reference_id,
        work_date: date(issue.work_date),
    }
}

#[derive(Serialize)]
pub(super) struct ActualCostResponse {
    order_id: Uuid,
    order_number: u32,
    variant_id: Uuid,
    status: &'static str,
    is_provisional: bool,
    is_complete: bool,
    good_quantity: u32,
    scrap_quantity: u32,
    components: ComponentsResponse,
    unit_cost: Option<String>,
    rework_cost: Option<String>,
    frozen_at: Option<String>,
    lines: Vec<ActualCostLineResponse>,
    issues: Vec<ActualCostIssueResponse>,
}

fn actual_cost_response(view: &ActualCostView) -> ActualCostResponse {
    ActualCostResponse {
        order_id: view.order_id,
        order_number: view.order_number,
        variant_id: view.variant_id.0,
        status: view.status.key(),
        is_provisional: view.is_provisional,
        is_complete: view.is_complete(),
        good_quantity: view.good_quantity,
        scrap_quantity: view.scrap_quantity,
        components: components_response(&view.result.components, format_cost),
        unit_cost: cost(view.result.unit_cost),
        rework_cost: cost(view.result.rework_cost),
        frozen_at: view.frozen_at.clone(),
        lines: view.result.lines.iter().map(line_response).collect(),
        issues: view.result.issues.iter().map(issue_response).collect(),
    }
}

pub(super) async fn actual_cost(
    State(state): State<AppState>,
    Path(order_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<ActualCostResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let view = state
        .costing
        .get_actual_cost(&actor, order_id)
        .await
        .map_err(map_costing_error)?;
    Ok(Json(actual_cost_response(&view)))
}

#[derive(Serialize)]
pub(super) struct VarianceResponse {
    order_id: Uuid,
    standard_cost_id: Uuid,
    is_provisional: bool,
    good_quantity: u32,
    standard_unit: ComponentsResponse,
    standard: ComponentsResponse,
    actual: ComponentsResponse,
    variance: ComponentsResponse,
    variance_percent: ComponentsResponse,
    planned_setup_minutes: String,
    rework_cost: Option<String>,
}

fn variance_response(view: &VarianceView) -> VarianceResponse {
    VarianceResponse {
        order_id: view.order_id,
        standard_cost_id: view.standard_cost_id.0,
        is_provisional: view.is_provisional,
        good_quantity: view.good_quantity,
        standard_unit: components_response(&view.variance.standard_unit, format_cost),
        standard: components_response(&view.variance.standard, format_cost),
        actual: components_response(&view.variance.actual, format_cost),
        variance: components_response(&view.variance.variance, format_cost),
        variance_percent: components_response(&view.variance.variance_percent, format_money),
        planned_setup_minutes: format_cost(view.planned_setup_minutes),
        rework_cost: cost(view.rework_cost),
    }
}

pub(super) async fn variance(
    State(state): State<AppState>,
    Path(order_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<VarianceResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let view = state
        .costing
        .get_variance(&actor, order_id)
        .await
        .map_err(map_costing_error)?;
    Ok(Json(variance_response(&view)))
}

/// Filtros dos relatórios de custo; datas validadas no caso de uso, depois da autorização.
#[derive(Deserialize)]
pub(super) struct CostReportParams {
    closed_from: Option<String>,
    closed_to: Option<String>,
    variant_id: Option<Uuid>,
    #[serde(default = "default_report_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

const fn default_report_limit() -> u32 {
    50
}

impl CostReportParams {
    fn into_query(self) -> CostReportQuery {
        CostReportQuery {
            closed_from: self.closed_from,
            closed_to: self.closed_to,
            variant_id: self.variant_id.map(VariantId),
            limit: self.limit,
            offset: self.offset,
        }
    }
}

#[derive(Serialize)]
pub(super) struct ReportPageResponse<T> {
    items: Vec<T>,
    limit: u32,
    offset: u32,
    total: u64,
}

#[derive(Serialize)]
pub(super) struct OrderCostReportRowResponse {
    order_id: Uuid,
    order_number: u32,
    #[serde(flatten)]
    variant: VariantReferenceResponse,
    closed_at: String,
    good_quantity: u32,
    scrap_quantity: u32,
    is_complete: bool,
    actual_total: Option<String>,
    unit_cost: Option<String>,
    standard_total: String,
    variance_total: Option<String>,
}

fn order_row_response(row: &OrderCostReportRow) -> OrderCostReportRowResponse {
    OrderCostReportRowResponse {
        order_id: row.order_id,
        order_number: row.order_number,
        variant: VariantReferenceResponse::from(&row.variant),
        closed_at: row.closed_at.clone(),
        good_quantity: row.good_quantity,
        scrap_quantity: row.scrap_quantity,
        is_complete: row.is_complete,
        actual_total: cost(row.actual_total),
        unit_cost: cost(row.unit_cost),
        standard_total: format_cost(row.standard_total),
        variance_total: cost(row.variance_total),
    }
}

#[derive(Serialize)]
pub(super) struct VariantCostReportRowResponse {
    #[serde(flatten)]
    variant: VariantReferenceResponse,
    orders: u64,
    incomplete_orders: u64,
    good_quantity: u64,
    actual_total: Option<String>,
    average_unit_cost: Option<String>,
    current_standard_unit_cost: Option<String>,
    variance_total: Option<String>,
}

fn variant_row_response(row: &VariantCostReportRow) -> VariantCostReportRowResponse {
    VariantCostReportRowResponse {
        variant: VariantReferenceResponse::from(&row.variant),
        orders: row.orders,
        incomplete_orders: row.incomplete_orders,
        good_quantity: row.good_quantity,
        actual_total: cost(row.actual_total),
        average_unit_cost: cost(row.average_unit_cost),
        current_standard_unit_cost: cost(row.current_standard_unit_cost),
        variance_total: cost(row.variance_total),
    }
}

fn page_response<T, R>(
    page: &ReportPage<T>,
    limit: u32,
    offset: u32,
    row: impl Fn(&T) -> R,
) -> ReportPageResponse<R> {
    ReportPageResponse {
        items: page.items.iter().map(row).collect(),
        limit,
        offset,
        total: page.total,
    }
}

pub(super) async fn order_cost_report(
    State(state): State<AppState>,
    headers: HeaderMap,
    params: Result<Query<CostReportParams>, QueryRejection>,
) -> Result<Json<ReportPageResponse<OrderCostReportRowResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(params)) = params else {
        return Err(rejected(&state, &actor, CostingOperation::ReadProduction).await);
    };
    let query = params.into_query();
    let (limit, offset) = (query.limit, query.offset);
    let page = state
        .costing
        .order_cost_report(&actor, query)
        .await
        .map_err(map_costing_error)?;
    Ok(Json(page_response(
        &page,
        limit,
        offset,
        order_row_response,
    )))
}

pub(super) async fn variant_cost_report(
    State(state): State<AppState>,
    headers: HeaderMap,
    params: Result<Query<CostReportParams>, QueryRejection>,
) -> Result<Json<ReportPageResponse<VariantCostReportRowResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(params)) = params else {
        return Err(rejected(&state, &actor, CostingOperation::ReadProduction).await);
    };
    let query = params.into_query();
    let (limit, offset) = (query.limit, query.offset);
    let page = state
        .costing
        .variant_cost_report(&actor, query)
        .await
        .map_err(map_costing_error)?;
    Ok(Json(page_response(
        &page,
        limit,
        offset,
        variant_row_response,
    )))
}
