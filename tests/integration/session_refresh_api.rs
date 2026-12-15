//! Fluxo HTTP + PostgreSQL da sessão renovável por cookie (ADR-014).
//!
//! Requer `TEST_DATABASE_URL` e `DATABASE_URL` apontando para a mesma base dedicada:
//! `cargo test --locked --test session_refresh_api`.

use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
};
use reqwest::{Client, Response, StatusCode, header};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{env, error::Error};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const FRONTEND_ORIGIN: &str = "http://localhost:5173";
const PASSWORD: &str = "refresh-test-password-123";
const COOKIE_NAME: &str = "fdc_admin_refresh";

struct Fixture {
    tenant_id: Uuid,
    user_id: Uuid,
    email: String,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refresh_cookie_renews_rotates_detects_reuse_and_logs_out() {
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|_| panic!("test database migrations must apply"));
    let suffix = Uuid::new_v4();
    let fixture = Fixture {
        tenant_id: Uuid::new_v4(),
        user_id: Uuid::new_v4(),
        email: format!("refresh-{suffix}@example.test"),
    };
    if let Err(error) = insert_fixture(&database, &fixture).await {
        let _ = cleanup_fixture(&database, &fixture).await;
        panic!("session refresh fixture must be inserted: {error}");
    }

    let result = run_server(&database, &fixture).await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("session refresh fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("session refresh HTTP flow failed: {error}"));
}

async fn run_server(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    let mut config = AppConfig::from_env()?;
    config.cors_allowed_origins = vec![FRONTEND_ORIGIN.to_owned()];
    let app = build_app(config).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    });
    let result = match run_flow(&url, fixture).await {
        Ok(()) => run_concurrent_refresh(&url, database, fixture).await,
        Err(error) => Err(error),
    };
    server.abort();
    let _ = server.await;
    result
}

async fn run_flow(url: &str, fixture: &Fixture) -> TestResult<()> {
    let client = Client::new();

    // Preflight com credenciais: a origem configurada pode enviar o cookie.
    let preflight = client
        .request(
            reqwest::Method::OPTIONS,
            format!("{url}/api/v1/auth/refresh"),
        )
        .header(header::ORIGIN, FRONTEND_ORIGIN)
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .send()
        .await?;
    assert_eq!(
        header_value(&preflight, header::ACCESS_CONTROL_ALLOW_CREDENTIALS).as_deref(),
        Some("true")
    );
    assert_eq!(
        header_value(&preflight, header::ACCESS_CONTROL_ALLOW_ORIGIN).as_deref(),
        Some(FRONTEND_ORIGIN)
    );

    // Login: JWT curto no corpo e refresh token apenas no cookie HttpOnly.
    let login = client
        .post(format!("{url}/api/v1/auth/login"))
        .header(header::ORIGIN, FRONTEND_ORIGIN)
        .json(&json!({"email": fixture.email, "password": PASSWORD}))
        .send()
        .await?;
    assert_eq!(login.status(), StatusCode::OK);
    let set_cookie = header_value(&login, header::SET_COOKIE).ok_or("login must set a cookie")?;
    assert_cookie_attributes(&set_cookie)?;
    let first_cookie = cookie_value(&set_cookie).ok_or("login cookie must carry a token")?;
    let login_body: Value = login.json().await?;
    assert!(login_body.get("refresh_token").is_none());
    let first_access = login_body["access_token"]
        .as_str()
        .ok_or("login must return an access token")?
        .to_owned();
    let expires_at = login_body["expires_at"]
        .as_i64()
        .ok_or("expires_at missing")?;
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs(),
    )?;
    assert!(
        expires_at <= now + 15 * 60 + 5,
        "access token must be short-lived"
    );

    let selected = client
        .put(format!("{url}/api/v1/identity/tenant"))
        .bearer_auth(&first_access)
        .json(&json!({"tenant_id": fixture.tenant_id}))
        .send()
        .await?;
    assert_eq!(selected.status(), StatusCode::OK);

    // CSRF: sem Origin ou com Origin não autorizada, o cookie não é aceito.
    let without_origin = refresh(&client, url, None, Some(&first_cookie)).await?;
    assert_eq!(without_origin.status(), StatusCode::FORBIDDEN);
    let foreign_origin = refresh(
        &client,
        url,
        Some("http://evil.example"),
        Some(&first_cookie),
    )
    .await?;
    assert_eq!(foreign_origin.status(), StatusCode::FORBIDDEN);
    let without_cookie = refresh(&client, url, Some(FRONTEND_ORIGIN), None).await?;
    assert_eq!(without_cookie.status(), StatusCode::UNAUTHORIZED);

    // Renovação: novo JWT, cookie rotacionado, mesma sessão (loja ativa preservada).
    let renewed = refresh(&client, url, Some(FRONTEND_ORIGIN), Some(&first_cookie)).await?;
    assert_eq!(renewed.status(), StatusCode::OK);
    assert_eq!(
        header_value(&renewed, header::ACCESS_CONTROL_ALLOW_CREDENTIALS).as_deref(),
        Some("true")
    );
    let renewed_cookie_header =
        header_value(&renewed, header::SET_COOKIE).ok_or("refresh must rotate the cookie")?;
    assert_cookie_attributes(&renewed_cookie_header)?;
    let second_cookie = cookie_value(&renewed_cookie_header).ok_or("rotated cookie missing")?;
    assert_ne!(second_cookie, first_cookie);
    let renewed_body: Value = renewed.json().await?;
    let second_access = renewed_body["access_token"]
        .as_str()
        .ok_or("refresh must return an access token")?
        .to_owned();
    assert_eq!(renewed_body["token_type"], "Bearer");
    let identity = client
        .get(format!("{url}/api/v1/identity"))
        .bearer_auth(&second_access)
        .send()
        .await?;
    assert_eq!(identity.status(), StatusCode::OK);
    let identity_body: Value = identity.json().await?;
    assert_eq!(identity_body["active_tenant_id"], json!(fixture.tenant_id));

    // Reuso do cookie substituído: revoga a sessão e limpa o cookie.
    let reused = refresh(&client, url, Some(FRONTEND_ORIGIN), Some(&first_cookie)).await?;
    assert_eq!(reused.status(), StatusCode::UNAUTHORIZED);
    let cleared = header_value(&reused, header::SET_COOKIE).ok_or("reuse must clear the cookie")?;
    assert!(cleared.contains("Max-Age=0"));
    let after_reuse = client
        .get(format!("{url}/api/v1/identity"))
        .bearer_auth(&second_access)
        .send()
        .await?;
    assert_eq!(after_reuse.status(), StatusCode::UNAUTHORIZED);
    let rotated_after_reuse =
        refresh(&client, url, Some(FRONTEND_ORIGIN), Some(&second_cookie)).await?;
    assert_eq!(rotated_after_reuse.status(), StatusCode::UNAUTHORIZED);

    // Logout só com o cookie (JWT expirado ou perdido): encerra a sessão e limpa o cookie.
    let login = client
        .post(format!("{url}/api/v1/auth/login"))
        .json(&json!({"email": fixture.email, "password": PASSWORD}))
        .send()
        .await?;
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = header_value(&login, header::SET_COOKIE)
        .and_then(|value| cookie_value(&value))
        .ok_or("second login must set a cookie")?;
    let login_body: Value = login.json().await?;
    let access = login_body["access_token"]
        .as_str()
        .ok_or("token missing")?
        .to_owned();
    let logout = client
        .post(format!("{url}/api/v1/auth/logout"))
        .header(header::ORIGIN, FRONTEND_ORIGIN)
        .header(header::COOKIE, format!("{COOKIE_NAME}={cookie}"))
        .send()
        .await?;
    assert_eq!(logout.status(), StatusCode::NO_CONTENT);
    assert!(
        header_value(&logout, header::SET_COOKIE).is_some_and(|value| value.contains("Max-Age=0"))
    );
    let after_logout = client
        .get(format!("{url}/api/v1/identity"))
        .bearer_auth(&access)
        .send()
        .await?;
    assert_eq!(after_logout.status(), StatusCode::UNAUTHORIZED);
    let refresh_after_logout = refresh(&client, url, Some(FRONTEND_ORIGIN), Some(&cookie)).await?;
    assert_eq!(refresh_after_logout.status(), StatusCode::UNAUTHORIZED);

    // Logout com bearer também limpa o cookie.
    let login = client
        .post(format!("{url}/api/v1/auth/login"))
        .json(&json!({"email": fixture.email, "password": PASSWORD}))
        .send()
        .await?;
    let login_body: Value = login.json().await?;
    let access = login_body["access_token"]
        .as_str()
        .ok_or("token missing")?
        .to_owned();
    let logout = client
        .post(format!("{url}/api/v1/auth/logout"))
        .bearer_auth(&access)
        .send()
        .await?;
    assert_eq!(logout.status(), StatusCode::NO_CONTENT);
    assert!(
        header_value(&logout, header::SET_COOKIE).is_some_and(|value| value.contains("Max-Age=0"))
    );

    // Sem bearer nem cookie, logout continua exigindo autenticação.
    let anonymous = client
        .post(format!("{url}/api/v1/auth/logout"))
        .send()
        .await?;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    Ok(())
}

/// Renovações simultâneas do mesmo cookie são serializadas pelo lock: exatamente uma
/// rotaciona, as demais são tratadas como reuso, a sessão termina revogada e nunca há dois
/// tokens vigentes nem erro de unicidade (500).
async fn run_concurrent_refresh(url: &str, database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    const PARALLEL_REFRESHES: usize = 8;
    let client = Client::new();
    let login = client
        .post(format!("{url}/api/v1/auth/login"))
        .json(&json!({"email": fixture.email, "password": PASSWORD}))
        .send()
        .await?;
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = header_value(&login, header::SET_COOKIE)
        .and_then(|value| cookie_value(&value))
        .ok_or("concurrency login must set a cookie")?;

    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..PARALLEL_REFRESHES {
        let client = client.clone();
        let url = url.to_owned();
        let cookie = cookie.clone();
        tasks.spawn(async move {
            let response = refresh(&client, &url, Some(FRONTEND_ORIGIN), Some(&cookie)).await?;
            let status = response.status();
            let access = if status == StatusCode::OK {
                let body: Value = response.json().await?;
                body["access_token"].as_str().map(str::to_owned)
            } else {
                None
            };
            TestResult::Ok((status, access))
        });
    }
    let mut statuses = Vec::new();
    let mut renewed_access = None;
    while let Some(joined) = tasks.join_next().await {
        let (status, access) = joined??;
        statuses.push(status);
        renewed_access = renewed_access.or(access);
    }
    let ok = statuses.iter().filter(|s| **s == StatusCode::OK).count();
    let unauthorized = statuses
        .iter()
        .filter(|s| **s == StatusCode::UNAUTHORIZED)
        .count();
    assert_eq!(
        (ok, unauthorized),
        (1, PARALLEL_REFRESHES - 1),
        "concurrent refreshes must be serialized: {statuses:?}"
    );

    let current_tokens: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM auth_refresh_tokens t \
         JOIN auth_sessions s ON s.id = t.session_id \
         WHERE s.user_id = $1 AND t.used_at IS NULL AND s.revoked_at IS NULL",
    )
    .bind(fixture.user_id)
    .fetch_one(database)
    .await?;
    assert_eq!(
        current_tokens, 0,
        "reuse must leave no usable refresh token"
    );
    let renewed_access = renewed_access.ok_or("the winning refresh must return a token")?;
    let after_race = client
        .get(format!("{url}/api/v1/identity"))
        .bearer_auth(&renewed_access)
        .send()
        .await?;
    assert_eq!(after_race.status(), StatusCode::UNAUTHORIZED);
    Ok(())
}

async fn refresh(
    client: &Client,
    url: &str,
    origin: Option<&str>,
    cookie: Option<&str>,
) -> TestResult<Response> {
    let mut request = client.post(format!("{url}/api/v1/auth/refresh"));
    if let Some(origin) = origin {
        request = request.header(header::ORIGIN, origin);
    }
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, format!("other=1; {COOKIE_NAME}={cookie}"));
    }
    Ok(request.send().await?)
}

fn header_value(response: &Response, name: header::HeaderName) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

fn cookie_value(set_cookie: &str) -> Option<String> {
    set_cookie
        .split(';')
        .next()
        .and_then(|pair| pair.trim().strip_prefix(&format!("{COOKIE_NAME}=")))
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn assert_cookie_attributes(set_cookie: &str) -> TestResult<()> {
    let attributes: Vec<String> = set_cookie
        .split(';')
        .skip(1)
        .map(|attribute| attribute.trim().to_ascii_lowercase())
        .collect();
    for expected in ["httponly", "samesite=strict", "path=/api/v1/auth"] {
        if !attributes.iter().any(|attribute| attribute == expected) {
            return Err(format!("cookie must include {expected}: {set_cookie}").into());
        }
    }
    let max_age = attributes
        .iter()
        .find_map(|attribute| attribute.strip_prefix("max-age="))
        .and_then(|value| value.parse::<i64>().ok())
        .ok_or("cookie must include Max-Age")?;
    if !(30 * 24 * 60 * 60 - 60..=30 * 24 * 60 * 60).contains(&max_age) {
        return Err(format!("cookie Max-Age must follow the session: {max_age}").into());
    }
    if attributes.iter().any(|attribute| attribute == "secure") {
        return Err("local environment must not mark the cookie Secure".into());
    }
    Ok(())
}

async fn insert_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Refresh A', $2)")
        .bind(fixture.tenant_id)
        .bind(format!("refresh-{}", fixture.tenant_id))
        .execute(database)
        .await?;
    let password_hash = Argon2::default()
        .hash_password(PASSWORD.as_bytes())?
        .to_string();
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
        .bind(fixture.user_id)
        .bind(&fixture.email)
        .bind(password_hash)
        .execute(database)
        .await?;
    sqlx::query(
        "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
         VALUES ($1, $2, TRUE, 'owner')",
    )
    .bind(fixture.user_id)
    .bind(fixture.tenant_id)
    .execute(database)
    .await?;
    Ok(())
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query("DELETE FROM auth_sessions WHERE user_id = $1")
        .bind(fixture.user_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(fixture.user_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM tenants WHERE id = $1")
        .bind(fixture.tenant_id)
        .execute(database)
        .await?;
    Ok(())
}
