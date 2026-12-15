use crate::bootstrap::AppState;
use axum::{
    Json, Router, extract::State, http::StatusCode, middleware, response::IntoResponse,
    routing::get,
};
use serde::Serialize;
use std::time::Duration;
use tower_http::{cors::CorsLayer, trace::TraceLayer};

const STORAGE_CHECK_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
}

pub fn router(state: AppState, allowed_origins: Vec<String>) -> Router {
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
}

async fn liveness() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok" })
}

async fn readiness(State(state): State<AppState>) -> impl IntoResponse {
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
        (StatusCode::OK, Json(HealthResponse { status: "ok" }))
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(HealthResponse {
                status: "not_ready",
            }),
        )
    }
}

#[cfg(test)]
#[path = "../tests/unit/health.rs"]
mod tests;
