//! API pública da conta do consumidor (ADR-031). A loja vem só do slug e é resolvida antes de
//! qualquer outra validação; a sessão é um token opaco em `Authorization: Bearer`, sem cookie.

use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    consumers::application::{
        AccountView, ConsumerApplicationError, ConsumerPrincipal, IssuedSession,
    },
    customers::{CustomerAddress, CustomerAddressId, DeliveryAddress},
    presentation::api_error::ApiError,
};
use axum::{
    Json, Router,
    extract::{
        Path, State,
        rejection::{JsonRejection, PathRejection},
    },
    http::{HeaderMap, StatusCode, header::AUTHORIZATION},
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/public/stores/{store_slug}/account", get(account))
        .route(
            "/api/v1/public/stores/{store_slug}/account/register",
            post(register),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/account/login",
            post(login),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/account/logout",
            post(logout),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/account/password-reset",
            post(request_password_reset),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/account/password-reset/confirm",
            post(confirm_password_reset),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/account/profile",
            put(update_profile),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/account/addresses",
            get(list_addresses).post(add_address),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/account/addresses/{address_id}",
            get(get_address).put(update_address).delete(remove_address),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/account/addresses/{address_id}/default",
            put(set_default_address),
        )
}

#[derive(Deserialize)]
struct RegisterRequest {
    name: String,
    email: String,
    password: String,
}

#[derive(Deserialize)]
struct LoginRequest {
    email: String,
    password: String,
}

#[derive(Deserialize)]
struct ResetRequest {
    email: String,
}

#[derive(Deserialize)]
struct ResetConfirmation {
    token: String,
    new_password: String,
}

#[derive(Serialize)]
struct SessionResponse {
    access_token: String,
    token_type: &'static str,
    expires_at: i64,
}

impl From<IssuedSession> for SessionResponse {
    fn from(session: IssuedSession) -> Self {
        Self {
            access_token: session.token.expose().to_owned(),
            token_type: "Bearer",
            expires_at: session.expires_at_unix,
        }
    }
}

#[derive(Serialize)]
struct RegisteredAccount {
    id: Uuid,
    email: String,
    name: String,
    phone: Option<String>,
}

#[derive(Serialize)]
struct RegistrationResponse {
    account: RegisteredAccount,
    session: SessionResponse,
}

#[derive(Serialize)]
struct AccountResponse {
    id: Uuid,
    email: String,
    name: String,
    phone: Option<String>,
    height_cm: Option<u16>,
    session_expires_at: i64,
}

impl From<AccountView> for AccountResponse {
    fn from(account: AccountView) -> Self {
        Self {
            id: account.id.0,
            email: account.email,
            name: account.name,
            phone: account.phone,
            height_cm: account.height_cm,
            session_expires_at: account.session_expires_at_unix,
        }
    }
}

#[derive(Deserialize)]
struct ProfileRequest {
    name: String,
    /// Obrigatório no corpo: `null` remove o telefone principal.
    #[serde(deserialize_with = "Option::deserialize")]
    phone: Option<String>,
    /// Ausente mantém a altura; `null` a remove.
    #[serde(default, deserialize_with = "present")]
    height_cm: Option<Option<i64>>,
}

/// Distingue o campo ausente (`None`) do enviado como `null` (`Some(None)`).
fn present<'de, D>(deserializer: D) -> Result<Option<Option<i64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
struct AddressRequest {
    label: String,
    recipient_name: String,
    postal_code: String,
    street: String,
    number: String,
    complement: Option<String>,
    district: String,
    city: String,
    state: String,
}

impl From<AddressRequest> for DeliveryAddress {
    fn from(address: AddressRequest) -> Self {
        Self {
            label: address.label,
            recipient_name: address.recipient_name,
            postal_code: address.postal_code,
            street: address.street,
            number: address.number,
            complement: address.complement,
            district: address.district,
            city: address.city,
            state: address.state,
        }
    }
}

/// Endereços gravados pelo lojista podem não ter destinatário, número e bairro.
#[derive(Serialize)]
struct AddressResponse {
    id: Uuid,
    label: String,
    recipient_name: Option<String>,
    postal_code: String,
    street: String,
    number: Option<String>,
    complement: Option<String>,
    district: Option<String>,
    city: String,
    state: String,
    country_code: String,
    is_default: bool,
}

impl From<CustomerAddress> for AddressResponse {
    fn from(address: CustomerAddress) -> Self {
        Self {
            id: address.id.0,
            label: address.label,
            recipient_name: address.recipient_name,
            postal_code: address.postal_code,
            street: address.street,
            number: address.number,
            complement: address.complement,
            district: address.district,
            city: address.city,
            state: address.region,
            country_code: address.country_code,
            is_default: address.is_default,
        }
    }
}

#[derive(Serialize)]
struct AddressList {
    items: Vec<AddressResponse>,
}

async fn register(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    payload: Result<Json<RegisterRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<RegistrationResponse>), ApiError> {
    let store_slug = store_slug(path)?;
    let payload = body(&state, &store_slug, payload).await?;
    let registration = state
        .consumer_accounts
        .register(
            &store_slug,
            &payload.name,
            &payload.email,
            &payload.password,
        )
        .await
        .map_err(map_error)?;
    let account = registration.account;
    Ok((
        StatusCode::CREATED,
        Json(RegistrationResponse {
            account: RegisteredAccount {
                id: account.id.0,
                email: account.email,
                name: account.name,
                phone: account.phone,
            },
            session: registration.session.into(),
        }),
    ))
}

async fn login(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    payload: Result<Json<LoginRequest>, JsonRejection>,
) -> Result<Json<SessionResponse>, ApiError> {
    let store_slug = store_slug(path)?;
    let payload = body(&state, &store_slug, payload).await?;
    let session = state
        .consumer_accounts
        .login(&store_slug, &payload.email, &payload.password)
        .await
        .map_err(map_error)?;
    Ok(Json(session.into()))
}

async fn logout(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let principal = principal(&state, &store_slug(path)?, &headers).await?;
    state
        .consumer_accounts
        .logout(&principal)
        .await
        .map_err(map_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn account(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<AccountResponse>, ApiError> {
    let principal = principal(&state, &store_slug(path)?, &headers).await?;
    let account = state
        .consumer_accounts
        .account(&principal)
        .await
        .map_err(map_error)?;
    Ok(Json(account.into()))
}

/// A resposta não depende da existência da conta nem da entrega, que roda em segundo plano.
async fn request_password_reset(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    payload: Result<Json<ResetRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let store_slug = store_slug(path)?;
    let payload = body(&state, &store_slug, payload).await?;
    let delivery = state
        .consumer_recovery
        .prepare_reset(
            &store_slug,
            &payload.email,
            state.consumer_notifier.as_deref(),
        )
        .await
        .map_err(map_error)?;
    if let (Some(delivery), Some(notifier)) = (delivery, state.consumer_notifier.clone()) {
        let recovery = state.consumer_recovery.clone();
        tokio::spawn(async move {
            if let Err(error) = recovery.deliver_reset(delivery, notifier.as_ref()).await {
                tracing::warn!(error = %error, "consumer password reset delivery failed");
            }
        });
    }
    Ok(StatusCode::ACCEPTED)
}

async fn confirm_password_reset(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    payload: Result<Json<ResetConfirmation>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let store_slug = store_slug(path)?;
    let payload = body(&state, &store_slug, payload).await?;
    state
        .consumer_recovery
        .complete_reset(&store_slug, &payload.token, &payload.new_password)
        .await
        .map_err(map_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn update_profile(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<ProfileRequest>, JsonRejection>,
) -> Result<Json<AccountResponse>, ApiError> {
    let principal = principal(&state, &store_slug(path)?, &headers).await?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let account = state
        .consumer_accounts
        .update_profile(
            &principal,
            &payload.name,
            payload.phone.as_deref(),
            payload.height_cm,
        )
        .await
        .map_err(map_error)?;
    Ok(Json(account.into()))
}

async fn list_addresses(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<AddressList>, ApiError> {
    let principal = principal(&state, &store_slug(path)?, &headers).await?;
    let addresses = state
        .consumer_accounts
        .addresses(&principal)
        .await
        .map_err(map_error)?;
    Ok(Json(AddressList {
        items: addresses.into_iter().map(Into::into).collect(),
    }))
}

async fn add_address(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<AddressRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<AddressResponse>), ApiError> {
    let principal = principal(&state, &store_slug(path)?, &headers).await?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let address = state
        .consumer_accounts
        .add_address(&principal, payload.into())
        .await
        .map_err(map_error)?;
    Ok((StatusCode::CREATED, Json(address.into())))
}

async fn get_address(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<AddressResponse>, ApiError> {
    let (principal, address_id) = address_request(&state, path, &headers).await?;
    let address = state
        .consumer_accounts
        .address(&principal, address_id)
        .await
        .map_err(map_error)?;
    Ok(Json(address.into()))
}

async fn update_address(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<AddressRequest>, JsonRejection>,
) -> Result<Json<AddressResponse>, ApiError> {
    let (principal, address_id) = address_request(&state, path, &headers).await?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let address = state
        .consumer_accounts
        .update_address(&principal, address_id, payload.into())
        .await
        .map_err(map_error)?;
    Ok(Json(address.into()))
}

async fn remove_address(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let (principal, address_id) = address_request(&state, path, &headers).await?;
    state
        .consumer_accounts
        .remove_address(&principal, address_id)
        .await
        .map_err(map_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_default_address(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<AddressResponse>, ApiError> {
    let (principal, address_id) = address_request(&state, path, &headers).await?;
    let address = state
        .consumer_accounts
        .set_default_address(&principal, address_id)
        .await
        .map_err(map_error)?;
    Ok(Json(address.into()))
}

/// Autentica antes de olhar o ID; um ID que não é UUID é um endereço inexistente.
async fn address_request(
    state: &AppState,
    path: Result<Path<(String, String)>, PathRejection>,
    headers: &HeaderMap,
) -> Result<(ConsumerPrincipal, CustomerAddressId), ApiError> {
    let Path((store_slug, address_id)) = path.map_err(|_| ApplicationError::NotFound)?;
    let principal = principal(state, &store_slug, headers).await?;
    let address_id = Uuid::parse_str(&address_id).map_err(|_| ApplicationError::NotFound)?;
    Ok((principal, CustomerAddressId(address_id)))
}

/// Slug que nem pode ser lido da URL é uma loja que não existe.
fn store_slug(path: Result<Path<String>, PathRejection>) -> Result<String, ApiError> {
    path.map(|Path(slug)| slug)
        .map_err(|_| ApplicationError::NotFound.into())
}

/// Corpo inválido só é `422` em loja resolvida; nas demais a resposta é o `404` da loja.
async fn body<T>(
    state: &AppState,
    store_slug: &str,
    payload: Result<Json<T>, JsonRejection>,
) -> Result<T, ApiError> {
    match payload {
        Ok(Json(payload)) => Ok(payload),
        Err(_) => {
            state
                .consumer_accounts
                .store(store_slug)
                .await
                .map_err(map_error)?;
            Err(ApplicationError::Validation.into())
        }
    }
}

async fn principal(
    state: &AppState,
    store_slug: &str,
    headers: &HeaderMap,
) -> Result<ConsumerPrincipal, ApiError> {
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    state
        .consumer_accounts
        .authenticate(store_slug, token)
        .await
        .map_err(map_error)
}

fn map_error(error: ConsumerApplicationError) -> ApiError {
    match error {
        ConsumerApplicationError::Validation => ApplicationError::Validation.into(),
        ConsumerApplicationError::Unauthenticated
        | ConsumerApplicationError::InvalidCredentials => ApplicationError::Unauthenticated.into(),
        ConsumerApplicationError::NotFound => ApplicationError::NotFound.into(),
        ConsumerApplicationError::EmailAlreadyRegistered => ApiError::refined(
            ApplicationError::Conflict,
            "email_already_registered",
            "This e-mail is already registered in this store.",
        ),
        ConsumerApplicationError::AddressLimitReached => ApiError::refined(
            ApplicationError::Conflict,
            "address_limit_reached",
            "The address limit for this account was reached.",
        ),
        ConsumerApplicationError::Storage | ConsumerApplicationError::Unavailable => {
            ApplicationError::Unavailable.into()
        }
        ConsumerApplicationError::Internal => ApplicationError::Internal.into(),
    }
}
