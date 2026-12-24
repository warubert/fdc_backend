use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    catalog::VariantId,
    inventory::{
        StockBalanceSummary, StockMovement, StockMovementReason, StockMovementSummary,
        StockMovementType,
        application::{
            InventoryApplicationError, ItemValuation, LowStockMaterialSummary,
            LowStockVariantSummary, MaterialAvailabilityView, RecordMaterialMovement,
            RecordedValuationEntry, ValuationEntrySummary, ValuationItem, ValuationItemKind,
            ValuationItemReference, ValuationListFilter,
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
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    routing::{get, post},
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
            get(get_stock),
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
            "/api/v1/admin/inventory/materials/{material_id}/availability",
            get(get_material_availability),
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
        .route("/api/v1/admin/inventory/valuation", get(list_valuations))
        .route(
            "/api/v1/admin/inventory/variants/{variant_id}/valuation",
            get(get_variant_valuation),
        )
        .route(
            "/api/v1/admin/inventory/materials/{material_id}/valuation",
            get(get_material_valuation),
        )
        .route(
            "/api/v1/admin/inventory/variants/{variant_id}/valuation/entries",
            get(list_variant_valuation_entries),
        )
        .route(
            "/api/v1/admin/inventory/materials/{material_id}/valuation/entries",
            get(list_material_valuation_entries),
        )
        .route(
            "/api/v1/admin/inventory/variants/{variant_id}/opening-valuation",
            post(value_variant_stock),
        )
        .route(
            "/api/v1/admin/inventory/materials/{material_id}/opening-valuation",
            post(value_material_stock),
        )
        .route(
            "/api/v1/admin/inventory/variants/{variant_id}/revaluations",
            post(revalue_variant_stock),
        )
        .route(
            "/api/v1/admin/inventory/materials/{material_id}/revaluations",
            post(revalue_material_stock),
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
    /// Custo unitário opcional da entrada (string decimal, até 6 casas).
    unit_cost: Option<String>,
}

#[derive(Deserialize)]
struct MaterialMovementRequest {
    movement_type: MaterialMovementTypeRequest,
    quantity: String,
    unit_code: String,
    reason: MaterialMovementReasonRequest,
    note: Option<String>,
    /// Custo unitário opcional da entrada, na unidade `unit_code` (string decimal).
    unit_cost: Option<String>,
}

#[derive(Deserialize)]
struct ValuationListQuery {
    item_kind: Option<ItemKindRequest>,
    has_cost: Option<bool>,
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ItemKindRequest {
    Variant,
    Material,
}

#[derive(Serialize)]
struct ItemValuationResponse {
    item_kind: &'static str,
    item_id: Uuid,
    /// Identificação atual (ADR-025): SKU e produto para variante, `null` para material.
    sku: Option<String>,
    product_id: Option<Uuid>,
    product_name: Option<String>,
    /// Identificação atual (ADR-025): nome e unidade-base para material, `null` para variante.
    material_name: Option<String>,
    base_unit: Option<&'static str>,
    quantity: String,
    unit: &'static str,
    has_cost: bool,
    stock_value: Option<String>,
    average_unit_cost: Option<String>,
}

#[derive(Serialize)]
struct ValuationTotalsResponse {
    stock_value: String,
    valued_items: u64,
    uncosted_items: u64,
}

#[derive(Serialize)]
struct ValuationListResponse {
    items: Vec<ItemValuationResponse>,
    totals: ValuationTotalsResponse,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VariantOpeningValuationRequest {
    unit_cost: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MaterialOpeningValuationRequest {
    unit_cost: String,
    unit_code: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevaluationRequest {
    stock_value: String,
    reason: String,
}

#[derive(Serialize)]
struct ValuationEntryResponse {
    id: Uuid,
    entry_type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<&'static str>,
    origin_movement_id: Option<Uuid>,
    movement_reason: Option<String>,
    reason: Option<String>,
    item_kind: &'static str,
    item_id: Uuid,
    quantity_delta: String,
    value_delta: Option<String>,
    unit_cost: Option<String>,
    stock_value_after: Option<String>,
    average_unit_cost_after: Option<String>,
    actor_user_id: Uuid,
    occurred_at: String,
    replayed: bool,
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
    let unit_cost = parse_optional_decimal(payload.unit_cost.as_deref())?;
    let movement = state
        .inventory
        .record_movement(
            &actor,
            VariantId(variant_id),
            idempotency_key,
            movement,
            unit_cost,
        )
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

/// Disponibilidade por material (ADR-023): quantidades na unidade-base, sem zeros à direita.
#[derive(Serialize)]
struct MaterialAvailabilityResponse {
    material_id: Uuid,
    base_unit: &'static str,
    on_hand: String,
    reserved: String,
    available: String,
    reservations: Vec<MaterialReservationResponse>,
    reservations_truncated: bool,
}

#[derive(Serialize)]
struct MaterialReservationResponse {
    id: Uuid,
    origin_kind: &'static str,
    origin_id: Uuid,
    quantity: String,
    consumed_quantity: String,
    created_at: String,
}

fn material_availability_response(view: MaterialAvailabilityView) -> MaterialAvailabilityResponse {
    MaterialAvailabilityResponse {
        material_id: view.material_id.0,
        base_unit: view.base_unit.code(),
        on_hand: view.on_hand.normalize().to_string(),
        reserved: view.reserved.normalize().to_string(),
        available: view.available.normalize().to_string(),
        reservations: view
            .reservations
            .into_iter()
            .map(|reservation| MaterialReservationResponse {
                id: reservation.id,
                origin_kind: reservation.origin.kind(),
                origin_id: reservation.origin.id(),
                quantity: reservation.quantity.normalize().to_string(),
                consumed_quantity: reservation.consumed_quantity.normalize().to_string(),
                created_at: reservation.created_at,
            })
            .collect(),
        reservations_truncated: view.reservations_truncated,
    }
}

async fn get_material_availability(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<MaterialAvailabilityResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Path(material_id)) = path else {
        let error = state
            .inventory
            .reject_malformed_material_availability(&actor)
            .await;
        return Err(map_inventory_error(error));
    };
    let view = state
        .inventory
        .get_material_availability(&actor, MaterialId(material_id))
        .await
        .map_err(map_inventory_error)?;
    Ok(Json(material_availability_response(view)))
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
    let unit_cost = parse_optional_decimal(payload.unit_cost.as_deref())?;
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
                unit_cost,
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

async fn list_valuations(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<ValuationListQuery>, QueryRejection>,
) -> Result<Json<ValuationListResponse>, ApiError> {
    let Query(query) = query.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let filter = ValuationListFilter {
        item_kind: query.item_kind.map(|kind| match kind {
            ItemKindRequest::Variant => ValuationItemKind::Variant,
            ItemKindRequest::Material => ValuationItemKind::Material,
        }),
        has_cost: query.has_cost,
    };
    let list = state
        .inventory
        .list_valuations(&actor, filter, query.limit, query.offset)
        .await
        .map_err(map_inventory_error)?;
    Ok(Json(ValuationListResponse {
        items: list
            .items
            .into_iter()
            .map(item_valuation_response)
            .collect(),
        totals: ValuationTotalsResponse {
            stock_value: format_money(list.totals.stock_value),
            valued_items: list.totals.valued_items,
            uncosted_items: list.totals.uncosted_items,
        },
    }))
}

async fn get_variant_valuation(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<ItemValuationResponse>, ApiError> {
    get_valuation(
        state,
        ValuationItem::Variant(VariantId(variant_id)),
        headers,
    )
    .await
}

async fn get_material_valuation(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<ItemValuationResponse>, ApiError> {
    get_valuation(
        state,
        ValuationItem::Material(MaterialId(material_id)),
        headers,
    )
    .await
}

async fn get_valuation(
    state: AppState,
    item: ValuationItem,
    headers: HeaderMap,
) -> Result<Json<ItemValuationResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let valuation = state
        .inventory
        .get_valuation(&actor, item)
        .await
        .map_err(map_inventory_error)?;
    Ok(Json(item_valuation_response(valuation)))
}

async fn list_variant_valuation_entries(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
    pagination: Result<Query<Pagination>, QueryRejection>,
) -> Result<Json<Vec<ValuationEntryResponse>>, ApiError> {
    list_valuation_entries(
        state,
        ValuationItem::Variant(VariantId(variant_id)),
        headers,
        pagination,
    )
    .await
}

async fn list_material_valuation_entries(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
    pagination: Result<Query<Pagination>, QueryRejection>,
) -> Result<Json<Vec<ValuationEntryResponse>>, ApiError> {
    list_valuation_entries(
        state,
        ValuationItem::Material(MaterialId(material_id)),
        headers,
        pagination,
    )
    .await
}

async fn list_valuation_entries(
    state: AppState,
    item: ValuationItem,
    headers: HeaderMap,
    pagination: Result<Query<Pagination>, QueryRejection>,
) -> Result<Json<Vec<ValuationEntryResponse>>, ApiError> {
    let Query(pagination) = pagination.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let entries = state
        .inventory
        .list_valuation_entries(&actor, item, pagination.limit, pagination.offset)
        .await
        .map_err(map_inventory_error)?;
    Ok(Json(
        entries
            .into_iter()
            .map(|entry| valuation_entry_response(entry, false))
            .collect(),
    ))
}

fn item_valuation_response(valuation: ItemValuation) -> ItemValuationResponse {
    let summary = valuation.summary;
    let (item_kind, item_id) = match summary.item {
        ValuationItem::Variant(id) => ("variant", id.0),
        ValuationItem::Material(id) => ("material", id.0),
    };
    let (variant, material) = match valuation.reference {
        ValuationItemReference::Variant(variant) => (Some(variant), None),
        ValuationItemReference::Material(material) => (None, Some(material)),
    };
    ItemValuationResponse {
        item_kind,
        item_id,
        sku: variant.as_ref().map(|variant| variant.sku.clone()),
        product_id: variant.as_ref().map(|variant| variant.product_id.0),
        product_name: variant.map(|variant| variant.product_name),
        base_unit: material.as_ref().map(|material| material.base_unit.code()),
        material_name: material.map(|material| material.name),
        quantity: format_quantity(summary.quantity),
        unit: valuation.unit,
        has_cost: summary.stock_value.is_some(),
        stock_value: summary.stock_value.map(format_money),
        average_unit_cost: summary.average_unit_cost.map(format_unit_cost),
    }
}

async fn value_variant_stock(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<VariantOpeningValuationRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<ValuationEntryResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let idempotency_key = idempotency_key(&headers)?;
    let unit_cost = parse_decimal(&payload.unit_cost)?;
    let recorded = state
        .inventory
        .value_variant_stock(&actor, VariantId(variant_id), idempotency_key, unit_cost)
        .await
        .map_err(map_inventory_error)?;
    Ok(valuation_entry_created(recorded))
}

async fn value_material_stock(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<MaterialOpeningValuationRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<ValuationEntryResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let idempotency_key = idempotency_key(&headers)?;
    let unit_cost = parse_decimal(&payload.unit_cost)?;
    let unit = payload
        .unit_code
        .as_deref()
        .map(|code| UnitOfMeasure::from_code(code).ok_or(ApplicationError::Validation))
        .transpose()?;
    let recorded = state
        .inventory
        .value_material_stock(
            &actor,
            MaterialId(material_id),
            idempotency_key,
            unit_cost,
            unit,
        )
        .await
        .map_err(map_inventory_error)?;
    Ok(valuation_entry_created(recorded))
}

async fn revalue_variant_stock(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<RevaluationRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<ValuationEntryResponse>), ApiError> {
    revalue(
        state,
        ValuationItem::Variant(VariantId(variant_id)),
        headers,
        payload,
    )
    .await
}

async fn revalue_material_stock(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<RevaluationRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<ValuationEntryResponse>), ApiError> {
    revalue(
        state,
        ValuationItem::Material(MaterialId(material_id)),
        headers,
        payload,
    )
    .await
}

async fn revalue(
    state: AppState,
    item: ValuationItem,
    headers: HeaderMap,
    payload: Result<Json<RevaluationRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<ValuationEntryResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let idempotency_key = idempotency_key(&headers)?;
    let stock_value = parse_decimal(&payload.stock_value)?;
    let recorded = state
        .inventory
        .revalue_stock(&actor, item, idempotency_key, stock_value, &payload.reason)
        .await
        .map_err(map_inventory_error)?;
    Ok(valuation_entry_created(recorded))
}

fn idempotency_key(headers: &HeaderMap) -> Result<Uuid, ApplicationError> {
    headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or(ApplicationError::Validation)
}

fn valuation_entry_created(
    recorded: RecordedValuationEntry,
) -> (StatusCode, Json<ValuationEntryResponse>) {
    let status = if recorded.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    (
        status,
        Json(valuation_entry_response(recorded.entry, recorded.replayed)),
    )
}

fn valuation_entry_response(
    entry: ValuationEntrySummary,
    replayed: bool,
) -> ValuationEntryResponse {
    let (item_kind, item_id) = match entry.item {
        ValuationItem::Variant(id) => ("variant", id.0),
        ValuationItem::Material(id) => ("material", id.0),
    };
    ValuationEntryResponse {
        id: entry.id,
        entry_type: entry.kind.key(),
        source: entry.source.map(|source| source.key()),
        origin_movement_id: entry.origin_movement_id,
        movement_reason: entry.movement_reason,
        reason: entry.reason,
        item_kind,
        item_id,
        quantity_delta: format_quantity(entry.quantity_delta),
        value_delta: entry.value_delta.map(format_money),
        unit_cost: entry.unit_cost.map(format_unit_cost),
        stock_value_after: entry.stock_value_after.map(format_money),
        average_unit_cost_after: entry.average_unit_cost_after.map(format_unit_cost),
        actor_user_id: entry.actor_user_id.0,
        occurred_at: entry.occurred_at,
        replayed,
    }
}

/// Dinheiro em BRL sempre com duas casas.
fn format_money(value: rust_decimal::Decimal) -> String {
    let mut value = value;
    value.rescale(2);
    value.to_string()
}

/// Custo unitário e custo médio sempre com seis casas.
fn format_unit_cost(value: rust_decimal::Decimal) -> String {
    let mut value = value;
    value.rescale(6);
    value.to_string()
}

fn parse_decimal(value: &str) -> Result<rust_decimal::Decimal, ApplicationError> {
    rust_decimal::Decimal::from_str_exact(value).map_err(|_| ApplicationError::Validation)
}

fn parse_optional_decimal(
    value: Option<&str>,
) -> Result<Option<rust_decimal::Decimal>, ApplicationError> {
    value
        .map(|value| {
            rust_decimal::Decimal::from_str_exact(value).map_err(|_| ApplicationError::Validation)
        })
        .transpose()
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
