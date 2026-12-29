//! Fixtures por HTTP das suítes transversais da loja (Parte 2, Ciclo 9).
//!
//! Cada alvo usa só parte destes auxiliares.
#![allow(dead_code)]

use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
};
use reqwest::{Client, Method, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgPool};
use std::{env, error::Error};
use uuid::Uuid;

pub type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

pub const PASSWORD: &str = "store-suite-password-123";

pub fn ensure(condition: bool, message: impl Into<String>) -> TestResult<()> {
    if condition {
        Ok(())
    } else {
        Err(message.into().into())
    }
}

pub fn text(value: &Value) -> TestResult<String> {
    Ok(value
        .as_str()
        .ok_or_else(|| format!("expected a string, got {value}"))?
        .to_owned())
}

pub fn id_of(value: &Value) -> TestResult<Uuid> {
    Ok(Uuid::parse_str(&text(value)?)?)
}

pub fn database_url() -> String {
    env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"))
}

pub async fn migrated(url: &str) -> TestResult<PgPool> {
    let database = connect_database(url).await?;
    run_migrations(&database).await?;
    Ok(database)
}

pub fn bearer(token: &str) -> (&'static str, String) {
    ("authorization", format!("Bearer {token}"))
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub text: String,
    pub body: Value,
}

pub struct App {
    pub base: String,
    pub client: Client,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for App {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl App {
    /// A aplicação inteira sobre o banco de `DATABASE_URL`, ajustada por `configure`.
    pub async fn spawn(configure: impl FnOnce(&mut AppConfig)) -> TestResult<Self> {
        let mut config = AppConfig::from_env()?;
        configure(&mut config);
        let app = build_app(config).await?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let server = tokio::spawn(async move {
            let served = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await;
            if let Err(error) = served {
                eprintln!("test server stopped: {error}");
            }
        });
        Ok(Self {
            base,
            client: Client::new(),
            server,
        })
    }

    /// Limites de requisição fora do caminho das suítes que não os observam.
    pub async fn unlimited() -> TestResult<Self> {
        Self::spawn(|config| {
            config.auth_rate_limit_per_minute = 100_000;
            config.store_read_rate_limit_per_minute = 100_000;
            config.store_write_rate_limit_per_minute = 100_000;
        })
        .await
    }

    pub async fn send(
        &self,
        method: Method,
        path: &str,
        headers: &[(&'static str, String)],
        body: Option<&Value>,
    ) -> TestResult<Reply> {
        let mut request = self.client.request(method, format!("{}{path}", self.base));
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await?;
        let status = response.status();
        let headers = response.headers().clone();
        let text = response.text().await?;
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        Ok(Reply {
            status,
            headers,
            text,
            body,
        })
    }

    /// Como [`App::send`], exigindo o status.
    pub async fn expect(
        &self,
        status: StatusCode,
        method: Method,
        path: &str,
        headers: &[(&'static str, String)],
        body: Option<&Value>,
    ) -> TestResult<Value> {
        let reply = self.send(method.clone(), path, headers, body).await?;
        ensure(
            reply.status == status,
            format!(
                "{method} {path}: expected {status}, got {} {}",
                reply.status, reply.text
            ),
        )?;
        Ok(reply.body)
    }

    /// Sessão administrativa com a loja selecionada.
    pub async fn staff_login(&self, email: &str, tenant: Uuid) -> TestResult<String> {
        let session = self
            .expect(
                StatusCode::OK,
                Method::POST,
                "/api/v1/auth/login",
                &[],
                Some(&json!({"email": email, "password": PASSWORD})),
            )
            .await?;
        let token = text(&session["access_token"])?;
        self.expect(
            StatusCode::OK,
            Method::PUT,
            "/api/v1/identity/tenant",
            &[bearer(&token)],
            Some(&json!({"tenant_id": tenant})),
        )
        .await?;
        Ok(token)
    }
}

/// Uma loja com o proprietário já autenticado.
pub struct Store {
    pub id: Uuid,
    pub slug: String,
    pub owner: Uuid,
    pub token: String,
}

impl Store {
    pub fn public(&self, path: &str) -> String {
        format!("/api/v1/public/stores/{}{path}", self.slug)
    }

    pub fn staff(&self) -> [(&'static str, String); 1] {
        [bearer(&self.token)]
    }
}

/// Usuário com um papel na loja; devolve o id e o e-mail.
pub async fn add_member(database: &PgPool, tenant: Uuid, role: &str) -> TestResult<(Uuid, String)> {
    let user = Uuid::new_v4();
    let email = format!("suite-staff-{}@example.test", user.simple());
    let password_hash = Argon2::default()
        .hash_password(PASSWORD.as_bytes())?
        .to_string();
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
        .bind(user)
        .bind(&email)
        .bind(password_hash)
        .execute(database)
        .await?;
    sqlx::query(
        "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(user)
    .bind(tenant)
    .bind(role == "owner")
    .bind(role)
    .execute(database)
    .await?;
    Ok((user, email))
}

/// Loja e proprietário, os únicos dados criados fora da API.
pub async fn add_store(app: &App, database: &PgPool, prefix: &str) -> TestResult<Store> {
    let id = Uuid::new_v4();
    let slug = format!("{prefix}-{}", id.simple());
    sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Loja', $2)")
        .bind(id)
        .bind(&slug)
        .execute(database)
        .await?;
    let (owner, email) = add_member(database, id, "owner").await?;
    let token = app.staff_login(&email, id).await?;
    Ok(Store {
        id,
        slug,
        owner,
        token,
    })
}

pub async fn remove_stores(database: &PgPool, tenants: &[Uuid]) -> TestResult<()> {
    let users: Vec<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM memberships WHERE tenant_id = ANY($1)")
            .bind(tenants)
            .fetch_all(database)
            .await?;
    sqlx::query("DELETE FROM auth_sessions WHERE user_id = ANY($1)")
        .bind(&users)
        .execute(database)
        .await?;
    for statement in [
        "DELETE FROM promotions_coupon_redemptions WHERE tenant_id = ANY($1)",
        "DELETE FROM promotions_coupons WHERE tenant_id = ANY($1)",
        "DELETE FROM tenants WHERE id = ANY($1)",
    ] {
        sqlx::query(statement)
            .bind(tenants)
            .execute(database)
            .await?;
    }
    sqlx::query("DELETE FROM users WHERE id = ANY($1)")
        .bind(&users)
        .execute(database)
        .await?;
    Ok(())
}

/// Abre a loja e configura uma região de entrega para o CEP [`POSTAL_CODE`].
pub async fn open_for_sales(app: &App, store: &Store, region: &str) -> TestResult<()> {
    app.expect(
        StatusCode::OK,
        Method::PUT,
        "/api/v1/admin/storefront/settings",
        &store.staff(),
        Some(&json!({"is_open": true, "timezone": "America/Recife"})),
    )
    .await?;
    app.expect(
        StatusCode::OK,
        Method::PUT,
        "/api/v1/admin/shipping/settings",
        &store.staff(),
        Some(&shipping_rules(region)),
    )
    .await?;
    Ok(())
}

pub const POSTAL_CODE: &str = "01310100";

pub fn shipping_rules(region: &str) -> Value {
    json!({
        "preparation_days": 2,
        "regions": [{
            "name": region,
            "postal_code_start": "01000000",
            "postal_code_end": "01999999",
            "methods": [{
                "name": "Padrão",
                "fee": {"amount": "15.00", "currency": "BRL"},
                "transit_min_days": 2,
                "transit_max_days": 4
            }]
        }]
    })
}

#[derive(Clone, Copy, Debug)]
pub struct Product {
    pub product: Uuid,
    pub variant: Uuid,
}

/// Produto publicado e `active` com uma variante "P", direto no banco. `name` também é o slug.
pub async fn add_product(
    database: &PgPool,
    store: &Store,
    name: &str,
    price: &str,
    stock: i64,
) -> TestResult<Product> {
    let product = Uuid::new_v4();
    let variant = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO catalog_products (id, tenant_id, name, slug, status, price) \
         VALUES ($1, $2, $3, $3, 'active', $4::numeric)",
    )
    .bind(product)
    .bind(store.id)
    .bind(name)
    .bind(price)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO storefront_product_publications \
         (tenant_id, product_id, published_by_user_id) VALUES ($1, $2, $3)",
    )
    .bind(store.id)
    .bind(product)
    .bind(store.owner)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO catalog_variants \
         (id, tenant_id, product_id, sku, option_signature, name) \
         VALUES ($1, $2, $3, $4, $4, 'P')",
    )
    .bind(variant)
    .bind(store.id)
    .bind(product)
    .bind(format!("SKU-{}", variant.simple()))
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO catalog_variant_options \
         (tenant_id, product_id, variant_id, option_name, option_name_key, option_value, \
          option_value_key) \
         VALUES ($1, $2, $3, 'Tamanho', 'tamanho', 'P', 'p')",
    )
    .bind(store.id)
    .bind(product)
    .bind(variant)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO inventory_stock_balances (tenant_id, location_id, variant_id, quantity) \
         SELECT tenant_id, id, $2, $3 FROM inventory_locations WHERE tenant_id = $1",
    )
    .bind(store.id)
    .bind(variant)
    .bind(stock)
    .execute(database)
    .await?;
    Ok(Product { product, variant })
}

/// Consumidor registrado na loja: sessão.
pub async fn register(app: &App, store: &Store, email: &str) -> TestResult<String> {
    let account = app
        .expect(
            StatusCode::CREATED,
            Method::POST,
            &store.public("/account/register"),
            &[],
            Some(&json!({"name": "Conta Ficticia", "email": email, "password": PASSWORD})),
        )
        .await?;
    text(&account["session"]["access_token"])
}

/// Carrinho já cotado e o corpo do checkout que o consome.
pub struct Ready {
    pub credential: (&'static str, String),
    pub body: Value,
}

impl Ready {
    pub fn headers(&self, key: &str) -> [(&'static str, String); 2] {
        [self.credential.clone(), ("idempotency-key", key.to_owned())]
    }
}

/// Carrinho com uma unidade de cada produto, cotado; `session` é a do consumidor, sem ela o
/// carrinho é de convidado e `email` é o contato.
pub async fn ready_cart(
    app: &App,
    store: &Store,
    products: &[Product],
    session: Option<&str>,
    email: &str,
    coupon: Option<&str>,
) -> TestResult<Ready> {
    let credential = match session {
        Some(session) => {
            app.send(
                Method::POST,
                &store.public("/cart"),
                &[bearer(session)],
                None,
            )
            .await?;
            bearer(session)
        }
        None => {
            let cart = app
                .expect(
                    StatusCode::CREATED,
                    Method::POST,
                    &store.public("/cart"),
                    &[],
                    None,
                )
                .await?;
            ("x-cart-token", text(&cart["cart_token"])?)
        }
    };
    let headers = [credential.clone()];
    for product in products {
        app.expect(
            StatusCode::OK,
            Method::POST,
            &store.public("/cart/items"),
            &headers,
            Some(&json!({
                "product_id": product.product,
                "variant_id": product.variant,
                "quantity": 1
            })),
        )
        .await?;
    }
    if let Some(code) = coupon {
        app.expect(
            StatusCode::OK,
            Method::PUT,
            &store.public("/cart/coupon"),
            &headers,
            Some(&json!({"code": code})),
        )
        .await?;
    }
    let quote = app
        .expect(
            StatusCode::CREATED,
            Method::POST,
            &store.public("/cart/shipping-quote"),
            &headers,
            Some(&json!({"postal_code": POSTAL_CODE})),
        )
        .await?;
    let heights: Vec<Value> = products
        .iter()
        .map(|product| json!({"variant_id": product.variant, "height_cm": 172}))
        .collect();
    let mut body = checkout_body(&quote["quote_id"], &Value::Array(heights));
    if session.is_none() {
        body["contact"] = json!({
            "name": "Compradora Ficticia",
            "email": email,
            "phone": "+55 11 90000-0000"
        });
    }
    Ok(Ready { credential, body })
}

pub fn checkout_body(quote_id: &Value, items: &Value) -> Value {
    json!({
        "shipping_address": address(),
        "shipping_quote_id": quote_id,
        "shipping_method_code": "1",
        "items": items
    })
}

pub fn address() -> Value {
    json!({
        "recipient_name": "Recebedora Ficticia",
        "postal_code": POSTAL_CODE,
        "street": "Rua Ficticia",
        "number": "100",
        "district": "Centro",
        "city": "São Paulo",
        "state": "SP",
        "country": "BR"
    })
}

/// Um pedido criado pela API: id e, para convidado, o token de acesso.
pub struct Placed {
    pub id: Uuid,
    pub token: String,
}

pub async fn place(app: &App, store: &Store, ready: &Ready, key: &str) -> TestResult<Placed> {
    let reply = app
        .expect(
            StatusCode::CREATED,
            Method::POST,
            &store.public("/checkout"),
            &ready.headers(key),
            Some(&ready.body),
        )
        .await?;
    Ok(Placed {
        id: id_of(&reply["order"]["id"])?,
        token: reply["order_access_token"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    })
}

/// Banco próprio no servidor de `TEST_DATABASE_URL`, para o que não pode ser dividido com as
/// outras suítes (gatilhos de teste, cotas padrão).
pub struct TemporaryDatabase {
    pub url: String,
    name: String,
}

impl TemporaryDatabase {
    pub async fn create(prefix: &str) -> TestResult<Self> {
        let admin_url = database_url();
        let name = format!("fdc_{prefix}_{}", Uuid::new_v4().simple());
        let (base, rest) = admin_url
            .rsplit_once('/')
            .ok_or("database URL without database")?;
        let query = rest.find('?').map_or("", |index| &rest[index..]);
        let url = format!("{base}/{name}{query}");
        let mut admin = PgConnection::connect(&admin_url).await?;
        sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
            .execute(&mut admin)
            .await?;
        Ok(Self { url, name })
    }

    pub async fn remove(self) -> TestResult<()> {
        let mut admin = PgConnection::connect(&database_url()).await?;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE {} WITH (FORCE)",
            self.name
        )))
        .execute(&mut admin)
        .await?;
        Ok(())
    }
}
