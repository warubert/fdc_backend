//! Operação de pedidos, expedição e indicadores no Admin (ADR-035). A loja é a ativa da
//! sessão; nada aqui afirma pagamento recebido. `Cache-Control: no-store` é o padrão dos
//! cabeçalhos de segurança.

use super::checkout::{IDEMPOTENCY_KEY_HEADER, OrderBody, deadline, money};
use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    identity::staff_access::SessionStaffAccess,
    presentation::{api_error::ApiError, identity::authenticated_session},
    sales::{
        admin::{
            AdminOrderSummary, OrderAdminError, OrderListInput, ShipmentEventView, ShipmentView,
        },
        checkout::OrderRecord,
        metrics::{SaleCosts, SalesMetrics},
    },
    shipping::shipments::{DispatchInput, EventInput, ShipmentError, ShipmentOutcome},
};
use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const BODY_LIMIT_BYTES: usize = 16 * 1024;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/orders", get(list_orders))
        .route("/api/v1/admin/orders/{order_id}", get(get_order))
        .route(
            "/api/v1/admin/orders/{order_id}/confirm",
            post(confirm_order),
        )
        .route("/api/v1/admin/orders/{order_id}/cancel", post(cancel_order))
        .route(
            "/api/v1/admin/orders/{order_id}/shipment",
            post(create_shipment),
        )
        .route(
            "/api/v1/admin/orders/{order_id}/shipment/events",
            post(add_tracking_event),
        )
        .route("/api/v1/admin/sales/metrics", get(sales_metrics))
        .layer(DefaultBodyLimit::max(BODY_LIMIT_BYTES))
}

#[derive(Default, Deserialize)]
struct ListQuery {
    status: Option<String>,
    fulfillment_status: Option<String>,
    created_from: Option<String>,
    created_to: Option<String>,
    number: Option<String>,
    customer_id: Option<String>,
    limit: Option<String>,
    offset: Option<String>,
}

#[derive(Default, Deserialize)]
struct MetricsQuery {
    from: Option<String>,
    to: Option<String>,
    top: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelBody {
    reason: Option<String>,
    note: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShipmentBody {
    carrier: Option<String>,
    tracking_code: Option<String>,
    shipped_at: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventBody {
    kind: Option<String>,
    occurred_at: Option<i64>,
    description: Option<String>,
    carrier: Option<String>,
    tracking_code: Option<String>,
}

#[derive(Serialize)]
struct SummaryResponse {
    id: Uuid,
    number: i64,
    status: &'static str,
    payment_status: &'static str,
    fulfillment_status: &'static str,
    contact_name: String,
    customer_id: Option<Uuid>,
    item_count: i64,
    total: String,
    currency: String,
    created_at: String,
    expires_at: Option<String>,
}

impl From<AdminOrderSummary> for SummaryResponse {
    fn from(order: AdminOrderSummary) -> Self {
        Self {
            id: order.id,
            number: order.number,
            status: order.status.key(),
            payment_status: order.payment_status.key(),
            fulfillment_status: order.fulfillment_status.key(),
            contact_name: order.contact_name,
            customer_id: order.customer_id,
            item_count: order.item_count,
            total: money(order.total),
            currency: order.currency,
            created_at: order.created_at,
            expires_at: deadline(order.status, order.expires_at),
        }
    }
}

#[derive(Serialize)]
struct OrderList {
    items: Vec<SummaryResponse>,
    limit: u32,
    offset: u32,
}

#[derive(Serialize)]
struct OrderDetailResponse {
    #[serde(flatten)]
    order: OrderBody,
    customer_id: Option<Uuid>,
    confirmed_at: Option<String>,
    fulfillment_status: &'static str,
    cancel_reason: Option<&'static str>,
    cancel_note: Option<String>,
    shipment: Option<ShipmentResponse>,
}

impl From<OrderRecord> for OrderDetailResponse {
    fn from(mut order: OrderRecord) -> Self {
        Self {
            customer_id: order.customer_id,
            confirmed_at: order.confirmed_at.take(),
            fulfillment_status: order.fulfillment_status.key(),
            cancel_reason: order.cancel_reason.map(|reason| reason.key()),
            cancel_note: order.cancel_note.take(),
            shipment: order.shipment.take().map(Into::into),
            order: order.into(),
        }
    }
}

#[derive(Serialize)]
struct ShipmentResponse {
    id: Uuid,
    status: String,
    carrier: Option<String>,
    tracking_code: Option<String>,
    shipped_at: String,
    events: Vec<EventResponse>,
}

#[derive(Serialize)]
struct EventResponse {
    position: u16,
    kind: String,
    occurred_at: String,
    recorded_at: String,
    description: Option<String>,
    carrier: Option<String>,
    tracking_code: Option<String>,
    actor_user_id: Uuid,
}

impl From<ShipmentView> for ShipmentResponse {
    fn from(shipment: ShipmentView) -> Self {
        Self {
            id: shipment.id,
            status: shipment.status,
            carrier: shipment.carrier,
            tracking_code: shipment.tracking_code,
            shipped_at: shipment.shipped_at,
            events: shipment.events.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<ShipmentEventView> for EventResponse {
    fn from(event: ShipmentEventView) -> Self {
        Self {
            position: event.position,
            kind: event.kind,
            occurred_at: event.occurred_at,
            recorded_at: event.recorded_at,
            description: event.description,
            carrier: event.carrier,
            tracking_code: event.tracking_code,
            actor_user_id: event.actor_user_id,
        }
    }
}

#[derive(Serialize)]
struct StatusResponse {
    status: &'static str,
    orders: i64,
    total: String,
}

/// Custo e lucro das peças com custo no dia da venda (ADR-042).
#[derive(Serialize)]
struct CostsResponse {
    units_with_cost: i64,
    units_without_cost: i64,
    revenue_with_cost: String,
    cost: String,
    profit: Option<String>,
    margin_percent: Option<String>,
}

impl From<SaleCosts> for CostsResponse {
    fn from(costs: SaleCosts) -> Self {
        Self {
            units_with_cost: costs.units_with_cost,
            units_without_cost: costs.units_without_cost,
            revenue_with_cost: money(costs.revenue_with_cost),
            cost: money(costs.cost),
            profit: costs.profit().map(money),
            margin_percent: costs.margin_percent().map(money),
        }
    }
}

#[derive(Serialize)]
struct DailyResponse {
    date: String,
    orders: i64,
    total: String,
    costs: Option<CostsResponse>,
}

#[derive(Serialize)]
struct ProductResponse {
    product_id: Option<Uuid>,
    product_name: String,
    units: i64,
    revenue: String,
    costs: Option<CostsResponse>,
}

#[derive(Serialize)]
struct MetricsResponse {
    from: String,
    to: String,
    timezone: String,
    currency: &'static str,
    orders: i64,
    total: String,
    subtotal: String,
    discount: String,
    shipping_fee: String,
    average_order_value: Option<String>,
    units: i64,
    costs: Option<CostsResponse>,
    by_status: Vec<StatusResponse>,
    daily: Vec<DailyResponse>,
    top_products: Vec<ProductResponse>,
}

impl From<SalesMetrics> for MetricsResponse {
    fn from(metrics: SalesMetrics) -> Self {
        Self {
            from: metrics.period.from().to_string(),
            to: metrics.period.to().to_string(),
            timezone: metrics.timezone,
            currency: metrics.currency,
            orders: metrics.sales.orders,
            total: money(metrics.sales.total),
            subtotal: money(metrics.sales.subtotal),
            discount: money(metrics.sales.discount),
            shipping_fee: money(metrics.sales.delivery_fee),
            average_order_value: metrics.average_order_value.map(money),
            units: metrics.units,
            costs: metrics.costs.map(Into::into),
            by_status: metrics
                .by_status
                .into_iter()
                .map(|(status, orders, total)| StatusResponse {
                    status: status.key(),
                    orders,
                    total: money(total),
                })
                .collect(),
            daily: metrics
                .daily
                .into_iter()
                .map(|day| DailyResponse {
                    date: day.date,
                    orders: day.orders,
                    total: money(day.total),
                    costs: day.costs.map(Into::into),
                })
                .collect(),
            top_products: metrics
                .top_products
                .into_iter()
                .map(|product| ProductResponse {
                    product_id: product.product_id,
                    product_name: product.product_name,
                    units: product.units,
                    revenue: money(product.revenue),
                    costs: product.costs.map(Into::into),
                })
                .collect(),
        }
    }
}

async fn access(state: &AppState, headers: &HeaderMap) -> Result<SessionStaffAccess, ApiError> {
    let session = authenticated_session(state, headers).await?;
    Ok(SessionStaffAccess::new(state.identity.clone(), session))
}

/// Um ID que não é UUID é um pedido inexistente.
fn order_id(path: Result<Path<String>, PathRejection>) -> Option<Uuid> {
    path.ok()
        .and_then(|Path(value)| Uuid::parse_str(&value).ok())
}

async fn list_orders(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<OrderList>, ApiError> {
    let access = access(&state, &headers).await?;
    // Uma consulta ilegível vira limite inválido, recusado depois da permissão.
    let query = query.map_or_else(
        |_| ListQuery {
            limit: Some(String::new()),
            ..ListQuery::default()
        },
        |Query(query)| query,
    );
    let page = state
        .order_admin
        .list(
            &access,
            OrderListInput {
                status: query.status,
                fulfillment_status: query.fulfillment_status,
                created_from: query.created_from,
                created_to: query.created_to,
                number: query.number,
                customer_id: query.customer_id,
                limit: query.limit,
                offset: query.offset,
            },
        )
        .await
        .map_err(map_order_error)?;
    Ok(Json(OrderList {
        items: page.items.into_iter().map(Into::into).collect(),
        limit: page.limit,
        offset: page.offset,
    }))
}

async fn get_order(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<OrderDetailResponse>, ApiError> {
    let access = access(&state, &headers).await?;
    let order = state
        .order_admin
        .get(&access, order_id(path))
        .await
        .map_err(map_order_error)?;
    Ok(Json(order.into()))
}

async fn confirm_order(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<OrderDetailResponse>, ApiError> {
    let access = access(&state, &headers).await?;
    let order = state
        .order_admin
        .confirm(&access, order_id(path))
        .await
        .map_err(map_order_error)?;
    Ok(Json(order.into()))
}

/// O corpo recusado: grande demais é `413`; o resto é `422` para quem pode operar.
fn body_rejection(rejection: &JsonRejection) -> Option<Response> {
    (rejection.status() == StatusCode::PAYLOAD_TOO_LARGE).then(super::shipping::payload_too_large)
}

async fn cancel_order(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<CancelBody>, JsonRejection>,
) -> Result<Json<OrderDetailResponse>, Response> {
    let access = access(&state, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let refused = |error| map_order_error(error).into_response();
    let body = match payload {
        Ok(Json(body)) => body,
        Err(rejection) => {
            if let Some(response) = body_rejection(&rejection) {
                return Err(response);
            }
            state
                .order_admin
                .authorize_manage(&access)
                .await
                .map_err(refused)?;
            return Err(refused(OrderAdminError::Validation));
        }
    };
    let order = state
        .order_admin
        .cancel(
            &access,
            order_id(path),
            body.reason.as_deref(),
            body.note.as_deref(),
        )
        .await
        .map_err(refused)?;
    Ok(Json(order.into()))
}

fn idempotency_key(headers: &HeaderMap) -> Option<String> {
    headers
        .get(IDEMPOTENCY_KEY_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

fn shipment_status(outcome: ShipmentOutcome) -> (StatusCode, Json<ShipmentResponse>) {
    let status = if outcome.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    (status, Json(ShipmentView::from(outcome.shipment).into()))
}

async fn create_shipment(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<ShipmentBody>, JsonRejection>,
) -> Result<(StatusCode, Json<ShipmentResponse>), Response> {
    let session = authenticated_session(&state, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let refused = |error| map_shipment_error(error).into_response();
    let body = match payload {
        Ok(Json(body)) => body,
        Err(rejection) => {
            if let Some(response) = body_rejection(&rejection) {
                return Err(response);
            }
            state
                .shipments
                .authorize_manage(&session)
                .await
                .map_err(refused)?;
            return Err(refused(ShipmentError::Validation));
        }
    };
    let outcome = state
        .shipments
        .dispatch(
            &session,
            order_id(path),
            idempotency_key(&headers),
            DispatchInput {
                carrier: body.carrier,
                tracking_code: body.tracking_code,
                shipped_at: body.shipped_at,
            },
        )
        .await
        .map_err(refused)?;
    Ok(shipment_status(outcome))
}

async fn add_tracking_event(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<EventBody>, JsonRejection>,
) -> Result<(StatusCode, Json<ShipmentResponse>), Response> {
    let session = authenticated_session(&state, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let refused = |error| map_shipment_error(error).into_response();
    let body = match payload {
        Ok(Json(body)) => body,
        Err(rejection) => {
            if let Some(response) = body_rejection(&rejection) {
                return Err(response);
            }
            state
                .shipments
                .authorize_manage(&session)
                .await
                .map_err(refused)?;
            return Err(refused(ShipmentError::Validation));
        }
    };
    let outcome = state
        .shipments
        .add_event(
            &session,
            order_id(path),
            idempotency_key(&headers),
            EventInput {
                kind: body.kind,
                occurred_at: body.occurred_at,
                description: body.description,
                carrier: body.carrier,
                tracking_code: body.tracking_code,
            },
        )
        .await
        .map_err(refused)?;
    Ok(shipment_status(outcome))
}

async fn sales_metrics(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<MetricsQuery>, QueryRejection>,
) -> Result<Json<MetricsResponse>, ApiError> {
    let access = access(&state, &headers).await?;
    let query = query.map(|Query(query)| query).unwrap_or_default();
    let metrics = state
        .order_admin
        .metrics(
            &access,
            query.from.as_deref(),
            query.to.as_deref(),
            query.top.as_deref(),
        )
        .await
        .map_err(map_order_error)?;
    Ok(Json(metrics.into()))
}

fn transition_not_allowed() -> ApiError {
    ApiError::refined(
        ApplicationError::Conflict,
        "order_transition_not_allowed",
        "The order does not allow this operation.",
    )
}

fn map_order_error(error: OrderAdminError) -> ApiError {
    match error {
        OrderAdminError::Validation => ApplicationError::Validation.into(),
        OrderAdminError::Unauthenticated => ApplicationError::Unauthenticated.into(),
        OrderAdminError::Forbidden => ApplicationError::Forbidden.into(),
        OrderAdminError::NotFound => ApplicationError::NotFound.into(),
        OrderAdminError::TransitionNotAllowed => transition_not_allowed(),
        OrderAdminError::Unavailable => ApplicationError::Unavailable.into(),
        OrderAdminError::Internal => ApplicationError::Internal.into(),
    }
}

fn map_shipment_error(error: ShipmentError) -> ApiError {
    let conflict = |code, message| ApiError::refined(ApplicationError::Conflict, code, message);
    match error {
        ShipmentError::Validation => ApplicationError::Validation.into(),
        ShipmentError::Unauthenticated => ApplicationError::Unauthenticated.into(),
        ShipmentError::Forbidden => ApplicationError::Forbidden.into(),
        ShipmentError::NotFound => ApplicationError::NotFound.into(),
        ShipmentError::NotAllowed => transition_not_allowed(),
        ShipmentError::InsufficientStock => conflict(
            "insufficient_stock",
            "There is not enough stock to ship this order.",
        ),
        ShipmentError::Closed => conflict(
            "shipment_closed",
            "The shipment no longer accepts tracking events.",
        ),
        ShipmentError::IdempotencyConflict => conflict(
            "idempotency_key_conflict",
            "This idempotency key was already used for a different request.",
        ),
        ShipmentError::Storage => ApplicationError::Unavailable.into(),
        ShipmentError::Internal => ApplicationError::Internal.into(),
    }
}
