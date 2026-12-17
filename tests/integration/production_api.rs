//! Ordens de produção: planejamento e reserva de materiais (Ciclo 20, ADR-023): HTTP +
//! PostgreSQL.
//!
//! Pré-requisitos: PostgreSQL do `compose.yaml` e a base dedicada `fdc_backend_test`, com as
//! variáveis de ambiente da aplicação (ver README).
//!
//! ```bash
//! TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
//! DATABASE_URL=$TEST_DATABASE_URL cargo test --locked --test production_api
//! ```
//!
//! Cada teste cria dois tenants e um usuário por papel, com identificadores exclusivos, monta
//! produto, variantes, materiais com saldo e custo, centros, máquina, taxas, versões aprovadas
//! da ficha e o custo padrão pelas APIs existentes e remove tudo ao final (ver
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

const PASSWORD: &str = "production-test-password-123";

/// Papéis do fixture. `ForeignOwner` é o proprietário do tenant B.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Actor {
    Owner,
    Administrator,
    ProductionManager,
    Auditor,
    InventoryManager,
    ProcurementManager,
    CatalogManager,
    MaterialsManager,
    CustomerManager,
    ForeignOwner,
}

const ACTORS: [Actor; 10] = [
    Actor::Owner,
    Actor::Administrator,
    Actor::ProductionManager,
    Actor::Auditor,
    Actor::InventoryManager,
    Actor::ProcurementManager,
    Actor::CatalogManager,
    Actor::MaterialsManager,
    Actor::CustomerManager,
    Actor::ForeignOwner,
];

impl Actor {
    const fn role_key(self) -> &'static str {
        match self {
            Self::Owner | Self::ForeignOwner => "owner",
            Self::Administrator => "administrator",
            Self::ProductionManager => "production_manager",
            Self::Auditor => "auditor",
            Self::InventoryManager => "inventory_manager",
            Self::ProcurementManager => "procurement_manager",
            Self::CatalogManager => "catalog_manager",
            Self::MaterialsManager => "materials_manager",
            Self::CustomerManager => "customer_manager",
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Owner => 0,
            Self::Administrator => 1,
            Self::ProductionManager => 2,
            Self::Auditor => 3,
            Self::InventoryManager => 4,
            Self::ProcurementManager => 5,
            Self::CatalogManager => 6,
            Self::MaterialsManager => 7,
            Self::CustomerManager => 8,
            Self::ForeignOwner => 9,
        }
    }
}

struct Fixture {
    tenant_id: Uuid,
    foreign_tenant_id: Uuid,
    user_ids: [Uuid; 10],
    emails: [String; 10],
}

impl Fixture {
    fn new() -> Self {
        let suffix = Uuid::new_v4();
        Self {
            tenant_id: Uuid::new_v4(),
            foreign_tenant_id: Uuid::new_v4(),
            user_ids: [(); 10].map(|()| Uuid::new_v4()),
            emails: ACTORS.map(|actor| {
                format!(
                    "production-{}-{}-{suffix}@example.test",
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

/// Um material da ficha principal: nome, unidade-base, quantidade por unidade, perda, tipo,
/// saldo inicial e custo da entrada.
struct MaterialSpec {
    name: &'static str,
    base_unit: &'static str,
    quantity: &'static str,
    loss: &'static str,
    kind: &'static str,
    stock: &'static str,
    unit_cost: &'static str,
}

/// Ficha da variante M. Para 50 unidades: malha 1,25 × 1,05 × 50 = 65,625 m (saldo 100 m),
/// botão 4 × 50 = 200 (saldo 1.000) e saco 1 × 1,02 × 50 = 51 (saldo 500).
const MAIN_MATERIALS: [MaterialSpec; 3] = [
    MaterialSpec {
        name: "Malha algodão",
        base_unit: "m",
        quantity: "1.25",
        loss: "5",
        kind: "direct_material",
        stock: "100",
        unit_cost: "20",
    },
    MaterialSpec {
        name: "Botão",
        base_unit: "unit",
        quantity: "4",
        loss: "0",
        kind: "direct_material",
        stock: "1000",
        unit_cost: "0.25",
    },
    MaterialSpec {
        name: "Saco plástico",
        base_unit: "unit",
        quantity: "1",
        loss: "2",
        kind: "packaging",
        stock: "500",
        unit_cost: "0.18",
    },
];

/// Cadastros de referência montados pelas APIs existentes (tenant A).
struct World {
    /// Variante M: versão vigente e custo padrão vigente.
    variant_m: Uuid,
    /// Variante G: versão vigente com a mesma ficha, sem custo padrão.
    variant_g: Uuid,
    /// Variante P: sem versão vigente.
    variant_p: Uuid,
    /// Variante arquivada depois de aprovar uma versão.
    variant_archived: Uuid,
    /// Materiais da ficha principal, na ordem de `MAIN_MATERIALS`.
    materials: Vec<Uuid>,
    /// Centros `CORTE` e `COST` e a máquina `RETA-01` em `COST`.
    corte: Uuid,
    cost: Uuid,
    reta: Uuid,
    /// Versão vigente da variante M.
    version_m: Uuid,
    /// Custo padrão vigente da variante M.
    standard_m: Uuid,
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

    /// Requisição a uma rota de Production (`/api/v1/admin/production{path}`).
    async fn production(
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
            &format!("/api/v1/admin/production{path}"),
            idempotency_key,
            body,
        )
        .await
    }

    /// Requisição sem sessão a um caminho absoluto da API.
    async fn anonymous(&self, method: Method, path: &str) -> TestResult<Response> {
        Ok(self
            .client
            .request(method, format!("{}{path}", self.url))
            .send()
            .await?)
    }

    /// Cria um cadastro de apoio por uma API existente e devolve o `id` da resposta `201`.
    async fn create_reference(&self, actor: Actor, path: &str, body: Value) -> TestResult<Uuid> {
        let response = self
            .send(actor, Method::POST, path, Some(Uuid::new_v4()), Some(body))
            .await?;
        let body = expect(response, StatusCode::CREATED, path).await?;
        id_of(&body)
    }

    /// Executa um comando de apoio e exige `2xx`.
    async fn command(
        &self,
        actor: Actor,
        method: Method,
        path: &str,
        body: Value,
    ) -> TestResult<Value> {
        let response = self
            .send(actor, method, path, Some(Uuid::new_v4()), Some(body))
            .await?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() {
            return Err(format!("{path} returned {status}: {text}").into());
        }
        if text.is_empty() {
            Ok(Value::Null)
        } else {
            Ok(serde_json::from_str(&text)?)
        }
    }

    /// Movimento de material pela API existente do Inventory; devolve a resposta.
    async fn material_movement(
        &self,
        material: Uuid,
        movement_type: &str,
        quantity: &str,
        unit: &str,
        unit_cost: Option<&str>,
    ) -> TestResult<Response> {
        let mut body = json!({"movement_type": movement_type, "quantity": quantity,
                              "unit_code": unit, "reason": "inventory_count"});
        if let Some(unit_cost) = unit_cost {
            body["unit_cost"] = json!(unit_cost);
            body["reason"] = json!("opening_stock");
        }
        self.send(
            Actor::Owner,
            Method::POST,
            &format!("/api/v1/admin/inventory/materials/{material}/movements"),
            Some(Uuid::new_v4()),
            Some(body),
        )
        .await
    }

    /// Saldo físico do material pela consulta de saldo existente do Inventory.
    async fn material_stock(&self, material: Uuid) -> TestResult<String> {
        let response = self
            .send(
                Actor::Owner,
                Method::GET,
                &format!("/api/v1/admin/inventory/materials/{material}/stock"),
                None,
                None,
            )
            .await?;
        let body = expect(response, StatusCode::OK, "material stock").await?;
        Ok(body["quantity"]
            .as_str()
            .ok_or_else(|| format!("missing stock quantity: {body}"))?
            .to_owned())
    }

    /// Disponibilidade por material pela nova rota do Inventory.
    async fn material_availability(&self, actor: Actor, material: Uuid) -> TestResult<Response> {
        self.send(
            actor,
            Method::GET,
            &format!("/api/v1/admin/inventory/materials/{material}/availability"),
            None,
            None,
        )
        .await
    }

    async fn labor_rate(&self, center: Uuid, hourly_rate: &str) -> TestResult<Uuid> {
        self.create_reference(
            Actor::Owner,
            &format!("/api/v1/admin/resources/work-centers/{center}/labor-rates"),
            json!({"hourly_rate": hourly_rate, "effective_from": "2020-01-01"}),
        )
        .await
    }

    /// Cria um rascunho, preenche com `items`/`operations` e aprova; devolve o id da versão.
    async fn approved_version(
        &self,
        variant: Uuid,
        items: Vec<Value>,
        operations: Vec<Value>,
    ) -> TestResult<Uuid> {
        let actor = Actor::Owner;
        let response = self
            .send(
                actor,
                Method::POST,
                &format!("/api/v1/admin/engineering/variants/{variant}/specification-versions"),
                Some(Uuid::new_v4()),
                Some(json!({})),
            )
            .await?;
        let draft = expect(response, StatusCode::CREATED, "create draft").await?;
        let version = id_of(&draft)?;
        let response = self
            .send(
                actor,
                Method::PUT,
                &format!("/api/v1/admin/engineering/specification-versions/{version}"),
                None,
                Some(json!({"revision": revision_of(&draft)?, "items": items,
                            "operations": operations})),
            )
            .await?;
        let filled = expect(response, StatusCode::OK, "fill draft").await?;
        let response = self
            .send(
                actor,
                Method::POST,
                &format!("/api/v1/admin/engineering/specification-versions/{version}/approve"),
                None,
                Some(json!({"revision": revision_of(&filled)?})),
            )
            .await?;
        expect(response, StatusCode::OK, "approve draft").await?;
        Ok(version)
    }

    /// Fixa o custo padrão vigente da variante pela API de Costing.
    async fn fix_standard(&self, variant: Uuid) -> TestResult<Uuid> {
        let response = self
            .send(
                Actor::Owner,
                Method::POST,
                &format!("/api/v1/admin/costing/variants/{variant}/standard-costs"),
                Some(Uuid::new_v4()),
                None,
            )
            .await?;
        let body = expect(response, StatusCode::CREATED, "fix standard cost").await?;
        id_of(&body)
    }

    /// Ações de auditoria de uma ordem, em ordem de gravação.
    async fn audit_actions(&self, order: Uuid) -> TestResult<Vec<String>> {
        Ok(sqlx::query_scalar(
            "SELECT action FROM audit_events \
             WHERE tenant_id = $1 AND entity_id = $2 AND entity_type = 'production_order' \
             ORDER BY occurred_at, id",
        )
        .bind(self.fixture.tenant_id)
        .bind(order)
        .fetch_all(&self.database)
        .await?)
    }

    /// Reservas (ativas e liberadas) de uma ordem na tabela do Inventory.
    async fn reservation_count(&self, order: Uuid, status: &str) -> TestResult<i64> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM inventory_material_reservations \
             WHERE tenant_id = $1 AND origin_id = $2 AND status = $3",
        )
        .bind(self.fixture.tenant_id)
        .bind(order)
        .bind(status)
        .fetch_one(&self.database)
        .await?)
    }

    /// Monta o mundo do tenant A pelas APIs existentes.
    async fn world(&self) -> TestResult<World> {
        let owner = Actor::Owner;
        let product = self
            .create_reference(
                owner,
                "/api/v1/admin/catalog/products",
                json!({"name": "Camiseta básica"}),
            )
            .await?;
        let variants_path = format!("/api/v1/admin/catalog/products/{product}/variants");
        let variant_m = self
            .create_reference(owner, &variants_path, variant_body("CAM-M", "M"))
            .await?;
        let variant_g = self
            .create_reference(owner, &variants_path, variant_body("CAM-G", "G"))
            .await?;
        let variant_p = self
            .create_reference(owner, &variants_path, variant_body("CAM-P", "P"))
            .await?;
        let variant_archived = self
            .create_reference(owner, &variants_path, variant_body("CAM-GG", "GG"))
            .await?;

        let category = self
            .create_reference(
                owner,
                "/api/v1/admin/materials/categories",
                json!({"name": "Insumos"}),
            )
            .await?;
        let mut materials = Vec::new();
        for spec in &MAIN_MATERIALS {
            let material = self
                .create_reference(
                    owner,
                    "/api/v1/admin/materials",
                    json!({"name": spec.name, "category_id": category, "base_unit": spec.base_unit}),
                )
                .await?;
            let response = self
                .material_movement(
                    material,
                    "inbound",
                    spec.stock,
                    spec.base_unit,
                    Some(spec.unit_cost),
                )
                .await?;
            expect(response, StatusCode::CREATED, "opening stock").await?;
            materials.push(material);
        }

        let centers = "/api/v1/admin/resources/work-centers";
        let corte = self
            .create_reference(owner, centers, json!({"name": "Corte", "code": "CORTE"}))
            .await?;
        let cost = self
            .create_reference(owner, centers, json!({"name": "Costura", "code": "COST"}))
            .await?;
        self.labor_rate(corte, "25").await?;
        self.labor_rate(cost, "30").await?;
        let reta = self
            .create_reference(
                owner,
                "/api/v1/admin/resources/machines",
                json!({"name": "Reta industrial", "code": "RETA-01", "work_center_id": cost}),
            )
            .await?;
        self.create_reference(
            owner,
            &format!("/api/v1/admin/resources/machines/{reta}/rates"),
            json!({"depreciation_per_hour": "4", "energy_per_hour": "1.5",
                   "maintenance_per_hour": "0.5", "effective_from": "2020-01-01"}),
        )
        .await?;
        self.create_reference(
            owner,
            "/api/v1/admin/costing/overhead-rates",
            json!({"hourly_rate": "30", "effective_from": "2020-01-01"}),
        )
        .await?;

        let items: Vec<Value> = MAIN_MATERIALS
            .iter()
            .zip(&materials)
            .map(|(spec, material)| {
                item(
                    *material,
                    spec.kind,
                    spec.quantity,
                    spec.base_unit,
                    spec.loss,
                )
            })
            .collect();
        let operations = vec![
            operation(10, "Corte", corte, None, "15", "0.75"),
            operation(20, "Costura", cost, Some(reta), "20", "12"),
            operation(30, "Preparação da embalagem", cost, None, "10", "0"),
        ];
        let version_m = self
            .approved_version(variant_m, items.clone(), operations.clone())
            .await?;
        self.approved_version(variant_g, items.clone(), operations.clone())
            .await?;
        self.approved_version(variant_archived, items, operations)
            .await?;
        self.command(
            owner,
            Method::POST,
            &format!("/api/v1/admin/catalog/variants/{variant_archived}/archive"),
            json!({}),
        )
        .await?;
        let standard_m = self.fix_standard(variant_m).await?;
        Ok(World {
            variant_m,
            variant_g,
            variant_p,
            variant_archived,
            materials,
            corte,
            cost,
            reta,
            version_m,
            standard_m,
        })
    }

    /// Cria uma ordem e exige `201`.
    async fn create_order(&self, variant: Uuid, quantity: i64) -> TestResult<Value> {
        let response = self
            .production(
                Actor::ProductionManager,
                Method::POST,
                "/orders",
                Some(Uuid::new_v4()),
                Some(json!({"variant_id": variant, "quantity": quantity})),
            )
            .await?;
        expect(response, StatusCode::CREATED, "create order").await
    }

    /// Cria e planeja uma ordem; devolve a ordem planejada.
    async fn planned_order(&self, variant: Uuid, quantity: i64) -> TestResult<Value> {
        let draft = self.create_order(variant, quantity).await?;
        let order = id_of(&draft)?;
        let response = self
            .production(
                Actor::ProductionManager,
                Method::POST,
                &format!("/orders/{order}/plan"),
                None,
                Some(json!({"revision": revision_of(&draft)?})),
            )
            .await?;
        expect(response, StatusCode::OK, "plan order").await
    }

    /// Libera uma ordem e devolve a resposta.
    async fn release(&self, actor: Actor, order: Uuid) -> TestResult<Response> {
        self.production(
            actor,
            Method::POST,
            &format!("/orders/{order}/release"),
            None,
            None,
        )
        .await
    }

    /// Cancela uma ordem e devolve a resposta.
    async fn cancel(&self, actor: Actor, order: Uuid, reason: &str) -> TestResult<Response> {
        self.production(
            actor,
            Method::POST,
            &format!("/orders/{order}/cancel"),
            None,
            Some(json!({"reason": reason})),
        )
        .await
    }

    /// Consulta uma ordem e exige `200`.
    async fn get_order(&self, order: Uuid) -> TestResult<Value> {
        let response = self
            .production(
                Actor::ProductionManager,
                Method::GET,
                &format!("/orders/{order}"),
                None,
                None,
            )
            .await?;
        expect(response, StatusCode::OK, "get order").await
    }
}

fn variant_body(sku: &str, size: &str) -> Value {
    json!({"sku": format!("{sku}-{}", Uuid::new_v4().simple()),
           "options": [{"name": "Tamanho", "value": size}]})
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
                panic!("production fixture setup failed: {error}; cleanup failed: {cleanup_error}")
            });
        panic!("production fixture must be inserted: {error}");
    }

    let result = serve(database.clone(), fixture, flow).await;
    let (fixture, result) = match result {
        Ok(pair) => pair,
        Err(error) => panic!("production server could not start: {error}"),
    };
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("production fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("production HTTP flow failed: {error}"));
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
         VALUES ($1, 'Production A', $2), ($3, 'Production B', $4)",
    )
    .bind(fixture.tenant_id)
    .bind(format!("production-a-{}", fixture.tenant_id))
    .bind(fixture.foreign_tenant_id)
    .bind(format!("production-b-{}", fixture.foreign_tenant_id))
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

/// Remove os dados dos dois tenants. A remoção do tenant apaga em cascata cadastros, estoque,
/// reservas, fichas técnicas, custos e ordens de produção (migrations 0024 a 0026), então a
/// limpeza só remove as sessões, os tenants e os usuários do teste.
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
        serde_json::from_str(&text).unwrap_or(Value::String(text))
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

/// Compara um campo da resposta com o texto esperado.
fn assert_text(body: &Value, pointer: &str, expected: &str) -> TestResult<()> {
    let actual = body.pointer(pointer);
    if actual != Some(&Value::String(expected.to_owned())) {
        return Err(format!("{pointer}: expected {expected:?}, got {actual:?} in {body}").into());
    }
    Ok(())
}

/// Confere uma condição com uma mensagem de contexto.
fn ensure(condition: bool, message: impl Into<String>) -> TestResult<()> {
    if condition {
        Ok(())
    } else {
        Err(message.into().into())
    }
}

// --- US2: criação, edição, especificação e planejamento (T019) ---

fn order_body(variant: Uuid, quantity: i64) -> Value {
    json!({"variant_id": variant, "quantity": quantity})
}

#[tokio::test]
async fn production_manager_creates_edits_and_plans_orders() {
    run_with_server(|harness| Box::pin(create_edit_plan_flow(harness))).await;
}

async fn create_edit_plan_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let key = Uuid::new_v4();
    let body = json!({"variant_id": world.variant_m, "quantity": 50,
                      "due_date": "2027-01-31", "note": "Coleção verão"});
    let response = harness
        .production(
            manager,
            Method::POST,
            "/orders",
            Some(key),
            Some(body.clone()),
        )
        .await?;
    let created = expect(response, StatusCode::CREATED, "create order").await?;
    let order = id_of(&created)?;
    assert_text(&created, "/status", "draft")?;
    assert_text(&created, "/due_date", "2027-01-31")?;
    assert_text(&created, "/note", "Coleção verão")?;
    assert_text(
        &created,
        "/specification_version_id",
        &world.version_m.to_string(),
    )?;
    assert_text(
        &created,
        "/created_by/user_id",
        &harness.fixture.user_id(manager).to_string(),
    )?;
    ensure(
        created["number"] == json!(1),
        format!("number 1: {created}"),
    )?;
    ensure(
        created["revision"] == json!(1),
        format!("revision 1: {created}"),
    )?;
    ensure(
        created["quantity"] == json!(50),
        format!("quantity: {created}"),
    )?;
    ensure(
        created["specification_version_number"] == json!(1),
        format!("version number: {created}"),
    )?;
    for empty in ["/materials", "/operations", "/reservations"] {
        ensure(
            created.pointer(empty) == Some(&json!([])),
            format!("{empty} must start empty: {created}"),
        )?;
    }
    for null in ["/standard_cost_id", "/planned", "/released", "/cancelled"] {
        ensure(
            created.pointer(null) == Some(&Value::Null),
            format!("{null} must be null: {created}"),
        )?;
    }
    ensure(created["created_at"].is_string(), "created_at")?;

    // Idempotência: mesma chave e corpo → mesma ordem, um único evento.
    let response = harness
        .production(manager, Method::POST, "/orders", Some(key), Some(body))
        .await?;
    let replay = expect(response, StatusCode::CREATED, "replay").await?;
    ensure(replay == created, format!("replay differs: {replay}"))?;
    let response = harness
        .production(
            manager,
            Method::POST,
            "/orders",
            Some(key),
            Some(order_body(world.variant_m, 51)),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "idempotency_key_reused",
        "key reused",
    )
    .await?;
    let second = harness.create_order(world.variant_m, 10).await?;
    ensure(second["number"] == json!(2), format!("number 2: {second}"))?;

    // Regras da criação.
    for (variant, status, code) in [
        (
            world.variant_archived,
            StatusCode::CONFLICT,
            "archived_variant",
        ),
        (
            world.variant_p,
            StatusCode::CONFLICT,
            "no_current_specification",
        ),
        (Uuid::new_v4(), StatusCode::NOT_FOUND, "not_found"),
    ] {
        let response = harness
            .production(
                manager,
                Method::POST,
                "/orders",
                Some(Uuid::new_v4()),
                Some(order_body(variant, 5)),
            )
            .await?;
        expect_error(response, status, code, "create rule").await?;
    }
    for (body, context) in [
        (order_body(world.variant_m, 0), "quantity 0"),
        (order_body(world.variant_m, 1_000_001), "quantity too large"),
        (
            json!({"variant_id": world.variant_m, "quantity": 5, "note": ""}),
            "empty note",
        ),
        (
            json!({"variant_id": world.variant_m, "quantity": 5, "due_date": "2027-02-30"}),
            "invalid date",
        ),
        (
            json!({"variant_id": world.variant_m, "quantity": 5, "cost": "1"}),
            "extra field",
        ),
        (
            json!({"variant_id": "x", "quantity": 5}),
            "invalid variant id",
        ),
    ] {
        let response = harness
            .production(
                manager,
                Method::POST,
                "/orders",
                Some(Uuid::new_v4()),
                Some(body),
            )
            .await?;
        expect_error(
            response,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            context,
        )
        .await?;
    }
    let response = harness
        .production(
            manager,
            Method::POST,
            "/orders",
            None,
            Some(order_body(world.variant_m, 5)),
        )
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "missing key",
    )
    .await?;

    // Edição do rascunho: substituição completa, com revisão.
    let response = harness
        .production(
            manager,
            Method::PUT,
            &format!("/orders/{order}"),
            None,
            Some(json!({"revision": 1, "quantity": 50, "note": "Lote 7"})),
        )
        .await?;
    let updated = expect(response, StatusCode::OK, "update draft").await?;
    ensure(
        updated["revision"] == json!(2),
        format!("revision 2: {updated}"),
    )?;
    ensure(updated["due_date"].is_null(), "omitted due_date is cleared")?;
    assert_text(&updated, "/note", "Lote 7")?;
    let response = harness
        .production(
            manager,
            Method::PUT,
            &format!("/orders/{order}"),
            None,
            Some(json!({"revision": 1, "quantity": 60})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "stale_revision",
        "stale update",
    )
    .await?;
    let response = harness
        .production(
            manager,
            Method::PUT,
            &format!("/orders/{order}"),
            None,
            Some(json!({"revision": 2, "quantity": 0})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "update quantity 0",
    )
    .await?;

    // Planejamento: snapshot da ficha e do roteiro.
    let response = harness
        .production(
            manager,
            Method::POST,
            &format!("/orders/{order}/plan"),
            None,
            Some(json!({"revision": 2})),
        )
        .await?;
    let planned = expect(response, StatusCode::OK, "plan").await?;
    assert_text(&planned, "/status", "planned")?;
    ensure(
        planned["revision"] == json!(3),
        format!("revision 3: {planned}"),
    )?;
    assert_text(
        &planned,
        "/planned/user_id",
        &harness.fixture.user_id(manager).to_string(),
    )?;
    let expected_materials = [
        (1, "1.25", "m", "5", "65.625", "direct_material"),
        (2, "4", "unit", "0", "200", "direct_material"),
        (3, "1", "unit", "2", "51", "packaging"),
    ];
    let materials = planned["materials"]
        .as_array()
        .ok_or("materials must be an array")?;
    ensure(materials.len() == 3, format!("three materials: {planned}"))?;
    for (index, (position, base, unit, loss, required, kind)) in
        expected_materials.iter().enumerate()
    {
        let line = &materials[index];
        ensure(
            line["position"] == json!(position),
            format!("position: {line}"),
        )?;
        assert_text(line, "/material_id", &world.materials[index].to_string())?;
        assert_text(line, "/base_quantity", base)?;
        assert_text(line, "/base_unit", unit)?;
        assert_text(line, "/planned_loss_percent", loss)?;
        assert_text(line, "/required_quantity", required)?;
        assert_text(line, "/kind", kind)?;
    }
    let expected_operations = [
        (10, "Corte", world.corte, None, "15", "0.75", "52.5"),
        (
            20,
            "Costura",
            world.cost,
            Some(world.reta),
            "20",
            "12",
            "620",
        ),
        (
            30,
            "Preparação da embalagem",
            world.cost,
            None,
            "10",
            "0",
            "10",
        ),
    ];
    let operations = planned["operations"]
        .as_array()
        .ok_or("operations must be an array")?;
    ensure(
        operations.len() == 3,
        format!("three operations: {planned}"),
    )?;
    for (line, (sequence, name, center, machine, setup, per_unit, total)) in
        operations.iter().zip(expected_operations)
    {
        ensure(line["sequence"] == json!(sequence), format!("{line}"))?;
        ensure(line["id"].is_string(), format!("operation id: {line}"))?;
        assert_text(line, "/name", name)?;
        assert_text(line, "/work_center_id", &center.to_string())?;
        ensure(
            line["machine_id"] == json!(machine),
            format!("machine: {line}"),
        )?;
        assert_text(line, "/setup_minutes", setup)?;
        assert_text(line, "/per_unit_minutes", per_unit)?;
        assert_text(line, "/planned_minutes", total)?;
        assert_text(line, "/status", "pending")?;
    }
    let fetched = harness.get_order(order).await?;
    ensure(
        fetched == planned,
        format!("get differs from plan: {fetched}"),
    )?;

    // Fora de `draft`, editar e planejar são transições inválidas.
    for (method, path, body) in [
        (
            Method::PUT,
            format!("/orders/{order}"),
            json!({"revision": 3, "quantity": 10}),
        ),
        (
            Method::POST,
            format!("/orders/{order}/plan"),
            json!({"revision": 1}),
        ),
        (
            Method::POST,
            format!("/orders/{order}/refresh-specification"),
            json!({"revision": 3}),
        ),
    ] {
        let response = harness
            .production(manager, method, &path, None, Some(body))
            .await?;
        expect_error(response, StatusCode::CONFLICT, "invalid_transition", &path).await?;
    }
    let actions = harness.audit_actions(order).await?;
    ensure(
        actions
            == [
                "production.order.created",
                "production.order.updated",
                "production.order.planned",
            ],
        format!("audit actions: {actions:?}"),
    )?;
    let missing = Uuid::new_v4();
    let response = harness
        .production(
            manager,
            Method::GET,
            &format!("/orders/{missing}"),
            None,
            None,
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "missing order",
    )
    .await?;
    let response = harness
        .production(manager, Method::GET, "/orders/not-a-uuid", None, None)
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "invalid order id",
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn planned_snapshot_survives_new_versions_and_drafts_follow_refresh() {
    run_with_server(|harness| Box::pin(snapshot_and_refresh_flow(harness))).await;
}

async fn snapshot_and_refresh_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let planned = harness.planned_order(world.variant_g, 10).await?;
    let planned_id = id_of(&planned)?;
    let draft = harness.create_order(world.variant_g, 4).await?;
    let draft_id = id_of(&draft)?;

    // Nova versão de G: só a malha, 2 m; a ordem planejada mantém o snapshot (SC-003).
    let new_version = harness
        .approved_version(
            world.variant_g,
            vec![item(world.materials[0], "direct_material", "2", "m", "0")],
            vec![operation(10, "Corte", world.corte, None, "5", "1")],
        )
        .await?;
    let unchanged = harness.get_order(planned_id).await?;
    ensure(
        unchanged == planned,
        format!("planned order changed: {unchanged}"),
    )?;

    let response = harness
        .production(
            manager,
            Method::POST,
            &format!("/orders/{draft_id}/plan"),
            None,
            Some(json!({"revision": 1})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "specification_not_current",
        "plan obsolete version",
    )
    .await?;
    let response = harness
        .production(
            manager,
            Method::POST,
            &format!("/orders/{draft_id}/refresh-specification"),
            None,
            Some(json!({"revision": 2})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "stale_revision",
        "stale refresh",
    )
    .await?;
    let response = harness
        .production(
            manager,
            Method::POST,
            &format!("/orders/{draft_id}/refresh-specification"),
            None,
            Some(json!({"revision": 1})),
        )
        .await?;
    let refreshed = expect(response, StatusCode::OK, "refresh").await?;
    assert_text(
        &refreshed,
        "/specification_version_id",
        &new_version.to_string(),
    )?;
    ensure(
        refreshed["specification_version_number"] == json!(2),
        format!("version 2: {refreshed}"),
    )?;
    ensure(
        refreshed["revision"] == json!(2),
        "refresh increments revision",
    )?;
    let response = harness
        .production(
            manager,
            Method::POST,
            &format!("/orders/{draft_id}/plan"),
            None,
            Some(json!({"revision": 2})),
        )
        .await?;
    let replanned = expect(response, StatusCode::OK, "plan refreshed").await?;
    let materials = replanned["materials"]
        .as_array()
        .ok_or("materials must be an array")?;
    ensure(materials.len() == 1, format!("one material: {replanned}"))?;
    assert_text(&materials[0], "/required_quantity", "8")?;
    let actions = harness.audit_actions(draft_id).await?;
    ensure(
        actions
            == [
                "production.order.created",
                "production.order.specification_refreshed",
                "production.order.planned",
            ],
        format!("audit actions: {actions:?}"),
    )?;
    for (path, body) in [
        (format!("/orders/{draft_id}/plan"), json!({"revision": 0})),
        (
            format!("/orders/{draft_id}/plan"),
            json!({"revision": 2, "extra": true}),
        ),
        (format!("/orders/{draft_id}/plan"), json!({})),
    ] {
        let response = harness
            .production(manager, Method::POST, &path, None, Some(body))
            .await?;
        expect_error(
            response,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            &path,
        )
        .await?;
    }
    Ok(())
}

// --- US3: disponibilidade e liberação com reserva (T030) ---

/// Envia as requisições ao mesmo tempo (tarefas `tokio` liberadas juntas por uma `Barrier`) e
/// devolve status e corpo de cada uma, na ordem dos caminhos.
async fn concurrently(
    harness: &Harness,
    actor: Actor,
    requests: Vec<(Method, String, Option<Value>)>,
) -> TestResult<Vec<(StatusCode, Value)>> {
    let token = harness.token(actor).await?;
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(requests.len()));
    let mut tasks = Vec::new();
    for (method, path, body) in requests {
        let client = harness.client.clone();
        let token = token.clone();
        let url = format!("{}/api/v1/admin/production{path}", harness.url);
        let barrier = barrier.clone();
        tasks.push(tokio::spawn(async move {
            let mut request = client.request(method, url).bearer_auth(token);
            if let Some(body) = body {
                request = request.json(&body);
            }
            barrier.wait().await;
            let response = request.send().await?;
            let status = response.status();
            let text = response.text().await?;
            let body = if text.is_empty() {
                Value::Null
            } else {
                serde_json::from_str(&text).unwrap_or(Value::String(text))
            };
            Ok::<_, Box<dyn Error + Send + Sync>>((status, body))
        }));
    }
    let mut results = Vec::new();
    for task in tasks {
        results.push(task.await??);
    }
    Ok(results)
}

impl Harness {
    async fn availability(&self, actor: Actor, order: Uuid) -> TestResult<Response> {
        self.production(
            actor,
            Method::GET,
            &format!("/orders/{order}/availability"),
            None,
            None,
        )
        .await
    }

    /// Soma das reservas ativas de um material no tenant A.
    async fn active_reserved(&self, material: Uuid) -> TestResult<String> {
        let total: rust_decimal::Decimal = sqlx::query_scalar(
            "SELECT COALESCE(SUM(quantity), 0)::numeric FROM inventory_material_reservations \
             WHERE tenant_id = $1 AND material_id = $2 AND status = 'active'",
        )
        .bind(self.fixture.tenant_id)
        .bind(material)
        .fetch_one(&self.database)
        .await?;
        Ok(total.normalize().to_string())
    }

    async fn set_material_status(&self, material: Uuid, status: &str) -> TestResult<()> {
        self.command(
            Actor::Owner,
            Method::PUT,
            &format!("/api/v1/admin/materials/{material}/status"),
            json!({"status": status}),
        )
        .await?;
        Ok(())
    }
}

/// Linha de disponibilidade do material na resposta.
fn availability_line(body: &Value, material: Uuid) -> TestResult<&Value> {
    body["materials"]
        .as_array()
        .and_then(|lines| {
            lines
                .iter()
                .find(|line| line["material_id"] == json!(material))
        })
        .ok_or_else(|| format!("material {material} missing in {body}").into())
}

/// Nenhuma chave da resposta fala de custo, valor ou taxa, exceto o identificador do padrão.
fn assert_no_cost_fields(body: &Value) -> TestResult<()> {
    fn walk(value: &Value, found: &mut Vec<String>) {
        match value {
            Value::Object(map) => {
                for (key, value) in map {
                    let lowered = key.to_lowercase();
                    if key != "standard_cost_id"
                        && (lowered.contains("cost")
                            || lowered.contains("value")
                            || lowered.contains("rate")
                            || lowered.contains("price"))
                    {
                        found.push(key.clone());
                    }
                    walk(value, found);
                }
            }
            Value::Array(items) => items.iter().for_each(|item| walk(item, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    walk(body, &mut found);
    ensure(found.is_empty(), format!("cost fields {found:?} in {body}"))
}

#[tokio::test]
async fn release_reserves_materials_and_freezes_the_standard_cost() {
    run_with_server(|harness| Box::pin(release_flow(harness))).await;
}

async fn release_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let malha = world.materials[0];
    let planned = harness.planned_order(world.variant_m, 50).await?;
    let order = id_of(&planned)?;

    let response = harness.availability(Actor::Auditor, order).await?;
    let before = expect(response, StatusCode::OK, "availability before release").await?;
    assert_no_cost_fields(&before)?;
    assert_text(&before, "/status", "planned")?;
    ensure(before["releasable"] == json!(true), format!("{before}"))?;
    let line = availability_line(&before, malha)?;
    for (field, expected) in [
        ("/required_quantity", "65.625"),
        ("/on_hand", "100"),
        ("/reserved_by_others", "0"),
        ("/reserved_for_order", "0"),
        ("/available_for_order", "100"),
        ("/shortage", "0"),
    ] {
        assert_text(line, field, expected)?;
    }
    let draft = harness.create_order(world.variant_m, 5).await?;
    let response = harness.availability(manager, id_of(&draft)?).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "not_planned",
        "draft availability",
    )
    .await?;

    // Liberar: reservas ativas, padrão congelado, saldo físico inalterado (SC-002).
    let response = harness.release(manager, order).await?;
    let released = expect(response, StatusCode::OK, "release").await?;
    assert_no_cost_fields(&released)?;
    assert_text(&released, "/status", "released")?;
    assert_text(
        &released,
        "/standard_cost_id",
        &world.standard_m.to_string(),
    )?;
    assert_text(
        &released,
        "/released/user_id",
        &harness.fixture.user_id(manager).to_string(),
    )?;
    let reservations = released["reservations"]
        .as_array()
        .ok_or("reservations must be an array")?;
    ensure(
        reservations.len() == 3,
        format!("three reservations: {released}"),
    )?;
    for (material, quantity) in world.materials.iter().zip(["65.625", "200", "51"]) {
        let reservation = reservations
            .iter()
            .find(|reservation| reservation["material_id"] == json!(material))
            .ok_or_else(|| format!("reservation of {material} missing: {released}"))?;
        assert_text(reservation, "/quantity", quantity)?;
        assert_text(reservation, "/status", "active")?;
        ensure(reservation["released_at"].is_null(), "active reservation")?;
    }
    ensure(
        harness.material_stock(malha).await? == "100",
        "physical stock must not change",
    )?;
    let response = harness.availability(manager, order).await?;
    let after = expect(response, StatusCode::OK, "availability after release").await?;
    let line = availability_line(&after, malha)?;
    assert_text(line, "/reserved_for_order", "65.625")?;
    assert_text(line, "/reserved_by_others", "0")?;
    assert_text(line, "/available_for_order", "100")?;
    ensure(after["releasable"] == json!(true), format!("{after}"))?;

    // Outra ordem enxerga o reservado como indisponível.
    let second = harness.planned_order(world.variant_m, 10).await?;
    let second_id = id_of(&second)?;
    let response = harness.availability(manager, second_id).await?;
    let other = expect(response, StatusCode::OK, "second availability").await?;
    let line = availability_line(&other, malha)?;
    assert_text(line, "/reserved_by_others", "65.625")?;
    assert_text(line, "/available_for_order", "34.375")?;
    assert_text(line, "/required_quantity", "13.125")?;

    // Repetir a liberação: mesma ordem, sem nova reserva nem evento.
    let response = harness.release(manager, order).await?;
    let again = expect(response, StatusCode::OK, "release again").await?;
    ensure(
        again == released,
        format!("repeated release differs: {again}"),
    )?;
    ensure(
        harness.reservation_count(order, "active").await? == 3,
        "three active",
    )?;
    let actions = harness.audit_actions(order).await?;
    ensure(
        actions
            .iter()
            .filter(|action| *action == "production.order.released")
            .count()
            == 1,
        format!("one released event: {actions:?}"),
    )?;

    // Novo padrão depois da liberação não muda a ordem.
    let new_standard = harness.fix_standard(world.variant_m).await?;
    ensure(new_standard != world.standard_m, "a new standard was fixed")?;
    let fetched = harness.get_order(order).await?;
    assert_text(&fetched, "/standard_cost_id", &world.standard_m.to_string())?;

    // Falta de material: nada reservado, ordem continua planejada.
    let short = harness.planned_order(world.variant_m, 30).await?;
    let short_id = id_of(&short)?;
    let response = harness.release(manager, short_id).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "insufficient_availability",
        "shortage",
    )
    .await?;
    ensure(
        harness.reservation_count(short_id, "active").await? == 0,
        "no reservation",
    )?;
    let unchanged = harness.get_order(short_id).await?;
    assert_text(&unchanged, "/status", "planned")?;

    // Sem custo padrão vigente; depois, variante arquivada vem antes do padrão.
    let without_standard = harness.planned_order(world.variant_g, 2).await?;
    let without_standard_id = id_of(&without_standard)?;
    let response = harness.release(manager, without_standard_id).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "no_standard_cost",
        "no standard",
    )
    .await?;
    harness
        .command(
            Actor::Owner,
            Method::POST,
            &format!("/api/v1/admin/catalog/variants/{}/archive", world.variant_g),
            json!({}),
        )
        .await?;
    let response = harness.release(manager, without_standard_id).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "archived_variant",
        "archived",
    )
    .await?;

    // Material inativo.
    harness
        .set_material_status(world.materials[2], "inactive")
        .await?;
    let response = harness.release(manager, second_id).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "inactive_reference",
        "inactive material",
    )
    .await?;
    ensure(
        harness.reservation_count(second_id, "active").await? == 0,
        "no reservation",
    )?;
    harness
        .set_material_status(world.materials[2], "active")
        .await?;
    let response = harness.release(manager, second_id).await?;
    expect(response, StatusCode::OK, "release after reactivation").await?;

    // Liberar rascunho é transição inválida.
    let response = harness.release(manager, id_of(&draft)?).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "invalid_transition",
        "release draft",
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn concurrent_releases_never_reserve_more_than_the_balance() {
    run_with_server(|harness| Box::pin(concurrent_release_flow(harness))).await;
}

async fn concurrent_release_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let malha = world.materials[0];
    // 30 unidades exigem 39,375 m de malha: só duas das cinco cabem nos 100 m.
    let mut orders = Vec::new();
    for _ in 0..5 {
        orders.push(id_of(&harness.planned_order(world.variant_m, 30).await?)?);
    }
    let requests = orders
        .iter()
        .map(|order| (Method::POST, format!("/orders/{order}/release"), None))
        .collect();
    let results = concurrently(harness, manager, requests).await?;
    let released = results
        .iter()
        .filter(|(status, _)| *status == StatusCode::OK)
        .count();
    let short = results
        .iter()
        .filter(|(status, body)| {
            *status == StatusCode::CONFLICT && error_code(body) == "insufficient_availability"
        })
        .count();
    ensure(released == 2 && short == 3, format!("{results:?}"))?;
    ensure(
        harness.active_reserved(malha).await? == "78.75",
        "total reserved must fit the balance",
    )?;

    // Duas liberações simultâneas da mesma ordem: uma reserva por material.
    let single = id_of(&harness.planned_order(world.variant_m, 1).await?)?;
    let requests = (0..2)
        .map(|_| (Method::POST, format!("/orders/{single}/release"), None))
        .collect();
    let results = concurrently(harness, manager, requests).await?;
    ensure(
        results.iter().all(|(status, _)| *status == StatusCode::OK),
        format!("{results:?}"),
    )?;
    ensure(
        harness.reservation_count(single, "active").await? == 3,
        "one reservation per material",
    )?;
    let actions = harness.audit_actions(single).await?;
    ensure(
        actions
            .iter()
            .filter(|action| *action == "production.order.released")
            .count()
            == 1,
        format!("one released event: {actions:?}"),
    )?;
    Ok(())
}

// --- US4: cancelamento (T039) ---

#[tokio::test]
async fn cancellation_releases_reservations_idempotently() {
    run_with_server(|harness| Box::pin(cancellation_flow(harness))).await;
}

async fn cancellation_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let malha = world.materials[0];

    // Rascunho e planejada: cancelamento direto, com motivo e um evento.
    let draft = id_of(&harness.create_order(world.variant_m, 5).await?)?;
    let response = harness.cancel(manager, draft, "Pedido desistido").await?;
    let cancelled = expect(response, StatusCode::OK, "cancel draft").await?;
    assert_text(&cancelled, "/status", "cancelled")?;
    assert_text(&cancelled, "/cancelled/reason", "Pedido desistido")?;
    assert_text(
        &cancelled,
        "/cancelled/user_id",
        &harness.fixture.user_id(manager).to_string(),
    )?;
    ensure(
        cancelled["standard_cost_id"].is_null(),
        "no standard on draft",
    )?;
    let planned = id_of(&harness.planned_order(world.variant_m, 5).await?)?;
    let response = harness.cancel(manager, planned, "Sem demanda").await?;
    expect(response, StatusCode::OK, "cancel planned").await?;
    let response = harness.availability(manager, planned).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "not_planned",
        "cancelled availability",
    )
    .await?;

    // Liberada: reservas liberadas com o motivo; disponibilidade volta ao valor anterior.
    let order = id_of(&harness.planned_order(world.variant_m, 50).await?)?;
    let other = id_of(&harness.planned_order(world.variant_m, 10).await?)?;
    let response = harness.availability(manager, other).await?;
    let before = expect(response, StatusCode::OK, "availability before").await?;
    let response = harness.release(manager, order).await?;
    expect(response, StatusCode::OK, "release").await?;
    let response = harness.availability(manager, other).await?;
    let during = expect(response, StatusCode::OK, "availability during").await?;
    assert_text(
        availability_line(&during, malha)?,
        "/available_for_order",
        "34.375",
    )?;
    let response = harness.cancel(manager, order, "Cliente cancelou").await?;
    let cancelled = expect(response, StatusCode::OK, "cancel released").await?;
    assert_text(&cancelled, "/status", "cancelled")?;
    assert_text(
        &cancelled,
        "/standard_cost_id",
        &world.standard_m.to_string(),
    )?;
    let reservations = cancelled["reservations"]
        .as_array()
        .ok_or("reservations must be an array")?;
    ensure(
        reservations.len() == 3
            && reservations.iter().all(|reservation| {
                reservation["status"] == json!("released") && reservation["released_at"].is_string()
            }),
        format!("released reservations: {cancelled}"),
    )?;
    let reasons: Vec<String> = sqlx::query_scalar(
        "SELECT release_reason FROM inventory_material_reservations \
         WHERE tenant_id = $1 AND origin_id = $2",
    )
    .bind(harness.fixture.tenant_id)
    .bind(order)
    .fetch_all(&harness.database)
    .await?;
    ensure(
        reasons.len() == 3 && reasons.iter().all(|reason| reason == "Cliente cancelou"),
        format!("release reasons: {reasons:?}"),
    )?;
    let response = harness.availability(manager, other).await?;
    let after = expect(response, StatusCode::OK, "availability after").await?;
    ensure(
        after == before,
        format!("availability differs: {after} vs {before}"),
    )?;

    // Repetir: mesma resposta, sem novo evento nem nova liberação (SC-005).
    let response = harness.cancel(manager, order, "Outro motivo").await?;
    let again = expect(response, StatusCode::OK, "cancel again").await?;
    ensure(
        again == cancelled,
        format!("repeated cancel differs: {again}"),
    )?;
    let actions = harness.audit_actions(order).await?;
    ensure(
        actions
            .iter()
            .filter(|action| *action == "production.order.cancelled")
            .count()
            == 1,
        format!("one cancelled event: {actions:?}"),
    )?;

    // Ordem cancelada não volta: editar, planejar e liberar são transições inválidas.
    for (method, path, body) in [
        (
            Method::PUT,
            format!("/orders/{draft}"),
            Some(json!({"revision": 2, "quantity": 3})),
        ),
        (
            Method::POST,
            format!("/orders/{draft}/plan"),
            Some(json!({"revision": 2})),
        ),
        (Method::POST, format!("/orders/{order}/release"), None),
    ] {
        let response = harness
            .production(manager, method, &path, None, body)
            .await?;
        expect_error(response, StatusCode::CONFLICT, "invalid_transition", &path).await?;
    }
    for reason in ["", " motivo", &"x".repeat(501)] {
        let response = harness.cancel(manager, other, reason).await?;
        expect_error(
            response,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            "invalid reason",
        )
        .await?;
    }
    let response = harness
        .production(
            manager,
            Method::POST,
            &format!("/orders/{other}/cancel"),
            None,
            Some(json!({"reason": "Ok", "extra": 1})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "extra field",
    )
    .await?;

    // Liberação e cancelamento simultâneos: nenhuma reserva ativa em ordem cancelada.
    for _ in 0..3 {
        let racing = id_of(&harness.planned_order(world.variant_m, 1).await?)?;
        let results = concurrently(
            harness,
            manager,
            vec![
                (Method::POST, format!("/orders/{racing}/release"), None),
                (
                    Method::POST,
                    format!("/orders/{racing}/cancel"),
                    Some(json!({"reason": "Corrida"})),
                ),
            ],
        )
        .await?;
        ensure(
            results
                .iter()
                .all(|(status, _)| *status == StatusCode::OK || *status == StatusCode::CONFLICT),
            format!("{results:?}"),
        )?;
        let fetched = harness.get_order(racing).await?;
        assert_text(&fetched, "/status", "cancelled")?;
        ensure(
            harness.reservation_count(racing, "active").await? == 0,
            "no active reservation on a cancelled order",
        )?;
    }
    Ok(())
}

// --- US5: lista de ordens e disponibilidade por material (T045) ---

#[tokio::test]
async fn orders_are_listed_and_material_availability_reflects_reservations() {
    run_with_server(|harness| Box::pin(list_and_availability_flow(harness))).await;
}

async fn list_and_availability_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let malha = world.materials[0];
    let create = |variant: Uuid, quantity: i64, due: Option<&str>| {
        let body = json!({"variant_id": variant, "quantity": quantity, "due_date": due});
        harness.production(
            manager,
            Method::POST,
            "/orders",
            Some(Uuid::new_v4()),
            Some(body),
        )
    };
    let first = expect(
        create(world.variant_m, 5, Some("2027-01-10")).await?,
        StatusCode::CREATED,
        "first",
    )
    .await?;
    let second = expect(
        create(world.variant_m, 6, Some("2027-02-10")).await?,
        StatusCode::CREATED,
        "second",
    )
    .await?;
    let response = harness
        .production(
            manager,
            Method::POST,
            &format!("/orders/{}/plan", id_of(&second)?),
            None,
            Some(json!({"revision": 1})),
        )
        .await?;
    expect(response, StatusCode::OK, "plan second").await?;
    let third = expect(
        create(world.variant_g, 7, None).await?,
        StatusCode::CREATED,
        "third",
    )
    .await?;
    let ids = |body: &Value| -> Vec<Value> {
        body.as_array()
            .map(|items| items.iter().map(|item| item["id"].clone()).collect())
            .unwrap_or_default()
    };
    for (query, expected) in [
        ("", vec![&third, &second, &first]),
        ("?status=planned", vec![&second]),
        (&*format!("?variant_id={}", world.variant_g), vec![&third]),
        ("?due_from=2027-01-01&due_to=2027-01-31", vec![&first]),
        ("?due_from=2027-02-01", vec![&second]),
        ("?limit=1&offset=1", vec![&second]),
    ] {
        let response = harness
            .production(
                Actor::Auditor,
                Method::GET,
                &format!("/orders{query}"),
                None,
                None,
            )
            .await?;
        let body = expect(response, StatusCode::OK, query).await?;
        let expected: Vec<Value> = expected.iter().map(|order| order["id"].clone()).collect();
        ensure(ids(&body) == expected, format!("{query}: {body}"))?;
    }
    let response = harness
        .production(manager, Method::GET, "/orders?limit=1", None, None)
        .await?;
    let page = expect(response, StatusCode::OK, "summary").await?;
    let summary = &page[0];
    let mut keys: Vec<&str> = summary
        .as_object()
        .map(|object| object.keys().map(String::as_str).collect())
        .unwrap_or_default();
    keys.sort_unstable();
    ensure(
        keys == [
            "created_at",
            "due_date",
            "id",
            "number",
            "quantity",
            "specification_version_id",
            "specification_version_number",
            "status",
            "variant_id",
        ],
        format!("summary fields: {keys:?}"),
    )?;
    for query in [
        "?limit=101",
        "?limit=0",
        "?offset=10001",
        "?due_from=2027-02-01&due_to=2027-01-31",
        "?due_from=2027-02-30",
        "?status=archived",
        "?variant_id=x",
    ] {
        let response = harness
            .production(manager, Method::GET, &format!("/orders{query}"), None, None)
            .await?;
        expect_error(
            response,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            query,
        )
        .await?;
    }

    // Disponibilidade por material no Inventory: reservas ativas com origem.
    let response = harness
        .material_availability(Actor::InventoryManager, malha)
        .await?;
    let before = expect(response, StatusCode::OK, "material availability").await?;
    assert_text(&before, "/on_hand", "100")?;
    assert_text(&before, "/reserved", "0")?;
    assert_text(&before, "/available", "100")?;
    assert_text(&before, "/base_unit", "m")?;
    let order = id_of(&harness.planned_order(world.variant_m, 50).await?)?;
    let response = harness.release(manager, order).await?;
    expect(response, StatusCode::OK, "release").await?;
    let response = harness.material_availability(Actor::Auditor, malha).await?;
    let reserved = expect(response, StatusCode::OK, "auditor availability").await?;
    assert_no_cost_fields(&reserved)?;
    assert_text(&reserved, "/reserved", "65.625")?;
    assert_text(&reserved, "/available", "34.375")?;
    ensure(
        reserved["reservations_truncated"] == json!(false),
        "not truncated",
    )?;
    let reservations = reserved["reservations"]
        .as_array()
        .ok_or("reservations must be an array")?;
    ensure(
        reservations.len() == 1,
        format!("one reservation: {reserved}"),
    )?;
    assert_text(&reservations[0], "/origin_kind", "production_order")?;
    assert_text(&reservations[0], "/origin_id", &order.to_string())?;
    assert_text(&reservations[0], "/quantity", "65.625")?;
    let response = harness.material_availability(manager, malha).await?;
    expect_error(
        response,
        StatusCode::FORBIDDEN,
        "forbidden",
        "manager availability",
    )
    .await?;

    // Saída manual abaixo do reservado continua aceita; o disponível fica negativo (FR-024).
    let response = harness
        .material_movement(malha, "outbound", "80", "m", None)
        .await?;
    expect(response, StatusCode::CREATED, "manual outbound").await?;
    ensure(
        harness.material_stock(malha).await? == "20",
        "stock after outbound",
    )?;
    let response = harness
        .material_availability(Actor::InventoryManager, malha)
        .await?;
    let negative = expect(response, StatusCode::OK, "negative availability").await?;
    assert_text(&negative, "/available", "-45.625")?;
    let blocked = id_of(&harness.planned_order(world.variant_m, 1).await?)?;
    let response = harness.release(manager, blocked).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "insufficient_availability",
        "release with negative availability",
    )
    .await?;
    Ok(())
}

// --- US5: matriz entre tenants e permissões (T047) ---

/// Todas as rotas de Production para uma ordem: método, caminho, chave e corpo.
fn production_routes(
    order: Uuid,
    variant: Uuid,
) -> Vec<(Method, String, Option<Uuid>, Option<Value>)> {
    vec![
        (Method::GET, "/orders".to_owned(), None, None),
        (Method::GET, format!("/orders/{order}"), None, None),
        (
            Method::GET,
            format!("/orders/{order}/availability"),
            None,
            None,
        ),
        (
            Method::POST,
            "/orders".to_owned(),
            Some(Uuid::new_v4()),
            Some(order_body(variant, 5)),
        ),
        (
            Method::PUT,
            format!("/orders/{order}"),
            None,
            Some(json!({"revision": 1, "quantity": 5})),
        ),
        (
            Method::POST,
            format!("/orders/{order}/refresh-specification"),
            None,
            Some(json!({"revision": 1})),
        ),
        (
            Method::POST,
            format!("/orders/{order}/plan"),
            None,
            Some(json!({"revision": 1})),
        ),
        (Method::POST, format!("/orders/{order}/release"), None, None),
        (
            Method::POST,
            format!("/orders/{order}/cancel"),
            None,
            Some(json!({"reason": "Teste"})),
        ),
    ]
}

#[tokio::test]
async fn other_tenants_and_roles_cannot_reach_production_orders() {
    run_with_server(|harness| Box::pin(tenant_and_permission_flow(harness))).await;
}

async fn tenant_and_permission_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let planned = harness.planned_order(world.variant_m, 5).await?;
    let order = id_of(&planned)?;
    let missing_order = Uuid::new_v4();
    let missing_variant = Uuid::new_v4();

    // Outro tenant: ordem e variante de A respondem como inexistentes (SC-004).
    let foreign = production_routes(order, world.variant_m);
    let missing = production_routes(missing_order, missing_variant);
    for ((method, path, key, body), (_, missing_path, _, missing_body)) in
        foreign.into_iter().zip(missing)
    {
        if path == "/orders" && method == Method::GET {
            let response = harness
                .production(Actor::ForeignOwner, method, &path, key, body)
                .await?;
            let listed = expect(response, StatusCode::OK, "foreign list").await?;
            ensure(
                listed == json!([]),
                format!("foreign list must be empty: {listed}"),
            )?;
            continue;
        }
        let response = harness
            .production(Actor::ForeignOwner, method.clone(), &path, key, body)
            .await?;
        let foreign_body = expect(response, StatusCode::NOT_FOUND, &path).await?;
        let response = harness
            .production(
                Actor::ForeignOwner,
                method,
                &missing_path,
                key.map(|_| Uuid::new_v4()),
                missing_body,
            )
            .await?;
        let missing_body = expect(response, StatusCode::NOT_FOUND, &missing_path).await?;
        ensure(
            foreign_body == missing_body,
            format!("{path}: {foreign_body} differs from {missing_body}"),
        )?;
    }
    let response = harness
        .material_availability(Actor::ForeignOwner, world.materials[0])
        .await?;
    let foreign_material = expect(response, StatusCode::NOT_FOUND, "foreign material").await?;
    let response = harness
        .material_availability(Actor::ForeignOwner, Uuid::new_v4())
        .await?;
    let missing_material = expect(response, StatusCode::NOT_FOUND, "missing material").await?;
    ensure(
        foreign_material == missing_material,
        "material 404 must be identical",
    )?;
    let unchanged = harness.get_order(order).await?;
    ensure(unchanged == planned, format!("order changed: {unchanged}"))?;
    ensure(
        harness.reservation_count(order, "active").await? == 0,
        "no reservation from another tenant",
    )?;

    // Permissões: auditor lê e não altera; os demais papéis não acessam Production.
    for (index, (method, path, key, body)) in production_routes(order, world.variant_m)
        .into_iter()
        .enumerate()
    {
        let read = index < 3;
        let response = harness
            .production(Actor::Auditor, method.clone(), &path, key, body.clone())
            .await?;
        if read {
            expect(response, StatusCode::OK, &format!("auditor {path}")).await?;
        } else {
            expect_error(
                response,
                StatusCode::FORBIDDEN,
                "forbidden",
                &format!("auditor {path}"),
            )
            .await?;
        }
        for actor in [
            Actor::InventoryManager,
            Actor::CatalogManager,
            Actor::MaterialsManager,
            Actor::ProcurementManager,
            Actor::CustomerManager,
        ] {
            let response = harness
                .production(actor, method.clone(), &path, key, body.clone())
                .await?;
            expect_error(
                response,
                StatusCode::FORBIDDEN,
                "forbidden",
                &format!("{actor:?} {path}"),
            )
            .await?;
        }
        let response = harness
            .anonymous(method, &format!("/api/v1/admin/production{path}"))
            .await?;
        expect(
            response,
            StatusCode::UNAUTHORIZED,
            &format!("anonymous {path}"),
        )
        .await?;
    }
    // 403 antes de 422: corpo inválido de quem não tem permissão.
    let response = harness
        .production(
            Actor::Auditor,
            Method::POST,
            &format!("/orders/{order}/plan"),
            None,
            Some(json!({"revision": "x"})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::FORBIDDEN,
        "forbidden",
        "auditor invalid body",
    )
    .await?;
    let response = harness
        .production(
            Actor::Auditor,
            Method::GET,
            "/orders/not-a-uuid",
            None,
            None,
        )
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "auditor invalid id",
    )
    .await?;
    // Disponibilidade por material: 401 → 403 → 422 também com identificador malformado.
    let malformed = "/api/v1/admin/inventory/materials/not-a-uuid/availability";
    let response = harness.anonymous(Method::GET, malformed).await?;
    expect(
        response,
        StatusCode::UNAUTHORIZED,
        "anonymous malformed material",
    )
    .await?;
    let response = harness
        .send(Actor::ProductionManager, Method::GET, malformed, None, None)
        .await?;
    expect_error(
        response,
        StatusCode::FORBIDDEN,
        "forbidden",
        "production manager malformed material",
    )
    .await?;
    let response = harness
        .send(Actor::InventoryManager, Method::GET, malformed, None, None)
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "inventory manager malformed material",
    )
    .await?;
    let response = harness
        .material_availability(Actor::InventoryManager, world.materials[0])
        .await?;
    expect(response, StatusCode::OK, "inventory manager availability").await?;
    let unchanged = harness.get_order(order).await?;
    ensure(unchanged == planned, format!("order changed: {unchanged}"))?;
    Ok(())
}
