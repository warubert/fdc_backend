//! Teto de `offset` em todas as listagens administrativas, via HTTP + PostgreSQL (ADR-015).
//!
//! Requer `TEST_DATABASE_URL` e `DATABASE_URL` apontando para a mesma base dedicada:
//! `cargo test --locked --test pagination_api`.

use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use std::env;
use uuid::Uuid;

const PASSWORD: &str = "pagination-test-password-123";

fn paginated_paths() -> Vec<String> {
    let id = Uuid::new_v4();
    vec![
        "/api/v1/admin/catalog/products".to_owned(),
        format!("/api/v1/admin/catalog/products/{id}/variants"),
        "/api/v1/admin/catalog/categories".to_owned(),
        "/api/v1/admin/customers".to_owned(),
        "/api/v1/admin/audit/events".to_owned(),
        "/api/v1/admin/inventory/low-stock/variants".to_owned(),
        "/api/v1/admin/inventory/low-stock/materials".to_owned(),
        format!("/api/v1/admin/inventory/variants/{id}/movements"),
        format!("/api/v1/admin/inventory/materials/{id}/movements"),
        "/api/v1/admin/materials/categories".to_owned(),
        "/api/v1/admin/materials".to_owned(),
        "/api/v1/admin/notifications".to_owned(),
        "/api/v1/admin/procurement/suppliers".to_owned(),
        "/api/v1/admin/procurement/orders".to_owned(),
        "/api/v1/admin/procurement/orders/pending".to_owned(),
        format!("/api/v1/admin/procurement/orders/{id}/receipts"),
        "/api/v1/admin/coupons".to_owned(),
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_listing_rejects_offsets_above_the_ceiling() {
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|_| panic!("test database migrations must apply"));
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let email = format!("pagination-{user_id}@example.test");
    let password_hash = Argon2::default()
        .hash_password(PASSWORD.as_bytes())
        .unwrap_or_else(|error| panic!("{error}"))
        .to_string();
    let inserted = async {
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Pagination', $2)")
            .bind(tenant_id)
            .bind(format!("pagination-{tenant_id}"))
            .execute(&database)
            .await?;
        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
            .bind(user_id)
            .bind(&email)
            .bind(&password_hash)
            .execute(&database)
            .await?;
        sqlx::query(
            "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
             VALUES ($1, $2, TRUE, 'owner')",
        )
        .bind(user_id)
        .bind(tenant_id)
        .execute(&database)
        .await
    }
    .await;

    let result = match inserted {
        Ok(_) => run(&email, tenant_id).await,
        Err(error) => Err(format!("fixture must be inserted: {error}")),
    };
    for query in [
        "DELETE FROM auth_sessions WHERE user_id = $1",
        "DELETE FROM tenants WHERE id = $2",
        "DELETE FROM users WHERE id = $1",
    ] {
        sqlx::query(query)
            .bind(user_id)
            .bind(tenant_id)
            .execute(&database)
            .await
            .unwrap_or_else(|error| panic!("fixture cleanup failed: {error}"));
    }
    database.close().await;
    result.unwrap_or_else(|error| panic!("{error}"));
}

async fn run(email: &str, tenant_id: Uuid) -> Result<(), String> {
    let config = AppConfig::from_env().map_err(|error| error.to_string())?;
    let app = build_app(config).await.map_err(|error| error.to_string())?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|error| error.to_string())?;
    let url = format!(
        "http://{}",
        listener.local_addr().map_err(|error| error.to_string())?
    );
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    });
    let result = check(&url, email, tenant_id).await;
    server.abort();
    let _ = server.await;
    result
}

async fn check(url: &str, email: &str, tenant_id: Uuid) -> Result<(), String> {
    let client = Client::new();
    let login: Value = client
        .post(format!("{url}/api/v1/auth/login"))
        .json(&json!({"email": email, "password": PASSWORD}))
        .send()
        .await
        .map_err(|error| error.to_string())?
        .json()
        .await
        .map_err(|error| error.to_string())?;
    let token = login["access_token"]
        .as_str()
        .ok_or("login must return an access token")?;
    let selected = client
        .put(format!("{url}/api/v1/identity/tenant"))
        .bearer_auth(token)
        .json(&json!({"tenant_id": tenant_id}))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if selected.status() != StatusCode::OK {
        return Err(format!("tenant selection returned {}", selected.status()));
    }
    let mut failures = Vec::new();
    for path in paginated_paths() {
        for (offset, must_reject) in [(10_001_u32, true), (10_000, false)] {
            let status = client
                .get(format!("{url}{path}?limit=10&offset={offset}"))
                .bearer_auth(token)
                .send()
                .await
                .map_err(|error| error.to_string())?
                .status();
            let rejected = status == StatusCode::UNPROCESSABLE_ENTITY;
            if rejected != must_reject {
                failures.push(format!("{path} offset={offset} returned {status}"));
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}
