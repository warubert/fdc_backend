use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    materials::{MaterialId, UnitOfMeasure},
    presentation::{api_error::ApiError, identity::authenticated_session},
    procurement::{
        PurchaseOrderId, PurchaseOrderItemId, PurchaseOrderReceiptLine, SupplierId, SupplierStatus,
        application::{
            NewPurchaseOrderItem, ProcurementApplicationError, PurchaseReceiptSummary,
            RecordedPurchaseReceipt, SupplierDetails,
        },
    },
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
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/procurement/suppliers",
            get(list_suppliers).post(create_supplier),
        )
        .route(
            "/api/v1/admin/procurement/suppliers/{supplier_id}",
            get(get_supplier).put(update_supplier),
        )
        .route(
            "/api/v1/admin/procurement/suppliers/{supplier_id}/status",
            axum::routing::put(set_supplier_status),
        )
        .route(
            "/api/v1/admin/procurement/orders",
            get(list_orders).post(create_order),
        )
        .route(
            "/api/v1/admin/procurement/orders/pending",
            get(list_pending_orders),
        )
        .route(
            "/api/v1/admin/procurement/orders/{order_id}",
            get(get_order),
        )
        .route(
            "/api/v1/admin/procurement/orders/{order_id}/approve",
            axum::routing::post(approve_order),
        )
        .route(
            "/api/v1/admin/procurement/orders/{order_id}/receipts",
            get(list_receipts).post(receive_order),
        )
        .route(
            "/api/v1/admin/procurement/orders/{order_id}/cancel",
            axum::routing::post(cancel_order),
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
struct PendingOrdersQuery {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
    supplier_id: Option<Uuid>,
    material_id: Option<Uuid>,
}

#[derive(Deserialize)]
struct SupplierRequest {
    name: String,
    contact_name: Option<String>,
    email: Option<String>,
    phone: Option<String>,
    notes: Option<String>,
}

#[derive(Deserialize)]
struct SupplierStatusRequest {
    status: SupplierStatusRequestValue,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum SupplierStatusRequestValue {
    Active,
    Inactive,
}

#[derive(Deserialize)]
struct PurchaseOrderCreateRequest {
    supplier_id: Uuid,
    items: Vec<PurchaseOrderItemRequest>,
    freight: String,
    discount: String,
    additional_costs: String,
}

#[derive(Deserialize)]
struct PurchaseOrderItemRequest {
    material_id: Uuid,
    quantity: String,
    unit_code: String,
    unit_cost: String,
}

#[derive(Deserialize)]
struct ReceiptRequest {
    items: Vec<ReceiptItemRequest>,
}

#[derive(Deserialize)]
struct ReceiptItemRequest {
    purchase_order_item_id: Uuid,
    quantity: String,
}

#[derive(Deserialize)]
struct CancelOrderRequest {
    reason: String,
}

#[derive(Serialize)]
struct SupplierResponse {
    id: Uuid,
    name: String,
    contact_name: Option<String>,
    email: Option<String>,
    phone: Option<String>,
    notes: Option<String>,
    status: &'static str,
}

#[derive(Serialize)]
struct PurchaseOrderResponse {
    id: Uuid,
    supplier_id: Uuid,
    status: &'static str,
    currency: &'static str,
    subtotal: String,
    freight: String,
    discount: String,
    additional_costs: String,
    total: String,
    items: Vec<PurchaseOrderItemResponse>,
}

#[derive(Serialize)]
struct PurchaseOrderItemResponse {
    id: Uuid,
    material_id: Uuid,
    ordered_quantity: String,
    received_quantity: String,
    outstanding_quantity: String,
    unit_code: &'static str,
    unit_cost: String,
    line_total: String,
}

#[derive(Serialize)]
struct ReceiptResponse {
    id: Uuid,
    purchase_order_id: Uuid,
    order_status: &'static str,
    received_at: String,
    replayed: bool,
}

#[derive(Serialize)]
struct PurchaseReceiptSummaryResponse {
    id: Uuid,
    purchase_order_id: Uuid,
    order_status: &'static str,
    actor_user_id: Uuid,
    received_at: String,
    items: Vec<PurchaseReceiptItemResponse>,
}

#[derive(Serialize)]
struct PurchaseReceiptItemResponse {
    purchase_order_item_id: Uuid,
    quantity: String,
    inventory_movement_id: Uuid,
}

async fn list_suppliers(
    State(state): State<AppState>,
    headers: HeaderMap,
    pagination: Result<Query<Pagination>, QueryRejection>,
) -> Result<Json<Vec<SupplierResponse>>, ApiError> {
    let Query(pagination) = pagination.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let suppliers = state
        .procurement
        .list_suppliers(&actor, pagination.limit, pagination.offset)
        .await
        .map_err(map_procurement_error)?;
    Ok(Json(suppliers.into_iter().map(supplier_response).collect()))
}

async fn get_supplier(
    State(state): State<AppState>,
    Path(supplier_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<SupplierResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let supplier = state
        .procurement
        .get_supplier(&actor, SupplierId(supplier_id))
        .await
        .map_err(map_procurement_error)?;
    Ok(Json(supplier_response(supplier)))
}

async fn create_supplier(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<SupplierRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<SupplierResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let supplier = state
        .procurement
        .create_supplier(
            &actor,
            &payload.name,
            payload.contact_name.as_deref(),
            payload.email.as_deref(),
            payload.phone.as_deref(),
            payload.notes.as_deref(),
        )
        .await
        .map_err(map_procurement_error)?;
    Ok((StatusCode::CREATED, Json(supplier_response(supplier))))
}

async fn update_supplier(
    State(state): State<AppState>,
    Path(supplier_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<SupplierRequest>, JsonRejection>,
) -> Result<Json<SupplierResponse>, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let supplier = state
        .procurement
        .update_supplier(
            &actor,
            SupplierId(supplier_id),
            SupplierDetails {
                name: &payload.name,
                contact_name: payload.contact_name.as_deref(),
                email: payload.email.as_deref(),
                phone: payload.phone.as_deref(),
                notes: payload.notes.as_deref(),
            },
        )
        .await
        .map_err(map_procurement_error)?;
    Ok(Json(supplier_response(supplier)))
}

async fn set_supplier_status(
    State(state): State<AppState>,
    Path(supplier_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<SupplierStatusRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    state
        .procurement
        .set_supplier_status(
            &actor,
            SupplierId(supplier_id),
            match payload.status {
                SupplierStatusRequestValue::Active => SupplierStatus::Active,
                SupplierStatusRequestValue::Inactive => SupplierStatus::Inactive,
            },
        )
        .await
        .map_err(map_procurement_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_orders(
    State(state): State<AppState>,
    headers: HeaderMap,
    pagination: Result<Query<Pagination>, QueryRejection>,
) -> Result<Json<Vec<PurchaseOrderResponse>>, ApiError> {
    let Query(pagination) = pagination.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let orders = state
        .procurement
        .list_orders(&actor, pagination.limit, pagination.offset)
        .await
        .map_err(map_procurement_error)?;
    Ok(Json(
        orders
            .into_iter()
            .map(purchase_order_response)
            .collect::<Result<Vec<_>, _>>()?,
    ))
}

async fn list_pending_orders(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<PendingOrdersQuery>, QueryRejection>,
) -> Result<Json<Vec<PurchaseOrderResponse>>, ApiError> {
    let Query(query) = query.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let orders = state
        .procurement
        .list_pending_orders(
            &actor,
            query.supplier_id.map(SupplierId),
            query.material_id.map(MaterialId),
            query.limit,
            query.offset,
        )
        .await
        .map_err(map_procurement_error)?;
    Ok(Json(
        orders
            .into_iter()
            .map(purchase_order_response)
            .collect::<Result<Vec<_>, _>>()?,
    ))
}

async fn get_order(
    State(state): State<AppState>,
    Path(order_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<PurchaseOrderResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order = state
        .procurement
        .get_order(&actor, PurchaseOrderId(order_id))
        .await
        .map_err(map_procurement_error)?;
    Ok(Json(purchase_order_response(order)?))
}

async fn create_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<PurchaseOrderCreateRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<PurchaseOrderResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    if payload.items.len() > 100 {
        return Err(ApplicationError::Validation.into());
    }
    let actor = authenticated_session(&state, &headers).await?;
    let items = payload
        .items
        .into_iter()
        .map(|item| {
            Ok(NewPurchaseOrderItem {
                material_id: MaterialId(item.material_id),
                quantity: parse_decimal(&item.quantity)?,
                unit: UnitOfMeasure::from_code(&item.unit_code)
                    .ok_or(ApplicationError::Validation)?,
                unit_cost: parse_decimal(&item.unit_cost)?,
            })
        })
        .collect::<Result<Vec<_>, ApplicationError>>()?;
    let order = state
        .procurement
        .create_order(
            &actor,
            SupplierId(payload.supplier_id),
            items,
            parse_decimal(&payload.freight)?,
            parse_decimal(&payload.discount)?,
            parse_decimal(&payload.additional_costs)?,
        )
        .await
        .map_err(map_procurement_error)?;
    Ok((StatusCode::CREATED, Json(purchase_order_response(order)?)))
}

async fn approve_order(
    State(state): State<AppState>,
    Path(order_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<PurchaseOrderResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let order = state
        .procurement
        .approve_order(&actor, PurchaseOrderId(order_id))
        .await
        .map_err(map_procurement_error)?;
    Ok(Json(purchase_order_response(order)?))
}

async fn list_receipts(
    State(state): State<AppState>,
    Path(order_id): Path<Uuid>,
    headers: HeaderMap,
    pagination: Result<Query<Pagination>, QueryRejection>,
) -> Result<Json<Vec<PurchaseReceiptSummaryResponse>>, ApiError> {
    let Query(pagination) = pagination.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let receipts = state
        .procurement
        .list_receipts(
            &actor,
            PurchaseOrderId(order_id),
            pagination.limit,
            pagination.offset,
        )
        .await
        .map_err(map_procurement_error)?;
    Ok(Json(
        receipts.into_iter().map(receipt_summary_response).collect(),
    ))
}

async fn receive_order(
    State(state): State<AppState>,
    Path(order_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<ReceiptRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<ReceiptResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let idempotency_key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or(ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let lines = payload
        .items
        .into_iter()
        .map(|item| {
            Ok(PurchaseOrderReceiptLine {
                item_id: PurchaseOrderItemId(item.purchase_order_item_id),
                quantity: parse_decimal(&item.quantity)?,
            })
        })
        .collect::<Result<Vec<_>, ApplicationError>>()?;
    let receipt = state
        .procurement
        .receive_order(&actor, PurchaseOrderId(order_id), idempotency_key, &lines)
        .await
        .map_err(map_procurement_error)?;
    let status = if receipt.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(receipt_response(receipt))))
}

async fn cancel_order(
    State(state): State<AppState>,
    Path(order_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<CancelOrderRequest>, JsonRejection>,
) -> Result<Json<PurchaseOrderResponse>, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let order = state
        .procurement
        .cancel_order(&actor, PurchaseOrderId(order_id), &payload.reason)
        .await
        .map_err(map_procurement_error)?;
    Ok(Json(purchase_order_response(order)?))
}

fn supplier_response(supplier: crate::procurement::Supplier) -> SupplierResponse {
    SupplierResponse {
        id: supplier.id().0,
        name: supplier.name().to_owned(),
        contact_name: supplier.contact_name().map(ToOwned::to_owned),
        email: supplier.email().map(ToOwned::to_owned),
        phone: supplier.phone().map(ToOwned::to_owned),
        notes: supplier.notes().map(ToOwned::to_owned),
        status: match supplier.status() {
            SupplierStatus::Active => "active",
            SupplierStatus::Inactive => "inactive",
        },
    }
}

fn purchase_order_response(
    order: crate::procurement::PurchaseOrder,
) -> Result<PurchaseOrderResponse, ApiError> {
    let subtotal = order
        .subtotal()
        .map(format_decimal)
        .map_err(|_| map_procurement_error(ProcurementApplicationError::Validation))?;
    let total = order
        .total()
        .map(format_decimal)
        .map_err(|_| map_procurement_error(ProcurementApplicationError::Validation))?;
    let items = order
        .items()
        .iter()
        .map(|item| {
            let line_total = item
                .ordered_quantity()
                .checked_mul(item.unit_cost())
                .ok_or_else(|| map_procurement_error(ProcurementApplicationError::Validation))?;
            Ok(PurchaseOrderItemResponse {
                id: item.id().0,
                material_id: item.material_id().0,
                ordered_quantity: format_decimal(item.ordered_quantity()),
                received_quantity: format_decimal(item.received_quantity()),
                outstanding_quantity: format_decimal(item.outstanding_quantity()),
                unit_code: item.unit().code(),
                unit_cost: format_decimal(item.unit_cost()),
                line_total: format_decimal(line_total),
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(PurchaseOrderResponse {
        id: order.id().0,
        supplier_id: order.supplier_id().0,
        status: order.status().key(),
        currency: "BRL",
        subtotal,
        freight: format_decimal(order.freight()),
        discount: format_decimal(order.discount()),
        additional_costs: format_decimal(order.additional_costs()),
        total,
        items,
    })
}

fn receipt_response(receipt: RecordedPurchaseReceipt) -> ReceiptResponse {
    ReceiptResponse {
        id: receipt.id,
        purchase_order_id: receipt.order_id.0,
        order_status: receipt.order_status.key(),
        received_at: receipt.received_at,
        replayed: receipt.replayed,
    }
}

fn receipt_summary_response(receipt: PurchaseReceiptSummary) -> PurchaseReceiptSummaryResponse {
    PurchaseReceiptSummaryResponse {
        id: receipt.id,
        purchase_order_id: receipt.order_id.0,
        order_status: receipt.order_status.key(),
        actor_user_id: receipt.actor_user_id.0,
        received_at: receipt.received_at,
        items: receipt
            .items
            .into_iter()
            .map(|item| PurchaseReceiptItemResponse {
                purchase_order_item_id: item.item_id.0,
                quantity: format_decimal(item.quantity),
                inventory_movement_id: item.inventory_movement_id,
            })
            .collect(),
    }
}

fn parse_decimal(value: &str) -> Result<Decimal, ApplicationError> {
    if value.is_empty() || value.len() > 64 {
        return Err(ApplicationError::Validation);
    }
    value
        .parse::<Decimal>()
        .map_err(|_| ApplicationError::Validation)
}

fn format_decimal(value: Decimal) -> String {
    value.normalize().to_string()
}

fn default_limit() -> u32 {
    25
}

fn map_procurement_error(error: ProcurementApplicationError) -> ApiError {
    let error = match error {
        ProcurementApplicationError::Validation => ApplicationError::Validation,
        ProcurementApplicationError::Unauthenticated => ApplicationError::Unauthenticated,
        ProcurementApplicationError::Forbidden => ApplicationError::Forbidden,
        ProcurementApplicationError::NotFound => ApplicationError::NotFound,
        ProcurementApplicationError::Conflict => ApplicationError::Conflict,
        ProcurementApplicationError::Storage => ApplicationError::Unavailable,
    };
    error.into()
}
