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
    let has_order_token = request
        .headers()
        .contains_key(crate::presentation::checkout::ORDER_TOKEN_HEADER);
    let Some(quota) = classify(request.method(), request.uri().path(), has_order_token) else {
        return next.run(request).await;
    };
    let Some(ConnectInfo(address)) = request.extensions().get::<ConnectInfo<SocketAddr>>() else {
        tracing::error!("client connection information unavailable for rate limit");
        return unavailable();
    };
    let ip = client_ip(address.ip(), request.headers(), &state.trusted_proxies);
    let client_hash = Sha256::digest(format!("{}:{ip}", state.rate_limit_secret).as_bytes());
    let limit = match quota.limit {
        Limit::Credential => state.auth_rate_limit_per_minute,
        Limit::StoreRead => state.store_read_rate_limit_per_minute,
        Limit::StoreWrite => state.store_write_rate_limit_per_minute,
    };
    if let Some(rejection) = consume(&state, &client_hash, quota.operation, limit).await {
        return rejection;
    }
    let Some(account) = quota.account else {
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
        // A conta do consumidor é por loja, então a cota por e-mail também é.
        let scope = account.store_slug.as_ref().map_or_else(
            || "account".to_owned(),
            |store_slug| format!("consumer:{store_slug}"),
        );
        let account_hash =
            Sha256::digest(format!("{}:{scope}:{email}", state.rate_limit_secret).as_bytes());
        if let Some(rejection) = consume(
            &state,
            &account_hash,
            account.operation,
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

/// Cota de uma requisição (ADR-012, ADR-036).
struct Quota {
    operation: &'static str,
    limit: Limit,
    /// Segunda cota, por e-mail normalizado, nas rotas de credencial com conta.
    account: Option<AccountQuota>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Limit {
    /// Cotas próprias de credencial, carrinho, checkout e pedido de convidado.
    Credential,
    StoreRead,
    StoreWrite,
}

struct AccountQuota {
    operation: &'static str,
    /// Só nas contas de consumidor, que são por loja; normalizado como no resolvedor.
    store_slug: Option<String>,
}

const STORE_PREFIX: &str = "/api/v1/public/stores/";

/// Cota própria quando a rota tem uma; senão, todo caminho sob o prefixo da loja, existente ou
/// não, consome a cota geral de leitura ou de escrita. `HEAD` conta como `GET`, que é o que o
/// roteador executa.
fn classify(method: &Method, path: &str, has_order_token: bool) -> Option<Quota> {
    let method = if *method == Method::HEAD {
        &Method::GET
    } else {
        method
    };
    let admin = match (method, path) {
        (&Method::POST, "/api/v1/auth/login") => Some(("login", Some("login_account"))),
        (&Method::POST, "/api/v1/auth/password-reset") => {
            Some(("password_reset", Some("password_reset_account")))
        }
        (&Method::POST, "/api/v1/auth/password-reset/confirm") => {
            Some(("password_reset_confirm", None))
        }
        (&Method::POST, "/api/v1/identity/invitations/accept") => Some(("invitation_accept", None)),
        _ => None,
    };
    if let Some((operation, account_operation)) = admin {
        return Some(Quota {
            operation,
            limit: Limit::Credential,
            account: account_operation.map(|operation| AccountQuota {
                operation,
                store_slug: None,
            }),
        });
    }
    if let Some(quota) = consumer_route(method, path) {
        return Some(quota);
    }
    let own = cart_operation(method, path).or_else(|| {
        has_order_token
            .then(|| order_access(method, path))
            .flatten()
    });
    if let Some(operation) = own {
        return Some(Quota {
            operation,
            limit: Limit::Credential,
            account: None,
        });
    }
    path.starts_with(STORE_PREFIX).then(|| {
        let (operation, limit) = if *method == Method::GET {
            ("store_read", Limit::StoreRead)
        } else {
            ("store_write", Limit::StoreWrite)
        };
        Quota {
            operation,
            limit,
            account: None,
        }
    })
}

/// Rota de credencial do consumidor (ADR-031), reconhecida por segmentos.
fn consumer_route(method: &Method, path: &str) -> Option<Quota> {
    if *method != Method::POST {
        return None;
    }
    let rest = path.strip_prefix(STORE_PREFIX)?;
    let (slug, action) = rest.split_once("/account/")?;
    if slug.contains('/') {
        return None;
    }
    let (operation, account_operation) = match action {
        "register" => ("consumer_register", Some("consumer_register_account")),
        "login" => ("consumer_login", Some("consumer_login_account")),
        "password-reset" => (
            "consumer_password_reset",
            Some("consumer_password_reset_account"),
        ),
        "password-reset/confirm" => ("consumer_password_reset_confirm", None),
        _ => return None,
    };
    let store_slug = percent_decode(slug).trim().to_ascii_lowercase();
    Some(Quota {
        operation,
        limit: Limit::Credential,
        account: account_operation.map(|operation| AccountQuota {
            operation,
            store_slug: Some(store_slug),
        }),
    })
}

/// Rotas do carrinho que um anônimo repetiria para criar carrinhos, testar códigos de cupom
/// (ADR-032) ou varrer CEPs (ADR-033); a cota é por endereço, como nas de credencial.
fn cart_operation(method: &Method, path: &str) -> Option<&'static str> {
    let rest = path.strip_prefix(STORE_PREFIX)?;
    let (slug, action) = rest.split_once('/')?;
    if slug.is_empty() {
        return None;
    }
    match (method, action) {
        (&Method::POST, "cart") => Some("cart_create"),
        (&Method::PUT, "cart/coupon") => Some("cart_coupon"),
        (&Method::POST, "cart/shipping-quote") => Some("shipping_quote"),
        (&Method::POST, "checkout") => Some("checkout"),
        _ => None,
    }
}

/// Detalhe e cancelamento com o token de convidado, contra a adivinhação (ADR-034).
fn order_access(method: &Method, path: &str) -> Option<&'static str> {
    let rest = path.strip_prefix(STORE_PREFIX)?;
    let (slug, action) = rest.split_once('/')?;
    let order = action.strip_prefix("orders/")?;
    let id = match *method {
        Method::GET => Some(order),
        Method::POST => order.strip_suffix("/cancel"),
        _ => None,
    }?;
    (!slug.is_empty() && !id.is_empty() && !id.contains('/')).then_some("order_access")
}

/// Decodifica `%XX` como o extrator de caminho, para que grafias diferentes do mesmo slug não
/// ganhem cotas separadas.
fn percent_decode(value: &str) -> String {
    let hex = |byte: Option<&u8>| byte.and_then(|byte| char::from(*byte).to_digit(16));
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        let escaped = (byte == b'%')
            .then(|| Some(hex(bytes.get(index + 1))? * 16 + hex(bytes.get(index + 2))?))
            .flatten()
            .and_then(|value| u8::try_from(value).ok());
        match escaped {
            Some(value) => {
                decoded.push(value);
                index += 3;
            }
            None => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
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
            tracing::error!(error = %error, "rate limit database operation failed");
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

#[cfg(test)]
#[path = "../../tests/unit/presentation/rate_limit.rs"]
mod tests;
