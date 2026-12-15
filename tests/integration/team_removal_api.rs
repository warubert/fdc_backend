//! Remoção de membro por desativação lógica, via HTTP + PostgreSQL (ADR-015).
//!
//! Requer `TEST_DATABASE_URL` e `DATABASE_URL` apontando para a mesma base dedicada:
//! `cargo test --locked --test team_removal_api`.

use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::{env, error::Error};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const PASSWORD: &str = "removal-test-password-123";

struct Fixture {
    tenant_a: Uuid,
    tenant_b: Uuid,
    owner_id: Uuid,
    member_id: Uuid,
    owner_email: String,
    member_email: String,
}

impl Fixture {
    fn new() -> Self {
        let suffix = Uuid::new_v4();
        Self {
            tenant_a: Uuid::new_v4(),
            tenant_b: Uuid::new_v4(),
            owner_id: Uuid::new_v4(),
            member_id: Uuid::new_v4(),
            owner_email: format!("removal-owner-{suffix}@example.test"),
            member_email: format!("removal-member-{suffix}@example.test"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn owner_removes_member_without_deleting_history_and_invitation_reactivates() {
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
        let _ = cleanup_fixture(&database, &fixture).await;
        panic!("removal fixture must be inserted: {error}");
    }
    let result = run_server(&database, &fixture).await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("removal fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("member removal HTTP flow failed: {error}"));
}

#[tokio::test]
async fn database_rejects_removing_an_owner_membership() {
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
        let _ = cleanup_fixture(&database, &fixture).await;
        panic!("removal fixture must be inserted: {error}");
    }
    let result = sqlx::query(
        "UPDATE memberships SET removed_at = now() WHERE user_id = $1 AND tenant_id = $2",
    )
    .bind(fixture.owner_id)
    .bind(fixture.tenant_a)
    .execute(&database)
    .await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("removal fixtures must be removed: {error}"));
    let error = result
        .err()
        .unwrap_or_else(|| panic!("owner removal must be rejected"));
    assert_eq!(
        error
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some("23514"),
        "owner removal must violate a check constraint"
    );
}

async fn run_server(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    let app = build_app(AppConfig::from_env()?).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    });
    let result = run_flow(&url, database, fixture).await;
    server.abort();
    let _ = server.await;
    result
}

async fn run_flow(url: &str, database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    let client = Client::new();
    let owner = login(&client, url, &fixture.owner_email).await?;
    let member = login(&client, url, &fixture.member_email).await?;
    select_tenant(&client, url, &owner, fixture.tenant_a, StatusCode::OK).await?;
    select_tenant(&client, url, &member, fixture.tenant_a, StatusCode::OK).await?;
    expect(
        list_products(&client, url, &member).await?,
        StatusCode::OK,
        "member reads catalog before removal",
    )?;

    // Somente o proprietário remove; proprietário, desconhecidos e outros tenants não.
    let unknown = Uuid::new_v4();
    for (token, target, context) in [
        (&member, fixture.owner_id, "member cannot remove the owner"),
        (&owner, fixture.owner_id, "owner cannot be removed"),
        (&owner, unknown, "unknown user cannot be removed"),
    ] {
        expect(
            remove(&client, url, token, target).await?,
            StatusCode::FORBIDDEN,
            context,
        )?;
    }
    expect(
        remove(&client, url, &owner, fixture.member_id).await?,
        StatusCode::NO_CONTENT,
        "owner removes member",
    )?;
    expect(
        remove(&client, url, &owner, fixture.member_id).await?,
        StatusCode::FORBIDDEN,
        "removed member cannot be removed again",
    )?;

    // A sessão existente perde a loja na hora; a outra loja do usuário continua acessível.
    expect(
        list_products(&client, url, &member).await?,
        StatusCode::FORBIDDEN,
        "removed member loses catalog access immediately",
    )?;
    let identity: Value = client
        .get(format!("{url}/api/v1/identity"))
        .bearer_auth(&member)
        .send()
        .await?
        .json()
        .await?;
    if !identity["active_tenant_id"].is_null() {
        return Err("removed tenant must stop being the active tenant".into());
    }
    let tenants: Vec<&str> = identity["memberships"]
        .as_array()
        .ok_or("memberships missing")?
        .iter()
        .filter_map(|membership| membership["tenant_id"].as_str())
        .collect();
    if tenants != [fixture.tenant_b.to_string()] {
        return Err(format!("removed membership must not be listed: {tenants:?}").into());
    }
    select_tenant(
        &client,
        url,
        &member,
        fixture.tenant_a,
        StatusCode::FORBIDDEN,
    )
    .await?;
    select_tenant(&client, url, &member, fixture.tenant_b, StatusCode::OK).await?;

    let team: Vec<Value> = client
        .get(format!("{url}/api/v1/identity/team"))
        .bearer_auth(&owner)
        .send()
        .await?
        .json()
        .await?;
    if team
        .iter()
        .any(|entry| entry["user_id"] == fixture.member_id.to_string())
    {
        return Err("removed member must not be listed in the team".into());
    }
    let audit: Vec<Value> = client
        .get(format!(
            "{url}/api/v1/admin/audit/events?action=team.member.removed"
        ))
        .bearer_auth(&owner)
        .send()
        .await?
        .json()
        .await?;
    if audit.len() != 1
        || audit[0]["entity_type"] != "membership"
        || audit[0]["entity_id"] != fixture.member_id.to_string()
        || audit[0]["actor_user_id"] != fixture.owner_id.to_string()
    {
        return Err(format!("removal must be audited once: {audit:?}").into());
    }
    let removed: bool = sqlx::query_scalar(
        "SELECT removed_at IS NOT NULL FROM memberships WHERE user_id = $1 AND tenant_id = $2",
    )
    .bind(fixture.member_id)
    .bind(fixture.tenant_a)
    .fetch_one(database)
    .await?;
    if !removed {
        return Err("membership row must be kept and marked as removed".into());
    }

    // Um novo convite aceito reativa a membership com o papel convidado.
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    sqlx::query(
        "INSERT INTO team_invitations \
         (id, tenant_id, email, role_key, token_hash, created_by_user_id, expires_at) \
         VALUES ($1, $2, $3, 'auditor', $4, $5, now() + interval '1 hour')",
    )
    .bind(Uuid::new_v4())
    .bind(fixture.tenant_a)
    .bind(&fixture.member_email)
    .bind(Sha256::digest(token.as_bytes()).to_vec())
    .bind(fixture.owner_id)
    .execute(database)
    .await?;
    let accepted = client
        .post(format!("{url}/api/v1/identity/invitations/accept"))
        .bearer_auth(&member)
        .json(&json!({"token": token}))
        .send()
        .await?;
    expect(
        accepted.status(),
        StatusCode::NO_CONTENT,
        "removed member accepts a new invitation",
    )?;
    select_tenant(&client, url, &member, fixture.tenant_a, StatusCode::OK).await?;
    let role: String = sqlx::query_scalar(
        "SELECT role_key FROM memberships \
         WHERE user_id = $1 AND tenant_id = $2 AND removed_at IS NULL",
    )
    .bind(fixture.member_id)
    .bind(fixture.tenant_a)
    .fetch_one(database)
    .await?;
    if role != "auditor" {
        return Err(format!("reactivated membership must use the invited role: {role}").into());
    }
    Ok(())
}

async fn login(client: &Client, url: &str, email: &str) -> TestResult<String> {
    let response = client
        .post(format!("{url}/api/v1/auth/login"))
        .json(&json!({"email": email, "password": PASSWORD}))
        .send()
        .await?;
    expect(response.status(), StatusCode::OK, "login")?;
    let body: Value = response.json().await?;
    Ok(body["access_token"]
        .as_str()
        .ok_or("access token missing")?
        .to_owned())
}

async fn select_tenant(
    client: &Client,
    url: &str,
    token: &str,
    tenant_id: Uuid,
    expected: StatusCode,
) -> TestResult<()> {
    let response = client
        .put(format!("{url}/api/v1/identity/tenant"))
        .bearer_auth(token)
        .json(&json!({"tenant_id": tenant_id}))
        .send()
        .await?;
    expect(response.status(), expected, "select tenant")
}

async fn list_products(client: &Client, url: &str, token: &str) -> TestResult<StatusCode> {
    Ok(client
        .get(format!("{url}/api/v1/admin/catalog/products?limit=10"))
        .bearer_auth(token)
        .send()
        .await?
        .status())
}

async fn remove(client: &Client, url: &str, token: &str, user_id: Uuid) -> TestResult<StatusCode> {
    Ok(client
        .delete(format!("{url}/api/v1/identity/team/{user_id}"))
        .bearer_auth(token)
        .send()
        .await?
        .status())
}

fn expect(actual: StatusCode, expected: StatusCode, context: &str) -> TestResult<()> {
    if actual == expected {
        Ok(())
    } else {
        Err(format!("{context}: returned {actual}, expected {expected}").into())
    }
}

async fn insert_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query(
        "INSERT INTO tenants (id, name, slug) VALUES ($1, 'Removal A', $2), ($3, 'Removal B', $4)",
    )
    .bind(fixture.tenant_a)
    .bind(format!("removal-a-{}", fixture.tenant_a))
    .bind(fixture.tenant_b)
    .bind(format!("removal-b-{}", fixture.tenant_b))
    .execute(database)
    .await?;
    let password_hash = Argon2::default()
        .hash_password(PASSWORD.as_bytes())?
        .to_string();
    for (user_id, email) in [
        (fixture.owner_id, &fixture.owner_email),
        (fixture.member_id, &fixture.member_email),
    ] {
        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
            .bind(user_id)
            .bind(email)
            .bind(&password_hash)
            .execute(database)
            .await?;
    }
    sqlx::query(
        "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
         VALUES ($1, $2, TRUE, 'owner'), ($3, $2, FALSE, 'catalog_manager'), \
                ($3, $4, FALSE, 'catalog_manager')",
    )
    .bind(fixture.owner_id)
    .bind(fixture.tenant_a)
    .bind(fixture.member_id)
    .bind(fixture.tenant_b)
    .execute(database)
    .await?;
    Ok(())
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    for user_id in [fixture.owner_id, fixture.member_id] {
        sqlx::query("DELETE FROM auth_sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(database)
            .await?;
    }
    sqlx::query("DELETE FROM tenants WHERE id = $1 OR id = $2")
        .bind(fixture.tenant_a)
        .bind(fixture.tenant_b)
        .execute(database)
        .await?;
    for user_id in [fixture.owner_id, fixture.member_id] {
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(user_id)
            .execute(database)
            .await?;
    }
    Ok(())
}
