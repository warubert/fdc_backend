//! Valorização do estoque (Ciclo 16, ADR-018): HTTP + PostgreSQL.
//!
//! Pré-requisitos: PostgreSQL do `compose.yaml` e a base dedicada `fdc_backend_test`.
//!
//! ```bash
//! TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
//! DATABASE_URL=$TEST_DATABASE_URL cargo test --locked --test inventory_valuation_api
//! ```
//!
//! Cada teste cria tenants, usuários, variantes e materiais próprios, com identificadores
//! exclusivos, e os remove ao final.

use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::{AppConfig, Secret},
    inventory::valuation::{EntryCost, Valuation},
};
use reqwest::{Client, Response, StatusCode};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    collections::HashMap, env, error::Error, future::Future, pin::Pin, str::FromStr, sync::Mutex,
};
use tokio::task::JoinSet;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;
type FlowFuture<'a> = Pin<Box<dyn Future<Output = TestResult<()>> + Send + 'a>>;

const PASSWORD: &str = "valuation-test-password-123";

/// Papéis presentes no tenant principal do fixture, todos com a mesma senha.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Actor {
    Owner,
    InventoryManager,
    ProcurementManager,
    CatalogManager,
    Auditor,
    ForeignOwner,
}

const ACTORS: [Actor; 6] = [
    Actor::Owner,
    Actor::InventoryManager,
    Actor::ProcurementManager,
    Actor::CatalogManager,
    Actor::Auditor,
    Actor::ForeignOwner,
];

impl Actor {
    const fn role_key(self) -> &'static str {
        match self {
            Self::Owner | Self::ForeignOwner => "owner",
            Self::InventoryManager => "inventory_manager",
            Self::ProcurementManager => "procurement_manager",
            Self::CatalogManager => "catalog_manager",
            Self::Auditor => "auditor",
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Owner => 0,
            Self::InventoryManager => 1,
            Self::ProcurementManager => 2,
            Self::CatalogManager => 3,
            Self::Auditor => 4,
            Self::ForeignOwner => 5,
        }
    }
}

struct Fixture {
    tenant_id: Uuid,
    foreign_tenant_id: Uuid,
    user_ids: [Uuid; 6],
    emails: [String; 6],
    variant_id: Uuid,
    foreign_variant_id: Uuid,
    /// Produtos das variantes, com nomes diferentes por tenant (ADR-025).
    product_id: Uuid,
    foreign_product_id: Uuid,
    /// Material com unidade-base `m` e conversão habilitada para `cm`.
    material_id: Uuid,
    foreign_material_id: Uuid,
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
                    "valuation-{}-{}-{suffix}@example.test",
                    actor.role_key(),
                    actor.index()
                )
            }),
            variant_id: Uuid::new_v4(),
            foreign_variant_id: Uuid::new_v4(),
            product_id: Uuid::new_v4(),
            foreign_product_id: Uuid::new_v4(),
            material_id: Uuid::new_v4(),
            foreign_material_id: Uuid::new_v4(),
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

/// Contexto entregue a cada fluxo: URL da API, base de teste e fixture.
struct Harness {
    url: String,
    database: PgPool,
    fixture: Fixture,
    client: Client,
    /// Um login por papel e teste, para não somar tentativas no limitador de autenticação.
    tokens: Mutex<HashMap<Actor, String>>,
    /// Endereço de cliente próprio do teste, informado pelo proxy local confiável, para que
    /// os logins deste alvo não consumam o limite por IP compartilhado com os outros alvos.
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
        format!("{}/api/v1/admin/inventory{path}", self.url)
    }

    async fn get(&self, token: &str, url: &str) -> TestResult<Response> {
        Ok(self.client.get(url).bearer_auth(token).send().await?)
    }

    async fn post(
        &self,
        token: &str,
        url: &str,
        idempotency_key: Uuid,
        body: Value,
    ) -> TestResult<Response> {
        Ok(self
            .client
            .post(url)
            .bearer_auth(token)
            .header("Idempotency-Key", idempotency_key.to_string())
            .json(&body)
            .send()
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
                panic!("valuation fixture setup failed: {error}; cleanup failed: {cleanup_error}")
            });
        panic!("valuation fixture must be inserted: {error}");
    }

    let result = serve(database.clone(), fixture, flow).await;
    let (fixture, result) = match result {
        Ok(pair) => pair,
        Err(error) => panic!("valuation server could not start: {error}"),
    };
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("valuation fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("valuation HTTP flow failed: {error}"));
}

/// Mesma configuração do `inventory_api`: sessões sem espera pelo flush do WAL, para que
/// rajadas concorrentes sobre uma única linha de saldo não estourem o `acquire_timeout`.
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

const PRODUCT_NAME: &str = "Valued product";
const FOREIGN_PRODUCT_NAME: &str = "Foreign product";
const MATERIAL_NAME: &str = "Linen";
const FOREIGN_MATERIAL_NAME: &str = "Foreign linen";

async fn insert_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query(
        "INSERT INTO tenants (id, name, slug) VALUES ($1, 'Valuation A', $2), ($3, 'Valuation B', $4)",
    )
    .bind(fixture.tenant_id)
    .bind(format!("valuation-a-{}", fixture.tenant_id))
    .bind(fixture.foreign_tenant_id)
    .bind(format!("valuation-b-{}", fixture.foreign_tenant_id))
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
        .bind(actor.role_key() == "owner")
        .bind(actor.role_key())
        .execute(database)
        .await?;
    }
    for (tenant_id, product_id, variant_id, product_name) in [
        (
            fixture.tenant_id,
            fixture.product_id,
            fixture.variant_id,
            PRODUCT_NAME,
        ),
        (
            fixture.foreign_tenant_id,
            fixture.foreign_product_id,
            fixture.foreign_variant_id,
            FOREIGN_PRODUCT_NAME,
        ),
    ] {
        sqlx::query(
            "INSERT INTO catalog_products (id, tenant_id, name, slug, status) \
             VALUES ($1, $2, $3, $4, 'active')",
        )
        .bind(product_id)
        .bind(tenant_id)
        .bind(product_name)
        .bind(format!("valued-product-{variant_id}"))
        .execute(database)
        .await?;
        sqlx::query(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) \
             VALUES ($1, $2, $3, $4, '')",
        )
        .bind(variant_id)
        .bind(tenant_id)
        .bind(product_id)
        .bind(format!("SKU-{variant_id}"))
        .execute(database)
        .await?;
    }
    for (tenant_id, material_id, material_name) in [
        (fixture.tenant_id, fixture.material_id, MATERIAL_NAME),
        (
            fixture.foreign_tenant_id,
            fixture.foreign_material_id,
            FOREIGN_MATERIAL_NAME,
        ),
    ] {
        let category_id = Uuid::new_v4();
        sqlx::query("INSERT INTO materials_categories (id, tenant_id, name) VALUES ($1, $2, $3)")
            .bind(category_id)
            .bind(tenant_id)
            .bind(format!("Fabrics-{material_id}"))
            .execute(database)
            .await?;
        sqlx::query(
            "INSERT INTO materials \
             (id, tenant_id, category_id, name, base_unit_code, unit_dimension) \
             VALUES ($1, $2, $3, $4, 'm', 'length')",
        )
        .bind(material_id)
        .bind(tenant_id)
        .bind(category_id)
        .bind(material_name)
        .execute(database)
        .await?;
        sqlx::query(
            "INSERT INTO materials_unit_conversions \
             (tenant_id, material_id, unit_code, unit_dimension, base_unit_code) \
             VALUES ($1, $2, 'cm', 'length', 'm')",
        )
        .bind(tenant_id)
        .bind(material_id)
        .execute(database)
        .await?;
    }
    Ok(())
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    for user_id in fixture.user_ids {
        sqlx::query("DELETE FROM auth_sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(database)
            .await?;
    }
    for query in [
        "DELETE FROM procurement_receipts WHERE tenant_id IN ($1, $2)",
        "DELETE FROM procurement_purchase_orders WHERE tenant_id IN ($1, $2)",
        "DELETE FROM procurement_suppliers WHERE tenant_id IN ($1, $2)",
        "DELETE FROM inventory_material_stock_revaluations WHERE tenant_id IN ($1, $2)",
        "DELETE FROM inventory_material_stock_opening_valuations WHERE tenant_id IN ($1, $2)",
        "DELETE FROM inventory_stock_revaluations WHERE tenant_id IN ($1, $2)",
        "DELETE FROM inventory_stock_opening_valuations WHERE tenant_id IN ($1, $2)",
        "DELETE FROM inventory_material_stock_movements WHERE tenant_id IN ($1, $2)",
        "DELETE FROM inventory_material_stock_balances WHERE tenant_id IN ($1, $2)",
        "DELETE FROM materials_unit_conversions WHERE tenant_id IN ($1, $2)",
        "DELETE FROM materials WHERE tenant_id IN ($1, $2)",
        "DELETE FROM materials_categories WHERE tenant_id IN ($1, $2)",
        "DELETE FROM tenants WHERE id IN ($1, $2)",
    ] {
        sqlx::query(query)
            .bind(fixture.tenant_id)
            .bind(fixture.foreign_tenant_id)
            .execute(database)
            .await?;
    }
    for user_id in fixture.user_ids {
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(user_id)
            .execute(database)
            .await?;
    }
    Ok(())
}

fn decimal(value: &Value, field: &str) -> TestResult<Decimal> {
    let text = value[field]
        .as_str()
        .ok_or_else(|| format!("{field} must be a decimal string: {value}"))?;
    Ok(Decimal::from_str(text)?)
}

/// Movimento de material lido na ordem de serialização, com o custo unitário do pedido
/// quando ele veio de um recebimento.
#[derive(sqlx::FromRow)]
struct LedgerRow {
    quantity_delta: Decimal,
    order_unit_cost: Option<Decimal>,
    value_delta: Option<Decimal>,
    stock_value_after: Option<Decimal>,
    average_unit_cost_after: Option<Decimal>,
}

#[tokio::test]
async fn concurrent_receipts_and_outbounds_match_a_serial_valuation() {
    run_with_server(|harness| Box::pin(concurrent_receipts_and_outbounds(harness))).await;
}

/// US1 cenário 5, SC-001 e SC-002: recebimentos e saídas simultâneos no mesmo material
/// produzem o mesmo saldo, valor e custo médio da execução serial na ordem gravada.
async fn concurrent_receipts_and_outbounds(harness: &Harness) -> TestResult<()> {
    let token = harness.token(Actor::Owner).await?;
    let material_id = harness.fixture.material_id;
    let supplier = harness
        .client
        .post(format!(
            "{}/api/v1/admin/procurement/suppliers",
            harness.url
        ))
        .bearer_auth(&token)
        .json(&json!({"name": "Concurrent supplier"}))
        .send()
        .await?;
    assert_eq!(supplier.status(), StatusCode::CREATED);
    let supplier_id = supplier.json::<Value>().await?["id"]
        .as_str()
        .ok_or("supplier id missing")?
        .to_owned();
    let mut receipts = Vec::new();
    for unit_cost in ["20.00", "21.50", "22.10", "19.99", "25.00", "23.33"] {
        let order = harness
            .client
            .post(format!("{}/api/v1/admin/procurement/orders", harness.url))
            .bearer_auth(&token)
            .json(&json!({
                "supplier_id": supplier_id,
                "items": [{"material_id": material_id, "quantity": "10", "unit_code": "m", "unit_cost": unit_cost}],
                "freight": "0.00",
                "discount": "0.00",
                "additional_costs": "0.00"
            }))
            .send()
            .await?;
        assert_eq!(order.status(), StatusCode::CREATED);
        let order: Value = order.json().await?;
        let order_id = order["id"].as_str().ok_or("order id missing")?.to_owned();
        let item_id = order["items"][0]["id"]
            .as_str()
            .ok_or("item id missing")?
            .to_owned();
        let approval = harness
            .client
            .post(format!(
                "{}/api/v1/admin/procurement/orders/{order_id}/approve",
                harness.url
            ))
            .bearer_auth(&token)
            .send()
            .await?;
        assert_eq!(approval.status(), StatusCode::OK);
        receipts.push((order_id, item_id));
    }

    let mut requests = JoinSet::new();
    for (order_id, item_id) in receipts {
        let client = harness.client.clone();
        let url = format!(
            "{}/api/v1/admin/procurement/orders/{order_id}/receipts",
            harness.url
        );
        let token = token.clone();
        requests.spawn(async move {
            client
                .post(url)
                .bearer_auth(token)
                .header("Idempotency-Key", Uuid::new_v4().to_string())
                .json(&json!({"items": [{"purchase_order_item_id": item_id, "quantity": "10"}]}))
                .send()
                .await
        });
    }
    for _ in 0..10 {
        let client = harness.client.clone();
        let url = harness.admin(&format!("/materials/{material_id}/movements"));
        let token = token.clone();
        requests.spawn(async move {
            client
                .post(url)
                .bearer_auth(token)
                .header("Idempotency-Key", Uuid::new_v4().to_string())
                .json(&json!({
                    "movement_type": "outbound",
                    "quantity": "3",
                    "unit_code": "m",
                    "reason": "internal_use"
                }))
                .send()
                .await
        });
    }
    while let Some(result) = requests.join_next().await {
        let status = result??.status();
        assert!(
            status == StatusCode::CREATED || status == StatusCode::CONFLICT,
            "unexpected concurrent status {status}"
        );
    }

    let ledger: Vec<LedgerRow> = sqlx::query_as(
        "SELECT m.quantity_delta, oi.unit_cost AS order_unit_cost, m.value_delta, \
                m.stock_value_after, m.average_unit_cost_after \
         FROM inventory_material_stock_movements m \
         LEFT JOIN procurement_receipt_items ri \
           ON ri.tenant_id = m.tenant_id AND ri.inventory_movement_id = m.id \
         LEFT JOIN procurement_purchase_order_items oi \
           ON oi.tenant_id = ri.tenant_id AND oi.id = ri.purchase_order_item_id \
         WHERE m.tenant_id = $1 AND m.material_id = $2 ORDER BY m.movement_sequence",
    )
    .bind(harness.fixture.tenant_id)
    .bind(material_id)
    .fetch_all(&harness.database)
    .await?;
    assert_eq!(
        ledger
            .iter()
            .filter(|row| row.order_unit_cost.is_some())
            .count(),
        6
    );

    let mut serial = Valuation::new(Decimal::ZERO, None)?;
    let mut recorded_sum = Decimal::ZERO;
    for row in &ledger {
        let change = serial.movement(
            row.quantity_delta,
            row.quantity_delta,
            row.order_unit_cost.map(EntryCost::UnitCost),
        )?;
        assert_eq!(row.value_delta, change.delta.value_delta);
        assert_eq!(row.stock_value_after, change.valuation.stock_value());
        assert_eq!(
            row.average_unit_cost_after,
            change.valuation.average_unit_cost()
        );
        recorded_sum += row.value_delta.unwrap_or(Decimal::ZERO);
        serial = change.valuation;
    }

    let (quantity, stock_value, average): (Decimal, Option<Decimal>, Option<Decimal>) =
        sqlx::query_as(
            "SELECT quantity, stock_value, average_unit_cost \
             FROM inventory_material_stock_balances WHERE tenant_id = $1 AND material_id = $2",
        )
        .bind(harness.fixture.tenant_id)
        .bind(material_id)
        .fetch_one(&harness.database)
        .await?;
    assert_eq!(quantity, serial.quantity());
    assert_eq!(stock_value, serial.stock_value());
    assert_eq!(average, serial.average_unit_cost());
    assert_eq!(stock_value, Some(recorded_sum));
    Ok(())
}

#[tokio::test]
async fn valuation_keys_are_unique_per_tenant_and_inactive_materials_accept_valuation() {
    run_with_server(|harness| Box::pin(valuation_keys_and_inactive_material(harness))).await;
}

/// T043 (FR-014): a chave de uma operação manual de valorização não pode ser reaproveitada
/// por outra, nem entre variante e material. T044 (ADR-018 › Material inativo): valorização
/// do saldo existente e reavaliação aceitam material inativo; movimentos continuam com 409.
async fn valuation_keys_and_inactive_material(harness: &Harness) -> TestResult<()> {
    let owner = harness.token(Actor::Owner).await?;
    let variant_id = harness.fixture.variant_id;
    let material_id = harness.fixture.material_id;
    let material_movements = harness.admin(&format!("/materials/{material_id}/movements"));
    let material_opening = harness.admin(&format!("/materials/{material_id}/opening-valuation"));
    let material_revaluation = harness.admin(&format!("/materials/{material_id}/revaluations"));

    for (url, body) in [
        (
            harness.admin(&format!("/variants/{variant_id}/movements")),
            json!({"movement_type": "inbound", "quantity": 10, "reason": "opening_stock"}),
        ),
        (
            material_movements.clone(),
            json!({"movement_type": "inbound", "quantity": "4", "unit_code": "m", "reason": "opening_stock"}),
        ),
    ] {
        let response = harness.post(&owner, &url, Uuid::new_v4(), body).await?;
        assert_eq!(response.status(), StatusCode::CREATED);
    }

    // T043: chave usada na valorização da variante.
    let key = Uuid::new_v4();
    let response = harness
        .post(
            &owner,
            &harness.admin(&format!("/variants/{variant_id}/opening-valuation")),
            key,
            json!({"unit_cost": "5.00"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CREATED);
    let response = harness
        .post(&owner, &material_opening, key, json!({"unit_cost": "2.00"}))
        .await?;
    assert_eq!(
        response.status(),
        StatusCode::CONFLICT,
        "key of a variant valuation reused by a material valuation"
    );
    let response = harness
        .post(
            &owner,
            &material_revaluation,
            key,
            json!({"stock_value": "1.00", "reason": "Chave reaproveitada"}),
        )
        .await?;
    assert_eq!(
        response.status(),
        StatusCode::CONFLICT,
        "key of a variant valuation reused by a material revaluation"
    );
    let material_cost: Option<Decimal> = sqlx::query_scalar(
        "SELECT stock_value FROM inventory_material_stock_balances \
         WHERE tenant_id = $1 AND material_id = $2",
    )
    .bind(harness.fixture.tenant_id)
    .bind(material_id)
    .fetch_one(&harness.database)
    .await?;
    assert_eq!(
        material_cost, None,
        "rejected keys must not value the material"
    );

    // T044: material inativo.
    sqlx::query("UPDATE materials SET status = 'inactive' WHERE tenant_id = $1 AND id = $2")
        .bind(harness.fixture.tenant_id)
        .bind(material_id)
        .execute(&harness.database)
        .await?;
    let response = harness
        .post(
            &owner,
            &material_movements,
            Uuid::new_v4(),
            json!({"movement_type": "outbound", "quantity": "1", "unit_code": "m", "reason": "internal_use"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let response = harness
        .post(
            &owner,
            &material_opening,
            Uuid::new_v4(),
            json!({"unit_cost": "2.00"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CREATED);
    let response = harness
        .post(
            &owner,
            &material_revaluation,
            Uuid::new_v4(),
            json!({"stock_value": "3.00", "reason": "Material obsoleto"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CREATED);
    let (quantity, stock_value): (Decimal, Option<Decimal>) = sqlx::query_as(
        "SELECT quantity, stock_value FROM inventory_material_stock_balances \
         WHERE tenant_id = $1 AND material_id = $2",
    )
    .bind(harness.fixture.tenant_id)
    .bind(material_id)
    .fetch_one(&harness.database)
    .await?;
    assert_eq!(quantity, Decimal::from(4));
    assert_eq!(stock_value, Some(Decimal::from(3)));
    Ok(())
}

#[tokio::test]
async fn existing_stock_is_valued_once_and_revalued_with_audit() {
    run_with_server(|harness| Box::pin(opening_valuation_and_revaluation(harness))).await;
}

/// US3 cenários 1, 4 e 5 para variante e material, com idempotência, recusas, auditoria e
/// histórico anterior intacto (SC-003).
async fn opening_valuation_and_revaluation(harness: &Harness) -> TestResult<()> {
    let owner = harness.token(Actor::Owner).await?;
    let variant_id = harness.fixture.variant_id;
    let material_id = harness.fixture.material_id;
    let variant_opening = harness.admin(&format!("/variants/{variant_id}/opening-valuation"));
    let variant_revaluation = harness.admin(&format!("/variants/{variant_id}/revaluations"));
    let material_opening = harness.admin(&format!("/materials/{material_id}/opening-valuation"));
    let material_revaluation = harness.admin(&format!("/materials/{material_id}/revaluations"));

    // Sem linha de saldo: não há o que valorizar nem reavaliar.
    let response = harness
        .post(
            &owner,
            &material_opening,
            Uuid::new_v4(),
            json!({"unit_cost": "1.00"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let response = harness
        .post(
            &owner,
            &material_revaluation,
            Uuid::new_v4(),
            json!({"stock_value": "1.00", "reason": "Sem saldo"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CONFLICT);

    // Saldo antigo sem custo.
    let response = harness
        .post(
            &owner,
            &harness.admin(&format!("/variants/{variant_id}/movements")),
            Uuid::new_v4(),
            json!({"movement_type": "inbound", "quantity": 10, "reason": "opening_stock"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CREATED);
    let response = harness
        .post(
            &owner,
            &harness.admin(&format!("/materials/{material_id}/movements")),
            Uuid::new_v4(),
            json!({
                "movement_type": "inbound",
                "quantity": "1000",
                "unit_code": "cm",
                "reason": "opening_stock"
            }),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CREATED);
    let history_before = movement_history(harness).await?;
    assert_eq!(history_before.len(), 2);

    // Reavaliação de item sem custo → 409.
    let response = harness
        .post(
            &owner,
            &variant_revaluation,
            Uuid::new_v4(),
            json!({"stock_value": "10.00", "reason": "Sem custo"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CONFLICT);

    // Permissões e isolamento entre tenants.
    for actor in [Actor::Auditor, Actor::CatalogManager] {
        let token = harness.token(actor).await?;
        for url in [&variant_opening, &material_opening] {
            let response = harness
                .post(&token, url, Uuid::new_v4(), json!({"unit_cost": "1.00"}))
                .await?;
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{actor:?}");
        }
    }
    let foreign = harness.token(Actor::ForeignOwner).await?;
    for url in [&variant_opening, &material_opening] {
        let response = harness
            .post(&foreign, url, Uuid::new_v4(), json!({"unit_cost": "1.00"}))
            .await?;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    // Entradas inválidas → 422.
    for body in [
        json!({"unit_cost": "1.00", "unit_code": "cm"}),
        json!({"unit_cost": "-1.00"}),
        json!({"unit_cost": "1.0000001"}),
        json!({"unit_cost": 1}),
        json!({}),
    ] {
        let response = harness
            .post(&owner, &variant_opening, Uuid::new_v4(), body.clone())
            .await?;
        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body}"
        );
    }
    let response = harness
        .post(
            &owner,
            &material_opening,
            Uuid::new_v4(),
            json!({"unit_cost": "1.00", "unit_code": "kg"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // Cenário 1 (variante): 10 un × R$ 12,50.
    let key = Uuid::new_v4();
    let response = harness
        .post(&owner, &variant_opening, key, json!({"unit_cost": "12.50"}))
        .await?;
    assert_eq!(response.status(), StatusCode::CREATED);
    let opening: Value = response.json().await?;
    assert_eq!(opening["entry_type"], "opening_valuation");
    assert_eq!(opening["source"], "manual");
    assert_eq!(opening["item_kind"], "variant");
    assert_eq!(opening["item_id"], variant_id.to_string());
    assert_eq!(
        opening["actor_user_id"],
        harness.fixture.user_id(Actor::Owner).to_string()
    );
    assert_eq!(decimal(&opening, "quantity_delta")?, Decimal::ZERO);
    assert_eq!(decimal(&opening, "value_delta")?, Decimal::new(12500, 2));
    assert_eq!(decimal(&opening, "unit_cost")?, Decimal::new(1250, 2));
    assert_eq!(
        decimal(&opening, "stock_value_after")?,
        Decimal::new(12500, 2)
    );
    assert_eq!(
        decimal(&opening, "average_unit_cost_after")?,
        Decimal::new(1250, 2)
    );
    assert_eq!(
        balance(
            harness,
            "inventory_stock_balances",
            "variant_id",
            variant_id
        )
        .await?,
        (
            Decimal::from(10),
            Some(Decimal::new(12500, 2)),
            Some(Decimal::new(1250, 2))
        )
    );

    // Idempotência: mesma chave e dados → 200 com o original; dados diferentes → 409.
    let response = harness
        .post(&owner, &variant_opening, key, json!({"unit_cost": "12.50"}))
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let replay: Value = response.json().await?;
    assert_eq!(replay["id"], opening["id"]);
    assert_eq!(replay["value_delta"], opening["value_delta"]);
    let response = harness
        .post(&owner, &variant_opening, key, json!({"unit_cost": "13.00"}))
        .await?;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let response = harness
        .post(
            &owner,
            &variant_revaluation,
            key,
            json!({"stock_value": "1.00", "reason": "Chave de outra operação"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CONFLICT);

    // Cenário 4: item que já tem custo não é valorizado de novo.
    let response = harness
        .post(
            &owner,
            &variant_opening,
            Uuid::new_v4(),
            json!({"unit_cost": "12.50"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CONFLICT);

    // Reavaliação da variante: R$ 125,00 → R$ 100,00.
    for body in [
        json!({"stock_value": "125.00", "reason": "Igual ao atual"}),
        json!({"stock_value": "-1.00", "reason": "Negativo"}),
        json!({"stock_value": "100.001", "reason": "Escala"}),
        json!({"stock_value": "100.00"}),
        json!({"stock_value": "100.00", "reason": "   "}),
        json!({"stock_value": "100.00", "reason": "x".repeat(501)}),
        json!({"stock_value": "100.00", "reason": "Extra", "unit_code": "cm"}),
    ] {
        let response = harness
            .post(&owner, &variant_revaluation, Uuid::new_v4(), body.clone())
            .await?;
        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body}"
        );
    }
    let auditor = harness.token(Actor::Auditor).await?;
    let response = harness
        .post(
            &auditor,
            &variant_revaluation,
            Uuid::new_v4(),
            json!({"stock_value": "100.00", "reason": "Sem ajuste"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let key = Uuid::new_v4();
    let body = json!({"stock_value": "100.00", "reason": "Avaria parcial"});
    let response = harness
        .post(&owner, &variant_revaluation, key, body.clone())
        .await?;
    assert_eq!(response.status(), StatusCode::CREATED);
    let revaluation: Value = response.json().await?;
    assert_eq!(revaluation["entry_type"], "revaluation");
    assert_eq!(revaluation["reason"], "Avaria parcial");
    assert_eq!(decimal(&revaluation, "quantity_delta")?, Decimal::ZERO);
    assert_eq!(
        decimal(&revaluation, "value_delta")?,
        Decimal::new(-2500, 2)
    );
    assert_eq!(
        decimal(&revaluation, "stock_value_after")?,
        Decimal::new(10000, 2)
    );
    assert_eq!(
        decimal(&revaluation, "average_unit_cost_after")?,
        Decimal::from(10)
    );
    let response = harness
        .post(&owner, &variant_revaluation, key, body)
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.json::<Value>().await?["id"], revaluation["id"]);
    let response = harness
        .post(
            &owner,
            &variant_revaluation,
            key,
            json!({"stock_value": "100.00", "reason": "Outro motivo"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CONFLICT);

    // Cenários 1 e 5 (material): 1000 cm × R$ 0,24/cm = R$ 240,00 (R$ 24,00/m); entrada de
    // 30 m a R$ 24,00/m → 40 m e R$ 960,00; reavaliação para R$ 880,00 → R$ 22,000000/m.
    let response = harness
        .post(
            &owner,
            &material_opening,
            Uuid::new_v4(),
            json!({"unit_cost": "0.24", "unit_code": "cm"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CREATED);
    let opening: Value = response.json().await?;
    assert_eq!(opening["item_kind"], "material");
    assert_eq!(decimal(&opening, "value_delta")?, Decimal::new(24000, 2));
    assert_eq!(decimal(&opening, "unit_cost")?, Decimal::from(24));
    let response = harness
        .post(
            &owner,
            &harness.admin(&format!("/materials/{material_id}/movements")),
            Uuid::new_v4(),
            json!({
                "movement_type": "inbound",
                "quantity": "30",
                "unit_code": "m",
                "reason": "return",
                "unit_cost": "24.00"
            }),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CREATED);
    let response = harness
        .post(
            &owner,
            &material_revaluation,
            Uuid::new_v4(),
            json!({"stock_value": "880.00", "reason": "Queda do preço de mercado"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CREATED);
    let revaluation: Value = response.json().await?;
    assert_eq!(
        decimal(&revaluation, "value_delta")?,
        Decimal::new(-8000, 2)
    );
    assert_eq!(
        decimal(&revaluation, "average_unit_cost_after")?,
        Decimal::from(22)
    );
    assert_eq!(
        balance(
            harness,
            "inventory_material_stock_balances",
            "material_id",
            material_id
        )
        .await?,
        (
            Decimal::from(40),
            Some(Decimal::new(88000, 2)),
            Some(Decimal::from(22))
        )
    );

    // Auditoria com autor das quatro operações manuais.
    let actions: Vec<(String, String, Uuid)> = sqlx::query_as(
        "SELECT action, entity_type, actor_user_id FROM audit_events \
         WHERE tenant_id = $1 AND action LIKE 'inventory.%_stock.%' ORDER BY occurred_at, action",
    )
    .bind(harness.fixture.tenant_id)
    .fetch_all(&harness.database)
    .await?;
    let owner_id = harness.fixture.user_id(Actor::Owner);
    assert_eq!(
        actions,
        vec![
            (
                "inventory.variant_stock.valued".to_owned(),
                "variant_stock_valuation".to_owned(),
                owner_id
            ),
            (
                "inventory.variant_stock.revalued".to_owned(),
                "variant_stock_revaluation".to_owned(),
                owner_id
            ),
            (
                "inventory.material_stock.valued".to_owned(),
                "material_stock_valuation".to_owned(),
                owner_id
            ),
            (
                "inventory.material_stock.revalued".to_owned(),
                "material_stock_revaluation".to_owned(),
                owner_id
            ),
        ]
    );

    // SC-003: os movimentos anteriores à valorização continuam idênticos.
    let history_after = movement_history(harness).await?;
    for row in &history_before {
        assert!(
            history_after.contains(row),
            "movement changed or removed: {row}"
        );
    }

    // Item valorizado com saldo zero não pode ser reavaliado.
    let response = harness
        .post(
            &owner,
            &harness.admin(&format!("/variants/{variant_id}/movements")),
            Uuid::new_v4(),
            json!({"movement_type": "outbound", "quantity": 10, "reason": "damage"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CREATED);
    let response = harness
        .post(
            &owner,
            &variant_revaluation,
            Uuid::new_v4(),
            json!({"stock_value": "5.00", "reason": "Sem saldo"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    Ok(())
}

/// Todas as colunas dos movimentos do tenant principal, como JSON, para comparar o histórico.
async fn movement_history(harness: &Harness) -> TestResult<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT to_jsonb(m)::text FROM inventory_stock_movements m WHERE m.tenant_id = $1 \
         UNION ALL \
         SELECT to_jsonb(m)::text FROM inventory_material_stock_movements m WHERE m.tenant_id = $1",
    )
    .bind(harness.fixture.tenant_id)
    .fetch_all(&harness.database)
    .await?)
}

async fn balance(
    harness: &Harness,
    table: &str,
    column: &str,
    item_id: Uuid,
) -> TestResult<(Decimal, Option<Decimal>, Option<Decimal>)> {
    let query = format!(
        "SELECT quantity::numeric, stock_value, average_unit_cost FROM {table} \
         WHERE tenant_id = $1 AND {column} = $2"
    );
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(query))
        .bind(harness.fixture.tenant_id)
        .bind(item_id)
        .fetch_one(&harness.database)
        .await?)
}

#[tokio::test]
async fn valued_stock_and_history_are_visible_only_with_cost_and_stock_read() {
    run_with_server(|harness| Box::pin(valuation_queries(harness))).await;
}

/// US4: estoque valorizado com totais e itens "sem custo", consulta por item, histórico
/// valorizado em ordem, permissões, isolamento entre tenants e respostas atuais sem custo.
async fn valuation_queries(harness: &Harness) -> TestResult<()> {
    let owner = harness.token(Actor::Owner).await?;
    let variant_id = harness.fixture.variant_id;
    let material_id = harness.fixture.material_id;
    let material_movements = harness.admin(&format!("/materials/{material_id}/movements"));
    let material_movement = |body: Value| {
        let url = material_movements.clone();
        let token = owner.clone();
        async move {
            let response = harness.post(&token, &url, Uuid::new_v4(), body).await?;
            assert_eq!(response.status(), StatusCode::CREATED);
            TestResult::Ok(response.json::<Value>().await?)
        }
    };
    // 5 m sem custo; 5 m a R$ 20,00 (valoriza os 5 m antigos); saída de 3 m; reavaliação.
    material_movement(json!({"movement_type": "inbound", "quantity": "5", "unit_code": "m", "reason": "opening_stock"})).await?;
    let valued_inbound = material_movement(json!({"movement_type": "inbound", "quantity": "5", "unit_code": "m", "reason": "return", "unit_cost": "20.00"})).await?;
    material_movement(json!({"movement_type": "outbound", "quantity": "3", "unit_code": "m", "reason": "internal_use"})).await?;
    let response = harness
        .post(
            &owner,
            &harness.admin(&format!("/materials/{material_id}/revaluations")),
            Uuid::new_v4(),
            json!({"stock_value": "133.00", "reason": "Contagem de custo"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CREATED);
    let response = harness
        .post(
            &owner,
            &harness.admin(&format!("/variants/{variant_id}/movements")),
            Uuid::new_v4(),
            json!({"movement_type": "inbound", "quantity": 4, "reason": "opening_stock"}),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::CREATED);

    let auditor = harness.token(Actor::Auditor).await?;
    let response = harness.get(&auditor, &harness.admin("/valuation")).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let list: Value = response.json().await?;
    let items = list["items"].as_array().ok_or("items must be an array")?;
    assert_eq!(items.len(), 2, "{list}");
    let material = items
        .iter()
        .find(|item| item["item_kind"] == "material")
        .ok_or("material must be listed")?;
    assert_eq!(material["item_id"], material_id.to_string());
    assert_eq!(material["has_cost"], true);
    assert_eq!(material["unit"], "m");
    assert_eq!(decimal(material, "quantity")?, Decimal::from(7));
    assert_eq!(material["stock_value"], "133.00");
    assert_eq!(material["average_unit_cost"], "19.000000");
    assert_eq!(material["material_name"], MATERIAL_NAME);
    assert_eq!(material["base_unit"], "m");
    for key in ["sku", "product_id", "product_name"] {
        assert!(material[key].is_null(), "{key}: {material}");
    }
    let variant = items
        .iter()
        .find(|item| item["item_kind"] == "variant")
        .ok_or("variant must be listed")?;
    assert_eq!(variant["item_id"], variant_id.to_string());
    assert_eq!(variant["has_cost"], false);
    assert_eq!(variant["unit"], "unit");
    assert_eq!(variant["quantity"], "4");
    assert!(variant["stock_value"].is_null() && variant["average_unit_cost"].is_null());
    assert_eq!(variant["sku"], format!("SKU-{variant_id}"));
    assert_eq!(
        variant["product_id"],
        harness.fixture.product_id.to_string()
    );
    assert_eq!(variant["product_name"], PRODUCT_NAME);
    for key in ["material_name", "base_unit"] {
        assert!(variant[key].is_null(), "{key}: {variant}");
    }
    assert_eq!(
        list["totals"],
        json!({"stock_value": "133.00", "valued_items": 1, "uncosted_items": 1})
    );

    let response = harness
        .get(&auditor, &harness.admin("/valuation?item_kind=variant"))
        .await?;
    let filtered: Value = response.json().await?;
    assert_eq!(filtered["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(filtered["items"][0]["item_kind"], "variant");
    assert_eq!(
        filtered["totals"],
        json!({"stock_value": "0.00", "valued_items": 0, "uncosted_items": 1})
    );
    let response = harness
        .get(
            &auditor,
            &harness.admin("/valuation?has_cost=true&limit=1&offset=0"),
        )
        .await?;
    let filtered: Value = response.json().await?;
    assert_eq!(filtered["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(filtered["items"][0]["item_kind"], "material");
    assert_eq!(
        filtered["totals"],
        json!({"stock_value": "133.00", "valued_items": 1, "uncosted_items": 0})
    );
    for query in [
        "?item_kind=service",
        "?has_cost=maybe",
        "?limit=0",
        "?limit=101",
        "?offset=10001",
    ] {
        let response = harness
            .get(&auditor, &harness.admin(&format!("/valuation{query}")))
            .await?;
        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{query}"
        );
    }

    // Consulta por item.
    let response = harness
        .get(
            &auditor,
            &harness.admin(&format!("/variants/{variant_id}/valuation")),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let item: Value = response.json().await?;
    assert_eq!(item, *variant);
    let response = harness
        .get(
            &auditor,
            &harness.admin(&format!("/materials/{material_id}/valuation")),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.json::<Value>().await?, *material);

    // Histórico valorizado, mais recentes primeiro; a valorização automática fica antes do
    // movimento que a originou.
    let response = harness
        .get(
            &auditor,
            &harness.admin(&format!("/materials/{material_id}/valuation/entries")),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let entries: Value = response.json().await?;
    let entries = entries.as_array().ok_or("entries must be an array")?;
    let kinds: Vec<&str> = entries
        .iter()
        .map(|entry| entry["entry_type"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        kinds,
        [
            "revaluation",
            "movement",
            "movement",
            "opening_valuation",
            "movement"
        ]
    );
    assert_eq!(entries[0]["reason"], "Contagem de custo");
    assert_eq!(entries[1]["movement_reason"], "internal_use");
    assert_eq!(entries[2]["id"], valued_inbound["id"]);
    assert_eq!(entries[3]["source"], "automatic");
    assert_eq!(entries[3]["origin_movement_id"], valued_inbound["id"]);
    assert!(entries[4]["value_delta"].is_null() && entries[4]["stock_value_after"].is_null());
    let mut sum = Decimal::ZERO;
    for entry in entries {
        if !entry["value_delta"].is_null() {
            sum += decimal(entry, "value_delta")?;
        }
    }
    assert_eq!(sum, Decimal::from(133));
    assert_eq!(entries[0]["stock_value_after"], "133.00");
    let response = harness
        .get(
            &auditor,
            &harness.admin(&format!(
                "/materials/{material_id}/valuation/entries?limit=2&offset=1"
            )),
        )
        .await?;
    let page: Value = response.json().await?;
    assert_eq!(page.as_array().map(Vec::len), Some(2));
    assert_eq!(page[0]["id"], entries[1]["id"]);
    let response = harness
        .get(
            &auditor,
            &harness.admin(&format!("/variants/{variant_id}/valuation/entries?limit=0")),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // Permissões: sem custo ou sem leitura de estoque → 403.
    let reads = [
        harness.admin("/valuation"),
        harness.admin(&format!("/variants/{variant_id}/valuation")),
        harness.admin(&format!("/materials/{material_id}/valuation")),
        harness.admin(&format!("/variants/{variant_id}/valuation/entries")),
        harness.admin(&format!("/materials/{material_id}/valuation/entries")),
    ];
    for actor in [Actor::CatalogManager, Actor::ProcurementManager] {
        let token = harness.token(actor).await?;
        for url in &reads {
            let response = harness.get(&token, url).await?;
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{actor:?} {url}");
        }
    }
    let manager = harness.token(Actor::InventoryManager).await?;
    for url in &reads {
        let response = harness.get(&manager, url).await?;
        assert_eq!(response.status(), StatusCode::OK, "{url}");
    }

    // Outro tenant: mesma resposta de item inexistente.
    let foreign = harness.token(Actor::ForeignOwner).await?;
    let missing = Uuid::new_v4();
    for kind in ["variants", "materials"] {
        for suffix in ["valuation", "valuation/entries"] {
            let cross = harness
                .get(
                    &foreign,
                    &harness.admin(&format!(
                        "/{kind}/{}/{suffix}",
                        if kind == "variants" {
                            variant_id
                        } else {
                            material_id
                        }
                    )),
                )
                .await?;
            let absent = harness
                .get(
                    &foreign,
                    &harness.admin(&format!("/{kind}/{missing}/{suffix}")),
                )
                .await?;
            assert_eq!(cross.status(), StatusCode::NOT_FOUND);
            assert_eq!(absent.status(), StatusCode::NOT_FOUND);
            assert_eq!(cross.text().await?, absent.text().await?);
        }
    }
    let foreign_list: Value = harness
        .get(&foreign, &harness.admin("/valuation"))
        .await?
        .json()
        .await?;
    assert_eq!(foreign_list["items"], json!([]));

    // Com estoque próprio, o outro tenant vê só os próprios nomes, nunca os de A (ADR-025).
    let foreign_variant = harness.fixture.foreign_variant_id;
    let foreign_material = harness.fixture.foreign_material_id;
    for (path, body) in [
        (
            format!("/variants/{foreign_variant}/movements"),
            json!({"movement_type": "inbound", "quantity": 2, "reason": "opening_stock"}),
        ),
        (
            format!("/materials/{foreign_material}/movements"),
            json!({"movement_type": "inbound", "quantity": "1", "unit_code": "m",
                   "reason": "opening_stock"}),
        ),
    ] {
        let response = harness
            .post(&foreign, &harness.admin(&path), Uuid::new_v4(), body)
            .await?;
        assert_eq!(response.status(), StatusCode::CREATED, "{path}");
    }
    let foreign_list: Value = harness
        .get(&foreign, &harness.admin("/valuation"))
        .await?
        .json()
        .await?;
    assert_eq!(
        foreign_list["items"].as_array().map(|items| items
            .iter()
            .map(|item| (
                item["item_id"].clone(),
                item["product_name"].clone(),
                item["material_name"].clone()
            ))
            .collect::<Vec<_>>()),
        Some(vec![
            (
                json!(foreign_material.to_string()),
                Value::Null,
                json!(FOREIGN_MATERIAL_NAME)
            ),
            (
                json!(foreign_variant.to_string()),
                json!(FOREIGN_PRODUCT_NAME),
                Value::Null
            ),
        ]),
        "{foreign_list}"
    );
    assert_eq!(
        foreign_list["items"][1]["product_id"],
        harness.fixture.foreign_product_id.to_string()
    );
    for name in [PRODUCT_NAME, MATERIAL_NAME] {
        let quoted = format!("\"{name}\"");
        assert!(
            !foreign_list.to_string().contains(&quoted),
            "{foreign_list}"
        );
    }

    // As respostas atuais de saldo e movimento não expõem custo nem valor.
    for path in [
        format!("/variants/{variant_id}/stock"),
        format!("/variants/{variant_id}/movements"),
        format!("/materials/{material_id}/stock"),
        format!("/materials/{material_id}/movements"),
    ] {
        let body = harness
            .get(&owner, &harness.admin(&path))
            .await?
            .text()
            .await?;
        for forbidden in ["cost", "value"] {
            assert!(
                !body.contains(forbidden),
                "{path} exposes {forbidden}: {body}"
            );
        }
    }
    Ok(())
}
