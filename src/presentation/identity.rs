use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    identity::{
        Permission, Role, TenantId, UserId,
        application::{
            AuditEventFilter, AuditEventSummary, AuthenticatedSession, IdentityError,
            IdentitySnapshot, TenantMembership,
        },
        session_refresh::RenewableSession,
        team::TeamMember,
    },
    presentation::{api_error::ApiError, session_cookie::refresh_cookie},
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{
        HeaderMap, StatusCode,
        header::{AUTHORIZATION, SET_COOKIE},
    },
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/refresh", post(refresh_session))
        .route("/api/v1/auth/password-reset", post(request_password_reset))
        .route(
            "/api/v1/auth/password-reset/confirm",
            post(confirm_password_reset),
        )
        .route("/api/v1/identity", get(current_identity))
        .route("/api/v1/identity/tenant", put(select_tenant))
        .route("/api/v1/identity/team", get(list_team_members))
        .route("/api/v1/identity/invitations", post(create_invitation))
        .route(
            "/api/v1/identity/invitations/accept",
            post(accept_invitation),
        )
        .route(
            "/api/v1/identity/team/{user_id}/role",
            put(change_member_role),
        )
        .route("/api/v1/identity/team/{user_id}", delete(remove_member))
        .route("/api/v1/admin/audit/events", get(list_audit_events))
}

#[derive(Deserialize)]
struct AuditEventsQuery {
    #[serde(default = "default_audit_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
    action: Option<String>,
    entity_type: Option<String>,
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

#[derive(Deserialize)]
struct CreateInvitationRequest {
    email: String,
    role: String,
}

#[derive(Deserialize)]
struct AcceptInvitationRequest {
    token: String,
    new_password: Option<String>,
}

#[derive(Deserialize)]
struct ChangeMemberRoleRequest {
    role: String,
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
    role: String,
    permissions: Vec<String>,
}

#[derive(Serialize)]
struct TeamMemberResponse {
    user_id: Uuid,
    email: String,
    is_owner: bool,
    role: String,
    permissions: Vec<String>,
}

#[derive(Serialize)]
struct InvitationResponse {
    id: Uuid,
    expires_at: i64,
}

#[derive(Serialize)]
struct AuditEventResponse {
    id: Uuid,
    actor_user_id: Uuid,
    action: String,
    entity_type: String,
    entity_id: Uuid,
    occurred_at: String,
}

async fn login(
    State(state): State<AppState>,
    payload: Result<Json<LoginRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let session = state
        .session_refresh
        .login(&payload.email, &payload.password)
        .await
        .map_err(map_identity_error)?;
    Ok(renewable_session_response(&state, session))
}

/// Renova a sessão pelo cookie HttpOnly. Exige `Origin` configurada (CSRF); em `401` o
/// cookie é limpo.
async fn refresh_session(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !state.refresh_cookie.origin_allowed(&headers) {
        return ApiError::from(ApplicationError::Forbidden).into_response();
    }
    let Some(token) = refresh_cookie(&headers) else {
        return with_cleared_cookie(&state, ApplicationError::Unauthenticated.into());
    };
    match state.session_refresh.refresh(token).await {
        Ok(session) => renewable_session_response(&state, session),
        Err(error) => with_cleared_cookie(&state, map_identity_error(error)),
    }
}

fn renewable_session_response(state: &AppState, session: RenewableSession) -> Response {
    let Some(cookie) = state.refresh_cookie.issue(
        session.refresh_token.expose(),
        session.session_remaining_seconds,
    ) else {
        return ApiError::from(ApplicationError::Internal).into_response();
    };
    (
        StatusCode::OK,
        [(SET_COOKIE, cookie)],
        Json(LoginResponse {
            access_token: session.access_token,
            token_type: "Bearer",
            expires_at: session.access_expires_at_unix,
        }),
    )
        .into_response()
}

fn with_cleared_cookie(state: &AppState, error: ApiError) -> Response {
    let mut response = error.into_response();
    if response.status() == StatusCode::UNAUTHORIZED {
        response
            .headers_mut()
            .insert(SET_COOKIE, state.refresh_cookie.clear());
    }
    response
}

/// Responde `202` igualmente para contas existentes e inexistentes; o e-mail é enviado em
/// segundo plano e falhas de entrega só aparecem no log (ADR-015).
async fn request_password_reset(
    State(state): State<AppState>,
    payload: Result<Json<PasswordResetRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let sender = state
        .recovery_email_sender
        .clone()
        .ok_or(ApplicationError::Unavailable)?;
    let delivery = state
        .password_recovery
        .prepare_reset(&payload.email, sender.as_ref())
        .await
        .map_err(map_identity_error)?;
    if let Some(delivery) = delivery {
        let recovery = state.password_recovery.clone();
        tokio::spawn(async move {
            if recovery
                .deliver_reset(delivery, sender.as_ref())
                .await
                .is_err()
            {
                tracing::warn!("password reset email delivery failed; reset token removed");
            }
        });
    }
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

/// Encerra a sessão pelo bearer ou, sem bearer válido, pelo cookie de refresh com `Origin`
/// configurada. Sempre limpa o cookie.
async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    match end_session(&state, &headers).await {
        Ok(()) => {
            let mut response = StatusCode::NO_CONTENT.into_response();
            response
                .headers_mut()
                .insert(SET_COOKIE, state.refresh_cookie.clear());
            response
        }
        Err(error) => with_cleared_cookie(&state, error),
    }
}

async fn end_session(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    let mut ended = false;
    if let Some(token) = bearer_token(headers) {
        match state.identity.authenticate(token).await {
            Ok(session) => {
                state
                    .identity
                    .logout(&session)
                    .await
                    .map_err(map_identity_error)?;
                ended = true;
            }
            Err(IdentityError::Unauthenticated) => {}
            Err(error) => return Err(map_identity_error(error)),
        }
    }
    if let Some(token) =
        refresh_cookie(headers).filter(|_| state.refresh_cookie.origin_allowed(headers))
    {
        match state.session_refresh.revoke(token).await {
            Ok(()) => ended = true,
            Err(IdentityError::Unauthenticated) => {}
            Err(error) => return Err(map_identity_error(error)),
        }
    }
    if ended {
        Ok(())
    } else {
        Err(ApplicationError::Unauthenticated.into())
    }
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|token| !token.is_empty())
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

async fn list_team_members(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<TeamMemberResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let members = state
        .team
        .list_members(&actor)
        .await
        .map_err(map_identity_error)?;
    Ok(Json(
        members.into_iter().map(team_member_response).collect(),
    ))
}

async fn list_audit_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<AuditEventsQuery>, QueryRejection>,
) -> Result<Json<Vec<AuditEventResponse>>, ApiError> {
    let Query(query) = query.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let events = state
        .identity
        .list_audit_events(
            &actor,
            AuditEventFilter {
                action: query.action,
                entity_type: query.entity_type,
                limit: query.limit,
                offset: query.offset,
            },
        )
        .await
        .map_err(map_identity_error)?;
    Ok(Json(events.into_iter().map(audit_event_response).collect()))
}

async fn create_invitation(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<CreateInvitationRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<InvitationResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let role = parse_role(&payload.role)?;
    let actor = authenticated_session(&state, &headers).await?;
    let sender = state
        .team_invitation_email_sender
        .as_deref()
        .ok_or(ApplicationError::Unavailable)?;
    let invitation = state
        .team
        .invite_member(&actor, &payload.email, role, sender)
        .await
        .map_err(map_identity_error)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(InvitationResponse {
            id: invitation.id,
            expires_at: invitation.expires_at_unix,
        }),
    ))
}

async fn accept_invitation(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<AcceptInvitationRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = optional_authenticated_session(&state, &headers).await?;
    state
        .team
        .accept_invitation(
            &payload.token,
            actor.as_ref(),
            payload.new_password.as_deref(),
        )
        .await
        .map_err(map_identity_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn change_member_role(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<ChangeMemberRoleRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let role = parse_role(&payload.role)?;
    let actor = authenticated_session(&state, &headers).await?;
    state
        .team
        .change_member_role(&actor, UserId(user_id), role)
        .await
        .map_err(map_identity_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_member(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    state
        .team
        .remove_member(&actor, UserId(user_id))
        .await
        .map_err(map_identity_error)?;
    Ok(StatusCode::NO_CONTENT)
}

fn parse_role(key: &str) -> Result<Role, ApiError> {
    Role::from_key(key).ok_or(ApplicationError::Validation.into())
}

pub(super) async fn authenticated_session(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<AuthenticatedSession, ApiError> {
    optional_authenticated_session(state, headers)
        .await?
        .ok_or_else(|| ApplicationError::Unauthenticated.into())
}

async fn optional_authenticated_session(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<AuthenticatedSession>, ApiError> {
    let Some(value) = headers.get(AUTHORIZATION) else {
        return Ok(None);
    };
    let token = value
        .to_str()
        .ok()
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|token| !token.is_empty())
        .ok_or(ApplicationError::Unauthenticated)?;
    state
        .identity
        .authenticate(token)
        .await
        .map(Some)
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
        role: membership.membership.role.key().to_owned(),
        permissions: role_permissions(membership.membership.role),
    }
}

fn team_member_response(member: TeamMember) -> TeamMemberResponse {
    TeamMemberResponse {
        user_id: member.user_id.0,
        email: member.email,
        is_owner: member.is_owner,
        role: member.role.key().to_owned(),
        permissions: role_permissions(member.role),
    }
}

fn audit_event_response(event: AuditEventSummary) -> AuditEventResponse {
    AuditEventResponse {
        id: event.id,
        actor_user_id: event.actor_user_id.0,
        action: event.action,
        entity_type: event.entity_type,
        entity_id: event.entity_id,
        occurred_at: event.occurred_at,
    }
}

fn default_audit_limit() -> u32 {
    25
}

fn role_permissions(role: Role) -> Vec<String> {
    role.permissions()
        .iter()
        .map(|permission: &Permission| permission.key().to_owned())
        .collect()
}

fn map_identity_error(error: IdentityError) -> ApiError {
    ApiError::from(ApplicationError::from(error))
}
