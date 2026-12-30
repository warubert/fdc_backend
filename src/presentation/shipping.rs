//! Rotas de Shipping (ADR-033): cotação pública do carrinho e configuração de entrega no
//! Admin. Na cotação a loja vem do slug e o carrinho da credencial, como no carrinho; nenhum
//! preço, tarifa ou prazo do cliente é lido.
//! `Cache-Control: no-store` é o padrão dos cabeçalhos de segurança.

use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    identity::application::AuthenticatedSession,
    presentation::{api_error::ApiError, cart, identity::authenticated_session},
    shipping::{
        CURRENCY, LocalDate, PostalCode, ShippingError, ShippingMethodRule, ShippingRegionRule,
        ShippingRules,
        application::{
            QuoteDestination, ShippingApplicationError, ShippingQuote, ShippingSettings,
        },
        carrier::CarrierSettings,
        carrier_service::CarrierStatus,
    },
};
use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Path, State,
        rejection::{JsonRejection, PathRejection},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Corpo da configuração de entrega: até 200 regiões com 5 modalidades.
const SETTINGS_BODY_LIMIT_BYTES: usize = 256 * 1024;
const QUOTE_BODY_LIMIT_BYTES: usize = 16 * 1024;
const CARRIER_BODY_LIMIT_BYTES: usize = 16 * 1024;

pub fn router() -> Router<AppState> {
    let public = Router::new()
        .route(
            "/api/v1/public/stores/{store_slug}/cart/shipping-quote",
            post(create_quote),
        )
        .layer(DefaultBodyLimit::max(QUOTE_BODY_LIMIT_BYTES));
    let carrier = Router::new()
        .route(
            "/api/v1/admin/shipping/carrier",
            get(get_carrier).put(replace_carrier_settings),
        )
        .route(
            "/api/v1/admin/shipping/carrier/connection",
            post(start_carrier_connection)
                .put(complete_carrier_connection)
                .delete(disconnect_carrier),
        )
        .route(
            "/api/v1/admin/shipping/carrier/token",
            put(connect_carrier_token),
        )
        .layer(DefaultBodyLimit::max(CARRIER_BODY_LIMIT_BYTES));
    Router::new()
        .route(
            "/api/v1/admin/shipping/settings",
            get(get_settings).put(replace_settings),
        )
        .layer(DefaultBodyLimit::max(SETTINGS_BODY_LIMIT_BYTES))
        .merge(public)
        .merge(carrier)
}

/// Exatamente um dos destinos; campos extras, como tarifa ou total, são ignorados.
#[derive(Deserialize)]
struct QuoteRequest {
    postal_code: Option<String>,
    address_id: Option<Uuid>,
}

#[derive(Serialize)]
struct QuoteResponse {
    quote_id: Uuid,
    postal_code: String,
    /// `null` quando a tarifa é da transportadora (ADR-039).
    region_name: Option<String>,
    preparation_days: u16,
    options: Vec<OptionResponse>,
    timezone: String,
    issued_at: String,
    expires_at: String,
    /// Sempre `true`: a janela é estimativa, não garantia.
    estimate_only: bool,
}

/// Sem a tarifa configurada antes do frete grátis nem o mínimo; só quanto falta (ADR-038).
#[derive(Serialize)]
struct OptionResponse {
    code: String,
    name: String,
    fee: Money,
    free_shipping_applied: bool,
    free_shipping_remaining: Option<Money>,
    min_days: u16,
    max_days: u16,
    earliest_date: String,
    latest_date: String,
}

impl From<ShippingQuote> for QuoteResponse {
    fn from(quote: ShippingQuote) -> Self {
        let snapshot = quote.computation;
        let options = snapshot
            .options
            .iter()
            .map(|option| OptionResponse {
                code: option.code.to_string(),
                name: option.name.clone(),
                fee: option.fee.into(),
                free_shipping_applied: option.free_shipping_applied,
                free_shipping_remaining: snapshot.free_shipping_remaining(option).map(Into::into),
                min_days: option.min_days,
                max_days: option.max_days,
                earliest_date: option.earliest_date.to_string(),
                latest_date: option.latest_date.to_string(),
            })
            .collect();
        Self {
            quote_id: quote.id,
            postal_code: snapshot.postal_code.as_str().to_owned(),
            region_name: snapshot.region.map(|region| region.name),
            preparation_days: snapshot.preparation_days,
            options,
            timezone: snapshot.timezone,
            issued_at: instant(snapshot.issued_at),
            expires_at: instant(snapshot.expires_at),
            estimate_only: true,
        }
    }
}

async fn create_quote(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<QuoteRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<QuoteResponse>), Response> {
    let store_slug = cart::store_slug(path).map_err(IntoResponse::into_response)?;
    let credential = cart::credential(&headers);
    let payload = cart::body(&state, &store_slug, &credential, payload).await?;
    let quote = state
        .shipping_quotes
        .quote(
            &store_slug,
            &credential,
            QuoteDestination {
                postal_code: payload.postal_code,
                address_id: payload.address_id,
            },
        )
        .await
        .map_err(|error| map_error(error).into_response())?;
    Ok((StatusCode::CREATED, Json(quote.into())))
}

/// `amount` é string decimal; `currency` precisa ser `BRL`.
#[derive(Deserialize)]
struct MoneyRequest {
    amount: String,
    currency: String,
}

impl MoneyRequest {
    fn decimal(&self) -> Result<Decimal, ShippingError> {
        let invalid = ShippingError::Validation { field: "money" };
        if self.currency != CURRENCY {
            return Err(invalid);
        }
        Decimal::from_str_exact(&self.amount).map_err(|_| invalid)
    }
}

/// Campos extras, como `code` ou `version` devolvidos pelo `GET`, são ignorados.
#[derive(Deserialize)]
struct SettingsRequest {
    preparation_days: i64,
    regions: Vec<RegionRequest>,
}

#[derive(Deserialize)]
struct RegionRequest {
    name: String,
    postal_code_start: String,
    postal_code_end: String,
    methods: Vec<MethodRequest>,
}

#[derive(Deserialize)]
struct MethodRequest {
    name: String,
    fee: MoneyRequest,
    free_shipping_min_subtotal: Option<MoneyRequest>,
    transit_min_days: i64,
    transit_max_days: i64,
}

impl SettingsRequest {
    /// Valida cada região; as regras do conjunto (limites e sobreposição) são do caso de uso.
    fn rules(self) -> Result<ShippingRules, ShippingError> {
        let mut regions = Vec::with_capacity(self.regions.len());
        for region in self.regions {
            let mut methods = Vec::with_capacity(region.methods.len());
            for method in region.methods {
                methods.push(ShippingMethodRule::new(
                    &method.name,
                    method.fee.decimal()?,
                    method
                        .free_shipping_min_subtotal
                        .map(|minimum| minimum.decimal())
                        .transpose()?,
                    method.transit_min_days,
                    method.transit_max_days,
                )?);
            }
            regions.push(ShippingRegionRule::new(
                &region.name,
                PostalCode::parse(&region.postal_code_start)?,
                PostalCode::parse(&region.postal_code_end)?,
                methods,
            )?);
        }
        Ok(ShippingRules {
            preparation_days: u16::try_from(self.preparation_days).map_err(|_| {
                ShippingError::Validation {
                    field: "preparation_days",
                }
            })?,
            regions,
        })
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

/// RFC 3339 em UTC.
fn instant(unix: i64) -> String {
    let date = LocalDate(unix.div_euclid(86_400));
    let seconds = unix.rem_euclid(86_400);
    format!(
        "{date}T{:02}:{:02}:{:02}Z",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

#[derive(Serialize)]
struct SettingsResponse {
    version: i64,
    preparation_days: u16,
    regions: Vec<RegionResponse>,
    updated_at: Option<String>,
    updated_by_user_id: Option<Uuid>,
}

#[derive(Serialize)]
struct RegionResponse {
    name: String,
    postal_code_start: String,
    postal_code_end: String,
    methods: Vec<MethodResponse>,
}

#[derive(Serialize)]
struct MethodResponse {
    code: String,
    name: String,
    fee: Money,
    free_shipping_min_subtotal: Option<Money>,
    transit_min_days: u16,
    transit_max_days: u16,
}

impl From<ShippingSettings> for SettingsResponse {
    fn from(settings: ShippingSettings) -> Self {
        Self {
            version: settings.version,
            preparation_days: settings.rules.preparation_days,
            regions: settings
                .rules
                .regions
                .into_iter()
                .map(|region| RegionResponse {
                    name: region.name,
                    postal_code_start: region.postal_code_start.as_str().to_owned(),
                    postal_code_end: region.postal_code_end.as_str().to_owned(),
                    methods: region
                        .methods
                        .into_iter()
                        .zip(1..)
                        .map(|(method, code): (_, u8)| MethodResponse {
                            code: code.to_string(),
                            name: method.name,
                            fee: method.fee.into(),
                            free_shipping_min_subtotal: method
                                .free_shipping_min_subtotal
                                .map(Money::from),
                            transit_min_days: method.transit_min_days,
                            transit_max_days: method.transit_max_days,
                        })
                        .collect(),
                })
                .collect(),
            updated_at: settings.updated_at.map(instant),
            updated_by_user_id: settings.updated_by.map(|user| user.0),
        }
    }
}

async fn get_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<SettingsResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let settings = state.shipping_rules.get(&actor).await.map_err(map_error)?;
    Ok(Json(settings.into()))
}

async fn replace_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<SettingsRequest>, JsonRejection>,
) -> Result<Json<SettingsResponse>, Response> {
    let actor = authenticated_session(&state, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    state
        .shipping_rules
        .authorize_manage(&actor)
        .await
        .map_err(|error| map_error(error).into_response())?;
    let Json(payload) = payload.map_err(rejected_body)?;
    let rules = payload
        .rules()
        .map_err(|_| ApiError::from(ApplicationError::Validation).into_response())?;
    let settings = state
        .shipping_rules
        .replace(&actor, rules)
        .await
        .map_err(|error| map_error(error).into_response())?;
    Ok(Json(settings.into()))
}

/// Substitui a configuração inteira: campo ausente fica vazio.
#[derive(Deserialize)]
struct CarrierSettingsRequest {
    enabled: bool,
    origin_postal_code: Option<String>,
    free_shipping_min_subtotal: Option<MoneyRequest>,
}

/// O que o SuperFrete devolveu à página do Admin.
#[derive(Deserialize)]
struct CarrierConnectionRequest {
    code: String,
    state: String,
}

/// Token que o lojista gerou na conta dele.
#[derive(Deserialize)]
struct CarrierTokenRequest {
    token: String,
}

#[derive(Serialize)]
struct CarrierResponse {
    provider: &'static str,
    available: bool,
    oauth_available: bool,
    enabled: bool,
    origin_postal_code: Option<String>,
    free_shipping_min_subtotal: Option<Money>,
    connection: CarrierConnectionResponse,
}

#[derive(Serialize)]
struct CarrierConnectionResponse {
    status: &'static str,
    connected_at: Option<String>,
}

#[derive(Serialize)]
struct StartedConnectionResponse {
    authorization_url: String,
    expires_at: String,
}

impl From<CarrierStatus> for CarrierResponse {
    fn from(status: CarrierStatus) -> Self {
        Self {
            provider: "superfrete",
            available: status.available,
            oauth_available: status.oauth_available,
            enabled: status.settings.enabled,
            origin_postal_code: status
                .settings
                .origin_postal_code
                .map(|origin| origin.as_str().to_owned()),
            free_shipping_min_subtotal: status.settings.free_shipping_min_subtotal.map(Money::from),
            connection: CarrierConnectionResponse {
                status: match status.connection {
                    None => "disconnected",
                    Some(connection) if connection.rejected => "rejected",
                    Some(_) => "connected",
                },
                connected_at: status
                    .connection
                    .map(|connection| instant(connection.connected_at)),
            },
        }
    }
}

async fn get_carrier(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<CarrierResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let status = state
        .shipping_carrier
        .status(&actor)
        .await
        .map_err(map_error)?;
    Ok(Json(status.into()))
}

/// Sessão com permissão de gravar, conferida antes de olhar o corpo.
async fn carrier_manager(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<AuthenticatedSession, ApiError> {
    let actor = authenticated_session(state, headers).await?;
    state
        .shipping_rules
        .authorize_manage(&actor)
        .await
        .map_err(map_error)?;
    Ok(actor)
}

async fn replace_carrier_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<CarrierSettingsRequest>, JsonRejection>,
) -> Result<Json<CarrierResponse>, Response> {
    let actor = carrier_manager(&state, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let Json(payload) = payload.map_err(rejected_body)?;
    let settings = payload
        .free_shipping_min_subtotal
        .map(|minimum| minimum.decimal())
        .transpose()
        .and_then(|minimum| {
            CarrierSettings::new(
                payload.enabled,
                payload.origin_postal_code.as_deref(),
                minimum,
            )
        })
        .map_err(|_| ApiError::from(ApplicationError::Validation).into_response())?;
    let status = state
        .shipping_carrier
        .replace_settings(&actor, settings)
        .await
        .map_err(|error| map_error(error).into_response())?;
    Ok(Json(status.into()))
}

async fn start_carrier_connection(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<StartedConnectionResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let started = state
        .shipping_carrier
        .start_connection(&actor)
        .await
        .map_err(map_error)?;
    Ok((
        StatusCode::CREATED,
        Json(StartedConnectionResponse {
            authorization_url: started.authorization_url,
            expires_at: instant(started.expires_at),
        }),
    ))
}

async fn complete_carrier_connection(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<CarrierConnectionRequest>, JsonRejection>,
) -> Result<Json<CarrierResponse>, Response> {
    let actor = carrier_manager(&state, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let Json(payload) = payload.map_err(rejected_body)?;
    let refused = |error| map_error(error).into_response();
    state
        .shipping_carrier
        .complete_connection(&actor, &payload.code, &payload.state)
        .await
        .map_err(refused)?;
    let status = state
        .shipping_carrier
        .status(&actor)
        .await
        .map_err(refused)?;
    Ok(Json(status.into()))
}

async fn connect_carrier_token(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<CarrierTokenRequest>, JsonRejection>,
) -> Result<Json<CarrierResponse>, Response> {
    let actor = carrier_manager(&state, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let Json(payload) = payload.map_err(rejected_body)?;
    let refused = |error| map_error(error).into_response();
    state
        .shipping_carrier
        .connect_token(&actor, &payload.token)
        .await
        .map_err(refused)?;
    let status = state
        .shipping_carrier
        .status(&actor)
        .await
        .map_err(refused)?;
    Ok(Json(status.into()))
}

async fn disconnect_carrier(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    state
        .shipping_carrier
        .disconnect(&actor)
        .await
        .map_err(map_error)?;
    Ok(StatusCode::NO_CONTENT)
}

fn rejected_body(rejection: JsonRejection) -> Response {
    if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
        payload_too_large()
    } else {
        ApiError::from(ApplicationError::Validation).into_response()
    }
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

pub(super) fn payload_too_large() -> Response {
    (
        StatusCode::PAYLOAD_TOO_LARGE,
        Json(ErrorResponse {
            error: ErrorDetail {
                code: "payload_too_large",
                message: "The request body is too large.",
            },
        }),
    )
        .into_response()
}

fn map_error(error: ShippingApplicationError) -> ApiError {
    match error {
        ShippingApplicationError::Validation => ApplicationError::Validation.into(),
        ShippingApplicationError::Unauthenticated => ApplicationError::Unauthenticated.into(),
        ShippingApplicationError::Forbidden => ApplicationError::Forbidden.into(),
        ShippingApplicationError::NotFound => ApplicationError::NotFound.into(),
        ShippingApplicationError::RegionsOverlap => ApiError::refined(
            ApplicationError::Validation,
            "shipping_regions_overlap",
            "Shipping regions cannot overlap.",
        ),
        ShippingApplicationError::CartNotQuotable => ApiError::refined(
            ApplicationError::Validation,
            "cart_not_quotable",
            "The cart has no item that can be shipped.",
        ),
        ShippingApplicationError::NotAvailable => ApiError::refined(
            ApplicationError::Validation,
            "shipping_not_available",
            "Shipping is not available for this postal code.",
        ),
        ShippingApplicationError::CarrierNotConfigured => ApiError::refined(
            ApplicationError::Unavailable,
            "carrier_not_configured",
            "The carrier integration is not configured.",
        ),
        ShippingApplicationError::CarrierAuthorizationInvalid => ApiError::refined(
            ApplicationError::Validation,
            "carrier_authorization_invalid",
            "The carrier authorization is invalid or expired. Start again.",
        ),
        ShippingApplicationError::CarrierOriginNotFound => ApiError::refined(
            ApplicationError::Validation,
            "carrier_origin_not_found",
            "The carrier does not know the origin postal code.",
        ),
        ShippingApplicationError::CarrierTokenInvalid => ApiError::refined(
            ApplicationError::Validation,
            "carrier_token_invalid",
            "The carrier refused this access token.",
        ),
        ShippingApplicationError::CarrierUnavailable => ApiError::refined(
            ApplicationError::Unavailable,
            "carrier_unavailable",
            "The carrier is unavailable. Try again later.",
        ),
        ShippingApplicationError::Storage => ApplicationError::Unavailable.into(),
        ShippingApplicationError::Internal => ApplicationError::Internal.into(),
    }
}
