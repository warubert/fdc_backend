//! Conta, sessão, perfil, endereços e recuperação do consumidor via HTTP + PostgreSQL
//! (ADR-031).
//!
//! Requer `TEST_DATABASE_URL` e `DATABASE_URL` apontando para a mesma base dedicada:
//! `cargo test --locked --test consumer_account_api`. O teste do MailCatcher é `--ignored`.

use argon2::{Argon2, PasswordHasher};
use async_trait::async_trait;
use axum::Router;
use fdc_backend::{
    bootstrap::{build_app, build_app_with_consumer_notifier, connect_database, run_migrations},
    config::AppConfig,
    consumers::recovery::{ConsumerAccountNotifier, NotificationError},
    customers::{CustomerId, infrastructure::set_height_on_connection},
    identity::TenantId,
};
use reqwest::{Client, Method, StatusCode, header};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::{
    env,
    error::Error,
    io,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::task::JoinSet;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const OWNER_PASSWORD: &str = "consumer-test-password-123";
const PASSWORD: &str = "senha-do-consumidor-123";
const A: usize = 0;
const B: usize = 1;
const CLOSED: usize = 2;

struct Fixture {
    tenants: [Uuid; 3],
    owners: [Uuid; 3],
}

impl Fixture {
    fn new() -> Self {
        Self {
            tenants: [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()],
            owners: [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()],
        }
    }

    fn slug(&self, store: usize) -> String {
        format!("consumer-{}", self.tenants[store])
    }

    fn owner_email(&self, store: usize) -> String {
        format!("consumer-owner-{}@example.test", self.owners[store])
    }

    fn email(&self, name: &str) -> String {
        format!("{name}-{}@example.test", self.tenants[A].simple())
    }
}

struct Reply {
    status: StatusCode,
    cache_control: String,
    text: String,
    body: Value,
}

struct Api {
    base: String,
    client: Client,
    database: PgPool,
    fixture: Arc<Fixture>,
    admin_tokens: Vec<String>,
}

impl Api {
    async fn send(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> TestResult<Reply> {
        let mut request = self.client.request(method, format!("{}{path}", self.base));
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await?;
        let status = response.status();
        let cache_control = response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let text = response.text().await?;
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        Ok(Reply {
            status,
            cache_control,
            text,
            body,
        })
    }

    /// Rota de conta da loja; toda resposta é `no-store` e sem identificadores internos.
    async fn account(
        &self,
        store: usize,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> TestResult<Reply> {
        let path = format!(
            "/api/v1/public/stores/{}/account{path}",
            self.fixture.slug(store)
        );
        let reply = self.send(method, &path, token, body).await?;
        ensure(
            reply.cache_control == "no-store",
            format!("{path}: cache-control {}", reply.cache_control),
        )?;
        for field in ["password_hash", "customer_id", "tenant_id", "token_hash"] {
            ensure(
                !reply.text.contains(field),
                format!("{path} exposed {field}: {}", reply.text),
            )?;
        }
        Ok(reply)
    }

    async fn register(&self, store: usize, name: &str, email: &str) -> TestResult<Reply> {
        self.account(
            store,
            Method::POST,
            "/register",
            None,
            Some(json!({"name": name, "email": email, "password": PASSWORD})),
        )
        .await
    }

    /// Registra e devolve o token da sessão.
    async fn session(&self, store: usize, email: &str) -> TestResult<String> {
        let reply = self.register(store, "Ana Souza", email).await?;
        expect(&reply, StatusCode::CREATED, "register")?;
        text(&reply.body["session"]["access_token"])
    }

    async fn login(&self, store: usize, email: &str, password: &str) -> TestResult<Reply> {
        self.account(
            store,
            Method::POST,
            "/login",
            None,
            Some(json!({"email": email, "password": password})),
        )
        .await
    }

    async fn me(&self, store: usize, token: &str) -> TestResult<Reply> {
        self.account(store, Method::GET, "", Some(token), None)
            .await
    }

    async fn admin(&self, method: Method, path: &str, body: Option<Value>) -> TestResult<Reply> {
        self.send(method, path, Some(&self.admin_tokens[A]), body)
            .await
    }

    /// Clientes do CRM da loja A, pela API administrativa.
    async fn customers(&self) -> TestResult<Vec<Value>> {
        let reply = self
            .admin(Method::GET, "/api/v1/admin/customers?limit=100", None)
            .await?;
        expect(&reply, StatusCode::OK, "list customers")?;
        Ok(reply.body.as_array().cloned().ok_or("expected a list")?)
    }

    async fn customer(&self, id: &str) -> TestResult<Value> {
        let reply = self
            .admin(Method::GET, &format!("/api/v1/admin/customers/{id}"), None)
            .await?;
        expect(&reply, StatusCode::OK, "get customer")?;
        Ok(reply.body)
    }

    async fn customer_of(&self, email: &str) -> TestResult<Value> {
        let reply = self
            .admin(
                Method::GET,
                &format!(
                    "/api/v1/admin/customers?query={}",
                    email.replace('@', "%40")
                ),
                None,
            )
            .await?;
        expect(&reply, StatusCode::OK, "search customer")?;
        let id = text(&reply.body[0]["id"])?;
        self.customer(&id).await
    }

    async fn set_open(&self, store: usize, is_open: bool) -> TestResult<()> {
        let reply = self
            .send(
                Method::PUT,
                "/api/v1/admin/storefront/settings",
                Some(&self.admin_tokens[store]),
                Some(json!({"is_open": is_open, "timezone": "America/Sao_Paulo"})),
            )
            .await?;
        expect(&reply, StatusCode::OK, "storefront settings")
    }
}

fn ensure(condition: bool, message: impl Into<String>) -> TestResult<()> {
    if condition {
        Ok(())
    } else {
        Err(message.into().into())
    }
}

fn expect(reply: &Reply, status: StatusCode, operation: &str) -> TestResult<()> {
    ensure(
        reply.status == status,
        format!(
            "{operation}: expected {status}, got {} {}",
            reply.status, reply.text
        ),
    )
}

fn code(reply: &Reply) -> &str {
    reply.body["error"]["code"].as_str().unwrap_or_default()
}

fn text(value: &Value) -> TestResult<String> {
    Ok(value
        .as_str()
        .ok_or_else(|| format!("expected a string, got {value}"))?
        .to_owned())
}

async fn database() -> PgPool {
    let url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|error| panic!("test database migrations must apply: {error}"));
    database
}

async fn with_api<F>(flow: F)
where
    F: AsyncFnOnce(&Api) -> TestResult<()>,
{
    with_configured_api(|_| {}, flow).await;
}

/// Como [`with_api`], com o entregador de e-mail do consumidor escolhido pelo teste.
async fn with_notifier<F>(notifier: Option<Arc<dyn ConsumerAccountNotifier>>, flow: F)
where
    F: AsyncFnOnce(&Api) -> TestResult<()>,
{
    with_application(
        async |config| Ok(build_app_with_consumer_notifier(config, notifier).await?),
        flow,
    )
    .await;
}

async fn with_configured_api<C, F>(configure: C, flow: F)
where
    C: FnOnce(&mut AppConfig),
    F: AsyncFnOnce(&Api) -> TestResult<()>,
{
    with_application(
        async |mut config| {
            configure(&mut config);
            Ok(build_app(config).await?)
        },
        flow,
    )
    .await;
}

async fn with_application<B, F>(build: B, flow: F)
where
    B: AsyncFnOnce(AppConfig) -> TestResult<Router>,
    F: AsyncFnOnce(&Api) -> TestResult<()>,
{
    let database = database().await;
    let fixture = Arc::new(Fixture::new());
    let result: TestResult<()> = async {
        insert_fixture(&database, &fixture).await?;
        let mut config = AppConfig::from_env()?;
        // Todas as requisições saem de 127.0.0.1; o limite por IP é coberto em rate_limit_api.
        config.auth_rate_limit_per_minute = 100_000;
        config.store_read_rate_limit_per_minute = 100_000;
        config.store_write_rate_limit_per_minute = 100_000;
        let app = build(config).await?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
        });
        let mut api = Api {
            base,
            client: Client::new(),
            database: database.clone(),
            fixture: fixture.clone(),
            admin_tokens: Vec::new(),
        };
        let result = async {
            for store in [A, B, CLOSED] {
                let token = admin_login(&api, store).await?;
                api.admin_tokens.push(token);
            }
            api.set_open(A, true).await?;
            api.set_open(B, true).await?;
            api.set_open(CLOSED, false).await?;
            flow(&api).await
        }
        .await;
        server.abort();
        let _ = server.await;
        result
    }
    .await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("consumer fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("consumer flow failed: {error}"));
}

async fn insert_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    let password_hash = Argon2::default()
        .hash_password(OWNER_PASSWORD.as_bytes())?
        .to_string();
    for store in [A, B, CLOSED] {
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Loja', $2)")
            .bind(fixture.tenants[store])
            .bind(fixture.slug(store))
            .execute(database)
            .await?;
        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
            .bind(fixture.owners[store])
            .bind(fixture.owner_email(store))
            .bind(&password_hash)
            .execute(database)
            .await?;
        sqlx::query(
            "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
             VALUES ($1, $2, TRUE, 'owner')",
        )
        .bind(fixture.owners[store])
        .bind(fixture.tenants[store])
        .execute(database)
        .await?;
    }
    Ok(())
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query("DELETE FROM auth_sessions WHERE user_id = ANY($1)")
        .bind(fixture.owners.as_slice())
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM tenants WHERE id = ANY($1)")
        .bind(fixture.tenants.as_slice())
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = ANY($1)")
        .bind(fixture.owners.as_slice())
        .execute(database)
        .await?;
    Ok(())
}

async fn admin_login(api: &Api, store: usize) -> TestResult<String> {
    let reply = api
        .send(
            Method::POST,
            "/api/v1/auth/login",
            None,
            Some(json!({"email": api.fixture.owner_email(store), "password": OWNER_PASSWORD})),
        )
        .await?;
    expect(&reply, StatusCode::OK, "admin login")?;
    let token = text(&reply.body["access_token"])?;
    let selected = api
        .send(
            Method::PUT,
            "/api/v1/identity/tenant",
            Some(&token),
            Some(json!({"tenant_id": api.fixture.tenants[store]})),
        )
        .await?;
    expect(&selected, StatusCode::OK, "select tenant")?;
    Ok(token)
}

#[tokio::test]
async fn registration_creates_the_account_the_crm_customer_and_a_session() {
    with_api(async |api| {
        let email = api.fixture.email("ana");
        let reply = api
            .register(A, " Ana Souza ", &email.to_uppercase())
            .await?;
        expect(&reply, StatusCode::CREATED, "register")?;
        assert_eq!(reply.body["account"]["email"], email);
        assert_eq!(reply.body["account"]["name"], "Ana Souza");
        assert!(reply.body["account"]["phone"].is_null());
        assert_eq!(reply.body["session"]["token_type"], "Bearer");
        let token = text(&reply.body["session"]["access_token"])?;
        assert_eq!(token.len(), 64);
        assert!(reply.body["session"]["expires_at"].as_i64().is_some());

        let customer = api.customer_of(&email).await?;
        assert_eq!(customer["name"], "Ana Souza");
        assert_eq!(customer["contacts"][0]["value"], email);
        assert_eq!(customer["contacts"][0]["is_primary"], true);

        let (hash, stored_token, lifetime): (String, Vec<u8>, i64) = sqlx::query_as(
            "SELECT a.password_hash, s.token_hash, \
             EXTRACT(EPOCH FROM (s.expires_at - s.created_at))::bigint \
             FROM consumer_accounts a JOIN consumer_sessions s ON s.account_id = a.id \
             WHERE a.tenant_id = $1",
        )
        .bind(api.fixture.tenants[A])
        .fetch_one(&api.database)
        .await?;
        assert!(hash.starts_with("$argon2id$"));
        assert_eq!(stored_token, Sha256::digest(token.as_bytes()).to_vec());
        assert!((lifetime - 30 * 24 * 60 * 60).abs() <= 60, "{lifetime}");

        let duplicate = api.register(A, "Outra", &email.to_uppercase()).await?;
        expect(&duplicate, StatusCode::CONFLICT, "duplicate e-mail")?;
        assert_eq!(code(&duplicate), "email_already_registered");
        assert_eq!(api.customers().await?.len(), 1);

        for body in [
            json!({"name": "", "email": api.fixture.email("x"), "password": PASSWORD}),
            json!({"name": "X", "email": "invalido", "password": PASSWORD}),
            json!({"name": "X", "email": api.fixture.email("x"), "password": "curta"}),
            json!({"email": api.fixture.email("x")}),
        ] {
            let invalid = api
                .account(A, Method::POST, "/register", None, Some(body))
                .await?;
            expect(
                &invalid,
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid register",
            )?;
        }
        assert_eq!(api.customers().await?.len(), 1);
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn registration_never_adopts_a_crm_customer_by_email() {
    with_api(async |api| {
        let email = api.fixture.email("merchant");
        let created = api
            .admin(
                Method::POST,
                "/api/v1/admin/customers",
                Some(json!({
                    "name": "Cadastrado pelo lojista",
                    "contacts": [{"kind": "email", "value": email, "is_primary": true}]
                })),
            )
            .await?;
        expect(&created, StatusCode::CREATED, "merchant customer")?;
        let original = text(&created.body["id"])?;

        let token = api.session(A, &email).await?;

        let customers = api.customers().await?;
        assert_eq!(customers.len(), 2);
        let new = customers
            .iter()
            .find(|customer| customer["id"] != original.as_str())
            .ok_or("missing new customer")?;
        let new = api.customer(&text(&new["id"])?).await?;
        assert_eq!(new["contacts"], json!([]));
        let untouched = api.customer(&original).await?;
        assert_eq!(untouched["name"], "Cadastrado pelo lojista");
        assert_eq!(untouched["contacts"][0]["value"], email);
        let me = api.me(A, &token).await?;
        assert_eq!(me.body["name"], "Ana Souza");
        assert_eq!(me.body["email"], email);
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn login_logout_and_expiry_without_account_enumeration() {
    with_api(async |api| {
        let email = api.fixture.email("login");
        api.session(A, &email).await?;

        let unknown = api.login(A, &api.fixture.email("ghost"), PASSWORD).await?;
        let wrong = api.login(A, &email, "senha-errada-longa").await?;
        expect(&unknown, StatusCode::UNAUTHORIZED, "unknown account")?;
        assert_eq!(unknown.status, wrong.status);
        assert_eq!(unknown.text, wrong.text);
        assert_eq!(code(&unknown), "unauthenticated");

        let login = api.login(A, &email.to_uppercase(), PASSWORD).await?;
        expect(&login, StatusCode::OK, "login")?;
        assert_eq!(login.body["token_type"], "Bearer");
        let token = text(&login.body["access_token"])?;
        let me = api.me(A, &token).await?;
        expect(&me, StatusCode::OK, "account")?;
        assert_eq!(me.body["email"], email);
        assert_eq!(me.body["session_expires_at"], login.body["expires_at"]);

        let logout = api
            .account(A, Method::POST, "/logout", Some(&token), None)
            .await?;
        expect(&logout, StatusCode::NO_CONTENT, "logout")?;
        let after = api.me(A, &token).await?;
        expect(&after, StatusCode::UNAUTHORIZED, "revoked session")?;
        for presented in [Some(token.as_str()), None] {
            let again = api
                .account(A, Method::POST, "/logout", presented, None)
                .await?;
            expect(&again, StatusCode::UNAUTHORIZED, "repeated logout")?;
        }

        let login = api.login(A, &email, PASSWORD).await?;
        let token = text(&login.body["access_token"])?;
        sqlx::query(
            "UPDATE consumer_sessions SET expires_at = now() - interval '1 second' \
             WHERE token_hash = $1",
        )
        .bind(Sha256::digest(token.as_bytes()).to_vec())
        .execute(&api.database)
        .await?;
        let expired = api.me(A, &token).await?;
        expect(&expired, StatusCode::UNAUTHORIZED, "expired session")?;
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn consumer_and_admin_credentials_and_stores_are_isolated() {
    with_api(async |api| {
        let email = api.fixture.email("isolation");
        let token = api.session(A, &email).await?;

        for path in ["/api/v1/identity", "/api/v1/admin/customers"] {
            let admin = api.send(Method::GET, path, Some(&token), None).await?;
            expect(&admin, StatusCode::UNAUTHORIZED, path)?;
        }
        let consumer = api.me(A, &api.admin_tokens[A]).await?;
        expect(&consumer, StatusCode::UNAUTHORIZED, "admin JWT on account")?;

        let other_store = api.me(B, &token).await?;
        expect(
            &other_store,
            StatusCode::UNAUTHORIZED,
            "token of store A in B",
        )?;
        let other_login = api.login(B, &email, PASSWORD).await?;
        expect(
            &other_login,
            StatusCode::UNAUTHORIZED,
            "credentials of A in B",
        )?;
        let independent = api.session(B, &email).await?;
        let me = api.me(B, &independent).await?;
        expect(&me, StatusCode::OK, "independent account in B")?;
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn closed_or_unknown_stores_are_indistinguishable() {
    with_api(async |api| {
        let token = api.session(A, &api.fixture.email("closing")).await?;
        api.set_open(A, false).await?;

        let catalog = api
            .send(
                Method::GET,
                &format!(
                    "/api/v1/public/stores/{}/products",
                    api.fixture.slug(CLOSED)
                ),
                None,
                None,
            )
            .await?;
        expect(&catalog, StatusCode::NOT_FOUND, "catalog of closed store")?;
        let mut replies = Vec::new();
        for store in [A, CLOSED] {
            replies.push(api.me(store, &token).await?);
            replies.push(
                api.register(store, "Ana", &api.fixture.email("late"))
                    .await?,
            );
            replies.push(
                api.login(store, &api.fixture.email("closing"), PASSWORD)
                    .await?,
            );
            replies.push(
                api.account(store, Method::POST, "/register", None, Some(json!({})))
                    .await?,
            );
        }
        replies.push(
            api.send(
                Method::GET,
                "/api/v1/public/stores/loja-inexistente/account",
                Some(&token),
                None,
            )
            .await?,
        );
        for reply in replies {
            expect(&reply, StatusCode::NOT_FOUND, "closed store")?;
            assert_eq!(reply.text, catalog.text);
        }
        Ok(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_registrations_with_one_email_create_a_single_account() {
    with_api(async |api| {
        let email = api.fixture.email("race");
        let url = format!(
            "{}/api/v1/public/stores/{}/account/register",
            api.base,
            api.fixture.slug(A)
        );
        let mut tasks = JoinSet::new();
        for _ in 0..8 {
            let request = api
                .client
                .post(&url)
                .json(&json!({"name": "Ana", "email": email, "password": PASSWORD}));
            tasks.spawn(async move { request.send().await.map(|response| response.status()) });
        }
        let mut statuses = Vec::new();
        while let Some(status) = tasks.join_next().await {
            statuses.push(status??);
        }
        assert_eq!(
            statuses
                .iter()
                .filter(|status| **status == StatusCode::CREATED)
                .count(),
            1,
            "{statuses:?}"
        );
        assert_eq!(
            statuses
                .iter()
                .filter(|status| **status == StatusCode::CONFLICT)
                .count(),
            7,
            "{statuses:?}"
        );
        let (accounts, customers): (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM consumer_accounts WHERE tenant_id = $1), \
                    (SELECT count(*) FROM customers WHERE tenant_id = $1)",
        )
        .bind(api.fixture.tenants[A])
        .fetch_one(&api.database)
        .await?;
        assert_eq!((accounts, customers), (1, 1));
        Ok(())
    })
    .await;
}

fn address_body(label: &str) -> Value {
    json!({
        "label": label,
        "recipient_name": "Ana Souza",
        "postal_code": "01310-100",
        "street": "Av. Paulista",
        "number": "1000",
        "complement": "ap 12",
        "district": "Bela Vista",
        "city": "São Paulo",
        "state": "sp"
    })
}

#[tokio::test]
async fn profile_is_stored_in_the_crm_customer() {
    with_api(async |api| {
        let email = api.fixture.email("profile");
        let token = api.session(A, &email).await?;
        let id = text(&api.customer_of(&email).await?["id"])?;

        let updated = api
            .account(
                A,
                Method::PUT,
                "/profile",
                Some(&token),
                Some(json!({"name": "Ana S.", "phone": "+55 11 99999-0000"})),
            )
            .await?;
        expect(&updated, StatusCode::OK, "update profile")?;
        assert_eq!(updated.body, api.me(A, &token).await?.body);
        assert_eq!(updated.body["name"], "Ana S.");
        assert_eq!(updated.body["phone"], "+55 11 99999-0000");
        let customer = api.customer(&id).await?;
        assert_eq!(customer["name"], "Ana S.");
        assert!(customer["contacts"].as_array().is_some_and(|contacts| {
            contacts
                .iter()
                .any(|contact| contact["value"] == "+55 11 99999-0000")
        }));

        for body in [
            json!({"name": "", "phone": null}),
            json!({"name": "Ana", "phone": "1".repeat(51)}),
            json!({"phone": null}),
        ] {
            let invalid = api
                .account(A, Method::PUT, "/profile", Some(&token), Some(body))
                .await?;
            expect(
                &invalid,
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid profile",
            )?;
        }
        assert_eq!(api.customer(&id).await?, customer);

        let removed = api
            .account(
                A,
                Method::PUT,
                "/profile",
                Some(&token),
                Some(json!({"name": "Ana S.", "phone": null})),
            )
            .await?;
        assert!(removed.body["phone"].is_null());
        assert_eq!(
            api.customer(&id).await?["contacts"]
                .as_array()
                .map(Vec::len),
            Some(1)
        );
        let anonymous = api
            .account(
                A,
                Method::PUT,
                "/profile",
                None,
                Some(json!({"name": "X", "phone": null})),
            )
            .await?;
        expect(
            &anonymous,
            StatusCode::UNAUTHORIZED,
            "profile without session",
        )?;
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn consumer_manages_only_its_own_delivery_addresses() {
    with_api(async |api| {
        let token = api.session(A, &api.fixture.email("addresses")).await?;
        let neighbour = api.session(A, &api.fixture.email("neighbour")).await?;
        let foreign = api.session(B, &api.fixture.email("addresses")).await?;

        let created = api
            .account(
                A,
                Method::POST,
                "/addresses",
                Some(&token),
                Some(address_body("Casa")),
            )
            .await?;
        expect(&created, StatusCode::CREATED, "create address")?;
        let first = text(&created.body["id"])?;
        assert_eq!(
            created.body,
            json!({
                "id": first,
                "label": "Casa",
                "recipient_name": "Ana Souza",
                "postal_code": "01310100",
                "street": "Av. Paulista",
                "number": "1000",
                "complement": "ap 12",
                "district": "Bela Vista",
                "city": "São Paulo",
                "state": "SP",
                "country_code": "BR",
                "is_default": true
            })
        );
        let second = api
            .account(
                A,
                Method::POST,
                "/addresses",
                Some(&token),
                Some(address_body("Trabalho")),
            )
            .await?;
        assert_eq!(second.body["is_default"], false);
        let second = text(&second.body["id"])?;

        let mut invalid = address_body("X");
        invalid["state"] = json!("XX");
        let refused = api
            .account(A, Method::POST, "/addresses", Some(&token), Some(invalid))
            .await?;
        expect(&refused, StatusCode::UNPROCESSABLE_ENTITY, "invalid state")?;

        let read = api
            .account(
                A,
                Method::GET,
                &format!("/addresses/{first}"),
                Some(&token),
                None,
            )
            .await?;
        assert_eq!(read.body, created.body);
        let updated = api
            .account(
                A,
                Method::PUT,
                &format!("/addresses/{first}"),
                Some(&token),
                Some(address_body("Lar")),
            )
            .await?;
        expect(&updated, StatusCode::OK, "update address")?;
        assert_eq!(updated.body["label"], "Lar");
        assert_eq!(updated.body["is_default"], true);

        for _ in 0..2 {
            let chosen = api
                .account(
                    A,
                    Method::PUT,
                    &format!("/addresses/{second}/default"),
                    Some(&token),
                    None,
                )
                .await?;
            expect(&chosen, StatusCode::OK, "set default")?;
            assert_eq!(chosen.body["is_default"], true);
        }
        let list = api
            .account(A, Method::GET, "/addresses", Some(&token), None)
            .await?;
        let items = list.body["items"].as_array().ok_or("missing items")?;
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["id"], first.as_str());
        assert_eq!(items[0]["is_default"], false);
        assert_eq!(items[1]["is_default"], true);

        let attempts: [(Method, String, Option<Value>); 4] = [
            (Method::GET, String::new(), None),
            (Method::PUT, String::new(), Some(address_body("Invasor"))),
            (Method::DELETE, String::new(), None),
            (Method::PUT, "/default".to_owned(), None),
        ];
        for (store, intruder, id) in [
            (A, &neighbour, first.as_str()),
            (B, &foreign, first.as_str()),
            (A, &token, "nao-e-uuid"),
        ] {
            for (method, suffix, body) in &attempts {
                let reply = api
                    .account(
                        store,
                        method.clone(),
                        &format!("/addresses/{id}{suffix}"),
                        Some(intruder),
                        body.clone(),
                    )
                    .await?;
                expect(&reply, StatusCode::NOT_FOUND, "address of another account")?;
            }
        }
        let empty = api
            .account(A, Method::GET, "/addresses", Some(&neighbour), None)
            .await?;
        assert_eq!(empty.body, json!({"items": []}));

        let removed = api
            .account(
                A,
                Method::DELETE,
                &format!("/addresses/{second}"),
                Some(&token),
                None,
            )
            .await?;
        expect(&removed, StatusCode::NO_CONTENT, "remove default address")?;
        let list = api
            .account(A, Method::GET, "/addresses", Some(&token), None)
            .await?;
        assert_eq!(list.body["items"].as_array().map(Vec::len), Some(1));
        assert_eq!(list.body["items"][0]["is_default"], false);

        for index in 1..10 {
            let created = api
                .account(
                    A,
                    Method::POST,
                    "/addresses",
                    Some(&token),
                    Some(address_body(&format!("Extra {index}"))),
                )
                .await?;
            expect(&created, StatusCode::CREATED, "fill addresses")?;
        }
        let eleventh = api
            .account(
                A,
                Method::POST,
                "/addresses",
                Some(&token),
                Some(address_body("Demais")),
            )
            .await?;
        expect(&eleventh, StatusCode::CONFLICT, "address limit")?;
        assert_eq!(code(&eleventh), "address_limit_reached");
        Ok(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_default_choices_leave_exactly_one_default() {
    with_api(async |api| {
        let token = api.session(A, &api.fixture.email("defaults")).await?;
        let mut ids = Vec::new();
        for index in 0..10 {
            let created = api
                .account(
                    A,
                    Method::POST,
                    "/addresses",
                    Some(&token),
                    Some(address_body(&format!("Endereço {index}"))),
                )
                .await?;
            expect(&created, StatusCode::CREATED, "create address")?;
            ids.push(text(&created.body["id"])?);
        }
        let mut tasks = JoinSet::new();
        for id in &ids {
            let request = api
                .client
                .put(format!(
                    "{}/api/v1/public/stores/{}/account/addresses/{id}/default",
                    api.base,
                    api.fixture.slug(A)
                ))
                .bearer_auth(&token);
            tasks.spawn(async move { request.send().await.map(|response| response.status()) });
        }
        while let Some(status) = tasks.join_next().await {
            assert_eq!(status??, StatusCode::OK);
        }
        let defaults: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM customers_addresses WHERE tenant_id = $1 AND is_default",
        )
        .bind(api.fixture.tenants[A])
        .fetch_one(&api.database)
        .await?;
        assert_eq!(defaults, 1);
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn merchant_replacement_of_the_profile_is_visible_to_the_consumer() {
    with_api(async |api| {
        let email = api.fixture.email("replaced");
        let token = api.session(A, &email).await?;
        let created = api
            .account(
                A,
                Method::POST,
                "/addresses",
                Some(&token),
                Some(address_body("Casa")),
            )
            .await?;
        let old = text(&created.body["id"])?;
        let id = text(&api.customer_of(&email).await?["id"])?;

        let replaced = api
            .admin(
                Method::PUT,
                &format!("/api/v1/admin/customers/{id}"),
                Some(json!({
                    "name": "Corrigido",
                    "addresses": [{
                        "label": "Loja",
                        "street": "Rua Um",
                        "city": "Recife",
                        "region": "PE",
                        "postal_code": "50000000",
                        "country_code": "BR"
                    }]
                })),
            )
            .await?;
        expect(&replaced, StatusCode::OK, "merchant update")?;

        assert_eq!(api.me(A, &token).await?.body["name"], "Corrigido");
        let list = api
            .account(A, Method::GET, "/addresses", Some(&token), None)
            .await?;
        assert_eq!(list.body["items"][0]["label"], "Loja");
        assert!(list.body["items"][0]["recipient_name"].is_null());
        assert_ne!(list.body["items"][0]["id"], old.as_str());
        let gone = api
            .account(
                A,
                Method::GET,
                &format!("/addresses/{old}"),
                Some(&token),
                None,
            )
            .await?;
        expect(&gone, StatusCode::NOT_FOUND, "replaced address")?;
        Ok(())
    })
    .await;
}

/// Entregador de teste: guarda as mensagens ou falha sempre.
#[derive(Default)]
struct Outbox {
    failing: bool,
    /// (e-mail, loja, token)
    messages: Mutex<Vec<(String, String, String)>>,
}

#[async_trait]
impl ConsumerAccountNotifier for Outbox {
    fn is_available(&self) -> bool {
        true
    }

    async fn send_password_reset(
        &self,
        email: &str,
        store_slug: &str,
        token: &str,
    ) -> Result<(), NotificationError> {
        self.messages.lock().map_err(|_| NotificationError)?.push((
            email.to_owned(),
            store_slug.to_owned(),
            token.to_owned(),
        ));
        if self.failing {
            return Err(NotificationError);
        }
        Ok(())
    }
}

impl Outbox {
    fn messages(&self) -> Vec<(String, String, String)> {
        self.messages
            .lock()
            .map(|messages| messages.clone())
            .unwrap_or_default()
    }

    /// A entrega acontece fora do caminho da resposta.
    async fn message(&self, index: usize) -> TestResult<(String, String, String)> {
        for _ in 0..100 {
            if let Some(message) = self.messages().get(index) {
                return Ok(message.clone());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Err("the reset message was not delivered".into())
    }
}

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl io::Write for Logs {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("log buffer"))?
            .extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Logs {
    /// Captura tudo o que o processo registrar, inclusive das tarefas de entrega. O assinante
    /// é um só por processo, compartilhado entre os testes que leem os logs.
    fn capture() -> Self {
        static LOGS: OnceLock<Logs> = OnceLock::new();
        LOGS.get_or_init(|| {
            let logs = Self::default();
            let writer = logs.clone();
            tracing_subscriber::fmt()
                .with_max_level(tracing::Level::TRACE)
                .with_writer(move || writer.clone())
                .try_init()
                .unwrap_or_else(|error| panic!("logs must be captured: {error}"));
            logs
        })
        .clone()
    }

    fn contents(&self) -> String {
        self.0
            .lock()
            .map(|buffer| String::from_utf8_lossy(&buffer).into_owned())
            .unwrap_or_default()
    }
}

async fn request_reset(api: &Api, store: usize, email: &str) -> TestResult<Reply> {
    api.account(
        store,
        Method::POST,
        "/password-reset",
        None,
        Some(json!({"email": email})),
    )
    .await
}

async fn confirm_reset(api: &Api, store: usize, token: &str, password: &str) -> TestResult<Reply> {
    api.account(
        store,
        Method::POST,
        "/password-reset/confirm",
        None,
        Some(json!({"token": token, "new_password": password})),
    )
    .await
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[tokio::test]
async fn password_recovery_is_single_use_revokes_sessions_and_never_enumerates() {
    let logs = Logs::capture();
    let outbox = Arc::new(Outbox::default());
    with_notifier(Some(outbox.clone()), async |api| {
        let email = api.fixture.email("recovery");
        let first_session = api.session(A, &email).await?;
        let second_session = text(&api.login(A, &email, PASSWORD).await?.body["access_token"])?;

        let existing = request_reset(api, A, &email.to_uppercase()).await?;
        let unknown = request_reset(api, A, &api.fixture.email("ghost")).await?;
        let other_store = request_reset(api, B, &email).await?;
        for reply in [&existing, &unknown, &other_store] {
            expect(reply, StatusCode::ACCEPTED, "request reset")?;
            assert_eq!(reply.text, "");
        }
        let (recipient, slug, replaced) = outbox.message(0).await?;
        assert_eq!((recipient, slug), (email.clone(), api.fixture.slug(A)));
        expect(
            &request_reset(api, A, &email).await?,
            StatusCode::ACCEPTED,
            "second request",
        )?;
        let (_, _, token) = outbox.message(1).await?;
        assert_eq!(outbox.messages().len(), 2);
        let stored: Vec<(Vec<u8>, i64, bool)> = sqlx::query_as(
            "SELECT token_hash, EXTRACT(EPOCH FROM (expires_at - created_at))::bigint, \
             used_at IS NOT NULL FROM consumer_password_reset_tokens WHERE tenant_id = $1 \
             ORDER BY created_at",
        )
        .bind(api.fixture.tenants[A])
        .fetch_all(&api.database)
        .await?;
        assert_eq!(stored.len(), 2);
        assert!(stored[0].2, "a new request invalidates the pending token");
        assert_eq!(stored[1].0, Sha256::digest(token.as_bytes()).to_vec());
        assert!((stored[1].1 - 3600).abs() <= 60);

        let new_password = "outra-senha-do-consumidor";
        for (store, presented) in [
            (A, replaced.as_str()),
            (B, token.as_str()),
            (
                A,
                "0000000000000000000000000000000000000000000000000000000000000000",
            ),
            (A, "curto"),
        ] {
            let refused = confirm_reset(api, store, presented, new_password).await?;
            expect(&refused, StatusCode::UNAUTHORIZED, "invalid token")?;
        }
        let weak = confirm_reset(api, A, &token, "curta").await?;
        expect(&weak, StatusCode::UNPROCESSABLE_ENTITY, "weak password")?;

        let confirmed = confirm_reset(api, A, &token, new_password).await?;
        expect(&confirmed, StatusCode::NO_CONTENT, "confirm reset")?;
        for session in [&first_session, &second_session] {
            let revoked = api.me(A, session).await?;
            expect(&revoked, StatusCode::UNAUTHORIZED, "revoked by reset")?;
        }
        let reused = confirm_reset(api, A, &token, new_password).await?;
        expect(&reused, StatusCode::UNAUTHORIZED, "reused token")?;
        expect(
            &api.login(A, &email, PASSWORD).await?,
            StatusCode::UNAUTHORIZED,
            "old password",
        )?;
        let login = api.login(A, &email, new_password).await?;
        expect(&login, StatusCode::OK, "new password")?;

        request_reset(api, A, &email).await?;
        let (_, _, expired) = outbox.message(2).await?;
        sqlx::query(
            "UPDATE consumer_password_reset_tokens SET expires_at = now() - interval '1 second' \
             WHERE token_hash = $1",
        )
        .bind(Sha256::digest(expired.as_bytes()).to_vec())
        .execute(&api.database)
        .await?;
        let refused = confirm_reset(api, A, &expired, new_password).await?;
        expect(&refused, StatusCode::UNAUTHORIZED, "expired token")?;

        let password_hash: String =
            sqlx::query_scalar("SELECT password_hash FROM consumer_accounts WHERE tenant_id = $1")
                .bind(api.fixture.tenants[A])
                .fetch_one(&api.database)
                .await?;
        let session = text(&login.body["access_token"])?;
        let mut secrets = vec![
            PASSWORD.to_owned(),
            new_password.to_owned(),
            password_hash,
            first_session,
            session,
        ];
        for token in [replaced, token, expired] {
            secrets.push(hex(&Sha256::digest(token.as_bytes())));
            secrets.push(token);
        }
        let contents = logs.contents();
        assert!(!contents.is_empty(), "the capture must be active");
        for secret in secrets {
            assert!(!contents.contains(&secret), "a secret reached the logs");
        }
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn undelivered_tokens_do_not_remain_valid() {
    let logs = Logs::capture();
    let outbox = Arc::new(Outbox {
        failing: true,
        ..Outbox::default()
    });
    with_notifier(Some(outbox.clone()), async |api| {
        let email = api.fixture.email("undelivered");
        api.session(A, &email).await?;
        let reply = request_reset(api, A, &email).await?;
        expect(&reply, StatusCode::ACCEPTED, "request reset")?;
        let (_, _, token) = outbox.message(0).await?;
        let mut remaining = 1_i64;
        for _ in 0..100 {
            remaining = sqlx::query_scalar(
                "SELECT count(*) FROM consumer_password_reset_tokens WHERE tenant_id = $1",
            )
            .bind(api.fixture.tenants[A])
            .fetch_one(&api.database)
            .await?;
            if remaining == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(remaining, 0);
        let refused = confirm_reset(api, A, &token, "outra-senha-do-consumidor").await?;
        expect(&refused, StatusCode::UNAUTHORIZED, "undelivered token")?;

        let warning = "consumer password reset delivery failed";
        for _ in 0..100 {
            if logs.contents().contains(warning) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let contents = logs.contents();
        assert!(contents.contains(warning), "the failure must be recorded");
        for secret in [
            token.clone(),
            hex(&Sha256::digest(token.as_bytes())),
            PASSWORD.to_owned(),
            email.clone(),
        ] {
            assert!(!contents.contains(&secret), "a secret reached the logs");
        }
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn without_a_notifier_recovery_is_unavailable_for_every_account() {
    with_configured_api(
        |config| config.local_smtp = None,
        async |api| {
            let email = api.fixture.email("unavailable");
            api.session(A, &email).await?;
            let existing = request_reset(api, A, &email).await?;
            let unknown = request_reset(api, A, &api.fixture.email("ghost")).await?;
            expect(&existing, StatusCode::SERVICE_UNAVAILABLE, "no notifier")?;
            assert_eq!(code(&existing), "service_unavailable");
            assert_eq!(existing.status, unknown.status);
            assert_eq!(existing.text, unknown.text);
            Ok(())
        },
    )
    .await;
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL, local MailCatcher, and app environment variables"]
async fn consumer_password_reset_flows_through_local_mailcatcher() {
    with_api(async |api| {
        let email = api.fixture.email("mailcatcher");
        api.session(A, &email).await?;
        let reply = request_reset(api, A, &email).await?;
        expect(&reply, StatusCode::ACCEPTED, "request reset")?;

        let (subject, body) = mailcatcher_message(&api.client, &email).await?;
        assert_eq!(subject, "Redefinição de senha da sua conta");
        assert!(body.contains(&api.fixture.slug(A)));
        let token = body
            .lines()
            .map(str::trim)
            .find(|line| line.len() == 64 && line.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or("the e-mail did not contain the token")?;
        let confirmed = confirm_reset(api, A, token, "outra-senha-do-consumidor").await?;
        expect(&confirmed, StatusCode::NO_CONTENT, "confirm reset")?;
        Ok(())
    })
    .await;
}

/// Assunto e corpo em texto da mensagem capturada para o destinatário.
async fn mailcatcher_message(client: &Client, email: &str) -> TestResult<(String, String)> {
    for _ in 0..100 {
        let messages: Vec<Value> = client
            .get("http://127.0.0.1:1080/messages")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let message = messages.iter().find(|message| {
            message["recipients"].as_array().is_some_and(|recipients| {
                recipients.iter().any(|recipient| {
                    recipient
                        .as_str()
                        .is_some_and(|address| address.trim_matches(['<', '>']) == email)
                })
            })
        });
        if let Some(message) = message {
            let id = message["id"].as_u64().ok_or("message has no ID")?;
            let body = client
                .get(format!("http://127.0.0.1:1080/messages/{id}.plain"))
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?;
            return Ok((text(&message["subject"])?, body));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("MailCatcher did not receive the reset e-mail".into())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_confirmations_consume_the_token_only_once() {
    let outbox = Arc::new(Outbox::default());
    with_notifier(Some(outbox.clone()), async |api| {
        let email = api.fixture.email("confirm-race");
        api.session(A, &email).await?;
        expect(
            &request_reset(api, A, &email).await?,
            StatusCode::ACCEPTED,
            "request reset",
        )?;
        let (_, _, token) = outbox.message(0).await?;
        let url = format!(
            "{}/api/v1/public/stores/{}/account/password-reset/confirm",
            api.base,
            api.fixture.slug(A)
        );
        let mut tasks = JoinSet::new();
        for index in 0..6 {
            let request = api.client.post(&url).json(&json!({
                "token": token,
                "new_password": format!("nova-senha-concorrente-{index}")
            }));
            tasks.spawn(async move { request.send().await.map(|response| response.status()) });
        }
        let mut statuses = Vec::new();
        while let Some(status) = tasks.join_next().await {
            statuses.push(status??);
        }
        statuses.sort();
        assert_eq!(statuses[0], StatusCode::NO_CONTENT, "{statuses:?}");
        assert!(
            statuses[1..]
                .iter()
                .all(|status| *status == StatusCode::UNAUTHORIZED),
            "{statuses:?}"
        );
        Ok(())
    })
    .await;
}

// --- Parte 2, Ciclo 7: altura sugerida no perfil (ADR-034) ---

#[tokio::test]
async fn the_profile_keeps_an_optional_height() {
    with_api(async |api| {
        let email = api.fixture.email("ana");
        let token = api.session(A, &email).await?;
        let read = async || {
            api.account(A, Method::GET, "", Some(&token), None)
                .await
                .map(|reply| reply.body["height_cm"].clone())
        };
        let update = async |body: Value| {
            api.account(A, Method::PUT, "/profile", Some(&token), Some(body))
                .await
        };
        assert_eq!(read().await?, Value::Null);
        for (body, expected) in [
            (
                json!({"name": "Ana", "phone": null, "height_cm": 172}),
                json!(172),
            ),
            (json!({"name": "Ana", "phone": null}), json!(172)),
            (
                json!({"name": "Ana", "phone": null, "height_cm": 50}),
                json!(50),
            ),
            (
                json!({"name": "Ana", "phone": null, "height_cm": null}),
                Value::Null,
            ),
            (
                json!({"name": "Ana", "phone": null, "height_cm": 250}),
                json!(250),
            ),
        ] {
            let reply = update(body.clone()).await?;
            expect(&reply, StatusCode::OK, "update height")?;
            assert_eq!(reply.body["height_cm"], expected, "{body}");
            assert_eq!(read().await?, expected, "{body}");
        }
        for height in [json!(49), json!(251), json!("172"), json!(172.5)] {
            let reply = update(json!({"name": "Ana", "phone": null, "height_cm": height})).await?;
            expect(&reply, StatusCode::UNPROCESSABLE_ENTITY, "invalid height")?;
        }
        assert_eq!(read().await?, json!(250));

        // Por minimização, o Admin não vê a altura.
        let customer = api.customer_of(&email).await?;
        assert!(!customer.to_string().contains("height"), "{customer}");
        let id = text(&customer["id"])?;
        let customer_id: Uuid = id.parse()?;
        let mut transaction = api.database.begin().await?;
        set_height_on_connection(
            &mut transaction,
            TenantId(api.fixture.tenants[A]),
            CustomerId(customer_id),
            180,
        )
        .await?;
        transaction.rollback().await?;
        assert_eq!(read().await?, json!(250), "the caller owns the transaction");

        let reply = api
            .admin(
                Method::POST,
                &format!("/api/v1/admin/customers/{id}/anonymize"),
                None,
            )
            .await?;
        expect(&reply, StatusCode::OK, "anonymize")?;
        let height: Option<i16> =
            sqlx::query_scalar("SELECT height_cm FROM customers WHERE id = $1")
                .bind(customer_id)
                .fetch_one(&api.database)
                .await?;
        assert_eq!(height, None);
        Ok(())
    })
    .await;
}

// --- Ciclo 9: limpeza oportunista de sessões e tokens vencidos (ADR-036) ---

/// Linhas vencidas há `age` (por exemplo `'-2 days'`) para a conta, direto no banco. As de número
/// par nascem revogadas ou usadas.
async fn aged_rows(
    database: &PgPool,
    table: &str,
    closed_column: &str,
    account: Uuid,
    age: &str,
    count: i32,
) -> TestResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "INSERT INTO {table} (id, tenant_id, account_id, token_hash, expires_at, {closed_column}) \
         SELECT gen_random_uuid(), tenant_id, id, \
                decode(md5(random()::text) || md5(random()::text), 'hex'), \
                now() + $2::interval - n * interval '1 second', \
                CASE WHEN n % 2 = 0 THEN now() END \
         FROM consumer_accounts, generate_series(1, $3) AS n WHERE id = $1 RETURNING id"
    )))
    .bind(account)
    .bind(age)
    .bind(count)
    .fetch_all(database)
    .await?)
}

async fn remaining_rows(database: &PgPool, table: &str, ids: &[Uuid]) -> TestResult<i64> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM {table} WHERE id = ANY($1)"
    )))
    .bind(ids)
    .fetch_one(database)
    .await?)
}

/// Faz toda remoção da loja em `table` falhar até [`restore_deletes`].
async fn break_deletes(database: &PgPool, table: &str, tenant: Uuid) -> TestResult<String> {
    let name = format!("fail_{table}_{}", tenant.simple());
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'planned'; END $$; \
         CREATE TRIGGER {name} BEFORE DELETE ON {table} FOR EACH ROW \
         WHEN (OLD.tenant_id = '{tenant}') EXECUTE FUNCTION {name}()"
    )))
    .execute(database)
    .await?;
    Ok(name)
}

async fn restore_deletes(database: &PgPool, table: &str, name: &str) -> TestResult<()> {
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP TRIGGER {name} ON {table}; DROP FUNCTION {name}()"
    )))
    .execute(database)
    .await?;
    Ok(())
}

async fn account_id(api: &Api, store: usize, email: &str) -> TestResult<Uuid> {
    Ok(
        sqlx::query_scalar("SELECT id FROM consumer_accounts WHERE tenant_id = $1 AND email = $2")
            .bind(api.fixture.tenants[store])
            .bind(email)
            .fetch_one(&api.database)
            .await?,
    )
}

#[tokio::test]
async fn signing_in_and_registering_remove_a_bounded_batch_of_expired_sessions() {
    with_api(async |api| {
        const TABLE: &str = "consumer_sessions";
        let database = &api.database;
        let email = api.fixture.email("limpeza");
        api.session(A, &email).await?;
        api.session(B, &email).await?;
        let account = account_id(api, A, &email).await?;
        let foreign_account = account_id(api, B, &email).await?;
        let age = async |age: &str, count: i32, account: Uuid| {
            aged_rows(database, TABLE, "revoked_at", account, age, count).await
        };
        let locked = age("-10 days", 1, account).await?;
        let due = age("-2 days", 45, account).await?;
        let grace = age("-1 hour", 2, account).await?;
        let foreign = age("-10 days", 3, foreign_account).await?;

        let mut holder = database.begin().await?;
        sqlx::query("SELECT id FROM consumer_sessions WHERE id = $1 FOR UPDATE")
            .bind(locked[0])
            .execute(&mut *holder)
            .await?;
        expect(
            &api.login(A, &email, PASSWORD).await?,
            StatusCode::OK,
            "login",
        )?;
        ensure(
            remaining_rows(database, TABLE, &due).await? == 25,
            "login: twenty",
        )?;
        ensure(
            remaining_rows(database, TABLE, &locked).await? == 1,
            "locked",
        )?;
        holder.rollback().await?;
        api.session(A, &api.fixture.email("nova")).await?;
        ensure(
            remaining_rows(database, TABLE, &locked).await? == 0,
            "register",
        )?;
        ensure(
            remaining_rows(database, TABLE, &due).await? == 6,
            "register: twenty",
        )?;
        expect(
            &api.login(A, &email, PASSWORD).await?,
            StatusCode::OK,
            "login",
        )?;
        ensure(
            remaining_rows(database, TABLE, &due).await? == 0,
            "the rest",
        )?;
        ensure(remaining_rows(database, TABLE, &grace).await? == 2, "grace")?;
        ensure(
            remaining_rows(database, TABLE, &foreign).await? == 3,
            "another store",
        )?;

        let tenant = api.fixture.tenants[A];
        let stuck = age("-3 days", 2, account).await?;
        let name = break_deletes(database, TABLE, tenant).await?;
        let login = api.login(A, &email, PASSWORD).await;
        let register = api.register(A, "Ana", &api.fixture.email("outra")).await;
        let kept = remaining_rows(database, TABLE, &stuck).await;
        restore_deletes(database, TABLE, &name).await?;
        expect(&login?, StatusCode::OK, "login with failing cleanup")?;
        expect(
            &register?,
            StatusCode::CREATED,
            "register with failing cleanup",
        )?;
        ensure(kept? == 2, "nothing was removed")
    })
    .await;
}

#[tokio::test]
async fn a_recovery_request_removes_expired_tokens_whether_or_not_the_account_exists() {
    let outbox = Arc::new(Outbox::default());
    with_notifier(Some(outbox.clone()), async |api| {
        const TABLE: &str = "consumer_password_reset_tokens";
        let database = &api.database;
        let tenant = api.fixture.tenants[A];
        let email = api.fixture.email("token");
        api.session(A, &email).await?;
        api.session(B, &email).await?;
        let account = account_id(api, A, &email).await?;
        let foreign_account = account_id(api, B, &email).await?;
        let age = async |age: &str, count: i32, account: Uuid| {
            aged_rows(database, TABLE, "used_at", account, age, count).await
        };
        let due = age("-2 days", 45, account).await?;
        let grace = age("-1 hour", 2, account).await?;
        let foreign = age("-10 days", 3, foreign_account).await?;

        let unknown = request_reset(api, A, &api.fixture.email("ninguem")).await?;
        expect(&unknown, StatusCode::ACCEPTED, "unknown account")?;
        ensure(
            remaining_rows(database, TABLE, &due).await? == 25,
            "unknown: twenty",
        )?;
        let existing = request_reset(api, A, &email).await?;
        expect(&existing, StatusCode::ACCEPTED, "existing account")?;
        ensure(
            remaining_rows(database, TABLE, &due).await? == 5,
            "existing: twenty",
        )?;
        ensure(
            existing.text == unknown.text && existing.status == unknown.status,
            "the responses are the same",
        )?;
        request_reset(api, A, &email).await?;
        ensure(
            remaining_rows(database, TABLE, &due).await? == 0,
            "the rest",
        )?;
        ensure(remaining_rows(database, TABLE, &grace).await? == 2, "grace")?;
        ensure(
            remaining_rows(database, TABLE, &foreign).await? == 3,
            "another store",
        )?;

        let stuck = age("-3 days", 2, account).await?;
        let name = break_deletes(database, TABLE, tenant).await?;
        let existing = request_reset(api, A, &email).await;
        let unknown = request_reset(api, A, &api.fixture.email("ninguem")).await;
        let kept = remaining_rows(database, TABLE, &stuck).await;
        restore_deletes(database, TABLE, &name).await?;
        let (existing, unknown) = (existing?, unknown?);
        expect(
            &existing,
            StatusCode::ACCEPTED,
            "existing with failing cleanup",
        )?;
        expect(
            &unknown,
            StatusCode::ACCEPTED,
            "unknown with failing cleanup",
        )?;
        ensure(existing.text == unknown.text, "same body")?;
        ensure(kept? == 2, "nothing was removed")
    })
    .await;
}

// --- Ciclo 9: o alvo existente e o inexistente são indistinguíveis (FR-009) ---

/// Status, cabeçalhos (sem data nem ID da requisição) e corpo de uma resposta.
type Observed = (StatusCode, Vec<(String, String)>, String);

async fn observe(request: reqwest::RequestBuilder) -> TestResult<Observed> {
    let response = request.send().await?;
    let status = response.status();
    let mut headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .filter(|(name, _)| !["date", "x-request-id"].contains(&name.as_str()))
        .map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            (name.as_str().to_owned(), value)
        })
        .collect();
    headers.sort();
    Ok((status, headers, response.text().await?))
}

#[tokio::test]
async fn login_recovery_and_account_targets_answer_the_same_whether_they_exist() {
    let outbox = Arc::new(Outbox::default());
    with_notifier(Some(outbox.clone()), async |api| {
        let email = api.fixture.email("existente");
        let ghost = api.fixture.email("ausente");
        let owner = api.session(A, &email).await?;
        let intruder = api.session(A, &api.fixture.email("intrusa")).await?;
        let base = format!(
            "{}/api/v1/public/stores/{}/account",
            api.base,
            api.fixture.slug(A)
        );
        for (path, body) in [
            ("login", json!({"password": "senha-errada-do-consumidor"})),
            ("password-reset", json!({})),
        ] {
            let mut answers = Vec::new();
            for target in [&email, &ghost] {
                let mut body = body.clone();
                body["email"] = json!(target);
                let request = api.client.post(format!("{base}/{path}")).json(&body);
                answers.push(observe(request).await?);
            }
            ensure(answers[0] == answers[1], format!("{path}: {answers:?}"))?;
        }

        let address = api
            .account(
                A,
                Method::POST,
                "/addresses",
                Some(&owner),
                Some(json!({
                    "label": "Casa", "recipient_name": "Ana", "postal_code": "01310100",
                    "street": "Avenida Exemplo", "number": "1", "district": "Centro",
                    "city": "São Paulo", "state": "SP"
                })),
            )
            .await?;
        expect(&address, StatusCode::CREATED, "address")?;
        let existing = text(&address.body["id"])?;
        let missing = Uuid::new_v4().to_string();
        let update = json!({
            "label": "Outra", "recipient_name": "Bia", "postal_code": "01310100",
            "street": "Rua", "number": "2", "district": "Centro", "city": "São Paulo",
            "state": "SP"
        });
        for (method, suffix) in [
            (Method::GET, ""),
            (Method::PUT, ""),
            (Method::DELETE, ""),
            (Method::PUT, "/default"),
        ] {
            let mut answers = Vec::new();
            for id in [&existing, &missing] {
                let mut request = api
                    .client
                    .request(method.clone(), format!("{base}/addresses/{id}{suffix}"))
                    .bearer_auth(&intruder);
                if method == Method::PUT && suffix.is_empty() {
                    request = request.json(&update);
                }
                answers.push(observe(request).await?);
            }
            ensure(
                answers[0] == answers[1] && answers[0].0 == StatusCode::NOT_FOUND,
                format!("{method} {suffix}: {answers:?}"),
            )?;
        }
        let kept = api
            .account(
                A,
                Method::GET,
                &format!("/addresses/{existing}"),
                Some(&owner),
                None,
            )
            .await?;
        expect(&kept, StatusCode::OK, "the owner still has it")
    })
    .await;
}
