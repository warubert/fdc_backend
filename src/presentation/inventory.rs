use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    catalog::VariantId,
    inventory::{
        StockBalanceSummary, StockMovement, StockMovementReason, StockMovementSummary,
        StockMovementType,
        application::{
            InventoryApplicationError, LowStockMaterialSummary, LowStockVariantSummary,
            RecordMaterialMovement, RecordedStockSet, SetVariantStock,
        },
        material_stock::{
            MaterialStockBalanceSummary, MaterialStockMovementReason, MaterialStockMovementSummary,
            MaterialStockMovementType,
        },
    },
    materials::{MaterialId, UnitOfMeasure},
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
            "/api/v1/admin/inventory/low-stock/variants",
            get(list_low_stock_variants),
        )
        .route(
            "/api/v1/admin/inventory/low-stock/materials",
            get(list_low_stock_materials),
        )
        .route(
            "/api/v1/admin/inventory/variants/{variant_id}/stock",
            get(get_stock).put(set_stock),
        )
        .route(
            "/api/v1/admin/inventory/variants/{variant_id}/movements",
            get(list_movements).post(create_movement),
        )
        .route(
            "/api/v1/admin/inventory/variants/{variant_id}/low-stock-threshold",
            get(get_variant_threshold)
                .put(set_variant_threshold)
                .delete(delete_variant_threshold),
        )
        .route(
            "/api/v1/admin/inventory/materials/{material_id}/stock",
            get(get_material_stock),
        )
        .route(
            "/api/v1/admin/inventory/materials/{material_id}/movements",
            get(list_material_movements).post(create_material_movement),
        )
        .route(
            "/api/v1/admin/inventory/materials/{material_id}/low-stock-threshold",
            get(get_material_threshold)
                .put(set_material_threshold)
                .delete(delete_material_threshold),
        )
}

#[derive(Deserialize)]
struct Pagination {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

/// Desde a simplificação (ADR-027), campos desconhecidos como o antigo `unit_cost` são
/// recusados com `422` em vez de ignorados.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MovementRequest {
    movement_type: MovementTypeRequest,
    quantity: i64,
    reason: MovementReasonRequest,
    note: Option<String>,
}

/// Quantidade desejada do estoque da variante (ADR-027, ciclo R4).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StockSetRequest {
    quantity: i64,
    note: Option<String>,
}

#[derive(Serialize)]
struct StockSetResponse {
    variant_id: Uuid,
    previous_quantity: i64,
    quantity: i64,
    movement: Option<MovementResponse>,
    replayed: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MaterialMovementRequest {
    movement_type: MaterialMovementTypeRequest,
    quantity: String,
    unit_code: String,
    reason: MaterialMovementReasonRequest,
    note: Option<String>,
}

#[derive(Deserialize)]
struct ThresholdRequest {
    threshold: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum MaterialMovementTypeRequest {
    Inbound,
    Outbound,
    Adjustment,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum MaterialMovementReasonRequest {
    OpeningStock,
    InventoryCount,
    Damage,
    Loss,
    InternalUse,
    Return,
    Other,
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
    reference: Option<ReferenceResponse>,
}

/// Origem de um movimento de venda.
#[derive(Serialize)]
struct ReferenceResponse {
    #[serde(rename = "type")]
    kind: &'static str,
    id: Uuid,
}

#[derive(Serialize)]
struct MaterialStockResponse {
    material_id: Uuid,
    location_id: Uuid,
    location_name: String,
    quantity: String,
    unit: &'static str,
}

#[derive(Serialize)]
struct VariantThresholdResponse {
    variant_id: Uuid,
    threshold: Option<String>,
    unit: &'static str,
}

#[derive(Serialize)]
struct MaterialThresholdResponse {
    material_id: Uuid,
    threshold: Option<String>,
    unit: &'static str,
}

#[derive(Serialize)]
struct LowStockVariantResponse {
    variant_id: Uuid,
    threshold: i64,
    quantity: i64,
}

#[derive(Serialize)]
struct LowStockMaterialResponse {
    material_id: Uuid,
    threshold: String,
    quantity: String,
}

#[derive(Serialize)]
struct MaterialMovementResponse {
    id: Uuid,
    material_id: Uuid,
    location_id: Uuid,
    movement_type: &'static str,
    quantity_delta: String,
    input_quantity: String,
    input_unit: &'static str,
    base_unit: &'static str,
    reason: &'static str,
    note: Option<String>,
    balance_after: String,
    actor_user_id: Uuid,
    occurred_at: String,
}

async fn list_low_stock_variants(
    State(state): State<AppState>,
    headers: HeaderMap,
    pagination: Result<Query<Pagination>, QueryRejection>,
) -> Result<Json<Vec<LowStockVariantResponse>>, ApiError> {
    let Query(pagination) = pagination.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let summaries = state
        .inventory
        .list_low_stock_variants(&actor, pagination.limit, pagination.offset)
        .await
        .map_err(map_inventory_error)?;
    Ok(Json(
        summaries
            .into_iter()
            .map(low_stock_variant_response)
            .collect(),
    ))
}

async fn list_low_stock_materials(
    State(state): State<AppState>,
    headers: HeaderMap,
    pagination: Result<Query<Pagination>, QueryRejection>,
) -> Result<Json<Vec<LowStockMaterialResponse>>, ApiError> {
    let Query(pagination) = pagination.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let summaries = state
        .inventory
        .list_low_stock_materials(&actor, pagination.limit, pagination.offset)
        .await
        .map_err(map_inventory_error)?;
    Ok(Json(
        summaries
            .into_iter()
            .map(low_stock_material_response)
            .collect(),
    ))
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

/// Leva o estoque à quantidade informada; responde `200` também na repetição (`replayed`).
async fn set_stock(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<StockSetRequest>, JsonRejection>,
) -> Result<Json<StockSetResponse>, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let idempotency_key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or(ApplicationError::Validation)?;
    let recorded = state
        .inventory
        .set_variant_stock(
            &actor,
            SetVariantStock {
                variant_id: VariantId(variant_id),
                idempotency_key,
                quantity: payload.quantity,
                note: payload.note,
            },
        )
        .await
        .map_err(map_inventory_error)?;
    Ok(Json(stock_set_response(recorded)))
}

fn stock_set_response(recorded: RecordedStockSet) -> StockSetResponse {
    StockSetResponse {
        variant_id: recorded.variant_id.0,
        previous_quantity: recorded.previous_quantity,
        quantity: recorded.quantity,
        movement: recorded.movement.map(movement_response),
        replayed: recorded.replayed,
    }
}

async fn get_variant_threshold(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<VariantThresholdResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let threshold = state
        .inventory
        .get_variant_threshold(&actor, VariantId(variant_id))
        .await
        .map_err(map_inventory_error)?;
    Ok(Json(VariantThresholdResponse {
        variant_id,
        threshold: threshold.map(|threshold| threshold.quantity().to_string()),
        unit: "unit",
    }))
}

async fn set_variant_threshold(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<ThresholdRequest>, JsonRejection>,
) -> Result<Json<VariantThresholdResponse>, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let quantity = rust_decimal::Decimal::from_str_exact(&payload.threshold)
        .map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let threshold = state
        .inventory
        .set_variant_threshold(&actor, VariantId(variant_id), quantity)
        .await
        .map_err(map_inventory_error)?;
    Ok(Json(VariantThresholdResponse {
        variant_id,
        threshold: Some(threshold.quantity().to_string()),
        unit: "unit",
    }))
}

async fn delete_variant_threshold(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    state
        .inventory
        .delete_variant_threshold(&actor, VariantId(variant_id))
        .await
        .map_err(map_inventory_error)?;
    Ok(StatusCode::NO_CONTENT)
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

async fn get_material_stock(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<MaterialStockResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let stock = state
        .inventory
        .get_material_balance(&actor, MaterialId(material_id))
        .await
        .map_err(map_inventory_error)?;
    Ok(Json(material_stock_response(stock)))
}

async fn get_material_threshold(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<MaterialThresholdResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let threshold = state
        .inventory
        .get_material_threshold(&actor, MaterialId(material_id))
        .await
        .map_err(map_inventory_error)?;
    let balance = state
        .inventory
        .get_material_balance(&actor, MaterialId(material_id))
        .await
        .map_err(map_inventory_error)?;
    Ok(Json(MaterialThresholdResponse {
        material_id,
        threshold: threshold.map(|threshold| threshold.quantity().to_string()),
        unit: balance.unit.code(),
    }))
}

async fn set_material_threshold(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<ThresholdRequest>, JsonRejection>,
) -> Result<Json<MaterialThresholdResponse>, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let quantity = rust_decimal::Decimal::from_str_exact(&payload.threshold)
        .map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let threshold = state
        .inventory
        .set_material_threshold(&actor, MaterialId(material_id), quantity)
        .await
        .map_err(map_inventory_error)?;
    let balance = state
        .inventory
        .get_material_balance(&actor, MaterialId(material_id))
        .await
        .map_err(map_inventory_error)?;
    Ok(Json(MaterialThresholdResponse {
        material_id,
        threshold: Some(threshold.quantity().to_string()),
        unit: balance.unit.code(),
    }))
}

async fn delete_material_threshold(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    state
        .inventory
        .delete_material_threshold(&actor, MaterialId(material_id))
        .await
        .map_err(map_inventory_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_material_movements(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
    pagination: Result<Query<Pagination>, QueryRejection>,
) -> Result<Json<Vec<MaterialMovementResponse>>, ApiError> {
    let Query(pagination) = pagination.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let movements = state
        .inventory
        .list_material_movements(
            &actor,
            MaterialId(material_id),
            pagination.limit,
            pagination.offset,
        )
        .await
        .map_err(map_inventory_error)?;
    Ok(Json(
        movements
            .into_iter()
            .map(material_movement_response)
            .collect(),
    ))
}

async fn create_material_movement(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<MaterialMovementRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<MaterialMovementResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let idempotency_key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or(ApplicationError::Validation)?;
    let quantity = rust_decimal::Decimal::from_str_exact(&payload.quantity)
        .map_err(|_| ApplicationError::Validation)?;
    let unit = UnitOfMeasure::from_code(&payload.unit_code).ok_or(ApplicationError::Validation)?;
    let movement = state
        .inventory
        .record_material_movement(
            &actor,
            RecordMaterialMovement {
                material_id: MaterialId(material_id),
                idempotency_key,
                movement_type: material_movement_type(payload.movement_type),
                quantity,
                unit,
                reason: material_movement_reason(payload.reason),
                note: payload.note,
            },
        )
        .await
        .map_err(map_inventory_error)?;
    let status = if movement.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(material_movement_response(movement.movement))))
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
        reference: movement.sales_order_id.map(|id| ReferenceResponse {
            kind: "sales_order",
            id,
        }),
    }
}

fn material_stock_response(stock: MaterialStockBalanceSummary) -> MaterialStockResponse {
    MaterialStockResponse {
        material_id: stock.material_id.0,
        location_id: stock.location_id.0,
        location_name: stock.location_name,
        quantity: format_quantity(stock.quantity),
        unit: stock.unit.code(),
    }
}

fn material_movement_response(movement: MaterialStockMovementSummary) -> MaterialMovementResponse {
    MaterialMovementResponse {
        id: movement.id.0,
        material_id: movement.material_id.0,
        location_id: movement.location_id.0,
        movement_type: movement.movement_type.key(),
        quantity_delta: format_quantity(movement.quantity_delta),
        input_quantity: format_quantity(movement.input_quantity),
        input_unit: movement.input_unit.code(),
        base_unit: movement.base_unit.code(),
        reason: movement.reason.key(),
        note: movement.note,
        balance_after: format_quantity(movement.balance_after),
        actor_user_id: movement.actor_user_id.0,
        occurred_at: movement.occurred_at,
    }
}

fn low_stock_variant_response(summary: LowStockVariantSummary) -> LowStockVariantResponse {
    LowStockVariantResponse {
        variant_id: summary.variant_id.0,
        threshold: summary.threshold,
        quantity: summary.quantity,
    }
}

fn low_stock_material_response(summary: LowStockMaterialSummary) -> LowStockMaterialResponse {
    LowStockMaterialResponse {
        material_id: summary.material_id.0,
        threshold: format_quantity(summary.threshold),
        quantity: format_quantity(summary.quantity),
    }
}

fn format_quantity(quantity: rust_decimal::Decimal) -> String {
    quantity.normalize().to_string()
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

fn material_movement_type(movement_type: MaterialMovementTypeRequest) -> MaterialStockMovementType {
    match movement_type {
        MaterialMovementTypeRequest::Inbound => MaterialStockMovementType::Inbound,
        MaterialMovementTypeRequest::Outbound => MaterialStockMovementType::Outbound,
        MaterialMovementTypeRequest::Adjustment => MaterialStockMovementType::Adjustment,
    }
}

fn material_movement_reason(reason: MaterialMovementReasonRequest) -> MaterialStockMovementReason {
    match reason {
        MaterialMovementReasonRequest::OpeningStock => MaterialStockMovementReason::OpeningStock,
        MaterialMovementReasonRequest::InventoryCount => {
            MaterialStockMovementReason::InventoryCount
        }
        MaterialMovementReasonRequest::Damage => MaterialStockMovementReason::Damage,
        MaterialMovementReasonRequest::Loss => MaterialStockMovementReason::Loss,
        MaterialMovementReasonRequest::InternalUse => MaterialStockMovementReason::InternalUse,
        MaterialMovementReasonRequest::Return => MaterialStockMovementReason::Return,
        MaterialMovementReasonRequest::Other => MaterialStockMovementReason::Other,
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
