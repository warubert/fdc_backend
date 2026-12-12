use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    identity::{
        TenantId,
        application::{AuthenticatedSession, IdentityError, IdentitySnapshot, TenantMembership},
    },
    presentation::api_error::ApiError,
};
use axum::{
    Json, Router,
    extract::{State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode, header::AUTHORIZATION},
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/password-reset", post(request_password_reset))
        .route(
            "/api/v1/auth/password-reset/confirm",
            post(confirm_password_reset),
        )
        .route("/api/v1/identity", get(current_identity))
        .route("/api/v1/identity/tenant", put(select_tenant))
}

#[derive(Deserialize)]
struct LoginRequest {
    email: String,
    password: String,
}

#[derive(Serialize)]
struct LoginResponse {
    access_token: String,
    token_type: &'static str,
    expires_at: i64,
}

#[derive(Deserialize)]
struct SelectTenantRequest {
    tenant_id: Uuid,
}

#[derive(Deserialize)]
struct PasswordResetRequest {
    email: String,
}

#[derive(Deserialize)]
struct PasswordResetConfirmation {
    token: String,
    new_password: String,
}

#[derive(Serialize)]
struct IdentityResponse {
    id: Uuid,
    email: String,
    memberships: Vec<MembershipResponse>,
    active_tenant_id: Option<Uuid>,
}

#[derive(Serialize)]
struct MembershipResponse {
    tenant_id: Uuid,
    name: String,
    slug: String,
    is_owner: bool,
}

async fn login(
    State(state): State<AppState>,
    payload: Result<Json<LoginRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<LoginResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let login = state
        .identity
        .login(&payload.email, &payload.password)
        .await
        .map_err(map_identity_error)?;
    Ok((
        StatusCode::OK,
        Json(LoginResponse {
            access_token: login.access_token,
            token_type: "Bearer",
            expires_at: login.expires_at_unix,
        }),
    ))
}

async fn request_password_reset(
    State(state): State<AppState>,
    payload: Result<Json<PasswordResetRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let sender = state
        .recovery_email_sender
        .as_deref()
        .ok_or(ApplicationError::Unavailable)?;
    state
        .password_recovery
        .request_reset(&payload.email, sender)
        .await
        .map_err(map_identity_error)?;
    Ok(StatusCode::ACCEPTED)
}

async fn confirm_password_reset(
    State(state): State<AppState>,
    payload: Result<Json<PasswordResetConfirmation>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    state
        .password_recovery
        .complete_reset(&payload.token, &payload.new_password)
        .await
        .map_err(map_identity_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<StatusCode, ApiError> {
    let session = authenticated_session(&state, &headers).await?;
    state
        .identity
        .logout(&session)
        .await
        .map_err(map_identity_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn current_identity(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<IdentityResponse>, ApiError> {
    let session = authenticated_session(&state, &headers).await?;
    let identity = state
        .identity
        .current_identity(&session)
        .await
        .map_err(map_identity_error)?;
    Ok(Json(identity_response(identity)))
}

async fn select_tenant(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<SelectTenantRequest>, JsonRejection>,
) -> Result<Json<IdentityResponse>, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let session = authenticated_session(&state, &headers).await?;
    state
        .identity
        .select_tenant(&session, TenantId(payload.tenant_id))
        .await
        .map_err(map_identity_error)?;
    let identity = state
        .identity
        .current_identity(&session)
        .await
        .map_err(map_identity_error)?;
    Ok(Json(identity_response(identity)))
}

async fn authenticated_session(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<AuthenticatedSession, ApiError> {
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|token| !token.is_empty())
        .ok_or(ApplicationError::Unauthenticated)?;
    state
        .identity
        .authenticate(token)
        .await
        .map_err(map_identity_error)
}

fn identity_response(identity: IdentitySnapshot) -> IdentityResponse {
    IdentityResponse {
        id: identity.user.id.0,
        email: identity.user.email,
        memberships: identity
            .memberships
            .into_iter()
            .map(membership_response)
            .collect(),
        active_tenant_id: identity.active_tenant_id.map(|tenant_id| tenant_id.0),
    }
}

fn membership_response(membership: TenantMembership) -> MembershipResponse {
    MembershipResponse {
        tenant_id: membership.tenant.id.0,
        name: membership.tenant.name,
        slug: membership.tenant.slug,
        is_owner: membership.membership.is_owner,
    }
}

fn map_identity_error(error: IdentityError) -> ApiError {
    ApiError::from(ApplicationError::from(error))
}
