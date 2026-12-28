//! API pública do carrinho (ADR-032). A loja vem só do slug; o carrinho, do cabeçalho
//! `X-Cart-Token` ou da sessão do consumidor. Nenhum preço ou total do cliente é lido.
//! `Cache-Control: no-store` é o padrão dos cabeçalhos de segurança.

use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    presentation::api_error::ApiError,
    sales::{
        CURRENCY, CouponState, LineState, PricedLine,
        application::{AddItem, CartCredential, CartError, CartView, MergeReport},
    },
};
use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Path, State,
        rejection::{JsonRejection, PathRejection},
    },
    http::{HeaderMap, StatusCode, header::AUTHORIZATION},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const CART_TOKEN_HEADER: &str = "x-cart-token";
const BODY_LIMIT_BYTES: usize = 16 * 1024;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/public/stores/{store_slug}/cart",
            get(get_cart).post(create_cart),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/cart/items",
            post(add_item),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/cart/items/{variant_id}",
            put(set_quantity).delete(remove_item),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/cart/coupon",
            put(apply_coupon).delete(remove_coupon),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/cart/merge",
            post(merge_carts),
        )
        .layer(DefaultBodyLimit::max(BODY_LIMIT_BYTES))
}

/// Campos extras, como preço ou total, são ignorados.
#[derive(Deserialize)]
struct AddItemRequest {
    product_id: Uuid,
    variant_id: Uuid,
    quantity: u32,
}

#[derive(Deserialize)]
struct QuantityRequest {
    quantity: u32,
}

#[derive(Deserialize)]
struct CouponRequest {
    code: String,
}

#[derive(Serialize)]
struct CouponResponse {
    code: String,
    status: &'static str,
}

impl From<CouponState> for CouponResponse {
    fn from(coupon: CouponState) -> Self {
        match coupon {
            CouponState::Applied { code, .. } => Self {
                code,
                status: "applied",
            },
            CouponState::NotApplicable { code } => Self {
                code,
                status: "not_applicable",
            },
        }
    }
}

#[derive(Serialize)]
struct Money {
    amount: String,
    currency: &'static str,
}

impl From<Decimal> for Money {
    fn from(mut amount: Decimal) -> Self {
        amount.rescale(2);
        Self {
            amount: amount.to_string(),
            currency: CURRENCY,
        }
    }
}

#[derive(Serialize)]
struct OptionResponse {
    name: String,
    value: String,
}

/// Linha não comprável só identifica a variante e a quantidade.
#[derive(Serialize)]
struct ItemResponse {
    product_id: Uuid,
    variant_id: Uuid,
    quantity: u32,
    purchase_state: &'static str,
    product_name: Option<String>,
    product_slug: Option<String>,
    variant_name: Option<String>,
    sku: Option<String>,
    options: Option<Vec<OptionResponse>>,
    unit_price: Option<Money>,
    line_total: Option<Money>,
    discount: Option<Money>,
    total: Option<Money>,
    requires_height: Option<bool>,
}

impl From<PricedLine> for ItemResponse {
    fn from(priced: PricedLine) -> Self {
        let mut item = Self {
            product_id: priced.line.product_id,
            variant_id: priced.line.variant_id,
            quantity: priced.line.quantity.get(),
            purchase_state: match priced.state {
                LineState::Purchasable => "purchasable",
                LineState::Unavailable => "unavailable",
                LineState::NotPurchasable => "not_purchasable",
            },
            product_name: None,
            product_slug: None,
            variant_name: None,
            sku: None,
            options: None,
            unit_price: None,
            line_total: None,
            discount: None,
            total: None,
            requires_height: None,
        };
        if let Some(variant) = priced.variant {
            item.product_name = Some(variant.product_name);
            item.product_slug = Some(variant.product_slug);
            item.variant_name = Some(variant.variant_name);
            item.sku = Some(variant.sku);
            item.options = Some(
                variant
                    .options
                    .into_iter()
                    .map(|option| OptionResponse {
                        name: option.name,
                        value: option.value,
                    })
                    .collect(),
            );
            item.unit_price = Some(variant.unit_price.into());
            item.line_total = priced.line_total.map(Money::from);
            item.discount = Some(priced.discount.into());
            item.total = priced.total.map(Money::from);
            item.requires_height = Some(variant.requires_height);
        }
        item
    }
}

#[derive(Serialize)]
struct CartResponse {
    items: Vec<ItemResponse>,
    subtotal: Money,
    discount: Money,
    total: Money,
    coupon: Option<CouponResponse>,
    ready_for_checkout: bool,
    availability_degraded: bool,
    expires_at: String,
}

impl From<CartView> for CartResponse {
    fn from(view: CartView) -> Self {
        let summary = view.summary;
        Self {
            items: summary.lines.into_iter().map(Into::into).collect(),
            subtotal: summary.subtotal.into(),
            discount: summary.discount.into(),
            total: summary.total.into(),
            coupon: summary.coupon.map(Into::into),
            ready_for_checkout: summary.ready_for_checkout,
            availability_degraded: summary.availability_degraded,
            expires_at: view.expires_at,
        }
    }
}

#[derive(Serialize)]
struct CreatedResponse {
    /// Só na criação do carrinho de convidado.
    #[serde(skip_serializing_if = "Option::is_none")]
    cart_token: Option<String>,
    cart: CartResponse,
}

#[derive(Serialize)]
struct MergeResponse {
    capped_variant_ids: Vec<Uuid>,
    dropped_variant_ids: Vec<Uuid>,
}

impl From<MergeReport> for MergeResponse {
    fn from(report: MergeReport) -> Self {
        Self {
            capped_variant_ids: report.capped,
            dropped_variant_ids: report.dropped,
        }
    }
}

#[derive(Serialize)]
struct MergedResponse {
    cart: CartResponse,
    /// Ausente quando a junção é uma repetição.
    #[serde(skip_serializing_if = "Option::is_none")]
    merge: Option<MergeResponse>,
}

#[derive(Serialize)]
struct ErrorResponse {
    error: ErrorDetail,
}

#[derive(Serialize)]
struct ErrorDetail {
    code: &'static str,
    message: &'static str,
}

type CartResult = Result<Json<CartResponse>, ApiError>;

async fn create_cart(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<CreatedResponse>), ApiError> {
    let created = state
        .carts
        .create(&store_slug(path)?, &credential(&headers))
        .await
        .map_err(map_error)?;
    let status = if created.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        Json(CreatedResponse {
            cart_token: created.token.map(|token| token.expose().to_owned()),
            cart: created.view.into(),
        }),
    ))
}

async fn get_cart(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> CartResult {
    let view = state
        .carts
        .get(&store_slug(path)?, &credential(&headers))
        .await
        .map_err(map_error)?;
    Ok(Json(view.into()))
}

async fn add_item(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<AddItemRequest>, JsonRejection>,
) -> Result<Json<CartResponse>, Response> {
    let store_slug = store_slug(path).map_err(IntoResponse::into_response)?;
    let credential = credential(&headers);
    let payload = body(&state, &store_slug, &credential, payload).await?;
    let view = state
        .carts
        .add_item(
            &store_slug,
            &credential,
            AddItem {
                product_id: payload.product_id,
                variant_id: payload.variant_id,
                quantity: payload.quantity,
            },
        )
        .await
        .map_err(|error| map_error(error).into_response())?;
    Ok(Json(view.into()))
}

async fn set_quantity(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<QuantityRequest>, JsonRejection>,
) -> Result<Json<CartResponse>, Response> {
    let (store_slug, variant_id) = line_path(path).map_err(IntoResponse::into_response)?;
    let credential = credential(&headers);
    let payload = body(&state, &store_slug, &credential, payload).await?;
    let view = state
        .carts
        .set_quantity(&store_slug, &credential, variant_id, payload.quantity)
        .await
        .map_err(|error| map_error(error).into_response())?;
    Ok(Json(view.into()))
}

async fn remove_item(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
    headers: HeaderMap,
) -> CartResult {
    let (store_slug, variant_id) = line_path(path)?;
    let view = state
        .carts
        .remove_item(&store_slug, &credential(&headers), variant_id)
        .await
        .map_err(map_error)?;
    Ok(Json(view.into()))
}

async fn apply_coupon(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<CouponRequest>, JsonRejection>,
) -> Result<Json<CartResponse>, Response> {
    let store_slug = store_slug(path).map_err(IntoResponse::into_response)?;
    let credential = credential(&headers);
    let payload = body(&state, &store_slug, &credential, payload).await?;
    let view = state
        .carts
        .apply_coupon(&store_slug, &credential, &payload.code)
        .await
        .map_err(|error| map_error(error).into_response())?;
    Ok(Json(view.into()))
}

async fn remove_coupon(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> CartResult {
    let view = state
        .carts
        .remove_coupon(&store_slug(path)?, &credential(&headers))
        .await
        .map_err(map_error)?;
    Ok(Json(view.into()))
}

async fn merge_carts(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<MergedResponse>, ApiError> {
    let merged = state
        .carts
        .merge(&store_slug(path)?, bearer(&headers), cart_token(&headers))
        .await
        .map_err(map_error)?;
    Ok(Json(MergedResponse {
        cart: merged.view.into(),
        merge: merged.report.map(Into::into),
    }))
}

pub(super) fn store_slug(path: Result<Path<String>, PathRejection>) -> Result<String, ApiError> {
    path.map(|Path(slug)| slug)
        .map_err(|_| ApplicationError::NotFound.into())
}

/// Um ID que não é UUID é uma linha inexistente: vira o ID nulo, que nenhuma linha tem.
fn line_path(
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<(String, Uuid), ApiError> {
    let Path((store_slug, variant_id)) = path.map_err(|_| ApplicationError::NotFound)?;
    Ok((
        store_slug,
        Uuid::parse_str(&variant_id).unwrap_or_else(|_| Uuid::nil()),
    ))
}

/// Com `Authorization` a requisição é do consumidor, válida ou não, e o token é ignorado.
pub(super) fn credential(headers: &HeaderMap) -> CartCredential {
    if headers.contains_key(AUTHORIZATION) {
        CartCredential::Consumer(bearer(headers).map(str::to_owned))
    } else {
        CartCredential::Guest(cart_token(headers).map(str::to_owned))
    }
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
}

fn cart_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(CART_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
}

/// Corpo grande é `413`; corpo inválido só é `422` para quem alcança o carrinho, senão a
/// resposta é a mesma da loja ou do carrinho inacessível.
pub(super) async fn body<T>(
    state: &AppState,
    store_slug: &str,
    credential: &CartCredential,
    payload: Result<Json<T>, JsonRejection>,
) -> Result<T, Response> {
    match payload {
        Ok(Json(payload)) => Ok(payload),
        Err(rejection) if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(ErrorResponse {
                error: ErrorDetail {
                    code: "payload_too_large",
                    message: "The request body is too large.",
                },
            }),
        )
            .into_response()),
        Err(_) => {
            state
                .carts
                .check_access(store_slug, credential)
                .await
                .map_err(|error| map_error(error).into_response())?;
            Err(ApiError::from(ApplicationError::Validation).into_response())
        }
    }
}

fn map_error(error: CartError) -> ApiError {
    match error {
        CartError::Validation => ApplicationError::Validation.into(),
        CartError::Unauthenticated => ApplicationError::Unauthenticated.into(),
        CartError::NotFound => ApplicationError::NotFound.into(),
        CartError::ItemNotPurchasable => ApiError::refined(
            ApplicationError::Validation,
            "item_not_purchasable",
            "This item cannot be purchased.",
        ),
        CartError::LineLimit => ApiError::refined(
            ApplicationError::Conflict,
            "cart_line_limit_reached",
            "The cart line limit was reached.",
        ),
        CartError::CouponNotApplicable => ApiError::refined(
            ApplicationError::Validation,
            "coupon_not_applicable",
            "This coupon cannot be applied.",
        ),
        CartError::Storage => ApplicationError::Unavailable.into(),
        CartError::Internal => ApplicationError::Internal.into(),
    }
}
