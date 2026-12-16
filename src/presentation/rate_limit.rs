use crate::{bootstrap::AppState, presentation::client_address::client_ip};
use axum::{
    Json,
    body::Body,
    extract::{ConnectInfo, State},
    http::{Method, Request, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;

/// Limite por e-mail normalizado em login e pedido de redefinição (ADR-015).
const ACCOUNT_REQUESTS_PER_MINUTE: i32 = 10;
/// Corpo máximo lido pelo limitador nas rotas com limite por conta (ADR-015).
const ACCOUNT_BODY_LIMIT_BYTES: usize = 16 * 1024;

#[derive(Serialize)]
struct ErrorResponse {
    error: ErrorDetail,
}

#[derive(Serialize)]
struct ErrorDetail {
    code: &'static str,
    message: &'static str,
}

#[derive(Deserialize)]
struct AccountIdentifier {
    email: String,
}

pub(crate) async fn limit_auth_requests(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let (operation, account_operation) = match (request.method(), request.uri().path()) {
        (&Method::POST, "/api/v1/auth/login") => ("login", Some("login_account")),
        (&Method::POST, "/api/v1/auth/password-reset") => {
            ("password_reset", Some("password_reset_account"))
        }
        (&Method::POST, "/api/v1/auth/password-reset/confirm") => ("password_reset_confirm", None),
        (&Method::POST, "/api/v1/identity/invitations/accept") => ("invitation_accept", None),
        _ => return next.run(request).await,
    };
    let Some(ConnectInfo(address)) = request.extensions().get::<ConnectInfo<SocketAddr>>() else {
        tracing::error!("client connection information unavailable for authentication rate limit");
        return unavailable();
    };
    let ip = client_ip(address.ip(), request.headers(), &state.trusted_proxies);
    let client_hash = Sha256::digest(format!("{}:{ip}", state.rate_limit_secret).as_bytes());
    if let Some(rejection) = consume(
        &state,
        &client_hash,
        operation,
        state.auth_rate_limit_per_minute,
    )
    .await
    {
        return rejection;
    }
    let Some(account_operation) = account_operation else {
        return next.run(request).await;
    };

    let (parts, body) = request.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, ACCOUNT_BODY_LIMIT_BYTES).await else {
        return error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "The request body is too large.",
        );
    };
    if let Ok(Json(identifier)) = Json::<AccountIdentifier>::from_bytes(&bytes) {
        let email = identifier.email.trim().to_ascii_lowercase();
        let account_hash =
            Sha256::digest(format!("{}:account:{email}", state.rate_limit_secret).as_bytes());
        if let Some(rejection) = consume(
            &state,
            &account_hash,
            account_operation,
            ACCOUNT_REQUESTS_PER_MINUTE,
        )
        .await
        {
            return rejection;
        }
    }
    next.run(Request::from_parts(parts, Body::from(bytes)))
        .await
}

/// Conta uma requisição na janela da chave; devolve a resposta de rejeição quando excede o
/// limite ou o banco está indisponível.
///
/// O contador é estado transitório: só na transação implícita desta instrução o commit não
/// espera o flush durável do WAL (`set_config('synchronous_commit', 'off', true)`), para que a
/// linha disputada por uma rajada da mesma chave não fique bloqueada durante o fsync de cada
/// incremento. Após uma queda do PostgreSQL, as contagens dos últimos instantes podem se
/// perder (ADR-015).
async fn consume(state: &AppState, key: &[u8], operation: &str, limit: i32) -> Option<Response> {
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
         SELECT $1, $2, 1, clock_timestamp() + interval '1 minute' \
         FROM (SELECT set_config('synchronous_commit', 'off', true)) AS async_commit \
         ON CONFLICT (client_hash, operation) DO UPDATE SET \
           request_count = CASE WHEN auth_rate_limits.expires_at <= clock_timestamp() \
               THEN 1 ELSE LEAST(auth_rate_limits.request_count + 1, $3 + 1) END, \
           expires_at = CASE WHEN auth_rate_limits.expires_at <= clock_timestamp() \
               THEN clock_timestamp() + interval '1 minute' ELSE auth_rate_limits.expires_at END \
         RETURNING request_count <= $3, \
             GREATEST(1, CEIL(EXTRACT(EPOCH FROM (expires_at - clock_timestamp()))))::bigint",
    )
    .bind(key)
    .bind(operation)
    .bind(limit)
    .fetch_one(&state.database)
    .await;

    match result {
        Ok((true, _)) => None,
        Ok((false, retry_after)) => Some(
            (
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
        ),
        Err(error) => {
            tracing::error!(error = %error, "authentication rate limit database operation failed");
            Some(unavailable())
        }
    }
}

fn error_response(status: StatusCode, code: &'static str, message: &'static str) -> Response {
    (
        status,
        Json(ErrorResponse {
            error: ErrorDetail { code, message },
        }),
    )
        .into_response()
}

fn unavailable() -> Response {
    error_response(
        StatusCode::SERVICE_UNAVAILABLE,
        "service_unavailable",
        "This service is temporarily unavailable.",
    )
}
