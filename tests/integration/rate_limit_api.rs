use axum::{
    Router,
    body::Body,
    extract::connect_info::ConnectInfo,
    http::{Method, Request, StatusCode, header},
};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::{
        AppConfig, DEFAULT_AUTH_RATE_LIMIT_PER_MINUTE, DEFAULT_STORE_READ_RATE_LIMIT_PER_MINUTE,
        DEFAULT_STORE_WRITE_RATE_LIMIT_PER_MINUTE, IpNetwork, Secret,
    },
};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::{env, net::SocketAddr, str::FromStr};
use tokio::task::JoinSet;
use tower::ServiceExt;
use uuid::Uuid;

/// Configuração do ambiente com os limites por IP fixados nos padrões (ADR-012, ADR-036), para
/// que as contagens destes testes não dependam das variáveis de ambiente (ADR-020).
fn test_config() -> AppConfig {
    let mut config =
        AppConfig::from_env().unwrap_or_else(|error| panic!("invalid config: {error}"));
    config.auth_rate_limit_per_minute = DEFAULT_AUTH_RATE_LIMIT_PER_MINUTE;
    config.store_read_rate_limit_per_minute = DEFAULT_STORE_READ_RATE_LIMIT_PER_MINUTE;
    config.store_write_rate_limit_per_minute = DEFAULT_STORE_WRITE_RATE_LIMIT_PER_MINUTE;
    config
}

async fn setup() -> (PgPool, Router, Router, String) {
    let url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&url)
        .await
        .unwrap_or_else(|error| panic!("test database must be available: {error}"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|error| panic!("migrations must apply: {error}"));
    let config = test_config();
    assert!(
        config.database_url.expose() == url,
        "DATABASE_URL and TEST_DATABASE_URL must point to the same dedicated database"
    );
    let secret = config.rate_limit_secret.expose().to_owned();
    let app_a = build_app(config)
        .await
        .unwrap_or_else(|error| panic!("first instance must start: {error}"));
    let app_b = build_app(test_config())
        .await
        .unwrap_or_else(|error| panic!("second instance must start: {error}"));
    (database, app_a, app_b, secret)
}

fn address() -> SocketAddr {
    SocketAddr::new(
        std::net::Ipv6Addr::from(Uuid::new_v4().as_u128()).into(),
        12345,
    )
}

fn client_hash(secret: &str, address: SocketAddr) -> Vec<u8> {
    Sha256::digest(format!("{secret}:{}", address.ip().to_canonical()).as_bytes()).to_vec()
}

async fn request(app: Router, address: SocketAddr, path: &str) -> axum::response::Response {
    app.oneshot(
        Request::post(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-forwarded-for", Uuid::new_v4().to_string())
            .extension(ConnectInfo(address))
            .body(Body::from("{}"))
            .unwrap_or_else(|error| panic!("request must be valid: {error}")),
    )
    .await
    .unwrap_or_else(|error| panic!("request must complete: {error}"))
}

async fn cleanup(database: &PgPool, hash: &[u8]) {
    sqlx::query("DELETE FROM auth_rate_limits WHERE client_hash = $1")
        .bind(hash)
        .execute(database)
        .await
        .unwrap_or_else(|error| panic!("test rate limit rows must be removed: {error}"));
}

/// Dispara logins concorrentes do mesmo cliente, alternando entre as duas instâncias.
/// Devolve as permitidas, as rejeitadas com `Retry-After` válido e as demais respostas.
async fn concurrent_login_burst(
    app_a: &Router,
    app_b: &Router,
    client: SocketAddr,
    requests: usize,
) -> (usize, usize, Vec<String>) {
    let mut tasks = JoinSet::new();
    for index in 0..requests {
        let app = if index % 2 == 0 { app_a } else { app_b };
        let app = app.clone();
        tasks.spawn(async move { request(app, client, "/api/v1/auth/login").await });
    }
    let mut permitted = 0;
    let mut rejected = 0;
    let mut unexpected = Vec::new();
    while let Some(result) = tasks.join_next().await {
        let response = result.unwrap_or_else(|error| panic!("request task failed: {error}"));
        match response.status() {
            StatusCode::UNPROCESSABLE_ENTITY => permitted += 1,
            StatusCode::TOO_MANY_REQUESTS => {
                let retry_after = response
                    .headers()
                    .get(header::RETRY_AFTER)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.parse::<u64>().ok());
                if matches!(retry_after, Some(1..=60)) {
                    rejected += 1;
                } else {
                    unexpected.push(format!("429 with Retry-After {retry_after:?}"));
                }
            }
            status => unexpected.push(status.to_string()),
        }
    }
    (permitted, rejected, unexpected)
}

// Runtime multi-thread como o do binário (`#[tokio::main]`): no runtime padrão de teste,
// de uma thread só, os handshakes SCRAM das conexões abertas pelos dois pools frios durante
// a rajada são serializados e podem estourar o `acquire_timeout` de 2 s, gerando 503.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn limit_is_shared_concurrent_and_ignores_forwarded_headers() {
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    let (database, app_a, app_b, secret) = setup().await;
    let client = address();
    let hash = client_hash(&secret, client);
    let (permitted, rejected, unexpected) =
        concurrent_login_burst(&app_a, &app_b, client, 40).await;
    let distinct_client = address();
    let distinct_hash = client_hash(&secret, distinct_client);
    let distinct_response = request(app_a.clone(), distinct_client, "/api/v1/auth/login").await;
    let reset_response = request(app_b.clone(), client, "/api/v1/auth/password-reset").await;
    sqlx::query("UPDATE auth_rate_limits SET expires_at = now() - interval '1 second' WHERE client_hash = $1 AND operation = 'login'")
        .bind(&hash)
        .execute(&database)
        .await
        .unwrap_or_else(|error| panic!("test window expiry failed: {error}"));
    let renewed_response = request(app_a, client, "/api/v1/auth/login").await;
    cleanup(&database, &hash).await;
    cleanup(&database, &distinct_hash).await;
    assert!(
        unexpected.is_empty(),
        "unexpected responses: {unexpected:?}"
    );
    assert_eq!((permitted, rejected), (30, 10));
    assert_eq!(distinct_response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(reset_response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(renewed_response.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

/// Instância cujas sessões no PostgreSQL atrasam em 100 ms todo flush durável do WAL
/// (`commit_delay` com `commit_siblings=0`), simulando armazenamento lento. Definir esses
/// parâmetros exige um papel superusuário, como o do Compose e da CI.
async fn slow_flush_app() -> Router {
    let mut config = test_config();
    let url = config.database_url.expose();
    let separator = if url.contains('?') { '&' } else { '?' };
    config.database_url = Secret::from(format!(
        "{url}{separator}options[commit_delay]=100000&options[commit_siblings]=0"
    ));
    build_app(config)
        .await
        .unwrap_or_else(|error| panic!("slow flush instance must start: {error}"))
}

// Se o contador esperasse o flush durável segurando a linha disputada, as 60 requisições
// ficariam em fila por ~6 s e as últimas estourariam o `acquire_timeout` de 2 s do pool (503).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hot_key_burst_does_not_hold_the_counter_row_during_durable_flush() {
    let (database, _, _, secret) = setup().await;
    let app_a = slow_flush_app().await;
    let app_b = slow_flush_app().await;
    let client = address();
    let hash = client_hash(&secret, client);
    let (permitted, rejected, unexpected) =
        concurrent_login_burst(&app_a, &app_b, client, 60).await;
    cleanup(&database, &hash).await;
    assert!(
        unexpected.is_empty(),
        "unexpected responses: {unexpected:?}"
    );
    assert_eq!((permitted, rejected), (30, 30));
}

#[tokio::test]
async fn expired_client_rows_are_removed_without_deleting_live_limits() {
    let (database, app, _, secret) = setup().await;
    let expired = address();
    let live = address();
    let expired_hash = client_hash(&secret, expired);
    let live_hash = client_hash(&secret, live);
    for address in [expired, live] {
        assert_eq!(
            request(app.clone(), address, "/api/v1/auth/login")
                .await
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    sqlx::query("UPDATE auth_rate_limits SET expires_at = now() - interval '2 minutes' WHERE client_hash = $1")
        .bind(&expired_hash)
        .execute(&database)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let response = request(app, live, "/api/v1/auth/login").await;
    let expired_exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM auth_rate_limits WHERE client_hash = $1)")
            .bind(&expired_hash)
            .fetch_one(&database)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    let live_count: i32 =
        sqlx::query_scalar("SELECT request_count FROM auth_rate_limits WHERE client_hash = $1")
            .bind(&live_hash)
            .fetch_one(&database)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    cleanup(&database, &expired_hash).await;
    cleanup(&database, &live_hash).await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert!(!expired_exists, "expired client row must be pruned");
    assert_eq!(live_count, 2);
}

#[tokio::test]
async fn every_public_credential_operation_has_an_independent_limit() {
    let (database, app, _, secret) = setup().await;
    let client = address();
    let hash = client_hash(&secret, client);
    for path in [
        "/api/v1/auth/login",
        "/api/v1/auth/password-reset",
        "/api/v1/auth/password-reset/confirm",
        "/api/v1/identity/invitations/accept",
    ] {
        for _ in 0..30 {
            assert_eq!(
                request(app.clone(), client, path).await.status(),
                StatusCode::UNPROCESSABLE_ENTITY,
                "{path}"
            );
        }

        let response = request(app.clone(), client, path).await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS, "{path}");
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap_or_else(|error| panic!("response must be readable: {error}"));
        let body: serde_json::Value =
            serde_json::from_slice(&body).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(body["error"]["code"], "rate_limit_exceeded");
    }
    let without_connection_info = app
        .oneshot(
            Request::post("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap_or_else(|error| panic!("{error}")),
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    cleanup(&database, &hash).await;
    assert_eq!(
        without_connection_info.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
async fn real_http_connection_uses_the_peer_address() {
    let (database, app, _, secret) = setup().await;
    let bytes = Uuid::new_v4().as_bytes().to_owned();
    let ip = std::net::Ipv4Addr::new(127, bytes[0], bytes[1], bytes[2].max(1));
    let peer = SocketAddr::new(ip.into(), 12345);
    let hash = client_hash(&secret, peer);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|error| panic!("HTTP listener must bind: {error}"));
    let url = format!(
        "http://{}/api/v1/auth/login",
        listener
            .local_addr()
            .unwrap_or_else(|error| panic!("{error}"))
    );
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
    });
    let client = reqwest::Client::builder()
        .local_address(std::net::IpAddr::V4(ip))
        .no_proxy()
        .build()
        .unwrap_or_else(|error| panic!("HTTP client must initialize: {error}"));
    let mut statuses = Vec::new();
    for index in 0..31 {
        let response = client
            .post(&url)
            .header("x-forwarded-for", format!("192.0.2.{}", index + 1))
            .json(&serde_json::json!({}))
            .send()
            .await
            .unwrap_or_else(|error| panic!("HTTP request must complete: {error}"));
        statuses.push(response.status());
    }
    server.abort();
    let _ = server.await;
    cleanup(&database, &hash).await;
    assert!(
        statuses[..30]
            .iter()
            .all(|status| *status == StatusCode::UNPROCESSABLE_ENTITY)
    );
    assert_eq!(statuses[30], StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn password_recovery_still_reports_unavailable_without_a_sender() {
    let (database, _, _, secret) = setup().await;
    let mut config = test_config();
    config.local_smtp = None;
    let app = build_app(config)
        .await
        .unwrap_or_else(|error| panic!("instance must start: {error}"));
    let client = address();
    let hash = client_hash(&secret, client);
    let nobody = format!("nobody-{}@example.test", Uuid::new_v4());
    let response = app
        .oneshot(
            Request::post("/api/v1/auth/password-reset")
                .header(header::CONTENT_TYPE, "application/json")
                .extension(ConnectInfo(client))
                .body(Body::from(
                    serde_json::json!({"email": &nobody}).to_string(),
                ))
                .unwrap_or_else(|error| panic!("{error}")),
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let count: i32 =
        sqlx::query_scalar("SELECT request_count FROM auth_rate_limits WHERE client_hash = $1 AND operation = 'password_reset'")
            .bind(&hash)
            .fetch_one(&database)
            .await
            .unwrap_or_else(|error| panic!("rate limiter must have run: {error}"));
    cleanup(&database, &hash).await;
    cleanup(&database, &account_hash(&secret, &nobody)).await;
    assert_eq!(count, 1);
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

fn account_hash(secret: &str, email: &str) -> Vec<u8> {
    Sha256::digest(format!("{secret}:account:{}", email.trim().to_ascii_lowercase()).as_bytes())
        .to_vec()
}

async fn post(
    app: Router,
    peer: SocketAddr,
    path: &str,
    forwarded_for: Option<&str>,
    body: String,
) -> axum::response::Response {
    let mut builder = Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .extension(ConnectInfo(peer));
    if let Some(forwarded_for) = forwarded_for {
        builder = builder.header("x-forwarded-for", forwarded_for);
    }
    app.oneshot(
        builder
            .body(Body::from(body))
            .unwrap_or_else(|error| panic!("request must be valid: {error}")),
    )
    .await
    .unwrap_or_else(|error| panic!("request must complete: {error}"))
}

async fn error_code(response: axum::response::Response) -> serde_json::Value {
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap_or_else(|error| panic!("response must be readable: {error}"));
    let body: serde_json::Value =
        serde_json::from_slice(&body).unwrap_or_else(|error| panic!("{error}"));
    body["error"]["code"].clone()
}

#[tokio::test]
async fn trusted_proxy_forwards_the_client_address_to_the_limit() {
    let (database, _, _, secret) = setup().await;
    let proxy = address();
    let mut config = test_config();
    config.trusted_proxies = vec![
        IpNetwork::from_str(&proxy.ip().to_string()).unwrap_or_else(|error| panic!("{error}")),
    ];
    let app = build_app(config)
        .await
        .unwrap_or_else(|error| panic!("instance must start: {error}"));
    let client_a = address();
    let client_b = address();
    let forwarded_a = format!("203.0.113.250, {}", client_a.ip());
    let mut statuses = Vec::new();
    for _ in 0..31 {
        let response = post(
            app.clone(),
            proxy,
            "/api/v1/auth/login",
            Some(&forwarded_a),
            "{}".to_owned(),
        )
        .await;
        statuses.push(response.status());
    }
    let other_client = post(
        app,
        proxy,
        "/api/v1/auth/login",
        Some(&client_b.ip().to_string()),
        "{}".to_owned(),
    )
    .await;
    let proxy_rows: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM auth_rate_limits WHERE client_hash = $1)")
            .bind(client_hash(&secret, proxy))
            .fetch_one(&database)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
    for client in [client_a, client_b, proxy] {
        cleanup(&database, &client_hash(&secret, client)).await;
    }
    assert!(
        statuses[..30]
            .iter()
            .all(|status| *status == StatusCode::UNPROCESSABLE_ENTITY)
    );
    assert_eq!(statuses[30], StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(other_client.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert!(!proxy_rows, "the trusted proxy itself must not be limited");
}

#[tokio::test]
async fn login_and_password_reset_are_limited_per_account_across_addresses() {
    let (database, app, _, secret) = setup().await;
    let email = format!("limit-{}@example.test", Uuid::new_v4());
    let other_email = format!("limit-{}@example.test", Uuid::new_v4());
    let mut addresses = Vec::new();
    for (path, body_for, permitted) in [
        (
            "/api/v1/auth/login",
            (|email: &str| serde_json::json!({"email": email, "password": ""}))
                as fn(&str) -> serde_json::Value,
            StatusCode::UNAUTHORIZED,
        ),
        (
            "/api/v1/auth/password-reset",
            |email: &str| serde_json::json!({"email": email}),
            StatusCode::ACCEPTED,
        ),
    ] {
        let mut statuses = Vec::new();
        for index in 0..11 {
            let peer = address();
            addresses.push(peer);
            let variant = if index % 2 == 0 {
                email.to_uppercase()
            } else {
                format!("  {email} ")
            };
            let response = post(
                app.clone(),
                peer,
                path,
                None,
                body_for(&variant).to_string(),
            )
            .await;
            statuses.push(response.status());
            if index == 10 {
                assert_eq!(error_code(response).await, "rate_limit_exceeded", "{path}");
            }
        }
        let peer = address();
        addresses.push(peer);
        let other_account = post(
            app.clone(),
            peer,
            path,
            None,
            body_for(&other_email).to_string(),
        )
        .await;
        assert!(
            statuses[..10].iter().all(|status| *status == permitted),
            "{path}: {statuses:?}"
        );
        assert_eq!(statuses[10], StatusCode::TOO_MANY_REQUESTS, "{path}");
        assert_eq!(other_account.status(), permitted, "{path}");
    }
    for peer in addresses {
        cleanup(&database, &client_hash(&secret, peer)).await;
    }
    cleanup(&database, &account_hash(&secret, &email)).await;
    cleanup(&database, &account_hash(&secret, &other_email)).await;
}

#[tokio::test]
async fn oversized_credential_body_is_rejected_before_the_handler() {
    let (database, app, _, secret) = setup().await;
    let peer = address();
    let body = serde_json::json!({"email": "a@example.test", "password": "x".repeat(17 * 1024)});
    let response = post(app, peer, "/api/v1/auth/login", None, body.to_string()).await;
    cleanup(&database, &client_hash(&secret, peer)).await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(error_code(response).await, "payload_too_large");
}

#[tokio::test]
async fn configured_limit_replaces_the_default_per_address() {
    let (database, _, _, secret) = setup().await;
    let mut config = test_config();
    config.auth_rate_limit_per_minute = 35;
    let app = build_app(config)
        .await
        .unwrap_or_else(|error| panic!("instance must start: {error}"));
    let client = address();
    let hash = client_hash(&secret, client);
    let mut statuses = Vec::new();
    for _ in 0..36 {
        statuses.push(
            request(app.clone(), client, "/api/v1/auth/login")
                .await
                .status(),
        );
    }
    cleanup(&database, &hash).await;
    assert!(
        statuses[..35]
            .iter()
            .all(|status| *status == StatusCode::UNPROCESSABLE_ENTITY),
        "{statuses:?}"
    );
    assert_eq!(statuses[35], StatusCode::TOO_MANY_REQUESTS);
}

// --- Conta do consumidor (ADR-031): a loja não existe de propósito; o limite vem antes. ---

fn consumer_path(slug: &str, operation: &str) -> String {
    format!("/api/v1/public/stores/{slug}/account/{operation}")
}

fn consumer_account_hash(secret: &str, slug: &str, email: &str) -> Vec<u8> {
    Sha256::digest(format!("{secret}:consumer:{slug}:{email}").as_bytes()).to_vec()
}

#[tokio::test]
async fn consumer_credential_routes_are_limited_per_account_within_each_store() {
    let (database, app, _, secret) = setup().await;
    let slug = format!("limit-{}", Uuid::new_v4());
    let other_slug = format!("limit-{}", Uuid::new_v4());
    let email = format!("limit-{}@example.test", Uuid::new_v4());
    let mut addresses = Vec::new();
    for operation in ["register", "login", "password-reset"] {
        let body = |email: &str| {
            serde_json::json!({"name": "Ana", "email": email, "password": "senha-bem-longa-1"})
                .to_string()
        };
        let mut statuses = Vec::new();
        for index in 0..11 {
            let peer = address();
            addresses.push(peer);
            // Maiúsculas, espaços e codificação percentual caem na mesma cota.
            let (slug, email) = if index % 2 == 0 {
                (slug.to_uppercase(), email.to_uppercase())
            } else {
                (slug.replacen('l', "%6C", 1), format!("  {email} "))
            };
            let response = post(
                app.clone(),
                peer,
                &consumer_path(&slug, operation),
                None,
                body(&email),
            )
            .await;
            statuses.push(response.status());
            if index == 10 {
                assert!(response.headers().contains_key(header::RETRY_AFTER));
                assert_eq!(error_code(response).await, "rate_limit_exceeded");
            }
        }
        let peer = address();
        addresses.push(peer);
        let other_store = post(
            app.clone(),
            peer,
            &consumer_path(&other_slug, operation),
            None,
            body(&email),
        )
        .await;
        assert!(
            statuses[..10]
                .iter()
                .all(|status| *status == StatusCode::NOT_FOUND),
            "{operation}: {statuses:?}"
        );
        assert_eq!(statuses[10], StatusCode::TOO_MANY_REQUESTS, "{operation}");
        assert_eq!(other_store.status(), StatusCode::NOT_FOUND, "{operation}");

        let peer = address();
        addresses.push(peer);
        let oversized = post(
            app.clone(),
            peer,
            &consumer_path(&slug, operation),
            None,
            body(&"x".repeat(17 * 1024)),
        )
        .await;
        assert_eq!(oversized.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }
    for peer in addresses {
        cleanup(&database, &client_hash(&secret, peer)).await;
    }
    for slug in [&slug, &other_slug] {
        cleanup(&database, &consumer_account_hash(&secret, slug, &email)).await;
    }
}

#[tokio::test]
async fn every_consumer_credential_operation_has_an_independent_limit_per_address() {
    let (database, app, _, secret) = setup().await;
    let slug = format!("limit-{}", Uuid::new_v4());
    let client = address();
    for (operation, permitted) in [
        ("register", StatusCode::NOT_FOUND),
        ("login", StatusCode::NOT_FOUND),
        ("password-reset", StatusCode::NOT_FOUND),
        ("password-reset/confirm", StatusCode::NOT_FOUND),
    ] {
        let path = consumer_path(&slug, operation);
        for _ in 0..30 {
            assert_eq!(
                request(app.clone(), client, &path).await.status(),
                permitted,
                "{operation}"
            );
        }
        let response = request(app.clone(), client, &path).await;
        assert_eq!(
            response.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "{operation}"
        );
    }
    cleanup(&database, &client_hash(&secret, client)).await;
}

async fn send(
    app: Router,
    address: SocketAddr,
    method: Method,
    path: &str,
) -> axum::response::Response {
    app.oneshot(
        Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .extension(ConnectInfo(address))
            .body(Body::from(r#"{"code":"TESTE"}"#))
            .unwrap_or_else(|error| panic!("request must be valid: {error}")),
    )
    .await
    .unwrap_or_else(|error| panic!("request must complete: {error}"))
}

/// Criar carrinhos e testar códigos de cupom são limitados por endereço (ADR-032); as demais
/// rotas do carrinho não consomem essas cotas, só as gerais da loja (ADR-036).
#[tokio::test]
async fn cart_creation_and_coupon_attempts_are_limited_per_address() {
    let (database, app, _, secret) = setup().await;
    let slug = format!("limit-{}", Uuid::new_v4());
    let client = address();
    let cart = format!("/api/v1/public/stores/{slug}/cart");
    let coupon = format!("{cart}/coupon");
    for (method, path) in [(Method::POST, &cart), (Method::PUT, &coupon)] {
        for _ in 0..30 {
            assert_eq!(
                send(app.clone(), client, method.clone(), path)
                    .await
                    .status(),
                StatusCode::NOT_FOUND,
                "{method} {path}"
            );
        }
        let response = send(app.clone(), client, method.clone(), path).await;
        assert_eq!(
            response.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "{method} {path}"
        );
        assert!(response.headers().contains_key(header::RETRY_AFTER));
        assert_eq!(error_code(response).await, "rate_limit_exceeded");
    }
    for (method, path) in [(Method::GET, &cart), (Method::DELETE, &coupon)] {
        for _ in 0..31 {
            assert_eq!(
                send(app.clone(), client, method.clone(), path)
                    .await
                    .status(),
                StatusCode::NOT_FOUND,
                "{method} {path}"
            );
        }
    }
    cleanup(&database, &client_hash(&secret, client)).await;
}

/// A cotação de frete tem cota própria por endereço, contra a varredura de CEPs (ADR-033).
#[tokio::test]
async fn shipping_quotes_are_limited_per_address_with_their_own_quota() {
    let (database, app, _, secret) = setup().await;
    let slug = format!("limit-{}", Uuid::new_v4());
    let client = address();
    let cart = format!("/api/v1/public/stores/{slug}/cart");
    let quote = format!("{cart}/shipping-quote");
    for _ in 0..30 {
        assert_eq!(
            send(app.clone(), client, Method::POST, &quote)
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
    }
    let response = send(app.clone(), client, Method::POST, &quote).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(response.headers().contains_key(header::RETRY_AFTER));
    assert_eq!(error_code(response).await, "rate_limit_exceeded");
    for (method, path) in [(Method::GET, &cart), (Method::POST, &cart)] {
        assert_eq!(
            send(app.clone(), client, method.clone(), path)
                .await
                .status(),
            StatusCode::NOT_FOUND,
            "{method} {path}"
        );
    }
    cleanup(&database, &client_hash(&secret, client)).await;
}

/// Checkout e o acesso a pedido por token de convidado têm cotas próprias (ADR-034); ler com a
/// sessão da conta não consome a cota do token.
#[tokio::test]
async fn checkout_and_order_token_access_have_their_own_quotas() {
    let (database, app, _, secret) = setup().await;
    let slug = format!("limit-{}", Uuid::new_v4());
    let client = address();
    let store = format!("/api/v1/public/stores/{slug}");
    let checkout = format!("{store}/checkout");
    let detail = format!("{store}/orders/{}", Uuid::new_v4());
    let cancel = format!("{detail}/cancel");
    let with_token = async |method: Method, path: &str| {
        app.clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("x-order-token", "0".repeat(64))
                    .extension(ConnectInfo(client))
                    .body(Body::empty())
                    .unwrap_or_else(|error| panic!("request must be valid: {error}")),
            )
            .await
            .unwrap_or_else(|error| panic!("request must complete: {error}"))
    };
    for _ in 0..30 {
        assert_ne!(
            send(app.clone(), client, Method::POST, &checkout)
                .await
                .status(),
            StatusCode::TOO_MANY_REQUESTS
        );
    }
    let response = send(app.clone(), client, Method::POST, &checkout).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(error_code(response).await, "rate_limit_exceeded");

    // Detalhe e cancelamento por token dividem a mesma cota.
    for attempt in 0..30 {
        let (method, path) = if attempt % 2 == 0 {
            (Method::GET, &detail)
        } else {
            (Method::POST, &cancel)
        };
        assert_eq!(
            with_token(method, path).await.status(),
            StatusCode::NOT_FOUND
        );
    }
    for (method, path) in [(Method::GET, &detail), (Method::POST, &cancel)] {
        let response = with_token(method, path).await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(response.headers().contains_key(header::RETRY_AFTER));
    }
    assert_eq!(
        send(app.clone(), client, Method::GET, &detail)
            .await
            .status(),
        StatusCode::NOT_FOUND,
        "without the order token there is no quota"
    );
    cleanup(&database, &client_hash(&secret, client)).await;
}

// --- Cotas gerais da loja pública (ADR-036) ---

async fn assert_limited(response: axum::response::Response, context: &str) {
    assert_eq!(
        response.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "{context}"
    );
    let retry_after = response
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    assert!(
        matches!(retry_after, Some(1..=60)),
        "{context}: Retry-After {retry_after:?}"
    );
    if response.headers().contains_key(header::CONTENT_TYPE) {
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap_or_else(|error| panic!("response must be readable: {error}"));
        // Uma leitura `HEAD` recusada não traz corpo.
        if !body.is_empty() {
            let body: serde_json::Value =
                serde_json::from_slice(&body).unwrap_or_else(|error| panic!("{error}"));
            assert_eq!(body["error"]["code"], "rate_limit_exceeded", "{context}");
        }
    }
}

#[tokio::test]
async fn general_reads_share_one_quota_across_routes_and_stores() {
    let (database, app, app_b, secret) = setup().await;
    let client = address();
    let other = address();
    let slugs = [
        format!("limit-{}", Uuid::new_v4()),
        format!("limit-{}", Uuid::new_v4()),
    ];
    let paths = [
        "",
        "/products",
        "/cart",
        "/account",
        "/nao-existe",
        "/pages/",
    ];
    for index in 0..DEFAULT_STORE_READ_RATE_LIMIT_PER_MINUTE as usize {
        let slug = &slugs[index % slugs.len()];
        let path = format!("/api/v1/public/stores/{slug}{}", paths[index % paths.len()]);
        let method = if index % 7 == 0 {
            Method::HEAD
        } else {
            Method::GET
        };
        let instance = if index % 2 == 0 { &app } else { &app_b };
        let status = send(instance.clone(), client, method, &path).await.status();
        assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "read {index}");
        assert_ne!(status, StatusCode::SERVICE_UNAVAILABLE, "read {index}");
    }
    let store = format!("/api/v1/public/stores/{}", slugs[0]);
    for method in [Method::GET, Method::HEAD] {
        let response = send(app.clone(), client, method.clone(), &store).await;
        assert_limited(response, method.as_str()).await;
    }
    // Escrita geral, cota própria e outro endereço continuam livres.
    for (address, method, path) in [
        (client, Method::POST, format!("{store}/cart/items")),
        (client, Method::POST, format!("{store}/cart")),
        (other, Method::GET, store.clone()),
    ] {
        assert_eq!(
            send(app.clone(), address, method.clone(), &path)
                .await
                .status(),
            StatusCode::NOT_FOUND,
            "{method} {path}"
        );
    }
    cleanup(&database, &client_hash(&secret, client)).await;
    cleanup(&database, &client_hash(&secret, other)).await;
}

#[tokio::test]
async fn general_writes_share_one_quota_across_routes_and_stores() {
    let (database, app, app_b, secret) = setup().await;
    let client = address();
    let other = address();
    let slugs = [
        format!("limit-{}", Uuid::new_v4()),
        format!("limit-{}", Uuid::new_v4()),
    ];
    let writes = [
        (Method::POST, "/cart/items"),
        (Method::DELETE, "/cart/coupon"),
        (Method::PUT, "/account/profile"),
        (Method::POST, "/account/logout"),
        (Method::POST, "/c%61rt"),
        (Method::POST, "/checkout/"),
    ];
    for index in 0..DEFAULT_STORE_WRITE_RATE_LIMIT_PER_MINUTE as usize {
        let (method, path) = &writes[index % writes.len()];
        let path = format!("/api/v1/public/stores/{}{path}", slugs[index % slugs.len()]);
        let instance = if index % 2 == 0 { &app } else { &app_b };
        let status = send(instance.clone(), client, method.clone(), &path)
            .await
            .status();
        assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "write {index}");
        assert_ne!(status, StatusCode::SERVICE_UNAVAILABLE, "write {index}");
    }
    let store = format!("/api/v1/public/stores/{}", slugs[1]);
    for (method, path) in &writes {
        let response = send(
            app.clone(),
            client,
            method.clone(),
            &format!("{store}{path}"),
        )
        .await;
        assert_limited(response, path).await;
    }
    for (address, method, path) in [
        (client, Method::GET, store.clone()),
        (client, Method::POST, format!("{store}/cart")),
        (other, Method::POST, format!("{store}/cart/items")),
    ] {
        assert_eq!(
            send(app.clone(), address, method.clone(), &path)
                .await
                .status(),
            StatusCode::NOT_FOUND,
            "{method} {path}"
        );
    }
    cleanup(&database, &client_hash(&secret, client)).await;
    cleanup(&database, &client_hash(&secret, other)).await;
}

#[tokio::test]
async fn head_reads_of_a_guest_order_consume_the_order_token_quota() {
    let (database, app, _, secret) = setup().await;
    let client = address();
    let detail = format!(
        "/api/v1/public/stores/limit-{}/orders/{}",
        Uuid::new_v4(),
        Uuid::new_v4()
    );
    let with_token = async |method: Method| {
        app.clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(&detail)
                    .header("x-order-token", "0".repeat(64))
                    .extension(ConnectInfo(client))
                    .body(Body::empty())
                    .unwrap_or_else(|error| panic!("request must be valid: {error}")),
            )
            .await
            .unwrap_or_else(|error| panic!("request must complete: {error}"))
    };
    for _ in 0..30 {
        assert_eq!(
            with_token(Method::HEAD).await.status(),
            StatusCode::NOT_FOUND
        );
    }
    assert_limited(with_token(Method::GET).await, "GET after 30 HEAD").await;
    assert_limited(with_token(Method::HEAD).await, "HEAD after 30 HEAD").await;
    cleanup(&database, &client_hash(&secret, client)).await;
}

/// Loja aberta mínima, direto no banco.
async fn open_store(database: &PgPool) -> (Uuid, Uuid, String) {
    let (tenant, user) = (Uuid::new_v4(), Uuid::new_v4());
    let slug = format!("limit-{tenant}");
    let run = async {
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Loja', $2)")
            .bind(tenant)
            .bind(&slug)
            .execute(database)
            .await?;
        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'x')")
            .bind(user)
            .bind(format!("{user}@example.test"))
            .execute(database)
            .await?;
        sqlx::query(
            "INSERT INTO storefront_settings (tenant_id, is_open, updated_by_user_id) \
             VALUES ($1, TRUE, $2)",
        )
        .bind(tenant)
        .bind(user)
        .execute(database)
        .await?;
        Ok::<_, sqlx::Error>(())
    };
    run.await
        .unwrap_or_else(|error| panic!("store fixture must be created: {error}"));
    (tenant, user, slug)
}

async fn remove_store(database: &PgPool, tenant: Uuid, user: Uuid) {
    for (statement, id) in [
        ("DELETE FROM tenants WHERE id = $1", tenant),
        ("DELETE FROM users WHERE id = $1", user),
    ] {
        sqlx::query(statement)
            .bind(id)
            .execute(database)
            .await
            .unwrap_or_else(|error| panic!("store fixture must be removed: {error}"));
    }
}

#[tokio::test]
async fn a_refused_write_is_not_executed() {
    let (database, app, _, secret) = setup().await;
    let (tenant, user, slug) = open_store(&database).await;
    let client = address();
    let other = address();
    let account = format!("/api/v1/public/stores/{slug}/account");
    let email = format!("limit-{}@example.test", Uuid::new_v4());
    let registered = post(
        app.clone(),
        client,
        &format!("{account}/register"),
        None,
        serde_json::json!({"name": "Ana", "email": &email, "password": "senha-bem-longa-1"})
            .to_string(),
    )
    .await;
    assert_eq!(registered.status(), StatusCode::CREATED);
    let body = axum::body::to_bytes(registered.into_body(), 4096)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let body: serde_json::Value =
        serde_json::from_slice(&body).unwrap_or_else(|error| panic!("{error}"));
    let token = body["session"]["access_token"]
        .as_str()
        .unwrap_or_else(|| panic!("a session is returned"))
        .to_owned();
    for _ in 0..DEFAULT_STORE_WRITE_RATE_LIMIT_PER_MINUTE {
        send(
            app.clone(),
            client,
            Method::POST,
            &format!("/api/v1/public/stores/{slug}/nada"),
        )
        .await;
    }
    let add_address = async |peer: SocketAddr| {
        app.clone()
            .oneshot(
                Request::post(format!("{account}/addresses"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .extension(ConnectInfo(peer))
                    .body(Body::from(
                        serde_json::json!({
                            "label": "Casa", "recipient_name": "Ana", "postal_code": "01310100",
                            "street": "Avenida Exemplo", "number": "1", "district": "Centro",
                            "city": "São Paulo", "state": "SP"
                        })
                        .to_string(),
                    ))
                    .unwrap_or_else(|error| panic!("{error}")),
            )
            .await
            .unwrap_or_else(|error| panic!("{error}"))
    };
    let addresses = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM customers_addresses WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&database)
            .await
            .unwrap_or_else(|error| panic!("{error}"))
    };
    assert_limited(add_address(client).await, "address beyond the quota").await;
    assert_eq!(addresses().await, 0, "the refused write did not run");
    assert_eq!(add_address(other).await.status(), StatusCode::CREATED);
    assert_eq!(addresses().await, 1);
    remove_store(&database, tenant, user).await;
    cleanup(&database, &client_hash(&secret, client)).await;
    cleanup(&database, &client_hash(&secret, other)).await;
}

#[tokio::test]
async fn store_routes_are_refused_without_the_counter_or_the_address() {
    let (database, app, _, secret) = setup().await;
    let (tenant, user, slug) = open_store(&database).await;
    let client = address();
    let store = format!("/api/v1/public/stores/{slug}/store-information");
    let available = send(app.clone(), client, Method::GET, &store)
        .await
        .status();
    let without_address = app
        .oneshot(
            Request::get(&store)
                .body(Body::empty())
                .unwrap_or_else(|error| panic!("{error}")),
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    // Sessões somente leitura: o contador não grava, e a leitura que daria certo não roda.
    let mut config = test_config();
    let url = config.database_url.expose();
    let separator = if url.contains('?') { '&' } else { '?' };
    config.database_url = Secret::from(format!(
        "{url}{separator}options[default_transaction_read_only]=on"
    ));
    let read_only = build_app(config)
        .await
        .unwrap_or_else(|error| panic!("read only instance must start: {error}"));
    let without_counter = send(read_only, client, Method::GET, &store).await;
    remove_store(&database, tenant, user).await;
    cleanup(&database, &client_hash(&secret, client)).await;
    assert_ne!(available, StatusCode::SERVICE_UNAVAILABLE);
    assert_ne!(available, StatusCode::TOO_MANY_REQUESTS);
    for response in [without_address, without_counter] {
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(error_code(response).await, "service_unavailable");
    }
}

#[tokio::test]
async fn a_cross_origin_storefront_may_send_every_documented_header_and_read_retry_after() {
    let origin = "https://loja.example.test";
    let mut config = test_config();
    config.cors_allowed_origins = vec![origin.to_owned()];
    let app = build_app(config)
        .await
        .unwrap_or_else(|error| panic!("instance must start: {error}"));
    let documented = [
        "authorization",
        "content-type",
        "idempotency-key",
        "x-cart-token",
        "x-order-token",
    ];
    let preflight = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::OPTIONS)
                .uri("/api/v1/public/stores/qualquer/checkout")
                .header(header::ORIGIN, origin)
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                .header(
                    header::ACCESS_CONTROL_REQUEST_HEADERS,
                    documented.join(", "),
                )
                .body(Body::empty())
                .unwrap_or_else(|error| panic!("{error}")),
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let listed = |response: &axum::response::Response, name: header::HeaderName| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .split(',')
            .map(|item| item.trim().to_ascii_lowercase())
            .collect::<Vec<_>>()
    };
    let allowed = listed(&preflight, header::ACCESS_CONTROL_ALLOW_HEADERS);
    for name in documented {
        assert!(
            allowed.iter().any(|allowed| allowed == name),
            "{name} is not allowed: {allowed:?}"
        );
    }
    let response = app
        .oneshot(
            Request::get("/api/v1/health/live")
                .header(header::ORIGIN, origin)
                .body(Body::empty())
                .unwrap_or_else(|error| panic!("{error}")),
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let exposed = listed(&response, header::ACCESS_CONTROL_EXPOSE_HEADERS);
    assert!(
        exposed.iter().any(|name| name == "retry-after"),
        "{exposed:?}"
    );
}
