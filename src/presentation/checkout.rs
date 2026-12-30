//! API pública de checkout e pedidos (ADR-034). A loja vem só do slug. Nenhum preço, desconto,
//! frete ou total do cliente é lido como autoridade; tokens nunca vão em URL.
//! `Cache-Control: no-store` é o padrão dos cabeçalhos de segurança.

use super::cart::{credential, store_slug};
use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    presentation::api_error::ApiError,
    sales::{
        admin::ShipmentView,
        checkout::{
            CheckoutError, CheckoutRequest, OrderCredential, OrderItemRecord, OrderRecord,
            OrderSummary,
        },
        order::{ItemHeightInput, OrderStatus, ShippingAddressInput},
    },
};
use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode, header::AUTHORIZATION},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const IDEMPOTENCY_KEY_HEADER: &str = "idempotency-key";
pub const ORDER_TOKEN_HEADER: &str = "x-order-token";
const BODY_LIMIT_BYTES: usize = 16 * 1024;
const PAGE_DEFAULT: u32 = 25;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/public/stores/{store_slug}/checkout",
            post(checkout),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/orders",
            get(list_orders),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/orders/{order_id}",
            get(get_order),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/orders/{order_id}/cancel",
            post(cancel_order),
        )
        .layer(DefaultBodyLimit::max(BODY_LIMIT_BYTES))
}

/// Campos extras, como preço ou total, são ignorados.
#[derive(Deserialize)]
struct CheckoutBody {
    #[serde(default)]
    contact: Option<ContactBody>,
    #[serde(default)]
    shipping_address: Option<AddressBody>,
    #[serde(default)]
    shipping_address_id: Option<Uuid>,
    shipping_quote_id: Uuid,
    shipping_method_code: String,
    #[serde(default)]
    items: Vec<ItemBody>,
    #[serde(default)]
    expected_total: Option<String>,
}

#[derive(Default, Deserialize)]
struct ContactBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    phone: Option<String>,
}

#[derive(Deserialize)]
struct AddressBody {
    recipient_name: String,
    postal_code: String,
    street: String,
    number: String,
    #[serde(default)]
    complement: Option<String>,
    district: String,
    city: String,
    state: String,
    country: String,
}

#[derive(Deserialize)]
struct ItemBody {
    variant_id: Uuid,
    #[serde(default)]
    height_cm: Option<i64>,
    /// Peças com essa altura; ausente vale a linha inteira do carrinho (ADR-037).
    #[serde(default)]
    quantity: Option<i64>,
}

impl CheckoutBody {
    fn request(self, idempotency_key: Option<String>) -> Result<CheckoutRequest, CheckoutError> {
        let expected_total = self
            .expected_total
            .map(|total| Decimal::from_str_exact(&total).map_err(|_| CheckoutError::Validation))
            .transpose()?;
        let contact = self.contact.unwrap_or_default();
        Ok(CheckoutRequest {
            idempotency_key,
            contact_name: contact.name,
            contact_email: contact.email,
            contact_phone: contact.phone,
            address: self.shipping_address.map(|address| ShippingAddressInput {
                recipient_name: address.recipient_name,
                postal_code: address.postal_code,
                street: address.street,
                number: address.number,
                complement: address.complement,
                district: address.district,
                city: address.city,
                state: address.state,
                country: address.country,
            }),
            address_id: self.shipping_address_id,
            quote_id: self.shipping_quote_id,
            method_code: self.shipping_method_code,
            heights: self
                .items
                .into_iter()
                .filter_map(|item| {
                    item.height_cm.map(|height_cm| ItemHeightInput {
                        variant_id: item.variant_id,
                        height_cm,
                        quantity: item.quantity,
                    })
                })
                .collect(),
            expected_total,
        })
    }
}

/// Duas casas, como texto decimal.
pub(super) fn money(mut amount: Decimal) -> String {
    amount.rescale(2);
    amount.to_string()
}

#[derive(Serialize)]
struct OptionResponse {
    name: String,
    value: String,
}

#[derive(Serialize)]
struct ItemResponse {
    product_id: Option<Uuid>,
    variant_id: Option<Uuid>,
    product_name: String,
    variant_name: String,
    sku: String,
    options: Vec<OptionResponse>,
    quantity: u32,
    unit_price: String,
    line_subtotal: String,
    discount: String,
    line_total: String,
    requires_height: bool,
    height_cm: Option<u16>,
}

impl From<OrderItemRecord> for ItemResponse {
    fn from(item: OrderItemRecord) -> Self {
        Self {
            product_id: item.product_id,
            variant_id: item.variant_id,
            product_name: item.product_name,
            variant_name: item.variant_name,
            sku: item.sku,
            options: item
                .options
                .into_iter()
                .map(|option| OptionResponse {
                    name: option.name,
                    value: option.value,
                })
                .collect(),
            quantity: item.quantity,
            unit_price: money(item.unit_price),
            line_subtotal: money(item.line_subtotal),
            discount: money(item.discount),
            line_total: money(item.line_total),
            requires_height: item.requires_height,
            height_cm: item.height_cm,
        }
    }
}

#[derive(Serialize)]
struct CouponResponse {
    code: String,
    discount_type: String,
    discount_value: String,
}

#[derive(Serialize)]
struct DeliveryResponse {
    method_name: String,
    fee: String,
    earliest_date: String,
    latest_date: String,
    estimate_only: bool,
}

#[derive(Serialize)]
struct ContactResponse {
    name: String,
    email: String,
    phone: Option<String>,
}

#[derive(Serialize)]
struct AddressResponse {
    recipient_name: String,
    postal_code: String,
    street: String,
    number: String,
    complement: Option<String>,
    district: String,
    city: String,
    state: String,
    country: String,
}

/// O que o consumidor e a loja veem de um pedido; cada visão acrescenta os próprios campos.
#[derive(Serialize)]
pub(super) struct OrderBody {
    id: Uuid,
    number: i64,
    status: &'static str,
    payment_status: &'static str,
    created_at: String,
    /// Nulo no pedido confirmado, que não expira.
    expires_at: Option<String>,
    cancelled_at: Option<String>,
    currency: String,
    items: Vec<ItemResponse>,
    subtotal: String,
    discount: String,
    shipping_fee: String,
    total: String,
    coupon: Option<CouponResponse>,
    shipping: DeliveryResponse,
    contact: ContactResponse,
    shipping_address: AddressResponse,
}

/// Prazo exibido: o pedido confirmado não tem.
pub(super) fn deadline(status: OrderStatus, expires_at: String) -> Option<String> {
    (status != OrderStatus::Confirmed).then_some(expires_at)
}

impl From<OrderRecord> for OrderBody {
    fn from(order: OrderRecord) -> Self {
        let address = order.address;
        Self {
            id: order.id,
            number: order.number,
            status: order.status.key(),
            payment_status: order.payment_status.key(),
            created_at: order.created_at,
            expires_at: deadline(order.status, order.expires_at),
            cancelled_at: order.cancelled_at,
            currency: order.currency,
            items: order.items.into_iter().map(Into::into).collect(),
            subtotal: money(order.subtotal),
            discount: money(order.discount),
            shipping_fee: money(order.delivery_fee),
            total: money(order.total),
            coupon: order.coupon.map(|coupon| CouponResponse {
                code: coupon.code,
                discount_type: coupon.discount_type,
                discount_value: coupon.discount_value.normalize().to_string(),
            }),
            shipping: DeliveryResponse {
                method_name: order.delivery.method_name,
                fee: money(order.delivery.fee),
                earliest_date: order.delivery.earliest_date,
                latest_date: order.delivery.latest_date,
                estimate_only: true,
            },
            contact: ContactResponse {
                name: order.contact.name().to_owned(),
                email: order.contact.email().to_owned(),
                phone: order.contact.phone().map(str::to_owned),
            },
            shipping_address: AddressResponse {
                recipient_name: address.recipient_name,
                postal_code: address.postal_code,
                street: address.street,
                number: address.number,
                complement: address.complement,
                district: address.district,
                city: address.city,
                state: address.state,
                country: address.country,
            },
        }
    }
}

/// Expedição como o consumidor a vê: sem autor, IDs ou chaves.
#[derive(Serialize)]
struct PublicShipmentResponse {
    status: String,
    carrier: Option<String>,
    tracking_code: Option<String>,
    shipped_at: String,
    events: Vec<PublicEventResponse>,
}

#[derive(Serialize)]
struct PublicEventResponse {
    kind: String,
    occurred_at: String,
    description: Option<String>,
}

impl From<ShipmentView> for PublicShipmentResponse {
    fn from(shipment: ShipmentView) -> Self {
        Self {
            status: shipment.status,
            carrier: shipment.carrier,
            tracking_code: shipment.tracking_code,
            shipped_at: shipment.shipped_at,
            events: shipment
                .events
                .into_iter()
                .map(|event| PublicEventResponse {
                    kind: event.kind,
                    occurred_at: event.occurred_at,
                    description: event.description,
                })
                .collect(),
        }
    }
}

#[derive(Serialize)]
struct OrderResponse {
    #[serde(flatten)]
    order: OrderBody,
    /// Qualquer motivo da loja aparece como `store_cancelled`.
    cancel_reason: Option<&'static str>,
    shipment: Option<PublicShipmentResponse>,
}

impl From<OrderRecord> for OrderResponse {
    fn from(mut order: OrderRecord) -> Self {
        let cancel_reason = order.cancel_reason.map(|reason| reason.consumer_key());
        let shipment = order.shipment.take().map(Into::into);
        Self {
            order: order.into(),
            cancel_reason,
            shipment,
        }
    }
}

#[derive(Serialize)]
struct CheckoutResponse {
    order: OrderResponse,
    #[serde(skip_serializing_if = "Option::is_none")]
    order_access_token: Option<String>,
}

#[derive(Serialize)]
struct SummaryResponse {
    id: Uuid,
    number: i64,
    status: &'static str,
    payment_status: &'static str,
    total: String,
    currency: String,
    created_at: String,
    expires_at: Option<String>,
}

impl From<OrderSummary> for SummaryResponse {
    fn from(order: OrderSummary) -> Self {
        Self {
            id: order.id,
            number: order.number,
            status: order.status.key(),
            payment_status: order.payment_status.key(),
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

#[derive(Deserialize)]
struct Page {
    limit: Option<u32>,
    offset: Option<u32>,
}

fn header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

/// Com `Authorization` a requisição é do consumidor, válida ou não, e o token é ignorado.
fn order_credential(headers: &HeaderMap) -> OrderCredential {
    if headers.contains_key(AUTHORIZATION) {
        OrderCredential::Consumer(bearer(headers))
    } else {
        OrderCredential::Guest(header(headers, ORDER_TOKEN_HEADER))
    }
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::to_owned)
}

/// Um ID que não é UUID é um pedido inexistente.
fn order_path(
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<(String, Option<Uuid>), ApiError> {
    let Path((slug, order_id)) = path.map_err(|_| ApplicationError::NotFound)?;
    Ok((slug, Uuid::parse_str(&order_id).ok()))
}

async fn checkout(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<CheckoutBody>, JsonRejection>,
) -> Result<Response, Response> {
    let slug = store_slug(path).map_err(IntoResponse::into_response)?;
    let credential = credential(&headers);
    let request = match payload {
        Ok(Json(body)) => body
            .request(header(&headers, IDEMPOTENCY_KEY_HEADER))
            .map_err(Some),
        Err(rejection) if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return Err(super::shipping::payload_too_large());
        }
        Err(_) => Err(None),
    };
    // Um corpo inválido só é `422` para quem passa pela loja e pela sessão.
    let request = match request {
        Ok(request) => request,
        Err(_) => {
            state
                .checkout
                .check_access(&slug, &credential)
                .await
                .map_err(|error| map_error(error).into_response())?;
            return Err(map_error(CheckoutError::Validation).into_response());
        }
    };
    let outcome = state
        .checkout
        .checkout(&slug, &credential, request)
        .await
        .map_err(|error| map_error(error).into_response())?;
    let status = if outcome.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    let response = CheckoutResponse {
        order: outcome.order.into(),
        order_access_token: outcome.access_token,
    };
    Ok((status, Json(response)).into_response())
}

async fn list_orders(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    page: Result<Query<Page>, QueryRejection>,
) -> Result<Json<OrderList>, ApiError> {
    let slug = store_slug(path)?;
    // Uma página ilegível vira limite zero, recusado depois da sessão.
    let (limit, offset) = page.map_or((0, 0), |Query(page)| {
        (page.limit.unwrap_or(PAGE_DEFAULT), page.offset.unwrap_or(0))
    });
    let orders = state
        .checkout
        .list(&slug, bearer(&headers).as_deref(), limit, offset)
        .await
        .map_err(map_error)?;
    Ok(Json(OrderList {
        items: orders.into_iter().map(Into::into).collect(),
        limit,
        offset,
    }))
}

async fn get_order(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<OrderResponse>, ApiError> {
    let (slug, order_id) = order_path(path)?;
    let order = state
        .checkout
        .get(&slug, &order_credential(&headers), order_id)
        .await
        .map_err(map_error)?;
    Ok(Json(order.into()))
}

async fn cancel_order(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<OrderResponse>, ApiError> {
    let (slug, order_id) = order_path(path)?;
    let order = state
        .checkout
        .cancel(&slug, &order_credential(&headers), order_id)
        .await
        .map_err(map_error)?;
    Ok(Json(order.into()))
}

fn map_error(error: CheckoutError) -> ApiError {
    let refined = ApiError::refined;
    let conflict = ApplicationError::Conflict;
    let invalid = ApplicationError::Validation;
    match error {
        CheckoutError::Validation => invalid.into(),
        CheckoutError::Unauthenticated => ApplicationError::Unauthenticated.into(),
        CheckoutError::NotFound => ApplicationError::NotFound.into(),
        CheckoutError::IdempotencyConflict => refined(
            conflict,
            "idempotency_key_conflict",
            "This idempotency key was already used for a different request.",
        ),
        CheckoutError::CartNotReady => refined(
            invalid,
            "cart_not_ready",
            "The cart is not ready for checkout.",
        ),
        CheckoutError::CouponNotApplicable => refined(
            invalid,
            "coupon_not_applicable",
            "This coupon cannot be applied.",
        ),
        CheckoutError::ItemsUnavailable => refined(
            conflict,
            "items_unavailable",
            "Some items are no longer available.",
        ),
        CheckoutError::TooManyOpenOrders => refined(
            conflict,
            "open_order_limit_reached",
            "Too many orders are awaiting payment.",
        ),
        CheckoutError::QuoteChanged => refined(
            conflict,
            "shipping_quote_changed",
            "The shipping price or estimate changed. Request a new quote.",
        ),
        CheckoutError::MethodUnavailable => refined(
            invalid,
            "shipping_method_unavailable",
            "This shipping method is not available.",
        ),
        CheckoutError::NotAvailable => refined(
            invalid,
            "shipping_not_available",
            "Shipping is not available for this postal code.",
        ),
        CheckoutError::TotalChanged => refined(
            conflict,
            "checkout_total_changed",
            "The order total changed. Review it before confirming.",
        ),
        CheckoutError::CartChanged => refined(
            conflict,
            "cart_changed",
            "The cart changed during checkout.",
        ),
        CheckoutError::NotCancellable => refined(
            conflict,
            "order_not_cancellable",
            "This order can no longer be cancelled.",
        ),
        CheckoutError::Storage => ApplicationError::Unavailable.into(),
        CheckoutError::Internal => ApplicationError::Internal.into(),
    }
}
