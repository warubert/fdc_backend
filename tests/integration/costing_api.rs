//! Custo estimado e custo padrão por variante (Ciclo 19, ADR-022): HTTP + PostgreSQL.
//!
//! Pré-requisitos: PostgreSQL do `compose.yaml` e a base dedicada `fdc_backend_test`, com as
//! variáveis de ambiente da aplicação (ver README).
//!
//! ```bash
//! TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
//! DATABASE_URL=$TEST_DATABASE_URL cargo test --locked --test costing_api
//! ```
//!
//! Cada teste cria dois tenants e um usuário por papel, com identificadores exclusivos, monta
//! produto, variantes, preços, materiais valorizados, centros, máquinas, taxas e versões
//! aprovadas da ficha pelas APIs existentes e remove tudo ao final (ver `cleanup_fixture`).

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

const PASSWORD: &str = "costing-test-password-123";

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
                    "costing-{}-{}-{suffix}@example.test",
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

/// Um material da ficha principal: nome, unidade-base, quantidade, perda, custo médio, tipo.
struct MaterialSpec {
    name: &'static str,
    base_unit: &'static str,
    quantity: &'static str,
    loss: &'static str,
    average_cost: &'static str,
    kind: &'static str,
}

/// Ficha principal da variante M (10 itens): o custo médio vem de uma entrada de 100 unidades
/// com custo informado, então o custo médio é exatamente o custo informado.
const MAIN_MATERIALS: [MaterialSpec; 10] = [
    MaterialSpec {
        name: "Malha algodão",
        base_unit: "m",
        quantity: "1.25",
        loss: "5",
        average_cost: "20.0000",
        kind: "direct_material",
    },
    MaterialSpec {
        name: "Ribana",
        base_unit: "m",
        quantity: "0.15",
        loss: "3",
        average_cost: "18.5000",
        kind: "direct_material",
    },
    MaterialSpec {
        name: "Linha",
        base_unit: "m",
        quantity: "35",
        loss: "10",
        average_cost: "0.0125",
        kind: "direct_material",
    },
    MaterialSpec {
        name: "Elástico",
        base_unit: "m",
        quantity: "0.8",
        loss: "2.5",
        average_cost: "1.3700",
        kind: "direct_material",
    },
    MaterialSpec {
        name: "Botão",
        base_unit: "unit",
        quantity: "4",
        loss: "0",
        average_cost: "0.2500",
        kind: "direct_material",
    },
    MaterialSpec {
        name: "Etiqueta",
        base_unit: "unit",
        quantity: "1",
        loss: "1",
        average_cost: "0.3333",
        kind: "direct_material",
    },
    MaterialSpec {
        name: "Entretela",
        base_unit: "m",
        quantity: "0.05",
        loss: "7.5",
        average_cost: "12.9900",
        kind: "direct_material",
    },
    MaterialSpec {
        name: "Tag de papel",
        base_unit: "unit",
        quantity: "1",
        loss: "0",
        average_cost: "0.4500",
        kind: "packaging",
    },
    MaterialSpec {
        name: "Saco plástico",
        base_unit: "unit",
        quantity: "1",
        loss: "2",
        average_cost: "0.1800",
        kind: "packaging",
    },
    MaterialSpec {
        name: "Adesivo",
        base_unit: "unit",
        quantity: "2",
        loss: "0.5",
        average_cost: "0.0275",
        kind: "packaging",
    },
];

/// Cadastros de referência montados pelas APIs existentes de Catalog, Pricing, Materials,
/// Inventory, Resources e Product Engineering (tenant A).
struct World {
    product: Uuid,
    /// Variante M: versão vigente completa (10 itens e 5 operações), preço 79,90.
    variant_m: Uuid,
    /// Variante G: versão vigente com material sem custo, centro sem taxa e máquina sem taxa;
    /// preço 50,00.
    variant_g: Uuid,
    /// Variante P: sem versão vigente e sem preço.
    variant_p: Uuid,
    /// Variante arquivada depois de aprovar uma versão completa.
    variant_archived: Uuid,
    /// Materiais da ficha principal, na ordem de `MAIN_MATERIALS`.
    materials: Vec<Uuid>,
    /// Material sem custo médio (nenhuma entrada com custo).
    uncosted_material: Uuid,
    /// Centros `CORTE` (25/h), `COST` (30/h) e `ACAB` (10/h) com taxa vigente; `BORD` sem taxa.
    corte: Uuid,
    cost: Uuid,
    acab: Uuid,
    bord: Uuid,
    /// `RETA-01` em `COST` com taxa 6/h (4 + 1,5 + 0,5); `OVER-01` em `CORTE` sem taxa.
    reta: Uuid,
    overlock: Uuid,
    /// Versão vigente da variante M.
    version_m: Uuid,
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

    /// Requisição a uma rota de Costing (`/api/v1/admin/costing{path}`).
    async fn costing(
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
            &format!("/api/v1/admin/costing{path}"),
            idempotency_key,
            body,
        )
        .await
    }

    /// Requisição sem sessão a uma rota de Costing.
    async fn anonymous(&self, method: Method, path: &str) -> TestResult<Response> {
        Ok(self
            .client
            .request(method, format!("{}/api/v1/admin/costing{path}", self.url))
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

    /// Entrada de 100 unidades-base com custo informado: o custo médio passa a ser `unit_cost`.
    async fn value_material(
        &self,
        actor: Actor,
        material: Uuid,
        base_unit: &str,
        unit_cost: &str,
    ) -> TestResult<()> {
        self.command(
            actor,
            Method::POST,
            &format!("/api/v1/admin/inventory/materials/{material}/movements"),
            json!({"movement_type": "inbound", "quantity": "100", "unit_code": base_unit,
                   "reason": "opening_stock", "unit_cost": unit_cost}),
        )
        .await?;
        Ok(())
    }

    async fn set_price(&self, actor: Actor, variant: Uuid, amount: &str) -> TestResult<()> {
        self.command(
            actor,
            Method::PUT,
            &format!("/api/v1/admin/catalog/variants/{variant}/price"),
            json!({"amount": amount}),
        )
        .await?;
        Ok(())
    }

    async fn labor_rate(
        &self,
        actor: Actor,
        center: Uuid,
        hourly_rate: &str,
        effective_from: &str,
    ) -> TestResult<Uuid> {
        self.create_reference(
            actor,
            &format!("/api/v1/admin/resources/work-centers/{center}/labor-rates"),
            json!({"hourly_rate": hourly_rate, "effective_from": effective_from}),
        )
        .await
    }

    async fn machine_rate(
        &self,
        actor: Actor,
        machine: Uuid,
        components: [&str; 3],
        effective_from: &str,
    ) -> TestResult<Uuid> {
        self.create_reference(
            actor,
            &format!("/api/v1/admin/resources/machines/{machine}/rates"),
            json!({"depreciation_per_hour": components[0], "energy_per_hour": components[1],
                   "maintenance_per_hour": components[2], "effective_from": effective_from}),
        )
        .await
    }

    /// Cria um rascunho, preenche com `items`/`operations` e aprova; devolve o id da versão.
    async fn approved_version(
        &self,
        actor: Actor,
        variant: Uuid,
        items: Vec<Value>,
        operations: Vec<Value>,
    ) -> TestResult<Uuid> {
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

    /// Inclui uma taxa de overhead e exige `201`.
    async fn overhead_rate(
        &self,
        actor: Actor,
        hourly_rate: &str,
        effective_from: &str,
    ) -> TestResult<Value> {
        let response = self
            .costing(
                actor,
                Method::POST,
                "/overhead-rates",
                Some(Uuid::new_v4()),
                Some(json!({"hourly_rate": hourly_rate, "effective_from": effective_from})),
            )
            .await?;
        expect(response, StatusCode::CREATED, "add overhead rate").await
    }

    /// Data atual em UTC deslocada em `days`, calculada pelo PostgreSQL.
    async fn date_from_today(&self, days: i32) -> TestResult<String> {
        Ok(sqlx::query_scalar(
            "SELECT to_char((now() AT TIME ZONE 'UTC')::date + $1, 'YYYY-MM-DD')",
        )
        .bind(days)
        .fetch_one(&self.database)
        .await?)
    }

    /// Ações de auditoria de uma entidade, em ordem de gravação.
    async fn audit_actions(&self, entity_type: &str, entity_id: Uuid) -> TestResult<Vec<String>> {
        Ok(sqlx::query_scalar(
            "SELECT action FROM audit_events \
             WHERE tenant_id = $1 AND entity_id = $2 AND entity_type = $3 \
             ORDER BY occurred_at, id",
        )
        .bind(self.fixture.tenant_id)
        .bind(entity_id)
        .bind(entity_type)
        .fetch_all(&self.database)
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
        self.set_price(owner, variant_m, "79.90").await?;
        self.set_price(owner, variant_g, "50.00").await?;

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
            self.value_material(owner, material, spec.base_unit, spec.average_cost)
                .await?;
            materials.push(material);
        }
        let uncosted_material = self
            .create_reference(
                owner,
                "/api/v1/admin/materials",
                json!({"name": "Bordado sem custo", "category_id": category, "base_unit": "unit"}),
            )
            .await?;

        let centers = "/api/v1/admin/resources/work-centers";
        let center = |name: &str, code: &str| json!({"name": name, "code": code});
        let corte = self
            .create_reference(owner, centers, center("Corte", "CORTE"))
            .await?;
        let cost = self
            .create_reference(owner, centers, center("Costura", "COST"))
            .await?;
        let acab = self
            .create_reference(owner, centers, center("Acabamento", "ACAB"))
            .await?;
        let bord = self
            .create_reference(owner, centers, center("Bordado", "BORD"))
            .await?;
        self.labor_rate(owner, corte, "25", "2020-01-01").await?;
        self.labor_rate(owner, cost, "30", "2020-01-01").await?;
        self.labor_rate(owner, acab, "10", "2020-01-01").await?;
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
                json!({"name": "Overloque", "code": "OVER-01", "work_center_id": corte}),
            )
            .await?;
        self.machine_rate(owner, reta, ["4", "1.5", "0.5"], "2020-01-01")
            .await?;

        let main_items: Vec<Value> = MAIN_MATERIALS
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
        let main_operations = vec![
            operation(10, "Corte", corte, None, "15", "0.75"),
            operation(20, "Costura", cost, Some(reta), "20", "12"),
            operation(30, "Acabamento", acab, None, "0", "7"),
            operation(40, "Embalagem", acab, None, "0", "2.5"),
            operation(50, "Inspeção", acab, None, "5", "0.75"),
        ];
        let version_m = self
            .approved_version(
                owner,
                variant_m,
                main_items.clone(),
                main_operations.clone(),
            )
            .await?;
        self.approved_version(
            owner,
            variant_g,
            vec![
                item(materials[0], "direct_material", "1", "m", "0"),
                item(uncosted_material, "direct_material", "1", "unit", "0"),
            ],
            vec![
                operation(10, "Bordado", bord, None, "0", "5"),
                operation(20, "Overloque", corte, Some(overlock), "0", "3"),
                operation(30, "Preparação", acab, None, "10", "0"),
            ],
        )
        .await?;
        self.approved_version(owner, variant_archived, main_items, main_operations)
            .await?;
        self.command(
            owner,
            Method::POST,
            &format!("/api/v1/admin/catalog/variants/{variant_archived}/archive"),
            json!({}),
        )
        .await?;
        Ok(World {
            product,
            variant_m,
            variant_g,
            variant_p,
            variant_archived,
            materials,
            uncosted_material,
            corte,
            cost,
            acab,
            bord,
            reta,
            overlock,
            version_m,
        })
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
                panic!("costing fixture setup failed: {error}; cleanup failed: {cleanup_error}")
            });
        panic!("costing fixture must be inserted: {error}");
    }

    let result = serve(database.clone(), fixture, flow).await;
    let (fixture, result) = match result {
        Ok(pair) => pair,
        Err(error) => panic!("costing server could not start: {error}"),
    };
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("costing fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("costing HTTP flow failed: {error}"));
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
         VALUES ($1, 'Costing A', $2), ($3, 'Costing B', $4)",
    )
    .bind(fixture.tenant_id)
    .bind(format!("costing-a-{}", fixture.tenant_id))
    .bind(fixture.foreign_tenant_id)
    .bind(format!("costing-b-{}", fixture.foreign_tenant_id))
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
/// fichas técnicas e custos (migrations 0024 e 0025), então a limpeza só remove as sessões,
/// os tenants e os usuários do teste.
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

/// Confere que um campo da resposta é `null`.
fn assert_null(body: &Value, pointer: &str) -> TestResult<()> {
    if body.pointer(pointer) != Some(&Value::Null) {
        return Err(format!("{pointer}: expected null in {body}").into());
    }
    Ok(())
}

/// Dispara as requisições de Costing ao mesmo tempo (mesmo ator e caminho) e devolve status e
/// corpo de cada uma.
async fn concurrently(
    harness: &Harness,
    actor: Actor,
    method: Method,
    path: &str,
    requests: Vec<(Option<Uuid>, Option<Value>)>,
) -> TestResult<Vec<(StatusCode, Value)>> {
    let token = harness.token(actor).await?;
    let url = format!("{}/api/v1/admin/costing{path}", harness.url);
    let mut tasks = tokio::task::JoinSet::new();
    for (key, body) in requests {
        let client = harness.client.clone();
        let token = token.clone();
        let url = url.clone();
        let method = method.clone();
        tasks.spawn(async move {
            let mut request = client.request(method, url).bearer_auth(token);
            if let Some(key) = key {
                request = request.header("Idempotency-Key", key.to_string());
            }
            if let Some(body) = body {
                request = request.json(&body);
            }
            let response = request.send().await?;
            let status = response.status();
            let text = response.text().await?;
            let body = if text.is_empty() {
                Value::Null
            } else {
                serde_json::from_str(&text).unwrap_or(Value::String(text))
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

// --- US3: taxa de overhead (quickstart §3 item 8) ---

#[tokio::test]
async fn production_manager_maintains_overhead_rates() {
    run_with_server(|harness| Box::pin(overhead_rates_flow(harness))).await;
}

async fn overhead_rates_flow(harness: &Harness) -> TestResult<()> {
    let manager = Actor::ProductionManager;
    let today = harness.date_from_today(0).await?;
    let yesterday = harness.date_from_today(-1).await?;
    let future = harness.date_from_today(10).await?;

    // Sem taxa: a vigente de hoje é null (nunca zero implícito).
    let response = harness
        .costing(
            manager,
            Method::GET,
            "/overhead-rates/effective",
            None,
            None,
        )
        .await?;
    let effective = expect(response, StatusCode::OK, "effective without rate").await?;
    assert_text(&effective, "/date", &today)?;
    assert_null(&effective, "/rate")?;

    // Primeira taxa: qualquer data válida, com Idempotency-Key.
    let key = Uuid::new_v4();
    let body = json!({"hourly_rate": "12", "effective_from": "2020-01-01"});
    let response = harness
        .costing(
            manager,
            Method::POST,
            "/overhead-rates",
            Some(key),
            Some(body.clone()),
        )
        .await?;
    let first = expect(response, StatusCode::CREATED, "first overhead rate").await?;
    let first_id = id_of(&first)?;
    assert_text(&first, "/hourly_rate", "12.000000")?;
    assert_text(&first, "/effective_from", "2020-01-01")?;
    assert_text(&first, "/status", "active")?;
    assert_text(
        &first,
        "/created_by_user_id",
        &harness.fixture.user_id(manager).to_string(),
    )?;
    assert_null(&first, "/cancelled_at")?;
    assert_null(&first, "/cancelled_by_user_id")?;
    if first["created_at"].as_str().is_none() {
        return Err(format!("created_at missing: {first}").into());
    }

    // Repetição com a mesma chave e os mesmos dados: mesma taxa, um só evento.
    let response = harness
        .costing(
            manager,
            Method::POST,
            "/overhead-rates",
            Some(key),
            Some(body),
        )
        .await?;
    let repeated = expect(response, StatusCode::CREATED, "repeated overhead rate").await?;
    assert_eq!(repeated, first);
    assert_eq!(
        harness.audit_actions("overhead_rate", first_id).await?,
        ["costing.overhead_rate.created"]
    );

    // Mesma chave com outros dados.
    let response = harness
        .costing(
            manager,
            Method::POST,
            "/overhead-rates",
            Some(key),
            Some(json!({"hourly_rate": "13", "effective_from": "2020-01-01"})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "idempotency_key_reused",
        "reused key",
    )
    .await?;

    // Sem chave ou com chave inválida.
    let response = harness
        .costing(
            manager,
            Method::POST,
            "/overhead-rates",
            None,
            Some(json!({"hourly_rate": "13", "effective_from": &future})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "missing key",
    )
    .await?;
    let response = harness
        .client
        .post(format!(
            "{}/api/v1/admin/costing/overhead-rates",
            harness.url
        ))
        .bearer_auth(harness.token(manager).await?)
        .header("Idempotency-Key", "not-a-uuid")
        .json(&json!({"hourly_rate": "13", "effective_from": &future}))
        .send()
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "invalid key",
    )
    .await?;

    // Entradas inválidas.
    for (label, body) in [
        (
            "seven decimal places",
            json!({"hourly_rate": "12.1234567", "effective_from": &future}),
        ),
        (
            "negative rate",
            json!({"hourly_rate": "-1", "effective_from": &future}),
        ),
        (
            "rate above the maximum",
            json!({"hourly_rate": "1000000000", "effective_from": &future}),
        ),
        (
            "numeric JSON rate",
            json!({"hourly_rate": 12, "effective_from": &future}),
        ),
        (
            "invalid date",
            json!({"hourly_rate": "12", "effective_from": "2026-02-30"}),
        ),
        (
            "date before 2000",
            json!({"hourly_rate": "12", "effective_from": "1999-12-31"}),
        ),
        ("missing date", json!({"hourly_rate": "12"})),
        (
            "unknown field",
            json!({"hourly_rate": "12", "effective_from": &future, "currency": "USD"}),
        ),
    ] {
        let response = harness
            .costing(
                manager,
                Method::POST,
                "/overhead-rates",
                Some(Uuid::new_v4()),
                Some(body),
            )
            .await?;
        expect_error(
            response,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            label,
        )
        .await?;
    }

    // Regras de vigência.
    let response = harness
        .costing(
            manager,
            Method::POST,
            "/overhead-rates",
            Some(Uuid::new_v4()),
            Some(json!({"hourly_rate": "14", "effective_from": "2020-01-01"})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "rate_not_after_latest",
        "same start",
    )
    .await?;
    let response = harness
        .costing(
            manager,
            Method::POST,
            "/overhead-rates",
            Some(Uuid::new_v4()),
            Some(json!({"hourly_rate": "14", "effective_from": &yesterday})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "rate_before_today",
        "start before today",
    )
    .await?;

    // Taxa futura.
    let future_rate = harness.overhead_rate(manager, "15.5", &future).await?;
    let future_id = id_of(&future_rate)?;
    assert_text(&future_rate, "/hourly_rate", "15.500000")?;

    // Vigente hoje, numa data futura, antes da primeira e com data inválida.
    let response = harness
        .costing(
            manager,
            Method::GET,
            "/overhead-rates/effective",
            None,
            None,
        )
        .await?;
    let effective = expect(response, StatusCode::OK, "effective today").await?;
    assert_text(&effective, "/date", &today)?;
    assert_text(&effective, "/rate/id", &first_id.to_string())?;
    let response = harness
        .costing(
            manager,
            Method::GET,
            &format!("/overhead-rates/effective?date={future}"),
            None,
            None,
        )
        .await?;
    let effective = expect(response, StatusCode::OK, "effective in the future").await?;
    assert_text(&effective, "/rate/id", &future_id.to_string())?;
    let response = harness
        .costing(
            manager,
            Method::GET,
            "/overhead-rates/effective?date=2019-12-31",
            None,
            None,
        )
        .await?;
    let effective = expect(response, StatusCode::OK, "effective before the first").await?;
    assert_null(&effective, "/rate")?;
    let response = harness
        .costing(
            manager,
            Method::GET,
            "/overhead-rates/effective?date=2026-13-01",
            None,
            None,
        )
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "invalid effective date",
    )
    .await?;

    // Cancelamento da futura, repetido, da vigente, de id inexistente e de outro tenant.
    let cancel_path = format!("/overhead-rates/{future_id}/cancel");
    let response = harness
        .costing(manager, Method::POST, &cancel_path, None, None)
        .await?;
    let cancelled = expect(response, StatusCode::OK, "cancel future rate").await?;
    assert_text(&cancelled, "/status", "cancelled")?;
    assert_text(
        &cancelled,
        "/cancelled_by_user_id",
        &harness.fixture.user_id(manager).to_string(),
    )?;
    if cancelled["cancelled_at"].as_str().is_none() {
        return Err(format!("cancelled_at missing: {cancelled}").into());
    }
    let response = harness
        .costing(manager, Method::POST, &cancel_path, None, None)
        .await?;
    let again = expect(response, StatusCode::OK, "cancel again").await?;
    assert_eq!(again, cancelled);
    assert_eq!(
        harness.audit_actions("overhead_rate", future_id).await?,
        [
            "costing.overhead_rate.created",
            "costing.overhead_rate.cancelled"
        ]
    );
    let response = harness
        .costing(
            manager,
            Method::POST,
            &format!("/overhead-rates/{first_id}/cancel"),
            None,
            None,
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "rate_already_effective",
        "cancel effective rate",
    )
    .await?;
    let response = harness
        .costing(
            manager,
            Method::POST,
            &format!("/overhead-rates/{}/cancel", Uuid::new_v4()),
            None,
            None,
        )
        .await?;
    let missing =
        expect_error(response, StatusCode::NOT_FOUND, "not_found", "missing rate").await?;
    let foreign = harness
        .overhead_rate(Actor::ForeignOwner, "9", &future)
        .await?;
    let response = harness
        .costing(
            manager,
            Method::POST,
            &format!("/overhead-rates/{}/cancel", id_of(&foreign)?),
            None,
            None,
        )
        .await?;
    let cross = expect_error(response, StatusCode::NOT_FOUND, "not_found", "foreign rate").await?;
    assert_eq!(cross, missing);

    // Histórico ordenado por início, com canceladas e sem taxas de outro tenant.
    let response = harness
        .costing(manager, Method::GET, "/overhead-rates", None, None)
        .await?;
    let history = expect(response, StatusCode::OK, "history").await?;
    let ids: Vec<&str> = history
        .as_array()
        .ok_or("history must be an array")?
        .iter()
        .filter_map(|rate| rate["id"].as_str())
        .collect();
    assert_eq!(ids, [first_id.to_string(), future_id.to_string()]);
    assert_text(&history, "/1/status", "cancelled")?;
    let response = harness
        .costing(
            manager,
            Method::GET,
            "/overhead-rates?limit=1&offset=1",
            None,
            None,
        )
        .await?;
    let page = expect(response, StatusCode::OK, "history page").await?;
    assert_text(&page, "/0/id", &future_id.to_string())?;
    for query in ["limit=0", "limit=101", "offset=10001", "limit=abc"] {
        let response = harness
            .costing(
                manager,
                Method::GET,
                &format!("/overhead-rates?{query}"),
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
        .await?;
    }

    // Uma taxa cancelada não conta como a mais recente: o mesmo início volta a ser aceito.
    let reused = harness.overhead_rate(manager, "16", &future).await?;
    assert_text(&reused, "/effective_from", &future)?;
    Ok(())
}

#[tokio::test]
async fn concurrent_overhead_rates_with_the_same_start_accept_only_one() {
    run_with_server(|harness| Box::pin(concurrent_overhead_rates_flow(harness))).await;
}

async fn concurrent_overhead_rates_flow(harness: &Harness) -> TestResult<()> {
    let manager = Actor::ProductionManager;
    let start = harness.date_from_today(20).await?;
    let requests = (0..8)
        .map(|index| {
            (
                Some(Uuid::new_v4()),
                Some(json!({"hourly_rate": format!("{}", 10 + index), "effective_from": &start})),
            )
        })
        .collect();
    let results = concurrently(harness, manager, Method::POST, "/overhead-rates", requests).await?;
    let created = results
        .iter()
        .filter(|(status, _)| *status == StatusCode::CREATED)
        .count();
    let conflicts = results
        .iter()
        .filter(|(status, body)| {
            *status == StatusCode::CONFLICT && error_code(body) == "rate_not_after_latest"
        })
        .count();
    assert_eq!(created, 1, "{results:?}");
    assert_eq!(conflicts, 7, "{results:?}");

    // A mesma chave enviada ao mesmo tempo grava uma única taxa.
    let key = Uuid::new_v4();
    let later = harness.date_from_today(30).await?;
    let body = json!({"hourly_rate": "40", "effective_from": &later});
    let requests = (0..6).map(|_| (Some(key), Some(body.clone()))).collect();
    let results = concurrently(harness, manager, Method::POST, "/overhead-rates", requests).await?;
    assert!(
        results
            .iter()
            .all(|(status, _)| *status == StatusCode::CREATED),
        "{results:?}"
    );
    let ids: std::collections::HashSet<&str> = results
        .iter()
        .filter_map(|(_, body)| body["id"].as_str())
        .collect();
    assert_eq!(ids.len(), 1, "{results:?}");
    let stored: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM costing_overhead_rates WHERE tenant_id = $1 AND idempotency_key = $2",
    )
    .bind(harness.fixture.tenant_id)
    .bind(key)
    .fetch_one(&harness.database)
    .await?;
    assert_eq!(stored, 1);
    Ok(())
}

// --- US2: estimativa por variante (quickstart §3 itens 1–3) ---

/// Custo de cada item da variante M, na ordem de `MAIN_MATERIALS`: necessidade bruta e custo.
const MAIN_ITEM_COSTS: [(&str, &str); 10] = [
    ("1.3125", "26.250000"),
    ("0.1545", "2.858250"),
    ("38.5", "0.481250"),
    ("0.82", "1.123400"),
    ("4", "1.000000"),
    ("1.01", "0.336633"),
    ("0.05375", "0.698212"),
    ("1", "0.450000"),
    ("1.02", "0.183600"),
    ("2.01", "0.055275"),
];

async fn variant_cost(harness: &Harness, actor: Actor, variant: Uuid) -> TestResult<Value> {
    let response = harness
        .costing(
            actor,
            Method::GET,
            &format!("/variants/{variant}/cost"),
            None,
            None,
        )
        .await?;
    expect(response, StatusCode::OK, "variant cost").await
}

fn pendency_kinds(estimate: &Value) -> Vec<(String, String)> {
    estimate["pendencies"]
        .as_array()
        .map(|pendencies| {
            pendencies
                .iter()
                .map(|pendency| {
                    let kind = pendency["kind"].as_str().unwrap_or_default().to_owned();
                    let reference = ["material_id", "work_center_id", "machine_id"]
                        .iter()
                        .find_map(|field| pendency[field].as_str())
                        .unwrap_or_default()
                        .to_owned();
                    (kind, reference)
                })
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn production_manager_reads_an_auditable_complete_estimate() {
    run_with_server(|harness| Box::pin(complete_estimate_flow(harness))).await;
}

async fn complete_estimate_flow(harness: &Harness) -> TestResult<()> {
    let manager = Actor::ProductionManager;
    let world = harness.world().await?;
    let today = harness.date_from_today(0).await?;

    // Sem taxa de overhead: só o overhead fica pendente.
    let cost = variant_cost(harness, manager, world.variant_m).await?;
    assert_text(&cost, "/estimate/status", "incomplete")?;
    assert_eq!(
        pendency_kinds(&cost["estimate"]),
        [("overhead_rate_missing".to_owned(), String::new())]
    );
    assert_null(&cost, "/estimate/overhead/rate")?;
    assert_null(&cost, "/estimate/overhead/cost")?;
    assert_null(&cost, "/estimate/totals/overhead")?;
    assert_null(&cost, "/estimate/totals/total")?;
    assert_text(&cost, "/estimate/totals/labor", "8.020834")?;
    assert_null(&cost, "/estimated_margin/amount")?;

    let overhead = harness.overhead_rate(manager, "12", "2020-01-01").await?;
    let cost = variant_cost(harness, manager, world.variant_m).await?;
    assert_text(&cost, "/variant_id", &world.variant_m.to_string())?;
    assert_text(&cost, "/product_id", &world.product.to_string())?;
    assert_text(&cost, "/variant_status", "active")?;
    let estimate = &cost["estimate"];
    assert_text(estimate, "/status", "complete")?;
    assert_text(estimate, "/reference_date", &today)?;
    assert_text(
        estimate,
        "/specification_version_id",
        &world.version_m.to_string(),
    )?;
    assert_eq!(estimate["specification_version_number"], json!(1));
    assert_eq!(estimate["pendencies"], json!([]));

    let items = estimate["items"].as_array().ok_or("items must be a list")?;
    assert_eq!(items.len(), 10);
    for (index, ((spec, material), (gross, line_cost))) in MAIN_MATERIALS
        .iter()
        .zip(&world.materials)
        .zip(MAIN_ITEM_COSTS)
        .enumerate()
    {
        let line = &items[index];
        assert_eq!(line["position"], json!(index + 1));
        assert_text(line, "/material_id", &material.to_string())?;
        assert_text(line, "/kind", spec.kind)?;
        assert_text(line, "/base_quantity", spec.quantity)?;
        assert_text(line, "/base_unit", spec.base_unit)?;
        assert_text(line, "/planned_loss_percent", spec.loss)?;
        assert_text(line, "/gross_quantity", gross)?;
        let average = format!("{}00", spec.average_cost);
        assert_text(line, "/average_unit_cost", &average)?;
        assert_text(line, "/cost", line_cost)?;
    }

    let operations = estimate["operations"]
        .as_array()
        .ok_or("operations must be a list")?;
    let expected = [
        (
            10,
            world.corte,
            "15.000000",
            "0.750000",
            "25.000000",
            "0.312500",
        ),
        (
            20,
            world.cost,
            "20.000000",
            "12.000000",
            "30.000000",
            "6.000000",
        ),
        (
            30,
            world.acab,
            "0.000000",
            "7.000000",
            "10.000000",
            "1.166667",
        ),
        (
            40,
            world.acab,
            "0.000000",
            "2.500000",
            "10.000000",
            "0.416667",
        ),
        (
            50,
            world.acab,
            "5.000000",
            "0.750000",
            "10.000000",
            "0.125000",
        ),
    ];
    assert_eq!(operations.len(), expected.len());
    for (line, (sequence, center, setup, per_unit, rate, labor_cost)) in
        operations.iter().zip(expected)
    {
        assert_eq!(line["sequence"], json!(sequence));
        assert_text(line, "/work_center_id", &center.to_string())?;
        assert_text(line, "/setup_minutes", setup)?;
        assert_text(line, "/per_unit_minutes", per_unit)?;
        assert_text(line, "/labor_rate/hourly_rate", rate)?;
        assert_text(line, "/labor_rate/effective_from", "2020-01-01")?;
        if line["labor_rate"]["rate_id"].as_str().is_none() {
            return Err(format!("labor rate id missing: {line}").into());
        }
        assert_text(line, "/labor_cost", labor_cost)?;
    }
    assert_text(&operations[0], "/name", "Corte")?;
    assert_null(&operations[0], "/machine_id")?;
    assert_null(&operations[0], "/machine_rate")?;
    assert_null(&operations[0], "/machine_cost")?;
    let sewing = &operations[1];
    assert_text(sewing, "/machine_id", &world.reta.to_string())?;
    assert_text(sewing, "/machine_rate/hourly_rate", "6.000000")?;
    assert_text(sewing, "/machine_rate/depreciation_per_hour", "4.000000")?;
    assert_text(sewing, "/machine_rate/energy_per_hour", "1.500000")?;
    assert_text(sewing, "/machine_rate/maintenance_per_hour", "0.500000")?;
    assert_text(sewing, "/machine_rate/effective_from", "2020-01-01")?;
    assert_text(sewing, "/machine_cost", "1.200000")?;

    assert_text(estimate, "/overhead/direct_labor_minutes", "23.000000")?;
    assert_text(estimate, "/overhead/direct_labor_hours", "0.383333")?;
    assert_text(estimate, "/overhead/rate/hourly_rate", "12.000000")?;
    assert_text(
        estimate,
        "/overhead/rate/rate_id",
        overhead["id"].as_str().unwrap_or_default(),
    )?;
    assert_text(estimate, "/overhead/rate/effective_from", "2020-01-01")?;
    assert_text(estimate, "/overhead/cost", "4.600000")?;
    for (component, value) in [
        ("direct_material", "32.747745"),
        ("packaging", "0.688875"),
        ("labor", "8.020834"),
        ("machine", "1.200000"),
        ("overhead", "4.600000"),
        ("total", "47.257454"),
    ] {
        assert_text(estimate, &format!("/totals/{component}"), value)?;
    }
    assert_text(&cost, "/price/amount", "79.90")?;
    assert_text(&cost, "/price/currency", "BRL")?;
    assert_text(&cost, "/estimated_margin/amount", "32.64")?;
    assert_text(&cost, "/estimated_margin/percent", "40.85")?;
    assert_null(&cost, "/current_standard_cost")?;
    assert_null(&cost, "/standard_margin/amount")?;
    assert_null(&cost, "/standard_margin/percent")?;

    // Nova entrada da malha a 30/m: custo médio 25 e a estimativa seguinte muda, sem gravar.
    harness
        .value_material(Actor::Owner, world.materials[0], "m", "30.0000")
        .await?;
    let cost = variant_cost(harness, manager, world.variant_m).await?;
    assert_text(&cost, "/estimate/items/0/average_unit_cost", "25.000000")?;
    assert_text(&cost, "/estimate/items/0/cost", "32.812500")?;
    assert_text(&cost, "/estimate/totals/total", "53.819954")?;
    let stored: i64 =
        sqlx::query_scalar("SELECT count(*) FROM costing_standard_costs WHERE tenant_id = $1")
            .bind(harness.fixture.tenant_id)
            .fetch_one(&harness.database)
            .await?;
    assert_eq!(stored, 0);

    // Auditor lê; variante inexistente e de outro tenant respondem 404 idêntico.
    variant_cost(harness, Actor::Auditor, world.variant_m).await?;
    let response = harness
        .costing(
            manager,
            Method::GET,
            &format!("/variants/{}/cost", Uuid::new_v4()),
            None,
            None,
        )
        .await?;
    let missing = expect_error(response, StatusCode::NOT_FOUND, "not_found", "missing").await?;
    let response = harness
        .costing(
            Actor::ForeignOwner,
            Method::GET,
            &format!("/variants/{}/cost", world.variant_m),
            None,
            None,
        )
        .await?;
    let foreign = expect_error(response, StatusCode::NOT_FOUND, "not_found", "foreign").await?;
    assert_eq!(foreign, missing);
    Ok(())
}

#[tokio::test]
async fn incomplete_unspecified_and_archived_variants_are_reported() {
    run_with_server(|harness| Box::pin(incomplete_estimate_flow(harness))).await;
}

async fn incomplete_estimate_flow(harness: &Harness) -> TestResult<()> {
    let manager = Actor::ProductionManager;
    let world = harness.world().await?;
    harness.overhead_rate(manager, "12", "2020-01-01").await?;

    // Variante G: material sem custo, centro sem taxa e máquina sem taxa.
    let cost = variant_cost(harness, manager, world.variant_g).await?;
    let estimate = &cost["estimate"];
    assert_text(estimate, "/status", "incomplete")?;
    assert_eq!(
        pendency_kinds(estimate),
        [
            (
                "material_without_cost".to_owned(),
                world.uncosted_material.to_string()
            ),
            ("labor_rate_missing".to_owned(), world.bord.to_string()),
            (
                "machine_rate_missing".to_owned(),
                world.overlock.to_string()
            ),
        ]
    );
    assert_text(estimate, "/items/0/cost", "20.000000")?;
    assert_null(estimate, "/items/1/average_unit_cost")?;
    assert_null(estimate, "/items/1/cost")?;
    assert_text(estimate, "/items/1/gross_quantity", "1")?;
    assert_null(estimate, "/operations/0/labor_rate")?;
    assert_null(estimate, "/operations/0/labor_cost")?;
    assert_text(estimate, "/operations/1/labor_cost", "1.250000")?;
    assert_text(
        estimate,
        "/operations/1/machine_id",
        &world.overlock.to_string(),
    )?;
    assert_null(estimate, "/operations/1/machine_rate")?;
    assert_null(estimate, "/operations/1/machine_cost")?;
    // Só preparação: custo zero sem pendência.
    assert_text(estimate, "/operations/2/setup_minutes", "10.000000")?;
    assert_text(estimate, "/operations/2/labor_cost", "0.000000")?;
    assert_text(estimate, "/overhead/direct_labor_minutes", "8.000000")?;
    assert_text(estimate, "/overhead/cost", "1.600000")?;
    assert_null(estimate, "/totals/direct_material")?;
    assert_text(estimate, "/totals/packaging", "0.000000")?;
    assert_null(estimate, "/totals/labor")?;
    assert_null(estimate, "/totals/machine")?;
    assert_text(estimate, "/totals/overhead", "1.600000")?;
    assert_null(estimate, "/totals/total")?;
    assert_text(&cost, "/price/amount", "50.00")?;
    assert_null(&cost, "/estimated_margin/amount")?;
    assert_null(&cost, "/estimated_margin/percent")?;

    // Variante P: sem versão vigente e sem preço.
    let cost = variant_cost(harness, manager, world.variant_p).await?;
    let estimate = &cost["estimate"];
    assert_text(estimate, "/status", "no_current_specification")?;
    for field in [
        "/specification_version_id",
        "/specification_version_number",
        "/items",
        "/operations",
        "/overhead",
        "/totals",
    ] {
        assert_null(estimate, field)?;
    }
    assert_eq!(estimate["pendencies"], json!([]));
    assert_null(&cost, "/price")?;
    assert_null(&cost, "/estimated_margin/amount")?;
    assert_null(&cost, "/standard_margin/percent")?;

    // Variante arquivada: a consulta continua respondendo.
    let cost = variant_cost(harness, manager, world.variant_archived).await?;
    assert_text(&cost, "/variant_status", "archived")?;
    assert_text(&cost, "/estimate/status", "complete")?;
    assert_text(&cost, "/estimate/totals/total", "47.257454")?;
    Ok(())
}

// --- US4: custo padrão (quickstart §3 itens 2–7) ---

/// Itens e operações da ficha principal, para criar outra variante completa.
fn main_content(world: &World) -> (Vec<Value>, Vec<Value>) {
    let items = MAIN_MATERIALS
        .iter()
        .zip(&world.materials)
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
        operation(10, "Corte", world.corte, None, "15", "0.75"),
        operation(20, "Costura", world.cost, Some(world.reta), "20", "12"),
        operation(30, "Acabamento", world.acab, None, "0", "7"),
        operation(40, "Embalagem", world.acab, None, "0", "2.5"),
        operation(50, "Inspeção", world.acab, None, "5", "0.75"),
    ];
    (items, operations)
}

/// Nova variante do produto com a ficha principal aprovada e sem preço.
async fn extra_complete_variant(harness: &Harness, world: &World, size: &str) -> TestResult<Uuid> {
    let variant = harness
        .create_reference(
            Actor::Owner,
            &format!("/api/v1/admin/catalog/products/{}/variants", world.product),
            variant_body("CAM-X", size),
        )
        .await?;
    let (items, operations) = main_content(world);
    harness
        .approved_version(Actor::Owner, variant, items, operations)
        .await?;
    Ok(variant)
}

async fn fix_standard(
    harness: &Harness,
    actor: Actor,
    variant: Uuid,
    key: Option<Uuid>,
) -> TestResult<Response> {
    harness
        .costing(
            actor,
            Method::POST,
            &format!("/variants/{variant}/standard-costs"),
            key,
            None,
        )
        .await
}

async fn get_standard(harness: &Harness, actor: Actor, id: &str) -> TestResult<Value> {
    let response = harness
        .costing(
            actor,
            Method::GET,
            &format!("/standard-costs/{id}"),
            None,
            None,
        )
        .await?;
    expect(response, StatusCode::OK, "get standard cost").await
}

async fn costing_rows(harness: &Harness, table: &str, variant: Uuid) -> TestResult<i64> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM {table} WHERE tenant_id = $1 AND variant_id = $2"
    )))
    .bind(harness.fixture.tenant_id)
    .bind(variant)
    .fetch_one(&harness.database)
    .await?)
}

#[tokio::test]
async fn production_manager_fixes_immutable_standard_costs_with_history() {
    run_with_server(|harness| Box::pin(standard_cost_flow(harness))).await;
}

async fn standard_cost_flow(harness: &Harness) -> TestResult<()> {
    let manager = Actor::ProductionManager;
    let world = harness.world().await?;
    let today = harness.date_from_today(0).await?;
    harness.overhead_rate(manager, "12", "2020-01-01").await?;

    // Fixação: snapshot completo, vigente.
    let key = Uuid::new_v4();
    let response = fix_standard(harness, manager, world.variant_m, Some(key)).await?;
    let first = expect(response, StatusCode::CREATED, "fix standard cost").await?;
    let first_id = first["id"]
        .as_str()
        .ok_or("standard cost id missing")?
        .to_owned();
    assert_text(&first, "/variant_id", &world.variant_m.to_string())?;
    assert_text(
        &first,
        "/specification_version_id",
        &world.version_m.to_string(),
    )?;
    assert_eq!(first["specification_version_number"], json!(1));
    assert_eq!(first["specification_version_is_current"], json!(true));
    assert_eq!(first["is_current"], json!(true));
    assert_text(&first, "/reference_date", &today)?;
    assert_text(&first, "/total_cost", "47.257454")?;
    assert_text(
        &first,
        "/created_by_user_id",
        &harness.fixture.user_id(manager).to_string(),
    )?;
    if first["created_at"].as_str().is_none() {
        return Err(format!("created_at missing: {first}").into());
    }
    assert_text(&first, "/items/0/average_unit_cost", "20.000000")?;
    assert_text(&first, "/items/0/gross_quantity", "1.3125")?;
    assert_text(&first, "/items/6/cost", "0.698212")?;
    assert_text(&first, "/items/9/kind", "packaging")?;
    assert_text(
        &first,
        "/operations/1/machine_rate/energy_per_hour",
        "1.500000",
    )?;
    assert_text(&first, "/operations/1/labor_rate/hourly_rate", "30.000000")?;
    assert_text(&first, "/operations/0/setup_minutes", "15.000000")?;
    assert_null(&first, "/operations/0/machine_cost")?;
    assert_text(&first, "/overhead/rate/hourly_rate", "12.000000")?;
    assert_text(&first, "/overhead/direct_labor_minutes", "23.000000")?;
    assert_text(&first, "/overhead/cost", "4.600000")?;
    for (component, value) in [
        ("direct_material", "32.747745"),
        ("packaging", "0.688875"),
        ("labor", "8.020834"),
        ("machine", "1.200000"),
        ("overhead", "4.600000"),
        ("total", "47.257454"),
    ] {
        assert_text(&first, &format!("/totals/{component}"), value)?;
    }

    // O custo da variante traz o padrão vigente e a margem padrão contra o preço vigente.
    let cost = variant_cost(harness, manager, world.variant_m).await?;
    assert_text(&cost, "/current_standard_cost/id", &first_id)?;
    assert_text(&cost, "/current_standard_cost/total_cost", "47.257454")?;
    assert_text(&cost, "/standard_margin/amount", "32.64")?;
    assert_text(&cost, "/standard_margin/percent", "40.85")?;

    // Repetição com a mesma chave: mesmo snapshot e um único evento.
    let response = fix_standard(harness, manager, world.variant_m, Some(key)).await?;
    let repeated = expect(response, StatusCode::CREATED, "repeated fix").await?;
    assert_eq!(repeated, first);
    let first_uuid = Uuid::parse_str(&first_id)?;
    assert_eq!(
        harness.audit_actions("standard_cost", first_uuid).await?,
        ["costing.standard_cost.fixed"]
    );
    // A mesma chave em outra variante.
    let response = fix_standard(harness, manager, world.variant_g, Some(key)).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "idempotency_key_reused",
        "key on another variant",
    )
    .await?;

    // Mudam custo médio, taxas de mão de obra e de máquina, taxa de overhead, preço e versão
    // vigente: o snapshot não muda (SC-003).
    harness
        .value_material(Actor::Owner, world.materials[0], "m", "30.0000")
        .await?;
    harness
        .labor_rate(Actor::Owner, world.cost, "45", &today)
        .await?;
    harness
        .machine_rate(Actor::Owner, world.reta, ["8", "2", "1"], &today)
        .await?;
    harness
        .set_price(Actor::Owner, world.variant_m, "99.90")
        .await?;
    harness.overhead_rate(manager, "15", &today).await?;
    let (mut items, operations) = main_content(&world);
    items.pop();
    let version_2 = harness
        .approved_version(Actor::Owner, world.variant_m, items, operations)
        .await?;
    let mut expected = first.clone();
    expected["specification_version_is_current"] = json!(false);
    assert_eq!(get_standard(harness, manager, &first_id).await?, expected);

    // Segunda fixação: vira a vigente; a primeira continua no histórico.
    let response = fix_standard(harness, manager, world.variant_m, Some(Uuid::new_v4())).await?;
    let second = expect(response, StatusCode::CREATED, "second fix").await?;
    let second_id = second["id"].as_str().ok_or("second id missing")?.to_owned();
    assert_text(&second, "/specification_version_id", &version_2.to_string())?;
    assert_eq!(second["specification_version_number"], json!(2));
    assert_text(&second, "/overhead/rate/hourly_rate", "15.000000")?;
    assert_text(&second, "/items/0/average_unit_cost", "25.000000")?;
    assert_text(&second, "/operations/1/labor_rate/hourly_rate", "45.000000")?;
    assert_text(
        &second,
        "/operations/1/machine_rate/hourly_rate",
        "11.000000",
    )?;
    assert_eq!(second["items"].as_array().map(Vec::len), Some(9));
    let first_now = get_standard(harness, Actor::Auditor, &first_id).await?;
    assert_eq!(first_now["is_current"], json!(false));
    let response = harness
        .costing(
            manager,
            Method::GET,
            &format!("/variants/{}/standard-costs", world.variant_m),
            None,
            None,
        )
        .await?;
    let history = expect(response, StatusCode::OK, "history").await?;
    let summaries = history.as_array().ok_or("history must be a list")?;
    assert_eq!(summaries.len(), 2);
    assert_text(&history, "/0/id", &second_id)?;
    assert_eq!(history[0]["is_current"], json!(true));
    assert_eq!(history[0]["specification_version_is_current"], json!(true));
    assert_text(&history, "/1/id", &first_id)?;
    assert_eq!(history[1]["is_current"], json!(false));
    assert_eq!(history[1]["specification_version_is_current"], json!(false));
    assert_text(&history, "/1/total_cost", "47.257454")?;
    if history[0].get("items").is_some() {
        return Err(format!("history must list summaries only: {history}").into());
    }
    let response = harness
        .costing(
            manager,
            Method::GET,
            &format!(
                "/variants/{}/standard-costs?limit=1&offset=1",
                world.variant_m
            ),
            None,
            None,
        )
        .await?;
    let page = expect(response, StatusCode::OK, "history page").await?;
    assert_text(&page, "/0/id", &first_id)?;
    let response = harness
        .costing(
            manager,
            Method::GET,
            &format!("/variants/{}/standard-costs?limit=0", world.variant_m),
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

    // Recusas: nada é gravado.
    for (variant, code) in [
        (world.variant_g, "incomplete_estimate"),
        (world.variant_p, "no_current_specification"),
        (world.variant_archived, "archived_variant"),
    ] {
        let response = fix_standard(harness, manager, variant, Some(Uuid::new_v4())).await?;
        expect_error(response, StatusCode::CONFLICT, code, code).await?;
        assert_eq!(
            costing_rows(harness, "costing_standard_costs", variant).await?,
            0
        );
        assert_eq!(
            costing_rows(harness, "costing_variant_cost_headers", variant).await?,
            0
        );
    }
    let response = fix_standard(harness, manager, world.variant_m, None).await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "no key",
    )
    .await?;
    let response = fix_standard(harness, manager, Uuid::new_v4(), Some(Uuid::new_v4())).await?;
    let missing = expect_error(response, StatusCode::NOT_FOUND, "not_found", "missing").await?;
    let response = fix_standard(
        harness,
        Actor::ForeignOwner,
        world.variant_m,
        Some(Uuid::new_v4()),
    )
    .await?;
    let foreign = expect_error(response, StatusCode::NOT_FOUND, "not_found", "foreign").await?;
    assert_eq!(foreign, missing);
    let response = harness
        .costing(
            Actor::ForeignOwner,
            Method::GET,
            &format!("/standard-costs/{first_id}"),
            None,
            None,
        )
        .await?;
    let foreign = expect_error(response, StatusCode::NOT_FOUND, "not_found", "foreign get").await?;
    let response = harness
        .costing(
            manager,
            Method::GET,
            &format!("/standard-costs/{}", Uuid::new_v4()),
            None,
            None,
        )
        .await?;
    let missing = expect_error(response, StatusCode::NOT_FOUND, "not_found", "missing get").await?;
    assert_eq!(foreign, missing);

    // Padrão sem preço: margem padrão nula.
    let unpriced = extra_complete_variant(harness, &world, "XG").await?;
    let response = fix_standard(harness, manager, unpriced, Some(Uuid::new_v4())).await?;
    expect(response, StatusCode::CREATED, "fix unpriced").await?;
    let cost = variant_cost(harness, manager, unpriced).await?;
    if cost["current_standard_cost"]["id"].as_str().is_none() {
        return Err(format!("unpriced variant must have a standard: {cost}").into());
    }
    assert_null(&cost, "/price")?;
    assert_null(&cost, "/standard_margin/amount")?;
    assert_null(&cost, "/standard_margin/percent")?;
    Ok(())
}

#[tokio::test]
async fn concurrent_fixations_keep_exactly_one_current_standard() {
    run_with_server(|harness| Box::pin(concurrent_fixations_flow(harness))).await;
}

async fn concurrent_fixations_flow(harness: &Harness) -> TestResult<()> {
    let manager = Actor::ProductionManager;
    let world = harness.world().await?;
    harness.overhead_rate(manager, "12", "2020-01-01").await?;
    let path = format!("/variants/{}/standard-costs", world.variant_m);

    // Chaves diferentes ao mesmo tempo: todas 201, exatamente uma vigente.
    let requests = (0..8).map(|_| (Some(Uuid::new_v4()), None)).collect();
    let results = concurrently(harness, manager, Method::POST, &path, requests).await?;
    assert!(
        results
            .iter()
            .all(|(status, _)| *status == StatusCode::CREATED),
        "{results:?}"
    );
    let ids: std::collections::HashSet<String> = results
        .iter()
        .filter_map(|(_, body)| body["id"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(ids.len(), 8);
    let cost = variant_cost(harness, manager, world.variant_m).await?;
    let current = cost["current_standard_cost"]["id"]
        .as_str()
        .ok_or("current standard missing")?;
    assert!(ids.contains(current));
    let response = harness
        .costing(
            manager,
            Method::GET,
            &format!("{path}?limit=100"),
            None,
            None,
        )
        .await?;
    let history = expect(response, StatusCode::OK, "history").await?;
    let summaries = history.as_array().ok_or("history must be a list")?;
    assert_eq!(summaries.len(), 8);
    assert_eq!(
        summaries
            .iter()
            .filter(|summary| summary["is_current"] == json!(true))
            .count(),
        1
    );
    assert_eq!(summaries[0]["id"].as_str(), Some(current));

    // A mesma chave ao mesmo tempo: um único snapshot.
    let key = Uuid::new_v4();
    let requests = (0..6).map(|_| (Some(key), None)).collect();
    let results = concurrently(harness, manager, Method::POST, &path, requests).await?;
    assert!(
        results
            .iter()
            .all(|(status, _)| *status == StatusCode::CREATED),
        "{results:?}"
    );
    let same: std::collections::HashSet<&str> = results
        .iter()
        .filter_map(|(_, body)| body["id"].as_str())
        .collect();
    assert_eq!(same.len(), 1);
    assert_eq!(
        costing_rows(harness, "costing_standard_costs", world.variant_m).await?,
        9
    );

    // A mesma chave em duas variantes ao mesmo tempo: uma variante fica com o snapshot e a
    // outra recebe 409, nunca 500.
    let other = extra_complete_variant(harness, &world, "XG").await?;
    let key = Uuid::new_v4();
    let token = harness.token(manager).await?;
    let mut tasks = tokio::task::JoinSet::new();
    for variant in [
        world.variant_m,
        other,
        world.variant_m,
        other,
        world.variant_m,
        other,
    ] {
        let client = harness.client.clone();
        let token = token.clone();
        let url = format!(
            "{}/api/v1/admin/costing/variants/{variant}/standard-costs",
            harness.url
        );
        tasks.spawn(async move {
            let response = client
                .post(url)
                .bearer_auth(token)
                .header("Idempotency-Key", key.to_string())
                .send()
                .await?;
            let status = response.status();
            let body: Value = response.json().await.unwrap_or(Value::Null);
            Ok::<_, Box<dyn Error + Send + Sync>>((variant, status, body))
        });
    }
    let mut outcomes = Vec::new();
    while let Some(result) = tasks.join_next().await {
        outcomes.push(result??);
    }
    let winners: std::collections::HashSet<Uuid> = outcomes
        .iter()
        .filter(|(_, status, _)| *status == StatusCode::CREATED)
        .map(|(variant, _, _)| *variant)
        .collect();
    assert_eq!(winners.len(), 1, "{outcomes:?}");
    assert!(
        outcomes
            .iter()
            .all(|(variant, status, body)| if winners.contains(variant) {
                *status == StatusCode::CREATED
            } else {
                *status == StatusCode::CONFLICT && error_code(body) == "idempotency_key_reused"
            }),
        "{outcomes:?}"
    );
    Ok(())
}

// --- US5: resumo por produto (quickstart §3 item 9) ---

async fn product_summary(harness: &Harness, actor: Actor, product: Uuid) -> TestResult<Value> {
    let response = harness
        .costing(
            actor,
            Method::GET,
            &format!("/products/{product}/cost-summary"),
            None,
            None,
        )
        .await?;
    expect(response, StatusCode::OK, "product cost summary").await
}

#[tokio::test]
async fn product_summary_shows_costs_margins_and_counters() {
    run_with_server(|harness| Box::pin(product_summary_flow(harness))).await;
}

async fn product_summary_flow(harness: &Harness) -> TestResult<()> {
    let manager = Actor::ProductionManager;
    let world = harness.world().await?;
    let today = harness.date_from_today(0).await?;
    harness.overhead_rate(manager, "12", "2020-01-01").await?;
    let response = fix_standard(harness, manager, world.variant_m, Some(Uuid::new_v4())).await?;
    expect(response, StatusCode::CREATED, "fix M").await?;

    // Variante com custo exato 39,95 (1,9975 m a 20/m; só preparação) e preço 79,90.
    let exact = harness
        .create_reference(
            Actor::Owner,
            &format!("/api/v1/admin/catalog/products/{}/variants", world.product),
            variant_body("CAM-E", "E"),
        )
        .await?;
    harness
        .approved_version(
            Actor::Owner,
            exact,
            vec![item(
                world.materials[0],
                "direct_material",
                "1.9975",
                "m",
                "0",
            )],
            vec![operation(10, "Preparação", world.acab, None, "1", "0")],
        )
        .await?;
    harness.set_price(Actor::Owner, exact, "79.90").await?;
    // Variante completa com preço abaixo do custo: margem negativa (SC-006).
    let negative = extra_complete_variant(harness, &world, "N").await?;
    harness.set_price(Actor::Owner, negative, "40.00").await?;

    let summary = product_summary(harness, manager, world.product).await?;
    assert_text(&summary, "/product_id", &world.product.to_string())?;
    assert_text(&summary, "/reference_date", &today)?;
    assert_eq!(summary["truncated"], json!(false));
    let rows = summary["variants"]
        .as_array()
        .ok_or("variants must be a list")?;
    let ids: Vec<&str> = rows
        .iter()
        .filter_map(|row| row["variant_id"].as_str())
        .collect();
    let expected_ids = [
        world.variant_m,
        world.variant_g,
        world.variant_p,
        world.variant_archived,
        exact,
        negative,
    ]
    .map(|id| id.to_string());
    assert_eq!(ids, expected_ids);

    let m = &rows[0];
    if !m["sku"].as_str().unwrap_or_default().starts_with("CAM-M-") {
        return Err(format!("sku missing: {m}").into());
    }
    assert_text(m, "/variant_status", "active")?;
    assert_text(m, "/estimate_status", "complete")?;
    assert_text(m, "/estimated_cost", "47.257454")?;
    assert_text(m, "/standard_cost", "47.257454")?;
    assert_text(m, "/price/amount", "79.90")?;
    assert_text(m, "/estimated_margin/amount", "32.64")?;
    assert_text(m, "/estimated_margin/percent", "40.85")?;
    assert_text(m, "/standard_margin/percent", "40.85")?;

    let g = &rows[1];
    assert_text(g, "/estimate_status", "incomplete")?;
    assert_null(g, "/estimated_cost")?;
    assert_null(g, "/standard_cost")?;
    assert_text(g, "/price/amount", "50.00")?;
    assert_null(g, "/estimated_margin/amount")?;
    assert_null(g, "/standard_margin/amount")?;

    let p = &rows[2];
    assert_text(p, "/estimate_status", "no_current_specification")?;
    assert_null(p, "/estimated_cost")?;
    assert_null(p, "/price")?;
    assert_null(p, "/estimated_margin/percent")?;

    let archived = &rows[3];
    assert_text(archived, "/variant_status", "archived")?;
    assert_text(archived, "/estimated_cost", "47.257454")?;
    assert_null(archived, "/price")?;
    assert_null(archived, "/estimated_margin/amount")?;

    let exact_row = &rows[4];
    assert_text(exact_row, "/estimated_cost", "39.950000")?;
    assert_text(exact_row, "/estimated_margin/amount", "39.95")?;
    assert_text(exact_row, "/estimated_margin/percent", "50.00")?;
    assert_null(exact_row, "/standard_margin/amount")?;

    let negative_row = &rows[5];
    assert_text(negative_row, "/estimated_margin/amount", "-7.26")?;
    assert_text(negative_row, "/estimated_margin/percent", "-18.14")?;

    assert_text(&summary, "/min_estimated_cost", "39.950000")?;
    assert_text(&summary, "/max_estimated_cost", "47.257454")?;
    assert_text(&summary, "/min_standard_cost", "47.257454")?;
    assert_text(&summary, "/max_standard_cost", "47.257454")?;
    assert_eq!(summary["incomplete_count"], json!(1));
    assert_eq!(summary["without_specification_count"], json!(1));
    assert_eq!(summary["without_standard_count"], json!(5));

    // Auditor lê; produto inexistente e de outro tenant respondem 404 idêntico.
    product_summary(harness, Actor::Auditor, world.product).await?;
    let response = harness
        .costing(
            manager,
            Method::GET,
            &format!("/products/{}/cost-summary", Uuid::new_v4()),
            None,
            None,
        )
        .await?;
    let missing = expect_error(response, StatusCode::NOT_FOUND, "not_found", "missing").await?;
    let response = harness
        .costing(
            Actor::ForeignOwner,
            Method::GET,
            &format!("/products/{}/cost-summary", world.product),
            None,
            None,
        )
        .await?;
    let foreign = expect_error(response, StatusCode::NOT_FOUND, "not_found", "foreign").await?;
    assert_eq!(foreign, missing);

    // Produto sem variantes: agregados vazios.
    let empty = harness
        .create_reference(
            Actor::Owner,
            "/api/v1/admin/catalog/products",
            json!({"name": "Produto sem variantes"}),
        )
        .await?;
    let summary = product_summary(harness, manager, empty).await?;
    assert_eq!(summary["variants"], json!([]));
    assert_null(&summary, "/min_estimated_cost")?;
    assert_null(&summary, "/max_standard_cost")?;
    assert_eq!(summary["without_standard_count"], json!(0));
    assert_eq!(summary["truncated"], json!(false));
    Ok(())
}

#[tokio::test]
async fn product_summary_covers_at_most_one_hundred_variants() {
    run_with_server(|harness| Box::pin(truncated_summary_flow(harness))).await;
}

async fn truncated_summary_flow(harness: &Harness) -> TestResult<()> {
    let product = harness
        .create_reference(
            Actor::Owner,
            "/api/v1/admin/catalog/products",
            json!({"name": "Camiseta grade grande"}),
        )
        .await?;
    let path = format!("/api/v1/admin/catalog/products/{product}/variants");
    let mut created = Vec::new();
    for index in 0..101 {
        created.push(
            harness
                .create_reference(
                    Actor::Owner,
                    &path,
                    variant_body("GRD", &format!("T{index}")),
                )
                .await?,
        );
    }
    let summary = product_summary(harness, Actor::Auditor, product).await?;
    let rows = summary["variants"]
        .as_array()
        .ok_or("variants must be a list")?;
    assert_eq!(rows.len(), 100);
    assert_eq!(summary["truncated"], json!(true));
    assert_text(&summary, "/variants/0/variant_id", &created[0].to_string())?;
    assert_text(
        &summary,
        "/variants/99/variant_id",
        &created[99].to_string(),
    )?;
    assert_eq!(summary["without_specification_count"], json!(100));
    Ok(())
}

// --- Matrizes de permissão, tenant e ordem de verificação (quickstart §3 itens 10–11) ---

/// Uma requisição de Costing: método, caminho, chave e corpo.
struct Call {
    method: Method,
    path: String,
    key: Option<Uuid>,
    body: Option<Value>,
}

impl Call {
    fn read(path: String) -> Self {
        Self {
            method: Method::GET,
            path,
            key: None,
            body: None,
        }
    }

    fn write(path: String, body: Option<Value>) -> Self {
        Self {
            method: Method::POST,
            path,
            key: Some(Uuid::new_v4()),
            body,
        }
    }

    async fn send(&self, harness: &Harness, actor: Actor) -> TestResult<Response> {
        harness
            .costing(
                actor,
                self.method.clone(),
                &self.path,
                self.key,
                self.body.clone(),
            )
            .await
    }
}

#[tokio::test]
async fn costing_routes_follow_roles_tenants_and_check_order() {
    run_with_server(|harness| Box::pin(access_matrix_flow(harness))).await;
}

async fn access_matrix_flow(harness: &Harness) -> TestResult<()> {
    let manager = Actor::ProductionManager;
    let world = harness.world().await?;
    harness.overhead_rate(manager, "12", "2020-01-01").await?;
    let future = harness.date_from_today(10).await?;
    let future_rate = id_of(&harness.overhead_rate(manager, "14", &future).await?)?;
    let response = fix_standard(harness, manager, world.variant_m, Some(Uuid::new_v4())).await?;
    let standard = id_of(&expect(response, StatusCode::CREATED, "fix").await?)?;

    let m = world.variant_m;
    let reads = [
        Call::read(format!("/variants/{m}/cost")),
        Call::read(format!("/variants/{m}/standard-costs")),
        Call::read(format!("/standard-costs/{standard}")),
        Call::read(format!("/products/{}/cost-summary", world.product)),
        Call::read("/overhead-rates".to_owned()),
        Call::read("/overhead-rates/effective".to_owned()),
    ];
    let later = harness.date_from_today(20).await?;
    let writes = [
        Call::write(format!("/variants/{m}/standard-costs"), None),
        Call::write(
            "/overhead-rates".to_owned(),
            Some(json!({"hourly_rate": "13", "effective_from": &later})),
        ),
        Call::write(format!("/overhead-rates/{future_rate}/cancel"), None),
    ];

    // Sem sessão: 401 em todas as rotas.
    for call in reads.iter().chain(&writes) {
        let response = harness.anonymous(call.method.clone(), &call.path).await?;
        expect_error(
            response,
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            &call.path,
        )
        .await?;
    }
    // Papéis sem costing.read: 403 em todas.
    for actor in [
        Actor::InventoryManager,
        Actor::ProcurementManager,
        Actor::CatalogManager,
        Actor::MaterialsManager,
        Actor::CustomerManager,
    ] {
        for call in reads.iter().chain(&writes) {
            let response = call.send(harness, actor).await?;
            expect_error(
                response,
                StatusCode::FORBIDDEN,
                "forbidden",
                &format!("{actor:?} {}", call.path),
            )
            .await?;
        }
    }
    // Auditor: lê tudo e não escreve nada.
    for call in &reads {
        let response = call.send(harness, Actor::Auditor).await?;
        expect(response, StatusCode::OK, &format!("auditor {}", call.path)).await?;
    }
    for call in &writes {
        let response = call.send(harness, Actor::Auditor).await?;
        expect_error(
            response,
            StatusCode::FORBIDDEN,
            "forbidden",
            &format!("auditor {}", call.path),
        )
        .await?;
    }
    // Proprietário e administrador leem.
    for actor in [Actor::Owner, Actor::Administrator] {
        for call in &reads {
            let response = call.send(harness, actor).await?;
            expect(
                response,
                StatusCode::OK,
                &format!("{actor:?} {}", call.path),
            )
            .await?;
        }
    }

    // Entre tenants: 404 idêntico ao de ID inexistente, e nada muda.
    let unknown = Uuid::new_v4();
    let foreign_cases = [
        (
            Call::read(format!("/variants/{m}/cost")),
            Call::read(format!("/variants/{unknown}/cost")),
        ),
        (
            Call::read(format!("/variants/{m}/standard-costs")),
            Call::read(format!("/variants/{unknown}/standard-costs")),
        ),
        (
            Call::write(format!("/variants/{m}/standard-costs"), None),
            Call::write(format!("/variants/{unknown}/standard-costs"), None),
        ),
        (
            Call::read(format!("/standard-costs/{standard}")),
            Call::read(format!("/standard-costs/{unknown}")),
        ),
        (
            Call::read(format!("/products/{}/cost-summary", world.product)),
            Call::read(format!("/products/{unknown}/cost-summary")),
        ),
        (
            Call::write(format!("/overhead-rates/{future_rate}/cancel"), None),
            Call::write(format!("/overhead-rates/{unknown}/cancel"), None),
        ),
    ];
    for (foreign, missing) in &foreign_cases {
        let response = foreign.send(harness, Actor::ForeignOwner).await?;
        let foreign_body =
            expect_error(response, StatusCode::NOT_FOUND, "not_found", &foreign.path).await?;
        let response = missing.send(harness, Actor::ForeignOwner).await?;
        let missing_body =
            expect_error(response, StatusCode::NOT_FOUND, "not_found", &missing.path).await?;
        assert_eq!(foreign_body, missing_body, "{}", foreign.path);
    }
    let response = harness
        .costing(
            Actor::ForeignOwner,
            Method::GET,
            "/overhead-rates",
            None,
            None,
        )
        .await?;
    assert_eq!(
        expect(response, StatusCode::OK, "foreign history").await?,
        json!([])
    );
    let response = harness
        .costing(
            Actor::ForeignOwner,
            Method::GET,
            "/overhead-rates/effective",
            None,
            None,
        )
        .await?;
    assert_null(
        &expect(response, StatusCode::OK, "foreign effective").await?,
        "/rate",
    )?;
    assert_eq!(costing_rows(harness, "costing_standard_costs", m).await?, 1);
    let response = harness
        .costing(manager, Method::GET, "/overhead-rates", None, None)
        .await?;
    let history = expect(response, StatusCode::OK, "history").await?;
    assert_text(&history, "/1/id", &future_rate.to_string())?;
    assert_text(&history, "/1/status", "active")?;

    // Ordem 401 → 403 → 422 → chave → 404 → regras.
    let invalid_body = json!({"hourly_rate": "abc"});
    let response = harness
        .client
        .post(format!(
            "{}/api/v1/admin/costing/overhead-rates",
            harness.url
        ))
        .json(&invalid_body)
        .send()
        .await?;
    expect_error(
        response,
        StatusCode::UNAUTHORIZED,
        "unauthenticated",
        "401 first",
    )
    .await?;
    for actor in [Actor::Auditor, Actor::InventoryManager] {
        let response = harness
            .costing(
                actor,
                Method::POST,
                "/overhead-rates",
                None,
                Some(invalid_body.clone()),
            )
            .await?;
        expect_error(
            response,
            StatusCode::FORBIDDEN,
            "forbidden",
            "403 before 422",
        )
        .await?;
        let response = harness
            .costing(actor, Method::GET, "/overhead-rates?limit=abc", None, None)
            .await?;
        let expected = if actor == Actor::Auditor {
            StatusCode::UNPROCESSABLE_ENTITY
        } else {
            StatusCode::FORBIDDEN
        };
        expect(response, expected, "query rejection after authorization").await?;
    }
    let response = harness
        .costing(
            manager,
            Method::POST,
            "/overhead-rates",
            None,
            Some(invalid_body),
        )
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "422 before key",
    )
    .await?;
    let response = fix_standard(harness, manager, unknown, None).await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "key before 404",
    )
    .await?;
    let response = fix_standard(harness, manager, world.variant_archived, None).await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "key before rules",
    )
    .await?;
    let response = fix_standard(harness, manager, unknown, Some(Uuid::new_v4())).await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "404 before rules",
    )
    .await?;
    let response = fix_standard(
        harness,
        manager,
        world.variant_archived,
        Some(Uuid::new_v4()),
    )
    .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "archived_variant",
        "rules last",
    )
    .await?;
    Ok(())
}
