//! Jornadas de venda por HTTP (Parte 2, Ciclo 9, P2-45), com as cotas padrão: da vitrine à
//! entrega, a última unidade cancelada, a loja que muda no meio da compra e o pedido vencido.
//!
//! Cada jornada cria e remove um banco próprio no servidor de `TEST_DATABASE_URL`, para não
//! dividir as cotas: `cargo test --locked --test store_journey_api`.

#[path = "support/store.rs"]
mod support;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    io,
    sync::{Arc, Mutex},
};
use support::*;
use uuid::Uuid;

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

fn capture_logs() -> Logs {
    let logs = Logs::default();
    let writer = logs.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();
    logs
}

// --- Comprador ---

const BUYER_PHONE: &str = "+55 11 98888-7777";
const BUYER_STREET: &str = "Travessa Inexistente";
const BUYER_NAME: &str = "Compradora Ficticia Jornada";

/// Chaves que nenhuma resposta pública pode ter.
const PRIVATE_KEYS: [&str; 12] = [
    "cost",
    "unit_cost",
    "margin",
    "supplier",
    "stock",
    "balance",
    "on_hand",
    "reserved",
    "available_quantity",
    "draft",
    "tenant_id",
    "password",
];

fn private_keys(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if PRIVATE_KEYS
                    .iter()
                    .any(|private| key.contains(private) && key != "password_reset")
                {
                    found.push(key.clone());
                }
                private_keys(child, found);
            }
        }
        Value::Array(items) => {
            for item in items {
                private_keys(item, found);
            }
        }
        _ => {}
    }
}

/// Todas as respostas públicas passam por aqui.
struct Shop<'a> {
    app: &'a App,
    store: &'a Store,
}

impl Shop<'_> {
    async fn call(
        &self,
        status: StatusCode,
        method: Method,
        path: &str,
        headers: &[(&'static str, String)],
        body: Option<Value>,
    ) -> TestResult<Value> {
        let reply = self
            .app
            .expect(
                status,
                method,
                &self.store.public(path),
                headers,
                body.as_ref(),
            )
            .await?;
        let mut found = Vec::new();
        private_keys(&reply, &mut found);
        ensure(
            found.is_empty(),
            format!("{path} exposes {found:?}: {reply}"),
        )?;
        Ok(reply)
    }

    async fn get(&self, path: &str) -> TestResult<Value> {
        self.call(StatusCode::OK, Method::GET, path, &[], None)
            .await
    }
}

async fn admin(
    app: &App,
    store: &Store,
    status: StatusCode,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> TestResult<Value> {
    let mut headers = store.staff().to_vec();
    headers.push(("idempotency-key", Uuid::new_v4().to_string()));
    app.expect(
        status,
        method,
        &format!("/api/v1/admin{path}"),
        &headers,
        body.as_ref(),
    )
    .await
}

/// O que o lojista publica.
struct Catalog {
    product: Uuid,
    variant: Uuid,
}

async fn set_up(app: &App, store: &Store) -> TestResult<Catalog> {
    use Method as M;
    const OK: StatusCode = StatusCode::OK;
    const CREATED: StatusCode = StatusCode::CREATED;
    let merchant = async |status, method, path: &str, body| {
        admin(app, store, status, method, path, body).await
    };

    merchant(
        OK,
        M::PUT,
        "/storefront/store-information",
        Some(json!({
            "display_name": "Ateliê Exemplo",
            "description": "Moda autoral",
            "contact_email": "contato@example.com",
            "social_links": {},
            "seo": {"title": "Ateliê Exemplo", "description": "Moda"}
        })),
    )
    .await?;
    merchant(OK, M::POST, "/storefront/store-information/publish", None).await?;
    let page = merchant(
        CREATED,
        M::POST,
        "/storefront/pages",
        Some(json!({"slug": "trocas", "title": "Trocas", "body": "Até 30 dias.", "seo": {}})),
    )
    .await?;
    let page = text(&page["id"])?;
    merchant(
        OK,
        M::POST,
        &format!("/storefront/pages/{page}/publish"),
        None,
    )
    .await?;

    let product = merchant(
        CREATED,
        M::POST,
        "/catalog/products",
        Some(json!({"name": "Camisa Linho", "price": "120.00"})),
    )
    .await?;
    let product = id_of(&product["id"])?;
    let variant = merchant(
        CREATED,
        M::POST,
        &format!("/catalog/products/{product}/variants"),
        Some(json!({
            "name": "P",
            "sku": "LINHO-P",
            "options": [{"name": "Tamanho", "value": "P"}]
        })),
    )
    .await?;
    let variant = id_of(&variant["id"])?;
    merchant(
        StatusCode::NO_CONTENT,
        M::POST,
        &format!("/catalog/products/{product}/activate"),
        None,
    )
    .await?;
    merchant(
        OK,
        M::PUT,
        &format!("/inventory/variants/{variant}/stock"),
        Some(json!({"quantity": 10})),
    )
    .await?;
    merchant(
        OK,
        M::POST,
        &format!("/storefront/products/{product}/publish"),
        None,
    )
    .await?;

    let collection = merchant(
        CREATED,
        M::POST,
        "/storefront/collections",
        Some(json!({"name": "Verão", "slug": "verao", "description": "Peças leves"})),
    )
    .await?;
    let collection = text(&collection["id"])?;
    merchant(
        OK,
        M::POST,
        &format!("/storefront/collections/{collection}/products"),
        Some(json!({"product_id": product})),
    )
    .await?;
    merchant(
        OK,
        M::POST,
        &format!("/storefront/collections/{collection}/publish"),
        None,
    )
    .await?;
    merchant(
        CREATED,
        M::POST,
        "/storefront/homepage/sections",
        Some(json!({"kind": "featured_collection", "collection_id": collection})),
    )
    .await?;
    merchant(OK, M::POST, "/storefront/homepage/publish", None).await?;

    open_for_sales(app, store, "Capital").await?;
    merchant(
        CREATED,
        M::POST,
        "/coupons",
        Some(json!({
            "code": "BEMVINDA",
            "discount_type": "fixed_brl",
            "discount_value": "10.00",
            "priority": 0,
            "status": "active"
        })),
    )
    .await?;
    Ok(Catalog { product, variant })
}

/// Da vitrine ao carrinho: o que um visitante lê antes de comprar.
async fn discover(shop: &Shop<'_>, catalog: &Catalog) -> TestResult<()> {
    let information = shop.get("/store-information").await?;
    ensure(
        information["display_name"] == "Ateliê Exemplo",
        information.to_string(),
    )?;
    for path in [
        "/pages",
        "/pages/trocas",
        "/homepage",
        "/banners",
        "/collections/verao",
        "/categories",
        "/products?available_only=true",
    ] {
        shop.get(path).await?;
    }
    let product = shop.get("/products/camisa-linho").await?;
    ensure(
        product.to_string().contains(&catalog.variant.to_string())
            && product.to_string().contains("120.00"),
        product.to_string(),
    )
}

/// Carrinho com cupom e cotação, depois o checkout; devolve o corpo da resposta.
async fn buy(
    shop: &Shop<'_>,
    catalog: &Catalog,
    session: Option<&str>,
    email: &str,
) -> TestResult<Value> {
    // Com conta, o carrinho começa como visitante e é juntado no login.
    let cart = shop
        .call(StatusCode::CREATED, Method::POST, "/cart", &[], None)
        .await?;
    let guest = [("x-cart-token", text(&cart["cart_token"])?)];
    shop.call(
        StatusCode::OK,
        Method::POST,
        "/cart/items",
        &guest,
        Some(json!({
            "product_id": catalog.product,
            "variant_id": catalog.variant,
            "quantity": 1
        })),
    )
    .await?;
    let headers = match session {
        Some(session) => {
            let both = [bearer(session), guest[0].clone()];
            shop.call(StatusCode::OK, Method::POST, "/cart/merge", &both, None)
                .await?;
            vec![bearer(session)]
        }
        None => guest.to_vec(),
    };
    shop.call(
        StatusCode::OK,
        Method::PUT,
        "/cart/coupon",
        &headers,
        Some(json!({"code": "BEMVINDA"})),
    )
    .await?;
    let cart = shop
        .call(StatusCode::OK, Method::GET, "/cart", &headers, None)
        .await?;
    ensure(
        cart["total"]["amount"] == "110.00" && cart["ready_for_checkout"] == true,
        cart.to_string(),
    )?;
    let quote = shop
        .call(
            StatusCode::CREATED,
            Method::POST,
            "/cart/shipping-quote",
            &headers,
            Some(json!({"postal_code": POSTAL_CODE})),
        )
        .await?;
    let mut body = checkout_body(
        &quote["quote_id"],
        &json!([{"variant_id": catalog.variant, "height_cm": 170}]),
    );
    body["shipping_address"]["street"] = json!(BUYER_STREET);
    body["shipping_address"]["recipient_name"] = json!(BUYER_NAME);
    if session.is_none() {
        body["contact"] = json!({"name": BUYER_NAME, "email": email, "phone": BUYER_PHONE});
    }
    let mut headers = headers;
    headers.push(("idempotency-key", Uuid::new_v4().to_string()));
    shop.call(
        StatusCode::CREATED,
        Method::POST,
        "/checkout",
        &headers,
        Some(body),
    )
    .await
}

/// O lojista vê o aviso, confirma, expede e registra a entrega.
async fn fulfill(app: &App, store: &Store, order: Uuid) -> TestResult<()> {
    let notices = admin(
        app,
        store,
        StatusCode::OK,
        Method::GET,
        "/notifications?limit=100",
        None,
    )
    .await?;
    let notice = notices
        .as_array()
        .ok_or("notifications")?
        .iter()
        .find(|notice| notice["resource_id"] == json!(order))
        .ok_or("the order must raise a notice")?;
    let notice = text(&notice["id"])?;
    admin(
        app,
        store,
        StatusCode::OK,
        Method::PUT,
        &format!("/notifications/{notice}/read"),
        None,
    )
    .await?;
    let path = format!("/orders/{order}");
    admin(app, store, StatusCode::OK, Method::GET, &path, None).await?;
    admin(
        app,
        store,
        StatusCode::OK,
        Method::POST,
        &format!("{path}/confirm"),
        None,
    )
    .await?;
    admin(
        app,
        store,
        StatusCode::CREATED,
        Method::POST,
        &format!("{path}/shipment"),
        Some(json!({"carrier": "Correios", "tracking_code": "BR000000000"})),
    )
    .await?;
    // O relógio do processo, arredondado para baixo: um instante futuro é recusado.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    admin(
        app,
        store,
        StatusCode::CREATED,
        Method::POST,
        &format!("{path}/shipment/events"),
        Some(json!({"kind": "delivered", "occurred_at": now})),
    )
    .await?;
    Ok(())
}

async fn journey(app: &App, database: &PgPool, logs: &Logs) -> TestResult<()> {
    let store = add_store(app, database, "journey").await?;
    let catalog = set_up(app, &store).await?;
    let shop = Shop { app, store: &store };
    discover(&shop, &catalog).await?;

    // Convidado.
    let guest_email = "convidada@example.test";
    let placed = buy(&shop, &catalog, None, guest_email).await?;
    let guest_order = id_of(&placed["order"]["id"])?;
    let guest_token = text(&placed["order_access_token"])?;

    // Conta.
    let account_email = "cliente@example.test";
    let registered = shop
        .call(
            StatusCode::CREATED,
            Method::POST,
            "/account/register",
            &[],
            Some(json!({"name": BUYER_NAME, "email": account_email, "password": PASSWORD})),
        )
        .await?;
    ensure(
        registered["session"]["access_token"].is_string(),
        "registration opens a session",
    )?;
    let session = shop
        .call(
            StatusCode::OK,
            Method::POST,
            "/account/login",
            &[],
            Some(json!({"email": account_email, "password": PASSWORD})),
        )
        .await?;
    let session = text(&session["access_token"])?;
    let consumer = [bearer(&session)];
    shop.call(
        StatusCode::OK,
        Method::PUT,
        "/account/profile",
        &consumer,
        Some(json!({"name": BUYER_NAME, "phone": BUYER_PHONE})),
    )
    .await?;
    let mut address = address();
    address["label"] = json!("Casa");
    shop.call(
        StatusCode::CREATED,
        Method::POST,
        "/account/addresses",
        &consumer,
        Some(address),
    )
    .await?;
    shop.call(StatusCode::OK, Method::GET, "/account", &consumer, None)
        .await?;
    let placed = buy(&shop, &catalog, Some(&session), account_email).await?;
    let account_order = id_of(&placed["order"]["id"])?;

    for order in [guest_order, account_order] {
        fulfill(app, &store, order).await?;
    }

    let guest_view = shop
        .call(
            StatusCode::OK,
            Method::GET,
            &format!("/orders/{guest_order}"),
            &[("x-order-token", guest_token.clone())],
            None,
        )
        .await?;
    let account_view = shop
        .call(
            StatusCode::OK,
            Method::GET,
            &format!("/orders/{account_order}"),
            &consumer,
            None,
        )
        .await?;
    shop.call(StatusCode::OK, Method::GET, "/orders", &consumer, None)
        .await?;
    for view in [&guest_view, &account_view] {
        // A venda termina sem pagamento: nada no sistema o afirma recebido.
        ensure(
            view["status"] == "confirmed"
                && view["payment_status"] == "pending"
                && view["total"] == "125.00",
            view.to_string(),
        )?;
    }

    let metrics = admin(
        app,
        &store,
        StatusCode::OK,
        Method::GET,
        &metrics_path(database).await?,
        None,
    )
    .await?;
    ensure(
        metrics["orders"] == 2 && metrics["total"] == "250.00" && metrics["discount"] == "20.00",
        metrics.to_string(),
    )?;
    let stock = admin(
        app,
        &store,
        StatusCode::OK,
        Method::GET,
        &format!("/inventory/variants/{}/stock", catalog.variant),
        None,
    )
    .await?;
    ensure(stock["quantity"] == 8, stock.to_string())?;
    shop.call(
        StatusCode::NO_CONTENT,
        Method::POST,
        "/account/logout",
        &consumer,
        None,
    )
    .await?;

    let captured = logs.text();
    ensure(!captured.is_empty(), "the logs must be captured")?;
    for secret in [
        guest_email,
        account_email,
        BUYER_PHONE,
        BUYER_STREET,
        BUYER_NAME,
        PASSWORD,
        &guest_token,
        &session,
        &store.token,
    ] {
        ensure(
            !captured.contains(secret),
            format!("the logs carry personal data or a credential: {secret}"),
        )?;
    }
    Ok(())
}

async fn metrics_path(database: &PgPool) -> TestResult<String> {
    Ok(sqlx::query_scalar(
        "SELECT format('/sales/metrics?from=%s&to=%s', (now() - interval '5 days')::date, \
         (now() + interval '1 day')::date)",
    )
    .fetch_one(database)
    .await?)
}

/// Uma jornada sobre banco próprio, com as cotas padrão (ADR-020, ADR-036): um `429` a quebra.
async fn with_app(prefix: &str, run: impl AsyncFnOnce(&App, &PgPool) -> TestResult<()>) {
    let outcome = async {
        let temporary = TemporaryDatabase::create(prefix).await?;
        let outcome: TestResult<()> = async {
            let database = migrated(&temporary.url).await?;
            let url = temporary.url.clone();
            let app = App::spawn(|config| {
                config.database_url = url.into();
                config.auth_rate_limit_per_minute = 30;
                config.store_read_rate_limit_per_minute = 600;
                config.store_write_rate_limit_per_minute = 120;
            })
            .await?;
            let outcome = run(&app, &database).await;
            database.close().await;
            outcome
        }
        .await;
        temporary.remove().await?;
        outcome
    };
    let result: TestResult<()> = outcome.await;
    result.unwrap_or_else(|error| panic!("journey failed: {error}"));
}

#[tokio::test]
async fn a_sale_goes_from_the_storefront_to_delivery_without_payment() {
    let logs = capture_logs();
    with_app("journey", async |app, database| {
        journey(app, database, &logs).await
    })
    .await;
}

// --- Vitrine, reserva, cupom e pedido juntos ---

const SINGLE_USE: &str = "UMAVEZ";

/// A loja montada com uma única unidade e um cupom de um único uso.
async fn set_up_last_unit(app: &App, store: &Store) -> TestResult<Product> {
    let Catalog { product, variant } = set_up(app, store).await?;
    admin(
        app,
        store,
        StatusCode::OK,
        Method::PUT,
        &format!("/inventory/variants/{variant}/stock"),
        Some(json!({"quantity": 1})),
    )
    .await?;
    admin(
        app,
        store,
        StatusCode::CREATED,
        Method::POST,
        "/coupons",
        Some(json!({
            "code": SINGLE_USE,
            "discount_type": "fixed_brl",
            "discount_value": "20.00",
            "priority": 0,
            "status": "active",
            "usage_limit": 1
        })),
    )
    .await?;
    Ok(Product { product, variant })
}

impl Shop<'_> {
    /// Exige que o detalhe, a lista e o filtro de disponíveis digam a mesma coisa.
    async fn expect_on_sale(&self, expected: bool, moment: &str) -> TestResult<()> {
        let state = if expected {
            "purchasable"
        } else {
            "unavailable"
        };
        let detail = self.get("/products/camisa-linho").await?;
        let list = self.get("/products").await?;
        let available = self.get("/products?available_only=true").await?;
        ensure(
            detail["variants"][0]["purchase_state"] == state
                && list["items"][0]["purchase_state"] == state
                && available["total"] == u64::from(expected),
            format!("{moment}: expected {state}, got {detail} {list} {available}"),
        )
    }

    /// Exige a recusa e o código de erro.
    async fn refuse(
        &self,
        (status, code): (StatusCode, &str),
        method: Method,
        path: &str,
        headers: &[(&'static str, String)],
        body: Option<Value>,
    ) -> TestResult<()> {
        let reply = self.call(status, method, path, headers, body).await?;
        ensure(
            reply["error"]["code"] == code,
            format!("{path}: expected {code}, got {reply}"),
        )
    }

    async fn refuse_checkout(&self, ready: &Ready, code: (StatusCode, &str)) -> TestResult<()> {
        let key = Uuid::new_v4().to_string();
        self.refuse(
            code,
            Method::POST,
            "/checkout",
            &ready.headers(&key),
            Some(ready.body.clone()),
        )
        .await
    }

    async fn place(&self, ready: &Ready) -> TestResult<Placed> {
        place(self.app, self.store, ready, &Uuid::new_v4().to_string()).await
    }

    /// O comprador cota de novo o mesmo carrinho.
    async fn quote_again(&self, ready: &mut Ready) -> TestResult<()> {
        let quote = self
            .call(
                StatusCode::CREATED,
                Method::POST,
                "/cart/shipping-quote",
                std::slice::from_ref(&ready.credential),
                Some(json!({"postal_code": POSTAL_CODE})),
            )
            .await?;
        ready.body["shipping_quote_id"] = quote["quote_id"].clone();
        Ok(())
    }

    async fn cart(&self, ready: &Ready) -> TestResult<Value> {
        self.call(
            StatusCode::OK,
            Method::GET,
            "/cart",
            std::slice::from_ref(&ready.credential),
            None,
        )
        .await
    }

    async fn order(&self, placed: &Placed) -> TestResult<Value> {
        self.call(
            StatusCode::OK,
            Method::GET,
            &format!("/orders/{}", placed.id),
            &[("x-order-token", placed.token.clone())],
            None,
        )
        .await
    }

    async fn guest_cart(&self, product: Product, coupon: Option<&str>) -> TestResult<Ready> {
        let email = format!("comprador-{}@example.test", Uuid::new_v4().simple());
        ready_cart(self.app, self.store, &[product], None, &email, coupon).await
    }
}

/// Quantas vezes o cupom de uso único conta como usado para o lojista.
async fn uses(app: &App, store: &Store) -> TestResult<i64> {
    let coupons = admin(
        app,
        store,
        StatusCode::OK,
        Method::GET,
        "/coupons?limit=100",
        None,
    )
    .await?;
    coupons
        .as_array()
        .and_then(|coupons| coupons.iter().find(|coupon| coupon["code"] == SINGLE_USE))
        .and_then(|coupon| coupon["redemption_count"].as_i64())
        .ok_or_else(|| format!("redemption count: {coupons}").into())
}

async fn metrics(app: &App, database: &PgPool, store: &Store) -> TestResult<Value> {
    let path = metrics_path(database).await?;
    admin(app, store, StatusCode::OK, Method::GET, &path, None).await
}

fn orders_in(metrics: &Value, status: &str) -> Option<i64> {
    metrics["by_status"]
        .as_array()?
        .iter()
        .find(|entry| entry["status"] == status)?["orders"]
        .as_i64()
}

async fn stock(app: &App, store: &Store, variant: Uuid) -> TestResult<Value> {
    let stock = admin(
        app,
        store,
        StatusCode::OK,
        Method::GET,
        &format!("/inventory/variants/{variant}/stock"),
        None,
    )
    .await?;
    Ok(stock["quantity"].clone())
}

/// O segundo comprador leva a unidade e o cupom que o primeiro pedido devolveu.
async fn sell_returned_unit(
    shop: &Shop<'_>,
    database: &PgPool,
    product: Product,
    second: &mut Ready,
    closed_as: &str,
) -> TestResult<()> {
    let (app, store) = (shop.app, shop.store);
    shop.call(
        StatusCode::OK,
        Method::PUT,
        "/cart/coupon",
        std::slice::from_ref(&second.credential),
        Some(json!({"code": SINGLE_USE})),
    )
    .await?;
    shop.quote_again(second).await?;
    let sold = shop.place(second).await?;
    shop.expect_on_sale(false, "sold again").await?;
    ensure(uses(app, store).await? == 1, "the coupon is used once")?;
    ensure(
        stock(app, store, product.variant).await? == 1,
        "a reservation does not write stock off",
    )?;
    fulfill(app, store, sold.id).await?;
    let view = shop.order(&sold).await?;
    ensure(
        view["status"] == "confirmed" && view["total"] == "115.00",
        view.to_string(),
    )?;
    ensure(
        stock(app, store, product.variant).await? == 0,
        "one unit left the store",
    )?;
    shop.expect_on_sale(false, "shipped").await?;
    let metrics = metrics(app, database, store).await?;
    ensure(
        metrics["orders"] == 1
            && metrics["total"] == "115.00"
            && metrics["discount"] == "20.00"
            && orders_in(&metrics, "confirmed") == Some(1)
            && orders_in(&metrics, closed_as) == Some(1)
            && orders_in(&metrics, "awaiting_payment") == Some(0),
        metrics.to_string(),
    )
}

#[tokio::test]
async fn a_cancelled_order_gives_the_last_unit_and_the_coupon_to_the_next_buyer() {
    with_app("cancelled", async |app, database| {
        let store = add_store(app, database, "cancelled").await?;
        let product = set_up_last_unit(app, &store).await?;
        let shop = Shop { app, store: &store };
        shop.expect_on_sale(true, "before any order").await?;

        // Os dois chegam ao checkout com a mesma unidade.
        let first = shop.guest_cart(product, Some(SINGLE_USE)).await?;
        let mut second = shop.guest_cart(product, None).await?;
        let placed = shop.place(&first).await?;
        shop.expect_on_sale(false, "reserved").await?;
        ensure(uses(app, &store).await? == 1, "the coupon is used")?;
        ensure(
            shop.cart(&second).await?["ready_for_checkout"] == false,
            "the other cart is no longer ready",
        )?;
        shop.refuse_checkout(
            &second,
            (StatusCode::UNPROCESSABLE_ENTITY, "cart_not_ready"),
        )
        .await?;

        let cancelled = shop
            .call(
                StatusCode::OK,
                Method::POST,
                &format!("/orders/{}/cancel", placed.id),
                &[("x-order-token", placed.token.clone())],
                None,
            )
            .await?;
        ensure(
            cancelled["status"] == "cancelled" && cancelled["total"] == "115.00",
            cancelled.to_string(),
        )?;
        shop.expect_on_sale(true, "cancelled").await?;
        ensure(uses(app, &store).await? == 0, "the coupon is back")?;
        sell_returned_unit(&shop, database, product, &mut second, "cancelled").await
    })
    .await;
}

#[tokio::test]
async fn an_expired_order_puts_the_unit_back_on_sale_without_anyone_reading_it() {
    with_app("expired", async |app, database| {
        let store = add_store(app, database, "expired").await?;
        let product = set_up_last_unit(app, &store).await?;
        let shop = Shop { app, store: &store };
        let first = shop.guest_cart(product, Some(SINGLE_USE)).await?;
        let mut second = shop.guest_cart(product, None).await?;
        let placed = shop.place(&first).await?;

        // O relógio não é ajustável por HTTP: o pedido e a reserva é que envelhecem.
        age(database, "71 hours").await?;
        shop.expect_on_sale(false, "still within 72 hours").await?;
        age(database, "61 minutes").await?;
        shop.expect_on_sale(true, "after 72 hours").await?;

        sell_returned_unit(&shop, database, product, &mut second, "expired").await?;

        let view = shop.order(&placed).await?;
        ensure(
            view["status"] == "expired" && view["payment_status"] == "cancelled",
            view.to_string(),
        )?;
        shop.refuse(
            (StatusCode::CONFLICT, "order_not_cancellable"),
            Method::POST,
            &format!("/orders/{}/cancel", placed.id),
            &[("x-order-token", placed.token.clone())],
            None,
        )
        .await?;
        admin(
            app,
            &store,
            StatusCode::CONFLICT,
            Method::POST,
            &format!("/orders/{}/confirm", placed.id),
            None,
        )
        .await?;
        // Ler e recusar o vencido não devolve a unidade nem o cupom outra vez.
        shop.expect_on_sale(false, "the expired order was read")
            .await?;
        ensure(uses(app, &store).await? == 1, "the coupon stays used")
    })
    .await;
}

/// Envelhece os pedidos e as reservas; o banco é só desta jornada.
async fn age(database: &PgPool, by: &str) -> TestResult<()> {
    for statement in [
        "UPDATE sales_orders SET created_at = created_at - $1::interval, \
         expires_at = expires_at - $1::interval",
        "UPDATE inventory_stock_reservations SET created_at = created_at - $1::interval, \
         expires_at = expires_at - $1::interval",
    ] {
        let aged = sqlx::query(statement).bind(by).execute(database).await?;
        ensure(aged.rows_affected() == 1, "one order and one reservation")?;
    }
    Ok(())
}

#[tokio::test]
async fn a_store_that_changes_mid_purchase_is_reviewed_and_keeps_past_orders() {
    with_app("changed", async |app, database| {
        let store = add_store(app, database, "changed").await?;
        let Catalog { product, variant } = set_up(app, &store).await?;
        let shop = Shop { app, store: &store };
        let publication = async |action: &str| {
            let path = format!("/storefront/products/{product}/{action}");
            admin(app, &store, StatusCode::OK, Method::POST, &path, None).await
        };
        let product = Product { product, variant };

        let earlier = shop.guest_cart(product, None).await?;
        let earlier = shop.place(&earlier).await?;
        let mut buyer = shop.guest_cart(product, None).await?;
        buyer.body["expected_total"] = json!("135.00");

        // Preço e nome mudam com o comprador já no checkout.
        admin(
            app,
            &store,
            StatusCode::NO_CONTENT,
            Method::PUT,
            &format!("/catalog/products/{}", product.product),
            Some(json!({
                "name": "Camisa Linho Nova",
                "slug": "camisa-linho",
                "price": "150.00"
            })),
        )
        .await?;
        shop.refuse_checkout(&buyer, (StatusCode::CONFLICT, "checkout_total_changed"))
            .await?;
        let cart = shop.cart(&buyer).await?;
        ensure(
            cart["total"]["amount"] == "150.00" && cart["ready_for_checkout"] == true,
            cart.to_string(),
        )?;
        shop.quote_again(&mut buyer).await?;
        buyer.body["expected_total"] = json!("165.00");

        // O produto sai do ar e volta.
        publication("unpublish").await?;
        shop.call(
            StatusCode::NOT_FOUND,
            Method::GET,
            "/products/camisa-linho",
            &[],
            None,
        )
        .await?;
        shop.refuse_checkout(&buyer, (StatusCode::UNPROCESSABLE_ENTITY, "cart_not_ready"))
            .await?;
        publication("publish").await?;
        let placed = shop.place(&buyer).await?;

        // O pedido anterior segue até a entrega com o que foi comprado.
        fulfill(app, &store, earlier.id).await?;
        for (order, name, price, total) in [
            (&earlier, "Camisa Linho", "120.00", "135.00"),
            (&placed, "Camisa Linho Nova", "150.00", "165.00"),
        ] {
            let view = shop.order(order).await?;
            ensure(
                view["items"][0]["product_name"] == name
                    && view["items"][0]["unit_price"] == price
                    && view["total"] == total,
                view.to_string(),
            )?;
        }
        // As recusas não deixaram pedido.
        let metrics = metrics(app, database, &store).await?;
        ensure(
            metrics["total"] == "135.00"
                && orders_in(&metrics, "confirmed") == Some(1)
                && orders_in(&metrics, "awaiting_payment") == Some(1),
            metrics.to_string(),
        )
    })
    .await;
}
