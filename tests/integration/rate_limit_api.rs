use axum::{
    Router,
    body::Body,
    extract::connect_info::ConnectInfo,
    http::{Request, StatusCode, header},
};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::{env, net::SocketAddr};
use tokio::task::JoinSet;
use tower::ServiceExt;
use uuid::Uuid;

async fn setup() -> (PgPool, Router, Router, String) {
    let url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&url)
        .await
        .unwrap_or_else(|error| panic!("test database must be available: {error}"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|error| panic!("migrations must apply: {error}"));
    let config = AppConfig::from_env().unwrap_or_else(|error| panic!("invalid config: {error}"));
    assert!(
        config.database_url.expose() == url,
        "DATABASE_URL and TEST_DATABASE_URL must point to the same dedicated database"
    );
    let secret = config.jwt_secret.expose().to_owned();
    let app_a = build_app(config)
        .await
        .unwrap_or_else(|error| panic!("first instance must start: {error}"));
    let app_b = build_app(AppConfig::from_env().unwrap_or_else(|error| panic!("{error}")))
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

#[tokio::test]
async fn limit_is_shared_concurrent_and_ignores_forwarded_headers() {
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    let (database, app_a, app_b, secret) = setup().await;
    let client = address();
    let hash = client_hash(&secret, client);
    let mut tasks = JoinSet::new();
    for index in 0..40 {
        let app = if index % 2 == 0 { &app_a } else { &app_b };
        let app = app.clone();
        tasks.spawn(async move { request(app, client, "/api/v1/auth/login").await });
    }
    let mut permitted = 0;
    let mut rejected = 0;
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
                assert!(matches!(retry_after, Some(1..=60)));
                rejected += 1;
            }
            status => panic!("unexpected status: {status}"),
        }
    }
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
    assert_eq!((permitted, rejected), (30, 10));
    assert_eq!(distinct_response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(reset_response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(renewed_response.status(), StatusCode::UNPROCESSABLE_ENTITY);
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
    let mut config = AppConfig::from_env().unwrap_or_else(|error| panic!("{error}"));
    config.local_smtp = None;
    let app = build_app(config)
        .await
        .unwrap_or_else(|error| panic!("instance must start: {error}"));
    let client = address();
    let hash = client_hash(&secret, client);
    let response = app
        .oneshot(
            Request::post("/api/v1/auth/password-reset")
                .header(header::CONTENT_TYPE, "application/json")
                .extension(ConnectInfo(client))
                .body(Body::from(r#"{"email":"nobody@example.test"}"#))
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
    assert_eq!(count, 1);
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}
