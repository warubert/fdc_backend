use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    catalog::VariantId,
    inventory::{
        StockBalanceSummary, StockMovement, StockMovementReason, StockMovementSummary,
        StockMovementType, application::InventoryApplicationError,
    },
    presentation::{api_error::ApiError, identity::authenticated_session},
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    routing::get,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/inventory/variants/{variant_id}/stock",
            get(get_stock),
        )
        .route(
            "/api/v1/admin/inventory/variants/{variant_id}/movements",
            get(list_movements).post(create_movement),
        )
}

#[derive(Deserialize)]
struct Pagination {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

#[derive(Deserialize)]
struct MovementRequest {
    movement_type: MovementTypeRequest,
    quantity: i64,
    reason: MovementReasonRequest,
    note: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum MovementTypeRequest {
    Inbound,
    Outbound,
    Adjustment,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum MovementReasonRequest {
    OpeningStock,
    InventoryCount,
    Damage,
    Loss,
    InternalUse,
    Return,
    Other,
}

#[derive(Serialize)]
struct StockResponse {
    variant_id: Uuid,
    location_id: Uuid,
    location_name: String,
    quantity: i64,
    unit: &'static str,
}

#[derive(Serialize)]
struct MovementResponse {
    id: Uuid,
    variant_id: Uuid,
    location_id: Uuid,
    movement_type: &'static str,
    quantity_delta: i64,
    reason: &'static str,
    note: Option<String>,
    balance_after: i64,
    actor_user_id: Uuid,
    occurred_at: String,
}

async fn get_stock(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<StockResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let stock = state
        .inventory
        .get_balance(&actor, VariantId(variant_id))
        .await
        .map_err(map_inventory_error)?;
    Ok(Json(stock_response(stock)))
}

async fn list_movements(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
    pagination: Result<Query<Pagination>, QueryRejection>,
) -> Result<Json<Vec<MovementResponse>>, ApiError> {
    let Query(pagination) = pagination.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let movements = state
        .inventory
        .list_movements(
            &actor,
            VariantId(variant_id),
            pagination.limit,
            pagination.offset,
        )
        .await
        .map_err(map_inventory_error)?;
    Ok(Json(movements.into_iter().map(movement_response).collect()))
}

async fn create_movement(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<MovementRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<MovementResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let idempotency_key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or(ApplicationError::Validation)?;
    let movement = StockMovement::new(
        movement_type(payload.movement_type),
        payload.quantity,
        movement_reason(payload.reason),
        payload.note.as_deref(),
    )
    .map_err(|_| ApplicationError::Validation)?;
    let movement = state
        .inventory
        .record_movement(&actor, VariantId(variant_id), idempotency_key, movement)
        .await
        .map_err(map_inventory_error)?;
    let status = if movement.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(movement_response(movement.movement))))
}

fn stock_response(stock: StockBalanceSummary) -> StockResponse {
    StockResponse {
        variant_id: stock.variant_id.0,
        location_id: stock.location_id.0,
        location_name: stock.location_name,
        quantity: stock.quantity,
        unit: "unit",
    }
}

fn movement_response(movement: StockMovementSummary) -> MovementResponse {
    MovementResponse {
        id: movement.id.0,
        variant_id: movement.variant_id.0,
        location_id: movement.location_id.0,
        movement_type: movement.movement_type.key(),
        quantity_delta: movement.quantity_delta,
        reason: movement.reason.key(),
        note: movement.note,
        balance_after: movement.balance_after,
        actor_user_id: movement.actor_user_id.0,
        occurred_at: movement.occurred_at,
    }
}

fn movement_type(movement_type: MovementTypeRequest) -> StockMovementType {
    match movement_type {
        MovementTypeRequest::Inbound => StockMovementType::Inbound,
        MovementTypeRequest::Outbound => StockMovementType::Outbound,
        MovementTypeRequest::Adjustment => StockMovementType::Adjustment,
    }
}

fn movement_reason(reason: MovementReasonRequest) -> StockMovementReason {
    match reason {
        MovementReasonRequest::OpeningStock => StockMovementReason::OpeningStock,
        MovementReasonRequest::InventoryCount => StockMovementReason::InventoryCount,
        MovementReasonRequest::Damage => StockMovementReason::Damage,
        MovementReasonRequest::Loss => StockMovementReason::Loss,
        MovementReasonRequest::InternalUse => StockMovementReason::InternalUse,
        MovementReasonRequest::Return => StockMovementReason::Return,
        MovementReasonRequest::Other => StockMovementReason::Other,
    }
}

fn default_limit() -> u32 {
    25
}

fn map_inventory_error(error: InventoryApplicationError) -> ApiError {
    let error = match error {
        InventoryApplicationError::Validation => ApplicationError::Validation,
        InventoryApplicationError::Unauthenticated => ApplicationError::Unauthenticated,
        InventoryApplicationError::Forbidden => ApplicationError::Forbidden,
        InventoryApplicationError::NotFound => ApplicationError::NotFound,
        InventoryApplicationError::Conflict => ApplicationError::Conflict,
        InventoryApplicationError::Storage => ApplicationError::Unavailable,
    };
    error.into()
}
