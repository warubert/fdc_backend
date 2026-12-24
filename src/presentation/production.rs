//! Rotas administrativas de Production em `/api/v1/admin/production` (ADR-023). Os handlers só
//! traduzem HTTP: autenticam (401), delegam a autorização (403), a validação (422) e as regras
//! (404/409) ao `ProductionService`. Quantidades e minutos saem como texto decimal exato, sem
//! zeros à direita; nenhuma resposta contém custo, valor ou taxa (FR-029).

use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    catalog::VariantId,
    identity::application::AuthenticatedSession,
    materials::MaterialId,
    presentation::{
        api_error::ApiError, catalog::VariantReferenceResponse, identity::authenticated_session,
    },
    production::{
        OperationTransition, ProductionOperationId, ProductionOrderId,
        application::{
            ActorStamp, ConflictKind, CreateOrderInput, EntryHeader, EntryKind,
            MaterialConsumptionInput, MaterialConsumptionRecord, MaterialLossInput,
            MaterialLossRecord, OperationExecution, OrderAvailability, OrderListQuery,
            OrderOperationRecord, OutputInput, OutputReportQuery, ProductionApplicationError,
            ProductionEntryRecord, ProductionOperation, ProductionOrderRecord,
            ProductionOrderSummaryRecord, ProductionOutputRecord, ScrapEntryInput,
            ScrapEntryRecord, TimeEntryInput, TimeEntryRecord, TimeResource, UpdateOrderInput,
        },
    },
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/production/orders",
            get(list_orders).post(create_order),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}",
            get(get_order).put(update_order),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/refresh-specification",
            post(refresh_specification),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/plan",
            post(plan_order),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/availability",
            get(order_availability),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/material-usage",
            get(material_usage),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/release",
            post(release_order),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/cancel",
            post(cancel_order),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/material-consumptions",
            get(list_material_consumptions).post(record_material_consumption),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/material-consumptions/{entry_id}/reverse",
            post(reverse_material_consumption),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/material-losses",
            get(list_material_losses).post(record_material_loss),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/material-losses/{entry_id}/reverse",
            post(reverse_material_loss),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/outputs",
            get(list_outputs).post(record_output),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/outputs/{entry_id}/reverse",
            post(reverse_output),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/complete",
            post(complete_order),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/close",
            post(close_order),
        )
        .route(
            "/api/v1/admin/production/reports/output",
            get(output_report),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/scrap-entries",
            get(list_scrap_entries).post(record_scrap_entry),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/scrap-entries/{entry_id}/reverse",
            post(reverse_scrap_entry),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/labor-entries",
            get(list_labor_entries).post(record_labor_entry),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/labor-entries/{entry_id}/reverse",
            post(reverse_labor_entry),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/machine-entries",
            get(list_machine_entries).post(record_machine_entry),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/machine-entries/{entry_id}/reverse",
            post(reverse_machine_entry),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/start",
            post(start_order),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/pause",
            post(pause_order),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/resume",
            post(resume_order),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/operations/{operation_id}/start",
            post(start_operation),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/operations/{operation_id}/pause",
            post(pause_operation),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/operations/{operation_id}/resume",
            post(resume_operation),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/operations/{operation_id}/complete",
            post(complete_operation),
        )
}

/// Campos extras são recusados (`additionalProperties: false`). Prazo e observação ausentes ou
/// nulos significam "sem valor".
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateOrderRequest {
    variant_id: Uuid,
    quantity: i64,
    #[serde(default)]
    due_date: Option<String>,
    #[serde(default)]
    note: Option<String>,
}

/// Substituição completa dos campos editáveis do rascunho.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateOrderRequest {
    revision: i64,
    quantity: i64,
    #[serde(default)]
    due_date: Option<String>,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevisionRequest {
    revision: i64,
}

#[derive(Deserialize)]
struct ListQuery {
    status: Option<String>,
    variant_id: Option<Uuid>,
    due_from: Option<String>,
    due_to: Option<String>,
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

fn default_limit() -> u32 {
    25
}

#[derive(Serialize)]
struct ProductionOrderSummaryResponse {
    id: Uuid,
    number: u32,
    variant_id: Uuid,
    quantity: u32,
    due_date: Option<String>,
    status: &'static str,
    specification_version_id: Uuid,
    specification_version_number: u32,
    created_at: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelOrderRequest {
    reason: String,
}

#[derive(Serialize)]
struct ActorResponse {
    user_id: Uuid,
    at: String,
}

#[derive(Serialize)]
struct CancelledResponse {
    user_id: Uuid,
    at: String,
    reason: String,
}

#[derive(Serialize)]
struct PlannedMaterialResponse {
    position: u16,
    material_id: Uuid,
    kind: &'static str,
    base_quantity: String,
    base_unit: &'static str,
    planned_loss_percent: String,
    required_quantity: String,
}

#[derive(Serialize)]
struct PlannedOperationResponse {
    id: Uuid,
    sequence: u32,
    name: String,
    work_center_id: Uuid,
    machine_id: Option<Uuid>,
    setup_minutes: String,
    per_unit_minutes: String,
    planned_minutes: String,
    status: &'static str,
    started_at: Option<String>,
    completed_at: Option<String>,
    status_changed_at: Option<String>,
}

/// Operação da ordem nas respostas das transições (`OrderOperation`).
#[derive(Serialize)]
struct OperationResponse {
    id: Uuid,
    sequence: u32,
    name: String,
    work_center_id: Uuid,
    machine_id: Option<Uuid>,
    status: &'static str,
    started_at: Option<String>,
    completed_at: Option<String>,
    status_changed_at: Option<String>,
}

#[derive(Serialize)]
struct PauseResponse {
    paused_at: String,
    paused_by_user_id: Uuid,
    reason: String,
    resumed_at: Option<String>,
    resumed_by_user_id: Option<Uuid>,
}

#[derive(Serialize)]
struct ReservationResponse {
    id: Uuid,
    material_id: Uuid,
    quantity: String,
    consumed_quantity: String,
    status: &'static str,
    created_at: String,
    released_at: Option<String>,
}

#[derive(Serialize)]
struct ProductionOrderResponse {
    id: Uuid,
    number: u32,
    variant_id: Uuid,
    quantity: u32,
    due_date: Option<String>,
    status: &'static str,
    specification_version_id: Uuid,
    specification_version_number: u32,
    created_at: String,
    note: Option<String>,
    revision: u32,
    standard_cost_id: Option<Uuid>,
    materials: Vec<PlannedMaterialResponse>,
    operations: Vec<PlannedOperationResponse>,
    reservations: Vec<ReservationResponse>,
    created_by: ActorResponse,
    planned: Option<ActorResponse>,
    released: Option<ActorResponse>,
    cancelled: Option<CancelledResponse>,
    started_at: Option<String>,
    started_by_user_id: Option<Uuid>,
    pauses: Vec<PauseResponse>,
    good_quantity: u32,
    scrap_quantity: u32,
    completed_at: Option<String>,
    completed_by_user_id: Option<Uuid>,
    completion_reason: Option<String>,
    closed_at: Option<String>,
    closed_by_user_id: Option<Uuid>,
    closing_note: Option<String>,
}

#[derive(Serialize)]
struct MaterialAvailabilityResponse {
    material_id: Uuid,
    required_quantity: String,
    on_hand: String,
    reserved_by_others: String,
    reserved_for_order: String,
    available_for_order: String,
    shortage: String,
}

#[derive(Serialize)]
struct MaterialUsageLineResponse {
    material_id: Uuid,
    in_snapshot: bool,
    base_unit_code: String,
    required_quantity: String,
    reserved_quantity: String,
    consumed_from_reservation: String,
    remaining_reserved: String,
    over_planned_consumed: String,
    lost_quantity: String,
}

#[derive(Serialize)]
struct MaterialUsageResponse {
    order_id: Uuid,
    materials: Vec<MaterialUsageLineResponse>,
}

#[derive(Serialize)]
struct OrderAvailabilityResponse {
    order_id: Uuid,
    status: &'static str,
    releasable: bool,
    materials: Vec<MaterialAvailabilityResponse>,
}

/// Corpo malformado: responde `403` quando falta permissão e `422` caso contrário, preservando
/// a ordem 401 → 403 → 422.
async fn rejected(
    state: &AppState,
    actor: &AuthenticatedSession,
    operation: ProductionOperation,
) -> ApiError {
    match state.production.authorize(actor, operation).await {
        Ok(_) => ApplicationError::Validation.into(),
        Err(error) => map_production_error(error),
    }
}

/// Identificador da ordem no caminho; malformado responde `422` depois da autorização.
async fn order_id(
    state: &AppState,
    actor: &AuthenticatedSession,
    path: Result<Path<Uuid>, PathRejection>,
    operation: ProductionOperation,
) -> Result<ProductionOrderId, ApiError> {
    match path {
        Ok(Path(id)) => Ok(ProductionOrderId(id)),
        Err(_) => Err(rejected(state, actor, operation).await),
    }
}

/// `Idempotency-Key` ausente ou que não é UUID vira `None`; o caso de uso responde `422`
/// depois da autorização e da validação do corpo.
fn idempotency_key(headers: &HeaderMap) -> Option<Uuid> {
    headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value).ok())
}

/// Quantidades, perdas e minutos: sem zeros à direita.
fn format_quantity(value: Decimal) -> String {
    value.normalize().to_string()
}

fn actor_response(stamp: &ActorStamp) -> ActorResponse {
    ActorResponse {
        user_id: stamp.user_id.0,
        at: stamp.at.clone(),
    }
}

fn order_response(record: &ProductionOrderRecord) -> ProductionOrderResponse {
    let order = &record.order;
    ProductionOrderResponse {
        id: order.id.0,
        number: order.number.value(),
        variant_id: order.variant_id.0,
        quantity: order.quantity.value(),
        due_date: order.due_date.map(|date| date.to_string()),
        status: order.status.key(),
        specification_version_id: order.specification_version_id.0,
        specification_version_number: order.specification_version_number,
        created_at: record.created.at.clone(),
        note: order.note.as_ref().map(|note| note.as_str().to_owned()),
        revision: order.revision,
        standard_cost_id: order.standard_cost_id.map(|standard| standard.0),
        materials: order
            .materials
            .iter()
            .map(|material| PlannedMaterialResponse {
                position: material.position,
                material_id: material.material_id.0,
                kind: material.kind.key(),
                base_quantity: format_quantity(material.base_quantity),
                base_unit: material.base_unit.code(),
                planned_loss_percent: format_quantity(material.planned_loss_percent),
                required_quantity: format_quantity(material.required_quantity),
            })
            .collect(),
        operations: order
            .operations
            .iter()
            .zip(&record.operation_ids)
            .enumerate()
            .map(|(index, (operation, id))| {
                let execution = record
                    .operation_execution
                    .get(index)
                    .cloned()
                    .unwrap_or_default();
                PlannedOperationResponse {
                    id: id.0,
                    sequence: operation.sequence,
                    name: operation.name.clone(),
                    work_center_id: operation.work_center_id.0,
                    machine_id: operation.machine_id.map(|machine| machine.0),
                    setup_minutes: format_quantity(operation.setup_minutes),
                    per_unit_minutes: format_quantity(operation.per_unit_minutes),
                    planned_minutes: format_quantity(operation.planned_minutes),
                    status: operation.status.key(),
                    started_at: stamp_at(execution.started.as_ref()),
                    completed_at: stamp_at(execution.completed.as_ref()),
                    status_changed_at: stamp_at(execution.status_changed.as_ref()),
                }
            })
            .collect(),
        reservations: record
            .reservations
            .iter()
            .map(|reservation| ReservationResponse {
                id: reservation.id,
                material_id: reservation.material_id.0,
                quantity: format_quantity(reservation.quantity),
                consumed_quantity: format_quantity(reservation.consumed_quantity),
                status: reservation.status.key(),
                created_at: reservation.created_at.clone(),
                released_at: reservation.released_at.clone(),
            })
            .collect(),
        created_by: actor_response(&record.created),
        planned: record.planned.as_ref().map(actor_response),
        released: record.released.as_ref().map(actor_response),
        cancelled: record
            .cancelled
            .as_ref()
            .zip(order.cancellation_reason.as_ref())
            .map(|(stamp, reason)| CancelledResponse {
                user_id: stamp.user_id.0,
                at: stamp.at.clone(),
                reason: reason.as_str().to_owned(),
            }),
        started_at: stamp_at(record.started.as_ref()),
        started_by_user_id: record.started.as_ref().map(|stamp| stamp.user_id.0),
        good_quantity: record.good_quantity,
        scrap_quantity: record.scrap_quantity,
        completed_at: record
            .completion
            .as_ref()
            .map(|completion| completion.completed.at.clone()),
        completed_by_user_id: record
            .completion
            .as_ref()
            .map(|completion| completion.completed.user_id.0),
        completion_reason: record
            .completion
            .as_ref()
            .and_then(|completion| completion.reason.as_ref())
            .map(|reason| reason.as_str().to_owned()),
        closed_at: record
            .closing
            .as_ref()
            .map(|closing| closing.closed.at.clone()),
        closed_by_user_id: record
            .closing
            .as_ref()
            .map(|closing| closing.closed.user_id.0),
        closing_note: record
            .closing
            .as_ref()
            .and_then(|closing| closing.note.as_ref())
            .map(|note| note.as_str().to_owned()),
        pauses: record
            .pauses
            .iter()
            .map(|pause| PauseResponse {
                paused_at: pause.paused.at.clone(),
                paused_by_user_id: pause.paused.user_id.0,
                reason: pause.reason.as_str().to_owned(),
                resumed_at: stamp_at(pause.resumed.as_ref()),
                resumed_by_user_id: pause.resumed.as_ref().map(|stamp| stamp.user_id.0),
            })
            .collect(),
    }
}

fn stamp_at(stamp: Option<&ActorStamp>) -> Option<String> {
    stamp.map(|stamp| stamp.at.clone())
}

fn operation_response(record: &OrderOperationRecord) -> OperationResponse {
    let OperationExecution {
        started,
        completed,
        status_changed,
    } = &record.execution;
    OperationResponse {
        id: record.id.0,
        sequence: record.operation.sequence,
        name: record.operation.name.clone(),
        work_center_id: record.operation.work_center_id.0,
        machine_id: record.operation.machine_id.map(|machine| machine.0),
        status: record.operation.status.key(),
        started_at: stamp_at(started.as_ref()),
        completed_at: stamp_at(completed.as_ref()),
        status_changed_at: stamp_at(status_changed.as_ref()),
    }
}

async fn create_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<CreateOrderRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<ProductionOrderResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Manage).await);
    };
    let record = state
        .production
        .create_order(
            &actor,
            idempotency_key(&headers),
            CreateOrderInput {
                variant_id: VariantId(payload.variant_id),
                quantity: payload.quantity,
                due_date: payload.due_date,
                note: payload.note,
            },
        )
        .await
        .map_err(map_production_error)?;
    Ok((StatusCode::CREATED, Json(order_response(&record))))
}

async fn list_orders(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<Vec<ProductionOrderSummaryResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(query)) = query else {
        return Err(rejected(&state, &actor, ProductionOperation::Read).await);
    };
    let records = state
        .production
        .list_orders(
            &actor,
            OrderListQuery {
                status: query.status,
                variant_id: query.variant_id.map(VariantId),
                due_from: query.due_from,
                due_to: query.due_to,
                limit: query.limit,
                offset: query.offset,
            },
        )
        .await
        .map_err(map_production_error)?;
    Ok(Json(records.iter().map(summary_response).collect()))
}

fn summary_response(record: &ProductionOrderSummaryRecord) -> ProductionOrderSummaryResponse {
    ProductionOrderSummaryResponse {
        id: record.id.0,
        number: record.number,
        variant_id: record.variant_id.0,
        quantity: record.quantity,
        due_date: record.due_date.map(|date| date.to_string()),
        status: record.status.key(),
        specification_version_id: record.specification_version_id.0,
        specification_version_number: record.specification_version_number,
        created_at: record.created_at.clone(),
    }
}

async fn get_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<ProductionOrderResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Read).await?;
    let record = state
        .production
        .get_order(&actor, order_id)
        .await
        .map_err(map_production_error)?;
    Ok(Json(order_response(&record)))
}

async fn update_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    payload: Result<Json<UpdateOrderRequest>, JsonRejection>,
) -> Result<Json<ProductionOrderResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Manage).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Manage).await);
    };
    let record = state
        .production
        .update_draft(
            &actor,
            order_id,
            UpdateOrderInput {
                revision: payload.revision,
                quantity: payload.quantity,
                due_date: payload.due_date,
                note: payload.note,
            },
        )
        .await
        .map_err(map_production_error)?;
    Ok(Json(order_response(&record)))
}

async fn refresh_specification(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    payload: Result<Json<RevisionRequest>, JsonRejection>,
) -> Result<Json<ProductionOrderResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Manage).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Manage).await);
    };
    let record = state
        .production
        .refresh_specification(&actor, order_id, payload.revision)
        .await
        .map_err(map_production_error)?;
    Ok(Json(order_response(&record)))
}

async fn plan_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    payload: Result<Json<RevisionRequest>, JsonRejection>,
) -> Result<Json<ProductionOrderResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Manage).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Manage).await);
    };
    let record = state
        .production
        .plan_order(&actor, order_id, payload.revision)
        .await
        .map_err(map_production_error)?;
    Ok(Json(order_response(&record)))
}

fn availability_response(view: &OrderAvailability) -> OrderAvailabilityResponse {
    OrderAvailabilityResponse {
        order_id: view.order_id.0,
        status: view.status.key(),
        releasable: view.releasable,
        materials: view
            .materials
            .iter()
            .map(|line| MaterialAvailabilityResponse {
                material_id: line.material_id.0,
                required_quantity: format_quantity(line.required_quantity),
                on_hand: format_quantity(line.on_hand),
                reserved_by_others: format_quantity(line.reserved_by_others),
                reserved_for_order: format_quantity(line.reserved_for_order),
                available_for_order: format_quantity(line.available_for_order),
                shortage: format_quantity(line.shortage),
            })
            .collect(),
    }
}

async fn order_availability(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<OrderAvailabilityResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Read).await?;
    let view = state
        .production
        .order_availability(&actor, order_id)
        .await
        .map_err(map_production_error)?;
    Ok(Json(availability_response(&view)))
}

async fn material_usage(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<MaterialUsageResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Read).await?;
    let usage = state
        .production
        .material_usage(&actor, order_id)
        .await
        .map_err(map_production_error)?;
    Ok(Json(MaterialUsageResponse {
        order_id: usage.order_id.0,
        materials: usage
            .materials
            .iter()
            .map(|line| MaterialUsageLineResponse {
                material_id: line.material_id.0,
                in_snapshot: line.in_snapshot,
                base_unit_code: line.base_unit.code().to_owned(),
                required_quantity: format_quantity(line.required_quantity),
                reserved_quantity: format_quantity(line.reserved_quantity),
                consumed_from_reservation: format_quantity(line.consumed_from_reservation),
                remaining_reserved: format_quantity(line.remaining_reserved),
                over_planned_consumed: format_quantity(line.over_planned_consumed),
                lost_quantity: format_quantity(line.lost_quantity),
            })
            .collect(),
    }))
}

async fn release_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<ProductionOrderResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Manage).await?;
    let record = state
        .production
        .release_order(&actor, order_id)
        .await
        .map_err(map_production_error)?;
    Ok(Json(order_response(&record)))
}

async fn cancel_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    payload: Result<Json<CancelOrderRequest>, JsonRejection>,
) -> Result<Json<ProductionOrderResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Manage).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Manage).await);
    };
    let record = state
        .production
        .cancel_order(&actor, order_id, &payload.reason)
        .await
        .map_err(map_production_error)?;
    Ok(Json(order_response(&record)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PauseOrderRequest {
    reason: String,
}

async fn start_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<ProductionOrderResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Execute).await?;
    let record = state
        .production
        .start_order(&actor, order_id)
        .await
        .map_err(map_production_error)?;
    Ok(Json(order_response(&record)))
}

async fn pause_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    payload: Result<Json<PauseOrderRequest>, JsonRejection>,
) -> Result<Json<ProductionOrderResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Execute).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Execute).await);
    };
    let record = state
        .production
        .pause_order(&actor, order_id, &payload.reason)
        .await
        .map_err(map_production_error)?;
    Ok(Json(order_response(&record)))
}

async fn resume_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<ProductionOrderResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Execute).await?;
    let record = state
        .production
        .resume_order(&actor, order_id)
        .await
        .map_err(map_production_error)?;
    Ok(Json(order_response(&record)))
}

/// Ordem e item filho (operação ou apontamento) no caminho; malformados respondem `422` depois
/// da autorização.
async fn order_child_ids(
    state: &AppState,
    actor: &AuthenticatedSession,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
    operation: ProductionOperation,
) -> Result<(ProductionOrderId, Uuid), ApiError> {
    match path {
        Ok(Path((order, child))) => Ok((ProductionOrderId(order), child)),
        Err(_) => Err(rejected(state, actor, operation).await),
    }
}

async fn transition_operation(
    state: AppState,
    headers: HeaderMap,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
    transition: OperationTransition,
) -> Result<Json<OperationResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let (order_id, operation_id) =
        order_child_ids(&state, &actor, path, ProductionOperation::Execute).await?;
    let record = state
        .production
        .change_operation_status(
            &actor,
            order_id,
            ProductionOperationId(operation_id),
            transition,
        )
        .await
        .map_err(map_production_error)?;
    Ok(Json(operation_response(&record)))
}

async fn start_operation(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
) -> Result<Json<OperationResponse>, ApiError> {
    transition_operation(state, headers, path, OperationTransition::Start).await
}

async fn pause_operation(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
) -> Result<Json<OperationResponse>, ApiError> {
    transition_operation(state, headers, path, OperationTransition::Pause).await
}

async fn resume_operation(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
) -> Result<Json<OperationResponse>, ApiError> {
    transition_operation(state, headers, path, OperationTransition::Resume).await
}

async fn complete_operation(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
) -> Result<Json<OperationResponse>, ApiError> {
    transition_operation(state, headers, path, OperationTransition::Complete).await
}

// --- Apontamentos (Ciclo 21) ---

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MaterialConsumptionRequest {
    material_id: Uuid,
    quantity: String,
    unit_code: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    is_rework: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReverseEntryRequest {
    reason: String,
}

#[derive(Deserialize)]
struct EntryListQuery {
    #[serde(default = "default_entry_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

const fn default_entry_limit() -> u32 {
    50
}

/// Campos comuns dos apontamentos (`recorded_*`, `reversed*`).
#[derive(Serialize)]
struct EntryHeaderResponse {
    id: Uuid,
    order_id: Uuid,
    recorded_at: String,
    recorded_by_user_id: Uuid,
    reversed: bool,
    reversed_at: Option<String>,
    reversed_by_user_id: Option<Uuid>,
    reversal_reason: Option<String>,
}

#[derive(Serialize)]
struct MaterialConsumptionResponse {
    #[serde(flatten)]
    header: EntryHeaderResponse,
    material_id: Uuid,
    quantity: String,
    unit_code: &'static str,
    base_quantity: String,
    from_reservation_quantity: String,
    over_planned_quantity: String,
    reason: Option<String>,
    is_rework: bool,
    movement_id: Uuid,
    return_movement_id: Option<Uuid>,
}

#[derive(Serialize)]
struct LaborEntryResponse {
    #[serde(flatten)]
    header: EntryHeaderResponse,
    operation_id: Uuid,
    employee_id: Uuid,
    work_center_id: Uuid,
    hours: String,
    work_date: String,
    is_rework: bool,
    has_rate: bool,
}

#[derive(Serialize)]
struct MachineEntryResponse {
    #[serde(flatten)]
    header: EntryHeaderResponse,
    operation_id: Uuid,
    machine_id: Uuid,
    work_center_id: Uuid,
    hours: String,
    work_date: String,
    is_rework: bool,
    has_rate: bool,
}

#[derive(Serialize)]
struct MaterialLossResponse {
    #[serde(flatten)]
    header: EntryHeaderResponse,
    material_id: Uuid,
    quantity: String,
    unit_code: &'static str,
    base_quantity: String,
    reason: String,
    movement_id: Uuid,
    return_movement_id: Option<Uuid>,
}

#[derive(Serialize)]
struct ScrapEntryResponse {
    #[serde(flatten)]
    header: EntryHeaderResponse,
    operation_id: Option<Uuid>,
    quantity: u32,
    reason: String,
}

/// Qualquer apontamento na resposta de estorno e nas listas.
#[derive(Serialize)]
#[serde(untagged)]
enum EntryResponse {
    MaterialConsumption(MaterialConsumptionResponse),
    MaterialLoss(MaterialLossResponse),
    Labor(LaborEntryResponse),
    Machine(MachineEntryResponse),
    Scrap(ScrapEntryResponse),
}

fn loss_response(record: &MaterialLossRecord) -> MaterialLossResponse {
    MaterialLossResponse {
        header: header_response(&record.header),
        material_id: record.material_id.0,
        quantity: format_quantity(record.input_quantity),
        unit_code: record.unit.code(),
        base_quantity: format_quantity(record.base_quantity),
        reason: record.reason.as_str().to_owned(),
        movement_id: record.movement_id,
        return_movement_id: record.return_movement_id,
    }
}

fn scrap_response(record: &ScrapEntryRecord) -> ScrapEntryResponse {
    ScrapEntryResponse {
        header: header_response(&record.header),
        operation_id: record.operation_id.map(|operation| operation.0),
        quantity: record.quantity.value(),
        reason: record.reason.as_str().to_owned(),
    }
}

#[derive(Serialize)]
struct EntryListResponse {
    items: Vec<EntryResponse>,
    limit: u32,
    offset: u32,
}

fn header_response(header: &EntryHeader) -> EntryHeaderResponse {
    EntryHeaderResponse {
        id: header.id,
        order_id: header.order_id.0,
        recorded_at: header.recorded.at.clone(),
        recorded_by_user_id: header.recorded.user_id.0,
        reversed: header.reversal.is_some(),
        reversed_at: header.reversal.as_ref().map(|r| r.reversed.at.clone()),
        reversed_by_user_id: header.reversal.as_ref().map(|r| r.reversed.user_id.0),
        reversal_reason: header
            .reversal
            .as_ref()
            .map(|r| r.reason.as_str().to_owned()),
    }
}

fn consumption_response(record: &MaterialConsumptionRecord) -> MaterialConsumptionResponse {
    MaterialConsumptionResponse {
        header: header_response(&record.header),
        material_id: record.material_id.0,
        quantity: format_quantity(record.input_quantity),
        unit_code: record.unit.code(),
        base_quantity: format_quantity(record.base_quantity),
        from_reservation_quantity: format_quantity(record.from_reservation),
        over_planned_quantity: format_quantity(record.over_planned),
        reason: record.reason.as_ref().map(|r| r.as_str().to_owned()),
        is_rework: record.is_rework,
        movement_id: record.movement_id,
        return_movement_id: record.return_movement_id,
    }
}

/// Mão de obra ou máquina, conforme o recurso do apontamento.
fn time_response(record: &TimeEntryRecord) -> EntryResponse {
    let header = header_response(&record.header);
    let hours = format_quantity(record.hours.value());
    let work_date = record.work_date.to_string();
    match record.resource {
        TimeResource::Employee(employee) => EntryResponse::Labor(LaborEntryResponse {
            header,
            operation_id: record.operation_id.0,
            employee_id: employee.0,
            work_center_id: record.work_center_id.0,
            hours,
            work_date,
            is_rework: record.is_rework,
            has_rate: record.has_rate,
        }),
        TimeResource::Machine(machine) => EntryResponse::Machine(MachineEntryResponse {
            header,
            operation_id: record.operation_id.0,
            machine_id: machine.0,
            work_center_id: record.work_center_id.0,
            hours,
            work_date,
            is_rework: record.is_rework,
            has_rate: record.has_rate,
        }),
    }
}

fn entry_response(record: &ProductionEntryRecord) -> EntryResponse {
    match record {
        ProductionEntryRecord::MaterialConsumption(record) => {
            EntryResponse::MaterialConsumption(consumption_response(record))
        }
        ProductionEntryRecord::MaterialLoss(record) => {
            EntryResponse::MaterialLoss(loss_response(record))
        }
        ProductionEntryRecord::Labor(record) | ProductionEntryRecord::Machine(record) => {
            time_response(record)
        }
        ProductionEntryRecord::Scrap(record) => EntryResponse::Scrap(scrap_response(record)),
    }
}

async fn list_entries(
    state: AppState,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    query: Result<Query<EntryListQuery>, QueryRejection>,
    kind: EntryKind,
) -> Result<Json<EntryListResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Read).await?;
    let Ok(Query(query)) = query else {
        return Err(rejected(&state, &actor, ProductionOperation::Read).await);
    };
    let records = state
        .production
        .list_entries(&actor, order_id, kind, query.limit, query.offset)
        .await
        .map_err(map_production_error)?;
    Ok(Json(EntryListResponse {
        items: records.iter().map(entry_response).collect(),
        limit: query.limit,
        offset: query.offset,
    }))
}

async fn reverse_entry(
    state: AppState,
    headers: HeaderMap,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
    payload: Result<Json<ReverseEntryRequest>, JsonRejection>,
    kind: EntryKind,
) -> Result<(StatusCode, Json<EntryResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let (order_id, entry_id) =
        order_child_ids(&state, &actor, path, ProductionOperation::Execute).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Execute).await);
    };
    let record = state
        .production
        .reverse_entry(
            &actor,
            order_id,
            kind,
            entry_id,
            idempotency_key(&headers),
            &payload.reason,
        )
        .await
        .map_err(map_production_error)?;
    Ok((StatusCode::CREATED, Json(entry_response(&record))))
}

async fn record_material_consumption(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    payload: Result<Json<MaterialConsumptionRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<MaterialConsumptionResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Execute).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Execute).await);
    };
    let record = state
        .production
        .record_material_consumption(
            &actor,
            order_id,
            idempotency_key(&headers),
            MaterialConsumptionInput {
                material_id: MaterialId(payload.material_id),
                quantity: payload.quantity,
                unit_code: payload.unit_code,
                reason: payload.reason,
                is_rework: payload.is_rework,
            },
        )
        .await
        .map_err(map_production_error)?;
    Ok((StatusCode::CREATED, Json(consumption_response(&record))))
}

async fn list_material_consumptions(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    query: Result<Query<EntryListQuery>, QueryRejection>,
) -> Result<Json<EntryListResponse>, ApiError> {
    list_entries(state, headers, path, query, EntryKind::MaterialConsumption).await
}

async fn reverse_material_consumption(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
    payload: Result<Json<ReverseEntryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<EntryResponse>), ApiError> {
    reverse_entry(
        state,
        headers,
        path,
        payload,
        EntryKind::MaterialConsumption,
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LaborEntryRequest {
    operation_id: Uuid,
    employee_id: Uuid,
    hours: String,
    work_date: String,
    #[serde(default)]
    is_rework: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MachineEntryRequest {
    operation_id: Uuid,
    machine_id: Uuid,
    hours: String,
    work_date: String,
    #[serde(default)]
    is_rework: bool,
}

async fn record_labor_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    payload: Result<Json<LaborEntryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<EntryResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Execute).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Execute).await);
    };
    let record = state
        .production
        .record_labor_entry(
            &actor,
            order_id,
            idempotency_key(&headers),
            TimeEntryInput {
                operation_id: ProductionOperationId(payload.operation_id),
                resource_id: payload.employee_id,
                hours: payload.hours,
                work_date: payload.work_date,
                is_rework: payload.is_rework,
            },
        )
        .await
        .map_err(map_production_error)?;
    Ok((StatusCode::CREATED, Json(time_response(&record))))
}

async fn record_machine_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    payload: Result<Json<MachineEntryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<EntryResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Execute).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Execute).await);
    };
    let record = state
        .production
        .record_machine_entry(
            &actor,
            order_id,
            idempotency_key(&headers),
            TimeEntryInput {
                operation_id: ProductionOperationId(payload.operation_id),
                resource_id: payload.machine_id,
                hours: payload.hours,
                work_date: payload.work_date,
                is_rework: payload.is_rework,
            },
        )
        .await
        .map_err(map_production_error)?;
    Ok((StatusCode::CREATED, Json(time_response(&record))))
}

async fn list_labor_entries(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    query: Result<Query<EntryListQuery>, QueryRejection>,
) -> Result<Json<EntryListResponse>, ApiError> {
    list_entries(state, headers, path, query, EntryKind::Labor).await
}

async fn list_machine_entries(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    query: Result<Query<EntryListQuery>, QueryRejection>,
) -> Result<Json<EntryListResponse>, ApiError> {
    list_entries(state, headers, path, query, EntryKind::Machine).await
}

async fn reverse_labor_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
    payload: Result<Json<ReverseEntryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<EntryResponse>), ApiError> {
    reverse_entry(state, headers, path, payload, EntryKind::Labor).await
}

async fn reverse_machine_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
    payload: Result<Json<ReverseEntryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<EntryResponse>), ApiError> {
    reverse_entry(state, headers, path, payload, EntryKind::Machine).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MaterialLossRequest {
    material_id: Uuid,
    quantity: String,
    unit_code: String,
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScrapEntryRequest {
    #[serde(default)]
    operation_id: Option<Uuid>,
    quantity: i64,
    reason: String,
}

async fn record_material_loss(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    payload: Result<Json<MaterialLossRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<MaterialLossResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Execute).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Execute).await);
    };
    let record = state
        .production
        .record_material_loss(
            &actor,
            order_id,
            idempotency_key(&headers),
            MaterialLossInput {
                material_id: MaterialId(payload.material_id),
                quantity: payload.quantity,
                unit_code: payload.unit_code,
                reason: payload.reason,
            },
        )
        .await
        .map_err(map_production_error)?;
    Ok((StatusCode::CREATED, Json(loss_response(&record))))
}

async fn record_scrap_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    payload: Result<Json<ScrapEntryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<ScrapEntryResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Execute).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Execute).await);
    };
    let record = state
        .production
        .record_scrap_entry(
            &actor,
            order_id,
            idempotency_key(&headers),
            ScrapEntryInput {
                operation_id: payload.operation_id.map(ProductionOperationId),
                quantity: payload.quantity,
                reason: payload.reason,
            },
        )
        .await
        .map_err(map_production_error)?;
    Ok((StatusCode::CREATED, Json(scrap_response(&record))))
}

async fn list_material_losses(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    query: Result<Query<EntryListQuery>, QueryRejection>,
) -> Result<Json<EntryListResponse>, ApiError> {
    list_entries(state, headers, path, query, EntryKind::MaterialLoss).await
}

async fn list_scrap_entries(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    query: Result<Query<EntryListQuery>, QueryRejection>,
) -> Result<Json<EntryListResponse>, ApiError> {
    list_entries(state, headers, path, query, EntryKind::Scrap).await
}

async fn reverse_material_loss(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
    payload: Result<Json<ReverseEntryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<EntryResponse>), ApiError> {
    reverse_entry(state, headers, path, payload, EntryKind::MaterialLoss).await
}

async fn reverse_scrap_entry(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
    payload: Result<Json<ReverseEntryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<EntryResponse>), ApiError> {
    reverse_entry(state, headers, path, payload, EntryKind::Scrap).await
}

fn map_production_error(error: ProductionApplicationError) -> ApiError {
    let error = match error {
        ProductionApplicationError::Validation => ApplicationError::Validation,
        ProductionApplicationError::Unauthenticated => ApplicationError::Unauthenticated,
        ProductionApplicationError::Forbidden => ApplicationError::Forbidden,
        ProductionApplicationError::NotFound => ApplicationError::NotFound,
        ProductionApplicationError::Storage => ApplicationError::Unavailable,
        ProductionApplicationError::Conflict(kind) => {
            let (code, message) = conflict_detail(kind);
            return ApiError::refined(ApplicationError::Conflict, code, message);
        }
    };
    error.into()
}

const fn conflict_detail(kind: ConflictKind) -> (&'static str, &'static str) {
    match kind {
        ConflictKind::InvalidTransition => (
            "invalid_transition",
            "The production order state does not allow this operation.",
        ),
        ConflictKind::StaleRevision => (
            "stale_revision",
            "The production order was changed; reload it and use the current revision.",
        ),
        ConflictKind::NoCurrentSpecification => (
            "no_current_specification",
            "The variant has no current approved specification version.",
        ),
        ConflictKind::SpecificationNotCurrent => (
            "specification_not_current",
            "The referenced specification version is no longer current; refresh the draft.",
        ),
        ConflictKind::ArchivedVariant => ("archived_variant", "The variant is archived."),
        ConflictKind::InactiveReference => (
            "inactive_reference",
            "A referenced material, work center, machine, employee or job function is inactive.",
        ),
        ConflictKind::NoStandardCost => (
            "no_standard_cost",
            "The variant has no current standard cost.",
        ),
        ConflictKind::InsufficientAvailability => (
            "insufficient_availability",
            "The available quantity of one or more materials is insufficient.",
        ),
        ConflictKind::NotPlanned => ("not_planned", "The production order is not planned."),
        ConflictKind::IdempotencyKeyReused => (
            "idempotency_key_reused",
            "This Idempotency-Key was already used with different data.",
        ),
        ConflictKind::OrderNotInProgress => (
            "order_not_in_progress",
            "The production order is not in progress.",
        ),
        ConflictKind::OperationNotStarted => (
            "operation_not_started",
            "The production operation was not started.",
        ),
        ConflictKind::ReasonRequired => (
            "reason_required",
            "A reason is required for consumption above the reserved quantity.",
        ),
        ConflictKind::AlreadyReversed => (
            "already_reversed",
            "The production entry was already reversed.",
        ),
        ConflictKind::MachineNotInWorkCenter => (
            "machine_not_in_work_center",
            "The machine does not belong to the work center of the operation.",
        ),
        ConflictKind::OutputExceedsPlanned => (
            "output_exceeds_planned",
            "The good pieces delivered would exceed the planned quantity.",
        ),
        ConflictKind::OperationsNotCompleted => (
            "operations_not_completed",
            "Every operation of the order must be completed first.",
        ),
        ConflictKind::InsufficientStock => (
            "insufficient_stock",
            "The finished goods balance is insufficient for this reversal.",
        ),
    }
}

// --- Entregas, conclusão e encerramento (Ciclo 22) ---

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OutputRequest {
    quantity: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompleteOrderRequest {
    reason: String,
}

/// Filtros do relatório de produção por período; datas validadas no caso de uso.
#[derive(Deserialize)]
struct OutputReportParams {
    from: Option<String>,
    to: Option<String>,
    variant_id: Option<Uuid>,
    #[serde(default = "default_report_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

const fn default_report_limit() -> u32 {
    50
}

#[derive(Serialize)]
struct OutputReportRowResponse {
    day: String,
    #[serde(flatten)]
    variant: VariantReferenceResponse,
    good_quantity: u64,
    scrap_quantity: u64,
}

#[derive(Serialize)]
struct OutputReportPageResponse {
    items: Vec<OutputReportRowResponse>,
    limit: u32,
    offset: u32,
    total: u64,
}

/// Peças boas e refugadas por dia UTC e variante, sem custo (`production.read`).
async fn output_report(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<OutputReportParams>, QueryRejection>,
) -> Result<Json<OutputReportPageResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(params)) = query else {
        return Err(rejected(&state, &actor, ProductionOperation::Read).await);
    };
    let (limit, offset) = (params.limit, params.offset);
    let page = state
        .production
        .output_report(
            &actor,
            OutputReportQuery {
                from: params.from,
                to: params.to,
                variant_id: params.variant_id.map(VariantId),
                limit,
                offset,
            },
        )
        .await
        .map_err(map_production_error)?;
    Ok(Json(OutputReportPageResponse {
        items: page
            .items
            .iter()
            .map(|row| OutputReportRowResponse {
                day: row.day.to_string(),
                variant: VariantReferenceResponse::from(&row.variant),
                good_quantity: row.good_quantity,
                scrap_quantity: row.scrap_quantity,
            })
            .collect(),
        limit,
        offset,
        total: page.total,
    }))
}

/// Corpo opcional do encerramento (`additionalProperties: false`); nota nula = sem nota.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseOrderRequest {
    #[serde(default)]
    note: Option<String>,
}

#[derive(Serialize)]
struct OutputReversalResponse {
    reason: String,
    reversed_by_user_id: Uuid,
    reversed_at: String,
    return_movement_id: Uuid,
}

/// Entrega de peças boas (contrato `ProductionOutput`), sem campos de custo.
#[derive(Serialize)]
struct ProductionOutputResponse {
    id: Uuid,
    order_id: Uuid,
    variant_id: Uuid,
    quantity: u32,
    movement_id: Uuid,
    recorded_by_user_id: Uuid,
    recorded_at: String,
    reversal: Option<OutputReversalResponse>,
}

#[derive(Serialize)]
struct ProductionOutputPageResponse {
    items: Vec<ProductionOutputResponse>,
    limit: u32,
    offset: u32,
    total: u64,
}

fn output_response(record: &ProductionOutputRecord) -> ProductionOutputResponse {
    ProductionOutputResponse {
        id: record.header.id,
        order_id: record.header.order_id.0,
        variant_id: record.variant_id.0,
        quantity: record.quantity.value(),
        movement_id: record.movement_id,
        recorded_by_user_id: record.header.recorded.user_id.0,
        recorded_at: record.header.recorded.at.clone(),
        reversal: record
            .header
            .reversal
            .as_ref()
            .zip(record.return_movement_id)
            .map(|(reversal, return_movement_id)| OutputReversalResponse {
                reason: reversal.reason.as_str().to_owned(),
                reversed_by_user_id: reversal.reversed.user_id.0,
                reversed_at: reversal.reversed.at.clone(),
                return_movement_id,
            }),
    }
}

async fn record_output(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    payload: Result<Json<OutputRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<ProductionOutputResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Execute).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Execute).await);
    };
    let record = state
        .production
        .record_output(
            &actor,
            order_id,
            idempotency_key(&headers),
            OutputInput {
                quantity: payload.quantity,
            },
        )
        .await
        .map_err(map_production_error)?;
    Ok((StatusCode::CREATED, Json(output_response(&record))))
}

async fn list_outputs(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    query: Result<Query<EntryListQuery>, QueryRejection>,
) -> Result<Json<ProductionOutputPageResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Read).await?;
    let Ok(Query(query)) = query else {
        return Err(rejected(&state, &actor, ProductionOperation::Read).await);
    };
    let page = state
        .production
        .list_outputs(&actor, order_id, query.limit, query.offset)
        .await
        .map_err(map_production_error)?;
    Ok(Json(ProductionOutputPageResponse {
        items: page.items.iter().map(output_response).collect(),
        limit: query.limit,
        offset: query.offset,
        total: page.total,
    }))
}

async fn reverse_output(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
    payload: Result<Json<ReverseEntryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<ProductionOutputResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let (order_id, entry_id) =
        order_child_ids(&state, &actor, path, ProductionOperation::Execute).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Execute).await);
    };
    let record = state
        .production
        .reverse_output(
            &actor,
            order_id,
            entry_id,
            idempotency_key(&headers),
            &payload.reason,
        )
        .await
        .map_err(map_production_error)?;
    Ok((StatusCode::CREATED, Json(output_response(&record))))
}

async fn complete_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    payload: Result<Json<CompleteOrderRequest>, JsonRejection>,
) -> Result<Json<ProductionOrderResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Execute).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Execute).await);
    };
    let record = state
        .production
        .complete_order(&actor, order_id, &payload.reason)
        .await
        .map_err(map_production_error)?;
    Ok(Json(order_response(&record)))
}

/// Corpo ausente (sem `Content-Type`) equivale a `{}`; corpo malformado → 403/422 depois da
/// autorização.
async fn close_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
    payload: Result<Option<Json<CloseOrderRequest>>, JsonRejection>,
) -> Result<Json<ProductionOrderResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order_id = order_id(&state, &actor, path, ProductionOperation::Execute).await?;
    let Ok(payload) = payload else {
        return Err(rejected(&state, &actor, ProductionOperation::Execute).await);
    };
    let payload = payload.map(|Json(payload)| payload).unwrap_or_default();
    let record = state
        .production
        .close_order(&actor, order_id, payload.note.as_deref())
        .await
        .map_err(map_production_error)?;
    Ok(Json(order_response(&record)))
}
