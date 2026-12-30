//! Frete e estimativa de entrega via HTTP + PostgreSQL (Parte 2, Ciclo 6; ADR-033).
//!
//! Requer `TEST_DATABASE_URL` e `DATABASE_URL` apontando para a mesma base dedicada:
//! `cargo test --locked --test shipping_api`.

use argon2::{Argon2, PasswordHasher};
use axum::Router;
use fdc_backend::{
    application::Clock,
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
    identity::TenantId,
    inventory::infrastructure::PgInventoryRepository,
    promotions::{application::CouponEvaluationService, infrastructure::PgPromotionsRepository},
    sales::checkout::{CheckoutShipping, DeliveryError, DeliveryRequest},
    sales::{
        application::{
            CartCredential, CartError, CartService, ConsumerAuthenticator, ConsumerIdentity,
        },
        infrastructure::PgCartRepository,
    },
    shipping::infrastructure::ShippingCheckoutAdapter,
    shipping::{
        PostalCode, RevalidationReason,
        application::{
            CartQuoteBasis, CartQuoteSource, ConsumerPostalCodeReader, QuoteDestination,
            Revalidation, ShippingApplicationError, ShippingQuote, ShippingQuoteRepository,
            ShippingQuoteService, ShippingRulesRepository,
        },
        infrastructure::{PgShippingRepository, SalesCartQuoteSource},
    },
    storefront::{application::StorefrontResolver, infrastructure::PgStorefrontRepository},
};
use reqwest::{Client, Method, StatusCode, header};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    env,
    error::Error,
    io,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicI64, Ordering},
    },
};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const OWNER_PASSWORD: &str = "shipping-test-password-123";
const A: usize = 0;
const B: usize = 1;
const CLOSED: usize = 2;
const SETTINGS: &str = "/api/v1/admin/shipping/settings";

/// Usuários além dos três donos, todos da loja A.
const AUDITOR: usize = 3;
const CATALOG_MANAGER: usize = 4;

struct Fixture {
    tenants: [Uuid; 3],
    /// Donos das três lojas, depois o auditor e o gestor de catálogo da loja A.
    users: [Uuid; 5],
}

impl Fixture {
    fn new() -> Self {
        Self {
            tenants: std::array::from_fn(|_| Uuid::new_v4()),
            users: std::array::from_fn(|_| Uuid::new_v4()),
        }
    }

    fn slug(&self, store: usize) -> String {
        format!("shipping-{}", self.tenants[store])
    }

    fn email(&self, user: usize) -> String {
        format!("shipping-user-{}@example.test", self.users[user])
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
    .bind(fixture.users[store])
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
    cleanup.unwrap_or_else(|error| panic!("shipping fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("shipping flow failed: {error}"));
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
    }
    for (user, store, owner, role) in [
        (A, A, true, "owner"),
        (B, B, true, "owner"),
        (CLOSED, CLOSED, true, "owner"),
        (AUDITOR, A, false, "auditor"),
        (CATALOG_MANAGER, A, false, "catalog_manager"),
    ] {
        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
            .bind(fixture.users[user])
            .bind(fixture.email(user))
            .bind(&password_hash)
            .execute(database)
            .await?;
        sqlx::query(
            "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(fixture.users[user])
        .bind(fixture.tenants[store])
        .bind(owner)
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

/// Credenciais de uma requisição.
#[derive(Clone, Copy, Default)]
struct Auth<'a> {
    bearer: Option<&'a str>,
    cart: Option<&'a str>,
}

fn bearer(token: &str) -> Auth<'_> {
    Auth {
        bearer: Some(token),
        cart: None,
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
    /// Um por usuário do [`Fixture`].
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

    async fn settings(&self, user: usize) -> TestResult<Reply> {
        self.send(
            Method::GET,
            SETTINGS,
            bearer(&self.admin_tokens[user]),
            None,
        )
        .await
    }

    async fn put_settings(&self, user: usize, body: Value) -> TestResult<Reply> {
        self.send(
            Method::PUT,
            SETTINGS,
            bearer(&self.admin_tokens[user]),
            Some(body),
        )
        .await
    }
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

fn refused(reply: &Reply, status: StatusCode, code: &str, operation: &str) -> TestResult<()> {
    expect(reply, status, operation)?;
    ensure(
        error_code(reply) == code,
        format!("{operation}: expected {code}, got {}", reply.text),
    )
}

fn text(value: &Value) -> TestResult<String> {
    Ok(value
        .as_str()
        .ok_or_else(|| format!("expected a string, got {value}"))?
        .to_owned())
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
            for (user, store) in [
                (A, A),
                (B, B),
                (CLOSED, CLOSED),
                (AUDITOR, A),
                (CATALOG_MANAGER, A),
            ] {
                let token = admin_login(&api, user, store).await?;
                api.admin_tokens.push(token);
            }
            for (store, is_open) in [(A, true), (B, true), (CLOSED, false)] {
                set_store(&api, store, is_open, "America/Sao_Paulo").await?;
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

async fn set_store(api: &Api, store: usize, is_open: bool, timezone: &str) -> TestResult<()> {
    let reply = api
        .send(
            Method::PUT,
            "/api/v1/admin/storefront/settings",
            bearer(&api.admin_tokens[store]),
            Some(json!({"is_open": is_open, "timezone": timezone})),
        )
        .await?;
    expect(&reply, StatusCode::OK, "storefront settings")
}

async fn admin_login(api: &Api, user: usize, store: usize) -> TestResult<String> {
    let reply = api
        .send(
            Method::POST,
            "/api/v1/auth/login",
            Auth::default(),
            Some(json!({"email": api.fixture.email(user), "password": OWNER_PASSWORD})),
        )
        .await?;
    expect(&reply, StatusCode::OK, "admin login")?;
    let token = text(&reply.body["access_token"])?;
    let selected = api
        .send(
            Method::PUT,
            "/api/v1/identity/tenant",
            bearer(&token),
            Some(json!({"tenant_id": api.fixture.tenants[store]})),
        )
        .await?;
    expect(&selected, StatusCode::OK, "select tenant")?;
    Ok(token)
}

/// Corpo de `PUT`: preparo de 2 dias, a capital com duas modalidades e o interior com uma.
fn sample_settings() -> Value {
    json!({
        "preparation_days": 2,
        "regions": [
            {
                "name": "Capital SP",
                "postal_code_start": "01000-000",
                "postal_code_end": "01999999",
                "methods": [
                    {
                        "name": "Padrão",
                        "fee": brl("15.00"),
                        "free_shipping_min_subtotal": brl("200.00"),
                        "transit_min_days": 2,
                        "transit_max_days": 4
                    },
                    {
                        "name": "Expressa",
                        "fee": brl("35"),
                        "free_shipping_min_subtotal": null,
                        "transit_min_days": 1,
                        "transit_max_days": 1
                    }
                ]
            },
            {
                "name": "Interior SP",
                "postal_code_start": "13000000",
                "postal_code_end": "19999999",
                "methods": [{
                    "name": "Padrão",
                    "fee": brl("25.50"),
                    "transit_min_days": 3,
                    "transit_max_days": 7
                }]
            }
        ]
    })
}

fn invalid_settings() -> Vec<(&'static str, Value)> {
    let with = |change: &dyn Fn(&mut Value)| {
        let mut body = sample_settings();
        change(&mut body);
        body
    };
    let region = json!({
        "name": "R",
        "postal_code_start": "20000000",
        "postal_code_end": "20000000",
        "methods": [{"name": "M", "fee": brl("1"), "transit_min_days": 1, "transit_max_days": 1}]
    });
    let many: Vec<Value> = (0..201)
        .map(|index| {
            let mut region = region.clone();
            region["name"] = json!(format!("R{index}"));
            region["postal_code_start"] = json!(format!("{:08}", 30_000_000 + index));
            region["postal_code_end"] = region["postal_code_start"].clone();
            region
        })
        .collect();
    vec![
        (
            "inverted range",
            with(&|body| body["regions"][0]["postal_code_start"] = json!("02000000")),
        ),
        (
            "seven digits",
            with(&|body| body["regions"][0]["postal_code_start"] = json!("0100000")),
        ),
        (
            "negative fee",
            with(&|body| body["regions"][0]["methods"][0]["fee"] = brl("-1.00")),
        ),
        (
            "three decimals",
            with(&|body| body["regions"][0]["methods"][0]["fee"] = brl("1.001")),
        ),
        (
            "numeric amount",
            with(&|body| body["regions"][0]["methods"][0]["fee"] = json!(15)),
        ),
        (
            "foreign currency",
            with(&|body| body["regions"][0]["methods"][0]["fee"]["currency"] = json!("USD")),
        ),
        (
            "foreign minimum currency",
            with(&|body| {
                body["regions"][0]["methods"][0]["free_shipping_min_subtotal"]["currency"] =
                    json!("USD");
            }),
        ),
        (
            "no method",
            with(&|body| body["regions"][0]["methods"] = json!([])),
        ),
        (
            "repeated method",
            with(&|body| body["regions"][0]["methods"][1]["name"] = json!("Padrão")),
        ),
        (
            "repeated region",
            with(&|body| body["regions"][1]["name"] = json!("Capital SP")),
        ),
        (
            "transit inverted",
            with(&|body| body["regions"][0]["methods"][0]["transit_min_days"] = json!(5)),
        ),
        (
            "transit 61",
            with(&|body| body["regions"][0]["methods"][0]["transit_max_days"] = json!(61)),
        ),
        (
            "preparation 31",
            with(&|body| body["preparation_days"] = json!(31)),
        ),
        (
            "preparation -1",
            with(&|body| body["preparation_days"] = json!(-1)),
        ),
        (
            "201 regions",
            with(&|body| body["regions"] = Value::Array(many.clone())),
        ),
        ("missing regions", json!({"preparation_days": 1})),
    ]
}

#[tokio::test]
async fn the_store_configures_where_and_for_how_much_it_delivers() {
    with_api(async |api| {
        let empty = api.settings(A).await?;
        expect(&empty, StatusCode::OK, "empty settings")?;
        ensure(
            empty.body
                == json!({
                    "version": 0,
                    "preparation_days": 0,
                    "regions": [],
                    "updated_at": null,
                    "updated_by_user_id": null
                }),
            format!("unexpected empty settings: {}", empty.text),
        )?;

        let saved = api.put_settings(A, sample_settings()).await?;
        expect(&saved, StatusCode::OK, "save settings")?;
        let read = api.settings(A).await?;
        ensure(
            read.body == saved.body,
            format!("read differs: {}", read.text),
        )?;
        let regions = &read.body["regions"];
        ensure(
            read.body["version"] == 1
                && read.body["preparation_days"] == 2
                && read.body["updated_by_user_id"] == json!(api.fixture.users[A])
                && read.body["updated_at"]
                    .as_str()
                    .is_some_and(|at| at.ends_with('Z'))
                && regions[0]["name"] == "Capital SP"
                && regions[0]["postal_code_start"] == "01000000"
                && regions[0]["postal_code_end"] == "01999999"
                && regions[0]["methods"][0]
                    == json!({
                        "code": "1",
                        "name": "Padrão",
                        "fee": brl("15.00"),
                        "free_shipping_min_subtotal": brl("200.00"),
                        "transit_min_days": 2,
                        "transit_max_days": 4
                    })
                && regions[0]["methods"][1]["code"] == "2"
                && regions[0]["methods"][1]["fee"] == brl("35.00")
                && regions[0]["methods"][1]["free_shipping_min_subtotal"] == Value::Null
                && regions[1]["name"] == "Interior SP",
            format!("unexpected settings: {}", read.text),
        )?;

        // Mesmo conteúdo: sem versão nova nem auditoria.
        let repeated = api.put_settings(A, sample_settings()).await?;
        expect(&repeated, StatusCode::OK, "repeat settings")?;
        ensure(repeated.body == saved.body, "repeating changes nothing")?;
        let events = api
            .send(
                Method::GET,
                "/api/v1/admin/audit/events?action=shipping.settings.updated&entity_type=shipping_settings",
                bearer(&api.admin_tokens[A]),
                None,
            )
            .await?;
        expect(&events, StatusCode::OK, "audit events")?;
        ensure(
            events.text.matches("shipping.settings.updated").count() == 1,
            format!("one audited change: {}", events.text),
        )?;

        for (case, body) in invalid_settings() {
            let reply = api.put_settings(A, body).await?;
            refused(
                &reply,
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_error",
                case,
            )?;
        }
        let mut overlapping = sample_settings();
        overlapping["regions"][1]["postal_code_start"] = json!("01999999");
        let reply = api.put_settings(A, overlapping).await?;
        refused(
            &reply,
            StatusCode::UNPROCESSABLE_ENTITY,
            "shipping_regions_overlap",
            "shared border",
        )?;
        ensure(
            !reply.text.contains("Capital") && !reply.text.contains("Interior"),
            "region names stay out of the response",
        )?;
        let mut large = sample_settings();
        large["padding"] = json!("x".repeat(256 * 1024));
        let reply = api.put_settings(A, large).await?;
        expect(&reply, StatusCode::PAYLOAD_TOO_LARGE, "oversized body")?;
        ensure(
            api.settings(A).await?.body == saved.body,
            "refused writes keep the current settings",
        )?;

        // Configuração vazia é válida.
        let cleared = api
            .put_settings(A, json!({"preparation_days": 0, "regions": []}))
            .await?;
        expect(&cleared, StatusCode::OK, "clear settings")?;
        ensure(
            cleared.body["version"] == 2 && cleared.body["regions"] == json!([]),
            format!("unexpected cleared settings: {}", cleared.text),
        )
    })
    .await;
}

#[tokio::test]
async fn shipping_settings_are_authorized_and_isolated_by_store() {
    with_api(async |api| {
        for method in [Method::GET, Method::PUT] {
            let reply = api
                .send(method, SETTINGS, Auth::default(), Some(sample_settings()))
                .await?;
            refused(
                &reply,
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
                "no session",
            )?;
        }
        let reply = api.settings(CATALOG_MANAGER).await?;
        refused(
            &reply,
            StatusCode::FORBIDDEN,
            "forbidden",
            "read without permission",
        )?;
        for user in [CATALOG_MANAGER, AUDITOR] {
            for body in [sample_settings(), json!({})] {
                let reply = api.put_settings(user, body).await?;
                refused(
                    &reply,
                    StatusCode::FORBIDDEN,
                    "forbidden",
                    "write without permission",
                )?;
            }
        }
        expect(
            &api.settings(AUDITOR).await?,
            StatusCode::OK,
            "auditor reads",
        )?;

        expect(
            &api.put_settings(A, sample_settings()).await?,
            StatusCode::OK,
            "store A",
        )?;
        ensure(
            api.settings(B).await?.body["version"] == 0,
            "store B does not see the rules of store A",
        )?;
        let other =
            json!({"preparation_days": 7, "regions": [], "tenant_id": api.fixture.tenants[A]});
        expect(
            &api.put_settings(B, other).await?,
            StatusCode::OK,
            "store B",
        )?;
        let a = api.settings(A).await?;
        ensure(
            a.body["version"] == 1 && a.body["preparation_days"] == 2,
            format!("store A is untouched: {}", a.text),
        )
    })
    .await;
}

#[tokio::test]
async fn concurrent_replacements_never_mix_two_configurations() {
    with_api(async |api| {
        let first = sample_settings();
        let second = json!({
            "preparation_days": 5,
            "regions": [{
                "name": "Rio",
                "postal_code_start": "20000000",
                "postal_code_end": "28999999",
                "methods": [{
                    "name": "Única",
                    "fee": brl("9.00"),
                    "transit_min_days": 1,
                    "transit_max_days": 2
                }]
            }]
        });
        // Começa sem linha de configuração e repete sobre uma existente.
        for round in 1..=3 {
            let (left, right) = tokio::join!(
                api.put_settings(A, first.clone()),
                api.put_settings(A, second.clone())
            );
            expect(&left?, StatusCode::OK, "first writer")?;
            expect(&right?, StatusCode::OK, "second writer")?;
            let read = api.settings(A).await?;
            let names: Vec<&str> = read.body["regions"]
                .as_array()
                .ok_or("settings without regions")?
                .iter()
                .filter_map(|region| region["name"].as_str())
                .collect();
            let whole = (read.body["preparation_days"] == 2
                && names == ["Capital SP", "Interior SP"])
                || (read.body["preparation_days"] == 5 && names == ["Rio"]);
            ensure(whole, format!("mixed configurations: {}", read.text))?;
            let version = read.body["version"].as_i64().unwrap_or_default();
            // Na primeira rodada as duas mudam; depois, ao menos a que difere da vigente.
            ensure(
                if round == 1 {
                    version == 2
                } else {
                    version > round
                },
                format!("round {round}: unexpected version {version}"),
            )?;
        }
        Ok(())
    })
    .await;
}

const CONSUMER_PASSWORD: &str = "shipping-consumer-password-123";

/// Credencial de um carrinho de convidado.
fn guest(token: &str) -> Auth<'_> {
    Auth {
        bearer: None,
        cart: Some(token),
    }
}

impl Api {
    fn public(&self, store: usize, path: &str) -> String {
        format!("/api/v1/public/stores/{}{path}", self.fixture.slug(store))
    }

    async fn new_cart(&self, store: usize) -> TestResult<String> {
        let reply = self
            .send(
                Method::POST,
                &self.public(store, "/cart"),
                Auth::default(),
                None,
            )
            .await?;
        expect(&reply, StatusCode::CREATED, "create cart")?;
        text(&reply.body["cart_token"])
    }

    async fn add(&self, store: usize, auth: Auth<'_>, seed: Seed, quantity: u32) -> TestResult<()> {
        let reply = self
            .send(
                Method::POST,
                &self.public(store, "/cart/items"),
                auth,
                Some(json!({
                    "product_id": seed.product,
                    "variant_id": seed.variant,
                    "quantity": quantity
                })),
            )
            .await?;
        expect(&reply, StatusCode::OK, "add item")
    }

    /// Carrinho de convidado com uma unidade de um produto novo.
    async fn cart_priced(&self, store: usize, price: &str) -> TestResult<String> {
        let token = self.new_cart(store).await?;
        let seed = seed_product(&self.database, &self.fixture, store, price, 10).await?;
        self.add(store, guest(&token), seed, 1).await?;
        Ok(token)
    }

    /// Toda resposta da cotação é `no-store` e sem dado interno.
    async fn quote(&self, store: usize, auth: Auth<'_>, body: Value) -> TestResult<Reply> {
        let reply = self
            .send(
                Method::POST,
                &self.public(store, "/cart/shipping-quote"),
                auth,
                Some(body),
            )
            .await?;
        ensure(
            reply.cache_control == "no-store",
            format!("quote cache-control {:?}", reply.cache_control),
        )?;
        for field in [
            "tenant_id",
            "cart_id",
            "rules_version",
            "version",
            "fingerprint",
            "postal_code_start",
            "postal_code_end",
            "configured_fee",
            "free_shipping_min_subtotal",
            "subtotal",
            "stock",
            "cost",
        ] {
            ensure(
                !reply.text.contains(field),
                format!("quote exposed {field}: {}", reply.text),
            )?;
        }
        Ok(reply)
    }

    async fn quoted(&self, store: usize, auth: Auth<'_>, postal_code: &str) -> TestResult<Value> {
        let reply = self
            .quote(store, auth, json!({"postal_code": postal_code}))
            .await?;
        expect(&reply, StatusCode::CREATED, "quote")?;
        Ok(reply.body)
    }

    /// Data local da emissão somada a `days`, calculada pelo PostgreSQL.
    async fn local_date(&self, issued_at: &str, timezone: &str, days: i32) -> TestResult<String> {
        Ok(sqlx::query_scalar(
            "SELECT to_char(($1::timestamptz AT TIME ZONE $2)::date + $3, 'YYYY-MM-DD')",
        )
        .bind(issued_at)
        .bind(timezone)
        .bind(days)
        .fetch_one(&self.database)
        .await?)
    }

    async fn quote_count(&self, store: usize) -> TestResult<i64> {
        Ok(
            sqlx::query_scalar("SELECT count(*) FROM shipping_quotes WHERE tenant_id = $1")
                .bind(self.fixture.tenants[store])
                .fetch_one(&self.database)
                .await?,
        )
    }

    async fn configure(&self, store: usize) -> TestResult<()> {
        expect(
            &self.put_settings(store, sample_settings()).await?,
            StatusCode::OK,
            "configure shipping",
        )
    }

    async fn coupon(&self, code: &str) -> TestResult<()> {
        let reply = self
            .send(
                Method::POST,
                "/api/v1/admin/coupons",
                bearer(&self.admin_tokens[A]),
                Some(json!({
                    "code": code,
                    "discount_type": "percentage",
                    "discount_value": "10",
                    "status": "active"
                })),
            )
            .await?;
        expect(&reply, StatusCode::CREATED, "create coupon")
    }

    async fn apply_coupon(&self, token: &str, code: &str) -> TestResult<()> {
        let reply = self
            .send(
                Method::PUT,
                &self.public(A, "/cart/coupon"),
                guest(token),
                Some(json!({"code": code})),
            )
            .await?;
        expect(&reply, StatusCode::OK, "apply coupon")
    }

    /// Consumidor registrado, com carrinho de um item e um endereço; devolve sessão e endereço.
    async fn consumer(&self, name: &str, postal_code: &str) -> TestResult<(String, String)> {
        let email = format!("{name}-{}@example.test", self.fixture.tenants[A].simple());
        let reply = self
            .send(
                Method::POST,
                &self.public(A, "/account/register"),
                Auth::default(),
                Some(json!({"name": "Ana", "email": email, "password": CONSUMER_PASSWORD})),
            )
            .await?;
        expect(&reply, StatusCode::CREATED, "register")?;
        let session = text(&reply.body["session"]["access_token"])?;
        let reply = self
            .send(
                Method::POST,
                &self.public(A, "/cart"),
                bearer(&session),
                None,
            )
            .await?;
        expect(&reply, StatusCode::CREATED, "account cart")?;
        let seed = seed_product(&self.database, &self.fixture, A, "50.00", 10).await?;
        self.add(A, bearer(&session), seed, 1).await?;
        let reply = self
            .send(
                Method::POST,
                &self.public(A, "/account/addresses"),
                bearer(&session),
                Some(json!({
                    "label": "Casa",
                    "recipient_name": "Ana Souza",
                    "postal_code": postal_code,
                    "street": "Av. Paulista",
                    "number": "1000",
                    "district": "Bela Vista",
                    "city": "São Paulo",
                    "state": "SP"
                })),
            )
            .await?;
        expect(&reply, StatusCode::CREATED, "add address")?;
        Ok((session, text(&reply.body["id"])?))
    }
}

#[tokio::test]
async fn a_visitant_quotes_the_cart_by_the_rules_of_the_store() {
    with_api(async |api| {
        let token = api.cart_priced(A, "50.00").await?;
        let reply = api
            .quote(A, guest(&token), json!({"postal_code": "01310100"}))
            .await?;
        refused(
            &reply,
            StatusCode::UNPROCESSABLE_ENTITY,
            "shipping_not_available",
            "store without rules",
        )?;
        api.configure(A).await?;

        let quote = api.quoted(A, guest(&token), "01310-100").await?;
        let issued_at = text(&quote["issued_at"])?;
        let timezone = "America/Sao_Paulo";
        let mut expected = json!({
            "quote_id": quote["quote_id"],
            "postal_code": "01310100",
            "region_name": "Capital SP",
            "preparation_days": 2,
            "options": [
                {
                    "code": "1",
                    "name": "Padrão",
                    "fee": brl("15.00"),
                    "free_shipping_applied": false,
                    "free_shipping_remaining": brl("150.00"),
                    "min_days": 4,
                    "max_days": 6,
                    "earliest_date": api.local_date(&issued_at, timezone, 4).await?,
                    "latest_date": api.local_date(&issued_at, timezone, 6).await?
                },
                {
                    "code": "2",
                    "name": "Expressa",
                    "fee": brl("35.00"),
                    "free_shipping_applied": false,
                    "free_shipping_remaining": null,
                    "min_days": 3,
                    "max_days": 3,
                    "earliest_date": api.local_date(&issued_at, timezone, 3).await?,
                    "latest_date": api.local_date(&issued_at, timezone, 3).await?
                }
            ],
            "timezone": timezone,
            "issued_at": issued_at,
            "expires_at": quote["expires_at"],
            "estimate_only": true
        });
        ensure(quote == expected, format!("unexpected quote: {quote}"))?;
        let lifetime: i64 = sqlx::query_scalar(
            "SELECT extract(epoch FROM $1::timestamptz - $2::timestamptz)::bigint",
        )
        .bind(text(&quote["expires_at"])?)
        .bind(&issued_at)
        .fetch_one(&api.database)
        .await?;
        ensure(lifetime == 1800, format!("validity of {lifetime}s"))?;
        let quote_id = Uuid::parse_str(&text(&quote["quote_id"])?)?;
        let stored: (String, i64, String) = sqlx::query_as(
            "SELECT q.postal_code::text, q.rules_version, \
              (SELECT string_agg(o.fee::text, ',' ORDER BY o.code) FROM shipping_quote_options o \
               WHERE o.tenant_id = q.tenant_id AND o.quote_id = q.id) \
             FROM shipping_quotes q WHERE q.tenant_id = $1 AND q.id = $2",
        )
        .bind(api.fixture.tenants[A])
        .bind(quote_id)
        .fetch_one(&api.database)
        .await?;
        ensure(
            stored == ("01310100".to_owned(), 1, "15.00,35.00".to_owned()),
            format!("unexpected snapshot: {stored:?}"),
        )?;

        // Mesma entrada, mesmo resultado; valores do cliente não têm efeito.
        let reply = api
            .quote(
                A,
                guest(&token),
                json!({"postal_code": "01310100", "fee": brl("0.01"), "total": "0.01",
                       "preparation_days": 0}),
            )
            .await?;
        expect(&reply, StatusCode::CREATED, "client values")?;
        for field in ["quote_id", "issued_at", "expires_at"] {
            expected[field] = reply.body[field].clone();
        }
        ensure(
            reply.body == expected,
            format!("changed quote: {}", reply.text),
        )?;

        for code in ["01000000", "01999999"] {
            api.quoted(A, guest(&token), code).await?;
        }
        let stored = api.quote_count(A).await?;
        for code in ["00999999", "02000000"] {
            let reply = api
                .quote(A, guest(&token), json!({"postal_code": code}))
                .await?;
            refused(
                &reply,
                StatusCode::UNPROCESSABLE_ENTITY,
                "shipping_not_available",
                code,
            )?;
        }
        let address = Uuid::new_v4();
        for body in [
            json!({"postal_code": "0131010"}),
            json!({"postal_code": "ABCDE-FGH"}),
            json!({"postal_code": ""}),
            json!({"postal_code": 1_310_100}),
            json!({"postal_code": "01310100", "address_id": address}),
            json!({"address_id": "not-a-uuid"}),
            json!({}),
        ] {
            let reply = api.quote(A, guest(&token), body.clone()).await?;
            refused(
                &reply,
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_error",
                &body.to_string(),
            )?;
        }
        let reply = api
            .quote(A, guest(&token), json!({"address_id": address}))
            .await?;
        refused(
            &reply,
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "address without session",
        )?;
        let reply = api
            .quote(
                A,
                guest(&token),
                json!({"postal_code": "01310100", "padding": "x".repeat(16 * 1024)}),
            )
            .await?;
        expect(&reply, StatusCode::PAYLOAD_TOO_LARGE, "oversized body")?;
        ensure(
            api.quote_count(A).await? == stored,
            "refused quotes are not stored",
        )
    })
    .await;
}

#[tokio::test]
async fn only_an_accessible_cart_with_something_to_ship_is_quoted() {
    with_api(async |api| {
        api.configure(A).await?;
        api.configure(B).await?;
        let cep = json!({"postal_code": "01310100"});

        let empty = api.new_cart(A).await?;
        let reply = api.quote(A, guest(&empty), cep.clone()).await?;
        refused(
            &reply,
            StatusCode::UNPROCESSABLE_ENTITY,
            "cart_not_quotable",
            "empty cart",
        )?;
        let sold_out = seed_product(&api.database, &api.fixture, A, "10.00", 0).await?;
        api.add(A, guest(&empty), sold_out, 1).await?;
        let reply = api.quote(A, guest(&empty), cep.clone()).await?;
        refused(
            &reply,
            StatusCode::UNPROCESSABLE_ENTITY,
            "cart_not_quotable",
            "only unavailable lines",
        )?;

        let token = api.cart_priced(A, "10.00").await?;
        let foreign = api.cart_priced(B, "10.00").await?;
        let unknown = "f".repeat(64);
        for (store, auth) in [
            (A, Auth::default()),
            (A, guest(&unknown)),
            (A, guest(&foreign)),
            (B, guest(&token)),
            (CLOSED, guest(&token)),
        ] {
            let reply = api.quote(store, auth, cep.clone()).await?;
            refused(&reply, StatusCode::NOT_FOUND, "not_found", "inaccessible")?;
            // Corpo inválido não revela se o carrinho existe.
            let reply = api.quote(store, auth, json!({"postal_code": 1})).await?;
            refused(
                &reply,
                StatusCode::NOT_FOUND,
                "not_found",
                "inaccessible body",
            )?;
        }
        let reply = api
            .send(
                Method::POST,
                "/api/v1/public/stores/loja-inexistente/cart/shipping-quote",
                guest(&token),
                Some(cep.clone()),
            )
            .await?;
        refused(&reply, StatusCode::NOT_FOUND, "not_found", "unknown store")?;
        let reply = api.quote(A, bearer(&unknown), cep.clone()).await?;
        refused(
            &reply,
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "invalid session",
        )?;
        ensure(api.quote_count(A).await? == 0, "nothing was stored")?;
        api.quoted(A, guest(&token), "01310100").await.map(|_| ())
    })
    .await;
}

#[tokio::test]
async fn free_shipping_and_dates_follow_the_cart_and_the_store() {
    with_api(async |api| {
        api.configure(A).await?;
        api.coupon("DEZ").await?;
        for (price, coupon, fee, remaining) in [
            ("199.99", false, "15.00", Some("0.01")),
            ("200.00", false, "0.00", None),
            // 222,21 - 22,22 = 199,99 e 222,22 - 22,22 = 200,00.
            ("222.21", true, "15.00", Some("0.01")),
            ("222.22", true, "0.00", None),
            // O cupom derruba o subtotal abaixo do mínimo.
            ("210.00", true, "15.00", Some("11.00")),
        ] {
            let token = api.cart_priced(A, price).await?;
            if coupon {
                api.apply_coupon(&token, "DEZ").await?;
            }
            let quote = api.quoted(A, guest(&token), "01310100").await?;
            let option = &quote["options"][0];
            ensure(
                option["fee"] == brl(fee)
                    && option["free_shipping_applied"] == remaining.is_none()
                    && option["free_shipping_remaining"] == remaining.map_or(Value::Null, brl),
                format!("{price} coupon {coupon}: {option}"),
            )?;
            ensure(
                quote["options"][1]["fee"] == brl("35.00")
                    && quote["options"][1]["free_shipping_remaining"] == Value::Null,
                "a method without minimum is always charged",
            )?;
        }

        set_store(api, A, true, "America/Noronha").await?;
        let token = api.cart_priced(A, "10.00").await?;
        let quote = api.quoted(A, guest(&token), "01310100").await?;
        let issued_at = text(&quote["issued_at"])?;
        ensure(
            quote["timezone"] == "America/Noronha"
                && quote["options"][0]["earliest_date"]
                    == api
                        .local_date(&issued_at, "America/Noronha", 4)
                        .await?
                        .as_str()
                && quote["options"][0]["latest_date"]
                    == api
                        .local_date(&issued_at, "America/Noronha", 6)
                        .await?
                        .as_str(),
            format!("dates in the store timezone: {quote}"),
        )
    })
    .await;
}

#[tokio::test]
async fn a_consumer_quotes_to_an_own_saved_address() {
    with_api(async |api| {
        api.configure(A).await?;
        let (session, address) = api.consumer("ana", "01987-654").await?;
        let (_, other_address) = api.consumer("bia", "01310-100").await?;

        let reply = api
            .quote(A, bearer(&session), json!({"address_id": address}))
            .await?;
        expect(&reply, StatusCode::CREATED, "own address")?;
        ensure(
            reply.body["postal_code"] == "01987654" && reply.body["region_name"] == "Capital SP",
            format!("unexpected quote: {}", reply.text),
        )?;
        for foreign in [other_address, Uuid::new_v4().to_string()] {
            let reply = api
                .quote(A, bearer(&session), json!({"address_id": foreign}))
                .await?;
            refused(
                &reply,
                StatusCode::NOT_FOUND,
                "not_found",
                "foreign address",
            )?;
        }
        let guest_token = api.cart_priced(A, "10.00").await?;
        let reply = api
            .quote(A, guest(&guest_token), json!({"address_id": address}))
            .await?;
        refused(
            &reply,
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "address without session",
        )?;
        let logged = logs().text();
        ensure(
            logged.contains("01987") && !logged.contains("01987654"),
            "only the postal code prefix is logged",
        )?;
        ensure(
            !logged.contains(&session) && !logged.contains(&guest_token),
            "credentials are never logged",
        )
    })
    .await;
}

/// Instante escolhido pelo teste.
struct ControlledClock(AtomicI64);

impl Clock for ControlledClock {
    fn now_unix(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// A revalidação não autentica nem lê endereços; estes adapters só completam a composição.
struct NoConsumers;

#[async_trait::async_trait]
impl ConsumerAuthenticator for NoConsumers {
    async fn authenticate(
        &self,
        _store_slug: &str,
        _token: Option<&str>,
    ) -> Result<ConsumerIdentity, CartError> {
        Err(CartError::Unauthenticated)
    }
}

#[async_trait::async_trait]
impl ConsumerPostalCodeReader for NoConsumers {
    async fn postal_code(
        &self,
        _store_slug: &str,
        _bearer: &str,
        _address_id: Uuid,
    ) -> Result<String, ShippingApplicationError> {
        Err(ShippingApplicationError::Unauthenticated)
    }
}

/// O que o checkout do Ciclo 7 comporá: adapters e repositórios reais, relógio controlado.
struct Checkout {
    source: SalesCartQuoteSource,
    service: ShippingQuoteService,
    repository: Arc<PgShippingRepository>,
    clock: Arc<ControlledClock>,
}

impl Checkout {
    fn new(database: &PgPool) -> Self {
        let clock = Arc::new(ControlledClock(AtomicI64::new(0)));
        let storefront = Arc::new(PgStorefrontRepository::new(database.clone()));
        let carts = CartService::new(
            Arc::new(StorefrontResolver::new(storefront.clone())),
            Arc::new(PgCartRepository::new(database.clone())),
            storefront.clone(),
            Arc::new(PgInventoryRepository::new(database.clone())),
            Arc::new(CouponEvaluationService::new(Arc::new(
                PgPromotionsRepository::new(database.clone()),
            ))),
            clock.clone(),
            Arc::new(NoConsumers),
        );
        let source = SalesCartQuoteSource::new(carts);
        let repository = Arc::new(PgShippingRepository::new(database.clone()));
        let service = ShippingQuoteService::new(
            Arc::new(source.clone()),
            storefront,
            Arc::new(NoConsumers),
            repository.clone(),
            repository.clone(),
            clock.clone(),
        );
        Self {
            source,
            service,
            repository,
            clock,
        }
    }

    async fn basis(&self, api: &Api, token: &str) -> TestResult<CartQuoteBasis> {
        Ok(self
            .source
            .quote_basis(
                &api.fixture.slug(A),
                &CartCredential::Guest(Some(token.to_owned())),
            )
            .await?)
    }

    /// Cota o carrinho com o relógio no instante dado, e não no horário da execução.
    async fn issue(&self, api: &Api, token: &str, at: i64) -> TestResult<ShippingQuote> {
        self.clock.0.store(at, Ordering::SeqCst);
        Ok(self
            .service
            .quote(
                &api.fixture.slug(A),
                &CartCredential::Guest(Some(token.to_owned())),
                QuoteDestination {
                    postal_code: Some("01310100".to_owned()),
                    address_id: None,
                },
            )
            .await?)
    }
}

fn unix_now() -> TestResult<i64> {
    let elapsed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    Ok(i64::try_from(elapsed.as_secs())?)
}

fn requoted(
    result: Revalidation,
    expected: RevalidationReason,
) -> TestResult<(Option<String>, bool, bool)> {
    match result {
        Revalidation::Requoted {
            reason,
            option,
            fee_changed,
            window_changed,
            ..
        } if reason == expected => Ok((
            option.map(|option| option.fee.to_string()),
            fee_changed,
            window_changed,
        )),
        other => Err(format!("expected {expected:?}, got {other:?}").into()),
    }
}

#[tokio::test]
async fn a_stored_quote_is_revalidated_for_checkout_and_never_rewritten() {
    with_api(async |api| {
        api.configure(A).await?;
        let token = api.cart_priced(A, "50.00").await?;
        let quote = api.quoted(A, guest(&token), "01310100").await?;
        let quote_id = Uuid::parse_str(&text(&quote["quote_id"])?)?;
        let checkout = Checkout::new(&api.database);
        let tenant = TenantId(api.fixture.tenants[A]);
        let basis = checkout.basis(api, &token).await?;
        let original = checkout
            .repository
            .find(tenant, basis.cart_id, quote_id)
            .await?
            .ok_or("the quote was stored")?;
        let issued_at = original.computation.issued_at;
        ensure(
            original.computation.options[0].fee.to_string() == "15.00"
                && original.computation.options[0].earliest_date.to_string()
                    == quote["options"][0]["earliest_date"],
            "the snapshot matches the public answer",
        )?;
        // A cotação lê só a região do CEP, com a versão e o preparo vigentes.
        for (code, expected) in [
            ("01000000", vec!["Capital SP"]),
            ("19999999", vec!["Interior SP"]),
            ("20000000", Vec::new()),
        ] {
            let found = checkout
                .repository
                .applicable(tenant, &PostalCode::parse(code)?)
                .await?;
            let names: Vec<&str> = found
                .rules
                .regions
                .iter()
                .map(|region| region.name.as_str())
                .collect();
            ensure(
                names == expected && found.version == 1 && found.rules.preparation_days == 2,
                format!("{code}: {found:?}"),
            )?;
        }
        checkout.clock.0.store(issued_at + 60, Ordering::SeqCst);
        let service = &checkout.service;
        let current = service
            .revalidate(tenant, &basis, "01310100", quote_id, "1")
            .await?;
        ensure(
            current
                == Revalidation::Current {
                    quote: original.clone(),
                    option: original.computation.options[0].clone(),
                },
            format!("unexpected current quote: {current:?}"),
        )?;
        ensure(api.quote_count(A).await? == 1, "current persists nothing")?;

        let moved = service
            .revalidate(tenant, &basis, "01310200", quote_id, "1")
            .await?;
        requoted(moved, RevalidationReason::PostalCodeChanged)?;
        checkout
            .clock
            .0
            .store(original.computation.expires_at, Ordering::SeqCst);
        let expired = service
            .revalidate(tenant, &basis, "01310100", quote_id, "1")
            .await?;
        requoted(expired, RevalidationReason::Expired)?;
        checkout.clock.0.store(issued_at + 60, Ordering::SeqCst);

        let extra = seed_product(&api.database, &api.fixture, A, "5.00", 10).await?;
        api.add(A, guest(&token), extra, 1).await?;
        let grown = checkout.basis(api, &token).await?;
        let cart_changed = service
            .revalidate(tenant, &grown, "01310100", quote_id, "1")
            .await?;
        requoted(cart_changed, RevalidationReason::CartChanged)?;

        let mut settings = sample_settings();
        settings["regions"][0]["methods"][0]["fee"] = brl("18.00");
        expect(
            &api.put_settings(A, settings.clone()).await?,
            StatusCode::OK,
            "change fee",
        )?;
        let changed = service
            .revalidate(tenant, &basis, "01310100", quote_id, "1")
            .await?;
        // O carrinho informado é o da emissão: o motivo é a regra.
        let (fee, fee_changed, _) = requoted(changed, RevalidationReason::RulesChanged)?;
        ensure(
            fee.as_deref() == Some("18.00") && fee_changed,
            "the new fee is reported",
        )?;

        settings["regions"][0]["methods"] = json!([settings["regions"][0]["methods"][0]]);
        expect(
            &api.put_settings(A, settings).await?,
            StatusCode::OK,
            "remove method",
        )?;
        let removed = service
            .revalidate(tenant, &basis, "01310100", quote_id, "2")
            .await?;
        let (option, ..) = requoted(removed, RevalidationReason::RulesChanged)?;
        ensure(option.is_none(), "the removed method is unavailable")?;

        let kept = checkout
            .repository
            .find(tenant, basis.cart_id, quote_id)
            .await?;
        ensure(
            kept == Some(original),
            "the original quote keeps its values",
        )?;
        let other = TenantId(api.fixture.tenants[B]);
        let mut foreign = basis.clone();
        foreign.tenant_id = other;
        let result = service
            .revalidate(other, &foreign, "01310100", quote_id, "1")
            .await?;
        ensure(
            result == Revalidation::NotFound,
            format!("a quote of another store: {result:?}"),
        )?;

        sqlx::query("DELETE FROM sales_carts WHERE tenant_id = $1 AND id = $2")
            .bind(tenant.0)
            .bind(basis.cart_id)
            .execute(&api.database)
            .await?;
        ensure(
            api.quote_count(A).await? == 0,
            "removing the cart removes its quotes",
        )
    })
    .await;
}

#[tokio::test]
async fn the_checkout_adapter_confirms_only_an_unchanged_price_and_window() {
    with_api(async |api| {
        api.configure(A).await?;
        let token = api.cart_priced(A, "50.00").await?;
        let checkout = Checkout::new(&api.database);
        let adapter = ShippingCheckoutAdapter::new(checkout.service.clone());
        let tenant = TenantId(api.fixture.tenants[A]);
        let basis = checkout.basis(api, &token).await?;
        // Meio-dia em São Paulo: vencer a cotação, 30 minutos depois, não muda o dia.
        let midnight_utc = unix_now()?.div_euclid(86_400) * 86_400;
        let issued_at = midnight_utc + 15 * 3600;
        let stored = checkout.issue(api, &token, issued_at).await?;
        let quote_id = stored.id;
        let request = DeliveryRequest {
            tenant_id: tenant,
            cart_id: basis.cart_id,
            cart_fingerprint: basis.fingerprint.clone(),
            subtotal_after_discount: basis.subtotal_after_discount,
            has_purchasable_line: true,
            postal_code: "01310100".to_owned(),
            quote_id,
            method_code: "1".to_owned(),
        };
        checkout.clock.0.store(issued_at + 60, Ordering::SeqCst);
        let confirmed = adapter.confirm(&request).await?;
        ensure(
            confirmed.quote_id == quote_id
                && confirmed.method_name == "Padrão"
                && confirmed.fee.to_string() == "15.00"
                && confirmed.earliest_date
                    == stored.computation.options[0].earliest_date.to_string()
                && confirmed.latest_date == stored.computation.options[0].latest_date.to_string(),
            format!("current: {confirmed:?}"),
        )?;

        checkout
            .clock
            .0
            .store(stored.computation.expires_at, Ordering::SeqCst);
        let renewed = adapter.confirm(&request).await?;
        ensure(
            renewed.quote_id != quote_id && renewed.fee == confirmed.fee,
            format!("expired without change: {renewed:?}"),
        )?;
        // 23:45 em São Paulo: ao vencer já é outro dia, e a janela de entrega muda.
        let late = checkout
            .issue(api, &token, midnight_utc + 2 * 3600 + 45 * 60)
            .await?;
        checkout
            .clock
            .0
            .store(late.computation.expires_at, Ordering::SeqCst);
        let overnight = DeliveryRequest {
            quote_id: late.id,
            ..request.clone()
        };
        ensure(
            adapter.confirm(&overnight).await == Err(DeliveryError::QuoteChanged),
            "the window moved with the day",
        )?;
        checkout.clock.0.store(issued_at + 60, Ordering::SeqCst);

        let outside = DeliveryRequest {
            postal_code: "20000000".to_owned(),
            ..request.clone()
        };
        ensure(
            adapter.confirm(&outside).await == Err(DeliveryError::NotAvailable),
            "outside the served area",
        )?;
        let foreign = DeliveryRequest {
            cart_id: Uuid::new_v4(),
            ..request.clone()
        };
        ensure(
            adapter.confirm(&foreign).await == Err(DeliveryError::NotFound),
            "a quote of another cart",
        )?;

        let mut settings = sample_settings();
        settings["regions"][0]["methods"][0]["fee"] = brl("18.00");
        expect(
            &api.put_settings(A, settings.clone()).await?,
            StatusCode::OK,
            "change fee",
        )?;
        ensure(
            adapter.confirm(&request).await == Err(DeliveryError::QuoteChanged),
            "the fee changed",
        )?;
        settings["regions"][0]["methods"] = json!([settings["regions"][0]["methods"][0]]);
        expect(
            &api.put_settings(A, settings).await?,
            StatusCode::OK,
            "remove method",
        )?;
        let second = DeliveryRequest {
            method_code: "2".to_owned(),
            ..request.clone()
        };
        ensure(
            adapter.confirm(&second).await == Err(DeliveryError::MethodUnavailable),
            "the method was removed",
        )
    })
    .await;
}

// --- Ciclo 9: limpeza oportunista de cotações vencidas (ADR-036) ---

/// Cópias de uma cotação, com uma opção cada, vencidas há `age` (por exemplo `'-8 days'`).
async fn aged_quotes(
    database: &PgPool,
    quote: &str,
    age: &str,
    count: i32,
) -> TestResult<Vec<Uuid>> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "INSERT INTO shipping_quotes (id, tenant_id, cart_id, postal_code, region_name, \
          region_postal_code_start, region_postal_code_end, preparation_days, rules_version, \
          timezone, utc_offset_minutes, subtotal_after_discount, cart_fingerprint, issued_at, \
          expires_at) \
         SELECT gen_random_uuid(), tenant_id, cart_id, postal_code, region_name, \
          region_postal_code_start, region_postal_code_end, preparation_days, rules_version, \
          timezone, utc_offset_minutes, subtotal_after_discount, cart_fingerprint, \
          now() - interval '60 days', now() + $2::interval - n * interval '1 second' \
         FROM shipping_quotes, generate_series(1, $3) AS n WHERE id = $1::uuid RETURNING id",
    )
    .bind(quote)
    .bind(age)
    .bind(count)
    .fetch_all(database)
    .await?;
    sqlx::query(
        "INSERT INTO shipping_quote_options (tenant_id, quote_id, code, name, configured_fee, \
          free_shipping_min_subtotal, fee, free_shipping_applied, transit_min_days, \
          transit_max_days, min_days, max_days, earliest_date, latest_date) \
         SELECT o.tenant_id, q.id, o.code, o.name, o.configured_fee, \
          o.free_shipping_min_subtotal, o.fee, o.free_shipping_applied, o.transit_min_days, \
          o.transit_max_days, o.min_days, o.max_days, o.earliest_date, o.latest_date \
         FROM shipping_quote_options o, shipping_quotes q \
         WHERE o.quote_id = $1::uuid AND q.id = ANY($2)",
    )
    .bind(quote)
    .bind(&ids)
    .execute(database)
    .await?;
    Ok(ids)
}

async fn remaining_quotes(database: &PgPool, ids: &[Uuid]) -> TestResult<i64> {
    Ok(
        sqlx::query_scalar("SELECT count(*) FROM shipping_quotes WHERE id = ANY($1)")
            .bind(ids)
            .fetch_one(database)
            .await?,
    )
}

#[tokio::test]
async fn quoting_removes_a_bounded_batch_of_old_quotes_of_the_store() {
    with_api(async |api| {
        api.configure(A).await?;
        api.configure(B).await?;
        let database = &api.database;
        let destination = json!({"postal_code": "01310100"});
        let cart = api.cart_priced(A, "10.00").await?;
        let base = text(&api.quoted(A, guest(&cart), "01310100").await?["quote_id"])?;
        let other = api.cart_priced(B, "10.00").await?;
        let foreign_base = text(&api.quoted(B, guest(&other), "01310100").await?["quote_id"])?;
        let locked = aged_quotes(database, &base, "-20 days", 1).await?;
        let due = aged_quotes(database, &base, "-8 days", 25).await?;
        let grace = aged_quotes(database, &base, "-3 days", 2).await?;
        let foreign = aged_quotes(database, &foreign_base, "-20 days", 3).await?;

        let mut holder = database.begin().await?;
        sqlx::query("SELECT id FROM shipping_quotes WHERE id = $1 FOR UPDATE")
            .bind(locked[0])
            .execute(&mut *holder)
            .await?;
        api.quote(A, guest(&cart), destination.clone()).await?;
        ensure(
            remaining_quotes(database, &due).await? == 5,
            "a batch of twenty",
        )?;
        ensure(remaining_quotes(database, &locked).await? == 1, "locked")?;
        holder.rollback().await?;

        api.quote(A, guest(&cart), destination.clone()).await?;
        ensure(remaining_quotes(database, &due).await? == 0, "the rest")?;
        ensure(remaining_quotes(database, &locked).await? == 0, "unlocked")?;
        ensure(
            remaining_quotes(database, &grace).await? == 2,
            "seven days of grace",
        )?;
        ensure(
            remaining_quotes(database, &foreign).await? == 3,
            "another store",
        )?;

        // A falha da limpeza não muda a resposta.
        let tenant = api.fixture.tenants[A];
        let stuck = aged_quotes(database, &base, "-9 days", 2).await?;
        let name = format!("fail_quote_cleanup_{}", tenant.simple());
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "CREATE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN RAISE EXCEPTION 'planned'; END $$; \
             CREATE TRIGGER {name} BEFORE DELETE ON shipping_quotes FOR EACH ROW \
             WHEN (OLD.tenant_id = '{tenant}') EXECUTE FUNCTION {name}()"
        )))
        .execute(database)
        .await?;
        let reply = api.quote(A, guest(&cart), destination).await;
        let kept = remaining_quotes(database, &stuck).await;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "DROP TRIGGER {name} ON shipping_quotes; DROP FUNCTION {name}()"
        )))
        .execute(database)
        .await?;
        expect(&reply?, StatusCode::CREATED, "quote with failing cleanup")?;
        ensure(kept? == 2, "nothing was removed")
    })
    .await;
}
