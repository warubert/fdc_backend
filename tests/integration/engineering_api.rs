//! Ficha técnica e roteiro versionados por variante (Ciclo 18, ADR-021): HTTP + PostgreSQL.
//!
//! Pré-requisitos: PostgreSQL do `compose.yaml` e a base dedicada `fdc_backend_test`, com as
//! variáveis de ambiente da aplicação (ver README).
//!
//! ```bash
//! TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
//! DATABASE_URL=$TEST_DATABASE_URL cargo test --locked --test engineering_api
//! ```
//!
//! Cada teste cria dois tenants e um usuário por papel, com identificadores exclusivos, monta
//! variantes, materiais, centros e máquinas pelas APIs existentes e remove tudo ao final (ver
//! `cleanup_fixture`).

use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::{AppConfig, Secret},
};
use reqwest::{Client, Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{collections::HashMap, env, error::Error, future::Future, pin::Pin, sync::Mutex};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;
type FlowFuture<'a> = Pin<Box<dyn Future<Output = TestResult<()>> + Send + 'a>>;

const PASSWORD: &str = "engineering-test-password-123";

/// Papéis do fixture. `ForeignOwner` é o proprietário do tenant B.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Actor {
    Owner,
    ProductionManager,
    Auditor,
    CatalogManager,
    MaterialsManager,
    ForeignOwner,
}

const ACTORS: [Actor; 6] = [
    Actor::Owner,
    Actor::ProductionManager,
    Actor::Auditor,
    Actor::CatalogManager,
    Actor::MaterialsManager,
    Actor::ForeignOwner,
];

impl Actor {
    const fn role_key(self) -> &'static str {
        match self {
            Self::Owner | Self::ForeignOwner => "owner",
            Self::ProductionManager => "production_manager",
            Self::Auditor => "auditor",
            Self::CatalogManager => "catalog_manager",
            Self::MaterialsManager => "materials_manager",
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Owner => 0,
            Self::ProductionManager => 1,
            Self::Auditor => 2,
            Self::CatalogManager => 3,
            Self::MaterialsManager => 4,
            Self::ForeignOwner => 5,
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
                    "engineering-{}-{}-{suffix}@example.test",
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
        if actor == Actor::ForeignOwner {
            self.foreign_tenant_id
        } else {
            self.tenant_id
        }
    }
}

/// Cadastros de referência montados pelas APIs existentes de Catalog, Materials e Resources.
struct World {
    /// Produto das variantes M, G e P (tenant A).
    product: Uuid,
    /// Variantes M e G do mesmo produto e uma variante arquivada (tenant A).
    variant_m: Uuid,
    variant_g: Uuid,
    variant_archived: Uuid,
    /// Malha (base `m`, conversão `cm`), linha (base `g`), tag (base `unit`) e um material
    /// inativo (base `unit`).
    malha: Uuid,
    linha: Uuid,
    tag: Uuid,
    inactive_material: Uuid,
    /// Centros `CORTE`, `COST` e `ACAB` ativos e um centro inativo.
    corte: Uuid,
    cost: Uuid,
    acab: Uuid,
    inactive_center: Uuid,
    /// `RETA-01` em `COST`; `OVER-01` em `CORTE` (outro centro).
    reta: Uuid,
    overlock: Uuid,
    /// Referências equivalentes do tenant B.
    foreign_variant: Uuid,
    foreign_material: Uuid,
    foreign_center: Uuid,
    foreign_machine: Uuid,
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

    /// Requisição autenticada a um caminho absoluto da API (`/api/v1/...`).
    async fn send(
        &self,
        actor: Actor,
        method: Method,
        path: &str,
        idempotency_key: Option<Uuid>,
        body: Option<Value>,
    ) -> TestResult<Response> {
        let token = self.token(actor).await?;
        let mut request = self
            .client
            .request(method, format!("{}{path}", self.url))
            .bearer_auth(token);
        if let Some(key) = idempotency_key {
            request = request.header("Idempotency-Key", key.to_string());
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        Ok(request.send().await?)
    }

    /// Requisição a uma rota de Engineering (`/api/v1/admin/engineering{path}`).
    async fn eng(
        &self,
        actor: Actor,
        method: Method,
        path: &str,
        idempotency_key: Option<Uuid>,
        body: Option<Value>,
    ) -> TestResult<Response> {
        self.send(
            actor,
            method,
            &format!("/api/v1/admin/engineering{path}"),
            idempotency_key,
            body,
        )
        .await
    }

    /// Cria um cadastro de apoio por uma API existente e devolve o `id` da resposta `201`.
    async fn create_reference(&self, actor: Actor, path: &str, body: Value) -> TestResult<Uuid> {
        let response = self
            .send(actor, Method::POST, path, None, Some(body))
            .await?;
        let body = expect(response, StatusCode::CREATED, path).await?;
        id_of(&body)
    }

    /// Executa um comando de apoio que não cria recurso e exige `2xx`.
    async fn command(
        &self,
        actor: Actor,
        method: Method,
        path: &str,
        body: Value,
    ) -> TestResult<()> {
        let response = self.send(actor, method, path, None, Some(body)).await?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await?;
            return Err(format!("{path} returned {status}: {text}").into());
        }
        Ok(())
    }

    /// Cria uma versão (rascunho) e exige `201`.
    async fn create_version(
        &self,
        actor: Actor,
        variant_id: Uuid,
        body: Value,
    ) -> TestResult<Value> {
        let response = self
            .eng(
                actor,
                Method::POST,
                &format!("/variants/{variant_id}/specification-versions"),
                Some(Uuid::new_v4()),
                Some(body),
            )
            .await?;
        expect(response, StatusCode::CREATED, "create version").await
    }

    /// Substitui o conteúdo de um rascunho e devolve a resposta sem conferir o status.
    async fn put_content(
        &self,
        actor: Actor,
        version_id: Uuid,
        body: Value,
    ) -> TestResult<Response> {
        self.eng(
            actor,
            Method::PUT,
            &format!("/specification-versions/{version_id}"),
            None,
            Some(body),
        )
        .await
    }

    async fn approve(&self, actor: Actor, version_id: Uuid, revision: i64) -> TestResult<Response> {
        self.eng(
            actor,
            Method::POST,
            &format!("/specification-versions/{version_id}/approve"),
            None,
            Some(json!({"revision": revision})),
        )
        .await
    }

    async fn obsolete(&self, actor: Actor, version_id: Uuid) -> TestResult<Response> {
        self.eng(
            actor,
            Method::POST,
            &format!("/specification-versions/{version_id}/obsolete"),
            None,
            None,
        )
        .await
    }

    async fn get_version(&self, actor: Actor, version_id: Uuid) -> TestResult<Response> {
        self.eng(
            actor,
            Method::GET,
            &format!("/specification-versions/{version_id}"),
            None,
            None,
        )
        .await
    }

    /// Eventos de auditoria de uma entidade, em ordem de gravação.
    async fn audit_actions(&self, entity_id: Uuid) -> TestResult<Vec<String>> {
        Ok(sqlx::query_scalar(
            "SELECT action FROM audit_events \
             WHERE tenant_id = $1 AND entity_id = $2 AND entity_type = 'specification_version' \
             ORDER BY occurred_at, id",
        )
        .bind(self.fixture.tenant_id)
        .bind(entity_id)
        .fetch_all(&self.database)
        .await?)
    }

    /// Monta os cadastros de referência dos dois tenants pelas APIs existentes.
    async fn world(&self) -> TestResult<World> {
        let owner = Actor::Owner;
        let product = self
            .create_reference(
                owner,
                "/api/v1/admin/catalog/products",
                json!({"name": "Camiseta básica"}),
            )
            .await?;
        let variant = |sku: &str, size: &str| {
            json!({"sku": format!("{sku}-{}", Uuid::new_v4().simple()),
                   "options": [{"name": "Tamanho", "value": size}]})
        };
        let variants_path = format!("/api/v1/admin/catalog/products/{product}/variants");
        let variant_m = self
            .create_reference(owner, &variants_path, variant("CAM-M", "M"))
            .await?;
        let variant_g = self
            .create_reference(owner, &variants_path, variant("CAM-G", "G"))
            .await?;
        let variant_archived = self
            .create_reference(owner, &variants_path, variant("CAM-P", "P"))
            .await?;
        self.command(
            owner,
            Method::POST,
            &format!("/api/v1/admin/catalog/variants/{variant_archived}/archive"),
            json!({}),
        )
        .await?;

        let category = self
            .create_reference(
                owner,
                "/api/v1/admin/materials/categories",
                json!({"name": "Aviamentos"}),
            )
            .await?;
        let material = |name: &str, base_unit: &str| json!({"name": name, "category_id": category, "base_unit": base_unit});
        let malha = self
            .create_reference(
                owner,
                "/api/v1/admin/materials",
                material("Malha algodão", "m"),
            )
            .await?;
        let conversions = format!("/api/v1/admin/materials/{malha}/conversions");
        let response = self
            .send(
                owner,
                Method::POST,
                &conversions,
                None,
                Some(json!({"unit_code": "cm"})),
            )
            .await?;
        expect(response, StatusCode::CREATED, &conversions).await?;
        let linha = self
            .create_reference(owner, "/api/v1/admin/materials", material("Linha", "g"))
            .await?;
        let tag = self
            .create_reference(
                owner,
                "/api/v1/admin/materials",
                material("Tag de papel", "unit"),
            )
            .await?;
        let inactive_material = self
            .create_reference(
                owner,
                "/api/v1/admin/materials",
                material("Botão descontinuado", "unit"),
            )
            .await?;
        self.command(
            owner,
            Method::PUT,
            &format!("/api/v1/admin/materials/{inactive_material}/status"),
            json!({"status": "inactive"}),
        )
        .await?;

        let center = |name: &str, code: &str| json!({"name": name, "code": code});
        let centers = "/api/v1/admin/resources/work-centers";
        let corte = self
            .create_reference(owner, centers, center("Corte", "CORTE"))
            .await?;
        let cost = self
            .create_reference(owner, centers, center("Costura", "COST"))
            .await?;
        let acab = self
            .create_reference(owner, centers, center("Acabamento", "ACAB"))
            .await?;
        let inactive_center = self
            .create_reference(owner, centers, center("Bordado", "BORD"))
            .await?;
        self.command(
            owner,
            Method::PUT,
            &format!("{centers}/{inactive_center}/status"),
            json!({"status": "inactive"}),
        )
        .await?;
        let machines = "/api/v1/admin/resources/machines";
        let reta = self
            .create_reference(
                owner,
                machines,
                json!({"name": "Reta industrial", "code": "RETA-01", "work_center_id": cost}),
            )
            .await?;
        let overlock = self
            .create_reference(
                owner,
                machines,
                json!({"name": "Overlock", "code": "OVER-01", "work_center_id": corte}),
            )
            .await?;

        let foreign = Actor::ForeignOwner;
        let foreign_product = self
            .create_reference(
                foreign,
                "/api/v1/admin/catalog/products",
                json!({"name": "Produto B"}),
            )
            .await?;
        let foreign_variant = self
            .create_reference(
                foreign,
                &format!("/api/v1/admin/catalog/products/{foreign_product}/variants"),
                variant("B-M", "M"),
            )
            .await?;
        let foreign_category = self
            .create_reference(
                foreign,
                "/api/v1/admin/materials/categories",
                json!({"name": "Tecidos B"}),
            )
            .await?;
        let foreign_material = self
            .create_reference(
                foreign,
                "/api/v1/admin/materials",
                json!({"name": "Malha B", "category_id": foreign_category, "base_unit": "m"}),
            )
            .await?;
        let foreign_center = self
            .create_reference(foreign, centers, center("Costura B", "COST"))
            .await?;
        let foreign_machine = self
            .create_reference(
                foreign,
                machines,
                json!({"name": "Reta B", "code": "RETA-01", "work_center_id": foreign_center}),
            )
            .await?;
        Ok(World {
            product,
            variant_m,
            variant_g,
            variant_archived,
            malha,
            linha,
            tag,
            inactive_material,
            corte,
            cost,
            acab,
            inactive_center,
            reta,
            overlock,
            foreign_variant,
            foreign_material,
            foreign_center,
            foreign_machine,
        })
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
                panic!("engineering fixture setup failed: {error}; cleanup failed: {cleanup_error}")
            });
        panic!("engineering fixture must be inserted: {error}");
    }

    let result = serve(database.clone(), fixture, flow).await;
    let (fixture, result) = match result {
        Ok(pair) => pair,
        Err(error) => panic!("engineering server could not start: {error}"),
    };
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("engineering fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("engineering HTTP flow failed: {error}"));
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
        "INSERT INTO tenants (id, name, slug) \
         VALUES ($1, 'Engineering A', $2), ($3, 'Engineering B', $4)",
    )
    .bind(fixture.tenant_id)
    .bind(format!("engineering-a-{}", fixture.tenant_id))
    .bind(fixture.foreign_tenant_id)
    .bind(format!("engineering-b-{}", fixture.foreign_tenant_id))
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
        .bind(matches!(actor, Actor::Owner | Actor::ForeignOwner))
        .bind(actor.role_key())
        .execute(database)
        .await?;
    }
    Ok(())
}

/// Remove os dados dos dois tenants. A remoção do tenant apaga em cascata insumos, estoque,
/// compras e fichas técnicas (migration 0024), então a limpeza só remove as sessões, os
/// tenants e os usuários do teste.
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

/// Confere status e código de erro refinado.
async fn expect_error(
    response: Response,
    expected: StatusCode,
    code: &str,
    context: &str,
) -> TestResult<Value> {
    let body = expect(response, expected, context).await?;
    if error_code(&body) != code {
        return Err(format!("{context}: expected code {code}, got {body}").into());
    }
    Ok(body)
}

fn error_code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or_default()
}

/// `id` da resposta; o detalhe de material traz o id em `material.id`.
fn id_of(body: &Value) -> TestResult<Uuid> {
    Ok(Uuid::parse_str(
        body["id"]
            .as_str()
            .or_else(|| body["material"]["id"].as_str())
            .ok_or_else(|| format!("missing id: {body}"))?,
    )?)
}

fn revision_of(body: &Value) -> TestResult<i64> {
    body["revision"]
        .as_i64()
        .ok_or_else(|| format!("missing revision: {body}").into())
}

fn item(material_id: Uuid, kind: &str, quantity: &str, unit: &str, loss: &str) -> Value {
    json!({
        "material_id": material_id,
        "kind": kind,
        "quantity": quantity,
        "unit": unit,
        "planned_loss_percent": loss
    })
}

fn operation(
    sequence: i64,
    name: &str,
    work_center_id: Uuid,
    machine_id: Option<Uuid>,
    setup_minutes: &str,
    run_minutes_per_unit: &str,
) -> Value {
    json!({
        "sequence": sequence,
        "name": name,
        "work_center_id": work_center_id,
        "machine_id": machine_id,
        "setup_minutes": setup_minutes,
        "run_minutes_per_unit": run_minutes_per_unit
    })
}

/// Conteúdo típico da camiseta M: malha, linha e tag; corte, costura (com máquina) e
/// acabamento.
fn standard_content(world: &World, revision: i64) -> Value {
    json!({
        "revision": revision,
        "notes": "Camiseta M",
        "items": [
            item(world.malha, "direct_material", "1.25", "m", "5"),
            item(world.linha, "direct_material", "12.5", "g", "2.5"),
            item(world.tag, "packaging", "1", "unit", "0"),
        ],
        "operations": [
            operation(30, "Acabamento", world.acab, None, "0", "1.5"),
            operation(10, "Corte", world.corte, None, "15", "0.75"),
            operation(20, "Costura", world.cost, Some(world.reta), "10", "4.25"),
        ]
    })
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

/// Cria um rascunho vazio e devolve `(id, revision)`.
async fn empty_draft(harness: &Harness, actor: Actor, variant_id: Uuid) -> TestResult<(Uuid, i64)> {
    let body = harness.create_version(actor, variant_id, json!({})).await?;
    Ok((id_of(&body)?, revision_of(&body)?))
}

/// Campos que nunca podem aparecer nas respostas de Engineering (custo, valor ou taxa).
fn assert_no_financial_fields(body: &Value) -> TestResult<()> {
    let text = body.to_string();
    for forbidden in ["cost", "value", "rate", "price", "margin", "amount"] {
        if text.contains(&format!("\"{forbidden}")) || text.contains(&format!("_{forbidden}\"")) {
            return Err(format!("response exposes a {forbidden} field: {body}").into());
        }
    }
    Ok(())
}

const VERSION_KEYS: [&str; 16] = [
    "approved_at",
    "approved_by",
    "created_at",
    "created_by",
    "id",
    "items",
    "notes",
    "obsoleted_at",
    "obsoleted_by",
    "operations",
    "origin",
    "revision",
    "source_version_id",
    "status",
    "variant_id",
    "version_number",
];

#[tokio::test]
async fn us2_production_manager_builds_and_approves_a_variant_specification() {
    run_with_server(|harness| Box::pin(us2_build_and_approve(harness))).await;
}

async fn us2_build_and_approve(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let manager_id = harness.fixture.user_id(manager);

    // Cenário 1: rascunho vazio recebe o número 1; o tenant enviado no corpo é ignorado.
    let response = harness
        .eng(
            manager,
            Method::POST,
            &format!("/variants/{}/specification-versions", world.variant_m),
            Some(Uuid::new_v4()),
            Some(json!({"tenant_id": harness.fixture.foreign_tenant_id, "notes": "Primeira"})),
        )
        .await?;
    let draft = expect(response, StatusCode::CREATED, "create draft").await?;
    assert_eq!(keys(&draft), VERSION_KEYS.map(str::to_owned).to_vec());
    assert_eq!(draft["version_number"], 1);
    assert_eq!(draft["status"], "draft");
    assert_eq!(draft["revision"], 1);
    assert_eq!(draft["origin"], "empty");
    assert_eq!(draft["source_version_id"], Value::Null);
    assert_eq!(draft["notes"], "Primeira");
    assert_eq!(draft["variant_id"], json!(world.variant_m));
    assert_eq!(draft["created_by"], json!(manager_id));
    assert_eq!(draft["items"], json!([]));
    assert_eq!(draft["operations"], json!([]));
    let version_id = id_of(&draft)?;
    let tenant: Option<Uuid> = sqlx::query_scalar(
        "SELECT tenant_id FROM engineering_specification_versions WHERE id = $1",
    )
    .bind(version_id)
    .fetch_optional(&harness.database)
    .await?;
    assert_eq!(tenant, Some(harness.fixture.tenant_id));

    // Cenários 2, 9 e 3: itens na ordem informada, embalagem separada por tipo, necessidade
    // bruta sem arredondamento e operações ordenadas por sequência.
    let mut content = standard_content(&world, 1);
    content["tenant_id"] = json!(harness.fixture.foreign_tenant_id);
    content["items"][1] = item(world.linha, "direct_material", "1250", "g", "2.5");
    content["items"]
        .as_array_mut()
        .ok_or("items")?
        .insert(1, item(world.malha, "direct_material", "1.25", "m", "5"));
    content["items"][0] = item(world.tag, "packaging", "1", "unit", "0");
    content["items"].as_array_mut().ok_or("items")?.truncate(3);
    let response = harness.put_content(manager, version_id, content).await?;
    let updated = expect(response, StatusCode::OK, "replace content").await?;
    assert_eq!(updated["revision"], 2);
    let items = updated["items"].as_array().ok_or("items")?;
    assert_eq!(items.len(), 3);
    assert_eq!(
        keys(&items[0]),
        [
            "base_quantity",
            "base_unit",
            "gross_base_quantity",
            "kind",
            "material_id",
            "planned_loss_percent",
            "position",
            "quantity",
            "unit"
        ]
        .map(str::to_owned)
        .to_vec()
    );
    assert_eq!(items[0]["position"], 1);
    assert_eq!(items[0]["material_id"], json!(world.tag));
    assert_eq!(items[0]["kind"], "packaging");
    assert_eq!(items[0]["quantity"], "1");
    assert_eq!(items[0]["unit"], "unit");
    assert_eq!(items[0]["planned_loss_percent"], "0");
    assert_eq!(items[1]["position"], 2);
    assert_eq!(items[1]["material_id"], json!(world.malha));
    assert_eq!(items[1]["kind"], "direct_material");
    assert_eq!(items[1]["quantity"], "1.25");
    assert_eq!(items[1]["unit"], "m");
    assert_eq!(items[1]["base_unit"], "m");
    assert_eq!(items[1]["base_quantity"], "1.25");
    assert_eq!(items[1]["planned_loss_percent"], "5");
    assert_eq!(items[1]["gross_base_quantity"], "1.3125");
    assert_eq!(items[2]["position"], 3);
    assert_eq!(items[2]["material_id"], json!(world.linha));
    let operations = updated["operations"].as_array().ok_or("operations")?;
    assert_eq!(
        operations
            .iter()
            .map(|operation| operation["sequence"].as_i64().unwrap_or_default())
            .collect::<Vec<_>>(),
        vec![10, 20, 30]
    );
    assert_eq!(
        keys(&operations[1]),
        [
            "machine_id",
            "name",
            "run_minutes_per_unit",
            "sequence",
            "setup_minutes",
            "work_center_id"
        ]
        .map(str::to_owned)
        .to_vec()
    );
    assert_eq!(operations[1]["name"], "Costura");
    assert_eq!(operations[1]["work_center_id"], json!(world.cost));
    assert_eq!(operations[1]["machine_id"], json!(world.reta));
    assert_eq!(operations[1]["setup_minutes"], "10");
    assert_eq!(operations[1]["run_minutes_per_unit"], "4.25");
    assert_eq!(operations[0]["machine_id"], Value::Null);
    assert_no_financial_fields(&updated)?;

    // Conversão para a unidade-base: 150 cm de malha = 1.5 m.
    let mut converted = standard_content(&world, 2);
    converted["items"][0] = item(world.malha, "direct_material", "150", "cm", "0");
    let response = harness.put_content(manager, version_id, converted).await?;
    let converted = expect(response, StatusCode::OK, "replace with conversion").await?;
    assert_eq!(converted["items"][0]["quantity"], "150");
    assert_eq!(converted["items"][0]["unit"], "cm");
    assert_eq!(converted["items"][0]["base_unit"], "m");
    assert_eq!(converted["items"][0]["base_quantity"], "1.5");
    assert_eq!(converted["revision"], 3);

    // O GET devolve o mesmo conteúdo e ordem.
    let response = harness.get_version(manager, version_id).await?;
    let read = expect(response, StatusCode::OK, "get draft").await?;
    assert_eq!(read, converted);

    // Cenário 4: aprovação com autor e instante.
    let response = harness.approve(manager, version_id, 3).await?;
    let approved = expect(response, StatusCode::OK, "approve").await?;
    assert_eq!(approved["status"], "approved");
    assert_eq!(approved["approved_by"], json!(manager_id));
    assert!(approved["approved_at"].is_string());
    assert_eq!(approved["obsoleted_at"], Value::Null);
    assert_eq!(approved["items"], converted["items"]);
    assert_no_financial_fields(&approved)?;

    // Aprovar de novo devolve a mesma versão sem novo evento.
    let response = harness.approve(manager, version_id, 3).await?;
    let again = expect(response, StatusCode::OK, "approve again").await?;
    assert_eq!(again, approved);

    // Versão aprovada não aceita conteúdo.
    let response = harness
        .put_content(manager, version_id, standard_content(&world, 3))
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "invalid_transition",
        "replace approved",
    )
    .await?;

    assert_eq!(
        harness.audit_actions(version_id).await?,
        vec![
            "engineering.specification_version.created",
            "engineering.specification_version.updated",
            "engineering.specification_version.updated",
            "engineering.specification_version.approved",
        ]
    );
    Ok(())
}

#[tokio::test]
async fn us2_ten_items_and_five_operations_are_approved_through_the_api() {
    run_with_server(|harness| Box::pin(us2_ten_items(harness))).await;
}

async fn us2_ten_items(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let category = harness
        .create_reference(
            Actor::Owner,
            "/api/v1/admin/materials/categories",
            json!({"name": "Componentes"}),
        )
        .await?;
    let mut items = Vec::new();
    for index in 0..10 {
        let material = harness
            .create_reference(
                Actor::Owner,
                "/api/v1/admin/materials",
                json!({"name": format!("Componente {index}"), "category_id": category,
                       "base_unit": "unit"}),
            )
            .await?;
        let kind = if index == 9 {
            "packaging"
        } else {
            "direct_material"
        };
        items.push(item(
            material,
            kind,
            &format!("{}", index + 1),
            "unit",
            "1.5",
        ));
    }
    let centers = [world.corte, world.cost, world.acab, world.cost, world.acab];
    let operations: Vec<Value> = centers
        .iter()
        .enumerate()
        .map(|(index, center)| {
            let sequence = i64::try_from(index).unwrap_or_default() * 10 + 10;
            operation(
                sequence,
                &format!("Etapa {sequence}"),
                *center,
                (index == 1).then_some(world.reta),
                "5",
                "0.5",
            )
        })
        .collect();
    let (version_id, revision) = empty_draft(harness, manager, world.variant_g).await?;
    let response = harness
        .put_content(
            manager,
            version_id,
            json!({"revision": revision, "items": items, "operations": operations}),
        )
        .await?;
    let updated = expect(response, StatusCode::OK, "replace ten items").await?;
    let response = harness
        .approve(manager, version_id, revision_of(&updated)?)
        .await?;
    let approved = expect(response, StatusCode::OK, "approve ten items").await?;
    assert_eq!(approved["items"].as_array().map(Vec::len), Some(10));
    assert_eq!(approved["operations"].as_array().map(Vec::len), Some(5));
    for (index, item) in approved["items"]
        .as_array()
        .ok_or("items")?
        .iter()
        .enumerate()
    {
        assert_eq!(item["position"], json!(index + 1));
    }
    assert_eq!(approved["operations"][1]["machine_id"], json!(world.reta));
    let response = harness
        .eng(
            manager,
            Method::GET,
            &format!(
                "/variants/{}/specification-versions/current",
                world.variant_g
            ),
            None,
            None,
        )
        .await?;
    let current = expect(response, StatusCode::OK, "current after approval").await?;
    assert_eq!(current["version"], approved);
    assert_eq!(current["version"]["version_number"], 1);
    Ok(())
}

#[tokio::test]
async fn us2_rejections_use_the_refined_codes_of_the_contract() {
    run_with_server(|harness| Box::pin(us2_rejections(harness))).await;
}

async fn us2_rejections(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let create_path = format!("/variants/{}/specification-versions", world.variant_m);

    // Sem Idempotency-Key → 422.
    let response = harness
        .eng(manager, Method::POST, &create_path, None, Some(json!({})))
        .await?;
    expect(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "create without key",
    )
    .await?;

    let (version_id, revision) = empty_draft(harness, manager, world.variant_m).await?;
    let response = harness
        .eng(
            manager,
            Method::POST,
            &create_path,
            Some(Uuid::new_v4()),
            Some(json!({})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "draft_already_exists",
        "second draft",
    )
    .await?;
    let response = harness
        .eng(
            manager,
            Method::POST,
            &format!(
                "/variants/{}/specification-versions",
                world.variant_archived
            ),
            Some(Uuid::new_v4()),
            Some(json!({})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "archived_variant",
        "archived variant",
    )
    .await?;

    // Rascunho sem itens e operações não pode ser aprovado.
    let response = harness.approve(manager, version_id, revision).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "incomplete_specification",
        "approve empty",
    )
    .await?;

    let put_expect = |content: Value, status: StatusCode, code: &'static str| async move {
        let response = harness.put_content(manager, version_id, content).await?;
        expect_error(response, status, code, code).await
    };
    // Cenários 5 e 6 e demais validações de formato.
    let mut duplicated = standard_content(&world, revision);
    duplicated["items"][1] = item(world.malha, "direct_material", "2", "m", "0");
    put_expect(
        duplicated,
        StatusCode::UNPROCESSABLE_ENTITY,
        "duplicate_material",
    )
    .await?;
    let mut duplicated = standard_content(&world, revision);
    duplicated["operations"][1]["sequence"] = json!(30);
    put_expect(
        duplicated,
        StatusCode::UNPROCESSABLE_ENTITY,
        "duplicate_sequence",
    )
    .await?;
    let mut precise = standard_content(&world, revision);
    precise["items"][0]["quantity"] = json!("1.0000001");
    put_expect(
        precise,
        StatusCode::UNPROCESSABLE_ENTITY,
        "quantity_precision",
    )
    .await?;
    let mut conversion = standard_content(&world, revision);
    conversion["items"][0] = item(world.malha, "direct_material", "0.0000001", "cm", "0");
    put_expect(
        conversion,
        StatusCode::UNPROCESSABLE_ENTITY,
        "quantity_precision",
    )
    .await?;
    let mut crowded = standard_content(&world, revision);
    crowded["operations"] = Value::Array(
        (1..=101)
            .map(|sequence| operation(sequence, "Etapa", world.cost, None, "1", "0"))
            .collect(),
    );
    put_expect(
        crowded,
        StatusCode::UNPROCESSABLE_ENTITY,
        "too_many_entries",
    )
    .await?;
    let mut zero_times = standard_content(&world, revision);
    zero_times["operations"][0]["setup_minutes"] = json!("0");
    zero_times["operations"][0]["run_minutes_per_unit"] = json!("0");
    put_expect(
        zero_times,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
    )
    .await?;
    let mut full_loss = standard_content(&world, revision);
    full_loss["items"][0]["planned_loss_percent"] = json!("100");
    put_expect(
        full_loss,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
    )
    .await?;

    // Regras de referência no PUT.
    let mut inactive = standard_content(&world, revision);
    inactive["items"][2] = item(world.inactive_material, "packaging", "1", "unit", "0");
    put_expect(inactive, StatusCode::CONFLICT, "inactive_reference").await?;
    let mut inactive = standard_content(&world, revision);
    inactive["operations"][0]["work_center_id"] = json!(world.inactive_center);
    put_expect(inactive, StatusCode::CONFLICT, "inactive_reference").await?;
    let mut unit = standard_content(&world, revision);
    unit["items"][1]["unit"] = json!("m");
    put_expect(unit, StatusCode::CONFLICT, "unit_not_allowed").await?;
    let mut mismatch = standard_content(&world, revision);
    mismatch["operations"][2]["machine_id"] = json!(world.overlock);
    put_expect(
        mismatch,
        StatusCode::CONFLICT,
        "machine_work_center_mismatch",
    )
    .await?;

    // Referências de outro tenant ou inexistentes respondem 404, igual a ausentes.
    for (path, value) in [
        ("/items/0/material_id", json!(world.foreign_material)),
        ("/items/0/material_id", json!(Uuid::new_v4())),
        ("/operations/0/work_center_id", json!(world.foreign_center)),
        ("/operations/2/machine_id", json!(world.foreign_machine)),
    ] {
        let mut foreign = standard_content(&world, revision);
        *foreign.pointer_mut(path).ok_or("pointer")? = value;
        let response = harness.put_content(manager, version_id, foreign).await?;
        expect_error(response, StatusCode::NOT_FOUND, "not_found", path).await?;
    }
    let response = harness
        .eng(
            manager,
            Method::POST,
            &format!("/variants/{}/specification-versions", world.foreign_variant),
            Some(Uuid::new_v4()),
            Some(json!({})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "foreign variant",
    )
    .await?;

    // Revisão desatualizada e aprovação com revisão antiga.
    let response = harness
        .put_content(manager, version_id, standard_content(&world, revision))
        .await?;
    let saved = expect(response, StatusCode::OK, "valid replace").await?;
    let current = revision_of(&saved)?;
    put_expect(
        standard_content(&world, revision),
        StatusCode::CONFLICT,
        "stale_revision",
    )
    .await?;
    let response = harness.approve(manager, version_id, revision).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "stale_revision",
        "approve stale",
    )
    .await?;

    // Cenário 7: referência que ficou inativa depois de entrar no rascunho bloqueia a aprovação,
    // mas o rascunho continua editável sem trocá-la (FR-021).
    harness
        .command(
            Actor::Owner,
            Method::PUT,
            &format!("/api/v1/admin/materials/{}/status", world.tag),
            json!({"status": "inactive"}),
        )
        .await?;
    let mut kept = standard_content(&world, current);
    kept["notes"] = json!("Tag inativa mantida");
    let response = harness.put_content(manager, version_id, kept).await?;
    let kept = expect(response, StatusCode::OK, "keep inactive reference").await?;
    let response = harness
        .approve(manager, version_id, revision_of(&kept)?)
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "inactive_reference",
        "approve with inactive material",
    )
    .await?;
    let actions = harness.audit_actions(version_id).await?;
    assert_eq!(
        actions,
        vec![
            "engineering.specification_version.created",
            "engineering.specification_version.updated",
            "engineering.specification_version.updated",
        ]
    );
    Ok(())
}

#[tokio::test]
async fn us2_permissions_follow_the_adr_021_matrix() {
    run_with_server(|harness| Box::pin(us2_permissions(harness))).await;
}

async fn us2_permissions(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let (version_id, revision) =
        empty_draft(harness, Actor::ProductionManager, world.variant_m).await?;
    let create_path = format!("/variants/{}/specification-versions", world.variant_g);

    let response = harness.get_version(Actor::Auditor, version_id).await?;
    expect(response, StatusCode::OK, "auditor reads").await?;
    let response = harness.get_version(Actor::Owner, version_id).await?;
    expect(response, StatusCode::OK, "owner reads").await?;
    for actor in [
        Actor::Auditor,
        Actor::CatalogManager,
        Actor::MaterialsManager,
    ] {
        let response = harness
            .eng(
                actor,
                Method::POST,
                &create_path,
                Some(Uuid::new_v4()),
                Some(json!({})),
            )
            .await?;
        expect_error(response, StatusCode::FORBIDDEN, "forbidden", "create").await?;
        let response = harness
            .put_content(actor, version_id, standard_content(&world, revision))
            .await?;
        expect_error(response, StatusCode::FORBIDDEN, "forbidden", "replace").await?;
        let response = harness.approve(actor, version_id, revision).await?;
        expect_error(response, StatusCode::FORBIDDEN, "forbidden", "approve").await?;
    }
    for actor in [Actor::CatalogManager, Actor::MaterialsManager] {
        let response = harness.get_version(actor, version_id).await?;
        expect_error(response, StatusCode::FORBIDDEN, "forbidden", "read").await?;
    }
    // Versão de outro tenant responde como inexistente.
    let response = harness.get_version(Actor::ForeignOwner, version_id).await?;
    expect_error(response, StatusCode::NOT_FOUND, "not_found", "foreign read").await?;
    let response = harness
        .put_content(
            Actor::ForeignOwner,
            version_id,
            standard_content(&world, revision),
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "foreign replace",
    )
    .await?;
    let response = harness
        .approve(Actor::ForeignOwner, version_id, revision)
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "foreign approve",
    )
    .await?;
    let response = harness.get_version(Actor::Owner, Uuid::new_v4()).await?;
    expect_error(response, StatusCode::NOT_FOUND, "not_found", "missing").await?;
    // Sem autenticação → 401.
    let response = harness
        .client
        .get(format!(
            "{}/api/v1/admin/engineering/specification-versions/{version_id}",
            harness.url
        ))
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    Ok(())
}

#[tokio::test]
async fn us2_variant_without_specification_keeps_catalog_and_inventory_flows() {
    run_with_server(|harness| Box::pin(us2_existing_flows(harness))).await;
}

async fn us2_existing_flows(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let owner = Actor::Owner;
    for variant in [world.variant_m, world.variant_g] {
        harness
            .command(
                owner,
                Method::PUT,
                &format!("/api/v1/admin/catalog/variants/{variant}/price"),
                json!({"amount": "59.90"}),
            )
            .await?;
    }
    harness
        .command(
            owner,
            Method::POST,
            &format!("/api/v1/admin/catalog/products/{}/activate", world.product),
            json!({}),
        )
        .await?;
    let response = harness
        .send(
            owner,
            Method::GET,
            &format!("/api/v1/admin/catalog/products/{}", world.product),
            None,
            None,
        )
        .await?;
    let product = expect(response, StatusCode::OK, "product").await?;
    assert_eq!(product["status"], "active");
    let response = harness
        .send(
            owner,
            Method::GET,
            &format!("/api/v1/admin/inventory/variants/{}/stock", world.variant_m),
            None,
            None,
        )
        .await?;
    expect(response, StatusCode::OK, "stock").await?;
    let versions: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM engineering_specification_versions WHERE tenant_id = $1",
    )
    .bind(harness.fixture.tenant_id)
    .fetch_one(&harness.database)
    .await?;
    assert_eq!(versions, 0);
    Ok(())
}

/// Dispara as requisições ao mesmo tempo (mesmo ator e caminho) e devolve status e corpo.
async fn concurrently(
    harness: &Harness,
    actor: Actor,
    method: Method,
    path: &str,
    requests: Vec<(Option<Uuid>, Value)>,
) -> TestResult<Vec<(StatusCode, Value)>> {
    let token = harness.token(actor).await?;
    let url = format!("{}/api/v1/admin/engineering{path}", harness.url);
    let mut tasks = tokio::task::JoinSet::new();
    for (key, body) in requests {
        let client = harness.client.clone();
        let token = token.clone();
        let url = url.clone();
        let method = method.clone();
        tasks.spawn(async move {
            let mut request = client.request(method, url).bearer_auth(token).json(&body);
            if let Some(key) = key {
                request = request.header("Idempotency-Key", key.to_string());
            }
            let response = request.send().await?;
            let status = response.status();
            let text = response.text().await?;
            let body = if text.is_empty() {
                Value::Null
            } else {
                serde_json::from_str(&text)?
            };
            Ok::<_, Box<dyn Error + Send + Sync>>((status, body))
        });
    }
    let mut results = Vec::new();
    while let Some(result) = tasks.join_next().await {
        results.push(result??);
    }
    Ok(results)
}

async fn delete_version(harness: &Harness, actor: Actor, id: Uuid) -> TestResult<Response> {
    harness
        .eng(
            actor,
            Method::DELETE,
            &format!("/specification-versions/{id}"),
            None,
            None,
        )
        .await
}

/// Aprova o conteúdo padrão num rascunho novo da variante e devolve a versão aprovada.
async fn approved_version(harness: &Harness, world: &World, variant_id: Uuid) -> TestResult<Value> {
    let (id, revision) = empty_draft(harness, Actor::ProductionManager, variant_id).await?;
    let response = harness
        .put_content(
            Actor::ProductionManager,
            id,
            standard_content(world, revision),
        )
        .await?;
    let updated = expect(response, StatusCode::OK, "fill draft").await?;
    let response = harness
        .approve(Actor::ProductionManager, id, revision_of(&updated)?)
        .await?;
    expect(response, StatusCode::OK, "approve draft").await
}

async fn create_from(
    harness: &Harness,
    variant_id: Uuid,
    source: Uuid,
    key: Uuid,
) -> TestResult<Response> {
    harness
        .eng(
            Actor::ProductionManager,
            Method::POST,
            &format!("/variants/{variant_id}/specification-versions"),
            Some(key),
            Some(json!({"source_version_id": source})),
        )
        .await
}

#[tokio::test]
async fn us3_revision_keeps_the_approved_history_immutable() {
    run_with_server(|harness| Box::pin(us3_revision(harness))).await;
}

async fn us3_revision(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let v1 = approved_version(harness, &world, world.variant_m).await?;
    let v1_id = id_of(&v1)?;

    // Cenários 1 e 2: revisão a partir da vigente, com itens e operações iguais.
    let response = create_from(harness, world.variant_m, v1_id, Uuid::new_v4()).await?;
    let v2 = expect(response, StatusCode::CREATED, "create revision").await?;
    let v2_id = id_of(&v2)?;
    assert_eq!(v2["version_number"], 2);
    assert_eq!(v2["origin"], "revision");
    assert_eq!(v2["source_version_id"], json!(v1_id));
    assert_eq!(v2["status"], "draft");
    assert_eq!(v2["revision"], 1);
    assert_eq!(v2["items"], v1["items"]);
    assert_eq!(v2["operations"], v1["operations"]);
    assert_eq!(v2["notes"], v1["notes"]);

    // Cenário 3: alterar a revisão não altera a v1.
    let mut changed = standard_content(&world, 1);
    changed["items"][1]["quantity"] = json!("10");
    let response = harness.put_content(manager, v2_id, changed).await?;
    let v2_changed = expect(response, StatusCode::OK, "change revision").await?;
    let response = harness.get_version(manager, v1_id).await?;
    assert_eq!(expect(response, StatusCode::OK, "v1").await?, v1);

    // Cenário 4: aprovar a v2 torna a v1 obsoleta e idêntica ao aprovado.
    let response = harness
        .approve(manager, v2_id, revision_of(&v2_changed)?)
        .await?;
    let v2_approved = expect(response, StatusCode::OK, "approve v2").await?;
    assert_eq!(v2_approved["status"], "approved");
    let response = harness.get_version(manager, v1_id).await?;
    let v1_obsolete = expect(response, StatusCode::OK, "v1 obsolete").await?;
    assert_eq!(v1_obsolete["status"], "obsolete");
    assert_eq!(
        v1_obsolete["obsoleted_by"],
        json!(harness.fixture.user_id(manager))
    );
    assert!(v1_obsolete["obsoleted_at"].is_string());
    assert_eq!(v1_obsolete["items"], v1["items"]);
    assert_eq!(v1_obsolete["operations"], v1["operations"]);
    assert_eq!(v1_obsolete["approved_at"], v1["approved_at"]);
    assert_eq!(v1_obsolete["revision"], v1["revision"]);

    // Cenário 5: versão obsoleta não volta a ser aprovada nem editada.
    let response = harness.approve(manager, v1_id, 2).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "invalid_transition",
        "approve obsolete",
    )
    .await?;
    let response = harness
        .put_content(manager, v1_id, standard_content(&world, 2))
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "invalid_transition",
        "edit obsolete",
    )
    .await?;

    // Cenário 6: tornar a vigente obsoleta deixa a variante sem vigente; repetir é idempotente.
    let response = harness.obsolete(manager, v2_id).await?;
    let v2_obsolete = expect(response, StatusCode::OK, "obsolete v2").await?;
    assert_eq!(v2_obsolete["status"], "obsolete");
    let response = harness.obsolete(manager, v2_id).await?;
    assert_eq!(
        expect(response, StatusCode::OK, "obsolete again").await?,
        v2_obsolete
    );
    let approved: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM engineering_specification_versions \
         WHERE tenant_id = $1 AND variant_id = $2 AND status = 'approved'",
    )
    .bind(harness.fixture.tenant_id)
    .bind(world.variant_m)
    .fetch_one(&harness.database)
    .await?;
    assert_eq!(approved, 0);
    let response = harness
        .eng(
            manager,
            Method::GET,
            &format!(
                "/variants/{}/specification-versions/current",
                world.variant_m
            ),
            None,
            None,
        )
        .await?;
    assert_eq!(
        expect(response, StatusCode::OK, "current after obsolete").await?,
        json!({"version": null})
    );

    // Exclusão: só rascunho; o número não é reaproveitado.
    let response = create_from(harness, world.variant_m, v1_id, Uuid::new_v4()).await?;
    let v3 = expect(response, StatusCode::CREATED, "revision from obsolete").await?;
    assert_eq!(v3["version_number"], 3);
    let response = harness.obsolete(manager, id_of(&v3)?).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "invalid_transition",
        "obsolete draft",
    )
    .await?;
    let response = delete_version(harness, manager, id_of(&v3)?).await?;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let response = harness.get_version(manager, id_of(&v3)?).await?;
    expect_error(response, StatusCode::NOT_FOUND, "not_found", "deleted").await?;
    let response = delete_version(harness, manager, v1_id).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "invalid_transition",
        "delete obsolete",
    )
    .await?;
    let v4 = harness
        .create_version(manager, world.variant_m, json!({}))
        .await?;
    assert_eq!(v4["version_number"], 4);
    for actor in [
        Actor::Auditor,
        Actor::CatalogManager,
        Actor::MaterialsManager,
    ] {
        let response = delete_version(harness, actor, id_of(&v4)?).await?;
        expect_error(response, StatusCode::FORBIDDEN, "forbidden", "delete").await?;
        let response = harness.obsolete(actor, v2_id).await?;
        expect_error(response, StatusCode::FORBIDDEN, "forbidden", "obsolete").await?;
    }
    let response = delete_version(harness, Actor::ForeignOwner, id_of(&v4)?).await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "foreign delete",
    )
    .await?;

    let v5 = approved_version(harness, &world, world.variant_g).await?;
    let response = delete_version(harness, manager, id_of(&v5)?).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "invalid_transition",
        "delete approved",
    )
    .await?;

    assert_eq!(
        harness.audit_actions(v1_id).await?,
        vec![
            "engineering.specification_version.created",
            "engineering.specification_version.updated",
            "engineering.specification_version.approved",
            "engineering.specification_version.obsoleted",
        ]
    );
    assert_eq!(
        harness.audit_actions(v2_id).await?,
        vec![
            "engineering.specification_version.revised",
            "engineering.specification_version.updated",
            "engineering.specification_version.approved",
            "engineering.specification_version.obsoleted",
        ]
    );
    assert_eq!(
        harness.audit_actions(id_of(&v3)?).await?,
        vec![
            "engineering.specification_version.revised",
            "engineering.specification_version.deleted",
        ]
    );
    Ok(())
}

#[tokio::test]
async fn us3_concurrent_transitions_keep_one_current_and_one_draft_per_variant() {
    run_with_server(|harness| Box::pin(us3_concurrency(harness))).await;
}

async fn us3_concurrency(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let v1 = approved_version(harness, &world, world.variant_m).await?;

    // Várias criações simultâneas de rascunho da mesma variante (chaves diferentes).
    let requests = (0..8)
        .map(|_| {
            (
                Some(Uuid::new_v4()),
                json!({"source_version_id": id_of(&v1).ok()}),
            )
        })
        .collect();
    let results = concurrently(
        harness,
        manager,
        Method::POST,
        &format!("/variants/{}/specification-versions", world.variant_m),
        requests,
    )
    .await?;
    let created: Vec<&Value> = results
        .iter()
        .filter(|(status, _)| *status == StatusCode::CREATED)
        .map(|(_, body)| body)
        .collect();
    assert_eq!(created.len(), 1, "{results:?}");
    for (status, body) in &results {
        assert!(
            *status == StatusCode::CREATED
                || (*status == StatusCode::CONFLICT && error_code(body) == "draft_already_exists"),
            "unexpected concurrent creation result {status}: {body}"
        );
    }
    let draft_id = id_of(created[0])?;

    // Várias aprovações simultâneas do mesmo rascunho com a mesma revision.
    let results = concurrently(
        harness,
        manager,
        Method::POST,
        &format!("/specification-versions/{draft_id}/approve"),
        (0..8).map(|_| (None, json!({"revision": 1}))).collect(),
    )
    .await?;
    let approved: Vec<&Value> = results
        .iter()
        .filter(|(status, _)| *status == StatusCode::OK)
        .map(|(_, body)| body)
        .collect();
    assert!(!approved.is_empty(), "{results:?}");
    for body in &approved {
        assert_eq!(*body, approved[0]);
    }
    for (status, body) in &results {
        assert!(
            *status == StatusCode::OK || *status == StatusCode::CONFLICT,
            "unexpected concurrent approval result {status}: {body}"
        );
    }
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*) FILTER (WHERE status = 'approved'), \
                COUNT(*) FILTER (WHERE status = 'draft') \
         FROM engineering_specification_versions WHERE tenant_id = $1 AND variant_id = $2",
    )
    .bind(harness.fixture.tenant_id)
    .bind(world.variant_m)
    .fetch_one(&harness.database)
    .await?;
    assert_eq!(counts, (1, 0));
    let approvals: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_events WHERE tenant_id = $1 AND entity_id = $2 \
         AND action = 'engineering.specification_version.approved'",
    )
    .bind(harness.fixture.tenant_id)
    .bind(draft_id)
    .fetch_one(&harness.database)
    .await?;
    assert_eq!(approvals, 1);
    Ok(())
}

#[tokio::test]
async fn us4_copy_between_variants_creates_an_independent_draft() {
    run_with_server(|harness| Box::pin(us4_copy(harness))).await;
}

async fn us4_copy(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let source = approved_version(harness, &world, world.variant_m).await?;
    let source_id = id_of(&source)?;

    // Cenário 1: cópia da vigente da M para a G.
    let response = create_from(harness, world.variant_g, source_id, Uuid::new_v4()).await?;
    let copy = expect(response, StatusCode::CREATED, "copy").await?;
    let copy_id = id_of(&copy)?;
    assert_eq!(copy["variant_id"], json!(world.variant_g));
    assert_eq!(copy["origin"], "copy");
    assert_eq!(copy["source_version_id"], json!(source_id));
    assert_eq!(copy["version_number"], 1);
    assert_eq!(copy["status"], "draft");
    assert_eq!(copy["items"], source["items"]);
    assert_eq!(copy["operations"], source["operations"]);

    // Cenário 2: alterar a cópia não altera a origem.
    let mut changed = standard_content(&world, 1);
    changed["items"][0]["quantity"] = json!("1.4");
    let response = harness.put_content(manager, copy_id, changed).await?;
    expect(response, StatusCode::OK, "change copy").await?;
    let response = harness.get_version(manager, source_id).await?;
    assert_eq!(expect(response, StatusCode::OK, "source").await?, source);

    // Cenário 3: destino com rascunho aberto, arquivado ou de outro tenant.
    let response = create_from(harness, world.variant_g, source_id, Uuid::new_v4()).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "draft_already_exists",
        "copy twice",
    )
    .await?;
    let response = create_from(harness, world.variant_archived, source_id, Uuid::new_v4()).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "archived_variant",
        "copy to archived",
    )
    .await?;
    let response = harness
        .eng(
            Actor::ForeignOwner,
            Method::POST,
            &format!("/variants/{}/specification-versions", world.foreign_variant),
            Some(Uuid::new_v4()),
            Some(json!({"source_version_id": source_id})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "foreign source",
    )
    .await?;
    let response = create_from(harness, world.foreign_variant, source_id, Uuid::new_v4()).await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "foreign target",
    )
    .await?;

    // Cópia de um rascunho e exclusão da origem: o destino mantém origin = copy e fica sem
    // source_version_id. A chave do rascunho excluído não volta a criar nada.
    let response = delete_version(harness, manager, copy_id).await?;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let draft_key = Uuid::new_v4();
    let response = create_from(harness, world.variant_m, source_id, draft_key).await?;
    let m_draft = expect(response, StatusCode::CREATED, "revision on M").await?;
    let m_draft_id = id_of(&m_draft)?;
    let response = create_from(harness, world.variant_m, source_id, draft_key).await?;
    assert_eq!(
        expect(response, StatusCode::CREATED, "repeat same key").await?,
        m_draft
    );
    let response = create_from(harness, world.variant_g, m_draft_id, Uuid::new_v4()).await?;
    let copy_of_draft = expect(response, StatusCode::CREATED, "copy draft").await?;
    assert_eq!(copy_of_draft["version_number"], 2);
    let response = delete_version(harness, manager, m_draft_id).await?;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let response = harness.get_version(manager, id_of(&copy_of_draft)?).await?;
    let orphan = expect(response, StatusCode::OK, "copy after source deletion").await?;
    assert_eq!(orphan["origin"], "copy");
    assert_eq!(orphan["source_version_id"], Value::Null);
    let response = create_from(harness, world.variant_m, source_id, draft_key).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "idempotency_key_reused",
        "key after deletion",
    )
    .await?;
    let response = create_from(harness, world.variant_g, source_id, draft_key).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "idempotency_key_reused",
        "key with other request",
    )
    .await?;

    assert_eq!(
        harness.audit_actions(copy_id).await?,
        vec![
            "engineering.specification_version.copied",
            "engineering.specification_version.updated",
            "engineering.specification_version.deleted",
        ]
    );
    Ok(())
}

#[tokio::test]
async fn us5_lists_versions_and_reads_the_current_one() {
    run_with_server(|harness| Box::pin(us5_reads(harness))).await;
}

async fn us5_reads(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let v1 = approved_version(harness, &world, world.variant_m).await?;
    let response = create_from(harness, world.variant_m, id_of(&v1)?, Uuid::new_v4()).await?;
    let v2 = expect(response, StatusCode::CREATED, "revision").await?;
    let response = harness.approve(manager, id_of(&v2)?, 1).await?;
    let v2 = expect(response, StatusCode::OK, "approve v2").await?;
    let response = create_from(harness, world.variant_m, id_of(&v2)?, Uuid::new_v4()).await?;
    let v3 = expect(response, StatusCode::CREATED, "draft v3").await?;
    let list_path = format!("/variants/{}/specification-versions", world.variant_m);

    // Cenário 1: todas as versões por número, com estado, origem e instantes.
    for actor in [manager, Actor::Auditor] {
        let response = harness
            .eng(actor, Method::GET, &list_path, None, None)
            .await?;
        let listed = expect(response, StatusCode::OK, "list").await?;
        let listed = listed.as_array().ok_or("list must be an array")?;
        assert_eq!(listed.len(), 3);
        let mut summary_keys = VERSION_KEYS.to_vec();
        summary_keys.retain(|key| *key != "items" && *key != "operations");
        for summary in listed {
            assert_eq!(
                keys(summary),
                summary_keys
                    .iter()
                    .map(|key| (*key).to_owned())
                    .collect::<Vec<_>>()
            );
            assert_no_financial_fields(summary)?;
        }
        assert_eq!(
            listed
                .iter()
                .map(|summary| summary["version_number"].clone())
                .collect::<Vec<_>>(),
            vec![json!(1), json!(2), json!(3)]
        );
        assert_eq!(
            listed
                .iter()
                .map(|summary| summary["status"].clone())
                .collect::<Vec<_>>(),
            vec![json!("obsolete"), json!("approved"), json!("draft")]
        );
        assert_eq!(listed[1]["origin"], "revision");
        assert_eq!(listed[1]["source_version_id"], json!(id_of(&v1)?));
        assert!(listed[0]["approved_at"].is_string());
        assert!(listed[0]["obsoleted_at"].is_string());
        assert_eq!(listed[1]["approved_at"], v2["approved_at"]);
        assert_eq!(listed[1]["obsoleted_at"], Value::Null);
        assert_eq!(listed[2]["id"], v3["id"]);
        assert_eq!(listed[2]["approved_at"], Value::Null);
    }
    let response = harness
        .eng(
            manager,
            Method::GET,
            &format!("{list_path}?limit=1&offset=1"),
            None,
            None,
        )
        .await?;
    let page = expect(response, StatusCode::OK, "page").await?;
    assert_eq!(page.as_array().map(Vec::len), Some(1));
    assert_eq!(page[0]["id"], v2["id"]);
    for query in ["limit=0", "limit=101", "offset=10001", "limit=abc"] {
        let response = harness
            .eng(
                manager,
                Method::GET,
                &format!("{list_path}?{query}"),
                None,
                None,
            )
            .await?;
        expect(response, StatusCode::UNPROCESSABLE_ENTITY, query).await?;
    }

    // Vigente da M e ausência explícita na G (cenário 2).
    let response = harness
        .eng(
            manager,
            Method::GET,
            &format!("{list_path}/current"),
            None,
            None,
        )
        .await?;
    let current = expect(response, StatusCode::OK, "current").await?;
    assert_eq!(keys(&current), vec!["version".to_owned()]);
    assert_eq!(current["version"], v2);
    let response = harness
        .eng(
            Actor::Auditor,
            Method::GET,
            &format!(
                "/variants/{}/specification-versions/current",
                world.variant_g
            ),
            None,
            None,
        )
        .await?;
    assert_eq!(
        expect(response, StatusCode::OK, "current of G").await?,
        json!({"version": null})
    );

    // Cenário 3: sem permissão de leitura.
    for path in [list_path.clone(), format!("{list_path}/current")] {
        let response = harness
            .eng(Actor::CatalogManager, Method::GET, &path, None, None)
            .await?;
        expect_error(response, StatusCode::FORBIDDEN, "forbidden", &path).await?;
    }
    Ok(())
}

#[tokio::test]
async fn us5_resources_of_another_tenant_respond_like_missing_ones() {
    run_with_server(|harness| Box::pin(us5_cross_tenant(harness))).await;
}

/// Rótulo, método, caminho com recurso do tenant B, caminho com ID inexistente, se usa
/// `Idempotency-Key` e os corpos das duas requisições.
type CrossTenantCase = (
    &'static str,
    Method,
    String,
    String,
    Option<Uuid>,
    Option<Value>,
    Option<Value>,
);

/// Corpo e status de uma requisição de Engineering do tenant A.
async fn outcome(
    harness: &Harness,
    method: Method,
    path: &str,
    key: Option<Uuid>,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let response = harness
        .eng(Actor::ProductionManager, method, path, key, body)
        .await?;
    let status = response.status();
    let text = response.text().await?;
    let body = if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text)?
    };
    Ok((status, body))
}

async fn us5_cross_tenant(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let foreign = Actor::ForeignOwner;
    // Tenant B: versão aprovada e rascunho de revisão.
    let (b_draft, revision) = empty_draft(harness, foreign, world.foreign_variant).await?;
    let b_content = json!({
        "revision": revision,
        "items": [item(world.foreign_material, "direct_material", "1", "m", "0")],
        "operations": [operation(10, "Costura", world.foreign_center, Some(world.foreign_machine), "1", "1")]
    });
    let response = harness.put_content(foreign, b_draft, b_content).await?;
    let updated = expect(response, StatusCode::OK, "B content").await?;
    let response = harness
        .approve(foreign, b_draft, revision_of(&updated)?)
        .await?;
    let b_approved = expect(response, StatusCode::OK, "B approve").await?;
    let b_approved_id = id_of(&b_approved)?;
    let response = harness
        .eng(
            foreign,
            Method::POST,
            &format!("/variants/{}/specification-versions", world.foreign_variant),
            Some(Uuid::new_v4()),
            Some(json!({"source_version_id": b_approved_id})),
        )
        .await?;
    let b_revision = expect(response, StatusCode::CREATED, "B revision").await?;
    let b_revision_id = id_of(&b_revision)?;
    let b_audit_before: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit_events WHERE tenant_id = $1")
            .bind(harness.fixture.foreign_tenant_id)
            .fetch_one(&harness.database)
            .await?;

    // Tenant A: rascunho próprio para usar as referências do tenant B no corpo.
    let (a_draft, a_revision) =
        empty_draft(harness, Actor::ProductionManager, world.variant_g).await?;
    let missing = Uuid::new_v4();
    let create = |variant: Uuid| format!("/variants/{variant}/specification-versions");
    let version = |id: Uuid| format!("/specification-versions/{id}");
    let mut cases: Vec<CrossTenantCase> = vec![
        (
            "list",
            Method::GET,
            create(world.foreign_variant),
            create(missing),
            None,
            None,
            None,
        ),
        (
            "current",
            Method::GET,
            format!("{}/current", create(world.foreign_variant)),
            format!("{}/current", create(missing)),
            None,
            None,
            None,
        ),
        (
            "create on foreign variant",
            Method::POST,
            create(world.foreign_variant),
            create(missing),
            Some(Uuid::new_v4()),
            Some(json!({})),
            Some(json!({})),
        ),
        (
            "create from foreign source",
            Method::POST,
            create(world.variant_m),
            create(world.variant_m),
            Some(Uuid::new_v4()),
            Some(json!({"source_version_id": b_approved_id})),
            Some(json!({"source_version_id": missing})),
        ),
        (
            "get",
            Method::GET,
            version(b_approved_id),
            version(missing),
            None,
            None,
            None,
        ),
        (
            "replace",
            Method::PUT,
            version(b_revision_id),
            version(missing),
            None,
            Some(standard_content(&world, 1)),
            Some(standard_content(&world, 1)),
        ),
        (
            "delete",
            Method::DELETE,
            version(b_revision_id),
            version(missing),
            None,
            None,
            None,
        ),
        (
            "approve",
            Method::POST,
            format!("{}/approve", version(b_revision_id)),
            format!("{}/approve", version(missing)),
            None,
            Some(json!({"revision": 1})),
            Some(json!({"revision": 1})),
        ),
        (
            "obsolete",
            Method::POST,
            format!("{}/obsolete", version(b_approved_id)),
            format!("{}/obsolete", version(missing)),
            None,
            None,
            None,
        ),
    ];
    for (pointer, value, missing_value) in [
        (
            "/items/0/material_id",
            json!(world.foreign_material),
            json!(missing),
        ),
        (
            "/operations/0/work_center_id",
            json!(world.foreign_center),
            json!(missing),
        ),
        (
            "/operations/1/machine_id",
            json!(world.foreign_machine),
            json!(missing),
        ),
    ] {
        let mut foreign_body = standard_content(&world, a_revision);
        *foreign_body.pointer_mut(pointer).ok_or("pointer")? = value;
        let mut missing_body = standard_content(&world, a_revision);
        *missing_body.pointer_mut(pointer).ok_or("pointer")? = missing_value;
        cases.push((
            "replace with foreign reference",
            Method::PUT,
            version(a_draft),
            version(a_draft),
            None,
            Some(foreign_body),
            Some(missing_body),
        ));
    }
    for (label, method, foreign_path, missing_path, key, foreign_body, missing_body) in cases {
        let foreign_outcome =
            outcome(harness, method.clone(), &foreign_path, key, foreign_body).await?;
        let missing_outcome = outcome(
            harness,
            method,
            &missing_path,
            key.map(|_| Uuid::new_v4()),
            missing_body,
        )
        .await?;
        assert_eq!(
            foreign_outcome.0,
            StatusCode::NOT_FOUND,
            "{label}: {foreign_outcome:?}"
        );
        assert_eq!(foreign_outcome, missing_outcome, "{label}");
    }

    // Nada mudou no tenant B.
    let response = harness.get_version(foreign, b_approved_id).await?;
    assert_eq!(
        expect(response, StatusCode::OK, "B approved").await?,
        b_approved
    );
    let response = harness.get_version(foreign, b_revision_id).await?;
    assert_eq!(
        expect(response, StatusCode::OK, "B revision").await?,
        b_revision
    );
    let b_audit_after: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit_events WHERE tenant_id = $1")
            .bind(harness.fixture.foreign_tenant_id)
            .fetch_one(&harness.database)
            .await?;
    assert_eq!(b_audit_after, b_audit_before);
    Ok(())
}

#[tokio::test]
async fn materials_conversion_used_by_a_specification_item_cannot_be_removed() {
    run_with_server(|harness| Box::pin(conversion_in_use(harness))).await;
}

async fn conversion_in_use(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let (id, revision) = empty_draft(harness, Actor::ProductionManager, world.variant_m).await?;
    let mut content = standard_content(&world, revision);
    content["items"][0] = item(world.malha, "direct_material", "150", "cm", "0");
    let response = harness
        .put_content(Actor::ProductionManager, id, content)
        .await?;
    expect(response, StatusCode::OK, "item in cm").await?;
    let path = format!("/api/v1/admin/materials/{}/conversions/cm", world.malha);
    let response = harness
        .send(Actor::Owner, Method::DELETE, &path, None, None)
        .await?;
    let body = expect(response, StatusCode::CONFLICT, "remove conversion in use").await?;
    assert!(body["error"]["code"].is_string());
    assert!(body["error"]["message"].is_string());
    let units: Vec<String> = sqlx::query_scalar(
        "SELECT unit_code FROM materials_unit_conversions \
         WHERE tenant_id = $1 AND material_id = $2 ORDER BY unit_code",
    )
    .bind(harness.fixture.tenant_id)
    .bind(world.malha)
    .fetch_all(&harness.database)
    .await?;
    assert_eq!(units, vec!["cm".to_owned(), "m".to_owned()]);
    Ok(())
}
