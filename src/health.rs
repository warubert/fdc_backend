use crate::{
    application::ApplicationError, bootstrap::AppState, presentation::api_error::ApiError,
};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    middleware,
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tower_http::{cors::CorsLayer, trace::TraceLayer};

const STORAGE_CHECK_TIMEOUT: Duration = Duration::from_secs(2);
const HEALTH_TOKEN_HEADER: &str = "x-health-token";

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
}

pub fn router(state: AppState, allowed_origins: Vec<String>) -> Router {
    let strict_transport_security = state.strict_transport_security;
    let allowed_origins = allowed_origins
        .iter()
        .filter_map(|origin| axum::http::HeaderValue::from_str(origin).ok())
        .collect::<Vec<_>>();
    Router::new()
        .route("/api/v1/health/live", get(liveness))
        .route("/api/v1/health/ready", get(readiness))
        .merge(crate::presentation::catalog::router())
        .merge(crate::presentation::identity::router())
        .merge(crate::presentation::inventory::router())
        .merge(crate::presentation::materials::router())
        .merge(crate::presentation::procurement::router())
        .merge(crate::presentation::customers::router())
        .merge(crate::presentation::promotions::router())
        .merge(crate::presentation::notifications::router())
        .merge(crate::presentation::storefront::router())
        .merge(crate::presentation::public_storefront::router())
        .merge(crate::presentation::consumer_account::router())
        .merge(crate::presentation::cart::router())
        .merge(crate::presentation::checkout::router())
        .merge(crate::presentation::orders_admin::router())
        .merge(crate::presentation::shipping::router())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::presentation::rate_limit::limit_auth_requests,
        ))
        .with_state(state)
        .layer(
            CorsLayer::new()
                .allow_origin(allowed_origins)
                // Necessário para o cookie HttpOnly de refresh (ADR-014); origens são exatas.
                .allow_credentials(true)
                .expose_headers([axum::http::header::RETRY_AFTER])
                .allow_methods([
                    axum::http::Method::GET,
                    axum::http::Method::POST,
                    axum::http::Method::PUT,
                    axum::http::Method::DELETE,
                ])
                .allow_headers([
                    axum::http::header::AUTHORIZATION,
                    axum::http::header::CONTENT_TYPE,
                    axum::http::HeaderName::from_static("idempotency-key"),
                    axum::http::HeaderName::from_static(
                        crate::presentation::cart::CART_TOKEN_HEADER,
                    ),
                    axum::http::HeaderName::from_static(
                        crate::presentation::checkout::ORDER_TOKEN_HEADER,
                    ),
                ]),
        )
        .layer(
            TraceLayer::new_for_http().make_span_with(|request: &axum::http::Request<_>| {
                let request_id = request
                    .headers()
                    .get("x-request-id")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or("missing");
                tracing::info_span!(
                    "http_request",
                    method = %request.method(),
                    request_id
                )
            }),
        )
        .layer(middleware::from_fn(crate::observability::assign_request_id))
        .layer(middleware::from_fn_with_state(
            strict_transport_security,
            crate::presentation::security_headers::add_security_headers,
        ))
}

async fn liveness() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok" })
}

/// Com `HEALTH_READY_TOKEN` definido, exige o cabeçalho `x-health-token` e responde `404`
/// sem ele, para não expor o estado das dependências (ADR-015).
async fn readiness(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(expected) = state.health_ready_token.as_deref() {
        let presented = headers
            .get(HEALTH_TOKEN_HEADER)
            .map(|value| value.as_bytes())
            .unwrap_or_default();
        if !tokens_match(presented, expected.as_bytes()) {
            return ApiError::from(ApplicationError::NotFound).into_response();
        }
    }
    let database_ready = sqlx::query("SELECT 1")
        .execute(&state.database)
        .await
        .is_ok();
    let storage_ready = tokio::time::timeout(
        STORAGE_CHECK_TIMEOUT,
        state
            .object_storage
            .head_bucket()
            .bucket(&state.bucket)
            .send(),
    )
    .await
    .is_ok_and(|result| result.is_ok());

    if database_ready && storage_ready {
        (StatusCode::OK, Json(HealthResponse { status: "ok" })).into_response()
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(HealthResponse {
                status: "not_ready",
            }),
        )
            .into_response()
    }
}

/// Compara os digests SHA-256 em tempo constante, sem revelar o tamanho do token.
fn tokens_match(presented: &[u8], expected: &[u8]) -> bool {
    let presented = Sha256::digest(presented);
    let expected = Sha256::digest(expected);
    presented
        .iter()
        .zip(expected.iter())
        .fold(0_u8, |difference, (left, right)| {
            difference | (left ^ right)
        })
        == 0
}

#[cfg(test)]
#[path = "../tests/unit/health.rs"]
mod tests;
