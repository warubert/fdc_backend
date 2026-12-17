//! Rotas administrativas de Production em `/api/v1/admin/production` (ADR-023). Os handlers só
//! traduzem HTTP: autenticam (401), delegam a autorização (403), a validação (422) e as regras
//! (404/409) ao `ProductionService`. Quantidades e minutos saem como texto decimal exato, sem
//! zeros à direita; nenhuma resposta contém custo, valor ou taxa (FR-029).

use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    catalog::VariantId,
    identity::application::AuthenticatedSession,
    presentation::{api_error::ApiError, identity::authenticated_session},
    production::{
        ProductionOrderId,
        application::{
            ActorStamp, ConflictKind, CreateOrderInput, OrderAvailability, OrderListQuery,
            ProductionApplicationError, ProductionOperation, ProductionOrderRecord,
            ProductionOrderSummaryRecord, UpdateOrderInput,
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
            "/api/v1/admin/production/orders/{order_id}/release",
            post(release_order),
        )
        .route(
            "/api/v1/admin/production/orders/{order_id}/cancel",
            post(cancel_order),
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
}

#[derive(Serialize)]
struct ReservationResponse {
    id: Uuid,
    material_id: Uuid,
    quantity: String,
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
            .map(|(operation, id)| PlannedOperationResponse {
                id: id.0,
                sequence: operation.sequence,
                name: operation.name.clone(),
                work_center_id: operation.work_center_id.0,
                machine_id: operation.machine_id.map(|machine| machine.0),
                setup_minutes: format_quantity(operation.setup_minutes),
                per_unit_minutes: format_quantity(operation.per_unit_minutes),
                planned_minutes: format_quantity(operation.planned_minutes),
                status: operation.status.key(),
            })
            .collect(),
        reservations: record
            .reservations
            .iter()
            .map(|reservation| ReservationResponse {
                id: reservation.id,
                material_id: reservation.material_id.0,
                quantity: format_quantity(reservation.quantity),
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
            "A material, work center or machine of the order is inactive.",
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
    }
}
