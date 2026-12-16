//! Recursos produtivos (Ciclo 17, ADR-019): HTTP + PostgreSQL.
//!
//! Pré-requisitos: PostgreSQL do `compose.yaml` e a base dedicada `fdc_backend_test`, com as
//! variáveis de ambiente da aplicação (ver README).
//!
//! ```bash
//! TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
//! DATABASE_URL=$TEST_DATABASE_URL cargo test --locked --test resources_api
//! ```
//!
//! Cada teste cria dois tenants e um usuário por papel, com identificadores exclusivos, e
//! remove tudo ao final (a remoção do tenant apaga os recursos e as taxas em cascata).

use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::{AppConfig, Secret},
};
use reqwest::{Client, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{collections::HashMap, env, error::Error, future::Future, pin::Pin, sync::Mutex};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;
type FlowFuture<'a> = Pin<Box<dyn Future<Output = TestResult<()>> + Send + 'a>>;

const PASSWORD: &str = "resources-test-password-123";

/// Papéis do fixture. `ForeignManager` é `production_manager` do tenant B.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Actor {
    Owner,
    ProductionManager,
    Auditor,
    CatalogManager,
    InventoryManager,
    ForeignManager,
}

const ACTORS: [Actor; 6] = [
    Actor::Owner,
    Actor::ProductionManager,
    Actor::Auditor,
    Actor::CatalogManager,
    Actor::InventoryManager,
    Actor::ForeignManager,
];

impl Actor {
    const fn role_key(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::ProductionManager | Self::ForeignManager => "production_manager",
            Self::Auditor => "auditor",
            Self::CatalogManager => "catalog_manager",
            Self::InventoryManager => "inventory_manager",
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Owner => 0,
            Self::ProductionManager => 1,
            Self::Auditor => 2,
            Self::CatalogManager => 3,
            Self::InventoryManager => 4,
            Self::ForeignManager => 5,
        }
    }
}

struct Fixture {
    tenant_id: Uuid,
    foreign_tenant_id: Uuid,
    user_ids: [Uuid; 6],
    emails: [String; 6],
}

impl Fixture {
    fn new() -> Self {
        let suffix = Uuid::new_v4();
        Self {
            tenant_id: Uuid::new_v4(),
            foreign_tenant_id: Uuid::new_v4(),
            user_ids: [(); 6].map(|()| Uuid::new_v4()),
            emails: ACTORS.map(|actor| {
                format!(
                    "resources-{}-{}-{suffix}@example.test",
                    actor.role_key(),
                    actor.index()
                )
            }),
        }
    }

    fn user_id(&self, actor: Actor) -> Uuid {
        self.user_ids[actor.index()]
    }

    fn email(&self, actor: Actor) -> &str {
        &self.emails[actor.index()]
    }

    fn tenant_of(&self, actor: Actor) -> Uuid {
        if actor == Actor::ForeignManager {
            self.foreign_tenant_id
        } else {
            self.tenant_id
        }
    }
}

/// Contexto entregue a cada fluxo: URL da API, base de teste e fixture.
struct Harness {
    url: String,
    database: PgPool,
    fixture: Fixture,
    client: Client,
    /// Um login por papel e teste, para não somar tentativas no limitador de autenticação.
    tokens: Mutex<HashMap<Actor, String>>,
    /// Endereço de cliente próprio do teste, informado pelo proxy local confiável.
    client_address: String,
}

impl Harness {
    async fn token(&self, actor: Actor) -> TestResult<String> {
        if let Some(token) = self
            .tokens
            .lock()
            .map_err(|_| "token cache poisoned")?
            .get(&actor)
        {
            return Ok(token.clone());
        }
        let token = self.login(actor).await?;
        self.tokens
            .lock()
            .map_err(|_| "token cache poisoned")?
            .insert(actor, token.clone());
        Ok(token)
    }

    async fn login(&self, actor: Actor) -> TestResult<String> {
        let login = self
            .client
            .post(format!("{}/api/v1/auth/login", self.url))
            .header("x-forwarded-for", &self.client_address)
            .json(&json!({"email": self.fixture.email(actor), "password": PASSWORD}))
            .send()
            .await?;
        assert_eq!(login.status(), StatusCode::OK);
        let login: Value = login.json().await?;
        let token = login["access_token"]
            .as_str()
            .ok_or("login response did not contain an access token")?
            .to_owned();
        let selection = self
            .client
            .put(format!("{}/api/v1/identity/tenant", self.url))
            .bearer_auth(&token)
            .json(&json!({"tenant_id": self.fixture.tenant_of(actor)}))
            .send()
            .await?;
        assert_eq!(selection.status(), StatusCode::OK);
        Ok(token)
    }

    fn admin(&self, path: &str) -> String {
        format!("{}/api/v1/admin/resources{path}", self.url)
    }

    async fn get(&self, actor: Actor, path: &str) -> TestResult<Response> {
        let token = self.token(actor).await?;
        Ok(self
            .client
            .get(self.admin(path))
            .bearer_auth(token)
            .send()
            .await?)
    }

    async fn post(&self, actor: Actor, path: &str, body: Value) -> TestResult<Response> {
        let token = self.token(actor).await?;
        Ok(self
            .client
            .post(self.admin(path))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await?)
    }

    async fn put(&self, actor: Actor, path: &str, body: Value) -> TestResult<Response> {
        let token = self.token(actor).await?;
        Ok(self
            .client
            .put(self.admin(path))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await?)
    }

    async fn post_rate(
        &self,
        actor: Actor,
        path: &str,
        idempotency_key: Uuid,
        body: Value,
    ) -> TestResult<Response> {
        self.post_with_key(actor, path, Some(&idempotency_key.to_string()), body)
            .await
    }

    /// `POST` com um cabeçalho `Idempotency-Key` arbitrário (ou ausente).
    async fn post_with_key(
        &self,
        actor: Actor,
        path: &str,
        idempotency_key: Option<&str>,
        body: Value,
    ) -> TestResult<Response> {
        let token = self.token(actor).await?;
        let mut request = self.client.post(self.admin(path)).bearer_auth(token);
        if let Some(key) = idempotency_key {
            request = request.header("Idempotency-Key", key);
        }
        Ok(request.json(&body).send().await?)
    }

    /// Data civil UTC deslocada de hoje, calculada pelo PostgreSQL (sem dependência de datas).
    async fn day(&self, offset: i32) -> TestResult<String> {
        Ok(sqlx::query_scalar(
            "SELECT to_char((now() AT TIME ZONE 'UTC')::date + $1, 'YYYY-MM-DD')",
        )
        .bind(offset)
        .fetch_one(&self.database)
        .await?)
    }

    /// Cria um recurso e devolve o JSON da resposta `201`.
    async fn create(&self, actor: Actor, path: &str, body: Value) -> TestResult<Value> {
        let response = self.post(actor, path, body).await?;
        let status = response.status();
        let body: Value = response.json().await?;
        if status != StatusCode::CREATED {
            return Err(format!("POST {path} returned {status}: {body}").into());
        }
        Ok(body)
    }

    /// Eventos de auditoria de uma entidade, em ordem de gravação.
    async fn audit_actions(&self, entity_id: Uuid) -> TestResult<Vec<(String, String)>> {
        Ok(sqlx::query_as::<_, (String, String)>(
            "SELECT action, entity_type FROM audit_events \
             WHERE tenant_id = $1 AND entity_id = $2 ORDER BY occurred_at, id",
        )
        .bind(self.fixture.tenant_id)
        .bind(entity_id)
        .fetch_all(&self.database)
        .await?)
    }
}

/// Sobe a API contra a base de teste, cria o fixture, executa o fluxo e sempre limpa os dados.
async fn run_with_server<F>(flow: F)
where
    F: for<'a> FnOnce(&'a Harness) -> FlowFuture<'a>,
{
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
                panic!("resources fixture setup failed: {error}; cleanup failed: {cleanup_error}")
            });
        panic!("resources fixture must be inserted: {error}");
    }

    let result = serve(database.clone(), fixture, flow).await;
    let (fixture, result) = match result {
        Ok(pair) => pair,
        Err(error) => panic!("resources server could not start: {error}"),
    };
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("resources fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("resources HTTP flow failed: {error}"));
}

fn app_config() -> TestResult<AppConfig> {
    let mut config = AppConfig::from_env()?;
    let url = config.database_url.expose();
    let separator = if url.contains('?') { '&' } else { '?' };
    config.database_url = Secret::from(format!("{url}{separator}options[synchronous_commit]=off"));
    config.trusted_proxies = vec!["127.0.0.1/32".parse()?, "::1/128".parse()?];
    Ok(config)
}

async fn serve<F>(
    database: PgPool,
    fixture: Fixture,
    flow: F,
) -> TestResult<(Fixture, TestResult<()>)>
where
    F: for<'a> FnOnce(&'a Harness) -> FlowFuture<'a>,
{
    let app = build_app(app_config()?).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    });
    let harness = Harness {
        url,
        database,
        fixture,
        client: Client::new(),
        tokens: Mutex::new(HashMap::new()),
        client_address: std::net::Ipv6Addr::from(Uuid::new_v4().as_u128()).to_string(),
    };
    let result = flow(&harness).await;
    server.abort();
    let _ = server.await;
    Ok((harness.fixture, result))
}

async fn insert_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query(
        "INSERT INTO tenants (id, name, slug) VALUES ($1, 'Resources A', $2), ($3, 'Resources B', $4)",
    )
    .bind(fixture.tenant_id)
    .bind(format!("resources-a-{}", fixture.tenant_id))
    .bind(fixture.foreign_tenant_id)
    .bind(format!("resources-b-{}", fixture.foreign_tenant_id))
    .execute(database)
    .await?;
    let password_hash = Argon2::default()
        .hash_password(PASSWORD.as_bytes())?
        .to_string();
    for actor in ACTORS {
        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
            .bind(fixture.user_id(actor))
            .bind(fixture.email(actor))
            .bind(&password_hash)
            .execute(database)
            .await?;
        sqlx::query(
            "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(fixture.user_id(actor))
        .bind(fixture.tenant_of(actor))
        .bind(actor == Actor::Owner)
        .bind(actor.role_key())
        .execute(database)
        .await?;
    }
    Ok(())
}

/// A remoção dos tenants apaga recursos, taxas, memberships e auditoria em cascata; os
/// gatilhos de imutabilidade das taxas só recusam exclusões diretas.
async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    for user_id in fixture.user_ids {
        sqlx::query("DELETE FROM auth_sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(database)
            .await?;
    }
    sqlx::query("DELETE FROM tenants WHERE id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    for user_id in fixture.user_ids {
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(user_id)
            .execute(database)
            .await?;
    }
    Ok(())
}

/// Confere o status e devolve o corpo JSON (ou `Null` quando vazio).
async fn expect(response: Response, expected: StatusCode, context: &str) -> TestResult<Value> {
    let status = response.status();
    let text = response.text().await?;
    let body = if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text)?
    };
    if status != expected {
        return Err(format!("{context}: expected {expected}, got {status}: {body}").into());
    }
    Ok(body)
}

fn error_code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or_default()
}

fn id_of(body: &Value) -> TestResult<Uuid> {
    Ok(Uuid::parse_str(
        body["id"]
            .as_str()
            .ok_or_else(|| format!("missing id: {body}"))?,
    )?)
}

/// As chaves de um objeto da resposta, ordenadas, para comparar com o schema do contrato.
fn keys(body: &Value) -> Vec<String> {
    let mut keys: Vec<String> = body
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default();
    keys.sort();
    keys
}

const WORK_CENTER_KEYS: [&str; 7] = [
    "code",
    "created_at",
    "description",
    "id",
    "name",
    "status",
    "updated_at",
];

const MACHINE_KEYS: [&str; 8] = [
    "code",
    "created_at",
    "id",
    "name",
    "status",
    "updated_at",
    "work_center_code",
    "work_center_id",
];

#[tokio::test]
async fn production_manager_maintains_work_centers_and_machines() {
    run_with_server(|harness| Box::pin(work_centers_and_machines_flow(harness))).await;
}

/// US2 cenários 1–5, filtros, paginação, idempotência do status, FR-019 e auditoria.
async fn work_centers_and_machines_flow(harness: &Harness) -> TestResult<()> {
    let manager = Actor::ProductionManager;
    let center = harness
        .create(
            manager,
            "/work-centers",
            json!({
                "name": " Costura ",
                "code": " COST ",
                "description": "Linha principal",
                "tenant_id": harness.fixture.foreign_tenant_id
            }),
        )
        .await?;
    assert_eq!(keys(&center), WORK_CENTER_KEYS);
    assert_eq!(center["name"], "Costura");
    assert_eq!(center["code"], "COST");
    assert_eq!(center["status"], "active");
    let center_id = id_of(&center)?;
    let stored_tenant: Uuid =
        sqlx::query_scalar("SELECT tenant_id FROM resources_work_centers WHERE id = $1")
            .bind(center_id)
            .fetch_one(&harness.database)
            .await?;
    assert_eq!(stored_tenant, harness.fixture.tenant_id);

    let listed = expect(
        harness.get(manager, "/work-centers").await?,
        StatusCode::OK,
        "list work centers",
    )
    .await?;
    assert!(
        listed
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["id"] == center["id"]))
    );

    let machine = harness
        .create(
            manager,
            "/machines",
            json!({"name": "Reta industrial 01", "code": "RETA-01", "work_center_id": center_id}),
        )
        .await?;
    assert_eq!(keys(&machine), MACHINE_KEYS);
    assert_eq!(machine["status"], "active");
    assert_eq!(machine["work_center_id"], center["id"]);
    assert_eq!(machine["work_center_code"], "COST");
    let machine_id = id_of(&machine)?;

    let duplicate = expect(
        harness
            .post(
                manager,
                "/work-centers",
                json!({"name": "Outra costura", "code": "cost"}),
            )
            .await?,
        StatusCode::CONFLICT,
        "duplicate work center code",
    )
    .await?;
    assert_eq!(error_code(&duplicate), "duplicate_code");
    let duplicate_machine = expect(
        harness
            .post(
                manager,
                "/machines",
                json!({"name": "Outra", "code": " reta-01 ", "work_center_id": center_id}),
            )
            .await?,
        StatusCode::CONFLICT,
        "duplicate machine code",
    )
    .await?;
    assert_eq!(error_code(&duplicate_machine), "duplicate_code");

    let edited_center = expect(
        harness
            .put(
                manager,
                &format!("/work-centers/{center_id}"),
                json!({"name": "Costura fina", "code": "COST", "description": null}),
            )
            .await?,
        StatusCode::OK,
        "edit work center",
    )
    .await?;
    assert_eq!(edited_center["name"], "Costura fina");
    assert_eq!(edited_center["description"], Value::Null);
    let cutting = harness
        .create(
            manager,
            "/work-centers",
            json!({"name": "Corte", "code": "CORT"}),
        )
        .await?;
    let cutting_id = id_of(&cutting)?;
    let edited_machine = expect(
        harness
            .put(
                manager,
                &format!("/machines/{machine_id}"),
                json!({"name": "Reta 01", "code": "RETA-01", "work_center_id": cutting_id}),
            )
            .await?,
        StatusCode::OK,
        "move machine",
    )
    .await?;
    assert_eq!(edited_machine["work_center_code"], "CORT");

    for _ in 0..2 {
        let inactive = expect(
            harness
                .put(
                    manager,
                    &format!("/machines/{machine_id}/status"),
                    json!({"status": "inactive"}),
                )
                .await?,
            StatusCode::OK,
            "inactivate machine",
        )
        .await?;
        assert_eq!(inactive["status"], "inactive");
    }
    let readable = expect(
        harness
            .get(manager, &format!("/machines/{machine_id}"))
            .await?,
        StatusCode::OK,
        "inactive machine stays readable",
    )
    .await?;
    assert_eq!(readable["status"], "inactive");
    let reactivated = expect(
        harness
            .put(
                manager,
                &format!("/machines/{machine_id}/status"),
                json!({"status": "active"}),
            )
            .await?,
        StatusCode::OK,
        "reactivate machine",
    )
    .await?;
    assert_eq!(reactivated["status"], "active");

    expect(
        harness
            .put(
                manager,
                &format!("/work-centers/{center_id}/status"),
                json!({"status": "inactive"}),
            )
            .await?,
        StatusCode::OK,
        "inactivate work center",
    )
    .await?;
    let inactive_reference = expect(
        harness
            .post(
                manager,
                "/machines",
                json!({"name": "Overloque", "code": "OVER-01", "work_center_id": center_id}),
            )
            .await?,
        StatusCode::CONFLICT,
        "machine in inactive work center",
    )
    .await?;
    assert_eq!(error_code(&inactive_reference), "inactive_reference");
    let moved_to_inactive = expect(
        harness
            .put(
                manager,
                &format!("/machines/{machine_id}"),
                json!({"name": "Reta 01", "code": "RETA-01", "work_center_id": center_id}),
            )
            .await?,
        StatusCode::CONFLICT,
        "move machine to inactive work center",
    )
    .await?;
    assert_eq!(error_code(&moved_to_inactive), "inactive_reference");

    let active_centers = expect(
        harness
            .get(manager, "/work-centers?status=active&limit=10&offset=0")
            .await?,
        StatusCode::OK,
        "filter active work centers",
    )
    .await?;
    let active_codes: Vec<&str> = active_centers
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["code"].as_str())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(active_codes, ["CORT"]);
    let machines_in_cutting = expect(
        harness
            .get(manager, &format!("/machines?work_center_id={cutting_id}"))
            .await?,
        StatusCode::OK,
        "filter machines by work center",
    )
    .await?;
    assert_eq!(machines_in_cutting.as_array().map(Vec::len), Some(1));
    let second_page = expect(
        harness
            .get(manager, "/work-centers?limit=1&offset=1")
            .await?,
        StatusCode::OK,
        "second page of work centers",
    )
    .await?;
    assert_eq!(second_page.as_array().map(Vec::len), Some(1));
    for invalid in [
        "/work-centers?limit=101",
        "/work-centers?offset=10001",
        "/work-centers?status=archived",
        "/machines?work_center_id=not-a-uuid",
    ] {
        expect(
            harness.get(manager, invalid).await?,
            StatusCode::UNPROCESSABLE_ENTITY,
            invalid,
        )
        .await?;
    }
    for (body, context) in [
        (json!({"name": "", "code": "X"}), "empty name"),
        (json!({"name": "Corte", "code": ""}), "empty code"),
        (json!({"code": "X"}), "missing name"),
    ] {
        expect(
            harness.post(manager, "/work-centers", body).await?,
            StatusCode::UNPROCESSABLE_ENTITY,
            context,
        )
        .await?;
    }

    assert_eq!(
        harness.audit_actions(center_id).await?,
        [
            (
                "resources.work_center.created".to_owned(),
                "work_center".to_owned()
            ),
            (
                "resources.work_center.updated".to_owned(),
                "work_center".to_owned()
            ),
            (
                "resources.work_center.status_changed".to_owned(),
                "work_center".to_owned()
            ),
        ]
    );
    assert_eq!(
        harness.audit_actions(machine_id).await?,
        [
            ("resources.machine.created".to_owned(), "machine".to_owned()),
            ("resources.machine.updated".to_owned(), "machine".to_owned()),
            (
                "resources.machine.status_changed".to_owned(),
                "machine".to_owned()
            ),
            (
                "resources.machine.status_changed".to_owned(),
                "machine".to_owned()
            ),
        ]
    );
    Ok(())
}

#[tokio::test]
async fn work_center_and_machine_access_follows_roles_and_tenants() {
    run_with_server(|harness| Box::pin(work_center_access_flow(harness))).await;
}

async fn work_center_access_flow(harness: &Harness) -> TestResult<()> {
    let center = harness
        .create(
            Actor::ProductionManager,
            "/work-centers",
            json!({"name": "Costura", "code": "COST"}),
        )
        .await?;
    let center_id = id_of(&center)?;
    let machine = harness
        .create(
            Actor::ProductionManager,
            "/machines",
            json!({"name": "Reta", "code": "RETA-01", "work_center_id": center_id}),
        )
        .await?;
    let machine_id = id_of(&machine)?;

    for path in [
        "/work-centers".to_owned(),
        format!("/work-centers/{center_id}"),
        "/machines".to_owned(),
        format!("/machines/{machine_id}"),
    ] {
        expect(
            harness.get(Actor::Auditor, &path).await?,
            StatusCode::OK,
            &path,
        )
        .await?;
        expect(
            harness.get(Actor::CatalogManager, &path).await?,
            StatusCode::FORBIDDEN,
            &path,
        )
        .await?;
    }
    for actor in [
        Actor::Auditor,
        Actor::CatalogManager,
        Actor::InventoryManager,
    ] {
        expect(
            harness
                .post(
                    actor,
                    "/work-centers",
                    json!({"name": "Corte", "code": "CORT"}),
                )
                .await?,
            StatusCode::FORBIDDEN,
            "create work center without resources.manage",
        )
        .await?;
        expect(
            harness
                .put(
                    actor,
                    &format!("/machines/{machine_id}/status"),
                    json!({"status": "inactive"}),
                )
                .await?,
            StatusCode::FORBIDDEN,
            "machine status without resources.manage",
        )
        .await?;
        // 403 vem antes da validação do corpo (401 → 403 → 422 → 404 → 409).
        expect(
            harness
                .post(actor, "/machines", json!({"name": ""}))
                .await?,
            StatusCode::FORBIDDEN,
            "invalid body without permission",
        )
        .await?;
    }
    let unauthenticated = harness
        .client
        .get(harness.admin("/work-centers"))
        .send()
        .await?;
    expect(unauthenticated, StatusCode::UNAUTHORIZED, "no token").await?;

    let foreign_center = harness
        .create(
            Actor::ForeignManager,
            "/work-centers",
            json!({"name": "Costura B", "code": "COST"}),
        )
        .await?;
    let foreign_center_id = id_of(&foreign_center)?;
    let missing_id = Uuid::new_v4();
    for (method, suffix, body) in [
        ("GET", "", Value::Null),
        ("PUT", "", json!({"name": "X", "code": "X"})),
        ("PUT", "/status", json!({"status": "inactive"})),
    ] {
        let mut responses = Vec::new();
        for id in [foreign_center_id, missing_id] {
            let path = format!("/work-centers/{id}{suffix}");
            let response = if method == "GET" {
                harness.get(Actor::ProductionManager, &path).await?
            } else {
                harness
                    .put(Actor::ProductionManager, &path, body.clone())
                    .await?
            };
            responses.push(expect(response, StatusCode::NOT_FOUND, &path).await?);
        }
        assert_eq!(responses[0], responses[1], "{method} {suffix}");
    }
    let foreign_reference = expect(
        harness
            .post(
                Actor::ProductionManager,
                "/machines",
                json!({"name": "Reta", "code": "RETA-02", "work_center_id": foreign_center_id}),
            )
            .await?,
        StatusCode::NOT_FOUND,
        "machine in another tenant's work center",
    )
    .await?;
    assert_eq!(error_code(&foreign_reference), "not_found");
    Ok(())
}

const JOB_FUNCTION_KEYS: [&str; 5] = ["created_at", "id", "name", "status", "updated_at"];

const EMPLOYEE_KEYS: [&str; 8] = [
    "created_at",
    "id",
    "job_function_id",
    "job_function_name",
    "name",
    "registration_code",
    "status",
    "updated_at",
];

#[tokio::test]
async fn production_manager_maintains_job_functions_and_employees() {
    run_with_server(|harness| Box::pin(job_functions_and_employees_flow(harness))).await;
}

/// US3 cenários 1–5, conflitos refinados, D6 e auditoria sem dados pessoais.
async fn job_functions_and_employees_flow(harness: &Harness) -> TestResult<()> {
    let manager = Actor::ProductionManager;
    let function = harness
        .create(manager, "/job-functions", json!({"name": "Costureira"}))
        .await?;
    assert_eq!(keys(&function), JOB_FUNCTION_KEYS);
    assert_eq!(function["status"], "active");
    let function_id = id_of(&function)?;
    let duplicate_name = expect(
        harness
            .post(manager, "/job-functions", json!({"name": " COSTUREIRA "}))
            .await?,
        StatusCode::CONFLICT,
        "duplicate job function",
    )
    .await?;
    assert_eq!(error_code(&duplicate_name), "duplicate_name");

    let employee = harness
        .create(
            manager,
            "/employees",
            json!({
                "name": "Ana Souza",
                "registration_code": "M-001",
                "job_function_id": function_id,
                "cpf": "000.000.000-00",
                "tenant_id": harness.fixture.foreign_tenant_id
            }),
        )
        .await?;
    assert_eq!(keys(&employee), EMPLOYEE_KEYS);
    assert_eq!(employee["name"], "Ana Souza");
    assert_eq!(employee["registration_code"], "M-001");
    assert_eq!(employee["job_function_name"], "Costureira");
    assert_eq!(employee["status"], "active");
    let employee_id = id_of(&employee)?;
    let duplicate_registration = expect(
        harness
            .post(
                manager,
                "/employees",
                json!({"name": "Bia", "registration_code": "m-001", "job_function_id": function_id}),
            )
            .await?,
        StatusCode::CONFLICT,
        "duplicate registration code",
    )
    .await?;
    assert_eq!(
        error_code(&duplicate_registration),
        "duplicate_registration_code"
    );
    assert!(!duplicate_registration.to_string().contains("m-001"));
    assert!(!duplicate_registration.to_string().contains("Bia"));
    let without_registration = harness
        .create(
            manager,
            "/employees",
            json!({"name": "Caio", "registration_code": "  ", "job_function_id": function_id}),
        )
        .await?;
    assert_eq!(without_registration["registration_code"], Value::Null);

    let inactive = expect(
        harness
            .put(
                manager,
                &format!("/employees/{employee_id}/status"),
                json!({"status": "inactive"}),
            )
            .await?,
        StatusCode::OK,
        "inactivate employee",
    )
    .await?;
    assert_eq!(inactive["status"], "inactive");
    let readable = expect(
        harness
            .get(manager, &format!("/employees/{employee_id}"))
            .await?,
        StatusCode::OK,
        "inactive employee stays readable",
    )
    .await?;
    assert_eq!(readable["status"], "inactive");
    let inactive_list = expect(
        harness.get(manager, "/employees?status=inactive").await?,
        StatusCode::OK,
        "list inactive employees",
    )
    .await?;
    assert_eq!(inactive_list.as_array().map(Vec::len), Some(1));

    expect(
        harness
            .put(
                manager,
                &format!("/job-functions/{function_id}/status"),
                json!({"status": "inactive"}),
            )
            .await?,
        StatusCode::OK,
        "inactivate job function",
    )
    .await?;
    let unchanged = expect(
        harness
            .get(manager, &format!("/employees/{employee_id}"))
            .await?,
        StatusCode::OK,
        "employee keeps the inactive function",
    )
    .await?;
    assert_eq!(unchanged["job_function_id"], function["id"]);
    let inactive_reference = expect(
        harness
            .post(
                manager,
                "/employees",
                json!({"name": "Duda", "job_function_id": function_id}),
            )
            .await?,
        StatusCode::CONFLICT,
        "employee in inactive function",
    )
    .await?;
    assert_eq!(error_code(&inactive_reference), "inactive_reference");
    let kept = expect(
        harness
            .put(
                manager,
                &format!("/employees/{employee_id}"),
                json!({"name": "Ana S. Souza", "registration_code": "M-001", "job_function_id": function_id}),
            )
            .await?,
        StatusCode::OK,
        "edit employee keeping the inactive function",
    )
    .await?;
    assert_eq!(kept["name"], "Ana S. Souza");
    let renamed = expect(
        harness
            .put(
                manager,
                &format!("/job-functions/{function_id}"),
                json!({"name": "Costureira reta"}),
            )
            .await?,
        StatusCode::OK,
        "rename job function",
    )
    .await?;
    assert_eq!(renamed["name"], "Costureira reta");

    assert_eq!(
        harness.audit_actions(employee_id).await?,
        [
            (
                "resources.employee.created".to_owned(),
                "employee".to_owned()
            ),
            (
                "resources.employee.status_changed".to_owned(),
                "employee".to_owned()
            ),
            (
                "resources.employee.updated".to_owned(),
                "employee".to_owned()
            ),
        ]
    );
    assert_eq!(
        harness.audit_actions(function_id).await?,
        [
            (
                "resources.job_function.created".to_owned(),
                "job_function".to_owned()
            ),
            (
                "resources.job_function.status_changed".to_owned(),
                "job_function".to_owned()
            ),
            (
                "resources.job_function.updated".to_owned(),
                "job_function".to_owned()
            ),
        ]
    );
    let personal_data_in_audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE tenant_id = $1 \
         AND (reason IS NOT NULL OR audit_events::text ILIKE '%Ana%' OR audit_events::text ILIKE '%M-001%')",
    )
    .bind(harness.fixture.tenant_id)
    .fetch_one(&harness.database)
    .await?;
    assert_eq!(personal_data_in_audit, 0);
    Ok(())
}

#[tokio::test]
async fn employee_routes_require_employee_permissions() {
    run_with_server(|harness| Box::pin(employee_access_flow(harness))).await;
}

async fn employee_access_flow(harness: &Harness) -> TestResult<()> {
    let function = harness
        .create(
            Actor::ProductionManager,
            "/job-functions",
            json!({"name": "Cortador"}),
        )
        .await?;
    let function_id = id_of(&function)?;
    let employee = harness
        .create(
            Actor::ProductionManager,
            "/employees",
            json!({"name": "Rafael Lima", "registration_code": "R-77", "job_function_id": function_id}),
        )
        .await?;
    let employee_id = id_of(&employee)?;
    expect(
        harness
            .get(Actor::Owner, &format!("/employees/{employee_id}"))
            .await?,
        StatusCode::OK,
        "owner reads employees",
    )
    .await?;
    expect(
        harness.get(Actor::Auditor, "/job-functions").await?,
        StatusCode::OK,
        "auditor reads job functions",
    )
    .await?;
    for actor in [
        Actor::Auditor,
        Actor::CatalogManager,
        Actor::InventoryManager,
    ] {
        let employee_body = json!({"name": "X", "job_function_id": function_id});
        let responses = [
            harness.get(actor, "/employees").await?,
            harness
                .get(actor, &format!("/employees/{employee_id}"))
                .await?,
            harness
                .post(actor, "/employees", employee_body.clone())
                .await?,
            harness
                .put(actor, &format!("/employees/{employee_id}"), employee_body)
                .await?,
            harness
                .put(
                    actor,
                    &format!("/employees/{employee_id}/status"),
                    json!({"status": "inactive"}),
                )
                .await?,
            harness
                .post(actor, "/employees", json!({"bogus": true}))
                .await?,
        ];
        for response in responses {
            let body = expect(response, StatusCode::FORBIDDEN, "employee route").await?;
            assert_eq!(error_code(&body), "forbidden");
            let text = body.to_string();
            assert!(!text.contains("Rafael") && !text.contains("R-77"), "{text}");
        }
    }
    expect(
        harness
            .post(
                Actor::Auditor,
                "/job-functions",
                json!({"name": "Arremate"}),
            )
            .await?,
        StatusCode::FORBIDDEN,
        "auditor cannot create job functions",
    )
    .await?;
    expect(
        harness.get(Actor::CatalogManager, "/job-functions").await?,
        StatusCode::FORBIDDEN,
        "catalog manager cannot read job functions",
    )
    .await?;

    let foreign_function = harness
        .create(
            Actor::ForeignManager,
            "/job-functions",
            json!({"name": "Cortador"}),
        )
        .await?;
    let foreign_function_id = id_of(&foreign_function)?;
    let foreign_employee = harness
        .create(
            Actor::ForeignManager,
            "/employees",
            json!({"name": "Pessoa B", "job_function_id": foreign_function_id}),
        )
        .await?;
    let foreign_employee_id = id_of(&foreign_employee)?;
    let missing = Uuid::new_v4();
    for (foreign, suffix, body) in [
        (foreign_employee_id, "/employees/{id}", Value::Null),
        (
            foreign_employee_id,
            "/employees/{id}",
            json!({"name": "X", "job_function_id": function_id}),
        ),
        (
            foreign_employee_id,
            "/employees/{id}/status",
            json!({"status": "inactive"}),
        ),
        (foreign_function_id, "/job-functions/{id}", Value::Null),
        (
            foreign_function_id,
            "/job-functions/{id}",
            json!({"name": "X"}),
        ),
        (
            foreign_function_id,
            "/job-functions/{id}/status",
            json!({"status": "inactive"}),
        ),
    ] {
        let mut bodies = Vec::new();
        for id in [foreign, missing] {
            let path = suffix.replace("{id}", &id.to_string());
            let response = if body.is_null() {
                harness.get(Actor::ProductionManager, &path).await?
            } else {
                harness
                    .put(Actor::ProductionManager, &path, body.clone())
                    .await?
            };
            bodies.push(expect(response, StatusCode::NOT_FOUND, &path).await?);
        }
        assert_eq!(bodies[0], bodies[1], "{suffix}");
    }
    let foreign_reference = expect(
        harness
            .post(
                Actor::ProductionManager,
                "/employees",
                json!({"name": "Y", "job_function_id": foreign_function_id}),
            )
            .await?,
        StatusCode::NOT_FOUND,
        "employee with another tenant's job function",
    )
    .await?;
    assert_eq!(error_code(&foreign_reference), "not_found");
    Ok(())
}

const LABOR_RATE_KEYS: [&str; 9] = [
    "cancelled_at",
    "created_at",
    "currency",
    "effective_from",
    "hourly_rate",
    "id",
    "status",
    "time_unit",
    "work_center_id",
];

const MACHINE_RATE_KEYS: [&str; 12] = [
    "cancelled_at",
    "created_at",
    "currency",
    "depreciation_per_hour",
    "effective_from",
    "energy_per_hour",
    "hourly_rate",
    "id",
    "machine_id",
    "maintenance_per_hour",
    "status",
    "time_unit",
];

fn machine_rate_body(parts: (&str, &str, &str), effective_from: &str) -> Value {
    json!({
        "depreciation_per_hour": parts.0,
        "energy_per_hour": parts.1,
        "maintenance_per_hour": parts.2,
        "effective_from": effective_from
    })
}

async fn create_center_and_machine(harness: &Harness, code: &str) -> TestResult<(Uuid, Uuid)> {
    let center = harness
        .create(
            Actor::ProductionManager,
            "/work-centers",
            json!({"name": format!("Centro {code}"), "code": code}),
        )
        .await?;
    let center_id = id_of(&center)?;
    let machine = harness
        .create(
            Actor::ProductionManager,
            "/machines",
            json!({"name": format!("Máquina {code}"), "code": format!("{code}-M"), "work_center_id": center_id}),
        )
        .await?;
    Ok((center_id, id_of(&machine)?))
}

#[tokio::test]
async fn machine_rates_follow_effective_dates_and_keep_history() {
    run_with_server(|harness| Box::pin(machine_rates_flow(harness))).await;
}

/// US4 cenários 1–4 e 6 sobre taxas de máquina, idempotência, validação e auditoria.
async fn machine_rates_flow(harness: &Harness) -> TestResult<()> {
    let manager = Actor::ProductionManager;
    let (_center_id, machine_id) = create_center_and_machine(harness, "RETA").await?;
    let rates = format!("/machines/{machine_id}/rates");
    let past = harness.day(-30).await?;
    let first_key = Uuid::new_v4();
    let mut first_body = machine_rate_body(("5.00", "4", "3"), &past);
    first_body["hourly_rate"] = json!("999");
    let first = expect(
        harness
            .post_rate(manager, &rates, first_key, first_body.clone())
            .await?,
        StatusCode::CREATED,
        "first machine rate may start in the past",
    )
    .await?;
    assert_eq!(keys(&first), MACHINE_RATE_KEYS);
    assert_eq!(
        first["hourly_rate"], "12",
        "hourly_rate is the sum of the components"
    );
    assert_eq!(first["depreciation_per_hour"], "5");
    assert_eq!(first["currency"], "BRL");
    assert_eq!(first["time_unit"], "hour");
    assert_eq!(first["status"], "active");
    assert_eq!(first["effective_from"], past.as_str());
    assert_eq!(first["cancelled_at"], Value::Null);
    let first_id = id_of(&first)?;

    let adjustment_day = harness.day(60).await?;
    let adjustment = expect(
        harness
            .post_rate(
                manager,
                &rates,
                Uuid::new_v4(),
                machine_rate_body(("6", "5", "4"), &adjustment_day),
            )
            .await?,
        StatusCode::CREATED,
        "future adjustment",
    )
    .await?;
    assert_eq!(adjustment["hourly_rate"], "15");
    let adjustment_id = id_of(&adjustment)?;

    for (offset, expected) in [
        (-31, Value::Null),
        (30, first["id"].clone()),
        (60, adjustment["id"].clone()),
        (70, adjustment["id"].clone()),
    ] {
        let day = harness.day(offset).await?;
        let effective = expect(
            harness
                .get(manager, &format!("{rates}/effective?date={day}"))
                .await?,
            StatusCode::OK,
            "effective machine rate",
        )
        .await?;
        assert_eq!(keys(&effective), ["date", "rate"]);
        assert_eq!(effective["date"], day.as_str());
        if expected.is_null() {
            assert_eq!(effective["rate"], Value::Null, "no implicit zero rate");
        } else {
            assert_eq!(effective["rate"]["id"], expected, "{day}");
        }
    }

    for offset in [60, 59] {
        let day = harness.day(offset).await?;
        let overlap = expect(
            harness
                .post_rate(
                    manager,
                    &rates,
                    Uuid::new_v4(),
                    machine_rate_body(("1", "1", "1"), &day),
                )
                .await?,
            StatusCode::CONFLICT,
            "overlapping machine rate",
        )
        .await?;
        assert_eq!(error_code(&overlap), "rate_not_after_latest");
    }

    let replay = expect(
        harness
            .post_rate(manager, &rates, first_key, first_body)
            .await?,
        StatusCode::CREATED,
        "idempotent replay",
    )
    .await?;
    assert_eq!(replay, first);
    let reused = expect(
        harness
            .post_rate(
                manager,
                &rates,
                first_key,
                machine_rate_body(("5", "4", "3.5"), &past),
            )
            .await?,
        StatusCode::CONFLICT,
        "idempotency key reused",
    )
    .await?;
    assert_eq!(error_code(&reused), "idempotency_key_reused");

    let cancel_adjustment = format!("{rates}/{adjustment_id}/cancel");
    let cancelled = expect(
        harness
            .post(manager, &cancel_adjustment, Value::Null)
            .await?,
        StatusCode::OK,
        "cancel future rate",
    )
    .await?;
    assert_eq!(cancelled["status"], "cancelled");
    assert!(cancelled["cancelled_at"].is_string());
    assert_eq!(cancelled["hourly_rate"], "15");
    let repeated = expect(
        harness
            .post(manager, &cancel_adjustment, Value::Null)
            .await?,
        StatusCode::OK,
        "repeated cancellation",
    )
    .await?;
    assert_eq!(repeated, cancelled);
    let effective_cancel = expect(
        harness
            .post(manager, &format!("{rates}/{first_id}/cancel"), Value::Null)
            .await?,
        StatusCode::CONFLICT,
        "cancel effective rate",
    )
    .await?;
    assert_eq!(error_code(&effective_cancel), "rate_already_effective");
    let after_cancel_day = harness.day(70).await?;
    let after_cancel = expect(
        harness
            .get(
                manager,
                &format!("{rates}/effective?date={after_cancel_day}"),
            )
            .await?,
        StatusCode::OK,
        "effective after cancellation",
    )
    .await?;
    assert_eq!(after_cancel["rate"], first, "previous rate stays in effect");

    let history = expect(
        harness.get(manager, &rates).await?,
        StatusCode::OK,
        "machine rate history",
    )
    .await?;
    assert_eq!(
        history,
        json!([first, cancelled]),
        "history keeps both, the first unchanged"
    );
    let second_page = expect(
        harness
            .get(manager, &format!("{rates}?limit=1&offset=1"))
            .await?,
        StatusCode::OK,
        "machine rate history page",
    )
    .await?;
    assert_eq!(second_page, json!([cancelled]));
    expect(
        harness.get(manager, &format!("{rates}?limit=101")).await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "history page too large",
    )
    .await?;

    let future = harness.day(90).await?;
    for (label, key, body) in [
        (
            "missing Idempotency-Key",
            None,
            machine_rate_body(("1", "1", "1"), &future),
        ),
        (
            "invalid Idempotency-Key",
            Some("not-a-uuid"),
            machine_rate_body(("1", "1", "1"), &future),
        ),
        (
            "7 decimal places",
            Some("v4"),
            machine_rate_body(("1.0000001", "1", "1"), &future),
        ),
        (
            "negative component",
            Some("v4"),
            machine_rate_body(("-1", "1", "1"), &future),
        ),
        (
            "numeric component",
            Some("v4"),
            json!({"depreciation_per_hour": 1, "energy_per_hour": "1", "maintenance_per_hour": "1", "effective_from": future}),
        ),
        (
            "missing component",
            Some("v4"),
            json!({"depreciation_per_hour": "1", "energy_per_hour": "1", "effective_from": future}),
        ),
        (
            "impossible date",
            Some("v4"),
            machine_rate_body(("1", "1", "1"), "2027-02-30"),
        ),
    ] {
        let fresh = Uuid::new_v4().to_string();
        let key = key.map(|key| if key == "v4" { fresh.as_str() } else { key });
        expect(
            harness.post_with_key(manager, &rates, key, body).await?,
            StatusCode::UNPROCESSABLE_ENTITY,
            label,
        )
        .await?;
    }
    for query in ["", "?date=2027-13-01", "?date=01/02/2027"] {
        expect(
            harness
                .get(manager, &format!("{rates}/effective{query}"))
                .await?,
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid effective date",
        )
        .await?;
    }

    expect(
        harness
            .put(
                manager,
                &format!("/machines/{machine_id}/status"),
                json!({"status": "inactive"}),
            )
            .await?,
        StatusCode::OK,
        "inactivate machine",
    )
    .await?;
    let inactive = expect(
        harness
            .post_rate(
                manager,
                &rates,
                Uuid::new_v4(),
                machine_rate_body(("1", "1", "1"), &future),
            )
            .await?,
        StatusCode::CONFLICT,
        "rate for inactive machine",
    )
    .await?;
    assert_eq!(error_code(&inactive), "inactive_resource");

    assert_eq!(
        harness.audit_actions(first_id).await?,
        [(
            "resources.machine_rate.created".to_owned(),
            "machine_rate".to_owned()
        )]
    );
    assert_eq!(
        harness.audit_actions(adjustment_id).await?,
        [
            (
                "resources.machine_rate.created".to_owned(),
                "machine_rate".to_owned()
            ),
            (
                "resources.machine_rate.cancelled".to_owned(),
                "machine_rate".to_owned()
            ),
        ]
    );
    let stored: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM resources_machine_rates WHERE tenant_id = $1 AND machine_id = $2",
    )
    .bind(harness.fixture.tenant_id)
    .bind(machine_id)
    .fetch_one(&harness.database)
    .await?;
    assert_eq!(stored, 2, "rejected requests store nothing");
    Ok(())
}

#[tokio::test]
async fn labor_rates_follow_roles_tenants_and_today() {
    run_with_server(|harness| Box::pin(labor_rates_flow(harness))).await;
}

/// US4 cenário 5, `rate_before_today`, papéis e `404` idêntico entre tenants.
async fn labor_rates_flow(harness: &Harness) -> TestResult<()> {
    let manager = Actor::ProductionManager;
    let (center_id, _machine_id) = create_center_and_machine(harness, "COST").await?;
    let rates = format!("/work-centers/{center_id}/labor-rates");
    let start = harness.day(-10).await?;
    let rate = expect(
        harness
            .post_rate(
                manager,
                &rates,
                Uuid::new_v4(),
                json!({"hourly_rate": "18.50", "effective_from": start}),
            )
            .await?,
        StatusCode::CREATED,
        "labor rate",
    )
    .await?;
    assert_eq!(keys(&rate), LABOR_RATE_KEYS);
    assert_eq!(rate["hourly_rate"], "18.5");
    assert_eq!(rate["work_center_id"], center_id.to_string());
    let rate_id = id_of(&rate)?;
    let effective = expect(
        harness
            .get(manager, &format!("{rates}/effective?date={start}"))
            .await?,
        StatusCode::OK,
        "effective labor rate",
    )
    .await?;
    assert_eq!(effective["rate"], rate);

    let yesterday = harness.day(-1).await?;
    let before_today = expect(
        harness
            .post_rate(
                manager,
                &rates,
                Uuid::new_v4(),
                json!({"hourly_rate": "20", "effective_from": yesterday}),
            )
            .await?,
        StatusCode::CONFLICT,
        "adjustment before today",
    )
    .await?;
    assert_eq!(error_code(&before_today), "rate_before_today");
    let today = harness.day(0).await?;
    let today_rate = expect(
        harness
            .post_rate(
                manager,
                &rates,
                Uuid::new_v4(),
                json!({"hourly_rate": "0", "effective_from": today}),
            )
            .await?,
        StatusCode::CREATED,
        "explicit zero rate starting today",
    )
    .await?;
    assert_eq!(today_rate["hourly_rate"], "0");
    let started_today = expect(
        harness
            .post(
                manager,
                &format!("{rates}/{}/cancel", id_of(&today_rate)?),
                Value::Null,
            )
            .await?,
        StatusCode::CONFLICT,
        "rate starting today is already effective",
    )
    .await?;
    assert_eq!(error_code(&started_today), "rate_already_effective");

    let effective_path = format!("{rates}/effective?date={today}");
    for actor in [Actor::Owner, Actor::Auditor] {
        for path in [rates.as_str(), effective_path.as_str()] {
            expect(harness.get(actor, path).await?, StatusCode::OK, path).await?;
        }
    }
    for actor in [
        Actor::Auditor,
        Actor::CatalogManager,
        Actor::InventoryManager,
    ] {
        expect(
            harness
                .post_rate(
                    actor,
                    &rates,
                    Uuid::new_v4(),
                    json!({"hourly_rate": "1", "effective_from": harness.day(30).await?}),
                )
                .await?,
            StatusCode::FORBIDDEN,
            "add labor rate without permission",
        )
        .await?;
        expect(
            harness
                .post_with_key(actor, &rates, None, json!({"hourly_rate": "x"}))
                .await?,
            StatusCode::FORBIDDEN,
            "403 before 422",
        )
        .await?;
        expect(
            harness
                .post(actor, &format!("{rates}/{rate_id}/cancel"), Value::Null)
                .await?,
            StatusCode::FORBIDDEN,
            "cancel labor rate without permission",
        )
        .await?;
    }
    for actor in [Actor::CatalogManager, Actor::InventoryManager] {
        for path in [rates.as_str(), effective_path.as_str()] {
            expect(harness.get(actor, path).await?, StatusCode::FORBIDDEN, path).await?;
        }
    }

    // Uma taxa futura de outro centro do mesmo tenant: o rate_id não pertence a `center_id`.
    let (other_center, _) = create_center_and_machine(harness, "CORT").await?;
    let other_rate = expect(
        harness
            .post_rate(
                manager,
                &format!("/work-centers/{other_center}/labor-rates"),
                Uuid::new_v4(),
                json!({"hourly_rate": "10", "effective_from": harness.day(20).await?}),
            )
            .await?,
        StatusCode::CREATED,
        "other center rate",
    )
    .await?;
    let other_rate_id = id_of(&other_rate)?;
    let mut bodies = Vec::new();
    for id in [other_rate_id, Uuid::new_v4()] {
        let path = format!("{rates}/{id}/cancel");
        bodies.push(
            expect(
                harness.post(manager, &path, Value::Null).await?,
                StatusCode::NOT_FOUND,
                &path,
            )
            .await?,
        );
    }
    assert_eq!(
        bodies[0], bodies[1],
        "rate of another resource looks missing"
    );

    let foreign_body = json!({"hourly_rate": "1", "effective_from": harness.day(30).await?});
    let mut foreign_bodies = Vec::new();
    for id in [center_id, Uuid::new_v4()] {
        let base = format!("/work-centers/{id}/labor-rates");
        let mut responses = vec![
            harness.get(Actor::ForeignManager, &base).await?,
            harness
                .get(
                    Actor::ForeignManager,
                    &format!("{base}/effective?date={today}"),
                )
                .await?,
            harness
                .post_rate(
                    Actor::ForeignManager,
                    &base,
                    Uuid::new_v4(),
                    foreign_body.clone(),
                )
                .await?,
            harness
                .post(
                    Actor::ForeignManager,
                    &format!("{base}/{rate_id}/cancel"),
                    Value::Null,
                )
                .await?,
        ];
        let mut bodies = Vec::new();
        for response in responses.drain(..) {
            bodies.push(expect(response, StatusCode::NOT_FOUND, &base).await?);
        }
        foreign_bodies.push(bodies);
    }
    assert_eq!(
        foreign_bodies[0], foreign_bodies[1],
        "cross-tenant rate looks missing"
    );

    assert_eq!(
        harness.audit_actions(rate_id).await?,
        [(
            "resources.labor_rate.created".to_owned(),
            "labor_rate".to_owned()
        )]
    );
    Ok(())
}

#[tokio::test]
async fn concurrent_machine_rates_never_overlap() {
    run_with_server(|harness| Box::pin(concurrent_rates_flow(harness))).await;
}

/// SC-003: inclusões simultâneas no mesmo recurso são serializadas.
async fn concurrent_rates_flow(harness: &Harness) -> TestResult<()> {
    let token = harness.token(Actor::ProductionManager).await?;
    let (_, same_day_machine) = create_center_and_machine(harness, "SAME").await?;
    let same_day = harness.day(15).await?;
    let mut bodies = Vec::new();
    for _ in 0..8 {
        bodies.push(machine_rate_body(("1", "2", "3"), &same_day));
    }
    let statuses = concurrent_posts(harness, &token, same_day_machine, bodies).await?;
    let created = statuses
        .iter()
        .filter(|(status, _)| *status == StatusCode::CREATED)
        .count();
    assert_eq!(created, 1, "{statuses:?}");
    assert!(
        statuses
            .iter()
            .all(|(status, code)| *status == StatusCode::CREATED
                || (*status == StatusCode::CONFLICT && code == "rate_not_after_latest")),
        "{statuses:?}"
    );

    let (_, distinct_machine) = create_center_and_machine(harness, "DIST").await?;
    let mut days = Vec::new();
    for offset in 0..8 {
        days.push(harness.day(10 + offset).await?);
    }
    let bodies = days
        .iter()
        .map(|day| machine_rate_body(("1", "1", "1"), day))
        .collect();
    let statuses = concurrent_posts(harness, &token, distinct_machine, bodies).await?;
    let accepted: Vec<String> = sqlx::query_scalar(
        "SELECT to_char(effective_from, 'YYYY-MM-DD') FROM resources_machine_rates \
         WHERE tenant_id = $1 AND machine_id = $2 AND cancelled_at IS NULL \
         ORDER BY effective_from",
    )
    .bind(harness.fixture.tenant_id)
    .bind(distinct_machine)
    .fetch_all(&harness.database)
    .await?;
    let created = statuses
        .iter()
        .filter(|(status, _)| *status == StatusCode::CREATED)
        .count();
    assert!(!accepted.is_empty());
    assert_eq!(accepted.len(), created, "{statuses:?}");
    let mut unique = accepted.clone();
    unique.dedup();
    assert_eq!(unique, accepted, "no two active rates share a start");
    let latest = accepted.last().cloned().unwrap_or_default();
    for (day, (status, code)) in days.iter().zip(&statuses) {
        if *status != StatusCode::CREATED {
            assert_eq!(*status, StatusCode::CONFLICT);
            assert_eq!(code, "rate_not_after_latest");
            assert!(
                day <= &latest,
                "a rejected start must not be after an accepted one"
            );
        }
    }
    Ok(())
}

/// Dispara os corpos simultaneamente, com chaves distintas, e devolve `(status, código)`.
async fn concurrent_posts(
    harness: &Harness,
    token: &str,
    machine_id: Uuid,
    bodies: Vec<Value>,
) -> TestResult<Vec<(StatusCode, String)>> {
    let url = harness.admin(&format!("/machines/{machine_id}/rates"));
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(bodies.len()));
    let mut tasks = Vec::new();
    for body in bodies {
        let client = harness.client.clone();
        let url = url.clone();
        let token = token.to_owned();
        let barrier = barrier.clone();
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            let response = client
                .post(url)
                .bearer_auth(token)
                .header("Idempotency-Key", Uuid::new_v4().to_string())
                .json(&body)
                .send()
                .await?;
            let status = response.status();
            let body: Value = response.json().await?;
            Ok::<_, reqwest::Error>((status, error_code(&body).to_owned()))
        }));
    }
    let mut results = Vec::new();
    for task in tasks {
        results.push(task.await??);
    }
    Ok(results)
}

#[tokio::test]
async fn planning_reads_list_active_resources_without_personal_or_rate_data() {
    run_with_server(|harness| Box::pin(planning_reads_flow(harness))).await;
}

/// US5 cenário 1 e SC-004: leituras de planejamento filtradas, sem valor de taxa nem dado
/// pessoal de colaborador nas respostas de centros, máquinas e funções.
async fn planning_reads_flow(harness: &Harness) -> TestResult<()> {
    let manager = Actor::ProductionManager;
    let mut active_centers = Vec::new();
    for code in ["A1", "A2", "A3"] {
        let (center, _) = create_center_and_machine(harness, code).await?;
        active_centers.push(center);
    }
    let (inactive_center, inactive_machine) = create_center_and_machine(harness, "I1").await?;
    let function = harness
        .create(manager, "/job-functions", json!({"name": "Costureira"}))
        .await?;
    harness
        .create(manager, "/job-functions", json!({"name": "Arremate"}))
        .await?;
    let inactive_function = harness
        .create(manager, "/job-functions", json!({"name": "Bordadeira"}))
        .await?;
    harness
        .create(
            manager,
            "/employees",
            json!({"name": "Ana Souza", "registration_code": "M-001", "job_function_id": function["id"]}),
        )
        .await?;
    harness
        .post_rate(
            manager,
            &format!("/machines/{inactive_machine}/rates"),
            Uuid::new_v4(),
            machine_rate_body(("5", "4", "3"), &harness.day(-5).await?),
        )
        .await?;
    for path in [
        format!("/machines/{inactive_machine}/status"),
        format!("/work-centers/{inactive_center}/status"),
        format!("/job-functions/{}/status", id_of(&inactive_function)?),
    ] {
        expect(
            harness
                .put(manager, &path, json!({"status": "inactive"}))
                .await?,
            StatusCode::OK,
            &path,
        )
        .await?;
    }

    let mut bodies = Vec::new();
    for (path, expected_active) in [
        ("/work-centers?status=active", 3),
        ("/machines?status=active", 3),
        ("/job-functions?status=active", 2),
    ] {
        let listed = expect(
            harness.get(Actor::Auditor, path).await?,
            StatusCode::OK,
            path,
        )
        .await?;
        let items = listed.as_array().ok_or("list must be an array")?;
        assert_eq!(items.len(), expected_active, "{path}");
        assert!(
            items.iter().all(|item| item["status"] == "active"),
            "{path}"
        );
        let page = expect(
            harness
                .get(Actor::Auditor, &format!("{path}&limit=1&offset=1"))
                .await?,
            StatusCode::OK,
            path,
        )
        .await?;
        assert_eq!(page.as_array().map(Vec::len), Some(1), "{path} page");
        assert_eq!(page[0], items[1], "{path} page follows the list order");
        expect(
            harness
                .get(Actor::Auditor, &format!("{path}&limit=101"))
                .await?,
            StatusCode::UNPROCESSABLE_ENTITY,
            "page limit",
        )
        .await?;
        bodies.push(listed);
    }
    for path in [
        "/work-centers?status=inactive".to_owned(),
        "/machines?status=inactive".to_owned(),
        format!("/work-centers/{inactive_center}"),
        format!("/machines/{inactive_machine}"),
        format!("/job-functions/{}", id_of(&function)?),
    ] {
        bodies.push(
            expect(
                harness.get(Actor::Auditor, &path).await?,
                StatusCode::OK,
                &path,
            )
            .await?,
        );
    }
    let forbidden = [
        "hourly_rate",
        "depreciation_per_hour",
        "energy_per_hour",
        "maintenance_per_hour",
        "rate",
        "rates",
        "registration_code",
        "employees",
        "employee",
        "Ana Souza",
        "M-001",
    ];
    for body in &bodies {
        let text = body.to_string();
        for field in forbidden {
            assert!(
                !text.contains(&format!("\"{field}\"")) && !text.contains(field),
                "{field} leaked in {text}"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn every_resource_path_hides_other_tenants() {
    run_with_server(|harness| Box::pin(cross_tenant_matrix_flow(harness))).await;
}

/// SC-005: cada operação com ID dos 18 caminhos responde a um ID do tenant B exatamente como
/// a um ID inexistente, inclusive com o proprietário (todas as permissões) do tenant A.
async fn cross_tenant_matrix_flow(harness: &Harness) -> TestResult<()> {
    let foreign = Actor::ForeignManager;
    let center = harness
        .create(
            foreign,
            "/work-centers",
            json!({"name": "Costura B", "code": "COST"}),
        )
        .await?;
    let center_id = id_of(&center)?;
    let machine = harness
        .create(
            foreign,
            "/machines",
            json!({"name": "Reta B", "code": "RETA-B", "work_center_id": center_id}),
        )
        .await?;
    let machine_id = id_of(&machine)?;
    let function = harness
        .create(foreign, "/job-functions", json!({"name": "Costureira B"}))
        .await?;
    let function_id = id_of(&function)?;
    let employee = harness
        .create(
            foreign,
            "/employees",
            json!({"name": "Bia", "job_function_id": function_id}),
        )
        .await?;
    let employee_id = id_of(&employee)?;
    let future = harness.day(30).await?;
    let labor_rate = expect(
        harness
            .post_rate(
                foreign,
                &format!("/work-centers/{center_id}/labor-rates"),
                Uuid::new_v4(),
                json!({"hourly_rate": "10", "effective_from": future}),
            )
            .await?,
        StatusCode::CREATED,
        "foreign labor rate",
    )
    .await?;
    let machine_rate = expect(
        harness
            .post_rate(
                foreign,
                &format!("/machines/{machine_id}/rates"),
                Uuid::new_v4(),
                machine_rate_body(("1", "1", "1"), &future),
            )
            .await?,
        StatusCode::CREATED,
        "foreign machine rate",
    )
    .await?;
    let labor_rate_id = id_of(&labor_rate)?;
    let machine_rate_id = id_of(&machine_rate)?;

    // Recursos próprios do tenant A, para cancelar uma taxa do tenant B por um recurso válido.
    let (own_center, own_machine) = create_center_and_machine(harness, "OWN").await?;
    let today = harness.day(0).await?;

    // (método, caminho com IDs do tenant B, caminho com IDs inexistentes, corpo)
    let missing = Uuid::new_v4();
    let pair = |template: &str, foreign_ids: &[Uuid], missing_ids: &[Uuid]| {
        let fill = |ids: &[Uuid]| {
            ids.iter().fold(template.to_owned(), |path, id| {
                path.replacen("{}", &id.to_string(), 1)
            })
        };
        (fill(foreign_ids), fill(missing_ids))
    };
    let center_body = json!({"name": "X", "code": "X"});
    let machine_body = json!({"name": "X", "code": "X", "work_center_id": own_center});
    let function_body = json!({"name": "X"});
    let employee_body = json!({"name": "X", "job_function_id": function_id});
    let status_body = json!({"status": "inactive"});
    let labor_body = json!({"hourly_rate": "1", "effective_from": future});
    let machine_rate_request = machine_rate_body(("1", "1", "1"), &future);
    let effective_query = format!("/effective?date={today}");
    let cases: Vec<(&str, (String, String), Value)> = vec![
        (
            "GET",
            pair("/work-centers/{}", &[center_id], &[missing]),
            Value::Null,
        ),
        (
            "PUT",
            pair("/work-centers/{}", &[center_id], &[missing]),
            center_body,
        ),
        (
            "PUT",
            pair("/work-centers/{}/status", &[center_id], &[missing]),
            status_body.clone(),
        ),
        (
            "GET",
            pair("/work-centers/{}/labor-rates", &[center_id], &[missing]),
            Value::Null,
        ),
        (
            "POST",
            pair("/work-centers/{}/labor-rates", &[center_id], &[missing]),
            labor_body,
        ),
        (
            "GET",
            pair(
                &format!("/work-centers/{{}}/labor-rates{effective_query}"),
                &[center_id],
                &[missing],
            ),
            Value::Null,
        ),
        (
            "POST",
            pair(
                "/work-centers/{}/labor-rates/{}/cancel",
                &[center_id, labor_rate_id],
                &[missing, missing],
            ),
            Value::Null,
        ),
        (
            "POST",
            pair(
                "/work-centers/{}/labor-rates/{}/cancel",
                &[own_center, labor_rate_id],
                &[own_center, missing],
            ),
            Value::Null,
        ),
        (
            "GET",
            pair("/machines/{}", &[machine_id], &[missing]),
            Value::Null,
        ),
        (
            "PUT",
            pair("/machines/{}", &[machine_id], &[missing]),
            machine_body,
        ),
        (
            "PUT",
            pair("/machines/{}/status", &[machine_id], &[missing]),
            status_body.clone(),
        ),
        (
            "GET",
            pair("/machines/{}/rates", &[machine_id], &[missing]),
            Value::Null,
        ),
        (
            "POST",
            pair("/machines/{}/rates", &[machine_id], &[missing]),
            machine_rate_request,
        ),
        (
            "GET",
            pair(
                &format!("/machines/{{}}/rates{effective_query}"),
                &[machine_id],
                &[missing],
            ),
            Value::Null,
        ),
        (
            "POST",
            pair(
                "/machines/{}/rates/{}/cancel",
                &[machine_id, machine_rate_id],
                &[missing, missing],
            ),
            Value::Null,
        ),
        (
            "POST",
            pair(
                "/machines/{}/rates/{}/cancel",
                &[own_machine, machine_rate_id],
                &[own_machine, missing],
            ),
            Value::Null,
        ),
        (
            "GET",
            pair("/job-functions/{}", &[function_id], &[missing]),
            Value::Null,
        ),
        (
            "PUT",
            pair("/job-functions/{}", &[function_id], &[missing]),
            function_body,
        ),
        (
            "PUT",
            pair("/job-functions/{}/status", &[function_id], &[missing]),
            status_body.clone(),
        ),
        (
            "GET",
            pair("/employees/{}", &[employee_id], &[missing]),
            Value::Null,
        ),
        (
            "PUT",
            pair("/employees/{}", &[employee_id], &[missing]),
            employee_body,
        ),
        (
            "PUT",
            pair("/employees/{}/status", &[employee_id], &[missing]),
            status_body,
        ),
        (
            "POST",
            ("/machines".to_owned(), "/machines".to_owned()),
            json!({"name": "Ref", "code": "REF-1", "work_center_id": center_id}),
        ),
        (
            "POST",
            ("/employees".to_owned(), "/employees".to_owned()),
            json!({"name": "Ref", "job_function_id": function_id}),
        ),
    ];
    for (method, (foreign_path, missing_path), body) in cases {
        let mut observed = Vec::new();
        for (index, path) in [foreign_path.as_str(), missing_path.as_str()]
            .into_iter()
            .enumerate()
        {
            let body = if index == 1 && path == "/machines" {
                json!({"name": "Ref", "code": "REF-1", "work_center_id": missing})
            } else if index == 1 && path == "/employees" {
                json!({"name": "Ref", "job_function_id": missing})
            } else {
                body.clone()
            };
            let response = match method {
                "GET" => harness.get(Actor::Owner, path).await?,
                "PUT" => harness.put(Actor::Owner, path, body).await?,
                _ if path.ends_with("/labor-rates") || path.ends_with("/rates") => {
                    harness
                        .post_rate(Actor::Owner, path, Uuid::new_v4(), body)
                        .await?
                }
                _ => harness.post(Actor::Owner, path, body).await?,
            };
            let status = response.status();
            let text = response.text().await?;
            observed.push((status, text));
        }
        assert_eq!(
            observed[0].0,
            StatusCode::NOT_FOUND,
            "{method} {foreign_path}: {observed:?}"
        );
        assert_eq!(observed[0], observed[1], "{method} {foreign_path}");
    }

    // Nada do tenant B foi alterado nem cancelado.
    let foreign_rates: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT to_char(cancelled_at, 'YYYY') FROM resources_labor_rates WHERE tenant_id = $1 \
         UNION ALL SELECT to_char(cancelled_at, 'YYYY') FROM resources_machine_rates WHERE tenant_id = $1",
    )
    .bind(harness.fixture.foreign_tenant_id)
    .fetch_all(&harness.database)
    .await?;
    assert_eq!(foreign_rates, [None, None]);
    let foreign_statuses: Vec<String> = sqlx::query_scalar(
        "SELECT status FROM resources_work_centers WHERE tenant_id = $1 \
         UNION ALL SELECT status FROM resources_machines WHERE tenant_id = $1 \
         UNION ALL SELECT status FROM resources_job_functions WHERE tenant_id = $1 \
         UNION ALL SELECT status FROM resources_employees WHERE tenant_id = $1",
    )
    .bind(harness.fixture.foreign_tenant_id)
    .fetch_all(&harness.database)
    .await?;
    assert_eq!(foreign_statuses, ["active", "active", "active", "active"]);
    Ok(())
}
