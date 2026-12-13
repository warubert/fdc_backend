use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{env, error::Error};
use tokio::task::JoinSet;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

struct Fixture {
    tenant_id: Uuid,
    foreign_tenant_id: Uuid,
    user_id: Uuid,
    auditor_id: Uuid,
    email: String,
    auditor_email: String,
    variant_id: Uuid,
    foreign_variant_id: Uuid,
}

impl Fixture {
    fn new() -> Self {
        let suffix = Uuid::new_v4();
        Self {
            tenant_id: Uuid::new_v4(),
            foreign_tenant_id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            auditor_id: Uuid::new_v4(),
            email: format!("inventory-{suffix}@example.test"),
            auditor_email: format!("inventory-auditor-{suffix}@example.test"),
            variant_id: Uuid::new_v4(),
            foreign_variant_id: Uuid::new_v4(),
        }
    }
}

#[derive(Clone, Copy)]
struct MovementInput<'a> {
    idempotency_key: Uuid,
    movement_type: &'a str,
    quantity: i64,
    reason: &'a str,
    note: Option<&'a str>,
}

#[tokio::test]
async fn inventory_api_is_tenant_scoped_auditable_and_concurrency_safe() {
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|_| panic!("test database migrations must apply"));
    let fixture = Fixture::new();
    if let Err(error) = insert_fixture(&database, &fixture).await {
        cleanup_fixture(&database, &fixture)
            .await
            .unwrap_or_else(|cleanup_error| {
                panic!("inventory fixture setup failed: {error}; cleanup failed: {cleanup_error}")
            });
        panic!("inventory fixture must be inserted: {error}");
    }

    let result = run_inventory_server(&fixture).await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("inventory fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("inventory HTTP flow failed: {error}"));
}

async fn run_inventory_server(fixture: &Fixture) -> TestResult<()> {
    let app = build_app(AppConfig::from_env()?).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let application_url = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move { axum::serve(listener, app).await });
    let result = run_http_flow(&application_url, fixture).await;
    server.abort();
    let _ = server.await;
    result
}

async fn insert_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query(
        "INSERT INTO tenants (id, name, slug) VALUES ($1, 'Inventory A', $2), ($3, 'Inventory B', $4)",
    )
    .bind(fixture.tenant_id)
    .bind(format!("inventory-a-{}", fixture.tenant_id))
    .bind(fixture.foreign_tenant_id)
    .bind(format!("inventory-b-{}", fixture.foreign_tenant_id))
    .execute(database)
    .await?;
    let password_hash = Argon2::default()
        .hash_password(b"inventory-test-password-123")?
        .to_string();
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
        .bind(fixture.user_id)
        .bind(&fixture.email)
        .bind(&password_hash)
        .execute(database)
        .await?;
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
        .bind(fixture.auditor_id)
        .bind(&fixture.auditor_email)
        .bind(password_hash)
        .execute(database)
        .await?;
    sqlx::query(
        "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
         VALUES ($1, $2, TRUE, 'owner'), ($3, $2, FALSE, 'auditor')",
    )
    .bind(fixture.user_id)
    .bind(fixture.tenant_id)
    .bind(fixture.auditor_id)
    .execute(database)
    .await?;
    for (tenant_id, variant_id, slug) in [
        (fixture.tenant_id, fixture.variant_id, "inventory-product-a"),
        (
            fixture.foreign_tenant_id,
            fixture.foreign_variant_id,
            "inventory-product-b",
        ),
    ] {
        let product_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO catalog_products (id, tenant_id, name, slug, status) \
             VALUES ($1, $2, 'Inventory product', $3, 'active')",
        )
        .bind(product_id)
        .bind(tenant_id)
        .bind(format!("{slug}-{}", tenant_id))
        .execute(database)
        .await?;
        sqlx::query(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) \
             VALUES ($1, $2, $3, $4, '')",
        )
        .bind(variant_id)
        .bind(tenant_id)
        .bind(product_id)
        .bind(format!("SKU-{tenant_id}"))
        .execute(database)
        .await?;
    }
    Ok(())
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query("DELETE FROM auth_sessions WHERE user_id = $1")
        .bind(fixture.user_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM auth_sessions WHERE user_id = $1")
        .bind(fixture.auditor_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM tenants WHERE id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(fixture.user_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(fixture.auditor_id)
        .execute(database)
        .await?;
    Ok(())
}

async fn run_http_flow(application_url: &str, fixture: &Fixture) -> TestResult<()> {
    let client = Client::new();
    let unauthenticated = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/variants/{}/stock",
            fixture.variant_id
        ))
        .send()
        .await?;
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);
    let login = client
        .post(format!("{application_url}/api/v1/auth/login"))
        .json(&json!({"email": fixture.email, "password": "inventory-test-password-123"}))
        .send()
        .await?;
    assert_eq!(login.status(), StatusCode::OK);
    let login_body: Value = login.json().await?;
    let token = login_body["access_token"]
        .as_str()
        .ok_or("login response did not contain an access token")?;
    let selection = client
        .put(format!("{application_url}/api/v1/identity/tenant"))
        .bearer_auth(token)
        .json(&json!({"tenant_id": fixture.tenant_id}))
        .send()
        .await?;
    assert_eq!(selection.status(), StatusCode::OK);

    let stock_url = format!(
        "{application_url}/api/v1/admin/inventory/variants/{}/stock",
        fixture.variant_id
    );
    let initial_stock = client.get(&stock_url).bearer_auth(token).send().await?;
    assert_eq!(initial_stock.status(), StatusCode::OK);
    let initial_stock: Value = initial_stock.json().await?;
    assert_eq!(initial_stock["quantity"], 0);
    assert_eq!(initial_stock["location_name"], "Principal");

    let movements_url = format!(
        "{application_url}/api/v1/admin/inventory/variants/{}/movements",
        fixture.variant_id
    );
    let missing_other_note = post_movement(
        &client,
        &movements_url,
        token,
        MovementInput {
            idempotency_key: Uuid::new_v4(),
            movement_type: "inbound",
            quantity: 1,
            reason: "other",
            note: None,
        },
    )
    .await?;
    assert_eq!(
        missing_other_note.status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );

    let inbound_key = Uuid::new_v4();
    let inbound = post_movement(
        &client,
        &movements_url,
        token,
        MovementInput {
            idempotency_key: inbound_key,
            movement_type: "inbound",
            quantity: 10,
            reason: "opening_stock",
            note: None,
        },
    )
    .await?;
    assert_eq!(inbound.status(), StatusCode::CREATED);
    let inbound: Value = inbound.json().await?;
    let first_movement_id = inbound["id"].as_str().ok_or("movement id missing")?;
    let replayed_inbound = post_movement(
        &client,
        &movements_url,
        token,
        MovementInput {
            idempotency_key: inbound_key,
            movement_type: "inbound",
            quantity: 10,
            reason: "opening_stock",
            note: None,
        },
    )
    .await?;
    assert_eq!(replayed_inbound.status(), StatusCode::OK);
    let replayed_inbound: Value = replayed_inbound.json().await?;
    assert_eq!(replayed_inbound["id"], first_movement_id);
    let conflicting_replay = post_movement(
        &client,
        &movements_url,
        token,
        MovementInput {
            idempotency_key: inbound_key,
            movement_type: "inbound",
            quantity: 11,
            reason: "opening_stock",
            note: None,
        },
    )
    .await?;
    assert_eq!(conflicting_replay.status(), StatusCode::CONFLICT);

    let outbound = post_movement(
        &client,
        &movements_url,
        token,
        MovementInput {
            idempotency_key: Uuid::new_v4(),
            movement_type: "outbound",
            quantity: 2,
            reason: "internal_use",
            note: None,
        },
    )
    .await?;
    assert_eq!(outbound.status(), StatusCode::CREATED);
    let adjustment = post_movement(
        &client,
        &movements_url,
        token,
        MovementInput {
            idempotency_key: Uuid::new_v4(),
            movement_type: "adjustment",
            quantity: -1,
            reason: "inventory_count",
            note: None,
        },
    )
    .await?;
    assert_eq!(adjustment.status(), StatusCode::CREATED);

    let invalid_negative_stock = post_movement(
        &client,
        &movements_url,
        token,
        MovementInput {
            idempotency_key: Uuid::new_v4(),
            movement_type: "outbound",
            quantity: 100,
            reason: "loss",
            note: None,
        },
    )
    .await?;
    assert_eq!(invalid_negative_stock.status(), StatusCode::CONFLICT);

    let mut concurrent_requests = JoinSet::new();
    for _ in 0..5 {
        let client = client.clone();
        let url = movements_url.clone();
        let token = token.to_owned();
        let idempotency_key = Uuid::new_v4();
        concurrent_requests.spawn(async move {
            post_movement(
                &client,
                &url,
                &token,
                MovementInput {
                    idempotency_key,
                    movement_type: "inbound",
                    quantity: 1,
                    reason: "return",
                    note: None,
                },
            )
            .await
        });
    }
    for _ in 0..15 {
        let client = client.clone();
        let url = movements_url.clone();
        let token = token.to_owned();
        let idempotency_key = Uuid::new_v4();
        concurrent_requests.spawn(async move {
            post_movement(
                &client,
                &url,
                &token,
                MovementInput {
                    idempotency_key,
                    movement_type: "outbound",
                    quantity: 1,
                    reason: "loss",
                    note: None,
                },
            )
            .await
        });
    }

    let mut concurrent_inbound_successes = 0;
    let mut concurrent_outbound_successes = 0;
    while let Some(result) = concurrent_requests.join_next().await {
        let response = result??;
        match response.status() {
            StatusCode::CREATED => {
                let movement: Value = response.json().await?;
                match movement["movement_type"].as_str() {
                    Some("inbound") => concurrent_inbound_successes += 1,
                    Some("outbound") => concurrent_outbound_successes += 1,
                    _ => return Err("unexpected concurrent movement type".into()),
                }
            }
            StatusCode::CONFLICT => {}
            status => return Err(format!("unexpected concurrent movement status: {status}").into()),
        }
    }

    let final_stock = client.get(&stock_url).bearer_auth(token).send().await?;
    assert_eq!(final_stock.status(), StatusCode::OK);
    let final_stock: Value = final_stock.json().await?;
    assert_eq!(concurrent_inbound_successes, 5);
    assert_eq!(
        final_stock["quantity"],
        7 + concurrent_inbound_successes - concurrent_outbound_successes
    );
    assert!(
        final_stock["quantity"]
            .as_i64()
            .is_some_and(|quantity| quantity >= 0)
    );

    let movements = client
        .get(format!("{movements_url}?limit=100"))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(movements.status(), StatusCode::OK);
    let movements: Value = movements.json().await?;
    let movements = movements
        .as_array()
        .ok_or("movement response must be an array")?;
    assert_eq!(
        movements.len(),
        3 + concurrent_inbound_successes + concurrent_outbound_successes
    );
    for pair in movements.windows(2) {
        let newer = &pair[0];
        let older = &pair[1];
        let balance_before_newer = newer["balance_after"]
            .as_i64()
            .ok_or("movement balance must be an integer")?
            - newer["quantity_delta"]
                .as_i64()
                .ok_or("movement delta must be an integer")?;
        assert_eq!(Some(balance_before_newer), older["balance_after"].as_i64());
    }

    let foreign_stock = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/variants/{}/stock",
            fixture.foreign_variant_id
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(foreign_stock.status(), StatusCode::NOT_FOUND);

    let auditor_login = client
        .post(format!("{application_url}/api/v1/auth/login"))
        .json(&json!({
            "email": fixture.auditor_email,
            "password": "inventory-test-password-123"
        }))
        .send()
        .await?;
    assert_eq!(auditor_login.status(), StatusCode::OK);
    let auditor_login: Value = auditor_login.json().await?;
    let auditor_token = auditor_login["access_token"]
        .as_str()
        .ok_or("auditor login response did not contain an access token")?;
    let auditor_selection = client
        .put(format!("{application_url}/api/v1/identity/tenant"))
        .bearer_auth(auditor_token)
        .json(&json!({"tenant_id": fixture.tenant_id}))
        .send()
        .await?;
    assert_eq!(auditor_selection.status(), StatusCode::OK);
    let auditor_stock = client
        .get(&stock_url)
        .bearer_auth(auditor_token)
        .send()
        .await?;
    assert_eq!(auditor_stock.status(), StatusCode::OK);
    let auditor_movement = post_movement(
        &client,
        &movements_url,
        auditor_token,
        MovementInput {
            idempotency_key: Uuid::new_v4(),
            movement_type: "inbound",
            quantity: 1,
            reason: "return",
            note: None,
        },
    )
    .await?;
    assert_eq!(auditor_movement.status(), StatusCode::FORBIDDEN);
    Ok(())
}

async fn post_movement(
    client: &Client,
    url: &str,
    token: &str,
    movement: MovementInput<'_>,
) -> Result<reqwest::Response, reqwest::Error> {
    client
        .post(url)
        .bearer_auth(token)
        .header("Idempotency-Key", movement.idempotency_key.to_string())
        .json(&json!({
            "movement_type": movement.movement_type,
            "quantity": movement.quantity,
            "reason": movement.reason,
            "note": movement.note
        }))
        .send()
        .await
}
