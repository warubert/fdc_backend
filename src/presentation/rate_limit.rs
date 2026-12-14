use crate::bootstrap::AppState;
use axum::{
    Json,
    body::Body,
    extract::{ConnectInfo, State},
    http::{Method, Request, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::net::SocketAddr;

const REQUESTS_PER_MINUTE: i32 = 30;

#[derive(Serialize)]
struct ErrorResponse {
    error: ErrorDetail,
}

#[derive(Serialize)]
struct ErrorDetail {
    code: &'static str,
    message: &'static str,
}

pub(crate) async fn limit_auth_requests(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let operation = match (request.method(), request.uri().path()) {
        (&Method::POST, "/api/v1/auth/login") => "login",
        (&Method::POST, "/api/v1/auth/password-reset") => "password_reset",
        (&Method::POST, "/api/v1/auth/password-reset/confirm") => "password_reset_confirm",
        (&Method::POST, "/api/v1/identity/invitations/accept") => "invitation_accept",
        _ => return next.run(request).await,
    };
    let Some(ConnectInfo(address)) = request.extensions().get::<ConnectInfo<SocketAddr>>() else {
        tracing::error!("client connection information unavailable for authentication rate limit");
        return unavailable();
    };
    let ip = address.ip().to_canonical();
    let hash = Sha256::digest(format!("{}:{ip}", state.rate_limit_secret).as_bytes());

    let result: Result<(bool, i64), sqlx::Error> = sqlx::query_as(
        "WITH expired AS ( \
             SELECT client_hash, operation FROM auth_rate_limits \
             WHERE expires_at < clock_timestamp() - interval '1 minute' \
               AND (client_hash, operation) <> ($1, $2) \
             ORDER BY expires_at LIMIT 16 FOR UPDATE SKIP LOCKED \
         ), removed AS ( \
             DELETE FROM auth_rate_limits AS limits USING expired \
             WHERE limits.client_hash = expired.client_hash AND limits.operation = expired.operation \
         ) \
         INSERT INTO auth_rate_limits (client_hash, operation, request_count, expires_at) \
         VALUES ($1, $2, 1, clock_timestamp() + interval '1 minute') \
         ON CONFLICT (client_hash, operation) DO UPDATE SET \
           request_count = CASE WHEN auth_rate_limits.expires_at <= clock_timestamp() \
               THEN 1 ELSE LEAST(auth_rate_limits.request_count + 1, $3 + 1) END, \
           expires_at = CASE WHEN auth_rate_limits.expires_at <= clock_timestamp() \
               THEN clock_timestamp() + interval '1 minute' ELSE auth_rate_limits.expires_at END \
         RETURNING request_count <= $3, \
             GREATEST(1, CEIL(EXTRACT(EPOCH FROM (expires_at - clock_timestamp()))))::bigint",
    )
    .bind(hash.as_slice())
    .bind(operation)
    .bind(REQUESTS_PER_MINUTE)
    .fetch_one(&state.database)
    .await;

    match result {
        Ok((true, _)) => next.run(request).await,
        Ok((false, retry_after)) => (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, retry_after.to_string())],
            Json(ErrorResponse {
                error: ErrorDetail {
                    code: "rate_limit_exceeded",
                    message: "Too many requests. Try again later.",
                },
            }),
        )
            .into_response(),
        Err(error) => {
            tracing::error!(error = %error, "authentication rate limit database operation failed");
            unavailable()
        }
    }
}

fn unavailable() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(ErrorResponse {
            error: ErrorDetail {
                code: "service_unavailable",
                message: "This service is temporarily unavailable.",
            },
        }),
    )
        .into_response()
}
