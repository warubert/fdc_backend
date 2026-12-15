//! Pedido de redefinição de senha sem enumeração de contas, via HTTP + PostgreSQL (ADR-015).
//!
//! Requer `TEST_DATABASE_URL` e `DATABASE_URL` apontando para a mesma base dedicada:
//! `cargo test --locked --test password_reset_api`. Usa um SMTP inalcançável de propósito
//! para provar que a falha de entrega não altera a resposta.

use argon2::{Argon2, PasswordHasher};
use axum::{
    body::Body,
    extract::connect_info::ConnectInfo,
    http::{Request, StatusCode, header},
};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::{AppConfig, LocalSmtpConfig},
};
use std::{env, net::SocketAddr, time::Duration};
use tower::ServiceExt;
use uuid::Uuid;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reset_request_answers_alike_and_failed_delivery_removes_the_token() {
    let url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&url)
        .await
        .unwrap_or_else(|error| panic!("test database must be available: {error}"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|error| panic!("migrations must apply: {error}"));
    let user_id = Uuid::new_v4();
    let email = format!("reset-{user_id}@example.test");
    let password_hash = Argon2::default()
        .hash_password(b"reset-test-password-123")
        .unwrap_or_else(|error| panic!("{error}"))
        .to_string();
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
        .bind(user_id)
        .bind(&email)
        .bind(password_hash)
        .execute(&database)
        .await
        .unwrap_or_else(|error| panic!("test user must be inserted: {error}"));

    let mut config = AppConfig::from_env().unwrap_or_else(|error| panic!("{error}"));
    config.local_smtp = Some(LocalSmtpConfig {
        host: "127.0.0.1".to_owned(),
        port: 1,
        from: "fdc-local@example.test".to_owned(),
    });
    let app = build_app(config)
        .await
        .unwrap_or_else(|error| panic!("instance must start: {error}"));

    let mut responses = Vec::new();
    for target in [email.clone(), format!("missing-{user_id}@example.test")] {
        let response = app
            .clone()
            .oneshot(
                Request::post("/api/v1/auth/password-reset")
                    .header(header::CONTENT_TYPE, "application/json")
                    .extension(ConnectInfo(SocketAddr::new(
                        std::net::Ipv6Addr::from(Uuid::new_v4().as_u128()).into(),
                        12345,
                    )))
                    .body(Body::from(serde_json::json!({"email": target}).to_string()))
                    .unwrap_or_else(|error| panic!("{error}")),
            )
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        responses.push((status, body));
    }

    let mut token_removed = false;
    for _ in 0..50 {
        let tokens: i64 =
            sqlx::query_scalar("SELECT count(*) FROM password_reset_tokens WHERE user_id = $1")
                .bind(user_id)
                .fetch_one(&database)
                .await
                .unwrap_or_else(|error| panic!("{error}"));
        if tokens == 0 {
            token_removed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(&database)
        .await
        .unwrap_or_else(|error| panic!("test user must be removed: {error}"));

    assert_eq!(responses[0].0, StatusCode::ACCEPTED);
    assert_eq!(
        responses[0], responses[1],
        "responses must not reveal the account"
    );
    assert!(token_removed, "an undelivered reset token must be removed");
}
