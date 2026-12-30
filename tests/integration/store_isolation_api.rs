//! Matriz de isolamento entre lojas de todas as rotas da Parte 2 (Ciclo 9, P2-41).
//!
//! Requer `TEST_DATABASE_URL` e `DATABASE_URL` apontando para a mesma base dedicada:
//! `cargo test --locked --test store_isolation_api`.

#[path = "support/store.rs"]
mod support;

use fdc_backend::config::{SuperFreteConfig, SuperFreteEndpoints, SuperFreteOAuth};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{collections::BTreeSet, fs, path::Path, sync::OnceLock};
use support::*;
use uuid::Uuid;

// --- Matriz ---

/// Quem chama a rota; define as credenciais testadas.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Who {
    Anonymous,
    Consumer,
    Cart,
    /// Carrinho de convidado somado à sessão do consumidor (`cart/merge`).
    Merge,
    Order,
    Staff,
    /// Leitura aberta a todos os papéis: não há papel sem a permissão.
    StaffAnyRole,
}

/// Corpo a partir dos identificadores do alvo e dos de quem chama.
type Body = fn(&Ids, &Ids) -> Option<Value>;

struct Row {
    method: Method,
    route: &'static str,
    who: Who,
    /// Corpo montado com os identificadores de uma loja.
    body: Body,
    /// O corpo cita recursos de uma loja.
    body_refers: bool,
}

fn row(method: Method, route: &'static str, who: Who) -> Row {
    Row {
        method,
        route,
        who,
        body: |_, _| None,
        body_refers: false,
    }
}

impl Row {
    fn body(mut self, body: Body) -> Self {
        self.body = body;
        self
    }

    fn refers(mut self, body: Body) -> Self {
        self.body = body;
        self.body_refers = true;
        self
    }

    fn label(&self) -> String {
        format!("{} {}", self.method, self.route)
    }

    /// Há um identificador, no caminho ou no corpo, que pode ser o de outra loja.
    fn targets_a_resource(&self) -> bool {
        self.body_refers || self.route.replace("{store_slug}", "").contains('{')
    }
}

fn matrix() -> Vec<Row> {
    use Who::{Anonymous, Cart, Consumer, Merge, Order, Staff, StaffAnyRole};
    let get = |route, who| row(Method::GET, route, who);
    let post = |route, who| row(Method::POST, route, who);
    let put = |route, who| row(Method::PUT, route, who);
    let delete = |route, who| row(Method::DELETE, route, who);
    vec![
        // Conteúdo e catálogo públicos.
        get(
            "/api/v1/public/stores/{store_slug}/store-information",
            Anonymous,
        ),
        get("/api/v1/public/stores/{store_slug}/pages", Anonymous),
        get(
            "/api/v1/public/stores/{store_slug}/pages/{page_slug}",
            Anonymous,
        ),
        get("/api/v1/public/stores/{store_slug}/banners", Anonymous),
        get("/api/v1/public/stores/{store_slug}/homepage", Anonymous),
        get(
            "/api/v1/public/stores/{store_slug}/collections/{collection_slug}",
            Anonymous,
        ),
        get(
            "/api/v1/public/stores/{store_slug}/images/{image_id}",
            Anonymous,
        ),
        get("/api/v1/public/stores/{store_slug}/categories", Anonymous),
        get("/api/v1/public/stores/{store_slug}/products", Anonymous),
        get(
            "/api/v1/public/stores/{store_slug}/products/{product_slug}",
            Anonymous,
        ),
        get(
            "/api/v1/public/stores/{store_slug}/products/{product_slug}/photo",
            Anonymous,
        ),
        get(
            "/api/v1/public/stores/{store_slug}/variant-photos/{photo_id}",
            Anonymous,
        ),
        // Conta do consumidor.
        get("/api/v1/public/stores/{store_slug}/account", Consumer),
        post(
            "/api/v1/public/stores/{store_slug}/account/register",
            Anonymous,
        )
        .body(|ids, _| {
            Some(json!({"name": "Conta Nova", "email": ids.email, "password": PASSWORD}))
        }),
        post(
            "/api/v1/public/stores/{store_slug}/account/login",
            Anonymous,
        )
        .refers(|ids, _| Some(json!({"email": ids.email, "password": PASSWORD}))),
        post(
            "/api/v1/public/stores/{store_slug}/account/password-reset",
            Anonymous,
        )
        .refers(|ids, _| Some(json!({"email": ids.email}))),
        post(
            "/api/v1/public/stores/{store_slug}/account/password-reset/confirm",
            Anonymous,
        )
        .body(|_, _| Some(json!({"token": "0".repeat(43), "new_password": PASSWORD}))),
        put(
            "/api/v1/public/stores/{store_slug}/account/profile",
            Consumer,
        )
        .body(|_, _| Some(json!({"name": "Conta Alterada", "phone": null}))),
        get(
            "/api/v1/public/stores/{store_slug}/account/addresses",
            Consumer,
        ),
        post(
            "/api/v1/public/stores/{store_slug}/account/addresses",
            Consumer,
        )
        .body(|_, _| Some(account_address())),
        get(
            "/api/v1/public/stores/{store_slug}/account/addresses/{address_id}",
            Consumer,
        ),
        put(
            "/api/v1/public/stores/{store_slug}/account/addresses/{address_id}",
            Consumer,
        )
        .body(|_, _| Some(account_address())),
        put(
            "/api/v1/public/stores/{store_slug}/account/addresses/{address_id}/default",
            Consumer,
        ),
        delete(
            "/api/v1/public/stores/{store_slug}/account/addresses/{address_id}",
            Consumer,
        ),
        // Carrinho, frete, checkout e pedidos.
        get("/api/v1/public/stores/{store_slug}/cart", Cart),
        post("/api/v1/public/stores/{store_slug}/cart", Anonymous),
        post("/api/v1/public/stores/{store_slug}/cart/items", Cart).refers(|ids, _| {
            Some(json!({"product_id": ids.product, "variant_id": ids.variant, "quantity": 1}))
        }),
        put(
            "/api/v1/public/stores/{store_slug}/cart/items/{variant_id}",
            Cart,
        )
        .body(|_, _| Some(json!({"quantity": 2}))),
        delete(
            "/api/v1/public/stores/{store_slug}/cart/items/{variant_id}",
            Cart,
        ),
        put("/api/v1/public/stores/{store_slug}/cart/coupon", Cart)
            .refers(|ids, _| Some(json!({"code": ids.coupon_code}))),
        delete("/api/v1/public/stores/{store_slug}/cart/coupon", Cart),
        post("/api/v1/public/stores/{store_slug}/cart/merge", Merge),
        post(
            "/api/v1/public/stores/{store_slug}/cart/shipping-quote",
            Cart,
        )
        .refers(|ids, _| Some(json!({"address_id": ids.address}))),
        // Convidado citando a cotação de outra loja; consumidor citando o endereço.
        post("/api/v1/public/stores/{store_slug}/checkout", Cart).refers(|ids, own| {
            let mut body = checkout_body(
                &json!(ids.quote),
                &json!([{"variant_id": own.variant, "height_cm": 172}]),
            );
            body["contact"] = json!({"name": "Compradora", "email": "c@example.test"});
            Some(body)
        }),
        post("/api/v1/public/stores/{store_slug}/checkout", Consumer).refers(|ids, own| {
            Some(json!({
                "shipping_address_id": ids.address,
                "shipping_quote_id": own.quote,
                "shipping_method_code": "1",
                "items": [{"variant_id": own.variant, "height_cm": 172}]
            }))
        }),
        get("/api/v1/public/stores/{store_slug}/orders", Consumer),
        get(
            "/api/v1/public/stores/{store_slug}/orders/{order_id}",
            Order,
        ),
        post(
            "/api/v1/public/stores/{store_slug}/orders/{order_id}/cancel",
            Order,
        ),
        // Administração: frete.
        get("/api/v1/admin/shipping/settings", Staff),
        put("/api/v1/admin/shipping/settings", Staff)
            .body(|_, _| Some(shipping_rules("Regiao alterada"))),
        get("/api/v1/admin/shipping/carrier", Staff),
        put("/api/v1/admin/shipping/carrier", Staff)
            .body(|_, _| Some(json!({"enabled": true, "origin_postal_code": "50000123"}))),
        post("/api/v1/admin/shipping/carrier/connection", Staff),
        put("/api/v1/admin/shipping/carrier/connection", Staff)
            .body(|_, _| Some(json!({"code": "codigo", "state": "A".repeat(64)}))),
        delete("/api/v1/admin/shipping/carrier/connection", Staff),
        // Malformado: recusado antes de qualquer chamada externa.
        put("/api/v1/admin/shipping/carrier/token", Staff)
            .body(|_, _| Some(json!({"token": "duas palavras"}))),
        // Administração: informações, páginas e banners.
        get("/api/v1/admin/storefront/store-information", Staff),
        put("/api/v1/admin/storefront/store-information", Staff)
            .body(|_, _| Some(information("Loja alterada"))),
        post("/api/v1/admin/storefront/store-information/publish", Staff),
        get("/api/v1/admin/storefront/store-information/logo", Staff),
        put("/api/v1/admin/storefront/store-information/logo", Staff),
        delete("/api/v1/admin/storefront/store-information/logo", Staff),
        get("/api/v1/admin/storefront/pages", Staff),
        post("/api/v1/admin/storefront/pages", Staff).body(|_, _| Some(page("pagina-nova"))),
        get("/api/v1/admin/storefront/pages/{page_id}", Staff),
        put("/api/v1/admin/storefront/pages/{page_id}", Staff)
            .body(|_, _| Some(page("pagina-alterada"))),
        delete("/api/v1/admin/storefront/pages/{page_id}", Staff),
        post("/api/v1/admin/storefront/pages/{page_id}/publish", Staff),
        post("/api/v1/admin/storefront/pages/{page_id}/schedule", Staff)
            .body(|_, _| Some(schedule())),
        post("/api/v1/admin/storefront/pages/{page_id}/unpublish", Staff),
        get("/api/v1/admin/storefront/banners", Staff),
        post("/api/v1/admin/storefront/banners", Staff).body(|_, _| Some(banner("Novo"))),
        get("/api/v1/admin/storefront/banners/{banner_id}", Staff),
        put("/api/v1/admin/storefront/banners/{banner_id}", Staff)
            .body(|_, _| Some(banner("Alterado"))),
        delete("/api/v1/admin/storefront/banners/{banner_id}", Staff),
        post(
            "/api/v1/admin/storefront/banners/{banner_id}/publish",
            Staff,
        ),
        post(
            "/api/v1/admin/storefront/banners/{banner_id}/schedule",
            Staff,
        )
        .body(|_, _| Some(schedule())),
        post(
            "/api/v1/admin/storefront/banners/{banner_id}/unpublish",
            Staff,
        ),
        get("/api/v1/admin/storefront/banners/{banner_id}/image", Staff),
        put("/api/v1/admin/storefront/banners/{banner_id}/image", Staff),
        delete("/api/v1/admin/storefront/banners/{banner_id}/image", Staff),
        // Administração: coleções, homepage, loja e domínios.
        get("/api/v1/admin/storefront/collections", Staff),
        post("/api/v1/admin/storefront/collections", Staff)
            .body(|_, _| Some(json!({"name": "Nova", "slug": "nova", "description": "x"}))),
        get(
            "/api/v1/admin/storefront/collections/{collection_id}",
            Staff,
        ),
        put(
            "/api/v1/admin/storefront/collections/{collection_id}",
            Staff,
        )
        .body(|_, _| Some(json!({"name": "Alterada", "slug": "alterada", "description": "x"}))),
        delete(
            "/api/v1/admin/storefront/collections/{collection_id}",
            Staff,
        ),
        post(
            "/api/v1/admin/storefront/collections/{collection_id}/publish",
            Staff,
        ),
        post(
            "/api/v1/admin/storefront/collections/{collection_id}/unpublish",
            Staff,
        ),
        post(
            "/api/v1/admin/storefront/collections/{collection_id}/products",
            Staff,
        )
        .refers(|ids, _| Some(json!({"product_id": ids.product}))),
        put(
            "/api/v1/admin/storefront/collections/{collection_id}/products/order",
            Staff,
        )
        .refers(|ids, _| Some(json!({"product_ids": [ids.product]}))),
        delete(
            "/api/v1/admin/storefront/collections/{collection_id}/products/{product_id}",
            Staff,
        ),
        get("/api/v1/admin/storefront/homepage", Staff),
        post("/api/v1/admin/storefront/homepage/sections", Staff).refers(|ids, _| {
            Some(json!({"kind": "featured_collection", "collection_id": ids.collection}))
        }),
        put("/api/v1/admin/storefront/homepage/sections/order", Staff)
            .refers(|ids, _| Some(json!({"section_ids": [ids.section]}))),
        put(
            "/api/v1/admin/storefront/homepage/sections/{section_id}",
            Staff,
        )
        .body(|_, _| Some(json!({"kind": "text", "title": "Sobre", "body": "Texto"}))),
        delete(
            "/api/v1/admin/storefront/homepage/sections/{section_id}",
            Staff,
        ),
        post("/api/v1/admin/storefront/homepage/publish", Staff),
        post("/api/v1/admin/storefront/homepage/unpublish", Staff),
        get("/api/v1/admin/storefront/settings", Staff),
        put("/api/v1/admin/storefront/settings", Staff)
            .body(|_, _| Some(json!({"is_open": true, "timezone": "America/Recife"}))),
        get("/api/v1/admin/storefront/domains", Staff),
        post("/api/v1/admin/storefront/domains", Staff)
            .body(|_, _| Some(json!({"hostname": Ids::missing().hostname}))),
        delete("/api/v1/admin/storefront/domains/{domain_id}", Staff),
        get("/api/v1/admin/storefront/products", Staff),
        get("/api/v1/admin/storefront/products/{product_id}", Staff),
        post(
            "/api/v1/admin/storefront/products/{product_id}/publish",
            Staff,
        ),
        post(
            "/api/v1/admin/storefront/products/{product_id}/unpublish",
            Staff,
        ),
        // Administração: pedidos, indicadores, avisos e cupons.
        get("/api/v1/admin/orders", Staff),
        get("/api/v1/admin/orders/{order_id}", Staff),
        post("/api/v1/admin/orders/{order_id}/confirm", Staff),
        post("/api/v1/admin/orders/{order_id}/cancel", Staff)
            .body(|_, _| Some(json!({"reason": "other", "note": "teste"}))),
        post("/api/v1/admin/orders/{order_id}/shipment", Staff)
            .body(|_, _| Some(json!({"carrier": "Correios", "tracking_code": "AA1"}))),
        post("/api/v1/admin/orders/{order_id}/shipment/events", Staff)
            .body(|_, _| Some(json!({"kind": "in_transit", "occurred_at": 1_700_000_000}))),
        get("/api/v1/admin/sales/metrics", Staff),
        get("/api/v1/admin/notifications", StaffAnyRole),
        put(
            "/api/v1/admin/notifications/{notification_id}/read",
            StaffAnyRole,
        ),
        get("/api/v1/admin/coupons", Staff),
        post("/api/v1/admin/coupons", Staff).body(|_, _| Some(coupon("NOVO10"))),
        get("/api/v1/admin/coupons/{coupon_id}", Staff),
        put("/api/v1/admin/coupons/{coupon_id}", Staff).body(|_, _| Some(coupon("ALTERADO10"))),
        delete("/api/v1/admin/coupons/{coupon_id}", Staff),
        // Encerra a sessão do consumidor: por último.
        post(
            "/api/v1/public/stores/{store_slug}/account/logout",
            Consumer,
        ),
    ]
}

/// SuperFrete configurado em uma porta fechada: as rotas funcionam sem falar com serviço externo.
fn unreachable_superfrete() -> SuperFreteConfig {
    let closed = |path: &str| format!("http://127.0.0.1:9/{path}");
    SuperFreteConfig {
        oauth: Some(SuperFreteOAuth {
            client_id: "client".to_owned(),
            client_secret: "segredo-ficticio".to_owned().into(),
            redirect_uri: "http://localhost:5173/frete/retorno".to_owned(),
        }),
        user_agent: "FDC tests (contato@example.test)".to_owned(),
        credentials_key: "0a".repeat(32).into(),
        endpoints: SuperFreteEndpoints {
            authorize_url: closed("authorize"),
            token_url: closed("token"),
            calculator_url: closed("calculator"),
        },
    }
}

// --- Completude ---

/// Prefixos dos caminhos entregues pela Parte 2.
const PART_TWO_PREFIXES: [&str; 7] = [
    "/api/v1/public/stores/",
    "/api/v1/admin/storefront",
    "/api/v1/admin/shipping",
    "/api/v1/admin/orders",
    "/api/v1/admin/sales",
    "/api/v1/admin/notifications",
    "/api/v1/admin/coupons",
];

fn sources(directory: &Path, found: &mut Vec<String>) -> TestResult<()> {
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            sources(&path, found)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(fs::read_to_string(path)?);
        }
    }
    Ok(())
}

/// `MÉTODO caminho` de cada `.route("…", …)` de um arquivo.
fn declared_routes(source: &str) -> TestResult<Vec<String>> {
    let mut routes = Vec::new();
    for (start, _) in source.match_indices(".route(") {
        let arguments = &source[start + ".route(".len()..];
        let mut depth = 1_usize;
        let mut end = None;
        for (index, character) in arguments.char_indices() {
            match character {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                end = Some(index);
                break;
            }
        }
        let call = &arguments[..end.ok_or("unbalanced route call")?];
        // Um caminho que não é literal escaparia da verificação.
        let literal = call
            .trim_start()
            .strip_prefix('"')
            .ok_or_else(|| format!("route path is not a literal: {call}"))?;
        let (path, handlers) = literal.split_once('"').ok_or("unterminated path")?;
        let before = routes.len();
        for method in ["get", "post", "put", "patch", "delete"] {
            let needle = format!("{method}(");
            let used = handlers.match_indices(&needle).any(|(index, _)| {
                !handlers[..index]
                    .chars()
                    .next_back()
                    .is_some_and(|previous| previous.is_alphanumeric() || previous == '_')
            });
            if used {
                routes.push(format!("{} {path}", method.to_uppercase()));
            }
        }
        ensure(routes.len() > before, format!("no method found for {path}"))?;
    }
    Ok(routes)
}

#[test]
fn every_part_two_route_is_in_the_matrix() {
    let check = || -> TestResult<()> {
        let mut files = Vec::new();
        sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src/presentation"),
            &mut files,
        )?;
        let mut declared = BTreeSet::new();
        for source in &files {
            declared.extend(declared_routes(source)?.into_iter().filter(|route| {
                PART_TWO_PREFIXES.iter().any(|prefix| {
                    route
                        .split_once(' ')
                        .is_some_and(|(_, path)| path.starts_with(prefix))
                })
            }));
        }
        let covered: BTreeSet<String> = matrix().iter().map(Row::label).collect();
        let missing: Vec<_> = declared.difference(&covered).collect();
        let unknown: Vec<_> = covered.difference(&declared).collect();
        ensure(
            missing.is_empty() && unknown.is_empty(),
            format!("routes outside the matrix: {missing:#?}; rows without route: {unknown:#?}"),
        )
    };
    check().unwrap_or_else(|error| panic!("{error}"));
}

// --- Período dos indicadores ---

/// Consulta dos indicadores: os últimos 30 dias, pelo relógio do banco.
static PERIOD: OnceLock<String> = OnceLock::new();

fn period(route: &str) -> &'static str {
    if route.ends_with("/sales/metrics") {
        PERIOD.get().map_or("", String::as_str)
    } else {
        ""
    }
}

// --- Identificadores de uma loja ---

/// Tudo o que uma requisição pode endereçar em uma loja.
#[derive(Clone)]
struct Ids {
    product: Uuid,
    product_slug: String,
    variant: Uuid,
    photo: Uuid,
    page: Uuid,
    page_slug: String,
    banner: Uuid,
    image: Uuid,
    collection: Uuid,
    collection_slug: String,
    section: Uuid,
    domain: Uuid,
    hostname: String,
    coupon: Uuid,
    coupon_code: String,
    notification: Uuid,
    address: Uuid,
    quote: Uuid,
    email: String,
    consumer_order: Uuid,
    guest_order: Uuid,
    order_token: String,
    session: String,
    cart_token: String,
}

impl Ids {
    /// Identificadores bem formados que não existem em loja alguma.
    fn missing() -> Self {
        let slug = || format!("x{}", Uuid::new_v4().simple());
        let token = || "A".repeat(43);
        Self {
            product: Uuid::new_v4(),
            product_slug: slug(),
            variant: Uuid::new_v4(),
            photo: Uuid::new_v4(),
            page: Uuid::new_v4(),
            page_slug: slug(),
            banner: Uuid::new_v4(),
            image: Uuid::new_v4(),
            collection: Uuid::new_v4(),
            collection_slug: slug(),
            section: Uuid::new_v4(),
            domain: Uuid::new_v4(),
            hostname: format!("{}.example.com", slug()),
            coupon: Uuid::new_v4(),
            coupon_code: format!("X{}", &Uuid::new_v4().simple().to_string()[..10]).to_uppercase(),
            notification: Uuid::new_v4(),
            address: Uuid::new_v4(),
            quote: Uuid::new_v4(),
            email: format!("{}@example.test", slug()),
            consumer_order: Uuid::new_v4(),
            guest_order: Uuid::new_v4(),
            order_token: token(),
            session: token(),
            cart_token: token(),
        }
    }

    fn path(&self, row: &Row, slug: &str) -> String {
        let order = match row.who {
            Who::Order => self.guest_order,
            _ => self.consumer_order,
        };
        let mut path = row.route.replace("{store_slug}", slug);
        for (name, value) in [
            ("{product_slug}", self.product_slug.clone()),
            ("{page_slug}", self.page_slug.clone()),
            ("{collection_slug}", self.collection_slug.clone()),
            ("{image_id}", self.image.to_string()),
            ("{photo_id}", self.photo.to_string()),
            ("{address_id}", self.address.to_string()),
            ("{variant_id}", self.variant.to_string()),
            ("{order_id}", order.to_string()),
            ("{page_id}", self.page.to_string()),
            ("{banner_id}", self.banner.to_string()),
            ("{collection_id}", self.collection.to_string()),
            ("{product_id}", self.product.to_string()),
            ("{section_id}", self.section.to_string()),
            ("{domain_id}", self.domain.to_string()),
            ("{notification_id}", self.notification.to_string()),
            ("{coupon_id}", self.coupon.to_string()),
        ] {
            path = path.replace(name, &value);
        }
        path + period(row.route)
    }

    /// Valores que não podem aparecer em respostas a outra loja.
    fn private_values(&self, marker: &str) -> Vec<String> {
        let mut values: Vec<String> = [
            self.product,
            self.variant,
            self.photo,
            self.page,
            self.banner,
            self.image,
            self.collection,
            self.section,
            self.domain,
            self.coupon,
            self.notification,
            self.address,
            self.quote,
            self.consumer_order,
            self.guest_order,
        ]
        .iter()
        .map(Uuid::to_string)
        .collect();
        values.push(marker.to_owned());
        values
    }
}

fn account_address() -> Value {
    json!({
        "label": "Casa",
        "recipient_name": "Recebedora Ficticia",
        "postal_code": POSTAL_CODE,
        "street": "Rua Ficticia",
        "number": "100",
        "district": "Centro",
        "city": "São Paulo",
        "state": "SP"
    })
}

fn information(name: &str) -> Value {
    json!({
        "display_name": name,
        "description": "Moda",
        "contact_email": "contato@example.com",
        "contact_phone": "+55 81 90000-0000",
        "address": {"city": "Recife", "state": "PE", "postal_code": "50000-123"},
        "social_links": {},
        "seo": {"title": "Loja", "description": "Moda"}
    })
}

fn page(slug: &str) -> Value {
    json!({"slug": slug, "title": slug, "body": "Corpo", "seo": {}})
}

fn banner(title: &str) -> Value {
    json!({
        "placement": "home_hero",
        "sort_order": 1,
        "title": title,
        "subtitle": null,
        "target_url": "/colecoes"
    })
}

fn schedule() -> Value {
    json!({"starts_at": 4_000_000_000_i64, "ends_at": null})
}

fn coupon(code: &str) -> Value {
    json!({
        "code": code,
        "discount_type": "fixed_brl",
        "discount_value": "1.00",
        "starts_at": null,
        "expires_at": null,
        "usage_limit": null,
        "per_customer_limit": null,
        "priority": 0,
        "status": "active"
    })
}

// --- Uma loja completa ---

/// Cria pela API (e, para catálogo e imagens, no banco) um recurso de cada tipo.
async fn populate(
    app: &App,
    database: &PgPool,
    store: &Store,
    marker: &str,
    price: &str,
) -> TestResult<Ids> {
    let mut ids = Ids::missing();
    let staff = store.staff();
    let admin = async |method: Method, path: &str, body: Option<Value>| -> TestResult<Value> {
        let reply = app
            .send(method.clone(), path, &staff, body.as_ref())
            .await?;
        ensure(
            reply.status.is_success(),
            format!("{method} {path}: {} {}", reply.status, reply.text),
        )?;
        Ok(reply.body)
    };
    let storefront = "/api/v1/admin/storefront";
    open_for_sales(app, store, marker).await?;

    let product = add_product(database, store, &format!("{marker}-produto"), price, 50).await?;
    ids.product = product.product;
    ids.variant = product.variant;
    ids.product_slug = format!("{marker}-produto");
    sqlx::query(
        "INSERT INTO catalog_variant_photos \
         (tenant_id, id, variant_id, storage_key, content_type, size_bytes, position) \
         VALUES ($1, $2, $3, $4, 'image/png', 10, 0)",
    )
    .bind(store.id)
    .bind(ids.photo)
    .bind(ids.variant)
    .bind(format!("test/{}", ids.photo))
    .execute(database)
    .await?;
    admin(
        Method::POST,
        "/api/v1/admin/catalog/categories",
        Some(json!({"name": format!("{marker} categoria")})),
    )
    .await?;

    sqlx::query(
        "INSERT INTO content_images \
         (id, tenant_id, storage_key, content_type, size_bytes, created_by_user_id) \
         VALUES ($1, $2, $3, 'image/png', 10, $4)",
    )
    .bind(ids.image)
    .bind(store.id)
    .bind(format!("test/{}", ids.image))
    .bind(store.owner)
    .execute(database)
    .await?;
    let base = format!("{storefront}/store-information");
    admin(Method::PUT, &base, Some(information(marker))).await?;
    admin(Method::POST, &format!("{base}/publish"), None).await?;

    ids.page_slug = format!("{marker}-pagina");
    let created = admin(
        Method::POST,
        &format!("{storefront}/pages"),
        Some(page(&ids.page_slug)),
    )
    .await?;
    ids.page = id_of(&created["id"])?;
    admin(
        Method::POST,
        &format!("{storefront}/pages/{}/publish", ids.page),
        None,
    )
    .await?;

    let created = admin(
        Method::POST,
        &format!("{storefront}/banners"),
        Some(banner(marker)),
    )
    .await?;
    ids.banner = id_of(&created["id"])?;
    sqlx::query("UPDATE content_banner_versions SET image_id = $2 WHERE banner_id = $1")
        .bind(ids.banner)
        .bind(ids.image)
        .execute(database)
        .await?;
    admin(
        Method::POST,
        &format!("{storefront}/banners/{}/publish", ids.banner),
        None,
    )
    .await?;

    ids.collection_slug = format!("{marker}-colecao");
    let created = admin(
        Method::POST,
        &format!("{storefront}/collections"),
        Some(json!({"name": marker, "slug": ids.collection_slug, "description": marker})),
    )
    .await?;
    ids.collection = id_of(&created["id"])?;
    let base = format!("{storefront}/collections/{}", ids.collection);
    admin(
        Method::POST,
        &format!("{base}/products"),
        Some(json!({"product_id": ids.product})),
    )
    .await?;
    admin(Method::POST, &format!("{base}/publish"), None).await?;

    admin(
        Method::POST,
        &format!("{storefront}/homepage/sections"),
        Some(json!({"kind": "text", "title": marker, "body": marker})),
    )
    .await?;
    ids.section = sqlx::query_scalar(
        "SELECT id FROM storefront_homepage_sections WHERE tenant_id = $1 LIMIT 1",
    )
    .bind(store.id)
    .fetch_one(database)
    .await?;
    admin(
        Method::POST,
        &format!("{storefront}/homepage/publish"),
        None,
    )
    .await?;

    ids.hostname = format!("{marker}.example.com");
    admin(
        Method::POST,
        &format!("{storefront}/domains"),
        Some(json!({"hostname": ids.hostname})),
    )
    .await?;
    ids.domain =
        sqlx::query_scalar("SELECT id FROM storefront_domains WHERE tenant_id = $1 LIMIT 1")
            .bind(store.id)
            .fetch_one(database)
            .await?;

    ids.coupon_code = marker.to_uppercase();
    let created = admin(
        Method::POST,
        "/api/v1/admin/coupons",
        Some(coupon(&ids.coupon_code)),
    )
    .await?;
    ids.coupon = id_of(&created["id"])?;

    ids.email = format!("{marker}@example.test");
    ids.session = register(app, store, &ids.email).await?;
    let consumer = [bearer(&ids.session)];
    let created = app
        .expect(
            StatusCode::CREATED,
            Method::POST,
            &store.public("/account/addresses"),
            &consumer,
            Some(&account_address()),
        )
        .await?;
    ids.address = id_of(&created["id"])?;

    // A mesma chave de idempotência nas duas lojas cria um pedido em cada uma.
    let guest = ready_cart(
        app,
        store,
        &[product],
        None,
        &format!("{marker}-compra@example.test"),
        None,
    )
    .await?;
    let placed = place(app, store, &guest, "chave-igual-nas-duas-lojas").await?;
    ids.guest_order = placed.id;
    ids.order_token = placed.token;

    let ready = ready_cart(app, store, &[product], Some(&ids.session), &ids.email, None).await?;
    ids.quote = id_of(&ready.body["shipping_quote_id"])?;
    ids.consumer_order = place(app, store, &ready, &Uuid::new_v4().to_string())
        .await?
        .id;
    let order = format!("/api/v1/admin/orders/{}", ids.consumer_order);
    admin(Method::POST, &format!("{order}/confirm"), None).await?;
    let shipped = app
        .send(
            Method::POST,
            &format!("{order}/shipment"),
            &[
                bearer(&store.token),
                ("idempotency-key", "envio".to_owned()),
            ],
            Some(&json!({"carrier": "Correios", "tracking_code": marker})),
        )
        .await?;
    ensure(shipped.status.is_success(), shipped.text)?;
    ids.notification =
        sqlx::query_scalar("SELECT id FROM admin_notifications WHERE tenant_id = $1 LIMIT 1")
            .bind(store.id)
            .fetch_one(database)
            .await?;

    // Carrinhos abertos, para as rotas de carrinho.
    let open = ready_cart(
        app,
        store,
        &[product],
        None,
        &format!("{marker}-aberto@example.test"),
        None,
    )
    .await?;
    ids.cart_token = open.credential.1;
    ready_cart(app, store, &[product], Some(&ids.session), &ids.email, None).await?;
    Ok(ids)
}

// --- Conteúdo de uma loja ---

/// Consulta que resume cada tabela com `tenant_id`: qualquer mudança altera o resultado.
async fn digest_query(database: &PgPool) -> TestResult<String> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.columns \
         WHERE table_schema = 'public' AND column_name = 'tenant_id' \
           AND table_name <> 'auth_rate_limits' ORDER BY table_name",
    )
    .fetch_all(database)
    .await?;
    ensure(tables.len() > 20, "the store tables must be found")?;
    Ok(tables
        .iter()
        .map(|table| {
            format!(
                "SELECT '{table}' AS source, md5(COALESCE(string_agg(t::text, ',' \
                 ORDER BY t::text), '')) AS digest FROM \"{table}\" t WHERE tenant_id = $1"
            )
        })
        .collect::<Vec<_>>()
        .join(" UNION ALL "))
}

async fn digest(database: &PgPool, query: &str, tenant: Uuid) -> TestResult<Vec<(String, String)>> {
    Ok(
        sqlx::query_as(sqlx::AssertSqlSafe(format!("{query} ORDER BY source")))
            .bind(tenant)
            .fetch_all(database)
            .await?,
    )
}

// --- Execução ---

/// Campos que mudam entre duas respostas iguais.
const VOLATILE: [&str; 5] = ["expires_at", "issued_at", "quote_id", "cart_token", "to"];

fn stable(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, _)| !VOLATILE.contains(&key.as_str()))
                .map(|(key, value)| (key.clone(), stable(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(stable).collect()),
        other => other.clone(),
    }
}

type Headers = Vec<(&'static str, String)>;

/// Credencial legítima de quem chama a rota na loja de `ids`.
fn credential(who: Who, ids: &Ids, staff: &Store) -> Headers {
    let mut headers = match who {
        Who::Anonymous => Vec::new(),
        Who::Consumer => vec![bearer(&ids.session)],
        Who::Cart => vec![("x-cart-token", ids.cart_token.clone())],
        Who::Merge => vec![
            bearer(&ids.session),
            ("x-cart-token", ids.cart_token.clone()),
        ],
        Who::Order => vec![("x-order-token", ids.order_token.clone())],
        Who::Staff | Who::StaffAnyRole => vec![bearer(&staff.token)],
    };
    headers.push(("idempotency-key", Uuid::new_v4().to_string()));
    headers
}

struct World {
    app: App,
    database: PgPool,
    a: Store,
    b: Store,
    mine: Ids,
    theirs: Ids,
    b_marker: String,
    /// Papéis da loja A sem a permissão: nenhum, e só leitura.
    no_permission: String,
    reader: String,
    query: String,
    before: Vec<(String, String)>,
}

impl World {
    async fn call(&self, row: &Row, path: &str, headers: &Headers, ids: &Ids) -> TestResult<Reply> {
        let body = (row.body)(ids, &self.mine);
        let reply = if row.method == Method::PUT && row.route.ends_with("/image") {
            self.upload(path, headers).await?
        } else {
            self.app
                .send(row.method.clone(), path, headers, body.as_ref())
                .await?
        };
        ensure(
            !reply.status.is_server_error(),
            format!("{} {path}: {} {}", row.label(), reply.status, reply.text),
        )?;
        for private in self.theirs.private_values(&self.b_marker) {
            // Um valor que a própria requisição enviou não é vazamento.
            let sent = path.contains(&private)
                || body
                    .as_ref()
                    .is_some_and(|body| body.to_string().contains(&private));
            ensure(
                sent || !reply.text.contains(&private),
                format!("{}: leaked {private} in {}", row.label(), reply.text),
            )?;
        }
        Ok(reply)
    }

    /// Envia uma imagem válida, para a recusa vir da busca do banner e não do formato.
    async fn upload(&self, path: &str, headers: &Headers) -> TestResult<Reply> {
        let mut request = self
            .app
            .client
            .put(format!("{}{path}", self.app.base))
            .header("content-type", "image/png")
            .body(b"\x89PNG\r\n\x1a\n-imagem-ficticia".to_vec());
        for (name, value) in headers {
            request = request.header(*name, value);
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

    /// As duas requisições têm a mesma resposta: o alvo de B é como um que não existe.
    async fn indistinct(
        &self,
        row: &Row,
        probe: &str,
        foreign: (String, Headers, Ids),
        missing: (String, Headers, Ids),
    ) -> TestResult<Reply> {
        let first = self.call(row, &foreign.0, &foreign.1, &foreign.2).await?;
        let second = self.call(row, &missing.0, &missing.1, &missing.2).await?;
        ensure(
            first.status == second.status && stable(&first.body) == stable(&second.body),
            format!(
                "{} ({probe}): {} {} differs from {} {}",
                row.label(),
                first.status,
                first.text,
                second.status,
                second.text
            ),
        )?;
        Ok(first)
    }

    async fn refused(
        &self,
        row: &Row,
        probe: &str,
        path: &str,
        headers: Headers,
        status: StatusCode,
    ) -> TestResult<()> {
        let reply = self.call(row, path, &headers, &self.mine).await?;
        ensure(
            reply.status == status,
            format!(
                "{} ({probe}): expected {status}, got {} {}",
                row.label(),
                reply.status,
                reply.text
            ),
        )
    }

    async fn untouched(&self, row: &Row) -> TestResult<()> {
        let after = digest(&self.database, &self.query, self.b.id).await?;
        let changed: Vec<&str> = self
            .before
            .iter()
            .zip(&after)
            .filter(|(before, after)| before != after)
            .map(|(before, _)| before.0.as_str())
            .collect();
        ensure(
            changed.is_empty() && after.len() == self.before.len(),
            format!("{} changed store B: {changed:?}", row.label()),
        )
    }

    /// Identificador de B, pela loja e credencial de A.
    async fn foreign_target(&self, row: &Row) -> TestResult<()> {
        if !row.targets_a_resource() {
            return Ok(());
        }
        let absent = Ids::missing();
        // A mesma credencial e a mesma chave nas duas requisições.
        let headers = credential(row.who, &self.mine, &self.a);
        let slug = &self.a.slug;
        let reply = self
            .indistinct(
                row,
                "other store's id",
                (
                    self.theirs.path(row, slug),
                    headers.clone(),
                    self.theirs.clone(),
                ),
                (absent.path(row, slug), headers, absent.clone()),
            )
            .await?;
        // Remover o que o carrinho não tem é uma repetição sem efeito.
        let idempotent_removal =
            row.method == Method::DELETE && row.route.ends_with("/cart/items/{variant_id}");
        ensure(
            !reply.status.is_success()
                || idempotent_removal
                || row.route.ends_with("/account/password-reset"),
            format!("{}: accepted the other store's id", row.label()),
        )
    }

    async fn credentials(&self, row: &Row) -> TestResult<()> {
        let path = self.mine.path(row, &self.a.slug);
        let key = || ("idempotency-key", Uuid::new_v4().to_string());
        let garbage = || vec![bearer(&"Z".repeat(43)), key()];
        match row.who {
            Who::Anonymous => Ok(()),
            Who::Staff | Who::StaffAnyRole => {
                let unauthorized = StatusCode::UNAUTHORIZED;
                for (probe, headers) in [
                    ("no credential", vec![key()]),
                    ("invalid credential", garbage()),
                    (
                        "consumer credential",
                        vec![bearer(&self.mine.session), key()],
                    ),
                ] {
                    self.refused(row, probe, &path, headers, unauthorized)
                        .await?;
                }
                if row.who == Who::StaffAnyRole {
                    return Ok(());
                }
                let forbidden = StatusCode::FORBIDDEN;
                let headers = vec![bearer(&self.no_permission), key()];
                self.refused(row, "role without permission", &path, headers, forbidden)
                    .await?;
                if row.method != Method::GET {
                    let headers = vec![bearer(&self.reader), key()];
                    self.refused(row, "read-only role", &path, headers, forbidden)
                        .await?;
                }
                Ok(())
            }
            Who::Consumer | Who::Merge => {
                for (probe, headers) in [
                    ("no credential", vec![key()]),
                    ("invalid credential", garbage()),
                    ("staff credential", vec![bearer(&self.a.token), key()]),
                ] {
                    let reply = self.call(row, &path, &headers, &self.mine).await?;
                    ensure(
                        reply.status.is_client_error(),
                        format!("{} ({probe}): {}", row.label(), reply.status),
                    )?;
                }
                // A sessão de B na loja A, e a de A na loja B, valem o mesmo que lixo.
                for (probe, session, slug) in [
                    ("other store's session", &self.theirs.session, &self.a.slug),
                    (
                        "session used in another store",
                        &self.mine.session,
                        &self.b.slug,
                    ),
                ] {
                    let path = self.mine.path(row, slug);
                    let mut headers = garbage();
                    let mut wrong = vec![bearer(session), headers[1].clone()];
                    if row.who == Who::Merge {
                        let cart = ("x-cart-token", self.mine.cart_token.clone());
                        headers.push(cart.clone());
                        wrong.push(cart);
                    }
                    let reply = self
                        .indistinct(
                            row,
                            probe,
                            (path.clone(), wrong, self.mine.clone()),
                            (path, headers, self.mine.clone()),
                        )
                        .await?;
                    ensure(
                        reply.status.is_client_error(),
                        format!("{} ({probe}): {}", row.label(), reply.status),
                    )?;
                }
                if row.who == Who::Merge {
                    // O carrinho de convidado de B vale o mesmo que um inexistente.
                    let session = bearer(&self.mine.session);
                    let other = vec![
                        session.clone(),
                        ("x-cart-token", self.theirs.cart_token.clone()),
                    ];
                    let none = vec![session, ("x-cart-token", "A".repeat(43))];
                    self.indistinct(
                        row,
                        "other store's cart",
                        (path.clone(), other, self.mine.clone()),
                        (path, none, self.mine.clone()),
                    )
                    .await?;
                }
                Ok(())
            }
            Who::Cart | Who::Order => {
                let header = if row.who == Who::Cart {
                    "x-cart-token"
                } else {
                    "x-order-token"
                };
                let theirs = if row.who == Who::Cart {
                    &self.theirs.cart_token
                } else {
                    &self.theirs.order_token
                };
                for (probe, headers) in [
                    ("no credential", vec![key()]),
                    ("invalid credential", vec![(header, "Z".repeat(43)), key()]),
                    ("staff credential", vec![bearer(&self.a.token), key()]),
                ] {
                    let reply = self.call(row, &path, &headers, &self.mine).await?;
                    ensure(
                        reply.status.is_client_error(),
                        format!("{} ({probe}): {}", row.label(), reply.status),
                    )?;
                }
                let shared = key();
                self.indistinct(
                    row,
                    "other store's token",
                    (
                        path.clone(),
                        vec![(header, theirs.clone()), shared.clone()],
                        self.mine.clone(),
                    ),
                    (
                        path,
                        vec![(header, "A".repeat(43)), shared],
                        self.mine.clone(),
                    ),
                )
                .await
                .map(|_| ())
            }
        }
    }

    /// `tenant_id` enviado pelo cliente não escolhe a loja; identificador malformado não é 5xx.
    async fn hostile_input(&self, row: &Row) -> TestResult<()> {
        let mut path = row.route.replace("{store_slug}", &self.a.slug);
        let has_path_id = path.contains('{');
        while let (Some(start), Some(end)) = (path.find('{'), path.find('}')) {
            path.replace_range(start..=end, "not%00an-id");
        }
        let mut headers = credential(row.who, &self.mine, &self.a);
        headers.push(("x-tenant-id", self.b.id.to_string()));
        if has_path_id {
            self.call(row, &path, &headers, &self.mine).await?;
            return Ok(());
        }
        // Rotas de coleção: os dados continuam os da loja da credencial.
        path.push_str(period(row.route));
        let separator = if path.contains('?') { '&' } else { '?' };
        let forged = format!("{path}{separator}tenant_id={}", self.b.id);
        let reply = self.call(row, &forged, &headers, &self.mine).await?;
        if row.method == Method::GET {
            let plain = credential(row.who, &self.mine, &self.a);
            let expected = self.call(row, &path, &plain, &self.mine).await?;
            ensure(
                reply.status == expected.status && stable(&reply.body) == stable(&expected.body),
                format!(
                    "{}: tenant_id changed the answer: {}",
                    row.label(),
                    reply.text
                ),
            )?;
        }
        if let Some(Value::Object(mut body)) = (row.body)(&self.mine, &self.mine) {
            body.insert("tenant_id".to_owned(), json!(self.b.id));
            let body = Value::Object(body);
            let reply = self
                .app
                .send(row.method.clone(), &path, &headers, Some(&body))
                .await?;
            ensure(
                !reply.status.is_server_error(),
                format!("{}: {} {}", row.label(), reply.status, reply.text),
            )?;
        }
        Ok(())
    }
}

/// Um valor da própria loja que a listagem deve mostrar.
type OwnValue = fn(&Ids) -> String;

/// Listagens que precisam mostrar algo da própria loja, para a ausência de B ter sentido.
const OWN_DATA: [(&str, OwnValue); 9] = [
    ("/api/v1/public/stores/{store_slug}/pages", |ids| {
        ids.page_slug.clone()
    }),
    ("/api/v1/public/stores/{store_slug}/products", |ids| {
        ids.product_slug.clone()
    }),
    ("/api/v1/public/stores/{store_slug}/orders", |ids| {
        ids.consumer_order.to_string()
    }),
    ("/api/v1/admin/orders", |ids| ids.consumer_order.to_string()),
    ("/api/v1/admin/notifications", |ids| {
        ids.notification.to_string()
    }),
    ("/api/v1/admin/coupons", |ids| ids.coupon_code.clone()),
    ("/api/v1/admin/storefront/pages", |ids| ids.page.to_string()),
    ("/api/v1/admin/storefront/collections", |ids| {
        ids.collection.to_string()
    }),
    ("/api/v1/admin/storefront/products", |ids| {
        ids.product.to_string()
    }),
];

async fn run(world: &World) -> TestResult<()> {
    let mut failures = Vec::new();
    let rows = matrix();
    for row in &rows {
        for (route, expected) in OWN_DATA {
            if row.method == Method::GET && row.route == route {
                let headers = credential(row.who, &world.mine, &world.a);
                let path = world.mine.path(row, &world.a.slug);
                let reply = world.call(row, &path, &headers, &world.mine).await?;
                ensure(
                    reply.text.contains(&expected(&world.mine)),
                    format!("{}: own data missing in {}", row.label(), reply.text),
                )?;
            }
        }
        // Controle positivo: toda leitura funciona com os dados próprios, senão comparar a
        // recusa do alheio não provaria nada. Binários dependem do storage.
        let binary = ["image", "photo", "logo"]
            .iter()
            .any(|part| row.route.contains(part));
        if row.method == Method::GET && !binary {
            let headers = credential(row.who, &world.mine, &world.a);
            let path = world.mine.path(row, &world.a.slug);
            let reply = world.call(row, &path, &headers, &world.mine).await?;
            ensure(
                reply.status == StatusCode::OK,
                format!("{}: own data: {} {}", row.label(), reply.status, reply.text),
            )?;
        }
        for outcome in [
            world.foreign_target(row).await,
            world.credentials(row).await,
            world.hostile_input(row).await,
            world.untouched(row).await,
        ] {
            if let Err(error) = outcome {
                failures.push(error.to_string());
            }
        }
    }
    ensure(failures.is_empty(), failures.join("\n"))?;
    taken_hostname(world).await?;
    foreign_filter(world).await?;
    own_metrics(world).await?;
    closed_store(world, &rows).await
}

/// Exceção deliberada: o hostname é único na plataforma e público (DNS), então registrar o de
/// outra loja é recusado sem revelar de quem é.
async fn taken_hostname(world: &World) -> TestResult<()> {
    let reply = world
        .app
        .send(
            Method::POST,
            "/api/v1/admin/storefront/domains",
            &world.a.staff(),
            Some(&json!({"hostname": world.theirs.hostname})),
        )
        .await?;
    ensure(
        reply.status == StatusCode::CONFLICT
            && reply.body["error"]["code"] == "domain_taken"
            && !reply.text.contains(&world.theirs.domain.to_string())
            && !reply.text.contains(&world.b.id.to_string()),
        format!("taken hostname: {} {}", reply.status, reply.text),
    )
}

/// O filtro de pedidos por cliente de outra loja não encontra nada, como um inexistente.
async fn foreign_filter(world: &World) -> TestResult<()> {
    let customer: Uuid =
        sqlx::query_scalar("SELECT customer_id FROM sales_orders WHERE tenant_id = $1 AND id = $2")
            .bind(world.b.id)
            .bind(world.theirs.consumer_order)
            .fetch_one(&world.database)
            .await?;
    let mut answers = Vec::new();
    for customer in [customer, Uuid::new_v4()] {
        let reply = world
            .app
            .expect(
                StatusCode::OK,
                Method::GET,
                &format!("/api/v1/admin/orders?customer_id={customer}"),
                &world.a.staff(),
                None,
            )
            .await?;
        answers.push(reply);
    }
    ensure(
        answers[0] == answers[1] && answers[0]["items"] == json!([]),
        format!("orders filtered by another store's customer: {answers:?}"),
    )
}

/// Os indicadores somam só os pedidos da própria loja: um confirmado de 10,00 mais 15,00 de
/// frete e um aguardando pagamento do mesmo valor.
async fn own_metrics(world: &World) -> TestResult<()> {
    let metrics = world
        .app
        .expect(
            StatusCode::OK,
            Method::GET,
            &format!("/api/v1/admin/sales/metrics{}", period("/sales/metrics")),
            &world.a.staff(),
            None,
        )
        .await?;
    let by_status: i64 = metrics["by_status"]
        .as_array()
        .ok_or("by_status")?
        .iter()
        .filter_map(|status| status["orders"].as_i64())
        .sum();
    ensure(
        metrics["orders"] == 1
            && metrics["total"] == "25.00"
            && by_status == 2
            && metrics["daily"].as_array().is_some_and(|days| {
                days.iter()
                    .filter_map(|day| day["orders"].as_i64())
                    .sum::<i64>()
                    == 1
            })
            && metrics["top_products"].as_array().is_some_and(|products| {
                products.len() == 1 && products[0]["product_id"] == json!(world.mine.product)
            }),
        format!("metrics of another store were counted: {metrics}"),
    )
}

/// Loja fechada responde como uma que não existe, em todas as rotas públicas.
async fn closed_store(world: &World, rows: &[Row]) -> TestResult<()> {
    sqlx::query("UPDATE storefront_settings SET is_open = FALSE WHERE tenant_id = $1")
        .bind(world.b.id)
        .execute(&world.database)
        .await?;
    let nowhere = format!("nenhuma-{}", Uuid::new_v4().simple());
    for row in rows.iter().filter(|row| row.route.contains("{store_slug}")) {
        let headers = credential(row.who, &world.theirs, &world.b);
        let ids = &world.theirs;
        let body = (row.body)(ids, ids);
        let mut answers = Vec::new();
        for slug in [&world.b.slug, &nowhere] {
            let reply = world
                .app
                .send(
                    row.method.clone(),
                    &ids.path(row, slug),
                    &headers,
                    body.as_ref(),
                )
                .await?;
            answers.push((reply.status, stable(&reply.body)));
        }
        ensure(
            answers[0] == answers[1] && !answers[0].0.is_success(),
            format!("{} on a closed store: {answers:?}", row.label()),
        )?;
    }
    Ok(())
}

#[tokio::test]
async fn no_part_two_route_reaches_another_store() {
    let database = migrated(&database_url())
        .await
        .unwrap_or_else(|error| panic!("test database must be available: {error}"));
    let mut tenants = Vec::new();
    let result: TestResult<()> = async {
        let app = App::spawn(|config| {
            config.auth_rate_limit_per_minute = 100_000;
            config.store_read_rate_limit_per_minute = 100_000;
            config.store_write_rate_limit_per_minute = 100_000;
            config.superfrete = Some(unreachable_superfrete());
        })
        .await?;
        let a = add_store(&app, &database, "isolation-a").await?;
        tenants.push(a.id);
        let b = add_store(&app, &database, "isolation-b").await?;
        tenants.push(b.id);
        let marker =
            |prefix: &str| format!("{prefix}{}", &Uuid::new_v4().simple().to_string()[..12]);
        let a_marker = marker("zza");
        let b_marker = marker("zzb");
        let mine = populate(&app, &database, &a, &a_marker, "10.00").await?;
        let theirs = populate(&app, &database, &b, &b_marker, "999.00").await?;
        ensure(
            mine.guest_order != theirs.guest_order,
            "the same key creates one order per store",
        )?;
        let (_, email) = add_member(&database, a.id, "materials_manager").await?;
        let no_permission = app.staff_login(&email, a.id).await?;
        let (_, email) = add_member(&database, a.id, "auditor").await?;
        let reader = app.staff_login(&email, a.id).await?;
        let period: String = sqlx::query_scalar(
            "SELECT format('?from=%s&to=%s', (now() - interval '30 days')::date, \
             (now() + interval '1 day')::date)",
        )
        .fetch_one(&database)
        .await?;
        PERIOD.get_or_init(|| period);
        let query = digest_query(&database).await?;
        let before = digest(&database, &query, b.id).await?;
        let world = World {
            app,
            database: database.clone(),
            a,
            b,
            mine,
            theirs,
            b_marker,
            no_permission,
            reader,
            query,
            before,
        };
        run(&world).await
    }
    .await;
    let cleanup = remove_stores(&database, &tenants).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("isolation fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("isolation matrix failed:\n{error}"));
}
