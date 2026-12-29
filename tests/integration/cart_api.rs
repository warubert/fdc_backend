//! Carrinho e cupom via HTTP + PostgreSQL (Parte 2, Ciclo 5; ADR-032).
//!
//! Requer `TEST_DATABASE_URL` e `DATABASE_URL` apontando para a mesma base dedicada:
//! `cargo test --locked --test cart_api`.

use argon2::{Argon2, PasswordHasher};
use axum::Router;
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
    identity::TenantId,
    inventory::infrastructure::PgInventoryRepository,
    sales::application::{PurchasableVariantReader, StockSufficiencyReader},
    storefront::infrastructure::PgStorefrontRepository,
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
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::task::JoinSet;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const OWNER_PASSWORD: &str = "cart-test-password-123";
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
        format!("cart-{}", self.tenants[store])
    }

    fn owner_email(&self, store: usize) -> String {
        format!("cart-owner-{}@example.test", self.owners[store])
    }
}

/// Um produto publicado e `active` com uma variante, inserido direto no banco.
#[derive(Clone, Copy)]
struct Seed {
    product: Uuid,
    variant: Uuid,
}

async fn seed_product(
    database: &PgPool,
    fixture: &Fixture,
    store: usize,
    price: &str,
    stock: i64,
) -> TestResult<Seed> {
    let product = Uuid::new_v4();
    let tenant = fixture.tenants[store];
    sqlx::query(
        "INSERT INTO catalog_products (id, tenant_id, name, slug, status, price) \
         VALUES ($1, $2, 'Camiseta', $3, 'active', $4::numeric)",
    )
    .bind(product)
    .bind(tenant)
    .bind(format!("camiseta-{}", product.simple()))
    .bind(price)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO storefront_product_publications \
         (tenant_id, product_id, published_by_user_id) VALUES ($1, $2, $3)",
    )
    .bind(tenant)
    .bind(product)
    .bind(fixture.owners[store])
    .execute(database)
    .await?;
    let variant = seed_variant(database, tenant, product, None, stock).await?;
    Ok(Seed { product, variant })
}

/// Variante `active` de um produto, com preço próprio opcional e uma opção "Tamanho".
async fn seed_variant(
    database: &PgPool,
    tenant: Uuid,
    product: Uuid,
    price: Option<&str>,
    stock: i64,
) -> TestResult<Uuid> {
    let variant = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO catalog_variants \
         (id, tenant_id, product_id, sku, option_signature, name, price) \
         VALUES ($1, $2, $3, $4, $4, 'P', $5::numeric)",
    )
    .bind(variant)
    .bind(tenant)
    .bind(product)
    .bind(format!("SKU-{}", variant.simple()))
    .bind(price)
    .execute(database)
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
    .execute(database)
    .await?;
    set_stock(database, tenant, variant, stock).await?;
    Ok(variant)
}

async fn set_stock(database: &PgPool, tenant: Uuid, variant: Uuid, stock: i64) -> TestResult<()> {
    sqlx::query(
        "INSERT INTO inventory_stock_balances (tenant_id, location_id, variant_id, quantity) \
         SELECT tenant_id, id, $2, $3 FROM inventory_locations WHERE tenant_id = $1 \
         ON CONFLICT (tenant_id, location_id, variant_id) DO UPDATE SET quantity = $3",
    )
    .bind(tenant)
    .bind(variant)
    .bind(stock)
    .execute(database)
    .await?;
    Ok(())
}

fn ensure(condition: bool, message: impl Into<String>) -> TestResult<()> {
    if condition {
        Ok(())
    } else {
        Err(message.into().into())
    }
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

/// Cria as três lojas, executa o fluxo e remove tudo, mesmo quando o fluxo falha.
async fn with_fixture<F>(flow: F)
where
    F: AsyncFnOnce(&PgPool, &Arc<Fixture>) -> TestResult<()>,
{
    let database = database().await;
    let fixture = Arc::new(Fixture::new());
    let result: TestResult<()> = async {
        insert_fixture(&database, &fixture).await?;
        flow(&database, &fixture).await
    }
    .await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("cart fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("cart flow failed: {error}"));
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
        .bind(fixture.owners.as_slice())
        .execute(database)
        .await?;
    Ok(())
}

/// Tudo o que o processo de teste registrou em log, de todas as requisições.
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
            .with_writer(move || writer.clone())
            .init();
        logs
    })
}

/// Credenciais de uma requisição do carrinho.
#[derive(Clone, Copy, Default)]
struct Auth<'a> {
    bearer: Option<&'a str>,
    cart: Option<&'a str>,
}

fn guest(token: &str) -> Auth<'_> {
    Auth {
        bearer: None,
        cart: Some(token),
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
        auth: Auth<'_>,
        body: Option<Value>,
    ) -> TestResult<Reply> {
        let mut request = self.client.request(method, format!("{}{path}", self.base));
        if let Some(token) = auth.bearer {
            request = request.bearer_auth(token);
        }
        if let Some(token) = auth.cart {
            request = request.header("X-Cart-Token", token);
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

    /// Rota do carrinho da loja: sempre `no-store` e sem dado interno.
    async fn cart(
        &self,
        store: usize,
        method: Method,
        path: &str,
        auth: Auth<'_>,
        body: Option<Value>,
    ) -> TestResult<Reply> {
        let path = format!(
            "/api/v1/public/stores/{}/cart{path}",
            self.fixture.slug(store)
        );
        let reply = self.send(method, &path, auth, body).await?;
        ensure(
            reply.cache_control == "no-store",
            format!("{path}: cache-control {:?}", reply.cache_control),
        )?;
        for field in [
            "tenant_id",
            "customer_id",
            "consumer_account_id",
            "token_hash",
            "cost",
            "stock",
            "quantity_available",
            "\"id\"",
            "cart_id",
        ] {
            ensure(
                !reply.text.contains(field),
                format!("{path} exposed {field}: {}", reply.text),
            )?;
        }
        Ok(reply)
    }

    /// Cria um carrinho de convidado e devolve o token.
    async fn new_cart(&self, store: usize) -> TestResult<String> {
        let reply = self
            .cart(store, Method::POST, "", Auth::default(), None)
            .await?;
        expect(&reply, StatusCode::CREATED, "create cart")?;
        text(&reply.body["cart_token"])
    }

    async fn get(&self, token: &str) -> TestResult<Reply> {
        let reply = self.cart(A, Method::GET, "", guest(token), None).await?;
        expect(&reply, StatusCode::OK, "get cart")?;
        Ok(reply)
    }

    async fn add(&self, token: &str, seed: Seed, quantity: Value) -> TestResult<Reply> {
        self.cart(
            A,
            Method::POST,
            "/items",
            guest(token),
            Some(item(seed.product, seed.variant, quantity)),
        )
        .await
    }

    async fn added(&self, token: &str, seed: Seed, quantity: u32) -> TestResult<Value> {
        let reply = self.add(token, seed, json!(quantity)).await?;
        expect(&reply, StatusCode::OK, "add item")?;
        Ok(reply.body)
    }

    async fn seed(&self, store: usize, price: &str, stock: i64) -> TestResult<Seed> {
        seed_product(&self.database, &self.fixture, store, price, stock).await
    }

    async fn admin(&self, method: Method, path: &str, body: Option<Value>) -> TestResult<Reply> {
        let auth = Auth {
            bearer: Some(&self.admin_tokens[A]),
            cart: None,
        };
        self.send(method, path, auth, body).await
    }
}

fn item(product: Uuid, variant: Uuid, quantity: Value) -> Value {
    json!({"product_id": product, "variant_id": variant, "quantity": quantity})
}

fn brl(amount: &str) -> Value {
    json!({"amount": amount, "currency": "BRL"})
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

fn error_code(reply: &Reply) -> &str {
    reply.body["error"]["code"].as_str().unwrap_or_default()
}

fn text(value: &Value) -> TestResult<String> {
    Ok(value
        .as_str()
        .ok_or_else(|| format!("expected a string, got {value}"))?
        .to_owned())
}

fn lines(cart: &Value) -> TestResult<&Vec<Value>> {
    Ok(cart["items"].as_array().ok_or("cart without items")?)
}

/// Sobe a aplicação com as lojas A e B abertas e a terceira fechada.
async fn with_api<F>(flow: F)
where
    F: AsyncFnOnce(&Api) -> TestResult<()>,
{
    logs();
    with_fixture(async |database, fixture| {
        let mut config = AppConfig::from_env()?;
        // Todas as requisições saem de 127.0.0.1; o limite por IP é coberto em rate_limit_api.
        config.auth_rate_limit_per_minute = 100_000;
        config.store_read_rate_limit_per_minute = 100_000;
        config.store_write_rate_limit_per_minute = 100_000;
        let app: Router = build_app(config).await?;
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
            for (store, is_open) in [(A, true), (B, true), (CLOSED, false)] {
                let auth = Auth {
                    bearer: Some(&api.admin_tokens[store]),
                    cart: None,
                };
                let reply = api
                    .send(
                        Method::PUT,
                        "/api/v1/admin/storefront/settings",
                        auth,
                        Some(json!({"is_open": is_open, "timezone": "America/Sao_Paulo"})),
                    )
                    .await?;
                expect(&reply, StatusCode::OK, "storefront settings")?;
            }
            flow(&api).await
        }
        .await;
        server.abort();
        let _ = server.await;
        result
    })
    .await;
}

async fn admin_login(api: &Api, store: usize) -> TestResult<String> {
    let reply = api
        .send(
            Method::POST,
            "/api/v1/auth/login",
            Auth::default(),
            Some(json!({"email": api.fixture.owner_email(store), "password": OWNER_PASSWORD})),
        )
        .await?;
    expect(&reply, StatusCode::OK, "admin login")?;
    let token = text(&reply.body["access_token"])?;
    let auth = Auth {
        bearer: Some(&token),
        cart: None,
    };
    let selected = api
        .send(
            Method::PUT,
            "/api/v1/identity/tenant",
            auth,
            Some(json!({"tenant_id": api.fixture.tenants[store]})),
        )
        .await?;
    expect(&selected, StatusCode::OK, "select tenant")?;
    Ok(token)
}

#[tokio::test]
async fn purchasable_variant_reader_returns_only_visible_matching_pairs() {
    with_fixture(async |database, fixture| {
        let visible = seed_product(database, fixture, A, "59.9", 1).await?;
        let own_price =
            seed_variant(database, fixture.tenants[A], visible.product, Some("70"), 0).await?;
        let inactive = seed_variant(database, fixture.tenants[A], visible.product, None, 1).await?;
        sqlx::query(
            "UPDATE catalog_variants SET status = 'archived' WHERE tenant_id = $1 AND id = $2",
        )
        .bind(fixture.tenants[A])
        .bind(inactive)
        .execute(database)
        .await?;
        let unpublished = seed_product(database, fixture, A, "10", 1).await?;
        sqlx::query("DELETE FROM storefront_product_publications WHERE product_id = $1")
            .bind(unpublished.product)
            .execute(database)
            .await?;
        let archived = seed_product(database, fixture, A, "10", 1).await?;
        let draft = seed_product(database, fixture, A, "10", 1).await?;
        for (product, status) in [(archived.product, "archived"), (draft.product, "draft")] {
            sqlx::query("UPDATE catalog_products SET status = $2 WHERE id = $1")
                .bind(product)
                .bind(status)
                .execute(database)
                .await?;
        }
        let other = seed_product(database, fixture, A, "10", 1).await?;
        let foreign = seed_product(database, fixture, B, "10", 1).await?;

        let reader = PgStorefrontRepository::new(database.clone());
        let found = reader
            .purchasable_variants(
                TenantId(fixture.tenants[A]),
                &[
                    (visible.product, visible.variant),
                    (visible.product, own_price),
                    (visible.product, inactive),
                    (unpublished.product, unpublished.variant),
                    (archived.product, archived.variant),
                    (draft.product, draft.variant),
                    // Variante de outro produto e de outra loja.
                    (visible.product, other.variant),
                    (foreign.product, foreign.variant),
                ],
            )
            .await?;
        let mut ids: Vec<Uuid> = found.keys().copied().collect();
        ids.sort();
        let mut expected = vec![visible.variant, own_price];
        expected.sort();
        ensure(ids == expected, format!("unexpected variants: {ids:?}"))?;
        let variant = &found[&visible.variant];
        ensure(
            variant.product_id == visible.product
                && variant.product_name == "Camiseta"
                && variant.product_slug.starts_with("camiseta-")
                && variant.variant_name == "P"
                && variant.sku.starts_with("SKU-")
                && variant.options.len() == 1
                && variant.options[0].name == "Tamanho"
                && variant.options[0].value == "P"
                && variant.unit_price.to_string() == "59.9",
            format!("unexpected variant data: {variant:?}"),
        )?;
        ensure(
            found[&own_price].unit_price.to_string() == "70",
            "the variant price wins over the product price",
        )
    })
    .await;
}

#[tokio::test]
async fn a_guest_builds_a_cart_priced_by_the_store() {
    with_api(async |api| {
        let reply = api.cart(A, Method::POST, "", Auth::default(), None).await?;
        expect(&reply, StatusCode::CREATED, "create cart")?;
        let token = text(&reply.body["cart_token"])?;
        let cart = &reply.body["cart"];
        ensure(
            token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "the token has 64 hexadecimal characters",
        )?;
        ensure(
            cart["items"] == json!([])
                && cart["subtotal"] == brl("0.00")
                && cart["discount"] == brl("0.00")
                && cart["total"] == brl("0.00")
                && cart["coupon"] == Value::Null
                && cart["ready_for_checkout"] == false
                && cart["availability_degraded"] == false
                && cart["expires_at"]
                    .as_str()
                    .is_some_and(|at| at.ends_with('Z')),
            format!("unexpected empty cart: {cart}"),
        )?;
        let stored: Vec<u8> =
            sqlx::query_scalar("SELECT token_hash FROM sales_carts WHERE tenant_id = $1")
                .bind(api.fixture.tenants[A])
                .fetch_one(&api.database)
                .await?;
        ensure(
            stored == Sha256::digest(token.as_bytes()).to_vec(),
            "only the hash of the token is stored",
        )?;

        let shirt = api.seed(A, "59.90", 10).await?;
        let mut body = item(shirt.product, shirt.variant, json!(1));
        for field in ["unit_price", "subtotal", "total", "discount"] {
            body[field] = json!("0.01");
        }
        let reply = api
            .cart(A, Method::POST, "/items", guest(&token), Some(body))
            .await?;
        expect(&reply, StatusCode::OK, "add with client prices")?;
        let line = &reply.body["items"][0];
        ensure(
            line["product_id"] == json!(shirt.product)
                && line["variant_id"] == json!(shirt.variant)
                && line["quantity"] == 1
                && line["purchase_state"] == "purchasable"
                && line["product_name"] == "Camiseta"
                && line["variant_name"] == "P"
                && line["options"] == json!([{"name": "Tamanho", "value": "P"}])
                && line["unit_price"] == brl("59.90")
                && line["line_total"] == brl("59.90")
                && line["discount"] == brl("0.00")
                && line["total"] == brl("59.90")
                && reply.body["subtotal"] == brl("59.90")
                && reply.body["total"] == brl("59.90")
                && reply.body["ready_for_checkout"] == true,
            format!("the price is the catalog one: {}", reply.body),
        )?;

        let cart = api.added(&token, shirt, 1).await?;
        ensure(
            lines(&cart)?.len() == 1
                && cart["items"][0]["quantity"] == 2
                && cart["subtotal"] == brl("119.80"),
            format!("the same variant is summed: {cart}"),
        )?;

        let path = format!("/items/{}", shirt.variant);
        for _ in 0..2 {
            let reply = api
                .cart(
                    A,
                    Method::PUT,
                    &path,
                    guest(&token),
                    Some(json!({"quantity": 5})),
                )
                .await?;
            expect(&reply, StatusCode::OK, "set quantity")?;
            ensure(
                reply.body["items"][0]["quantity"] == 5 && reply.body["subtotal"] == brl("299.50"),
                format!("the quantity is absolute: {}", reply.body),
            )?;
        }
        let reply = api
            .cart(A, Method::DELETE, &path, guest(&token), None)
            .await?;
        expect(&reply, StatusCode::OK, "remove item")?;
        ensure(reply.body["items"] == json!([]), "the line is removed")?;
        for (method, body) in [
            (Method::DELETE, None),
            (Method::PUT, Some(json!({"quantity": 1}))),
        ] {
            let reply = api.cart(A, method, &path, guest(&token), body).await?;
            expect(&reply, StatusCode::NOT_FOUND, "missing line")?;
        }
        let reply = api
            .cart(A, Method::DELETE, "/items/not-a-uuid", guest(&token), None)
            .await?;
        expect(&reply, StatusCode::NOT_FOUND, "malformed line id")?;
        ensure(
            !logs().text().contains(&token) && logs().text().contains("request started"),
            "the cart token is never logged",
        )
    })
    .await;
}

#[tokio::test]
async fn invalid_items_quantities_and_bodies_are_refused_without_changing_the_cart() {
    with_api(async |api| {
        let token = api.new_cart(A).await?;
        let shirt = api.seed(A, "10", 10).await?;
        let other = api.seed(A, "10", 10).await?;
        let foreign = api.seed(B, "10", 10).await?;
        let unpublished = api.seed(A, "10", 10).await?;
        sqlx::query("DELETE FROM storefront_product_publications WHERE product_id = $1")
            .bind(unpublished.product)
            .execute(&api.database)
            .await?;
        let archived = api.seed(A, "10", 10).await?;
        sqlx::query("UPDATE catalog_products SET status = 'archived' WHERE id = $1")
            .bind(archived.product)
            .execute(&api.database)
            .await?;
        let inactive = api.seed(A, "10", 10).await?;
        sqlx::query("UPDATE catalog_variants SET status = 'archived' WHERE id = $1")
            .bind(inactive.variant)
            .execute(&api.database)
            .await?;

        let mut bodies = Vec::new();
        for seed in [
            Seed {
                product: shirt.product,
                variant: Uuid::new_v4(),
            },
            Seed {
                product: shirt.product,
                variant: other.variant,
            },
            foreign,
            unpublished,
            archived,
            inactive,
        ] {
            let reply = api.add(&token, seed, json!(1)).await?;
            expect(&reply, StatusCode::UNPROCESSABLE_ENTITY, "not purchasable")?;
            ensure(
                error_code(&reply) == "item_not_purchasable",
                reply.text.clone(),
            )?;
            bodies.push(reply.text);
        }
        ensure(
            bodies.windows(2).all(|pair| pair[0] == pair[1]),
            format!("the refusals are identical: {bodies:?}"),
        )?;

        for quantity in [
            json!(0),
            json!(100),
            json!(1.5),
            json!("2"),
            json!(-1),
            Value::Null,
        ] {
            let reply = api.add(&token, shirt, quantity.clone()).await?;
            expect(&reply, StatusCode::UNPROCESSABLE_ENTITY, "invalid quantity")?;
            ensure(
                error_code(&reply) == "validation_error",
                format!("{quantity}: {}", reply.text),
            )?;
        }
        let reply = api
            .cart(
                A,
                Method::POST,
                "/items",
                guest(&token),
                Some(json!({"x": 1})),
            )
            .await?;
        expect(&reply, StatusCode::UNPROCESSABLE_ENTITY, "missing fields")?;
        let reply = api
            .cart(
                A,
                Method::POST,
                "/items",
                guest(&token),
                Some(json!({"padding": "x".repeat(17 * 1024)})),
            )
            .await?;
        expect(&reply, StatusCode::PAYLOAD_TOO_LARGE, "large body")?;
        let cart = api.get(&token).await?;
        ensure(
            cart.body["items"] == json!([]),
            format!("nothing was added: {}", cart.text),
        )?;

        api.added(&token, shirt, 99).await?;
        let reply = api.add(&token, shirt, json!(1)).await?;
        expect(&reply, StatusCode::UNPROCESSABLE_ENTITY, "sum above 99")?;
        for _ in 1..50 {
            let variant = seed_variant(
                &api.database,
                api.fixture.tenants[A],
                shirt.product,
                None,
                1,
            )
            .await?;
            api.added(
                &token,
                Seed {
                    product: shirt.product,
                    variant,
                },
                1,
            )
            .await?;
        }
        let reply = api.add(&token, other, json!(1)).await?;
        expect(&reply, StatusCode::CONFLICT, "51st line")?;
        ensure(
            error_code(&reply) == "cart_line_limit_reached",
            reply.text.clone(),
        )?;
        let cart = api.get(&token).await?;
        ensure(
            lines(&cart.body)?.len() == 50 && cart.body["items"][0]["quantity"] == 99,
            "the refused additions changed nothing",
        )
    })
    .await;
}

#[tokio::test]
async fn unknown_foreign_and_expired_carts_are_the_same_not_found() {
    with_api(async |api| {
        let token = api.new_cart(A).await?;
        let expired = api.new_cart(A).await?;
        let foreign = api.new_cart(B).await?;
        sqlx::query(
            "UPDATE sales_carts SET created_at = now() - interval '40 days', \
             expires_at = now() - interval '1 second' WHERE token_hash = $1",
        )
        .bind(Sha256::digest(expired.as_bytes()).to_vec())
        .execute(&api.database)
        .await?;

        let unknown = "0".repeat(64);
        let shirt = api.seed(A, "10", 1).await?;
        let mut bodies = Vec::new();
        for auth in [
            guest(&foreign),
            guest(&unknown),
            guest("not-a-token"),
            guest(&expired),
            Auth::default(),
        ] {
            for (method, path, body) in [
                (Method::GET, "", None),
                (
                    Method::POST,
                    "/items",
                    Some(item(shirt.product, shirt.variant, json!(1))),
                ),
                // Corpo inválido não revela se o carrinho existe.
                (Method::POST, "/items", Some(json!({}))),
            ] {
                let reply = api.cart(A, method, path, auth, body).await?;
                expect(&reply, StatusCode::NOT_FOUND, "inaccessible cart")?;
                bodies.push(reply.text);
            }
        }
        for method in [Method::POST, Method::GET] {
            let reply = api.cart(CLOSED, method, "", guest(&token), None).await?;
            expect(&reply, StatusCode::NOT_FOUND, "closed store")?;
            bodies.push(reply.text);
        }
        ensure(
            bodies.windows(2).all(|pair| pair[0] == pair[1]),
            format!("the refusals are identical: {bodies:?}"),
        )?;

        // A leitura bem-sucedida renova os 30 dias.
        let hash = Sha256::digest(token.as_bytes()).to_vec();
        sqlx::query(
            "UPDATE sales_carts SET expires_at = now() + interval '1 hour' WHERE token_hash = $1",
        )
        .bind(&hash)
        .execute(&api.database)
        .await?;
        api.get(&token).await?;
        let renewed: bool = sqlx::query_scalar(
            "SELECT expires_at > now() + interval '29 days' FROM sales_carts WHERE token_hash = $1",
        )
        .bind(&hash)
        .fetch_one(&api.database)
        .await?;
        ensure(renewed, "reading renews the expiry")
    })
    .await;
}

#[tokio::test]
async fn browsers_may_send_the_cart_token_header() {
    with_fixture(async |_, _| {
        let mut config = AppConfig::from_env()?;
        config.cors_allowed_origins = vec!["https://loja.example.test".to_owned()];
        let app: Router = build_app(config).await?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
        });
        let response = Client::new()
            .request(
                Method::OPTIONS,
                format!("{base}/api/v1/public/stores/x/cart"),
            )
            .header(header::ORIGIN, "https://loja.example.test")
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
            .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "x-cart-token")
            .send()
            .await;
        server.abort();
        let _ = server.await;
        let allowed = response?
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        ensure(allowed.contains("x-cart-token"), allowed)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_additions_keep_one_line_per_variant_and_the_line_limit() {
    with_api(async |api| {
        let shirt = api.seed(A, "10", 1000).await?;
        let mut variants = Vec::new();
        for _ in 0..60 {
            variants.push(
                seed_variant(
                    &api.database,
                    api.fixture.tenants[A],
                    shirt.product,
                    None,
                    1,
                )
                .await?,
            );
        }
        let same = api.new_cart(A).await?;
        let distinct = api.new_cart(A).await?;
        let url = format!(
            "{}/api/v1/public/stores/{}/cart",
            api.base,
            api.fixture.slug(A)
        );
        for (token, items, succeeded, limited) in [
            (&same, vec![shirt.variant; 20], 20, 0),
            (&distinct, variants, 50, 10),
        ] {
            let mut requests = JoinSet::new();
            for variant in items {
                let request = api
                    .client
                    .post(format!("{url}/items"))
                    .header("X-Cart-Token", token)
                    .json(&item(shirt.product, variant, json!(1)));
                requests.spawn(async move { request.send().await.map(|reply| reply.status()) });
            }
            let mut statuses = Vec::new();
            while let Some(status) = requests.join_next().await {
                statuses.push(status??);
            }
            let count = |expected| {
                statuses
                    .iter()
                    .filter(|&&status| status == expected)
                    .count()
            };
            ensure(
                count(StatusCode::OK) == succeeded && count(StatusCode::CONFLICT) == limited,
                format!("unexpected statuses: {statuses:?}"),
            )?;
        }
        let cart = api.get(&same).await?;
        ensure(
            lines(&cart.body)?.len() == 1 && cart.body["items"][0]["quantity"] == 20,
            format!("twenty additions make one line: {}", cart.text),
        )?;
        let cart = api.get(&distinct).await?;
        ensure(lines(&cart.body)?.len() == 50, "exactly fifty lines")
    })
    .await;
}

#[tokio::test]
async fn stock_reader_answers_only_whether_the_balance_covers_the_quantity() {
    with_fixture(async |database, fixture| {
        let enough = seed_product(database, fixture, A, "10", 3).await?;
        let short = seed_product(database, fixture, A, "10", 2).await?;
        let none = seed_product(database, fixture, A, "10", 0).await?;
        let foreign = seed_product(database, fixture, B, "10", 9).await?;
        let reader = PgInventoryRepository::new(database.clone());
        let sufficient = reader
            .sufficient_variants(
                TenantId(fixture.tenants[A]),
                &[
                    (enough.variant, 3),
                    (short.variant, 3),
                    (none.variant, 1),
                    (foreign.variant, 1),
                ],
                1_800_000_000,
            )
            .await?;
        ensure(
            sufficient.into_iter().collect::<Vec<_>>() == [enough.variant],
            "only the covered variant of this store",
        )
    })
    .await;
}

#[tokio::test]
async fn the_cart_reflects_current_price_stock_and_publication() {
    with_api(async |api| {
        let token = api.new_cart(A).await?;
        let priced = api.seed(A, "59.90", 10).await?;
        let scarce = api.seed(A, "10", 2).await?;
        let empty = api.seed(A, "10", 0).await?;
        let cart = api.added(&token, priced, 1).await?;
        ensure(
            cart["ready_for_checkout"] == true && cart["items"][0]["unit_price"] == brl("59.90"),
            format!("starts ready: {cart}"),
        )?;

        let reply = api
            .admin(
                Method::PUT,
                &format!("/api/v1/admin/catalog/products/{}", priced.product),
                Some(json!({
                    "name": "Camiseta",
                    "slug": format!("camiseta-{}", priced.product.simple()),
                    "price": "49.90"
                })),
            )
            .await?;
        expect(&reply, StatusCode::NO_CONTENT, "change price")?;
        let cart = api.get(&token).await?.body;
        ensure(
            cart["items"][0]["unit_price"] == brl("49.90") && cart["subtotal"] == brl("49.90"),
            format!("the new price applies: {cart}"),
        )?;

        api.added(&token, scarce, 3).await?;
        let cart = api.added(&token, empty, 1).await?;
        for index in [1, 2] {
            let line = &cart["items"][index];
            ensure(
                line["purchase_state"] == "unavailable"
                    && line["unit_price"] == brl("10.00")
                    && line["discount"] == brl("0.00"),
                format!("short stock is unavailable: {line}"),
            )?;
        }
        ensure(
            cart["subtotal"] == brl("49.90")
                && cart["total"] == brl("49.90")
                && cart["ready_for_checkout"] == false
                && cart["availability_degraded"] == false,
            format!("unavailable lines do not count: {cart}"),
        )?;
        for seed in [scarce, empty] {
            let reply = api
                .cart(
                    A,
                    Method::DELETE,
                    &format!("/items/{}", seed.variant),
                    guest(&token),
                    None,
                )
                .await?;
            expect(&reply, StatusCode::OK, "remove")?;
        }

        let withdrawn = api.seed(A, "10", 5).await?;
        let archived = api.seed(A, "10", 5).await?;
        let deactivated = api.seed(A, "10", 5).await?;
        // Um produto ativo mantém ao menos uma variante ativa.
        seed_variant(
            &api.database,
            api.fixture.tenants[A],
            deactivated.product,
            None,
            5,
        )
        .await?;
        for seed in [withdrawn, archived, deactivated] {
            api.added(&token, seed, 1).await?;
        }
        ensure(
            api.get(&token).await?.body["ready_for_checkout"] == true,
            "all lines purchasable",
        )?;
        for path in [
            format!(
                "/api/v1/admin/storefront/products/{}/unpublish",
                withdrawn.product
            ),
            format!(
                "/api/v1/admin/catalog/products/{}/archive",
                archived.product
            ),
            format!(
                "/api/v1/admin/catalog/variants/{}/archive",
                deactivated.variant
            ),
        ] {
            let reply = api.admin(Method::POST, &path, None).await?;
            ensure(
                reply.status.is_success(),
                format!("{path}: {} {}", reply.status, reply.text),
            )?;
        }
        let cart = api.get(&token).await?.body;
        for (index, seed) in [(1, withdrawn), (2, archived), (3, deactivated)] {
            let line = &cart["items"][index];
            ensure(
                line["variant_id"] == json!(seed.variant)
                    && line["quantity"] == 1
                    && line["purchase_state"] == "not_purchasable"
                    && [
                        "product_name",
                        "product_slug",
                        "variant_name",
                        "sku",
                        "options",
                        "unit_price",
                        "line_total",
                        "discount",
                        "total",
                    ]
                    .iter()
                    .all(|field| line[*field] == Value::Null),
                format!("withdrawn lines expose nothing: {line}"),
            )?;
        }
        ensure(
            cart["subtotal"] == brl("49.90") && cart["ready_for_checkout"] == false,
            format!("withdrawn lines do not count: {cart}"),
        )
    })
    .await;
}

/// Cria um cupom pela API administrativa da loja e devolve o ID.
async fn coupon(api: &Api, store: usize, code: &str, extra: Value) -> TestResult<Uuid> {
    let mut body = json!({
        "code": code,
        "discount_type": "percentage",
        "discount_value": "10",
        "status": "active"
    });
    for (key, value) in extra.as_object().cloned().unwrap_or_default() {
        body[key] = value;
    }
    let auth = Auth {
        bearer: Some(&api.admin_tokens[store]),
        cart: None,
    };
    let reply = api
        .send(Method::POST, "/api/v1/admin/coupons", auth, Some(body))
        .await?;
    expect(&reply, StatusCode::CREATED, "create coupon")?;
    Ok(Uuid::parse_str(&text(&reply.body["id"])?)?)
}

async fn apply(api: &Api, auth: Auth<'_>, code: &str) -> TestResult<Reply> {
    api.cart(A, Method::PUT, "/coupon", auth, Some(json!({"code": code})))
        .await
}

/// Um uso já registrado, como o checkout deixará.
async fn insert_redemption(
    database: &PgPool,
    tenant: Uuid,
    coupon_id: Uuid,
    customer_id: Option<Uuid>,
) -> TestResult<()> {
    sqlx::query(
        "INSERT INTO promotions_coupon_redemptions (id, tenant_id, coupon_id, coupon_code, \
         customer_id, idempotency_key, subtotal_amount, discount_amount, discount_type, \
         discount_value) VALUES ($1, $2, $3, 'X', $4, $5, 10, 1, 'percentage', 10)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(coupon_id)
    .bind(customer_id)
    .bind(Uuid::new_v4().to_string())
    .execute(database)
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_coupon_discounts_the_cart_without_touching_base_prices() {
    with_api(async |api| {
        let token = api.new_cart(A).await?;
        let auth = guest(&token);
        coupon(api, A, "VERAO10", json!({})).await?;
        coupon(
            api,
            A,
            "FIXO500",
            json!({"discount_type": "fixed_brl", "discount_value": "500"}),
        )
        .await?;

        let reply = apply(api, auth, "verao10").await?;
        expect(&reply, StatusCode::OK, "coupon on an empty cart")?;
        ensure(
            reply.body["coupon"] == json!({"code": "VERAO10", "status": "applied"})
                && reply.body["discount"] == brl("0.00"),
            format!("empty cart keeps the code: {}", reply.body),
        )?;

        let shirt = api.seed(A, "59.90", 10).await?;
        let cap = api.seed(A, "29.95", 10).await?;
        api.added(&token, shirt, 1).await?;
        api.added(&token, cap, 2).await?;
        for code_as_typed in ["  Verao10  ", "  Verao10  "] {
            let reply = apply(api, auth, code_as_typed).await?;
            expect(&reply, StatusCode::OK, "apply coupon")?;
            let cart = &reply.body;
            ensure(
                cart["coupon"] == json!({"code": "VERAO10", "status": "applied"})
                    && cart["subtotal"] == brl("119.80")
                    && cart["discount"] == brl("11.98")
                    && cart["total"] == brl("107.82")
                    && cart["items"][0]["discount"] == brl("5.99")
                    && cart["items"][1]["discount"] == brl("5.99")
                    && cart["items"][0]["total"] == brl("53.91")
                    && cart["items"][0]["unit_price"] == brl("59.90")
                    && cart["items"][1]["unit_price"] == brl("29.95"),
                format!("unexpected discount: {cart}"),
            )?;
        }
        let product = api
            .admin(
                Method::GET,
                &format!("/api/v1/admin/catalog/products/{}", shirt.product),
                None,
            )
            .await?;
        ensure(
            product.body["price"] == "59.9" || product.body["price"] == "59.90",
            format!("the base price is untouched: {}", product.body),
        )?;

        let reply = api
            .cart(
                A,
                Method::PUT,
                &format!("/items/{}", cap.variant),
                auth,
                Some(json!({"quantity": 1})),
            )
            .await?;
        ensure(
            reply.body["subtotal"] == brl("89.85") && reply.body["discount"] == brl("8.99"),
            format!("the discount follows the subtotal: {}", reply.body),
        )?;

        let reply = apply(api, auth, "FIXO500").await?;
        ensure(
            reply.body["coupon"]["code"] == "FIXO500"
                && reply.body["discount"] == brl("89.85")
                && reply.body["total"] == brl("0.00"),
            format!("a fixed discount stops at the subtotal: {}", reply.body),
        )?;
        for _ in 0..2 {
            let reply = api.cart(A, Method::DELETE, "/coupon", auth, None).await?;
            expect(&reply, StatusCode::OK, "remove coupon")?;
            ensure(
                reply.body["coupon"] == Value::Null && reply.body["discount"] == brl("0.00"),
                format!("no coupon: {}", reply.body),
            )?;
        }
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn every_refused_coupon_gets_the_same_answer_and_changes_nothing() {
    with_api(async |api| {
        let token = api.new_cart(A).await?;
        let auth = guest(&token);
        let shirt = api.seed(A, "100", 10).await?;
        api.added(&token, shirt, 1).await?;
        coupon(api, A, "KEEP", json!({})).await?;
        let kept = apply(api, auth, "KEEP").await?;
        expect(&kept, StatusCode::OK, "apply")?;

        let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?;
        coupon(api, B, "OTHERSTORE", json!({})).await?;
        coupon(api, A, "DRAFT", json!({"status": "draft"})).await?;
        coupon(api, A, "OFFLINE", json!({"status": "inactive"})).await?;
        let archived = coupon(api, A, "OLD", json!({})).await?;
        let reply = api
            .admin(
                Method::DELETE,
                &format!("/api/v1/admin/coupons/{archived}"),
                None,
            )
            .await?;
        expect(&reply, StatusCode::OK, "archive")?;
        coupon(api, A, "SOON", json!({"starts_at": now + 3600})).await?;
        coupon(api, A, "GONE", json!({"expires_at": now - 3600})).await?;
        let spent = coupon(api, A, "SPENT", json!({"usage_limit": 1})).await?;
        insert_redemption(&api.database, api.fixture.tenants[A], spent, None).await?;
        coupon(api, A, "PERSONAL", json!({"per_customer_limit": 1})).await?;

        let typed_secret = "SEGREDO-DIGITADO-9137";
        let mut bodies = Vec::new();
        for code in [
            typed_secret,
            "OTHERSTORE",
            "DRAFT",
            "OFFLINE",
            "OLD",
            "SOON",
            "GONE",
            "SPENT",
            "PERSONAL",
            "bad code",
            &"A".repeat(65),
            "",
        ] {
            let reply = apply(api, auth, code).await?;
            expect(&reply, StatusCode::UNPROCESSABLE_ENTITY, code)?;
            ensure(
                error_code(&reply) == "coupon_not_applicable",
                reply.text.clone(),
            )?;
            bodies.push(reply.text);
        }
        ensure(
            bodies.windows(2).all(|pair| pair[0] == pair[1]),
            format!("the refusals are identical: {bodies:?}"),
        )?;
        let cart = api.get(&token).await?.body;
        ensure(
            cart["coupon"] == json!({"code": "KEEP", "status": "applied"})
                && cart["discount"] == brl("10.00"),
            format!("the cart is unchanged: {cart}"),
        )?;
        ensure(
            !logs().text().contains(typed_secret)
                && logs().text().contains("coupon not applicable"),
            "the reason is logged without the typed code",
        )?;

        let auth_admin = api
            .admin(
                Method::GET,
                "/api/v1/admin/coupons?status=active&limit=100",
                None,
            )
            .await?;
        let keep = auth_admin
            .body
            .as_array()
            .and_then(|coupons| coupons.iter().find(|coupon| coupon["code"] == "KEEP"))
            .ok_or("KEEP should be listed")?;
        let reply = api
            .admin(
                Method::PUT,
                &format!("/api/v1/admin/coupons/{}", text(&keep["id"])?),
                Some(json!({
                    "code": "KEEP",
                    "discount_type": "percentage",
                    "discount_value": "10",
                    "status": "inactive"
                })),
            )
            .await?;
        expect(&reply, StatusCode::OK, "deactivate")?;
        let cart = api.get(&token).await?.body;
        ensure(
            cart["coupon"] == json!({"code": "KEEP", "status": "not_applicable"})
                && cart["discount"] == brl("0.00")
                && cart["total"] == brl("100.00")
                && cart["ready_for_checkout"] == true,
            format!("the discount stops applying: {cart}"),
        )
    })
    .await;
}

const PASSWORD: &str = "senha-do-consumidor-123";

fn session(token: &str) -> Auth<'_> {
    Auth {
        bearer: Some(token),
        cart: None,
    }
}

async fn account(api: &Api, store: usize, path: &str, body: Value) -> TestResult<Reply> {
    let path = format!(
        "/api/v1/public/stores/{}/account{path}",
        api.fixture.slug(store)
    );
    api.send(Method::POST, &path, Auth::default(), Some(body))
        .await
}

fn email(api: &Api, name: &str) -> String {
    format!("{name}-{}@example.test", api.fixture.tenants[A].simple())
}

/// Registra um consumidor e devolve o token da sessão.
async fn register(api: &Api, store: usize, name: &str) -> TestResult<String> {
    let body = json!({"name": "Ana", "email": email(api, name), "password": PASSWORD});
    let reply = account(api, store, "/register", body).await?;
    expect(&reply, StatusCode::CREATED, "register")?;
    text(&reply.body["session"]["access_token"])
}

async fn open_account_cart(api: &Api, token: &str, status: StatusCode) -> TestResult<Value> {
    let reply = api.cart(A, Method::POST, "", session(token), None).await?;
    expect(&reply, status, "open account cart")?;
    ensure(
        reply.body.get("cart_token").is_none(),
        "account carts have no token",
    )?;
    Ok(reply.body["cart"].clone())
}

async fn add_as(api: &Api, auth: Auth<'_>, seed: Seed, quantity: u32) -> TestResult<Value> {
    let reply = api
        .cart(
            A,
            Method::POST,
            "/items",
            auth,
            Some(item(seed.product, seed.variant, json!(quantity))),
        )
        .await?;
    expect(&reply, StatusCode::OK, "add item")?;
    Ok(reply.body)
}

async fn merge(api: &Api, bearer: &str, cart: &str) -> TestResult<Reply> {
    let auth = Auth {
        bearer: Some(bearer),
        cart: Some(cart),
    };
    api.cart(A, Method::POST, "/merge", auth, None).await
}

#[tokio::test]
async fn the_account_cart_follows_the_consumer_and_nobody_else() {
    with_api(async |api| {
        let ana = register(api, A, "ana").await?;
        let reply = api.cart(A, Method::GET, "", session(&ana), None).await?;
        expect(&reply, StatusCode::NOT_FOUND, "no account cart yet")?;
        open_account_cart(api, &ana, StatusCode::CREATED).await?;
        open_account_cart(api, &ana, StatusCode::OK).await?;
        let shirt = api.seed(A, "10", 10).await?;
        add_as(api, session(&ana), shirt, 2).await?;

        let logout = format!(
            "/api/v1/public/stores/{}/account/logout",
            api.fixture.slug(A)
        );
        api.send(Method::POST, &logout, session(&ana), None).await?;
        let reply = api.cart(A, Method::GET, "", session(&ana), None).await?;
        expect(&reply, StatusCode::UNAUTHORIZED, "after logout")?;
        let reply = account(
            api,
            A,
            "/login",
            json!({"email": email(api, "ana"), "password": PASSWORD}),
        )
        .await?;
        let again = text(&reply.body["access_token"])?;
        let reply = api.cart(A, Method::GET, "", session(&again), None).await?;
        ensure(
            reply.body["items"][0]["quantity"] == 2,
            format!("the cart is recovered: {}", reply.text),
        )?;

        let bia = register(api, A, "bia").await?;
        let other = open_account_cart(api, &bia, StatusCode::CREATED).await?;
        ensure(other["items"] == json!([]), "another account, another cart")?;
        let reply = api
            .cart(
                A,
                Method::DELETE,
                &format!("/items/{}", shirt.variant),
                session(&bia),
                None,
            )
            .await?;
        expect(&reply, StatusCode::NOT_FOUND, "another account's line")?;

        let foreign = register(api, B, "caio").await?;
        let guest_token = api.new_cart(A).await?;
        for bearer in [foreign.as_str(), "garbage", again.as_str()] {
            // Com `Authorization`, o token de convidado é ignorado.
            let auth = Auth {
                bearer: Some(bearer),
                cart: Some(&guest_token),
            };
            let reply = api.cart(A, Method::GET, "", auth, None).await?;
            if bearer == again {
                ensure(
                    reply.body["items"][0]["quantity"] == 2,
                    "the session wins over the token",
                )?;
            } else {
                expect(&reply, StatusCode::UNAUTHORIZED, "invalid session")?;
            }
        }

        // Carrinho da conta expirado é substituído.
        sqlx::query(
            "UPDATE sales_carts SET created_at = now() - interval '40 days', \
             expires_at = now() - interval '1 second' \
             WHERE tenant_id = $1 AND consumer_account_id IS NOT NULL",
        )
        .bind(api.fixture.tenants[A])
        .execute(&api.database)
        .await?;
        let reply = api.cart(A, Method::GET, "", session(&again), None).await?;
        expect(&reply, StatusCode::NOT_FOUND, "expired account cart")?;
        let fresh = open_account_cart(api, &again, StatusCode::CREATED).await?;
        ensure(fresh["items"] == json!([]), "a fresh cart")?;

        let customers = api
            .admin(
                Method::GET,
                &format!(
                    "/api/v1/admin/customers?query={}",
                    email(api, "ana").replace('@', "%40")
                ),
                None,
            )
            .await?;
        let id = text(&customers.body[0]["id"])?;
        let reply = api
            .admin(
                Method::POST,
                &format!("/api/v1/admin/customers/{id}/anonymize"),
                None,
            )
            .await?;
        ensure(reply.status.is_success(), reply.text.clone())?;
        let reply = api.cart(A, Method::GET, "", session(&again), None).await?;
        expect(&reply, StatusCode::UNAUTHORIZED, "anonymized consumer")?;
        let carts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sales_carts \
             WHERE tenant_id = $1 AND consumer_account_id IS NOT NULL",
        )
        .bind(api.fixture.tenants[A])
        .fetch_one(&api.database)
        .await?;
        ensure(carts == 1, "only the other account keeps its cart")
    })
    .await;
}

#[tokio::test]
async fn signing_in_merges_the_guest_cart_into_the_account() {
    with_api(async |api| {
        let shirt = api.seed(A, "10", 200).await?;
        let cap = api.seed(A, "20", 200).await?;
        coupon(api, A, "CONTA", json!({})).await?;
        coupon(api, A, "VISITA", json!({})).await?;
        let personal = coupon(api, A, "UMAVEZ", json!({"per_customer_limit": 1})).await?;

        // Sem carrinho da conta, o de convidado passa a ser o dela.
        let ana = register(api, A, "ana").await?;
        let token = api.new_cart(A).await?;
        api.added(&token, shirt, 3).await?;
        let reply = apply(api, guest(&token), "UMAVEZ").await?;
        expect(&reply, StatusCode::UNPROCESSABLE_ENTITY, "guest and limit")?;
        let reply = merge(api, &ana, &token).await?;
        expect(&reply, StatusCode::OK, "transfer")?;
        ensure(
            reply.body["cart"]["items"][0]["quantity"] == 3
                && reply.body["merge"]
                    == json!({"capped_variant_ids": [], "dropped_variant_ids": []}),
            format!("transferred: {}", reply.body),
        )?;
        let reply = api.cart(A, Method::GET, "", guest(&token), None).await?;
        expect(&reply, StatusCode::NOT_FOUND, "the token stops working")?;
        let reply = merge(api, &ana, &token).await?;
        ensure(
            reply.body.get("merge").is_none() && reply.body["cart"]["items"][0]["quantity"] == 3,
            format!("repeating adds nothing: {}", reply.body),
        )?;

        // Limite por cliente, com a sessão.
        let reply = apply(api, session(&ana), "UMAVEZ").await?;
        expect(&reply, StatusCode::OK, "with a session")?;
        let customer: Uuid = sqlx::query_scalar(
            "SELECT customer_id FROM consumer_accounts WHERE tenant_id = $1 AND email = $2",
        )
        .bind(api.fixture.tenants[A])
        .bind(email(api, "ana"))
        .fetch_one(&api.database)
        .await?;
        insert_redemption(
            &api.database,
            api.fixture.tenants[A],
            personal,
            Some(customer),
        )
        .await?;
        let reply = apply(api, session(&ana), "UMAVEZ").await?;
        expect(&reply, StatusCode::UNPROCESSABLE_ENTITY, "limit reached")?;

        // Com carrinho da conta: soma, limita, descarta e o cupom do convidado prevalece.
        let reply = apply(api, session(&ana), "CONTA").await?;
        expect(&reply, StatusCode::OK, "account coupon")?;
        let token = api.new_cart(A).await?;
        api.added(&token, shirt, 98).await?;
        api.added(&token, cap, 2).await?;
        let reply = apply(api, guest(&token), "VISITA").await?;
        expect(&reply, StatusCode::OK, "guest coupon")?;
        // A conta já tem uma linha; mais 49 enchem o carrinho.
        for _ in 0..49 {
            let variant = seed_variant(
                &api.database,
                api.fixture.tenants[A],
                shirt.product,
                None,
                1,
            )
            .await?;
            let seed = Seed {
                product: shirt.product,
                variant,
            };
            add_as(api, session(&ana), seed, 1).await?;
        }
        let reply = merge(api, &ana, &token).await?;
        expect(&reply, StatusCode::OK, "merge")?;
        ensure(
            lines(&reply.body["cart"])?.len() == 50
                && reply.body["cart"]["items"][0]["quantity"] == 99
                && reply.body["merge"]["capped_variant_ids"] == json!([shirt.variant])
                && reply.body["merge"]["dropped_variant_ids"] == json!([cap.variant])
                && reply.body["cart"]["coupon"]["code"] == "VISITA",
            format!(
                "merged: {} {}",
                reply.body["merge"], reply.body["cart"]["coupon"]
            ),
        )?;
        let reply = api.cart(A, Method::GET, "", guest(&token), None).await?;
        expect(&reply, StatusCode::NOT_FOUND, "merged token")?;
        let reply = merge(api, &ana, &token).await?;
        ensure(
            reply.status == StatusCode::OK && reply.body.get("merge").is_none(),
            reply.text.clone(),
        )?;
        let bia = register(api, A, "bia").await?;
        let reply = merge(api, &bia, &token).await?;
        expect(&reply, StatusCode::NOT_FOUND, "another account")?;
        let reply = api
            .cart(A, Method::POST, "/merge", guest(&token), None)
            .await?;
        expect(&reply, StatusCode::UNAUTHORIZED, "merge without session")?;
        let reply = api
            .cart(A, Method::POST, "/merge", session(&ana), None)
            .await?;
        expect(&reply, StatusCode::NOT_FOUND, "merge without token")
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_opening_and_merging_keep_a_single_account_cart() {
    with_api(async |api| {
        let ana = register(api, A, "ana").await?;
        let url = format!(
            "{}/api/v1/public/stores/{}/cart",
            api.base,
            api.fixture.slug(A)
        );
        let mut requests = JoinSet::new();
        for _ in 0..10 {
            let request = api.client.post(&url).bearer_auth(&ana);
            requests.spawn(async move { request.send().await.map(|reply| reply.status()) });
        }
        let mut created = 0;
        while let Some(status) = requests.join_next().await {
            let status = status??;
            ensure(status.is_success(), format!("open: {status}"))?;
            created += u32::from(status == StatusCode::CREATED);
        }
        ensure(created == 1, format!("created {created} carts"))?;

        let shirt = api.seed(A, "10", 200).await?;
        add_as(api, session(&ana), shirt, 1).await?;
        // Uma vez com carrinho da conta, outra sem (o de convidado é transferido).
        for (round, expected) in [(0, 3), (1, 2)] {
            if round == 1 {
                sqlx::query("DELETE FROM sales_carts WHERE tenant_id = $1")
                    .bind(api.fixture.tenants[A])
                    .execute(&api.database)
                    .await?;
            }
            let token = api.new_cart(A).await?;
            api.added(&token, shirt, 2).await?;
            let mut requests = JoinSet::new();
            for _ in 0..5 {
                let request = api
                    .client
                    .post(format!("{url}/merge"))
                    .bearer_auth(&ana)
                    .header("X-Cart-Token", &token);
                requests.spawn(async move { request.send().await.map(|reply| reply.status()) });
            }
            while let Some(status) = requests.join_next().await {
                let status = status??;
                ensure(status == StatusCode::OK, format!("merge: {status}"))?;
            }
            let reply = api.cart(A, Method::GET, "", session(&ana), None).await?;
            ensure(
                reply.body["items"][0]["quantity"] == expected,
                format!("merged once: {}", reply.text),
            )?;
        }
        Ok(())
    })
    .await;
}

/// Marca o carrinho da loja A como consumido por um checkout (ADR-034).
async fn check_out_carts(api: &Api) -> TestResult<()> {
    sqlx::query(
        "UPDATE sales_carts SET checked_out_at = now(), checked_out_order_id = gen_random_uuid() \
         WHERE tenant_id = $1 AND checked_out_at IS NULL",
    )
    .bind(api.fixture.tenants[A])
    .execute(&api.database)
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_checked_out_cart_no_longer_exists() {
    with_api(async |api| {
        let shirt = api.seed(A, "10", 10).await?;
        let token = api.new_cart(A).await?;
        let cart = api.added(&token, shirt, 1).await?;
        ensure(
            cart["items"][0]["requires_height"] == true,
            format!("lines tell whether the height is needed: {cart}"),
        )?;
        let ana = register(api, A, "ana").await?;
        open_account_cart(api, &ana, StatusCode::CREATED).await?;
        add_as(api, session(&ana), shirt, 1).await?;
        check_out_carts(api).await?;

        let line = format!("/items/{}", shirt.variant);
        let body = item(shirt.product, shirt.variant, json!(1));
        for auth in [guest(&token), session(&ana)] {
            for (method, path, body) in [
                (Method::GET, "", None),
                (Method::POST, "/items", Some(body.clone())),
                (Method::PUT, line.as_str(), Some(json!({"quantity": 2}))),
                (Method::DELETE, line.as_str(), None),
                (Method::PUT, "/coupon", Some(json!({"code": "ANY"}))),
                (Method::DELETE, "/coupon", None),
                (
                    Method::POST,
                    "/shipping-quote",
                    Some(json!({"postal_code": "01310100"})),
                ),
            ] {
                let reply = api.cart(A, method.clone(), path, auth, body).await?;
                expect(
                    &reply,
                    StatusCode::NOT_FOUND,
                    &format!("{method} {path} on a checked out cart"),
                )?;
            }
        }
        let fresh = open_account_cart(api, &ana, StatusCode::CREATED).await?;
        ensure(fresh["items"] == json!([]), "the account gets a new cart")?;

        sqlx::query("UPDATE catalog_products SET requires_height = false WHERE id = $1")
            .bind(shirt.product)
            .execute(&api.database)
            .await?;
        let token = api.new_cart(A).await?;
        let cart = api.added(&token, shirt, 1).await?;
        ensure(
            cart["items"][0]["requires_height"] == false,
            format!("the product turned the height off: {cart}"),
        )
    })
    .await;
}

// --- Ciclo 9: limpeza oportunista de carrinhos vencidos (ADR-036) ---

/// Carrinhos com o vencimento deslocado de `age` (por exemplo `'-2 days'`), direto no banco.
async fn expired_carts(
    database: &PgPool,
    tenant: Uuid,
    age: &str,
    count: i32,
) -> TestResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "INSERT INTO sales_carts (id, tenant_id, token_hash, created_at, expires_at) \
         SELECT gen_random_uuid(), $1, decode(md5(random()::text) || md5(random()::text), 'hex'), \
                now() - interval '60 days', now() + $2::interval - n * interval '1 second' \
         FROM generate_series(1, $3) AS n RETURNING id",
    )
    .bind(tenant)
    .bind(age)
    .bind(count)
    .fetch_all(database)
    .await?)
}

async fn remaining(database: &PgPool, ids: &[Uuid]) -> TestResult<i64> {
    Ok(
        sqlx::query_scalar("SELECT count(*) FROM sales_carts WHERE id = ANY($1)")
            .bind(ids)
            .fetch_one(database)
            .await?,
    )
}

#[tokio::test]
async fn creating_a_cart_removes_a_bounded_batch_of_expired_carts_of_the_store() {
    with_api(async |api| {
        let (a, b) = (api.fixture.tenants[A], api.fixture.tenants[B]);
        let database = &api.database;
        let locked = expired_carts(database, a, "-10 days", 1).await?;
        let due = expired_carts(database, a, "-2 days", 25).await?;
        let grace = expired_carts(database, a, "-1 hour", 2).await?;
        let valid = expired_carts(database, a, "1 day", 2).await?;
        let foreign = expired_carts(database, b, "-10 days", 3).await?;

        let mut holder = database.begin().await?;
        sqlx::query("SELECT id FROM sales_carts WHERE tenant_id = $1 AND id = $2 FOR UPDATE")
            .bind(a)
            .bind(locked[0])
            .execute(&mut *holder)
            .await?;
        api.new_cart(A).await?;
        ensure(
            remaining(database, &due).await? == 5,
            "twenty of the oldest expired carts, no more",
        )?;
        ensure(
            remaining(database, &locked).await? == 1,
            "locked is skipped",
        )?;
        holder.rollback().await?;

        api.new_cart(A).await?;
        ensure(remaining(database, &due).await? == 0, "the rest goes next")?;
        ensure(
            remaining(database, &locked).await? == 0,
            "unlocked goes too",
        )?;
        ensure(remaining(database, &grace).await? == 2, "within the grace")?;
        ensure(remaining(database, &valid).await? == 2, "valid carts stay")?;
        ensure(remaining(database, &foreign).await? == 3, "another store")
    })
    .await;
}

#[tokio::test]
async fn a_failing_cart_cleanup_does_not_change_the_response() {
    with_api(async |api| {
        let tenant = api.fixture.tenants[A];
        let database = &api.database;
        let due = expired_carts(database, tenant, "-2 days", 2).await?;
        let name = format!("fail_cart_cleanup_{}", tenant.simple());
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "CREATE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN RAISE EXCEPTION 'planned'; END $$; \
             CREATE TRIGGER {name} BEFORE DELETE ON sales_carts FOR EACH ROW \
             WHEN (OLD.tenant_id = '{tenant}') EXECUTE FUNCTION {name}()"
        )))
        .execute(database)
        .await?;
        let created = api.cart(A, Method::POST, "", Auth::default(), None).await;
        let kept = remaining(database, &due).await;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "DROP TRIGGER {name} ON sales_carts; DROP FUNCTION {name}()"
        )))
        .execute(database)
        .await?;
        let created = created?;
        expect(&created, StatusCode::CREATED, "cart with failing cleanup")?;
        ensure(created.body["cart_token"].is_string(), created.text.clone())?;
        ensure(kept? == 2, "nothing was removed")
    })
    .await;
}

/// Status, cabeçalhos (sem data nem ID da requisição) e corpo do cupom recusado.
async fn refused_coupon(
    api: &Api,
    token: &str,
    code: &str,
) -> TestResult<(StatusCode, Vec<(String, String)>, String)> {
    let response = api
        .client
        .put(format!(
            "{}/api/v1/public/stores/{}/cart/coupon",
            api.base,
            api.fixture.slug(A)
        ))
        .header("X-Cart-Token", token)
        .json(&json!({"code": code}))
        .send()
        .await?;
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
async fn a_coupon_that_exists_and_one_that_does_not_are_refused_alike() {
    with_api(async |api| {
        for (store, code, status) in [(A, "DESLIGADO", "inactive"), (B, "ALHEIO", "active")] {
            sqlx::query(
                "INSERT INTO promotions_coupons (id, tenant_id, code, discount_type, \
                 discount_value, status, created_by_user_id) \
                 VALUES ($1, $2, $3, 'fixed_brl', 1, $4, $5)",
            )
            .bind(Uuid::new_v4())
            .bind(api.fixture.tenants[store])
            .bind(code)
            .bind(status)
            .bind(api.fixture.owners[store])
            .execute(&api.database)
            .await?;
        }
        let shirt = api.seed(A, "10.00", 5).await?;
        let token = api.new_cart(A).await?;
        api.added(&token, shirt, 1).await?;
        let missing = refused_coupon(api, &token, "NAOEXISTE").await?;
        ensure(
            missing.0 == StatusCode::UNPROCESSABLE_ENTITY,
            format!("{missing:?}"),
        )?;
        for code in ["DESLIGADO", "ALHEIO"] {
            let existing = refused_coupon(api, &token, code).await?;
            ensure(existing == missing, format!("{code}: {existing:?}"))?;
        }
        Ok(())
    })
    .await;
}
