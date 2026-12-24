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
    /// Produto "Camiseta básica", dono das variantes abaixo.
    product: Uuid,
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
            product,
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
    // P1-111: o gestor de produção lê a disponibilidade; papéis sem `inventory.read`, não.
    let response = harness.material_availability(manager, malha).await?;
    let seen = expect(response, StatusCode::OK, "manager availability").await?;
    assert_text(&seen, "/reserved", "65.625")?;
    let response = harness
        .material_availability(Actor::CatalogManager, malha)
        .await?;
    expect_error(
        response,
        StatusCode::FORBIDDEN,
        "forbidden",
        "catalog manager availability",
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
        .send(Actor::CatalogManager, Method::GET, malformed, None, None)
        .await?;
    expect_error(
        response,
        StatusCode::FORBIDDEN,
        "forbidden",
        "catalog manager malformed material",
    )
    .await?;
    let response = harness
        .send(Actor::ProductionManager, Method::GET, malformed, None, None)
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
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

// --- Ciclo 21: disponibilidade pelo restante da reserva (T009) ---

#[tokio::test]
async fn availability_counts_only_the_remaining_reservation() {
    run_with_server(|harness| Box::pin(remaining_reservation_flow(harness))).await;
}

async fn remaining_reservation_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let fabric = world.materials[0];
    let planned = harness.planned_order(world.variant_m, 50).await?;
    let order = id_of(&planned)?;
    let response = harness.release(Actor::ProductionManager, order).await?;
    expect(response, StatusCode::OK, "release").await?;
    // Fixture: 60 m da reserva de 65,625 m já consumidos (o consumo real vem pela API
    // nas histórias seguintes).
    sqlx::query(
        "UPDATE inventory_material_reservations SET consumed_quantity = 60 \
         WHERE tenant_id = $1 AND origin_id = $2 AND material_id = $3",
    )
    .bind(harness.fixture.tenant_id)
    .bind(order)
    .bind(fabric)
    .execute(&harness.database)
    .await?;

    let response = harness
        .availability(Actor::ProductionManager, order)
        .await?;
    let body = expect(response, StatusCode::OK, "order availability").await?;
    let line = availability_line(&body, fabric)?;
    assert_text(line, "/reserved_for_order", "5.625")?;
    assert_text(line, "/reserved_by_others", "0")?;
    assert_text(line, "/on_hand", "100")?;

    let response = harness.material_availability(Actor::Owner, fabric).await?;
    let body = expect(response, StatusCode::OK, "material availability").await?;
    assert_text(&body, "/reserved", "5.625")?;
    assert_text(&body, "/available", "94.375")?;
    assert_text(&body, "/reservations/0/quantity", "65.625")?;
    assert_text(&body, "/reservations/0/consumed_quantity", "60")?;

    let order_body = harness.get_order(order).await?;
    let reservation = order_body["reservations"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["material_id"] == json!(fabric))
        })
        .ok_or_else(|| format!("fabric reservation missing: {order_body}"))?;
    assert_text(reservation, "/consumed_quantity", "60")?;

    // Outra ordem do mesmo material enxerga só o restante como reservado por outros.
    let other = harness.planned_order(world.variant_m, 50).await?;
    let other_id = id_of(&other)?;
    let response = harness
        .availability(Actor::ProductionManager, other_id)
        .await?;
    let body = expect(response, StatusCode::OK, "other availability").await?;
    let line = availability_line(&body, fabric)?;
    assert_text(line, "/reserved_by_others", "5.625")?;
    assert_text(line, "/available_for_order", "94.375")?;
    // A liberação da segunda ordem reserva 65,625 m: cabe porque só 5,625 m seguem reservados.
    let response = harness.release(Actor::ProductionManager, other_id).await?;
    expect(
        response,
        StatusCode::OK,
        "release with the remaining reservation",
    )
    .await?;
    Ok(())
}

// --- Ciclo 21, US1: início, pausa e retomada da ordem e das operações (T013) ---

impl Harness {
    /// Cria, planeja, libera e inicia uma ordem; devolve a ordem iniciada.
    async fn started_order(&self, variant: Uuid, quantity: i64) -> TestResult<Value> {
        let planned = self.planned_order(variant, quantity).await?;
        let order = id_of(&planned)?;
        let response = self.release(Actor::ProductionManager, order).await?;
        expect(response, StatusCode::OK, "release").await?;
        let response = self
            .execute(Actor::ProductionManager, order, "start", None)
            .await?;
        expect(response, StatusCode::OK, "start").await
    }

    /// `POST /orders/{order}/{action}` (start, pause, resume, operations/{id}/start...).
    async fn execute(
        &self,
        actor: Actor,
        order: Uuid,
        action: &str,
        body: Option<Value>,
    ) -> TestResult<Response> {
        self.production(
            actor,
            Method::POST,
            &format!("/orders/{order}/{action}"),
            None,
            body,
        )
        .await
    }

    /// Ações de auditoria de uma entidade de qualquer tipo, em ordem de gravação.
    async fn entity_audit(&self, entity_type: &str, entity: Uuid) -> TestResult<Vec<String>> {
        Ok(sqlx::query_scalar(
            "SELECT action FROM audit_events \
             WHERE tenant_id = $1 AND entity_id = $2 AND entity_type = $3 \
             ORDER BY occurred_at, id",
        )
        .bind(self.fixture.tenant_id)
        .bind(entity)
        .bind(entity_type)
        .fetch_all(&self.database)
        .await?)
    }
}

/// Identificador da operação `index` (ordem de sequência) na resposta da ordem.
fn operation_id(order: &Value, index: usize) -> TestResult<Uuid> {
    Ok(Uuid::parse_str(
        order["operations"][index]["id"]
            .as_str()
            .ok_or_else(|| format!("operation {index} missing: {order}"))?,
    )?)
}

/// As chaves da resposta de operação seguem exatamente o contrato `OrderOperation`.
fn assert_operation_contract(body: &Value) -> TestResult<()> {
    let mut keys: Vec<&str> = body
        .as_object()
        .ok_or_else(|| format!("operation must be an object: {body}"))?
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    ensure(
        keys == [
            "completed_at",
            "id",
            "machine_id",
            "name",
            "sequence",
            "started_at",
            "status",
            "status_changed_at",
            "work_center_id",
        ],
        format!("operation keys {keys:?}"),
    )
}

#[tokio::test]
async fn orders_and_operations_start_pause_resume_and_complete() {
    run_with_server(|harness| Box::pin(execution_states_flow(harness))).await;
}

async fn execution_states_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let fabric = world.materials[0];
    let planned = harness.planned_order(world.variant_m, 50).await?;
    let order = id_of(&planned)?;
    ensure(planned["started_at"].is_null(), format!("{planned}"))?;
    ensure(planned["pauses"] == json!([]), format!("{planned}"))?;
    let response = harness.execute(manager, order, "start", None).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "invalid_transition",
        "start planned",
    )
    .await?;
    let response = harness.release(manager, order).await?;
    expect(response, StatusCode::OK, "release").await?;
    let stock_before = harness.material_stock(fabric).await?;
    let reserved_before = harness.active_reserved(fabric).await?;

    let response = harness.execute(manager, order, "start", None).await?;
    let started = expect(response, StatusCode::OK, "start").await?;
    assert_text(&started, "/status", "in_progress")?;
    ensure(started["started_at"].is_string(), format!("{started}"))?;
    assert_text(
        &started,
        "/started_by_user_id",
        &harness.fixture.user_id(manager).to_string(),
    )?;
    let response = harness.execute(Actor::Owner, order, "start", None).await?;
    let repeated = expect(response, StatusCode::OK, "repeat start").await?;
    ensure(
        repeated == started,
        format!("repeat start differs: {repeated}"),
    )?;
    for operation in started["operations"].as_array().into_iter().flatten() {
        assert_text(operation, "/status", "pending")?;
        ensure(operation["started_at"].is_null(), format!("{operation}"))?;
        ensure(operation["completed_at"].is_null(), format!("{operation}"))?;
        ensure(
            operation["status_changed_at"].is_null(),
            format!("{operation}"),
        )?;
    }

    // Operações independentes da sequência: a última começa primeiro.
    let costura = operation_id(&started, 1)?;
    let embalagem = operation_id(&started, 2)?;
    let path = |operation: Uuid, action: &str| format!("operations/{operation}/{action}");
    let response = harness
        .execute(manager, order, &path(embalagem, "pause"), None)
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "invalid_transition",
        "pause pending",
    )
    .await?;
    let response = harness
        .execute(manager, order, &path(embalagem, "start"), None)
        .await?;
    let op = expect(response, StatusCode::OK, "operation start").await?;
    assert_operation_contract(&op)?;
    assert_text(&op, "/status", "in_progress")?;
    assert_text(&op, "/id", &embalagem.to_string())?;
    ensure(
        op["started_at"].is_string() && op["completed_at"].is_null(),
        format!("{op}"),
    )?;
    let first_start = op["started_at"].clone();
    let response = harness
        .execute(manager, order, &path(embalagem, "start"), None)
        .await?;
    let repeated = expect(response, StatusCode::OK, "repeat operation start").await?;
    ensure(
        repeated == op,
        format!("repeat operation start differs: {repeated}"),
    )?;
    for action in ["pause", "resume", "complete"] {
        let response = harness
            .execute(manager, order, &path(embalagem, action), None)
            .await?;
        let op = expect(response, StatusCode::OK, action).await?;
        ensure(
            op["started_at"] == first_start,
            format!("start must not change: {op}"),
        )?;
    }
    let response = harness
        .execute(manager, order, &path(embalagem, "complete"), None)
        .await?;
    let completed = expect(response, StatusCode::OK, "repeat complete").await?;
    assert_text(&completed, "/status", "completed")?;
    ensure(
        completed["completed_at"].is_string(),
        format!("{completed}"),
    )?;
    let response = harness
        .execute(manager, order, &path(embalagem, "start"), None)
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "invalid_transition",
        "restart",
    )
    .await?;
    ensure(
        harness
            .entity_audit("production_operation", embalagem)
            .await?
            == [
                "production.operation.started",
                "production.operation.paused",
                "production.operation.resumed",
                "production.operation.completed",
            ],
        "operation audit",
    )?;

    // Pausa da ordem: motivo obrigatório, operações travadas, repetição sem novo registro.
    let response = harness
        .execute(manager, order, &path(costura, "start"), None)
        .await?;
    expect(response, StatusCode::OK, "costura start").await?;
    for body in [
        json!({"reason": ""}),
        json!({"reason": " pontas"}),
        json!({"reason": "x".repeat(501)}),
        json!({"reason": "ok", "extra": true}),
        json!({}),
    ] {
        let response = harness
            .execute(manager, order, "pause", Some(body.clone()))
            .await?;
        expect_error(
            response,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            "pause body",
        )
        .await
        .map_err(|error| format!("{body}: {error}"))?;
    }
    let response = harness
        .execute(
            manager,
            order,
            "pause",
            Some(json!({"reason": "Falta de energia"})),
        )
        .await?;
    let paused = expect(response, StatusCode::OK, "pause").await?;
    assert_text(&paused, "/status", "paused")?;
    assert_text(&paused, "/pauses/0/reason", "Falta de energia")?;
    ensure(
        paused["pauses"][0]["resumed_at"].is_null(),
        format!("{paused}"),
    )?;
    let response = harness
        .execute(
            manager,
            order,
            "pause",
            Some(json!({"reason": "Outro motivo"})),
        )
        .await?;
    let repeated = expect(response, StatusCode::OK, "repeat pause").await?;
    ensure(
        repeated == paused,
        format!("repeat pause differs: {repeated}"),
    )?;
    let response = harness
        .execute(manager, order, &path(costura, "pause"), None)
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "order_not_in_progress",
        "paused order",
    )
    .await?;
    let response = harness.execute(manager, order, "start", None).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "invalid_transition",
        "start paused",
    )
    .await?;
    let response = harness.execute(manager, order, "resume", None).await?;
    let resumed = expect(response, StatusCode::OK, "resume").await?;
    assert_text(&resumed, "/status", "in_progress")?;
    ensure(
        resumed["pauses"][0]["resumed_at"].is_string(),
        format!("{resumed}"),
    )?;
    assert_text(
        &resumed,
        "/pauses/0/resumed_by_user_id",
        &harness.fixture.user_id(manager).to_string(),
    )?;
    let response = harness.execute(manager, order, "resume", None).await?;
    expect(response, StatusCode::OK, "repeat resume").await?;
    let response = harness
        .execute(
            manager,
            order,
            "pause",
            Some(json!({"reason": "Troca de turno"})),
        )
        .await?;
    expect(response, StatusCode::OK, "second pause").await?;
    let response = harness.execute(manager, order, "resume", None).await?;
    expect(response, StatusCode::OK, "second resume").await?;

    let current = harness.get_order(order).await?;
    ensure(
        current["pauses"].as_array().map(Vec::len) == Some(2),
        format!("two pauses: {current}"),
    )?;
    assert_text(&current, "/pauses/1/reason", "Troca de turno")?;
    assert_text(&current, "/operations/1/status", "in_progress")?;
    assert_text(&current, "/operations/2/status", "completed")?;
    ensure(
        current["operations"][2]["completed_at"].is_string(),
        format!("{current}"),
    )?;
    assert_no_cost_fields(&current)?;
    ensure(
        harness.audit_actions(order).await?
            == [
                "production.order.created",
                "production.order.planned",
                "production.order.released",
                "production.order.started",
                "production.order.paused",
                "production.order.resumed",
                "production.order.paused",
                "production.order.resumed",
            ],
        "order audit",
    )?;
    // Estados de execução não movimentam estoque nem reservas.
    ensure(
        harness.material_stock(fabric).await? == stock_before,
        "stock must not change",
    )?;
    ensure(
        harness.active_reserved(fabric).await? == reserved_before,
        "reservations must not change",
    )?;
    Ok(())
}

#[tokio::test]
async fn execution_routes_check_authorization_and_tenant() {
    run_with_server(|harness| Box::pin(execution_authorization_flow(harness))).await;
}

async fn execution_authorization_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let started = harness.started_order(world.variant_m, 10).await?;
    let order = id_of(&started)?;
    let operation = operation_id(&started, 0)?;
    let other = harness.started_order(world.variant_m, 10).await?;
    let other_operation = operation_id(&other, 0)?;
    let actions: Vec<(String, Option<Value>)> = vec![
        ("start".to_owned(), None),
        ("pause".to_owned(), Some(json!({"reason": "Motivo"}))),
        ("resume".to_owned(), None),
        (format!("operations/{operation}/start"), None),
        (format!("operations/{operation}/pause"), None),
        (format!("operations/{operation}/resume"), None),
        (format!("operations/{operation}/complete"), None),
    ];
    for (action, body) in &actions {
        let path = format!("/api/v1/admin/production/orders/{order}/{action}");
        let response = harness.anonymous(Method::POST, &path).await?;
        expect(response, StatusCode::UNAUTHORIZED, &path).await?;
        for actor in [
            Actor::Auditor,
            Actor::InventoryManager,
            Actor::CatalogManager,
            Actor::CustomerManager,
        ] {
            let response = harness.execute(actor, order, action, body.clone()).await?;
            expect_error(response, StatusCode::FORBIDDEN, "forbidden", &path)
                .await
                .map_err(|error| format!("{actor:?}: {error}"))?;
        }
        // Ordem de outra loja: 404 idêntico ao de uma ordem inexistente.
        let response = harness
            .execute(Actor::ForeignOwner, order, action, body.clone())
            .await?;
        let foreign = expect(response, StatusCode::NOT_FOUND, "foreign").await?;
        let missing_action = action.replace(&operation.to_string(), &Uuid::new_v4().to_string());
        let response = harness
            .execute(Actor::Owner, Uuid::new_v4(), &missing_action, body.clone())
            .await?;
        let missing = expect(response, StatusCode::NOT_FOUND, "missing").await?;
        ensure(foreign == missing, format!("{foreign} != {missing}"))?;
    }
    // Operação de outra ordem e identificadores malformados.
    let response = harness
        .execute(
            Actor::Owner,
            order,
            &format!("operations/{other_operation}/start"),
            None,
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "operation of other order",
    )
    .await?;
    let response = harness
        .execute(Actor::Owner, order, "operations/not-a-uuid/start", None)
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "bad op",
    )
    .await?;
    let response = harness
        .production(
            Actor::Owner,
            Method::POST,
            "/orders/not-a-uuid/start",
            None,
            None,
        )
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "bad id",
    )
    .await?;
    let response = harness
        .production(
            Actor::Auditor,
            Method::POST,
            "/orders/not-a-uuid/start",
            None,
            None,
        )
        .await?;
    expect_error(
        response,
        StatusCode::FORBIDDEN,
        "forbidden",
        "auditor bad id",
    )
    .await?;
    // O auditor lê a ordem com os campos de execução.
    let response = harness
        .production(
            Actor::Auditor,
            Method::GET,
            &format!("/orders/{order}"),
            None,
            None,
        )
        .await?;
    let read = expect(response, StatusCode::OK, "auditor read").await?;
    ensure(read["started_at"].is_string(), format!("{read}"))?;
    ensure(
        harness
            .audit_actions(order)
            .await?
            .last()
            .map(String::as_str)
            == Some("production.order.started"),
        "rejected requests must not audit",
    )?;
    Ok(())
}

#[tokio::test]
async fn pause_and_operation_transition_serialize_on_the_order() {
    run_with_server(|harness| Box::pin(pause_versus_operation_flow(harness))).await;
}

async fn pause_versus_operation_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    for _ in 0..3 {
        let started = harness.started_order(world.variant_m, 5).await?;
        let order = id_of(&started)?;
        let operation = operation_id(&started, 0)?;
        let results = concurrently(
            harness,
            Actor::ProductionManager,
            vec![
                (
                    Method::POST,
                    format!("/orders/{order}/pause"),
                    Some(json!({"reason": "Parada"})),
                ),
                (
                    Method::POST,
                    format!("/orders/{order}/operations/{operation}/start"),
                    None,
                ),
            ],
        )
        .await?;
        ensure(
            results[0].0 == StatusCode::OK,
            format!("pause: {results:?}"),
        )?;
        let current = harness.get_order(order).await?;
        assert_text(&current, "/status", "paused")?;
        match results[1].0 {
            StatusCode::OK => assert_text(&current, "/operations/0/status", "in_progress")?,
            StatusCode::CONFLICT => {
                ensure(
                    error_code(&results[1].1) == "order_not_in_progress",
                    format!("{results:?}"),
                )?;
                assert_text(&current, "/operations/0/status", "pending")?;
            }
            other => return Err(format!("unexpected operation status {other}").into()),
        }
    }
    Ok(())
}

// --- Ciclo 21, US2: consumo real de materiais e estorno (T019) ---

/// Envia as requisições ao mesmo tempo, cada uma com sua chave de idempotência opcional.
async fn concurrently_keyed(
    harness: &Harness,
    actor: Actor,
    requests: Vec<(Method, String, Option<Uuid>, Option<Value>)>,
) -> TestResult<Vec<(StatusCode, Value)>> {
    let token = harness.token(actor).await?;
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(requests.len()));
    let mut tasks = Vec::new();
    for (method, path, key, body) in requests {
        let client = harness.client.clone();
        let token = token.clone();
        let url = format!("{}/api/v1/admin/production{path}", harness.url);
        let barrier = barrier.clone();
        tasks.push(tokio::spawn(async move {
            let mut request = client.request(method, url).bearer_auth(token);
            if let Some(key) = key {
                request = request.header("Idempotency-Key", key.to_string());
            }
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
    /// `POST /orders/{order}/{entries}` com chave de idempotência.
    async fn record_entry(
        &self,
        actor: Actor,
        order: Uuid,
        entries: &str,
        key: Option<Uuid>,
        body: Value,
    ) -> TestResult<Response> {
        self.production(
            actor,
            Method::POST,
            &format!("/orders/{order}/{entries}"),
            key,
            Some(body),
        )
        .await
    }

    /// `POST /orders/{order}/{entries}/{entry}/reverse`.
    async fn reverse(
        &self,
        actor: Actor,
        order: Uuid,
        entries: &str,
        entry: Uuid,
        key: Option<Uuid>,
        reason: &str,
    ) -> TestResult<Response> {
        self.production(
            actor,
            Method::POST,
            &format!("/orders/{order}/{entries}/{entry}/reverse"),
            key,
            Some(json!({"reason": reason})),
        )
        .await
    }

    /// Consumo com chave nova; exige `201`.
    async fn consume(&self, order: Uuid, body: Value) -> TestResult<Value> {
        let response = self
            .record_entry(
                Actor::ProductionManager,
                order,
                "material-consumptions",
                Some(Uuid::new_v4()),
                body,
            )
            .await?;
        expect(response, StatusCode::CREATED, "consume").await
    }

    /// Valor (`value_delta`) e motivo de um movimento de material, lidos da base de teste.
    async fn movement_value(
        &self,
        movement: Uuid,
    ) -> TestResult<(Option<rust_decimal::Decimal>, String)> {
        let row: (Option<rust_decimal::Decimal>, String) = sqlx::query_as(
            "SELECT value_delta, reason_key FROM inventory_material_stock_movements \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(self.fixture.tenant_id)
        .bind(movement)
        .fetch_one(&self.database)
        .await?;
        Ok(row)
    }

    /// Material novo com saldo inicial (custo opcional), fora de qualquer ficha.
    async fn loose_material(
        &self,
        name: &str,
        stock: &str,
        cost: Option<&str>,
    ) -> TestResult<Uuid> {
        let category = self
            .create_reference(
                Actor::Owner,
                "/api/v1/admin/materials/categories",
                json!({"name": format!("Avulsos {name}")}),
            )
            .await?;
        let material = self
            .create_reference(
                Actor::Owner,
                "/api/v1/admin/materials",
                json!({"name": name, "category_id": category, "base_unit": "m"}),
            )
            .await?;
        let response = self
            .material_movement(material, "inbound", stock, "m", cost)
            .await?;
        expect(response, StatusCode::CREATED, "loose stock").await?;
        Ok(material)
    }
}

fn uuid_at(body: &Value, pointer: &str) -> TestResult<Uuid> {
    Ok(Uuid::parse_str(
        body.pointer(pointer)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{pointer} missing: {body}"))?,
    )?)
}

/// As chaves seguem exatamente o schema do contrato.
fn assert_keys(body: &Value, expected: &[&str]) -> TestResult<()> {
    let mut keys: Vec<&str> = body
        .as_object()
        .ok_or_else(|| format!("object expected: {body}"))?
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    ensure(keys == expected, format!("keys {keys:?} != {expected:?}"))
}

const CONSUMPTION_KEYS: [&str; 18] = [
    "id",
    "order_id",
    "recorded_at",
    "recorded_by_user_id",
    "reversed",
    "reversed_at",
    "reversed_by_user_id",
    "reversal_reason",
    "material_id",
    "quantity",
    "unit_code",
    "base_quantity",
    "from_reservation_quantity",
    "over_planned_quantity",
    "reason",
    "is_rework",
    "movement_id",
    "return_movement_id",
];

#[tokio::test]
async fn consumption_takes_the_reservation_first_and_reverses_exactly() {
    run_with_server(|harness| Box::pin(consumption_flow(harness))).await;
}

async fn consumption_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let fabric = world.materials[0];
    let started = harness.started_order(world.variant_m, 50).await?;
    let order = id_of(&started)?;
    let entries = "material-consumptions";

    // 60 m dentro da reserva de 65,625 m.
    let key = Uuid::new_v4();
    let body = json!({"material_id": fabric, "quantity": "60", "unit_code": "m"});
    let response = harness
        .record_entry(manager, order, entries, Some(key), body.clone())
        .await?;
    let first = expect(response, StatusCode::CREATED, "consume 60").await?;
    assert_keys(&first, &CONSUMPTION_KEYS)?;
    assert_text(&first, "/from_reservation_quantity", "60")?;
    assert_text(&first, "/over_planned_quantity", "0")?;
    assert_text(&first, "/base_quantity", "60")?;
    ensure(
        first["reversed"] == json!(false) && first["reason"].is_null(),
        format!("{first}"),
    )?;
    ensure(first["is_rework"] == json!(false), format!("{first}"))?;
    assert_no_cost_fields(&first)?;
    let movement = uuid_at(&first, "/movement_id")?;
    let (value, reason) = harness.movement_value(movement).await?;
    ensure(reason == "production_consumption", reason.clone())?;
    ensure(
        value == Some(rust_decimal::Decimal::from(-1200)),
        format!("valued by average cost 20: {value:?}"),
    )?;
    ensure(harness.material_stock(fabric).await? == "40", "stock 40")?;
    let response = harness
        .record_entry(manager, order, entries, Some(key), body)
        .await?;
    let replay = expect(response, StatusCode::CREATED, "replay").await?;
    ensure(replay == first, format!("replay differs: {replay}"))?;
    let response = harness
        .record_entry(
            manager,
            order,
            entries,
            Some(key),
            json!({"material_id": fabric, "quantity": "61", "unit_code": "m"}),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "idempotency_key_reused",
        "reuse",
    )
    .await?;
    ensure(
        harness.material_stock(fabric).await? == "40",
        "replay keeps stock",
    )?;

    // 10 m: 5,625 m da reserva e 4,375 m acima do planejado, com motivo.
    let response = harness
        .record_entry(
            manager,
            order,
            entries,
            Some(Uuid::new_v4()),
            json!({"material_id": fabric, "quantity": "10", "unit_code": "m"}),
        )
        .await?;
    expect_error(response, StatusCode::CONFLICT, "reason_required", "excess").await?;
    let response = harness
        .record_entry(
            manager,
            order,
            entries,
            Some(Uuid::new_v4()),
            json!({"material_id": fabric, "quantity": "1000", "unit_code": "cm",
                   "reason": "Tecido com defeito"}),
        )
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "cm off",
    )
    .await?;
    let response = harness
        .send(
            Actor::Owner,
            Method::POST,
            &format!("/api/v1/admin/materials/{fabric}/conversions"),
            None,
            Some(json!({"unit_code": "cm"})),
        )
        .await?;
    expect(response, StatusCode::CREATED, "enable cm").await?;
    let second = harness
        .consume(
            order,
            json!({"material_id": fabric, "quantity": "1000", "unit_code": "cm",
                   "reason": "Tecido com defeito", "is_rework": true}),
        )
        .await?;
    assert_text(&second, "/quantity", "1000")?;
    assert_text(&second, "/unit_code", "cm")?;
    assert_text(&second, "/base_quantity", "10")?;
    assert_text(&second, "/from_reservation_quantity", "5.625")?;
    assert_text(&second, "/over_planned_quantity", "4.375")?;
    assert_text(&second, "/reason", "Tecido com defeito")?;
    ensure(second["is_rework"] == json!(true), format!("{second}"))?;
    ensure(harness.material_stock(fabric).await? == "30", "stock 30")?;
    let response = harness.availability(manager, order).await?;
    let availability = expect(response, StatusCode::OK, "availability").await?;
    assert_text(
        availability_line(&availability, fabric)?,
        "/reserved_for_order",
        "0",
    )?;
    let response = harness.material_availability(Actor::Owner, fabric).await?;
    let inventory = expect(response, StatusCode::OK, "inventory availability").await?;
    assert_text(&inventory, "/reserved", "0")?;
    assert_text(&inventory, "/available", "30")?;
    let response = harness
        .record_entry(
            manager,
            order,
            entries,
            Some(Uuid::new_v4()),
            json!({"material_id": fabric, "quantity": "31", "unit_code": "m", "reason": "Mais"}),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "insufficient_availability",
        "too much",
    )
    .await?;

    // Estorno do primeiro consumo: devolução pelo mesmo valor e reserva restaurada.
    let entry = id_of(&first)?;
    let reverse_key = Uuid::new_v4();
    let response = harness
        .reverse(
            manager,
            order,
            entries,
            entry,
            Some(reverse_key),
            "Lançado em dobro",
        )
        .await?;
    let reversed = expect(response, StatusCode::CREATED, "reverse").await?;
    assert_keys(&reversed, &CONSUMPTION_KEYS)?;
    ensure(reversed["reversed"] == json!(true), format!("{reversed}"))?;
    assert_text(&reversed, "/reversal_reason", "Lançado em dobro")?;
    ensure(reversed["reversed_at"].is_string(), format!("{reversed}"))?;
    let returned = uuid_at(&reversed, "/return_movement_id")?;
    let (value, reason) = harness.movement_value(returned).await?;
    ensure(reason == "production_return", reason.clone())?;
    ensure(
        value == Some(rust_decimal::Decimal::from(1200)),
        format!("same value as the original outbound: {value:?}"),
    )?;
    ensure(harness.material_stock(fabric).await? == "90", "stock 90")?;
    let response = harness.availability(manager, order).await?;
    let availability = expect(response, StatusCode::OK, "availability").await?;
    assert_text(
        availability_line(&availability, fabric)?,
        "/reserved_for_order",
        "60",
    )?;
    let response = harness
        .reverse(
            manager,
            order,
            entries,
            entry,
            Some(reverse_key),
            "Lançado em dobro",
        )
        .await?;
    let replay = expect(response, StatusCode::CREATED, "reverse replay").await?;
    ensure(
        replay == reversed,
        format!("reverse replay differs: {replay}"),
    )?;
    let response = harness
        .reverse(
            manager,
            order,
            entries,
            entry,
            Some(reverse_key),
            "Outro motivo",
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "idempotency_key_reused",
        "reverse reuse",
    )
    .await?;
    let response = harness
        .reverse(
            manager,
            order,
            entries,
            entry,
            Some(Uuid::new_v4()),
            "De novo",
        )
        .await?;
    expect_error(response, StatusCode::CONFLICT, "already_reversed", "twice").await?;
    let response = harness
        .reverse(manager, order, entries, entry, None, "Sem chave")
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "no key",
    )
    .await?;
    ensure(
        harness.material_stock(fabric).await? == "90",
        "stock still 90",
    )?;

    // Material fora da ficha e material sem custo: acima do planejado, com motivo.
    let loose = harness.loose_material("Viés", "20", None).await?;
    let response = harness
        .record_entry(
            manager,
            order,
            entries,
            Some(Uuid::new_v4()),
            json!({"material_id": loose, "quantity": "2", "unit_code": "m"}),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "reason_required",
        "outside bom",
    )
    .await?;
    let outside = harness
        .consume(
            order,
            json!({"material_id": loose, "quantity": "2", "unit_code": "m", "reason": "Acabamento"}),
        )
        .await?;
    assert_text(&outside, "/from_reservation_quantity", "0")?;
    assert_text(&outside, "/over_planned_quantity", "2")?;
    let response = harness
        .reverse(
            manager,
            order,
            entries,
            id_of(&outside)?,
            Some(Uuid::new_v4()),
            "Errado",
        )
        .await?;
    expect(response, StatusCode::CREATED, "reverse uncosted").await?;
    ensure(
        harness.material_stock(loose).await? == "20",
        "loose back to 20",
    )?;

    // Lista em ordem de gravação, com paginação, e movimentos visíveis no Inventory.
    let response = harness
        .production(
            manager,
            Method::GET,
            &format!("/orders/{order}/{entries}?limit=2"),
            None,
            None,
        )
        .await?;
    let list = expect(response, StatusCode::OK, "list").await?;
    ensure(
        list["limit"] == json!(2) && list["offset"] == json!(0),
        format!("{list}"),
    )?;
    ensure(list["items"][0]["id"] == first["id"], format!("{list}"))?;
    ensure(list["items"][1]["id"] == second["id"], format!("{list}"))?;
    ensure(
        list["items"].as_array().map(Vec::len) == Some(2),
        format!("{list}"),
    )?;
    let response = harness
        .production(
            Actor::Auditor,
            Method::GET,
            &format!("/orders/{order}/{entries}?offset=2"),
            None,
            None,
        )
        .await?;
    let rest = expect(response, StatusCode::OK, "auditor list").await?;
    ensure(rest["items"][0]["id"] == outside["id"], format!("{rest}"))?;
    let response = harness
        .send(
            Actor::Owner,
            Method::GET,
            &format!("/api/v1/admin/inventory/materials/{fabric}/movements?limit=100"),
            None,
            None,
        )
        .await?;
    let movements = expect(response, StatusCode::OK, "movements").await?;
    let reasons: Vec<&str> = movements
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["reason"].as_str())
        .collect();
    ensure(
        reasons
            .iter()
            .filter(|reason| **reason == "production_consumption")
            .count()
            == 2
            && reasons.contains(&"production_return"),
        format!("{reasons:?}"),
    )?;
    ensure(
        harness
            .entity_audit("production_material_consumption", entry)
            .await?
            == [
                "production.material_consumption.recorded",
                "production.material_consumption.reversed",
            ],
        "consumption audit",
    )?;
    Ok(())
}

#[tokio::test]
async fn consumption_routes_validate_authorize_and_isolate_tenants() {
    run_with_server(|harness| Box::pin(consumption_validation_flow(harness))).await;
}

async fn consumption_validation_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let fabric = world.materials[0];
    let started = harness.started_order(world.variant_m, 10).await?;
    let order = id_of(&started)?;
    let entries = "material-consumptions";
    let valid = json!({"material_id": fabric, "quantity": "1", "unit_code": "m"});
    for body in [
        json!({"material_id": fabric, "quantity": "0", "unit_code": "m"}),
        json!({"material_id": fabric, "quantity": "-1", "unit_code": "m"}),
        json!({"material_id": fabric, "quantity": "1.0000001", "unit_code": "m"}),
        json!({"material_id": fabric, "quantity": 1, "unit_code": "m"}),
        json!({"material_id": fabric, "quantity": "1", "unit_code": "parsec"}),
        json!({"material_id": fabric, "quantity": "1", "unit_code": "m", "extra": 1}),
        json!({"material_id": fabric, "quantity": "1", "unit_code": "m", "reason": ""}),
        json!({"material_id": "x", "quantity": "1", "unit_code": "m"}),
    ] {
        let response = harness
            .record_entry(manager, order, entries, Some(Uuid::new_v4()), body.clone())
            .await?;
        expect_error(
            response,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            "body",
        )
        .await
        .map_err(|error| format!("{body}: {error}"))?;
    }
    let response = harness
        .record_entry(manager, order, entries, None, valid.clone())
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "no key",
    )
    .await?;
    let response = harness
        .record_entry(
            manager,
            order,
            entries,
            Some(Uuid::new_v4()),
            json!({"material_id": fabric, "quantity": "1", "unit_code": "kg"}),
        )
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "kg",
    )
    .await?;
    let response = harness
        .record_entry(
            manager,
            order,
            entries,
            Some(Uuid::new_v4()),
            json!({"material_id": Uuid::new_v4(), "quantity": "1", "unit_code": "m"}),
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "unknown material",
    )
    .await?;
    for actor in [Actor::Auditor, Actor::InventoryManager] {
        let response = harness
            .record_entry(actor, order, entries, Some(Uuid::new_v4()), valid.clone())
            .await?;
        expect_error(response, StatusCode::FORBIDDEN, "forbidden", "forbidden").await?;
        let response = harness
            .reverse(
                actor,
                order,
                entries,
                Uuid::new_v4(),
                Some(Uuid::new_v4()),
                "x",
            )
            .await?;
        expect_error(
            response,
            StatusCode::FORBIDDEN,
            "forbidden",
            "forbidden reverse",
        )
        .await?;
    }
    let path = format!("/api/v1/admin/production/orders/{order}/{entries}");
    let response = harness.anonymous(Method::GET, &path).await?;
    expect(response, StatusCode::UNAUTHORIZED, "anonymous").await?;
    let response = harness
        .production(
            manager,
            Method::GET,
            &format!("/orders/{order}/{entries}?limit=101"),
            None,
            None,
        )
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "limit",
    )
    .await?;
    let response = harness
        .production(
            Actor::InventoryManager,
            Method::GET,
            &format!("/orders/{order}/{entries}"),
            None,
            None,
        )
        .await?;
    expect_error(
        response,
        StatusCode::FORBIDDEN,
        "forbidden",
        "list forbidden",
    )
    .await?;

    // Outra loja: ordem, apontamento e material → 404 igual ao inexistente.
    let consumed = harness.consume(order, valid.clone()).await?;
    let entry = id_of(&consumed)?;
    let response = harness
        .record_entry(
            Actor::ForeignOwner,
            order,
            entries,
            Some(Uuid::new_v4()),
            valid.clone(),
        )
        .await?;
    let foreign = expect(response, StatusCode::NOT_FOUND, "foreign order").await?;
    let response = harness
        .record_entry(
            Actor::Owner,
            Uuid::new_v4(),
            entries,
            Some(Uuid::new_v4()),
            valid.clone(),
        )
        .await?;
    let missing = expect(response, StatusCode::NOT_FOUND, "missing order").await?;
    ensure(foreign == missing, format!("{foreign} != {missing}"))?;
    let response = harness
        .production(
            Actor::ForeignOwner,
            Method::GET,
            &format!("/orders/{order}/{entries}"),
            None,
            None,
        )
        .await?;
    expect_error(response, StatusCode::NOT_FOUND, "not_found", "foreign list").await?;
    let response = harness
        .reverse(
            Actor::ForeignOwner,
            order,
            entries,
            entry,
            Some(Uuid::new_v4()),
            "x",
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "foreign reverse",
    )
    .await?;
    let other = harness.started_order(world.variant_m, 1).await?;
    let response = harness
        .reverse(
            manager,
            id_of(&other)?,
            entries,
            entry,
            Some(Uuid::new_v4()),
            "x",
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "entry of other order",
    )
    .await?;
    let foreign_category = harness
        .create_reference(
            Actor::ForeignOwner,
            "/api/v1/admin/materials/categories",
            json!({"name": "Insumos B"}),
        )
        .await?;
    let foreign_material = harness
        .create_reference(
            Actor::ForeignOwner,
            "/api/v1/admin/materials",
            json!({"name": "Malha B", "category_id": foreign_category, "base_unit": "m"}),
        )
        .await?;
    let response = harness
        .record_entry(
            manager,
            order,
            entries,
            Some(Uuid::new_v4()),
            json!({"material_id": foreign_material, "quantity": "1", "unit_code": "m"}),
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "foreign material",
    )
    .await?;

    // Ordem pausada ou só liberada: order_not_in_progress.
    let response = harness
        .execute(manager, order, "pause", Some(json!({"reason": "Parada"})))
        .await?;
    expect(response, StatusCode::OK, "pause").await?;
    let response = harness
        .record_entry(manager, order, entries, Some(Uuid::new_v4()), valid.clone())
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "order_not_in_progress",
        "paused",
    )
    .await?;
    let response = harness
        .reverse(manager, order, entries, entry, Some(Uuid::new_v4()), "x")
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "order_not_in_progress",
        "paused reverse",
    )
    .await?;
    let planned = harness.planned_order(world.variant_m, 1).await?;
    let released = id_of(&planned)?;
    let response = harness.release(manager, released).await?;
    expect(response, StatusCode::OK, "release").await?;
    let response = harness
        .record_entry(manager, released, entries, Some(Uuid::new_v4()), valid)
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "order_not_in_progress",
        "released",
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn concurrent_consumptions_are_exact_and_idempotent() {
    run_with_server(|harness| Box::pin(concurrent_consumption_flow(harness))).await;
}

async fn concurrent_consumption_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let fabric = world.materials[0];
    let started = harness.started_order(world.variant_m, 50).await?;
    let order = id_of(&started)?;
    let path = format!("/orders/{order}/material-consumptions");

    // SC-001: 10 envios simultâneos com a mesma chave → 1 apontamento e 1 movimento.
    let key = Uuid::new_v4();
    let body = json!({"material_id": fabric, "quantity": "5", "unit_code": "m"});
    let results = concurrently_keyed(
        harness,
        manager,
        (0..10)
            .map(|_| (Method::POST, path.clone(), Some(key), Some(body.clone())))
            .collect(),
    )
    .await?;
    ensure(
        results.iter().all(|(status, body)| {
            *status == StatusCode::CREATED && body["id"] == results[0].1["id"]
        }),
        format!("{results:?}"),
    )?;
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM production_material_consumptions WHERE tenant_id = $1 AND order_id = $2",
    )
    .bind(harness.fixture.tenant_id)
    .bind(order)
    .fetch_one(&harness.database)
    .await?;
    ensure(count == 1, format!("one consumption, got {count}"))?;
    ensure(harness.material_stock(fabric).await? == "95", "stock 95")?;

    // SC-002: 8 consumos distintos simultâneos → soma exata.
    let results = concurrently_keyed(
        harness,
        manager,
        (0..8)
            .map(|_| {
                (
                    Method::POST,
                    path.clone(),
                    Some(Uuid::new_v4()),
                    Some(body.clone()),
                )
            })
            .collect(),
    )
    .await?;
    ensure(
        results
            .iter()
            .all(|(status, _)| *status == StatusCode::CREATED),
        format!("{results:?}"),
    )?;
    ensure(harness.material_stock(fabric).await? == "55", "stock 55")?;
    let (consumed, value): (rust_decimal::Decimal, Option<rust_decimal::Decimal>) = sqlx::query_as(
        "SELECT r.consumed_quantity, b.stock_value \
             FROM inventory_material_reservations r \
             JOIN inventory_material_stock_balances b \
               ON b.tenant_id = r.tenant_id AND b.material_id = r.material_id \
             WHERE r.tenant_id = $1 AND r.origin_id = $2 AND r.material_id = $3",
    )
    .bind(harness.fixture.tenant_id)
    .bind(order)
    .bind(fabric)
    .fetch_one(&harness.database)
    .await?;
    let value = value.ok_or("stock value must exist")?;
    ensure(
        consumed.normalize().to_string() == "45",
        format!("consumed {consumed}"),
    )?;
    ensure(
        value.normalize().to_string() == "1100",
        format!("value {value}"),
    )?;

    // Excedente × liberação de outra ordem do mesmo material: nunca acima do saldo.
    harness
        .consume(
            order,
            json!({"material_id": fabric, "quantity": "20.625", "unit_code": "m"}),
        )
        .await?;
    let planned = harness.planned_order(world.variant_m, 20).await?;
    let other = id_of(&planned)?;
    let results = concurrently_keyed(
        harness,
        manager,
        vec![
            (
                Method::POST,
                path.clone(),
                Some(Uuid::new_v4()),
                Some(
                    json!({"material_id": fabric, "quantity": "10", "unit_code": "m",
                            "reason": "Retrabalho"}),
                ),
            ),
            (Method::POST, format!("/orders/{other}/release"), None, None),
        ],
    )
    .await?;
    let successes = usize::from(results[0].0 == StatusCode::CREATED)
        + usize::from(results[1].0 == StatusCode::OK);
    ensure(successes == 1, format!("exactly one fits: {results:?}"))?;
    let on_hand: rust_decimal::Decimal = harness.material_stock(fabric).await?.parse()?;
    let reserved: rust_decimal::Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(quantity - consumed_quantity), 0)::numeric \
         FROM inventory_material_reservations \
         WHERE tenant_id = $1 AND material_id = $2 AND status = 'active'",
    )
    .bind(harness.fixture.tenant_id)
    .bind(fabric)
    .fetch_one(&harness.database)
    .await?;
    ensure(
        reserved <= on_hand,
        format!("reserved {reserved} > on hand {on_hand}"),
    )?;

    // Consumo × pausa simultâneos: resultado serial.
    let botao = world.materials[1];
    let results = concurrently_keyed(
        harness,
        manager,
        vec![
            (
                Method::POST,
                path.clone(),
                Some(Uuid::new_v4()),
                Some(json!({"material_id": botao, "quantity": "4", "unit_code": "unit"})),
            ),
            (
                Method::POST,
                format!("/orders/{order}/pause"),
                None,
                Some(json!({"reason": "Parada"})),
            ),
        ],
    )
    .await?;
    ensure(
        results[1].0 == StatusCode::OK,
        format!("pause: {results:?}"),
    )?;
    let stock = harness.material_stock(botao).await?;
    match results[0].0 {
        StatusCode::CREATED => ensure(stock == "996", format!("stock {stock}"))?,
        StatusCode::CONFLICT => {
            ensure(
                error_code(&results[0].1) == "order_not_in_progress",
                format!("{results:?}"),
            )?;
            ensure(stock == "1000", format!("stock {stock}"))?;
        }
        other => return Err(format!("unexpected {other}").into()),
    }
    Ok(())
}

// --- Ciclo 21, US3: mão de obra e máquina com snapshot da taxa (T024/T025) ---

impl Harness {
    /// Função e colaborador novos pela API do Resources; devolve (função, colaborador).
    async fn employee(&self, name: &str) -> TestResult<(Uuid, Uuid)> {
        let function = self
            .create_reference(
                Actor::Owner,
                "/api/v1/admin/resources/job-functions",
                json!({"name": format!("Função {name}")}),
            )
            .await?;
        let employee = self
            .create_reference(
                Actor::Owner,
                "/api/v1/admin/resources/employees",
                json!({"name": name, "job_function_id": function}),
            )
            .await?;
        Ok((function, employee))
    }

    async fn set_resource_status(&self, path: &str, status: &str) -> TestResult<()> {
        self.command(
            Actor::Owner,
            Method::PUT,
            &format!("/api/v1/admin/resources/{path}/status"),
            json!({"status": status}),
        )
        .await?;
        Ok(())
    }

    /// Data civil UTC de hoje somada a `days`, pela base de teste.
    async fn utc_date(&self, days: i32) -> TestResult<String> {
        Ok(sqlx::query_scalar(
            "SELECT to_char((now() AT TIME ZONE 'UTC')::date + $1, 'YYYY-MM-DD')",
        )
        .bind(days)
        .fetch_one(&self.database)
        .await?)
    }

    /// Snapshot gravado de uma linha de apontamento de tempo.
    async fn labor_snapshot(&self, entry: Uuid) -> TestResult<Option<rust_decimal::Decimal>> {
        Ok(sqlx::query_scalar(
            "SELECT hourly_rate FROM production_labor_entries WHERE tenant_id = $1 AND id = $2",
        )
        .bind(self.fixture.tenant_id)
        .bind(entry)
        .fetch_one(&self.database)
        .await?)
    }
}

const LABOR_KEYS: [&str; 15] = [
    "id",
    "order_id",
    "recorded_at",
    "recorded_by_user_id",
    "reversed",
    "reversed_at",
    "reversed_by_user_id",
    "reversal_reason",
    "operation_id",
    "employee_id",
    "work_center_id",
    "hours",
    "work_date",
    "is_rework",
    "has_rate",
];

#[tokio::test]
async fn labor_and_machine_entries_snapshot_rates() {
    run_with_server(|harness| Box::pin(time_entries_flow(harness))).await;
}

async fn time_entries_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let started = harness.started_order(world.variant_m, 50).await?;
    let order = id_of(&started)?;
    let corte = operation_id(&started, 0)?;
    let costura = operation_id(&started, 1)?;
    let (function, employee) = harness.employee("Ana").await?;
    let today = harness.utc_date(0).await?;
    let labor = |operation: Uuid, employee: Uuid, hours: &str, date: &str| json!({"operation_id": operation, "employee_id": employee, "hours": hours, "work_date": date});

    // Operação pendente → operation_not_started.
    let response = harness
        .record_entry(
            manager,
            order,
            "labor-entries",
            Some(Uuid::new_v4()),
            labor(corte, employee, "2", &today),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "operation_not_started",
        "pending",
    )
    .await?;
    for operation in [corte, costura] {
        let response = harness
            .execute(
                manager,
                order,
                &format!("operations/{operation}/start"),
                None,
            )
            .await?;
        expect(response, StatusCode::OK, "start operation").await?;
    }

    // Data fora do intervalo (antes do início ou futura) e horas inválidas → 422.
    for body in [
        labor(corte, employee, "2", &harness.utc_date(1).await?),
        labor(corte, employee, "2", &harness.utc_date(-1).await?),
        labor(corte, employee, "24.5", &today),
        labor(corte, employee, "1.00001", &today),
        labor(corte, employee, "2", "2026-02-30"),
        json!({"operation_id": corte, "employee_id": employee, "hours": "2", "work_date": today, "x": 1}),
    ] {
        let response = harness
            .record_entry(
                manager,
                order,
                "labor-entries",
                Some(Uuid::new_v4()),
                body.clone(),
            )
            .await?;
        expect_error(
            response,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            "labor 422",
        )
        .await
        .map_err(|error| format!("{body}: {error}"))?;
    }

    // Mão de obra no corte: taxa de 25 congelada.
    let key = Uuid::new_v4();
    let response = harness
        .record_entry(
            manager,
            order,
            "labor-entries",
            Some(key),
            labor(corte, employee, "2.5", &today),
        )
        .await?;
    let first = expect(response, StatusCode::CREATED, "labor").await?;
    assert_keys(&first, &LABOR_KEYS)?;
    assert_text(&first, "/hours", "2.5")?;
    assert_text(&first, "/work_date", &today)?;
    assert_text(&first, "/work_center_id", &world.corte.to_string())?;
    ensure(
        first["has_rate"] == json!(true) && first["is_rework"] == json!(false),
        format!("{first}"),
    )?;
    let mut without_flag = first.clone();
    if let Some(map) = without_flag.as_object_mut() {
        map.remove("has_rate");
    }
    assert_no_cost_fields(&without_flag)?;
    let first_id = id_of(&first)?;
    ensure(
        harness.labor_snapshot(first_id).await? == Some(rust_decimal::Decimal::from(25)),
        "labor snapshot 25",
    )?;
    let response = harness
        .record_entry(
            manager,
            order,
            "labor-entries",
            Some(key),
            labor(corte, employee, "2.5", &today),
        )
        .await?;
    ensure(
        expect(response, StatusCode::CREATED, "labor replay").await? == first,
        "replay",
    )?;

    // Nova taxa a partir de hoje: o snapshot anterior não muda; o novo apontamento usa 40.
    harness
        .create_reference(
            Actor::Owner,
            &format!(
                "/api/v1/admin/resources/work-centers/{}/labor-rates",
                world.corte
            ),
            json!({"hourly_rate": "40", "effective_from": today}),
        )
        .await?;
    harness
        .create_reference(
            Actor::Owner,
            &format!(
                "/api/v1/admin/resources/work-centers/{}/labor-rates",
                world.corte
            ),
            json!({"hourly_rate": "99", "effective_from": harness.utc_date(1).await?}),
        )
        .await?;
    let second = harness
        .record_entry(
            manager,
            order,
            "labor-entries",
            Some(Uuid::new_v4()),
            json!({"operation_id": corte, "employee_id": employee, "hours": "1",
                   "work_date": today, "is_rework": true}),
        )
        .await?;
    let second = expect(second, StatusCode::CREATED, "labor 2").await?;
    ensure(second["is_rework"] == json!(true), format!("{second}"))?;
    ensure(
        harness.labor_snapshot(id_of(&second)?).await? == Some(rust_decimal::Decimal::from(40)),
        "rate chosen by work date",
    )?;
    ensure(
        harness.labor_snapshot(first_id).await? == Some(rust_decimal::Decimal::from(25)),
        "snapshot unchanged",
    )?;

    // Máquina na costura: componentes congelados; máquina de outro centro recusada.
    let response = harness
        .record_entry(
            manager,
            order,
            "machine-entries",
            Some(Uuid::new_v4()),
            json!({"operation_id": costura, "machine_id": world.reta, "hours": "3", "work_date": today}),
        )
        .await?;
    let machine = expect(response, StatusCode::CREATED, "machine").await?;
    assert_text(&machine, "/machine_id", &world.reta.to_string())?;
    assert_text(&machine, "/work_center_id", &world.cost.to_string())?;
    ensure(machine["has_rate"] == json!(true), format!("{machine}"))?;
    let snapshot: (
        Option<rust_decimal::Decimal>,
        Option<rust_decimal::Decimal>,
        Option<rust_decimal::Decimal>,
        Option<rust_decimal::Decimal>,
    ) = sqlx::query_as(
        "SELECT hourly_rate, depreciation_rate, energy_rate, maintenance_rate \
             FROM production_machine_entries WHERE tenant_id = $1 AND id = $2",
    )
    .bind(harness.fixture.tenant_id)
    .bind(id_of(&machine)?)
    .fetch_one(&harness.database)
    .await?;
    ensure(
        snapshot
            == (
                Some(rust_decimal::Decimal::from(6)),
                Some(rust_decimal::Decimal::from(4)),
                Some("1.5".parse()?),
                Some("0.5".parse()?),
            ),
        format!("machine snapshot {snapshot:?}"),
    )?;
    let response = harness
        .record_entry(
            manager,
            order,
            "machine-entries",
            Some(Uuid::new_v4()),
            json!({"operation_id": corte, "machine_id": world.reta, "hours": "1", "work_date": today}),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "machine_not_in_work_center",
        "other center",
    )
    .await?;

    // Operação concluída continua aceitando apontamentos; sem taxa → has_rate falso.
    let response = harness
        .execute(
            manager,
            order,
            &format!("operations/{costura}/complete"),
            None,
        )
        .await?;
    expect(response, StatusCode::OK, "complete").await?;
    let other_center = harness
        .create_reference(
            Actor::Owner,
            "/api/v1/admin/resources/work-centers",
            json!({"name": "Sem taxa", "code": "NORATE"}),
        )
        .await?;
    let unrated = harness
        .create_reference(
            Actor::Owner,
            "/api/v1/admin/resources/machines",
            json!({"name": "Overloque", "code": "OVER-01", "work_center_id": other_center}),
        )
        .await?;
    let response = harness
        .record_entry(
            manager,
            order,
            "labor-entries",
            Some(Uuid::new_v4()),
            labor(costura, employee, "1", &today),
        )
        .await?;
    expect(
        response,
        StatusCode::CREATED,
        "labor on completed operation",
    )
    .await?;
    let response = harness
        .record_entry(
            manager,
            order,
            "machine-entries",
            Some(Uuid::new_v4()),
            json!({"operation_id": costura, "machine_id": unrated, "hours": "1", "work_date": today}),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "machine_not_in_work_center",
        "unrated",
    )
    .await?;

    // Colaborador inexistente → 404; inativo ou com função inativa → inactive_reference.
    let response = harness
        .record_entry(
            manager,
            order,
            "labor-entries",
            Some(Uuid::new_v4()),
            labor(corte, Uuid::new_v4(), "1", &today),
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "unknown employee",
    )
    .await?;
    let (_, inactive_employee) = harness.employee("Bia").await?;
    harness
        .set_resource_status(&format!("employees/{inactive_employee}"), "inactive")
        .await?;
    let response = harness
        .record_entry(
            manager,
            order,
            "labor-entries",
            Some(Uuid::new_v4()),
            labor(corte, inactive_employee, "1", &today),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "inactive_reference",
        "inactive employee",
    )
    .await?;
    harness
        .set_resource_status(&format!("job-functions/{function}"), "inactive")
        .await?;
    let response = harness
        .record_entry(
            manager,
            order,
            "labor-entries",
            Some(Uuid::new_v4()),
            labor(corte, employee, "1", &today),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "inactive_reference",
        "inactive function",
    )
    .await?;

    // Estorno e listas.
    let response = harness
        .reverse(
            manager,
            order,
            "labor-entries",
            first_id,
            Some(Uuid::new_v4()),
            "Horas em dobro",
        )
        .await?;
    let reversed = expect(response, StatusCode::CREATED, "reverse labor").await?;
    assert_keys(&reversed, &LABOR_KEYS)?;
    ensure(reversed["reversed"] == json!(true), format!("{reversed}"))?;
    let response = harness
        .reverse(
            manager,
            order,
            "labor-entries",
            first_id,
            Some(Uuid::new_v4()),
            "De novo",
        )
        .await?;
    expect_error(response, StatusCode::CONFLICT, "already_reversed", "twice").await?;
    let response = harness
        .reverse(
            manager,
            order,
            "machine-entries",
            id_of(&machine)?,
            Some(Uuid::new_v4()),
            "Errado",
        )
        .await?;
    expect(response, StatusCode::CREATED, "reverse machine").await?;
    let response = harness
        .reverse(
            manager,
            order,
            "machine-entries",
            first_id,
            Some(Uuid::new_v4()),
            "Tipo",
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "labor via machine route",
    )
    .await?;
    let response = harness
        .production(
            Actor::Auditor,
            Method::GET,
            &format!("/orders/{order}/labor-entries"),
            None,
            None,
        )
        .await?;
    let list = expect(response, StatusCode::OK, "labor list").await?;
    ensure(
        list["items"].as_array().map(Vec::len) == Some(3),
        format!("{list}"),
    )?;
    ensure(list["items"][0]["id"] == first["id"], format!("{list}"))?;
    let response = harness
        .production(
            Actor::Auditor,
            Method::GET,
            &format!("/orders/{order}/machine-entries"),
            None,
            None,
        )
        .await?;
    let list = expect(response, StatusCode::OK, "machine list").await?;
    ensure(
        list["items"].as_array().map(Vec::len) == Some(1),
        format!("{list}"),
    )?;
    ensure(
        harness
            .entity_audit("production_labor_entry", first_id)
            .await?
            == [
                "production.labor_entry.recorded",
                "production.labor_entry.reversed",
            ],
        "labor audit",
    )?;
    Ok(())
}

#[tokio::test]
async fn time_entries_are_idempotent_and_tenant_scoped() {
    run_with_server(|harness| Box::pin(time_entries_isolation_flow(harness))).await;
}

async fn time_entries_isolation_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let started = harness.started_order(world.variant_m, 10).await?;
    let order = id_of(&started)?;
    let costura = operation_id(&started, 1)?;
    let response = harness
        .execute(manager, order, &format!("operations/{costura}/start"), None)
        .await?;
    expect(response, StatusCode::OK, "start").await?;
    let (_, employee) = harness.employee("Caio").await?;
    let today = harness.utc_date(0).await?;
    let body =
        json!({"operation_id": costura, "employee_id": employee, "hours": "1", "work_date": today});

    // 10 envios simultâneos com a mesma chave → 1 registro.
    let key = Uuid::new_v4();
    let path = format!("/orders/{order}/labor-entries");
    let results = concurrently_keyed(
        harness,
        manager,
        (0..10)
            .map(|_| (Method::POST, path.clone(), Some(key), Some(body.clone())))
            .collect(),
    )
    .await?;
    ensure(
        results.iter().all(|(status, item)| {
            *status == StatusCode::CREATED && item["id"] == results[0].1["id"]
        }),
        format!("{results:?}"),
    )?;
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM production_labor_entries WHERE tenant_id = $1 AND order_id = $2",
    )
    .bind(harness.fixture.tenant_id)
    .bind(order)
    .fetch_one(&harness.database)
    .await?;
    ensure(count == 1, format!("one labor entry, got {count}"))?;
    let entry = uuid_at(&results[0].1, "/id")?;

    // Outra loja: ordem e apontamento → 404; operação, colaborador e máquina de outra loja → 404.
    let machine_body = json!({"operation_id": costura, "machine_id": world.reta, "hours": "1",
                              "work_date": today});
    for (entries, payload) in [("labor-entries", &body), ("machine-entries", &machine_body)] {
        let response = harness
            .record_entry(
                Actor::ForeignOwner,
                order,
                entries,
                Some(Uuid::new_v4()),
                payload.clone(),
            )
            .await?;
        expect_error(
            response,
            StatusCode::NOT_FOUND,
            "not_found",
            "foreign order",
        )
        .await?;
        let response = harness
            .production(
                Actor::ForeignOwner,
                Method::GET,
                &format!("/orders/{order}/{entries}"),
                None,
                None,
            )
            .await?;
        expect_error(response, StatusCode::NOT_FOUND, "not_found", "foreign list").await?;
    }
    let response = harness
        .reverse(
            Actor::ForeignOwner,
            order,
            "labor-entries",
            entry,
            Some(Uuid::new_v4()),
            "x",
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "foreign reverse",
    )
    .await?;
    let foreign_function = harness
        .create_reference(
            Actor::ForeignOwner,
            "/api/v1/admin/resources/job-functions",
            json!({"name": "Função B"}),
        )
        .await?;
    let foreign_employee = harness
        .create_reference(
            Actor::ForeignOwner,
            "/api/v1/admin/resources/employees",
            json!({"name": "Dani", "job_function_id": foreign_function}),
        )
        .await?;
    let foreign_center = harness
        .create_reference(
            Actor::ForeignOwner,
            "/api/v1/admin/resources/work-centers",
            json!({"name": "Costura B", "code": "COST"}),
        )
        .await?;
    let foreign_machine = harness
        .create_reference(
            Actor::ForeignOwner,
            "/api/v1/admin/resources/machines",
            json!({"name": "Reta B", "code": "RETA-01", "work_center_id": foreign_center}),
        )
        .await?;
    let response = harness
        .record_entry(
            manager,
            order,
            "labor-entries",
            Some(Uuid::new_v4()),
            json!({"operation_id": costura, "employee_id": foreign_employee, "hours": "1", "work_date": today}),
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "foreign employee",
    )
    .await?;
    let response = harness
        .record_entry(
            manager,
            order,
            "machine-entries",
            Some(Uuid::new_v4()),
            json!({"operation_id": costura, "machine_id": foreign_machine, "hours": "1", "work_date": today}),
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "foreign machine",
    )
    .await?;
    let other = harness.started_order(world.variant_m, 1).await?;
    let response = harness
        .record_entry(
            manager,
            order,
            "labor-entries",
            Some(Uuid::new_v4()),
            json!({"operation_id": operation_id(&other, 0)?, "employee_id": employee, "hours": "1", "work_date": today}),
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "operation of other order",
    )
    .await?;
    for actor in [Actor::Auditor, Actor::CatalogManager] {
        let response = harness
            .record_entry(
                actor,
                order,
                "machine-entries",
                Some(Uuid::new_v4()),
                machine_body.clone(),
            )
            .await?;
        expect_error(response, StatusCode::FORBIDDEN, "forbidden", "forbidden").await?;
    }
    Ok(())
}

// --- Ciclo 21, US4: perdas de material, refugo e retrabalho (T031) ---

#[tokio::test]
async fn losses_and_scrap_are_separate_traceable_and_reversible() {
    run_with_server(|harness| Box::pin(loss_and_scrap_flow(harness))).await;
}

async fn loss_and_scrap_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let fabric = world.materials[0];
    let started = harness.started_order(world.variant_m, 50).await?;
    let order = id_of(&started)?;
    let costura = operation_id(&started, 1)?;

    // Perda de 2 m: saída production_loss valorizada, reserva intacta.
    let response = harness
        .record_entry(
            manager,
            order,
            "material-losses",
            Some(Uuid::new_v4()),
            json!({"material_id": fabric, "quantity": "2", "unit_code": "m"}),
        )
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "no reason",
    )
    .await?;
    let response = harness
        .record_entry(
            manager,
            order,
            "material-losses",
            Some(Uuid::new_v4()),
            json!({"material_id": fabric, "quantity": "2", "unit_code": "m",
                   "reason": "Rasgo no enfesto"}),
        )
        .await?;
    let loss = expect(response, StatusCode::CREATED, "loss").await?;
    assert_keys(
        &loss,
        &[
            "id",
            "order_id",
            "recorded_at",
            "recorded_by_user_id",
            "reversed",
            "reversed_at",
            "reversed_by_user_id",
            "reversal_reason",
            "material_id",
            "quantity",
            "unit_code",
            "base_quantity",
            "reason",
            "movement_id",
            "return_movement_id",
        ],
    )?;
    assert_text(&loss, "/base_quantity", "2")?;
    assert_text(&loss, "/reason", "Rasgo no enfesto")?;
    assert_no_cost_fields(&loss)?;
    let (value, reason) = harness
        .movement_value(uuid_at(&loss, "/movement_id")?)
        .await?;
    ensure(reason == "production_loss", reason.clone())?;
    ensure(
        value == Some(rust_decimal::Decimal::from(-40)),
        format!("{value:?}"),
    )?;
    ensure(harness.material_stock(fabric).await? == "98", "stock 98")?;
    let response = harness.availability(manager, order).await?;
    let availability = expect(response, StatusCode::OK, "availability").await?;
    assert_text(
        availability_line(&availability, fabric)?,
        "/reserved_for_order",
        "65.625",
    )?;

    // Perda que invadiria a reserva (livre = 98 − 65,625 = 32,375 m) é recusada.
    let response = harness
        .record_entry(
            manager,
            order,
            "material-losses",
            Some(Uuid::new_v4()),
            json!({"material_id": fabric, "quantity": "33", "unit_code": "m", "reason": "Muito"}),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "insufficient_availability",
        "invade",
    )
    .await?;

    // Refugo de 3 peças na costura, sem estoque.
    let response = harness
        .record_entry(
            manager,
            order,
            "scrap-entries",
            Some(Uuid::new_v4()),
            json!({"operation_id": costura, "quantity": 3, "reason": "Costura torta"}),
        )
        .await?;
    let scrap = expect(response, StatusCode::CREATED, "scrap").await?;
    assert_keys(
        &scrap,
        &[
            "id",
            "order_id",
            "recorded_at",
            "recorded_by_user_id",
            "reversed",
            "reversed_at",
            "reversed_by_user_id",
            "reversal_reason",
            "operation_id",
            "quantity",
            "reason",
        ],
    )?;
    ensure(scrap["quantity"] == json!(3), format!("{scrap}"))?;
    assert_text(&scrap, "/operation_id", &costura.to_string())?;
    let response = harness
        .record_entry(
            manager,
            order,
            "scrap-entries",
            Some(Uuid::new_v4()),
            json!({"quantity": 1, "reason": "Sem operação"}),
        )
        .await?;
    let loose_scrap = expect(response, StatusCode::CREATED, "scrap without operation").await?;
    ensure(
        loose_scrap["operation_id"].is_null(),
        format!("{loose_scrap}"),
    )?;
    for body in [
        json!({"quantity": 0, "reason": "x"}),
        json!({"quantity": 1_000_001, "reason": "x"}),
        json!({"quantity": "3", "reason": "x"}),
        json!({"quantity": 3}),
    ] {
        let response = harness
            .record_entry(
                manager,
                order,
                "scrap-entries",
                Some(Uuid::new_v4()),
                body.clone(),
            )
            .await?;
        expect_error(
            response,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            "scrap 422",
        )
        .await
        .map_err(|error| format!("{body}: {error}"))?;
    }
    ensure(
        harness.material_stock(fabric).await? == "98",
        "scrap keeps stock",
    )?;

    // Estorno da perda: devolução production_return de mesmo valor; estorno do refugo.
    let response = harness
        .reverse(
            manager,
            order,
            "material-losses",
            id_of(&loss)?,
            Some(Uuid::new_v4()),
            "Errado",
        )
        .await?;
    let reversed = expect(response, StatusCode::CREATED, "reverse loss").await?;
    let (value, reason) = harness
        .movement_value(uuid_at(&reversed, "/return_movement_id")?)
        .await?;
    ensure(reason == "production_return", reason.clone())?;
    ensure(
        value == Some(rust_decimal::Decimal::from(40)),
        format!("{value:?}"),
    )?;
    ensure(harness.material_stock(fabric).await? == "100", "stock 100")?;
    let response = harness.availability(manager, order).await?;
    let availability = expect(response, StatusCode::OK, "availability").await?;
    assert_text(
        availability_line(&availability, fabric)?,
        "/reserved_for_order",
        "65.625",
    )?;
    let response = harness
        .reverse(
            manager,
            order,
            "scrap-entries",
            id_of(&scrap)?,
            Some(Uuid::new_v4()),
            "Recuperada",
        )
        .await?;
    let reversed_scrap = expect(response, StatusCode::CREATED, "reverse scrap").await?;
    ensure(
        reversed_scrap["reversed"] == json!(true),
        format!("{reversed_scrap}"),
    )?;
    let response = harness
        .production(
            Actor::Auditor,
            Method::GET,
            &format!("/orders/{order}/scrap-entries"),
            None,
            None,
        )
        .await?;
    let list = expect(response, StatusCode::OK, "scrap list").await?;
    ensure(
        list["items"].as_array().map(Vec::len) == Some(2),
        format!("{list}"),
    )?;
    let response = harness
        .production(
            Actor::Auditor,
            Method::GET,
            &format!("/orders/{order}/material-losses"),
            None,
            None,
        )
        .await?;
    let list = expect(response, StatusCode::OK, "loss list").await?;
    ensure(
        list["items"][0]["reversed"] == json!(true),
        format!("{list}"),
    )?;
    ensure(
        harness
            .entity_audit("production_scrap_entry", id_of(&scrap)?)
            .await?
            == [
                "production.scrap_entry.recorded",
                "production.scrap_entry.reversed",
            ],
        "scrap audit",
    )?;
    ensure(
        harness
            .entity_audit("production_material_loss", id_of(&loss)?)
            .await?
            == [
                "production.material_loss.recorded",
                "production.material_loss.reversed",
            ],
        "loss audit",
    )?;
    Ok(())
}

#[tokio::test]
async fn concurrent_reversals_apply_once_and_losses_are_tenant_scoped() {
    run_with_server(|harness| Box::pin(concurrent_reversal_flow(harness))).await;
}

async fn concurrent_reversal_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let fabric = world.materials[0];
    let started = harness.started_order(world.variant_m, 10).await?;
    let order = id_of(&started)?;
    let response = harness
        .record_entry(
            manager,
            order,
            "material-losses",
            Some(Uuid::new_v4()),
            json!({"material_id": fabric, "quantity": "1.5", "unit_code": "m", "reason": "Corte"}),
        )
        .await?;
    let loss = expect(response, StatusCode::CREATED, "loss").await?;
    let entry = id_of(&loss)?;

    // 10 estornos simultâneos com chaves diferentes → 1 estorno e 1 devolução.
    let path = format!("/orders/{order}/material-losses/{entry}/reverse");
    let results = concurrently_keyed(
        harness,
        manager,
        (0..10)
            .map(|_| {
                (
                    Method::POST,
                    path.clone(),
                    Some(Uuid::new_v4()),
                    Some(json!({"reason": "Paralelo"})),
                )
            })
            .collect(),
    )
    .await?;
    let created = results
        .iter()
        .filter(|(status, _)| *status == StatusCode::CREATED)
        .count();
    let rejected = results
        .iter()
        .filter(|(status, body)| {
            *status == StatusCode::CONFLICT && error_code(body) == "already_reversed"
        })
        .count();
    ensure(created == 1 && rejected == 9, format!("{results:?}"))?;
    let returns: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM inventory_material_stock_movements \
         WHERE tenant_id = $1 AND material_id = $2 AND reason_key = 'production_return'",
    )
    .bind(harness.fixture.tenant_id)
    .bind(fabric)
    .fetch_one(&harness.database)
    .await?;
    ensure(returns == 1, format!("one return movement, got {returns}"))?;
    ensure(
        harness.material_stock(fabric).await? == "100",
        "stock restored",
    )?;

    // Outra loja: perda, refugo e operação → 404.
    let loss_body =
        json!({"material_id": fabric, "quantity": "1", "unit_code": "m", "reason": "x"});
    let scrap_body = json!({"quantity": 1, "reason": "x"});
    for (entries, body) in [
        ("material-losses", &loss_body),
        ("scrap-entries", &scrap_body),
    ] {
        let response = harness
            .record_entry(
                Actor::ForeignOwner,
                order,
                entries,
                Some(Uuid::new_v4()),
                body.clone(),
            )
            .await?;
        expect_error(response, StatusCode::NOT_FOUND, "not_found", "foreign").await?;
        let response = harness
            .production(
                Actor::ForeignOwner,
                Method::GET,
                &format!("/orders/{order}/{entries}"),
                None,
                None,
            )
            .await?;
        expect_error(response, StatusCode::NOT_FOUND, "not_found", "foreign list").await?;
        let response = harness
            .record_entry(
                Actor::Auditor,
                order,
                entries,
                Some(Uuid::new_v4()),
                body.clone(),
            )
            .await?;
        expect_error(response, StatusCode::FORBIDDEN, "forbidden", "auditor").await?;
    }
    let response = harness
        .reverse(
            Actor::ForeignOwner,
            order,
            "material-losses",
            entry,
            Some(Uuid::new_v4()),
            "x",
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "foreign reverse",
    )
    .await?;
    let other = harness.started_order(world.variant_m, 1).await?;
    let response = harness
        .record_entry(
            manager,
            order,
            "scrap-entries",
            Some(Uuid::new_v4()),
            json!({"operation_id": operation_id(&other, 0)?, "quantity": 1, "reason": "x"}),
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "operation of other order",
    )
    .await?;
    let response = harness
        .execute(manager, order, "pause", Some(json!({"reason": "Parada"})))
        .await?;
    expect(response, StatusCode::OK, "pause").await?;
    let response = harness
        .record_entry(
            manager,
            order,
            "scrap-entries",
            Some(Uuid::new_v4()),
            scrap_body,
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "order_not_in_progress",
        "paused",
    )
    .await?;
    Ok(())
}

// --- Ciclo 21, US5: consulta da execução (T036) ---

#[tokio::test]
async fn material_usage_is_net_of_reversals_and_lists_are_bounded() {
    run_with_server(|harness| Box::pin(material_usage_flow(harness))).await;
}

async fn material_usage_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let fabric = world.materials[0];
    let button = world.materials[1];
    let started = harness.started_order(world.variant_m, 50).await?;
    let order = id_of(&started)?;
    harness
        .consume(
            order,
            json!({"material_id": fabric, "quantity": "60", "unit_code": "m"}),
        )
        .await?;
    harness
        .consume(
            order,
            json!({"material_id": fabric, "quantity": "10", "unit_code": "m", "reason": "Defeito"}),
        )
        .await?;
    let response = harness
        .record_entry(
            manager,
            order,
            "material-losses",
            Some(Uuid::new_v4()),
            json!({"material_id": fabric, "quantity": "2", "unit_code": "m", "reason": "Rasgo"}),
        )
        .await?;
    expect(response, StatusCode::CREATED, "loss").await?;
    let loose = harness.loose_material("Elástico", "50", Some("1")).await?;
    harness
        .consume(
            order,
            json!({"material_id": loose, "quantity": "2", "unit_code": "m", "reason": "Ajuste"}),
        )
        .await?;
    let reverted = harness
        .consume(
            order,
            json!({"material_id": loose, "quantity": "1", "unit_code": "m", "reason": "Ajuste"}),
        )
        .await?;
    let response = harness
        .reverse(
            manager,
            order,
            "material-consumptions",
            id_of(&reverted)?,
            Some(Uuid::new_v4()),
            "Errado",
        )
        .await?;
    expect(response, StatusCode::CREATED, "reverse").await?;

    let response = harness
        .production(
            Actor::Auditor,
            Method::GET,
            &format!("/orders/{order}/material-usage"),
            None,
            None,
        )
        .await?;
    let usage = expect(response, StatusCode::OK, "usage").await?;
    assert_text(&usage, "/order_id", &order.to_string())?;
    assert_no_cost_fields(&usage)?;
    let line = |material: Uuid| -> TestResult<&Value> {
        usage["materials"]
            .as_array()
            .and_then(|lines| {
                lines
                    .iter()
                    .find(|line| line["material_id"] == json!(material))
            })
            .ok_or_else(|| format!("{material} missing in {usage}").into())
    };
    let expectations: [(Uuid, bool, &str, [&str; 6]); 4] = [
        (
            fabric,
            true,
            "m",
            ["65.625", "65.625", "65.625", "0", "4.375", "2"],
        ),
        (button, true, "unit", ["200", "200", "0", "200", "0", "0"]),
        (
            world.materials[2],
            true,
            "unit",
            ["51", "51", "0", "51", "0", "0"],
        ),
        (loose, false, "m", ["0", "0", "0", "0", "2", "0"]),
    ];
    for (material, in_snapshot, unit, values) in expectations {
        let item = line(material)?;
        assert_keys(
            item,
            &[
                "material_id",
                "in_snapshot",
                "base_unit_code",
                "required_quantity",
                "reserved_quantity",
                "consumed_from_reservation",
                "remaining_reserved",
                "over_planned_consumed",
                "lost_quantity",
            ],
        )?;
        ensure(item["in_snapshot"] == json!(in_snapshot), format!("{item}"))?;
        assert_text(item, "/base_unit_code", unit)?;
        for (field, value) in [
            "/required_quantity",
            "/reserved_quantity",
            "/consumed_from_reservation",
            "/remaining_reserved",
            "/over_planned_consumed",
            "/lost_quantity",
        ]
        .into_iter()
        .zip(values)
        {
            assert_text(item, field, value)?;
        }
    }
    ensure(
        usage["materials"].as_array().map(Vec::len) == Some(4),
        format!("three snapshot materials and one outside: {usage}"),
    )?;
    ensure(
        usage["materials"][3]["material_id"] == json!(loose),
        format!("{usage}"),
    )?;

    // Ordem de outra loja, papel sem leitura e paginação inválida.
    let response = harness
        .production(
            Actor::ForeignOwner,
            Method::GET,
            &format!("/orders/{order}/material-usage"),
            None,
            None,
        )
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "foreign usage",
    )
    .await?;
    let response = harness
        .production(
            Actor::CatalogManager,
            Method::GET,
            &format!("/orders/{order}/material-usage"),
            None,
            None,
        )
        .await?;
    expect_error(
        response,
        StatusCode::FORBIDDEN,
        "forbidden",
        "catalog usage",
    )
    .await?;
    for entries in [
        "material-consumptions",
        "material-losses",
        "labor-entries",
        "machine-entries",
        "scrap-entries",
    ] {
        for query in ["limit=0", "limit=101", "offset=10001", "limit=abc"] {
            let response = harness
                .production(
                    manager,
                    Method::GET,
                    &format!("/orders/{order}/{entries}?{query}"),
                    None,
                    None,
                )
                .await?;
            expect_error(
                response,
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_error",
                query,
            )
            .await
            .map_err(|error| format!("{entries}?{query}: {error}"))?;
        }
        let response = harness
            .production(
                Actor::Auditor,
                Method::GET,
                &format!("/orders/{order}/{entries}?limit=100&offset=10000"),
                None,
                None,
            )
            .await?;
        let page = expect(response, StatusCode::OK, entries).await?;
        ensure(page["items"] == json!([]), format!("{page}"))?;
        assert_no_cost_fields(&page)?;
    }
    let response = harness
        .production(
            Actor::Auditor,
            Method::GET,
            &format!("/orders/{order}/material-consumptions"),
            None,
            None,
        )
        .await?;
    let list = expect(response, StatusCode::OK, "consumptions").await?;
    let recorded: Vec<&str> = list["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["recorded_at"].as_str())
        .collect();
    let mut sorted = recorded.clone();
    sorted.sort_unstable();
    ensure(
        recorded == sorted && recorded.len() == 4,
        format!("chronological: {recorded:?}"),
    )?;
    ensure(
        list["limit"] == json!(50),
        format!("default limit 50: {list}"),
    )?;
    Ok(())
}

// --- Convergência (T044): estorno verifica a existência do apontamento antes do estado ---

#[tokio::test]
async fn reversal_of_a_missing_entry_is_not_found_even_when_the_order_is_paused() {
    run_with_server(|harness| Box::pin(missing_reversal_flow(harness))).await;
}

async fn missing_reversal_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let order = id_of(&harness.started_order(world.variant_m, 50).await?)?;
    let other = id_of(&harness.started_order(world.variant_m, 1).await?)?;
    let entry = harness
        .consume(
            other,
            json!({"material_id": world.materials[1], "quantity": "1", "unit_code": "unit"}),
        )
        .await?;
    let response = harness
        .execute(
            manager,
            order,
            "pause",
            Some(json!({"reason": "Falta de energia"})),
        )
        .await?;
    expect(response, StatusCode::OK, "pause").await?;
    for (entries, entry_id, label) in [
        (
            "material-consumptions",
            Uuid::new_v4(),
            "missing consumption",
        ),
        (
            "material-consumptions",
            id_of(&entry)?,
            "entry of another order",
        ),
        ("material-losses", Uuid::new_v4(), "missing loss"),
        ("labor-entries", Uuid::new_v4(), "missing labor"),
        ("machine-entries", Uuid::new_v4(), "missing machine"),
        ("scrap-entries", Uuid::new_v4(), "missing scrap"),
    ] {
        let response = harness
            .reverse(
                manager,
                order,
                entries,
                entry_id,
                Some(Uuid::new_v4()),
                "Errado",
            )
            .await?;
        expect_error(response, StatusCode::NOT_FOUND, "not_found", label).await?;
    }
    Ok(())
}

// --- Ciclo 22: conclusão, custo real e encerramento (decisão D11: submódulo do mesmo alvo) ---

#[path = "production_api/completion.rs"]
mod completion;

/// P1-111: `production_manager` lê catálogo, materiais e estoque para selecionar variantes e
/// materiais, mas continua sem escrita nesses contextos.
#[tokio::test]
async fn production_manager_reads_catalog_materials_and_inventory_for_selection() {
    run_with_server(|harness| Box::pin(selection_reads_flow(harness))).await;
}

async fn selection_reads_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = Actor::ProductionManager;
    let material = world.materials[0];
    let reads = [
        "/api/v1/admin/catalog/products".to_owned(),
        "/api/v1/admin/materials".to_owned(),
        "/api/v1/admin/materials/units".to_owned(),
        format!("/api/v1/admin/materials/{material}"),
        format!("/api/v1/admin/inventory/variants/{}/stock", world.variant_m),
        format!("/api/v1/admin/inventory/materials/{material}/stock"),
    ];
    for path in &reads {
        let response = harness.send(manager, Method::GET, path, None, None).await?;
        expect(response, StatusCode::OK, path).await?;
    }

    let writes = [
        (
            "/api/v1/admin/catalog/products".to_owned(),
            json!({"name": "Sem permissão"}),
        ),
        (
            "/api/v1/admin/materials/categories".to_owned(),
            json!({"name": "Sem permissão"}),
        ),
        (
            format!("/api/v1/admin/inventory/materials/{material}/movements"),
            json!({"movement_type": "inbound", "quantity": "1", "unit_code": "m",
                   "reason": "inventory_count"}),
        ),
    ];
    for (path, body) in writes {
        let response = harness
            .send(
                manager,
                Method::POST,
                &path,
                Some(Uuid::new_v4()),
                Some(body),
            )
            .await?;
        expect(response, StatusCode::FORBIDDEN, &path).await?;
    }
    Ok(())
}

/// P1-112: `inventory_manager` localiza a variante pelo catálogo (produto, variantes, SKU) para
/// consultar e movimentar o saldo, sem ganhar escrita no Catalog; recursos de outro tenant
/// respondem como inexistentes. `procurement_manager` não ganha leitura de catálogo nem de saldo.
#[tokio::test]
async fn inventory_manager_reads_catalog_to_locate_variants_for_stock() {
    run_with_server(|harness| Box::pin(inventory_manager_catalog_flow(harness))).await;
}

async fn inventory_manager_catalog_flow(harness: &Harness) -> TestResult<()> {
    let manager = Actor::InventoryManager;
    let product = harness
        .create_reference(
            Actor::Owner,
            "/api/v1/admin/catalog/products",
            json!({"name": "Camiseta estoque"}),
        )
        .await?;
    let variants_path = format!("/api/v1/admin/catalog/products/{product}/variants");
    let variant = harness
        .create_reference(Actor::Owner, &variants_path, variant_body("EST-M", "M"))
        .await?;

    let response = harness
        .send(
            manager,
            Method::GET,
            "/api/v1/admin/catalog/products?limit=100",
            None,
            None,
        )
        .await?;
    let listed = expect(response, StatusCode::OK, "manager product list").await?;
    assert!(
        listed.to_string().contains(&product.to_string()),
        "product list must include {product}: {listed}"
    );
    let response = harness
        .send(
            manager,
            Method::GET,
            &format!("/api/v1/admin/catalog/products/{product}"),
            None,
            None,
        )
        .await?;
    let detail = expect(response, StatusCode::OK, "manager product detail").await?;
    assert_eq!(detail["name"], "Camiseta estoque");
    let response = harness
        .send(manager, Method::GET, &variants_path, None, None)
        .await?;
    let variants = expect(response, StatusCode::OK, "manager variant list").await?;
    let listed_variant = variants
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["id"] == json!(variant.to_string()))
        })
        .ok_or_else(|| format!("variant {variant} missing: {variants}"))?;
    assert!(
        listed_variant["sku"]
            .as_str()
            .is_some_and(|sku| sku.starts_with("EST-M-")),
        "variant must expose its SKU: {listed_variant}"
    );

    let stock_path = format!("/api/v1/admin/inventory/variants/{variant}/stock");
    let response = harness
        .send(manager, Method::GET, &stock_path, None, None)
        .await?;
    expect(response, StatusCode::OK, "manager variant stock").await?;
    let response = harness
        .send(
            manager,
            Method::POST,
            &format!("/api/v1/admin/inventory/variants/{variant}/movements"),
            Some(Uuid::new_v4()),
            Some(json!({"movement_type": "inbound", "quantity": 3,
                        "reason": "opening_stock"})),
        )
        .await?;
    expect(response, StatusCode::CREATED, "manager variant movement").await?;

    let writes = [
        (
            Method::POST,
            "/api/v1/admin/catalog/products".to_owned(),
            json!({"name": "Sem permissão"}),
        ),
        (
            Method::POST,
            variants_path.clone(),
            variant_body("EST-G", "G"),
        ),
        (
            Method::PUT,
            format!("/api/v1/admin/catalog/products/{product}/variants/{variant}"),
            variant_body("EST-GG", "GG"),
        ),
        (
            Method::POST,
            format!("/api/v1/admin/catalog/variants/{variant}/archive"),
            json!({}),
        ),
    ];
    for (method, path, body) in writes {
        let response = harness
            .send(manager, method, &path, Some(Uuid::new_v4()), Some(body))
            .await?;
        expect_error(response, StatusCode::FORBIDDEN, "forbidden", &path).await?;
    }

    // Produto e variante do tenant B respondem exatamente como recursos inexistentes: 404 nas
    // leituras individuais; a lista de variantes de um produto desconhecido já responde página
    // vazia pelo contrato vigente, e o produto do outro tenant recebe a mesma resposta.
    let foreign_product = harness
        .create_reference(
            Actor::ForeignOwner,
            "/api/v1/admin/catalog/products",
            json!({"name": "Produto do tenant B"}),
        )
        .await?;
    let foreign_variant = harness
        .create_reference(
            Actor::ForeignOwner,
            &format!("/api/v1/admin/catalog/products/{foreign_product}/variants"),
            variant_body("EXT-M", "M"),
        )
        .await?;
    let missing = Uuid::new_v4();
    for (template, status) in [
        ("/api/v1/admin/catalog/products/{}", StatusCode::NOT_FOUND),
        ("/api/v1/admin/catalog/products/{}/variants", StatusCode::OK),
        (
            "/api/v1/admin/inventory/variants/{}/stock",
            StatusCode::NOT_FOUND,
        ),
    ] {
        let id = if template.contains("inventory") {
            foreign_variant
        } else {
            foreign_product
        };
        let response = harness
            .send(
                manager,
                Method::GET,
                &template.replace("{}", &id.to_string()),
                None,
                None,
            )
            .await?;
        let foreign_body = expect(response, status, template).await?;
        let response = harness
            .send(
                manager,
                Method::GET,
                &template.replace("{}", &missing.to_string()),
                None,
                None,
            )
            .await?;
        let missing_body = expect(response, status, template).await?;
        assert_eq!(foreign_body, missing_body, "{template}");
    }
    assert!(
        !listed.to_string().contains(&foreign_product.to_string()),
        "product list must not include another tenant's product"
    );

    for path in [
        "/api/v1/admin/catalog/products".to_owned(),
        variants_path.clone(),
        stock_path.clone(),
    ] {
        let response = harness
            .send(Actor::ProcurementManager, Method::GET, &path, None, None)
            .await?;
        expect_error(response, StatusCode::FORBIDDEN, "forbidden", &path).await?;
    }
    Ok(())
}
