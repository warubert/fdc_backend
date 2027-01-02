//! Operação de pedidos, expedição, avisos e indicadores via HTTP e PostgreSQL (Parte 2,
//! Ciclo 8; ADR-035).
//!
//! Requer `TEST_DATABASE_URL` e `DATABASE_URL` apontando para a mesma base dedicada:
//! `cargo test --locked --test order_admin_api`.

use argon2::{Argon2, PasswordHasher};
use axum::http::header;
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
    identity::TenantId,
    inventory::infrastructure::PgInventoryRepository,
    sales::application::StockSufficiencyReader,
};
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    env,
    error::Error,
    io,
    sync::{Arc, Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const PASSWORD: &str = "order-admin-password-123";
const A: usize = 0;
const B: usize = 1;

const OWNER: usize = 0;
const ADMINISTRATOR: usize = 1;
const CUSTOMER_MANAGER: usize = 2;
const AUDITOR: usize = 3;
const CATALOG_MANAGER: usize = 4;
const ROLES: [&str; 5] = [
    "owner",
    "administrator",
    "customer_manager",
    "auditor",
    "catalog_manager",
];

// --- Fixture ---

struct Fixture {
    tenants: [Uuid; 2],
    /// Um membro por papel na loja A; o último é o proprietário da loja B.
    users: [Uuid; 6],
}

impl Fixture {
    fn new() -> Self {
        Self {
            tenants: std::array::from_fn(|_| Uuid::new_v4()),
            users: std::array::from_fn(|_| Uuid::new_v4()),
        }
    }

    fn slug(&self, store: usize) -> String {
        format!("orders-{}", self.tenants[store])
    }

    fn email(&self, user: usize) -> String {
        format!("orders-staff-{}@example.test", self.users[user])
    }
}

fn ensure(condition: bool, message: impl Into<String>) -> TestResult<()> {
    if condition {
        Ok(())
    } else {
        Err(message.into().into())
    }
}

async fn insert_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    let password_hash = Argon2::default()
        .hash_password(PASSWORD.as_bytes())?
        .to_string();
    for store in [A, B] {
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Loja', $2)")
            .bind(fixture.tenants[store])
            .bind(fixture.slug(store))
            .execute(database)
            .await?;
    }
    for user in 0..fixture.users.len() {
        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
            .bind(fixture.users[user])
            .bind(fixture.email(user))
            .bind(&password_hash)
            .execute(database)
            .await?;
        let (store, role) = ROLES.get(user).map_or((B, "owner"), |role| (A, *role));
        sqlx::query(
            "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(fixture.users[user])
        .bind(fixture.tenants[store])
        .bind(role == "owner")
        .bind(role)
        .execute(database)
        .await?;
    }
    Ok(())
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query("DELETE FROM auth_sessions WHERE user_id = ANY($1)")
        .bind(fixture.users.as_slice())
        .execute(database)
        .await?;
    for statement in [
        "DELETE FROM promotions_coupon_redemptions WHERE tenant_id = ANY($1)",
        "DELETE FROM promotions_coupons WHERE tenant_id = ANY($1)",
        "DELETE FROM tenants WHERE id = ANY($1)",
    ] {
        sqlx::query(statement)
            .bind(fixture.tenants.as_slice())
            .execute(database)
            .await?;
    }
    sqlx::query("DELETE FROM users WHERE id = ANY($1)")
        .bind(fixture.users.as_slice())
        .execute(database)
        .await?;
    Ok(())
}

#[derive(Clone, Copy)]
struct Seed {
    product: Uuid,
    variant: Uuid,
}

// --- Logs ---

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Logs {
    fn text(&self) -> String {
        self.0.lock().map_or_else(
            |_| panic!("log buffer must not be poisoned"),
            |buffer| String::from_utf8_lossy(&buffer).into_owned(),
        )
    }
}

impl io::Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("poisoned"))?
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn logs() -> &'static Logs {
    static LOGS: OnceLock<Logs> = OnceLock::new();
    LOGS.get_or_init(|| {
        let logs = Logs::default();
        let writer = logs.clone();
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .init();
        logs
    })
}

// --- HTTP ---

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
    fixture: Fixture,
    /// Sessões administrativas na ordem de `Fixture::users`.
    staff: Vec<String>,
}

/// Uma requisição montada; `send` a executa.
struct Call<'a> {
    api: &'a Api,
    request: reqwest::RequestBuilder,
}

impl Call<'_> {
    fn bearer(mut self, token: &str) -> Self {
        self.request = self.request.bearer_auth(token);
        self
    }

    fn staff(self, user: usize) -> Self {
        let token = self.api.staff[user].clone();
        self.bearer(&token)
    }

    fn header(mut self, name: &'static str, value: &str) -> Self {
        self.request = self.request.header(name, value);
        self
    }

    fn key(self, key: &str) -> Self {
        self.header("Idempotency-Key", key)
    }

    fn json(mut self, body: &Value) -> Self {
        self.request = self.request.json(body);
        self
    }

    async fn send(self) -> TestResult<Reply> {
        reply(self.request).await
    }
}

async fn reply(request: reqwest::RequestBuilder) -> TestResult<Reply> {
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

fn expect(reply: &Reply, status: StatusCode, operation: &str) -> TestResult<()> {
    ensure(
        reply.status == status,
        format!(
            "{operation}: expected {status}, got {} {}",
            reply.status, reply.text
        ),
    )
}

fn refused(reply: &Reply, status: StatusCode, code: &str, operation: &str) -> TestResult<()> {
    expect(reply, status, operation)?;
    ensure(
        reply.body["error"]["code"] == code,
        format!("{operation}: expected {code}, got {}", reply.text),
    )
}

fn text(value: &Value) -> TestResult<String> {
    Ok(value
        .as_str()
        .ok_or_else(|| format!("expected a string, got {value}"))?
        .to_owned())
}

fn now() -> TestResult<i64> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
    )?)
}

fn order_path(id: &str, suffix: &str) -> String {
    format!("/api/v1/admin/orders/{id}{suffix}")
}

/// Pedido feito pela loja: ID, número e a credencial de convidado.
struct Placed {
    id: String,
    number: i64,
    token: String,
}

impl Api {
    fn call(&self, method: Method, path: &str) -> Call<'_> {
        Call {
            api: self,
            request: self.client.request(method, format!("{}{path}", self.base)),
        }
    }

    fn get(&self, path: &str) -> Call<'_> {
        self.call(Method::GET, path)
    }

    fn post(&self, path: &str) -> Call<'_> {
        self.call(Method::POST, path)
    }

    fn public(&self, store: usize, path: &str) -> String {
        format!("/api/v1/public/stores/{}{path}", self.fixture.slug(store))
    }

    fn owner(&self, store: usize) -> usize {
        if store == A { OWNER } else { ROLES.len() }
    }

    async fn read(&self, path: &str) -> TestResult<Value> {
        let reply = self.get(path).staff(OWNER).send().await?;
        expect(&reply, StatusCode::OK, path)?;
        ensure(reply.cache_control == "no-store", "admin no-store")?;
        Ok(reply.body)
    }

    async fn detail(&self, id: &str) -> TestResult<Value> {
        self.read(&order_path(id, "")).await
    }

    async fn confirm(&self, id: &str) -> TestResult<Reply> {
        self.post(&order_path(id, "/confirm"))
            .staff(OWNER)
            .send()
            .await
    }

    async fn confirmed(&self, id: &str) -> TestResult<Value> {
        let reply = self.confirm(id).await?;
        expect(&reply, StatusCode::OK, "confirm")?;
        Ok(reply.body)
    }

    async fn cancel(&self, id: &str, body: Value) -> TestResult<Reply> {
        self.post(&order_path(id, "/cancel"))
            .staff(OWNER)
            .json(&body)
            .send()
            .await
    }

    async fn ship(&self, id: &str, key: &str, body: Value) -> TestResult<Reply> {
        self.post(&order_path(id, "/shipment"))
            .staff(OWNER)
            .key(key)
            .json(&body)
            .send()
            .await
    }

    async fn track(&self, id: &str, key: &str, body: Value) -> TestResult<Reply> {
        self.post(&order_path(id, "/shipment/events"))
            .staff(OWNER)
            .key(key)
            .json(&body)
            .send()
            .await
    }

    async fn seed(&self, store: usize, price: &str, stock: i64) -> TestResult<Seed> {
        let tenant = self.fixture.tenants[store];
        let (product, variant) = (Uuid::new_v4(), Uuid::new_v4());
        sqlx::query(
            "INSERT INTO catalog_products (id, tenant_id, name, slug, status, price) \
             VALUES ($1, $2, 'Camiseta', $3, 'active', $4::numeric)",
        )
        .bind(product)
        .bind(tenant)
        .bind(format!("camiseta-{}", product.simple()))
        .bind(price)
        .execute(&self.database)
        .await?;
        sqlx::query(
            "INSERT INTO storefront_product_publications \
             (tenant_id, product_id, published_by_user_id) VALUES ($1, $2, $3)",
        )
        .bind(tenant)
        .bind(product)
        .bind(self.fixture.users[self.owner(store)])
        .execute(&self.database)
        .await?;
        sqlx::query(
            "INSERT INTO catalog_variants \
             (id, tenant_id, product_id, sku, option_signature, name) \
             VALUES ($1, $2, $3, $4, $4, 'P')",
        )
        .bind(variant)
        .bind(tenant)
        .bind(product)
        .bind(format!("SKU-{}", variant.simple()))
        .execute(&self.database)
        .await?;
        sqlx::query(
            "INSERT INTO catalog_variant_options \
             (tenant_id, product_id, variant_id, option_name, option_name_key, option_value, \
              option_value_key) \
             VALUES ($1, $2, $3, 'Tamanho', 'tamanho', 'P', 'p')",
        )
        .bind(tenant)
        .bind(product)
        .bind(variant)
        .execute(&self.database)
        .await?;
        self.set_stock(store, variant, stock).await?;
        Ok(Seed { product, variant })
    }

    async fn set_labor_cost(&self, seed: Seed, cost: &str) -> TestResult<()> {
        sqlx::query("UPDATE catalog_variants SET labor_cost = $2::numeric WHERE id = $1")
            .bind(seed.variant)
            .bind(cost)
            .execute(&self.database)
            .await?;
        Ok(())
    }

    async fn set_stock(&self, store: usize, variant: Uuid, stock: i64) -> TestResult<()> {
        sqlx::query(
            "INSERT INTO inventory_stock_balances (tenant_id, location_id, variant_id, quantity) \
             SELECT tenant_id, id, $2, $3 FROM inventory_locations WHERE tenant_id = $1 \
             ON CONFLICT (tenant_id, location_id, variant_id) DO UPDATE SET quantity = $3",
        )
        .bind(self.fixture.tenants[store])
        .bind(variant)
        .bind(stock)
        .execute(&self.database)
        .await?;
        Ok(())
    }

    async fn stock(&self, variant: Uuid) -> TestResult<i64> {
        self.scalar(
            "SELECT COALESCE(SUM(quantity), 0)::bigint FROM inventory_stock_balances \
             WHERE variant_id = $1",
            variant,
        )
        .await
    }

    /// Uma contagem com um único parâmetro UUID.
    async fn scalar(&self, query: &'static str, id: Uuid) -> TestResult<i64> {
        Ok(sqlx::query_scalar(query)
            .bind(id)
            .fetch_one(&self.database)
            .await?)
    }

    async fn audits(&self, action: &str, order: &str) -> TestResult<i64> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM audit_events \
             WHERE action = $1 AND entity_type = 'order' AND entity_id = $2::uuid",
        )
        .bind(action)
        .bind(order)
        .fetch_one(&self.database)
        .await?)
    }

    async fn active_reservations(&self, order: &str) -> TestResult<i64> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM inventory_stock_reservations \
             WHERE reference_id = $1::uuid AND released_at IS NULL",
        )
        .bind(order)
        .fetch_one(&self.database)
        .await?)
    }

    async fn sale_movements(&self, order: &str) -> TestResult<i64> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM inventory_stock_movements \
             WHERE reference_type = 'sales_order' AND reference_id = $1::uuid",
        )
        .bind(order)
        .fetch_one(&self.database)
        .await?)
    }

    /// Carrinho cotado; `session` é a do consumidor, sem ela o carrinho é de convidado.
    async fn try_checkout(
        &self,
        store: usize,
        items: &[(Seed, u32)],
        session: Option<&str>,
        coupon: Option<&str>,
    ) -> TestResult<Reply> {
        let cart_path = self.public(store, "/cart");
        let mut call = self.post(&cart_path);
        if let Some(session) = session {
            call = call.bearer(session);
        }
        let cart = call.send().await?;
        ensure(cart.status.is_success(), cart.text.clone())?;
        let cart_token = match session {
            Some(_) => None,
            None => Some(text(&cart.body["cart_token"])?),
        };
        let owned = |method: Method, path: &str| {
            let call = self.call(method, &self.public(store, path));
            match (session, &cart_token) {
                (Some(session), _) => call.bearer(session),
                (None, Some(token)) => call.header("X-Cart-Token", token),
                (None, None) => call,
            }
        };
        for (seed, quantity) in items {
            let added = owned(Method::POST, "/cart/items")
                .json(&json!({
                    "product_id": seed.product,
                    "variant_id": seed.variant,
                    "quantity": quantity
                }))
                .send()
                .await?;
            expect(&added, StatusCode::OK, "add item")?;
        }
        if let Some(code) = coupon {
            let applied = owned(Method::PUT, "/cart/coupon")
                .json(&json!({"code": code}))
                .send()
                .await?;
            expect(&applied, StatusCode::OK, "coupon")?;
        }
        let quote = owned(Method::POST, "/cart/shipping-quote")
            .json(&json!({"postal_code": "01310100"}))
            .send()
            .await?;
        expect(&quote, StatusCode::CREATED, "quote")?;
        let heights: Vec<Value> = items
            .iter()
            .map(|(seed, _)| json!({"variant_id": seed.variant, "height_cm": 172}))
            .collect();
        let mut body = json!({
            "shipping_address": {
                "recipient_name": "Recebedora Unica",
                "postal_code": "01310-100",
                "street": "Avenida Sigilosa",
                "number": "1000",
                "district": "Bela Vista",
                "city": "São Paulo",
                "state": "SP",
                "country": "BR"
            },
            "shipping_quote_id": quote.body["quote_id"],
            "shipping_method_code": "1",
            "items": heights
        });
        if session.is_none() {
            body["contact"] = json!({
                "name": "Compradora Unica",
                "email": "compradora.unica@example.com",
                "phone": "+55 11 91234-5678"
            });
        }
        owned(Method::POST, "/checkout")
            .key(&Uuid::new_v4().to_string())
            .json(&body)
            .send()
            .await
    }

    async fn place_as(
        &self,
        store: usize,
        items: &[(Seed, u32)],
        session: Option<&str>,
        coupon: Option<&str>,
    ) -> TestResult<Placed> {
        let reply = self.try_checkout(store, items, session, coupon).await?;
        expect(&reply, StatusCode::CREATED, "checkout")?;
        Ok(Placed {
            id: text(&reply.body["order"]["id"])?,
            number: reply.body["order"]["number"].as_i64().ok_or("number")?,
            token: reply.body["order_access_token"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        })
    }

    async fn place(&self, items: &[(Seed, u32)]) -> TestResult<Placed> {
        self.place_as(A, items, None, None).await
    }

    async fn public_order(&self, order: &Placed) -> TestResult<Reply> {
        self.get(&self.public(A, &format!("/orders/{}", order.id)))
            .header("X-Order-Token", &order.token)
            .send()
            .await
    }

    async fn public_cancel(&self, order: &Placed) -> TestResult<Reply> {
        self.post(&self.public(A, &format!("/orders/{}/cancel", order.id)))
            .header("X-Order-Token", &order.token)
            .send()
            .await
    }

    /// Consumidor registrado na loja A: sessão.
    async fn consumer(&self) -> TestResult<String> {
        let reply = self
            .post(&self.public(A, "/account/register"))
            .json(&json!({
                "name": "Ana Conta",
                "email": format!("orders-{}@example.test", Uuid::new_v4().simple()),
                "password": PASSWORD
            }))
            .send()
            .await?;
        expect(&reply, StatusCode::CREATED, "register")?;
        text(&reply.body["session"]["access_token"])
    }

    async fn notifications(&self, user: usize) -> TestResult<Vec<Value>> {
        let reply = self
            .get("/api/v1/admin/notifications?limit=100")
            .staff(user)
            .send()
            .await?;
        expect(&reply, StatusCode::OK, "notifications")?;
        Ok(reply.body.as_array().ok_or("array")?.clone())
    }

    /// Fixa a criação (e o prazo, em quem ainda o tem) de um pedido.
    async fn created_at(&self, order: &str, instant: &str) -> TestResult<()> {
        sqlx::query(
            "UPDATE sales_orders SET created_at = $2::timestamptz, \
             expires_at = CASE WHEN expires_at IS NULL THEN NULL \
                 ELSE TIMESTAMPTZ '2100-01-01T00:00:00Z' END \
             WHERE id = $1::uuid",
        )
        .bind(order)
        .bind(instant)
        .execute(&self.database)
        .await?;
        Ok(())
    }

    /// Vence o prazo sem que nada o grave como expirado.
    async fn lapse(&self, order: &str) -> TestResult<()> {
        sqlx::query(
            "UPDATE sales_orders SET created_at = now() - INTERVAL '73 hours', \
             expires_at = now() - INTERVAL '1 hour' WHERE id = $1::uuid",
        )
        .bind(order)
        .execute(&self.database)
        .await?;
        Ok(())
    }

    async fn stored_status(&self, order: &str) -> TestResult<String> {
        Ok(
            sqlx::query_scalar("SELECT status FROM sales_orders WHERE id = $1::uuid")
                .bind(order)
                .fetch_one(&self.database)
                .await?,
        )
    }
}

async fn prepare(api: &mut Api) -> TestResult<()> {
    for user in 0..api.fixture.users.len() {
        let login = api
            .post("/api/v1/auth/login")
            .json(&json!({"email": api.fixture.email(user), "password": PASSWORD}))
            .send()
            .await?;
        expect(&login, StatusCode::OK, "login")?;
        let token = text(&login.body["access_token"])?;
        let store = if user < ROLES.len() { A } else { B };
        let selected = api
            .call(Method::PUT, "/api/v1/identity/tenant")
            .bearer(&token)
            .json(&json!({"tenant_id": api.fixture.tenants[store]}))
            .send()
            .await?;
        expect(&selected, StatusCode::OK, "select tenant")?;
        api.staff.push(token);
    }
    for store in [A, B] {
        let owner = api.owner(store);
        let storefront = api
            .call(Method::PUT, "/api/v1/admin/storefront/settings")
            .staff(owner)
            .json(&json!({"is_open": true, "timezone": "America/Sao_Paulo"}))
            .send()
            .await?;
        expect(&storefront, StatusCode::OK, "storefront settings")?;
        let shipping = api
            .call(Method::PUT, "/api/v1/admin/shipping/settings")
            .staff(owner)
            .json(&json!({
                "preparation_days": 2,
                "regions": [{
                    "name": "Capital SP",
                    "postal_code_start": "01000000",
                    "postal_code_end": "01999999",
                    "methods": [{
                        "name": "Padrão",
                        "fee": {"amount": "15.00", "currency": "BRL"},
                        "transit_min_days": 2,
                        "transit_max_days": 4
                    }]
                }]
            }))
            .send()
            .await?;
        expect(&shipping, StatusCode::OK, "shipping settings")?;
    }
    Ok(())
}

/// Sobe a aplicação com as lojas A e B, executa o fluxo e remove tudo, mesmo na falha.
async fn with_api<F>(flow: F)
where
    F: AsyncFnOnce(&Api) -> TestResult<()>,
{
    logs();
    let url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|error| panic!("test database migrations must apply: {error}"));
    let fixture = Fixture::new();
    let mut api = Api {
        base: String::new(),
        client: Client::new(),
        database: database.clone(),
        fixture,
        staff: Vec::new(),
    };
    let result: TestResult<()> = async {
        insert_fixture(&database, &api.fixture).await?;
        let mut config = AppConfig::from_env()?;
        // Todas as requisições saem de 127.0.0.1; o limite por IP é coberto em rate_limit_api.
        config.auth_rate_limit_per_minute = 100_000;
        config.store_read_rate_limit_per_minute = 100_000;
        config.store_write_rate_limit_per_minute = 100_000;
        let app = build_app(config).await?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        api.base = format!("http://{}", listener.local_addr()?);
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
        });
        let result = async {
            prepare(&mut api).await?;
            flow(&api).await
        }
        .await;
        server.abort();
        let _ = server.await;
        result
    }
    .await;
    let cleanup = cleanup_fixture(&database, &api.fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("order fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("order administration flow failed: {error}"));
}

fn ids(list: &Value) -> Vec<String> {
    list["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["id"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn keys(value: &Value) -> Vec<&str> {
    value
        .as_object()
        .map(|object| object.keys().map(String::as_str).collect())
        .unwrap_or_default()
}

// --- US1: consulta ---

#[tokio::test]
async fn staff_list_filter_and_open_the_orders_of_their_store_only() {
    with_api(async |api| {
        let shirt = api.seed(A, "50.00", 50).await?;
        let session = api.consumer().await?;
        let waiting = api.place(&[(shirt, 2)]).await?;
        let confirmed = api.place_as(A, &[(shirt, 1)], Some(&session), None).await?;
        api.confirmed(&confirmed.id).await?;
        let cancelled = api.place(&[(shirt, 1)]).await?;
        expect(
            &api.cancel(&cancelled.id, json!({"reason": "out_of_stock"}))
                .await?,
            StatusCode::OK,
            "cancel",
        )?;
        let lapsed = api.place(&[(shirt, 1)]).await?;
        api.lapse(&lapsed.id).await?;
        // 23h30 do dia 1º e 00h30 do dia 2 em São Paulo.
        api.created_at(&waiting.id, "2025-03-02T02:30:00Z").await?;
        api.created_at(&confirmed.id, "2025-03-02T03:30:00Z")
            .await?;
        api.created_at(&cancelled.id, "2025-03-05T12:00:00Z")
            .await?;

        let list = async |query: &str| -> TestResult<Vec<String>> {
            Ok(ids(&api
                .read(&format!("/api/v1/admin/orders{query}"))
                .await?))
        };
        let all = list("").await?;
        ensure(
            all == [
                lapsed.id.clone(),
                cancelled.id.clone(),
                confirmed.id.clone(),
                waiting.id.clone(),
            ],
            format!("newest first: {all:?}"),
        )?;
        for (query, expected) in [
            ("?status=awaiting_payment", vec![&waiting]),
            ("?status=confirmed", vec![&confirmed]),
            ("?status=cancelled", vec![&cancelled]),
            ("?status=expired", vec![&lapsed]),
            ("?fulfillment_status=shipped", vec![]),
            ("?created_to=2025-03-01", vec![&waiting]),
            (
                "?created_from=2025-03-02&created_to=2025-03-02",
                vec![&confirmed],
            ),
            (
                "?created_to=2025-03-05&status=confirmed&fulfillment_status=unfulfilled",
                vec![&confirmed],
            ),
            ("?limit=2&offset=1", vec![&cancelled, &confirmed]),
            ("?offset=4", vec![]),
        ] {
            let expected: Vec<String> = expected.iter().map(|order| order.id.clone()).collect();
            let found = list(query).await?;
            ensure(found == expected, format!("{query}: {found:?}"))?;
        }
        ensure(
            list(&format!("?number={}", confirmed.number)).await? == [confirmed.id.clone()],
            "by number",
        )?;
        // Ler a lista não grava a expiração.
        ensure(
            api.stored_status(&lapsed.id).await? == "awaiting_payment",
            "the list does not write",
        )?;

        let page = api.read("/api/v1/admin/orders?status=confirmed").await?;
        let summary = &page["items"][0];
        ensure(page["limit"] == 50 && page["offset"] == 0, "default page")?;
        let mut names = keys(summary);
        names.sort_unstable();
        ensure(
            names
                == [
                    "contact_name",
                    "created_at",
                    "currency",
                    "customer_id",
                    "expires_at",
                    "fulfillment_status",
                    "id",
                    "item_count",
                    "number",
                    "payment_status",
                    "status",
                    "total",
                ],
            format!("summary fields {names:?}"),
        )?;
        ensure(
            summary["payment_status"] == "pending"
                && summary["expires_at"].is_null()
                && summary["item_count"] == 1
                && summary["total"] == "65.00",
            summary.to_string(),
        )?;
        let customer = text(&summary["customer_id"])?;
        ensure(
            list(&format!("?customer_id={customer}")).await? == [confirmed.id.clone()],
            "by customer",
        )?;

        let detail = api.detail(&waiting.id).await?;
        for field in [
            "id",
            "number",
            "status",
            "payment_status",
            "created_at",
            "expires_at",
            "cancelled_at",
            "cancel_reason",
            "cancel_note",
            "currency",
            "items",
            "subtotal",
            "discount",
            "shipping_fee",
            "total",
            "coupon",
            "shipping",
            "contact",
            "shipping_address",
            "customer_id",
            "confirmed_at",
            "fulfillment_status",
            "shipment",
        ] {
            ensure(keys(&detail).contains(&field), format!("missing {field}"))?;
        }
        ensure(
            detail["contact"]["email"] == "compradora.unica@example.com"
                && detail["shipping_address"]["street"] == "Avenida Sigilosa"
                && detail["items"][0]["quantity"] == 2
                && detail["total"] == "115.00"
                && detail["shipment"].is_null(),
            detail.to_string(),
        )?;
        let everything = format!("{detail}{page}");
        for forbidden in [
            "token",
            "hash",
            "password",
            "idempotency",
            "account",
            "cost",
        ] {
            ensure(
                !everything.contains(forbidden),
                format!("leaked {forbidden}"),
            )?;
        }
        // Abrir o vencido grava a expiração.
        ensure(
            api.detail(&lapsed.id).await?["status"] == "expired",
            "expired",
        )?;
        ensure(api.stored_status(&lapsed.id).await? == "expired", "written")?;

        for query in [
            "?status=paid",
            "?fulfillment_status=none",
            "?created_from=2025-13-01",
            "?created_from=2025-03-02&created_to=2025-03-01",
            "?number=0",
            "?customer_id=abc",
            "?limit=0",
            "?limit=101",
            "?limit=x",
            "?offset=10001",
        ] {
            let reply = api
                .get(&format!("/api/v1/admin/orders{query}"))
                .staff(OWNER)
                .send()
                .await?;
            expect(&reply, StatusCode::UNPROCESSABLE_ENTITY, query)?;
        }

        let paths = [
            "/api/v1/admin/orders".to_owned(),
            order_path(&waiting.id, ""),
        ];
        for path in &paths {
            let anonymous = api.get(path).send().await?;
            expect(&anonymous, StatusCode::UNAUTHORIZED, path)?;
            ensure(anonymous.cache_control == "no-store", "401 no-store")?;
            expect(
                &api.get(path).bearer(&session).send().await?,
                StatusCode::UNAUTHORIZED,
                "consumer session",
            )?;
            expect(
                &api.get(path).staff(CATALOG_MANAGER).send().await?,
                StatusCode::FORBIDDEN,
                path,
            )?;
            for user in [ADMINISTRATOR, CUSTOMER_MANAGER, AUDITOR] {
                expect(
                    &api.get(path).staff(user).send().await?,
                    StatusCode::OK,
                    path,
                )?;
            }
        }

        // Outra loja e inexistente respondem igual.
        let other = api.owner(B);
        let mut answers = Vec::new();
        for id in [
            waiting.id.clone(),
            Uuid::new_v4().to_string(),
            "nope".to_owned(),
        ] {
            let reply = api.get(&order_path(&id, "")).staff(other).send().await?;
            expect(&reply, StatusCode::NOT_FOUND, "other store")?;
            answers.push((
                reply.body["error"]["code"].clone(),
                reply.body["error"]["message"].clone(),
            ));
        }
        ensure(
            answers.windows(2).all(|pair| pair[0] == pair[1]),
            "same 404",
        )?;
        let empty = api.get("/api/v1/admin/orders").staff(other).send().await?;
        ensure(ids(&empty.body).is_empty(), "nothing of store A")?;
        for suffix in ["/confirm", "/cancel", "/shipment", "/shipment/events"] {
            let reply = api
                .post(&order_path(&waiting.id, suffix))
                .staff(other)
                .key(&Uuid::new_v4().to_string())
                .json(&match suffix {
                    "/cancel" => json!({"reason": "out_of_stock"}),
                    "/shipment/events" => json!({"kind": "in_transit", "occurred_at": now()?}),
                    _ => json!({}),
                })
                .send()
                .await?;
            expect(&reply, StatusCode::NOT_FOUND, suffix)?;
        }
        ensure(
            api.stored_status(&waiting.id).await? == "awaiting_payment",
            "untouched",
        )
    })
    .await;
}

// --- US2: confirmar e cancelar ---

#[tokio::test]
async fn the_store_confirms_and_cancels_without_claiming_payment() {
    with_api(async |api| {
        let tenant = api.fixture.tenants[A];
        let shirt = api.seed(A, "50.00", 2).await?;
        let coupon = api
            .post("/api/v1/admin/coupons")
            .staff(OWNER)
            .json(&json!({
                "code": "DEZ", "discount_type": "percentage",
                "discount_value": "10", "status": "active"
            }))
            .send()
            .await?;
        expect(&coupon, StatusCode::CREATED, "coupon")?;
        let kept = api.place(&[(shirt, 1)]).await?;
        let dropped = api.place_as(A, &[(shirt, 1)], None, Some("DEZ")).await?;

        let first = api.confirmed(&kept.id).await?;
        ensure(
            first["status"] == "confirmed"
                && first["payment_status"] == "pending"
                && first["expires_at"].is_null()
                && first["confirmed_at"].is_string(),
            first.to_string(),
        )?;
        ensure(api.confirmed(&kept.id).await? == first, "repetition")?;
        ensure(
            api.audits("sales.order.confirmed", &kept.id).await? == 1,
            "one audit",
        )?;
        // A reserva continua valendo muito depois das 72 horas.
        let inventory = PgInventoryRepository::new(api.database.clone());
        let later = now()? + 30 * 24 * 3600;
        let free = inventory
            .sufficient_variants(TenantId(tenant), &[(shirt.variant, 2)], later)
            .await?;
        ensure(free.is_empty(), "the confirmed reservation is kept")?;

        for (body, operation) in [
            (json!({}), "no reason"),
            (json!({"reason": "expired"}), "consumer reason"),
            (json!({"reason": "other"}), "note required"),
            (json!({"reason": "other", "note": "  "}), "blank note"),
            (
                json!({"reason": "out_of_stock", "extra": 1}),
                "unknown field",
            ),
        ] {
            expect(
                &api.cancel(&dropped.id, body).await?,
                StatusCode::UNPROCESSABLE_ENTITY,
                operation,
            )?;
        }
        let note = "observacao-sigilosa";
        let cancelled = api
            .cancel(&dropped.id, json!({"reason": "other", "note": note}))
            .await?;
        expect(&cancelled, StatusCode::OK, "cancel")?;
        ensure(
            cancelled.body["status"] == "cancelled"
                && cancelled.body["cancel_reason"] == "other"
                && cancelled.body["cancel_note"] == note,
            cancelled.text.clone(),
        )?;
        let again = api
            .cancel(&dropped.id, json!({"reason": "suspected_fraud"}))
            .await?;
        expect(&again, StatusCode::OK, "repeat cancel")?;
        ensure(again.body == cancelled.body, "the original cancellation")?;
        ensure(
            api.audits("sales.order.cancelled", &dropped.id).await? == 1,
            "one",
        )?;
        ensure(
            api.active_reservations(&dropped.id).await? == 0,
            "stock back",
        )?;
        let redemptions = api
            .scalar(
                "SELECT count(*) FROM promotions_coupon_redemptions \
                 WHERE tenant_id = $1 AND released_at IS NULL",
                tenant,
            )
            .await?;
        ensure(redemptions == 0, "coupon back")?;
        refused(
            &api.confirm(&dropped.id).await?,
            StatusCode::CONFLICT,
            "order_transition_not_allowed",
            "confirm cancelled",
        )?;

        // Confirmado também pode ser cancelado pela loja.
        let reply = api
            .cancel(&kept.id, json!({"reason": "payment_not_received"}))
            .await?;
        expect(&reply, StatusCode::OK, "cancel confirmed")?;
        ensure(api.active_reservations(&kept.id).await? == 0, "stock back")?;

        let late = api.place(&[(shirt, 1)]).await?;
        api.lapse(&late.id).await?;
        refused(
            &api.confirm(&late.id).await?,
            StatusCode::CONFLICT,
            "order_transition_not_allowed",
            "confirm lapsed",
        )?;
        refused(
            &api.cancel(&late.id, json!({"reason": "out_of_stock"}))
                .await?,
            StatusCode::CONFLICT,
            "order_transition_not_allowed",
            "cancel lapsed",
        )?;

        let fresh = api.place(&[(shirt, 1)]).await?;
        for user in [AUDITOR, CATALOG_MANAGER] {
            for suffix in ["/confirm", "/cancel", "/shipment", "/shipment/events"] {
                // Corpo inválido não revela nada a quem não pode operar.
                let reply = api
                    .post(&order_path(&fresh.id, suffix))
                    .staff(user)
                    .key(&Uuid::new_v4().to_string())
                    .json(&json!({"unknown": true}))
                    .send()
                    .await?;
                expect(&reply, StatusCode::FORBIDDEN, suffix)?;
            }
        }
        expect(
            &api.post(&order_path(&fresh.id, "/confirm")).send().await?,
            StatusCode::UNAUTHORIZED,
            "anonymous",
        )?;
        for user in [ADMINISTRATOR, CUSTOMER_MANAGER] {
            let reply = api
                .post(&order_path(&fresh.id, "/confirm"))
                .staff(user)
                .send()
                .await?;
            expect(&reply, StatusCode::OK, "operator")?;
        }

        for action in ["sales.order.confirmed", "sales.order.cancelled"] {
            let reply = api
                .get(&format!("/api/v1/admin/audit/events?action={action}"))
                .staff(OWNER)
                .send()
                .await?;
            expect(&reply, StatusCode::OK, "audit filter")?;
            ensure(reply.text.contains(action), reply.text.clone())?;
            for personal in ["Compradora", "example.com", "Sigilosa", note] {
                ensure(!reply.text.contains(personal), "personal data in audit")?;
            }
        }
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn concurrent_confirmations_and_cancellations_have_one_winner() {
    with_api(async |api| {
        let shirt = api.seed(A, "50.00", 10).await?;
        let confirmed = api.place(&[(shirt, 1)]).await?;
        let contested = api.place(&[(shirt, 1)]).await?;
        let send = |id: &str, suffix: &str| {
            let call = api.post(&order_path(id, suffix)).staff(OWNER);
            let call = if suffix == "/cancel" {
                call.json(&json!({"reason": "customer_request"}))
            } else {
                call
            };
            call.request
        };
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..20 {
            tasks.spawn(reply(send(&confirmed.id, "/confirm")));
        }
        while let Some(result) = tasks.join_next().await {
            expect(&result??, StatusCode::OK, "concurrent confirm")?;
        }
        ensure(
            api.audits("sales.order.confirmed", &confirmed.id).await? == 1,
            "one",
        )?;

        for turn in 0..20 {
            let suffix = if turn % 2 == 0 { "/confirm" } else { "/cancel" };
            tasks.spawn(reply(send(&contested.id, suffix)));
        }
        while let Some(result) = tasks.join_next().await {
            let result = result??;
            ensure(
                result.status == StatusCode::OK || result.status == StatusCode::CONFLICT,
                result.text,
            )?;
        }
        ensure(
            api.stored_status(&contested.id).await? == "cancelled",
            "cancel stands",
        )?;
        ensure(
            api.audits("sales.order.cancelled", &contested.id).await? == 1,
            "once",
        )?;
        ensure(
            api.audits("sales.order.confirmed", &contested.id).await? <= 1,
            "once",
        )?;
        ensure(
            api.active_reservations(&contested.id).await? == 0,
            "released",
        )
    })
    .await;
}

// --- US3: expedição e rastreio ---

#[tokio::test]
async fn shipping_writes_stock_off_once_and_keeps_an_immutable_history() {
    with_api(async |api| {
        let shirt = api.seed(A, "50.00", 10).await?;
        let hat = api.seed(A, "30.00", 5).await?;
        let order = api.place(&[(shirt, 2), (hat, 1)]).await?;
        let key = Uuid::new_v4().to_string();
        refused(
            &api.ship(&order.id, &key, json!({})).await?,
            StatusCode::CONFLICT,
            "order_transition_not_allowed",
            "not confirmed",
        )?;
        let confirmed = api.confirmed(&order.id).await?;
        let confirmed_at: i64 =
            sqlx::query_scalar("SELECT floor(extract(epoch FROM $1::timestamptz))::bigint")
                .bind(text(&confirmed["confirmed_at"])?)
                .fetch_one(&api.database)
                .await?;
        // O aviso de estoque baixo acompanha a baixa física.
        sqlx::query(
            "INSERT INTO inventory_variant_low_stock_thresholds \
             (tenant_id, variant_id, threshold_quantity) VALUES ($1, $2, 4)",
        )
        .bind(api.fixture.tenants[A])
        .bind(hat.variant)
        .execute(&api.database)
        .await?;

        // Saldo físico insuficiente num item: nenhuma baixa.
        api.set_stock(A, hat.variant, 0).await?;
        refused(
            &api.ship(&order.id, &key, json!({})).await?,
            StatusCode::CONFLICT,
            "insufficient_stock",
            "insufficient",
        )?;
        ensure(
            api.stock(shirt.variant).await? == 10 && api.sale_movements(&order.id).await? == 0,
            "nothing was written off",
        )?;
        api.set_stock(A, hat.variant, 5).await?;

        for (body, operation) in [
            (json!({"shipped_at": now()? + 3600}), "future"),
            (
                json!({"shipped_at": confirmed_at - 60}),
                "before confirmation",
            ),
            (json!({"carrier": " "}), "blank carrier"),
            (json!({"unknown": 1}), "unknown field"),
        ] {
            expect(
                &api.ship(&order.id, &key, body).await?,
                StatusCode::UNPROCESSABLE_ENTITY,
                operation,
            )?;
        }
        let without_key = api
            .post(&order_path(&order.id, "/shipment"))
            .staff(OWNER)
            .json(&json!({}))
            .send()
            .await?;
        expect(&without_key, StatusCode::UNPROCESSABLE_ENTITY, "no key")?;
        ensure(
            api.detail(&order.id).await?["shipment"].is_null()
                && api.sale_movements(&order.id).await? == 0,
            "refusals leave no trace",
        )?;

        let body = json!({"carrier": "Correios", "tracking_code": "BR-SIGILO-123"});
        let shipped = api.ship(&order.id, &key, body.clone()).await?;
        expect(&shipped, StatusCode::CREATED, "ship")?;
        ensure(
            shipped.cache_control == "no-store"
                && shipped.body["status"] == "shipped"
                && shipped.body["events"].as_array().map(Vec::len) == Some(1),
            shipped.text.clone(),
        )?;
        ensure(
            api.stock(shirt.variant).await? == 8 && api.stock(hat.variant).await? == 4,
            "physical stock",
        )?;
        ensure(
            api.sale_movements(&order.id).await? == 2,
            "one movement per item",
        )?;
        ensure(api.active_reservations(&order.id).await? == 0, "fulfilled")?;
        let fulfilled: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM inventory_stock_reservations \
             WHERE reference_id = $1::uuid AND release_reason = 'fulfilled'",
        )
        .bind(&order.id)
        .fetch_one(&api.database)
        .await?;
        ensure(fulfilled == 2, "reason of release")?;
        // O disponível não muda: a reserva virou baixa.
        let inventory = PgInventoryRepository::new(api.database.clone());
        let tenant = TenantId(api.fixture.tenants[A]);
        ensure(
            inventory
                .sufficient_variants(tenant, &[(shirt.variant, 8)], now()?)
                .await?
                .contains(&shirt.variant),
            "available stays",
        )?;
        let movements = api
            .read(&format!(
                "/api/v1/admin/inventory/variants/{}/movements",
                shirt.variant
            ))
            .await?;
        ensure(
            movements.to_string().contains(&order.id)
                && movements.to_string().contains("\"sale\"")
                && movements.to_string().contains("\"sales_order\""),
            movements.to_string(),
        )?;
        let low = api
            .notifications(OWNER)
            .await?
            .iter()
            .filter(|notice| {
                notice["event_type"]
                    .as_str()
                    .is_some_and(|kind| kind.contains("low_stock"))
            })
            .count();
        ensure(low == 1, format!("low stock notices {low}"))?;
        ensure(
            api.audits("sales.order.shipped", &order.id).await? == 1,
            "audit",
        )?;
        ensure(
            api.detail(&order.id).await?["fulfillment_status"] == "shipped",
            "projection",
        )?;

        let replay = api.ship(&order.id, &key, body.clone()).await?;
        expect(&replay, StatusCode::OK, "replay")?;
        ensure(replay.body == shipped.body, "same shipment")?;
        refused(
            &api.ship(&order.id, &key, json!({"carrier": "Outra"}))
                .await?,
            StatusCode::CONFLICT,
            "idempotency_key_conflict",
            "same key, other body",
        )?;
        refused(
            &api.ship(&order.id, &Uuid::new_v4().to_string(), body)
                .await?,
            StatusCode::CONFLICT,
            "order_transition_not_allowed",
            "already shipped",
        )?;
        ensure(
            api.sale_movements(&order.id).await? == 2,
            "written off once",
        )?;
        refused(
            &api.cancel(&order.id, json!({"reason": "out_of_stock"}))
                .await?,
            StatusCode::CONFLICT,
            "order_transition_not_allowed",
            "cancel after shipping",
        )?;

        let event = |kind: &str, extra: Value| -> TestResult<Value> {
            let mut body = json!({"kind": kind, "occurred_at": now()?});
            if let (Some(body), Value::Object(extra)) = (body.as_object_mut(), extra) {
                body.extend(extra);
            }
            Ok(body)
        };
        let first_key = Uuid::new_v4().to_string();
        let in_transit = event("in_transit", json!({"description": "Saiu do centro"}))?;
        let added = api.track(&order.id, &first_key, in_transit.clone()).await?;
        expect(&added, StatusCode::CREATED, "in transit")?;
        ensure(added.body["status"] == "in_transit", added.text.clone())?;
        let replay = api.track(&order.id, &first_key, in_transit).await?;
        expect(&replay, StatusCode::OK, "event replay")?;
        ensure(replay.body == added.body, "same history")?;
        refused(
            &api.track(&order.id, &first_key, event("returned", json!({}))?)
                .await?,
            StatusCode::CONFLICT,
            "idempotency_key_conflict",
            "event key conflict",
        )?;
        for (body, operation) in [
            (event("shipped", json!({}))?, "shipped again"),
            (event("info_corrected", json!({}))?, "empty correction"),
            (
                event("in_transit", json!({"carrier": "X"}))?,
                "carrier outside correction",
            ),
            (json!({"kind": "in_transit"}), "no instant"),
            (
                json!({"kind": "in_transit", "occurred_at": now()? + 3600}),
                "future",
            ),
            (
                json!({"kind": "in_transit", "occurred_at": confirmed_at - 60}),
                "backwards",
            ),
        ] {
            expect(
                &api.track(&order.id, &Uuid::new_v4().to_string(), body)
                    .await?,
                StatusCode::UNPROCESSABLE_ENTITY,
                operation,
            )?;
        }
        let mut history = added.body["events"].clone();
        for (kind, extra, status) in [
            ("out_for_delivery", json!({}), "out_for_delivery"),
            ("delivery_failed", json!({}), "delivery_failed"),
            (
                "info_corrected",
                json!({"tracking_code": "BR-NOVO-9"}),
                "delivery_failed",
            ),
            ("delivered", json!({}), "delivered"),
        ] {
            let reply = api
                .track(&order.id, &Uuid::new_v4().to_string(), event(kind, extra)?)
                .await?;
            expect(&reply, StatusCode::CREATED, kind)?;
            ensure(reply.body["status"] == status, reply.text.clone())?;
            let events = reply.body["events"].as_array().ok_or("events")?;
            let previous = history.as_array().ok_or("history")?;
            ensure(events.starts_with(previous), "earlier events are unchanged")?;
            history = reply.body["events"].clone();
        }
        // Um registro de auditoria por acontecimento aceito; repetições não contam.
        ensure(
            api.audits("sales.order.tracking_added", &order.id).await? == 5,
            "audited events",
        )?;
        let detail = api.detail(&order.id).await?;
        ensure(
            detail["fulfillment_status"] == "delivered"
                && detail["shipment"]["carrier"] == "Correios"
                && detail["shipment"]["tracking_code"] == "BR-NOVO-9"
                && detail["shipment"]["events"][0]["tracking_code"] == "BR-SIGILO-123"
                && detail["shipment"]["events"][0]["actor_user_id"]
                    == api.fixture.users[OWNER].to_string(),
            detail.to_string(),
        )?;
        refused(
            &api.track(
                &order.id,
                &Uuid::new_v4().to_string(),
                event("returned", json!({}))?,
            )
            .await?,
            StatusCode::CONFLICT,
            "shipment_closed",
            "after delivery",
        )?;
        // A repetição continua respondendo com a expedição encerrada.
        expect(
            &api.ship(
                &order.id,
                &key,
                json!({"carrier": "Correios", "tracking_code": "BR-SIGILO-123"}),
            )
            .await?,
            StatusCode::OK,
            "replay after closing",
        )?;
        let delivered = api
            .read("/api/v1/admin/orders?fulfillment_status=delivered")
            .await?;
        ensure(ids(&delivered) == [order.id.clone()], "filter")?;
        let rewritten = sqlx::query(
            "UPDATE shipping_tracking_events SET description = 'x' WHERE tenant_id = $1",
        )
        .bind(api.fixture.tenants[A])
        .execute(&api.database)
        .await;
        ensure(rewritten.is_err(), "history is append-only")?;
        let unshipped = api.place(&[(shirt, 1)]).await?;
        expect(
            &api.track(
                &unshipped.id,
                &Uuid::new_v4().to_string(),
                event("in_transit", json!({}))?,
            )
            .await?,
            StatusCode::NOT_FOUND,
            "no shipment",
        )
    })
    .await;
}

#[tokio::test]
async fn a_deleted_variant_has_no_stock_to_write_off() {
    with_api(async |api| {
        let shirt = api.seed(A, "50.00", 10).await?;
        let gone = api.seed(A, "30.00", 5).await?;
        let order = api.place(&[(shirt, 1), (gone, 1)]).await?;
        api.confirmed(&order.id).await?;
        sqlx::query("DELETE FROM catalog_products WHERE id = $1")
            .bind(gone.product)
            .execute(&api.database)
            .await?;
        let reply = api
            .ship(&order.id, &Uuid::new_v4().to_string(), json!({}))
            .await?;
        expect(&reply, StatusCode::CREATED, "ship")?;
        ensure(api.stock(shirt.variant).await? == 9, "written off")?;
        ensure(
            api.sale_movements(&order.id).await? == 1,
            "only the live variant",
        )
    })
    .await;
}

#[tokio::test]
async fn concurrent_shipments_and_cancellation_have_one_outcome() {
    with_api(async |api| {
        let shirt = api.seed(A, "50.00", 10).await?;
        let order = api.place(&[(shirt, 2)]).await?;
        api.confirmed(&order.id).await?;
        let dispatch = |id: &str| {
            api.post(&order_path(id, "/shipment"))
                .staff(OWNER)
                .key(&Uuid::new_v4().to_string())
                .json(&json!({}))
                .request
        };
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..20 {
            tasks.spawn(reply(dispatch(&order.id)));
        }
        let mut created = 0;
        while let Some(result) = tasks.join_next().await {
            let result = result??;
            if result.status == StatusCode::CREATED {
                created += 1;
            } else {
                refused(
                    &result,
                    StatusCode::CONFLICT,
                    "order_transition_not_allowed",
                    "loser",
                )?;
            }
        }
        ensure(created == 1, format!("{created} shipments"))?;
        ensure(api.stock(shirt.variant).await? == 8, "one write-off")?;
        ensure(api.sale_movements(&order.id).await? == 1, "one movement")?;

        for _ in 0..5 {
            let order = api.place(&[(shirt, 1)]).await?;
            api.confirmed(&order.id).await?;
            let before = api.stock(shirt.variant).await?;
            let cancel = api
                .post(&order_path(&order.id, "/cancel"))
                .staff(OWNER)
                .json(&json!({"reason": "out_of_stock"}))
                .request;
            let (shipped, cancelled) = tokio::join!(reply(dispatch(&order.id)), reply(cancel));
            let (shipped, cancelled) = (shipped?, cancelled?);
            let won = shipped.status == StatusCode::CREATED;
            ensure(
                won != (cancelled.status == StatusCode::OK),
                format!("{} {}", shipped.text, cancelled.text),
            )?;
            let written = i64::from(won);
            ensure(api.stock(shirt.variant).await? == before - written, "stock")?;
            ensure(api.active_reservations(&order.id).await? == 0, "settled")?;
        }
        Ok(())
    })
    .await;
}

// --- US4: avisos ---

#[tokio::test]
async fn every_member_gets_one_notice_per_new_and_cancelled_order() {
    with_api(async |api| {
        let shirt = api.seed(A, "50.00", 3).await?;
        let by_store = api.place(&[(shirt, 1)]).await?;
        let by_consumer = api.place(&[(shirt, 1)]).await?;
        let lapsed = api.place(&[(shirt, 1)]).await?;
        // Sem unidades livres: o checkout seguinte é recusado e não avisa ninguém.
        let sold_out = api.try_checkout(A, &[(shirt, 1)], None, None).await;
        ensure(
            !sold_out.is_ok_and(|reply| reply.status == StatusCode::CREATED),
            "sold out checkout is refused",
        )?;

        api.confirmed(&by_store.id).await?;
        for _ in 0..2 {
            expect(
                &api.cancel(&by_store.id, json!({"reason": "out_of_stock"}))
                    .await?,
                StatusCode::OK,
                "store cancel",
            )?;
            expect(
                &api.public_cancel(&by_consumer).await?,
                StatusCode::OK,
                "consumer cancel",
            )?;
        }
        api.lapse(&lapsed.id).await?;
        ensure(
            api.detail(&lapsed.id).await?["status"] == "expired",
            "expired",
        )?;

        for user in [
            OWNER,
            ADMINISTRATOR,
            CUSTOMER_MANAGER,
            AUDITOR,
            CATALOG_MANAGER,
        ] {
            let notices: Vec<Value> = api
                .notifications(user)
                .await?
                .into_iter()
                .filter(|notice| notice["resource_type"] == "order")
                .collect();
            let count = |kind: &str, order: &Placed| {
                notices
                    .iter()
                    .filter(|notice| {
                        notice["event_type"] == kind && notice["resource_id"] == order.id.as_str()
                    })
                    .count()
            };
            ensure(
                notices.len() == 5,
                format!("{user}: {} notices", notices.len()),
            )?;
            for order in [&by_store, &by_consumer, &lapsed] {
                ensure(count("sales.order_placed", order) == 1, "one new order")?;
            }
            for order in [&by_store, &by_consumer] {
                ensure(
                    count("sales.order_cancelled", order) == 1,
                    "one cancellation",
                )?;
            }
            for notice in &notices {
                let (title, body) = (text(&notice["title"])?, text(&notice["body"])?);
                let number = [&by_store, &by_consumer, &lapsed]
                    .iter()
                    .find(|order| notice["resource_id"] == order.id.as_str())
                    .map(|order| order.number)
                    .ok_or("known order")?;
                let expected = if notice["event_type"] == "sales.order_placed" {
                    ("New order", format!("Order #{number} was placed."))
                } else {
                    ("Order cancelled", format!("Order #{number} was cancelled."))
                };
                ensure(title == expected.0 && body == expected.1, body)?;
            }
        }
        let other = api.owner(B);
        ensure(api.notifications(other).await?.is_empty(), "other store")?;
        // Os tipos novos são marcados como lidos como os demais.
        let unread = api.notifications(AUDITOR).await?;
        let id = text(&unread[0]["id"])?;
        let read = api
            .call(
                Method::PUT,
                &format!("/api/v1/admin/notifications/{id}/read"),
            )
            .staff(AUDITOR)
            .send()
            .await?;
        expect(&read, StatusCode::OK, "mark read")?;
        ensure(
            read.body["resource_type"] == "order" && read.body["read_at"].is_string(),
            read.text,
        )?;

        // Checkouts simultâneos: um aviso por pedido criado.
        let pool = api.seed(A, "10.00", 4).await?;
        let line = [(pool, 1)];
        let results = tokio::join!(
            api.try_checkout(A, &line, None, None),
            api.try_checkout(A, &line, None, None),
            api.try_checkout(A, &line, None, None)
        );
        for result in [results.0, results.1, results.2] {
            expect(&result?, StatusCode::CREATED, "concurrent checkout")?;
        }
        let placed = api
            .notifications(OWNER)
            .await?
            .iter()
            .filter(|notice| notice["event_type"] == "sales.order_placed")
            .count();
        ensure(placed == 6, format!("{placed} new order notices"))
    })
    .await;
}

// --- US5: indicadores ---

const METRICS: &str = "/api/v1/admin/sales/metrics";

/// Custos esperados de um dia ou produto; lucro e margem só com alguma peça com custo.
fn costs(
    with: i64,
    without: i64,
    revenue: &str,
    cost: &str,
    result: Option<(&str, &str)>,
) -> Value {
    json!({
        "units_with_cost": with,
        "units_without_cost": without,
        "revenue_with_cost": revenue,
        "cost": cost,
        "profit": result.map(|(profit, _)| profit),
        "margin_percent": result.map(|(_, margin)| margin),
    })
}

#[tokio::test]
async fn sales_indicators_match_the_orders_in_the_store_timezone() {
    with_api(async |api| {
        let shirt = api.seed(A, "50.00", 100).await?;
        let hat = api.seed(A, "30.00", 100).await?;
        let sock = api.seed(A, "10.00", 100).await?;
        let coupon = api
            .post("/api/v1/admin/coupons")
            .staff(OWNER)
            .json(&json!({
                "code": "DEZ", "discount_type": "percentage",
                "discount_value": "10", "status": "active"
            }))
            .send()
            .await?;
        expect(&coupon, StatusCode::CREATED, "coupon")?;
        api.set_labor_cost(shirt, "20.00").await?;
        api.set_labor_cost(hat, "35.00").await?;
        // Fuso diferente do padrão: Manaus é UTC-4.
        let settings = api
            .call(Method::PUT, "/api/v1/admin/storefront/settings")
            .staff(OWNER)
            .json(&json!({"is_open": true, "timezone": "America/Manaus"}))
            .send()
            .await?;
        expect(&settings, StatusCode::OK, "timezone")?;

        // 23h30 do dia 1º: camiseta x2 com cupom (90,00 + 15,00).
        let first = api.place_as(A, &[(shirt, 2)], None, Some("DEZ")).await?;
        // 00h30 do dia 2: meia x2 e boné x1 (50,00 + 15,00).
        let second = api.place(&[(sock, 2), (hat, 1)]).await?;
        // Dia 4: boné x1 (30,00 + 15,00).
        let third = api.place(&[(hat, 1)]).await?;
        for order in [&first, &second, &third] {
            api.confirmed(&order.id).await?;
        }
        // O custo é o do dia da venda: mudar o cadastro não muda o que foi vendido.
        api.set_labor_cost(shirt, "1.00").await?;
        let waiting = api.place(&[(shirt, 1)]).await?;
        let cancelled = api.place(&[(shirt, 1)]).await?;
        expect(
            &api.cancel(&cancelled.id, json!({"reason": "out_of_stock"}))
                .await?,
            StatusCode::OK,
            "cancel",
        )?;
        let lapsed = api.place(&[(shirt, 1)]).await?;
        // Loja B não entra.
        let foreign = api.seed(B, "999.00", 5).await?;
        let other = api.place_as(B, &[(foreign, 1)], None, None).await?;
        let owner_b = api.owner(B);
        expect(
            &api.post(&order_path(&other.id, "/confirm"))
                .staff(owner_b)
                .send()
                .await?,
            StatusCode::OK,
            "confirm B",
        )?;
        for (order, instant) in [
            (&first, "2025-03-02T03:30:00Z"),
            (&second, "2025-03-02T04:30:00Z"),
            (&third, "2025-03-04T12:00:00Z"),
            (&waiting, "2025-03-02T12:00:00Z"),
            (&cancelled, "2025-03-02T13:00:00Z"),
            (&other, "2025-03-02T12:00:00Z"),
        ] {
            api.created_at(&order.id, instant).await?;
        }
        sqlx::query(
            "UPDATE sales_orders SET created_at = '2025-03-02T14:00:00Z', \
             expires_at = '2025-03-05T14:00:00Z' WHERE id = $1::uuid",
        )
        .bind(&lapsed.id)
        .execute(&api.database)
        .await?;
        // Produto apagado continua no ranking pelo nome copiado.
        sqlx::query("DELETE FROM catalog_products WHERE id = $1")
            .bind(sock.product)
            .execute(&api.database)
            .await?;

        let report = api
            .read(&format!("{METRICS}?from=2025-03-01&to=2025-03-04"))
            .await?;
        let expected = json!({
            "from": "2025-03-01",
            "to": "2025-03-04",
            "timezone": "America/Manaus",
            "currency": "BRL",
            "orders": 3,
            "total": "215.00",
            "subtotal": "180.00",
            "discount": "10.00",
            "shipping_fee": "45.00",
            "average_order_value": "71.67",
            "units": 6,
            // Camiseta 2 × 20 e boné 2 × 35 em 150,00; a meia não tem custo.
            "costs": {"units_with_cost": 4, "units_without_cost": 2, "revenue_with_cost": "150.00",
                      "cost": "110.00", "profit": "40.00", "margin_percent": "26.67"},
            "by_status": report["by_status"],
            "daily": [
                {"date": "2025-03-01", "orders": 1, "total": "105.00",
                 "costs": costs(2, 0, "90.00", "40.00", Some(("50.00", "55.56")))},
                {"date": "2025-03-02", "orders": 1, "total": "65.00",
                 "costs": costs(1, 2, "30.00", "35.00", Some(("-5.00", "-16.67")))},
                {"date": "2025-03-03", "orders": 0, "total": "0.00",
                 "costs": costs(0, 0, "0.00", "0.00", None)},
                {"date": "2025-03-04", "orders": 1, "total": "45.00",
                 "costs": costs(1, 0, "30.00", "35.00", Some(("-5.00", "-16.67")))}
            ],
            // Empate em unidades: a maior receita vem primeiro.
            "top_products": [
                {"product_id": shirt.product, "product_name": "Camiseta",
                 "units": 2, "revenue": "90.00",
                 "costs": costs(2, 0, "90.00", "40.00", Some(("50.00", "55.56")))},
                {"product_id": hat.product, "product_name": "Camiseta",
                 "units": 2, "revenue": "60.00",
                 "costs": costs(2, 0, "60.00", "70.00", Some(("-10.00", "-16.67")))},
                {"product_id": null, "product_name": "Camiseta",
                 "units": 2, "revenue": "20.00",
                 "costs": costs(0, 2, "0.00", "0.00", None)}
            ]
        });
        ensure(report == expected, format!("unexpected report: {report}"))?;
        let by_status = report["by_status"].as_array().ok_or("by status")?;
        for (status, orders, total) in [
            ("awaiting_payment", 1, "65.00"),
            ("confirmed", 3, "215.00"),
            ("cancelled", 1, "65.00"),
            ("expired", 1, "65.00"),
        ] {
            ensure(
                by_status.contains(&json!({"status": status, "orders": orders, "total": total})),
                format!("{status}: {by_status:?}"),
            )?;
        }
        ensure(by_status.len() == 4, "four states")?;
        ensure(
            api.stored_status(&lapsed.id).await? == "awaiting_payment",
            "read only",
        )?;
        let top = api
            .read(&format!("{METRICS}?from=2025-03-01&to=2025-03-04&top=1"))
            .await?;
        ensure(
            top["top_products"].as_array().map(Vec::len) == Some(1),
            "top",
        )?;

        let empty = api
            .read(&format!("{METRICS}?from=2024-01-01&to=2024-12-31"))
            .await?;
        ensure(
            empty["orders"] == 0
                && empty["total"] == "0.00"
                && empty["average_order_value"].is_null()
                && empty["daily"].as_array().map(Vec::len) == Some(366)
                && empty["top_products"] == json!([])
                && empty["by_status"].as_array().map(Vec::len) == Some(4),
            empty.to_string(),
        )?;

        for query in [
            "",
            "?from=2025-03-01",
            "?from=2025-03-02&to=2025-03-01",
            "?from=2024-01-01&to=2025-01-01",
            "?from=2025-02-30&to=2025-03-01",
            "?from=2025-03-01&to=2025-03-02&top=0",
            "?from=2025-03-01&to=2025-03-02&top=51",
        ] {
            let reply = api
                .get(&format!("{METRICS}{query}"))
                .staff(OWNER)
                .send()
                .await?;
            expect(&reply, StatusCode::UNPROCESSABLE_ENTITY, query)?;
        }
        let valid = format!("{METRICS}?from=2025-03-01&to=2025-03-02");
        expect(
            &api.get(&valid).send().await?,
            StatusCode::UNAUTHORIZED,
            "anonymous",
        )?;
        expect(
            &api.get(&valid).staff(CATALOG_MANAGER).send().await?,
            StatusCode::FORBIDDEN,
            "no permission",
        )?;
        let auditor = api.get(&valid).staff(AUDITOR).send().await?;
        expect(&auditor, StatusCode::OK, "auditor")?;
        ensure(
            auditor.body["costs"]["cost"] == "75.00",
            "auditor sees costs",
        )?;
        // Lê pedidos, mas não o catálogo: as vendas aparecem sem custo nem lucro.
        let manager = api.get(&valid).staff(CUSTOMER_MANAGER).send().await?;
        expect(&manager, StatusCode::OK, "customer manager")?;
        ensure(
            manager.body["orders"] == 2
                && manager.body["units"] == 5
                && manager.body["costs"].is_null()
                && manager.body["daily"][0]["costs"].is_null()
                && manager.body["top_products"][0]["costs"].is_null()
                && !manager.text.contains("profit"),
            manager.text.clone(),
        )?;
        // O comprador e o detalhe do pedido nunca recebem o custo.
        let public = api.public_order(&first).await?;
        expect(&public, StatusCode::OK, "consumer view")?;
        ensure(!public.text.contains("cost"), public.text.clone())
    })
    .await;
}

// --- Jornada completa e logs ---

#[tokio::test]
async fn a_sale_goes_from_checkout_to_delivery_without_personal_data_in_logs() {
    with_api(async |api| {
        let shirt = api.seed(A, "50.00", 5).await?;
        let order = api.place(&[(shirt, 1)]).await?;
        let found = api
            .read("/api/v1/admin/orders?status=awaiting_payment")
            .await?;
        ensure(ids(&found) == [order.id.clone()], "found")?;
        api.confirmed(&order.id).await?;
        let shipped = api
            .ship(
                &order.id,
                &Uuid::new_v4().to_string(),
                json!({"carrier": "Correios", "tracking_code": "BR-JORNADA-SIGILO"}),
            )
            .await?;
        expect(&shipped, StatusCode::CREATED, "ship")?;
        let delivered = api
            .track(
                &order.id,
                &Uuid::new_v4().to_string(),
                json!({"kind": "delivered", "occurred_at": now()?,
                       "description": "descricao-sigilosa"}),
            )
            .await?;
        expect(&delivered, StatusCode::CREATED, "delivered")?;
        let seen = api.public_order(&order).await?;
        expect(&seen, StatusCode::OK, "consumer view")?;
        ensure(
            seen.body["status"] == "confirmed"
                && seen.body["payment_status"] == "pending"
                && seen.body["shipment"]["status"] == "delivered",
            seen.text.clone(),
        )?;
        let cancelled = api.place(&[(shirt, 1)]).await?;
        expect(
            &api.cancel(
                &cancelled.id,
                json!({"reason": "other", "note": "observacao-do-cancelamento"}),
            )
            .await?,
            StatusCode::OK,
            "cancel",
        )?;
        let logged = logs().text();
        ensure(!logged.is_empty(), "logs were captured")?;
        for personal in [
            "Compradora Unica",
            "compradora.unica",
            "91234-5678",
            "Avenida Sigilosa",
            "Recebedora Unica",
            "observacao-do-cancelamento",
            "observacao-sigilosa",
            "BR-JORNADA-SIGILO",
            "descricao-sigilosa",
        ] {
            ensure(!logged.contains(personal), format!("{personal} was logged"))?;
        }
        Ok(())
    })
    .await;
}
