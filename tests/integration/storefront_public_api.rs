//! API pública da vitrine (Parte 2, Ciclo 2; ADR-029) contra PostgreSQL real.
//!
//! Exige `TEST_DATABASE_URL` (base dedicada) e as variáveis de `.env.example`. As imagens são
//! semeadas por SQL: as respostas JSON não dependem do bucket (os fluxos com objeto real ficam
//! em `storefront_admin_api content_images_are_stored_in_object_storage`).

use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
    identity::TenantId,
    inventory::{
        application::ReleaseReason,
        infrastructure::{
            PgInventoryRepository, release_reservations_on_connection,
            reserve_variants_on_connection,
        },
    },
    storefront::application::VariantAvailabilityReader,
};
use reqwest::{Client, Method, StatusCode, header};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{collections::HashSet, env, error::Error, future::Future, sync::Arc};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const PASSWORD: &str = "storefront-public-password-123";

/// Loja principal (aberta), outra loja aberta e uma loja fechada.
const OPEN: usize = 0;
const OTHER: usize = 1;
const CLOSED: usize = 2;

struct Fixture {
    tenants: [Uuid; 3],
    owners: [Uuid; 3],
    /// Dois `active`, um `draft` e um `archived` da loja principal.
    products: [Uuid; 4],
}

impl Fixture {
    fn new() -> Self {
        Self {
            tenants: [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()],
            owners: [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()],
            products: [
                Uuid::new_v4(),
                Uuid::new_v4(),
                Uuid::new_v4(),
                Uuid::new_v4(),
            ],
        }
    }

    fn slug(&self, store: usize) -> String {
        format!("public-{}", self.tenants[store])
    }

    fn email(&self, store: usize) -> String {
        format!("public-{}@example.test", self.owners[store])
    }
}

struct Reply {
    status: StatusCode,
    cache_control: String,
    body: Value,
}

impl Reply {
    fn max_age(&self) -> TestResult<i64> {
        Ok(self
            .cache_control
            .strip_prefix("public, max-age=")
            .ok_or_else(|| format!("unexpected cache-control: {}", self.cache_control))?
            .parse()?)
    }
}

struct Api {
    base: String,
    client: Client,
    database: PgPool,
    fixture: Arc<Fixture>,
    tokens: Vec<String>,
}

impl Api {
    /// Chamada administrativa do dono da loja.
    async fn admin(
        &self,
        store: usize,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> TestResult<Value> {
        let mut request = self
            .client
            .request(
                method.clone(),
                format!("{}/api/v1/admin/storefront{path}", self.base),
            )
            .bearer_auth(&self.tokens[store]);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await?;
        let status = response.status();
        let text = response.text().await?;
        ensure(
            status.is_success(),
            format!("{method} {path}: {status} {text}"),
        )?;
        Ok(if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text)?
        })
    }

    async fn post(&self, path: &str, body: Value) -> TestResult<Value> {
        self.admin(OPEN, Method::POST, path, Some(body)).await
    }

    async fn put(&self, path: &str, body: Value) -> TestResult<Value> {
        self.admin(OPEN, Method::PUT, path, Some(body)).await
    }

    /// Visitante sem autenticação.
    async fn visit(&self, slug: &str, path: &str) -> TestResult<Reply> {
        let response = self
            .client
            .get(format!("{}/api/v1/public/stores/{slug}{path}", self.base))
            .header("x-tenant-id", self.fixture.tenants[OTHER].to_string())
            .send()
            .await?;
        let status = response.status();
        let cache_control = response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let text = response.text().await?;
        Ok(Reply {
            status,
            cache_control,
            body: if text.is_empty() {
                Value::Null
            } else {
                serde_json::from_str(&text)?
            },
        })
    }

    async fn public(&self, path: &str) -> TestResult<Reply> {
        let reply = self.visit(&self.fixture.slug(OPEN), path).await?;
        ensure(
            reply.status == StatusCode::OK,
            format!("GET {path}: {} {}", reply.status, reply.body),
        )?;
        assert_public(&reply.body)?;
        Ok(reply)
    }

    /// Referência de imagem como um envio deixaria, sem objeto no bucket.
    async fn seed_image(&self, store: usize) -> TestResult<Uuid> {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO content_images \
             (id, tenant_id, storage_key, content_type, size_bytes, created_by_user_id) \
             VALUES ($1, $2, $3, 'image/png', 10, $4)",
        )
        .bind(id)
        .bind(self.fixture.tenants[store])
        .bind(format!(
            "tenants/{}/content/images/{id}",
            self.fixture.tenants[store]
        ))
        .bind(self.fixture.owners[store])
        .execute(&self.database)
        .await?;
        Ok(id)
    }

    /// Cria um banner em rascunho com imagem semeada.
    async fn banner(
        &self,
        store: usize,
        placement: &str,
        sort_order: i32,
        title: &str,
    ) -> TestResult<(Uuid, Uuid)> {
        let created = self
            .admin(
                store,
                Method::POST,
                "/banners",
                Some(json!({
                    "placement": placement,
                    "sort_order": sort_order,
                    "title": title,
                    "subtitle": null,
                    "target_url": "/colecoes/verao"
                })),
            )
            .await?;
        let banner = id_of(&created)?;
        let image = self.seed_image(store).await?;
        sqlx::query(
            "UPDATE content_banner_versions SET image_id = $2 \
             WHERE banner_id = $1 AND version_kind = 'draft'",
        )
        .bind(banner)
        .bind(image)
        .execute(&self.database)
        .await?;
        Ok((banner, image))
    }

    async fn page(&self, store: usize, slug: &str, title: &str) -> TestResult<Uuid> {
        let body = json!({
            "slug": slug,
            "title": title,
            "body": "<b>texto puro</b>",
            "seo": {"title": "SEO", "description": "Descrição SEO"},
            "show_in_menu": slug == "vigente"
        });
        id_of(
            &self
                .admin(store, Method::POST, "/pages", Some(body))
                .await?,
        )
    }

    async fn publish(&self, store: usize, path: &str) -> TestResult<()> {
        self.admin(store, Method::POST, &format!("{path}/publish"), None)
            .await
            .map(drop)
    }

    async fn schedule(&self, path: &str, starts_at: i64, ends_at: Option<i64>) -> TestResult<()> {
        self.post(
            &format!("{path}/schedule"),
            json!({"starts_at": starts_at, "ends_at": ends_at}),
        )
        .await
        .map(drop)
    }

    async fn set_open(&self, store: usize, is_open: bool) -> TestResult<()> {
        self.admin(
            store,
            Method::PUT,
            "/settings",
            Some(json!({"is_open": is_open, "timezone": "America/Sao_Paulo"})),
        )
        .await
        .map(drop)
    }
}

/// Nenhuma resposta pública traz identificadores internos, auditoria, rascunho, custo ou estoque.
fn assert_public(value: &Value) -> TestResult<()> {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                ensure(
                    ![
                        "tenant_id",
                        "storage_key",
                        "status",
                        "draft",
                        "published",
                        "published_at",
                        "published_by_user_id",
                        "created_at",
                        "updated_at",
                        "uploaded_at",
                        "price",
                        "cost",
                        "stock",
                    ]
                    .contains(&key.as_str()),
                    format!("private field exposed: {key}"),
                )?;
                assert_public(value)?;
            }
            Ok(())
        }
        Value::Array(items) => items.iter().try_for_each(assert_public),
        _ => Ok(()),
    }
}

async fn with_api<F, Fut>(flow: F)
where
    F: FnOnce(Api) -> Fut + Send + 'static,
    Fut: Future<Output = TestResult<()>> + Send + 'static,
{
    with_configured_api(|_| {}, flow).await;
}

/// Como [`with_api`], ajustando a configuração (object storage) antes de subir a aplicação.
async fn with_configured_api<C, F, Fut>(configure: C, flow: F)
where
    C: FnOnce(&mut AppConfig) + Send + 'static,
    F: FnOnce(Api) -> Fut + Send + 'static,
    Fut: Future<Output = TestResult<()>> + Send + 'static,
{
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|error| panic!("test database migrations must apply: {error}"));
    let fixture = Arc::new(Fixture::new());
    // O fluxo roda numa tarefa própria para que um panic também passe pela limpeza.
    let task = tokio::spawn({
        let database = database.clone();
        let fixture = fixture.clone();
        async move {
            insert_fixture(&database, &fixture).await?;
            let mut config = AppConfig::from_env()?;
            config.store_read_rate_limit_per_minute = 100_000;
            config.store_write_rate_limit_per_minute = 100_000;
            configure(&mut config);
            let app = build_app(config).await?;
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let base = format!("http://{}", listener.local_addr()?);
            let server = tokio::spawn(async move {
                axum::serve(
                    listener,
                    app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
                )
                .await
            });
            let client = Client::new();
            let mut tokens = Vec::new();
            for store in [OPEN, OTHER, CLOSED] {
                tokens.push(
                    login(
                        &client,
                        &base,
                        &fixture.email(store),
                        fixture.tenants[store],
                    )
                    .await?,
                );
            }
            let api = Api {
                base,
                client,
                database,
                fixture,
                tokens,
            };
            api.set_open(OPEN, true).await?;
            api.set_open(OTHER, true).await?;
            api.set_open(CLOSED, false).await?;
            let result = flow(api).await;
            server.abort();
            let _ = server.await;
            result
        }
    });
    let result = task.await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("public fixtures must be removed: {error}"));
    result
        .unwrap_or_else(|error| panic!("public flow panicked: {error}"))
        .unwrap_or_else(|error| panic!("public flow failed: {error}"));
}

async fn insert_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    let password_hash = Argon2::default()
        .hash_password(PASSWORD.as_bytes())?
        .to_string();
    for store in [OPEN, OTHER, CLOSED] {
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Loja', $2)")
            .bind(fixture.tenants[store])
            .bind(fixture.slug(store))
            .execute(database)
            .await?;
        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
            .bind(fixture.owners[store])
            .bind(fixture.email(store))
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
    for (product, name, status) in [
        (fixture.products[0], "camisa", "active"),
        (fixture.products[1], "vestido", "active"),
        (fixture.products[2], "rascunho", "draft"),
        (fixture.products[3], "arquivado", "archived"),
    ] {
        sqlx::query(
            "INSERT INTO catalog_products (id, tenant_id, name, slug, status) \
             VALUES ($1, $2, $3, $3, $4)",
        )
        .bind(product)
        .bind(fixture.tenants[OPEN])
        .bind(name)
        .bind(status)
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
    sqlx::query("DELETE FROM tenants WHERE id = ANY($1)")
        .bind(fixture.tenants.as_slice())
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = ANY($1)")
        .bind(fixture.owners.as_slice())
        .execute(database)
        .await?;
    Ok(())
}

async fn login(client: &Client, base: &str, email: &str, tenant_id: Uuid) -> TestResult<String> {
    let response = client
        .post(format!("{base}/api/v1/auth/login"))
        .json(&json!({"email": email, "password": PASSWORD}))
        .send()
        .await?;
    ensure(
        response.status() == StatusCode::OK,
        "authenticate fixture user",
    )?;
    let body: Value = response.json().await?;
    let token = body["access_token"]
        .as_str()
        .ok_or("login response did not contain an access token")?
        .to_owned();
    let selected = client
        .put(format!("{base}/api/v1/identity/tenant"))
        .bearer_auth(&token)
        .json(&json!({"tenant_id": tenant_id}))
        .send()
        .await?;
    ensure(selected.status() == StatusCode::OK, "select fixture tenant")?;
    Ok(token)
}

fn ensure(condition: bool, message: impl Into<String>) -> TestResult<()> {
    if condition {
        Ok(())
    } else {
        Err(message.into().into())
    }
}

fn id_of(value: &Value) -> TestResult<Uuid> {
    Ok(Uuid::parse_str(
        value["id"]
            .as_str()
            .ok_or("response did not contain an id")?,
    )?)
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())
        .unwrap_or_default()
}

/// Valores de um campo nos itens de uma lista.
fn field<'a>(value: &'a Value, name: &str) -> Vec<&'a str> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item[name].as_str())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn information_pages_and_banners_expose_only_live_published_content() {
    with_api(content_flow).await;
}

async fn content_flow(api: Api) -> TestResult<()> {
    let slug = api.fixture.slug(OPEN);
    let unpublished = api.visit(&slug, "/store-information").await?;
    ensure(
        unpublished.status == StatusCode::NOT_FOUND,
        "unpublished information is not found",
    )?;
    api.put(
        "/store-information",
        json!({
            "display_name": "Loja A",
            "legal_name": "Loja A Comércio de Roupas Ltda",
            "cnpj": "11.222.333/0001-81",
            "announcement": {
                "text": "Frete grátis em compras acima de R$ 400",
                "target_url": "/paginas/frete"
            },
            "seo": {"title": "Título", "description": "Desc"}
        }),
    )
    .await?;
    let logo = api.seed_image(OPEN).await?;
    sqlx::query(
        "UPDATE content_store_information_versions SET logo_image_id = $2 WHERE tenant_id = $1",
    )
    .bind(api.fixture.tenants[OPEN])
    .bind(logo)
    .execute(&api.database)
    .await?;
    api.publish(OPEN, "/store-information").await?;
    api.put("/store-information", json!({"display_name": "Rascunho"}))
        .await?;
    let information = api.public("/store-information").await?;
    ensure(
        information.body["display_name"] == "Loja A"
            && information.body["legal_name"] == "Loja A Comércio de Roupas Ltda"
            && information.body["cnpj"] == "11222333000181"
            && information.body["announcement"]
                == json!({
                    "text": "Frete grátis em compras acima de R$ 400",
                    "target_url": "/paginas/frete"
                })
            && information.body["seo"] == json!({"title": "Título", "description": "Desc"})
            && information.body["logo"]["url"]
                == format!("/api/v1/public/stores/{slug}/images/{logo}")
            && information.body["logo"]["content_type"] == "image/png",
        format!("published information: {}", information.body),
    )?;
    ensure(information.max_age()? == 60, "information cache")?;

    let now = now();
    let published = api.page(OPEN, "publicada", "B publicada").await?;
    api.publish(OPEN, &format!("/pages/{published}")).await?;
    let current = api.page(OPEN, "vigente", "A vigente").await?;
    api.schedule(&format!("/pages/{current}"), now - 60, Some(now + 3600))
        .await?;
    let future = api.page(OPEN, "futura", "Futura").await?;
    api.schedule(&format!("/pages/{future}"), now + 3600, None)
        .await?;
    api.page(OPEN, "rascunho", "Rascunho").await?;
    let foreign = api.page(OTHER, "alheia", "Alheia").await?;
    api.publish(OTHER, &format!("/pages/{foreign}")).await?;

    let pages = api.public("/pages").await?;
    ensure(
        field(&pages.body["items"], "slug") == ["vigente", "publicada"],
        format!("live pages by title: {}", pages.body),
    )?;
    ensure(
        pages.body["items"][0]["show_in_menu"] == true
            && pages.body["items"][1]["show_in_menu"] == false,
        format!("the list says which pages go to the menu: {}", pages.body),
    )?;
    let second = api.public("/pages?limit=1&offset=1").await?;
    ensure(
        field(&second.body["items"], "slug") == ["publicada"],
        "pagination",
    )?;
    let page = api.public("/pages/publicada").await?;
    ensure(
        page.body["body"] == "<b>texto puro</b>" && page.body["seo"]["title"] == "SEO",
        format!("public page: {}", page.body),
    )?;

    let (second_hero, second_image) = api.banner(OPEN, "home_hero", 2, "Segundo").await?;
    let (first_hero, _) = api.banner(OPEN, "home_hero", 1, "Primeiro").await?;
    let (side, _) = api.banner(OPEN, "home_secondary", 0, "Lateral").await?;
    let (scheduled, _) = api.banner(OPEN, "home_hero", 0, "Futuro").await?;
    api.banner(OPEN, "home_hero", 0, "Só rascunho").await?;
    for banner in [second_hero, first_hero, side] {
        api.publish(OPEN, &format!("/banners/{banner}")).await?;
    }
    api.schedule(&format!("/banners/{scheduled}"), now + 3600, None)
        .await?;
    let banners = api.public("/banners").await?;
    ensure(
        field(&banners.body["items"], "title") == ["Primeiro", "Segundo", "Lateral"],
        format!("live banners in order: {}", banners.body),
    )?;
    ensure(
        banners.body["items"][1]["image"]["url"]
            == format!("/api/v1/public/stores/{slug}/images/{second_image}"),
        "banner image url",
    )?;
    let filtered = api.public("/banners?placement=home_secondary").await?;
    ensure(
        field(&filtered.body["items"], "title") == ["Lateral"],
        "placement filter",
    )?;
    // Topo da loja (ADR-038): só com o filtro, um único item, sem mudar a lista geral.
    let empty = api.public("/banners?placement=store_header").await?;
    ensure(
        empty.body == json!({"items": []}) && empty.max_age()? == 60,
        format!("a store without header image: {}", empty.body),
    )?;
    for (order, title) in [(1, "Topo reserva"), (0, "Topo")] {
        let (header, _) = api.banner(OPEN, "store_header", order, title).await?;
        api.publish(OPEN, &format!("/banners/{header}")).await?;
    }
    let (foreign, _) = api.banner(OTHER, "store_header", 0, "Topo alheio").await?;
    api.publish(OTHER, &format!("/banners/{foreign}")).await?;
    let header = api.public("/banners?placement=store_header").await?;
    ensure(
        field(&header.body["items"], "title") == ["Topo"]
            && header.body["items"][0]["placement"] == "store_header",
        format!("first live header image: {}", header.body),
    )?;
    ensure(
        api.public("/banners").await?.body == banners.body,
        "the unfiltered list keeps the homepage placements only",
    )?;
    let normalized = api
        .visit(&slug.to_uppercase(), "/banners?tenant_id=x")
        .await?;
    ensure(
        normalized.body == banners.body,
        format!("slug is normalized and tenant ignored: {}", normalized.body),
    )?;

    // Loja fechada, inexistente e itens ausentes ou alheios são indistinguíveis.
    let missing = api.visit("nao-existe", "/store-information").await?;
    ensure(missing.status == StatusCode::NOT_FOUND, "unknown store")?;
    for path in [
        "/store-information",
        "/pages",
        "/pages/publicada",
        "/banners",
        "/banners?placement=store_header",
        "/homepage",
        "/collections/verao",
        &format!("/images/{second_image}"),
    ] {
        // `%00` é um byte nulo, que o PostgreSQL recusa: precisa ser 404, nunca 503.
        for store in [
            api.fixture.slug(CLOSED),
            "nao-existe".to_owned(),
            "%00".to_owned(),
            "lo%00ja".to_owned(),
        ] {
            let reply = api.visit(&store, path).await?;
            ensure(
                reply.status == StatusCode::NOT_FOUND
                    && reply.body == missing.body
                    && reply.cache_control == "no-store",
                format!("{store}{path}: {} {}", reply.status, reply.body),
            )?;
        }
    }
    for path in [
        "/pages/futura",
        "/pages/rascunho",
        "/pages/alheia",
        "/pages/nao-existe",
        "/pages/%00",
        "/collections/%00",
        "/collections/ver%00ao",
    ] {
        let reply = api.visit(&slug, path).await?;
        ensure(
            reply.status == StatusCode::NOT_FOUND
                && reply.body == missing.body
                && reply.cache_control == "no-store",
            format!("{path}: {} {}", reply.status, reply.body),
        )?;
    }
    for path in [
        "/banners?placement=footer",
        "/pages?limit=0",
        "/pages?limit=101",
        "/pages?limit=x",
        "/pages?offset=10001",
        "/images/abc",
    ] {
        let reply = api.visit(&slug, path).await?;
        ensure(
            reply.status == StatusCode::UNPROCESSABLE_ENTITY
                && reply.body["error"]["code"] == "validation_error"
                && reply.cache_control == "no-store",
            format!("{path}: {} {}", reply.status, reply.body),
        )?;
    }
    Ok(())
}

#[tokio::test]
async fn homepage_and_collections_resolve_published_content_in_order() {
    with_api(layout_flow).await;
}

async fn layout_flow(api: Api) -> TestResult<()> {
    let slug = api.fixture.slug(OPEN);
    let empty = api.public("/homepage").await?;
    ensure(
        empty.body == json!({"sections": []}),
        "unpublished homepage",
    )?;

    let [shirt, dress, draft, archived] = api.fixture.products;
    sqlx::query("UPDATE catalog_products SET price = 59.90 WHERE id = ANY($1)")
        .bind([shirt, dress])
        .execute(&api.database)
        .await?;
    let small = api.seed_variant(OPEN, shirt, "P", None).await?;
    api.seed_variant(OPEN, shirt, "G", Some("79.9")).await?;
    api.seed_variant(OPEN, dress, "Único", None).await?;
    api.set_stock(small, 1).await?;
    let mut collections = Vec::new();
    for (name, slug) in [("Verão", "verao"), ("Oculta", "oculta")] {
        let created = api
            .post(
                "/collections",
                json!({"name": name, "slug": slug, "description": "Peças leves"}),
            )
            .await?;
        let id = id_of(&created)?;
        for product in [dress, draft, shirt, archived] {
            api.post(
                &format!("/collections/{id}/products"),
                json!({"product_id": product}),
            )
            .await?;
        }
        collections.push(id);
    }
    api.publish(OPEN, &format!("/collections/{}", collections[0]))
        .await?;
    let (banner, _) = api.banner(OPEN, "home_hero", 0, "Destaque").await?;
    api.publish(OPEN, &format!("/banners/{banner}")).await?;

    for section in [
        json!({"kind": "text", "title": "Olá", "body": "Bem-vindo"}),
        json!({"kind": "hero_banners", "banner_placement": "home_hero"}),
        json!({"kind": "hero_banners", "banner_placement": "home_secondary"}),
        json!({"kind": "featured_collection", "collection_id": collections[0]}),
        json!({"kind": "featured_collection", "collection_id": collections[1]}),
        json!({"kind": "featured_products", "product_ids": [draft, archived]}),
        json!({"kind": "featured_products", "product_ids": [shirt, draft, dress]}),
    ] {
        api.post("/homepage/sections", section).await?;
    }
    api.publish(OPEN, "/homepage").await?;
    // Seção acrescentada depois da publicação fica só no rascunho.
    api.post(
        "/homepage/sections",
        json!({"kind": "text", "body": "Rascunho"}),
    )
    .await?;

    // `active` sem publicação na vitrine não aparece (ADR-030).
    let unpublished = api.public("/collections/verao").await?;
    ensure(
        unpublished.body["products"] == json!([]),
        format!("unpublished products are omitted: {}", unpublished.body),
    )?;
    let homepage = api.public("/homepage").await?;
    ensure(
        field(&homepage.body["sections"], "kind")
            == ["text", "hero_banners", "featured_collection"],
        format!("sections without visible products: {}", homepage.body),
    )?;
    api.publish(OPEN, &format!("/products/{shirt}")).await?;
    let partial = api.public("/collections/verao").await?;
    ensure(
        field(&partial.body["products"], "slug") == ["camisa"],
        format!("only the published product: {}", partial.body),
    )?;
    api.publish(OPEN, &format!("/products/{dress}")).await?;

    let homepage = api.public("/homepage").await?;
    let sections = &homepage.body["sections"];
    ensure(
        field(sections, "kind")
            == [
                "text",
                "hero_banners",
                "featured_collection",
                "featured_products",
            ],
        format!("sections in order: {}", homepage.body),
    )?;
    // O mesmo item da listagem: faixa de preço e disponibilidade, sem outra consulta.
    let product = |id: Uuid, name: &str, max: &str, state: &str| {
        json!({
            "id": id,
            "name": name,
            "slug": name,
            "price_range": {
                "min": {"amount": "59.90", "currency": "BRL"},
                "max": {"amount": max, "currency": "BRL"}
            },
            "photo": null,
            "purchase_state": state,
            "requires_height": true
        })
    };
    let shirt_item = product(shirt, "camisa", "79.90", "purchasable");
    let dress_item = product(dress, "vestido", "59.90", "unavailable");
    let ordered = json!([dress_item, shirt_item]);
    let listed = api.public("/products?sort=name_asc").await?;
    ensure(
        listed.body["items"] == json!([shirt_item, dress_item]),
        format!("same item as the catalog list: {}", listed.body),
    )?;
    ensure(
        sections[1]["banners"][0]["title"] == "Destaque"
            && sections[2]["collection"]["slug"] == "verao"
            && sections[2]["collection"]["products"] == ordered
            && sections[3]["products"] == json!([shirt_item, dress_item]),
        format!("resolved sections: {}", homepage.body),
    )?;

    let collection = api.public("/collections/verao").await?;
    ensure(
        collection.body
            == json!({
                "slug": "verao",
                "name": "Verão",
                "description": "Peças leves",
                "products": ordered,
            }),
        format!("public collection: {}", collection.body),
    )?;
    for path in ["/collections/oculta", "/collections/nao-existe"] {
        let reply = api.visit(&slug, path).await?;
        ensure(
            reply.status == StatusCode::NOT_FOUND && reply.cache_control == "no-store",
            path,
        )?;
    }
    let foreign = api
        .visit(&api.fixture.slug(OTHER), "/collections/verao")
        .await?;
    ensure(
        foreign.status == StatusCode::NOT_FOUND,
        "collections are tenant scoped",
    )?;

    api.post("/homepage/unpublish", json!({})).await?;
    let withdrawn = api.public("/homepage").await?;
    ensure(
        withdrawn.body == json!({"sections": []}),
        "withdrawn homepage",
    )
}

#[tokio::test]
async fn cache_lifetime_never_passes_the_next_schedule_boundary() {
    with_api(cache_flow).await;
}

async fn cache_flow(api: Api) -> TestResult<()> {
    api.post(
        "/homepage/sections",
        json!({"kind": "hero_banners", "banner_placement": "home_hero"}),
    )
    .await?;
    api.publish(OPEN, "/homepage").await?;
    for path in ["/pages", "/banners", "/homepage"] {
        ensure(api.public(path).await?.max_age()? == 60, "default max-age")?;
    }

    let start = now() + 30;
    let page = api.page(OPEN, "futura", "Futura").await?;
    api.schedule(&format!("/pages/{page}"), start, None).await?;
    let (banner, _) = api.banner(OPEN, "home_hero", 0, "Futuro").await?;
    api.schedule(&format!("/banners/{banner}"), start, None)
        .await?;
    for path in ["/pages", "/banners", "/homepage"] {
        let max_age = api.public(path).await?.max_age()?;
        ensure(
            (1..=30).contains(&max_age),
            format!("{path} must not pass the start: {max_age}"),
        )?;
    }
    let other = api.public("/banners?placement=home_secondary").await?;
    ensure(other.max_age()? == 60, "unaffected placement")?;

    let end = now() + 20;
    api.schedule(&format!("/pages/{page}"), now() - 60, Some(end))
        .await?;
    api.schedule(&format!("/banners/{banner}"), now() - 60, Some(end))
        .await?;
    for path in ["/pages", "/pages/futura", "/banners", "/homepage"] {
        let max_age = api.public(path).await?.max_age()?;
        ensure(
            (1..=20).contains(&max_age),
            format!("{path} must not pass the end: {max_age}"),
        )?;
    }
    Ok(())
}

// --- Parte 2, Ciclo 3: catálogo público (ADR-030) ---

/// Chaves que nenhuma resposta pública de catálogo pode conter (SC-002).
const PRIVATE_CATALOG_KEYS: [&str; 17] = [
    "cost",
    "margin",
    "labor_cost",
    "machine_cost",
    "loss_percent",
    "materials",
    "supplier",
    "stock",
    "stock_quantity",
    "quantity",
    "storage_key",
    "tenant_id",
    "status",
    "published_at",
    "published_by_user_id",
    "created_at",
    "updated_at",
];

fn assert_catalog(value: &Value) -> TestResult<()> {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                ensure(
                    !PRIVATE_CATALOG_KEYS.contains(&key.as_str()),
                    format!("private field exposed: {key}"),
                )?;
                assert_catalog(value)?;
            }
            Ok(())
        }
        Value::Array(items) => items.iter().try_for_each(assert_catalog),
        _ => Ok(()),
    }
}

impl Api {
    /// Leitura de catálogo da loja principal que precisa responder 200 sem dado interno.
    async fn catalog(&self, path: &str) -> TestResult<Value> {
        let reply = self.visit(&self.fixture.slug(OPEN), path).await?;
        ensure(
            reply.status == StatusCode::OK,
            format!("GET {path}: {} {}", reply.status, reply.body),
        )?;
        ensure(
            reply.cache_control == "public, max-age=60",
            format!("GET {path}: cache {}", reply.cache_control),
        )?;
        assert_catalog(&reply.body)?;
        Ok(reply.body)
    }

    async fn refused(&self, store: &str, path: &str, status: StatusCode) -> TestResult<()> {
        let reply = self.visit(store, path).await?;
        let code = if status == StatusCode::NOT_FOUND {
            "not_found"
        } else {
            "validation_error"
        };
        ensure(
            reply.status == status
                && reply.body["error"]["code"] == code
                && reply.cache_control == "no-store",
            format!(
                "GET {store}{path}: {} {} {}",
                reply.status, reply.body, reply.cache_control
            ),
        )
    }

    async fn seed_product(
        &self,
        store: usize,
        name: &str,
        slug: &str,
        price: Option<&str>,
    ) -> TestResult<Uuid> {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO catalog_products (id, tenant_id, name, slug, status, price) \
             VALUES ($1, $2, $3, $4, 'active', $5::numeric)",
        )
        .bind(id)
        .bind(self.fixture.tenants[store])
        .bind(name)
        .bind(slug)
        .bind(price)
        .execute(&self.database)
        .await?;
        Ok(id)
    }

    /// Variante ativa; `price` é o preço próprio, que substitui o do produto.
    async fn seed_variant(
        &self,
        store: usize,
        product: Uuid,
        name: &str,
        price: Option<&str>,
    ) -> TestResult<Uuid> {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO catalog_variants \
             (id, tenant_id, product_id, sku, option_signature, name, price, created_at) \
             VALUES ($1, $2, $3, $4, $4, $5, $6::numeric, clock_timestamp())",
        )
        .bind(id)
        .bind(self.fixture.tenants[store])
        .bind(product)
        .bind(format!("SKU-{id}"))
        .bind(name)
        .bind(price)
        .execute(&self.database)
        .await?;
        Ok(id)
    }

    /// Produto `active` com uma variante, já publicado na vitrine.
    async fn seed_published(
        &self,
        store: usize,
        name: &str,
        slug: &str,
        price: &str,
    ) -> TestResult<(Uuid, Uuid)> {
        let product = self.seed_product(store, name, slug, Some(price)).await?;
        let variant = self.seed_variant(store, product, "Única", None).await?;
        self.publish(store, &format!("/products/{product}")).await?;
        Ok((product, variant))
    }

    async fn set_status(&self, table: &str, id: Uuid, status: &str) -> TestResult<()> {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} SET status = $2 WHERE id = $1"
        )))
        .bind(id)
        .bind(status)
        .execute(&self.database)
        .await?;
        Ok(())
    }

    async fn seed_category(
        &self,
        name: &str,
        slug: &str,
        parent: Option<Uuid>,
    ) -> TestResult<Uuid> {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO catalog_categories (id, tenant_id, name, slug, parent_category_id) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(id)
        .bind(self.fixture.tenants[OPEN])
        .bind(name)
        .bind(slug)
        .bind(parent)
        .execute(&self.database)
        .await?;
        Ok(id)
    }

    async fn categorize(&self, product: Uuid, category: Uuid) -> TestResult<()> {
        sqlx::query(
            "INSERT INTO catalog_product_categories (tenant_id, product_id, category_id) \
             VALUES ($1, $2, $3)",
        )
        .bind(self.fixture.tenants[OPEN])
        .bind(product)
        .bind(category)
        .execute(&self.database)
        .await?;
        Ok(())
    }
}

#[tokio::test]
async fn public_catalog_list_shows_only_visible_products_of_the_store() {
    with_api(catalog_list_flow).await;
}

async fn catalog_list_flow(api: Api) -> TestResult<()> {
    let empty = api.catalog("/products").await?;
    ensure(
        empty == json!({"items": [], "total": 0, "limit": 24, "offset": 0}),
        format!("unpublished products stay out: {empty}"),
    )?;

    let shirt = api
        .seed_product(OPEN, "Camiseta", "camiseta", Some("59.90"))
        .await?;
    api.seed_variant(OPEN, shirt, "P", None).await?;
    api.seed_variant(OPEN, shirt, "G", Some("69.9")).await?;
    let gone = api.seed_variant(OPEN, shirt, "XG", Some("1.00")).await?;
    api.set_status("catalog_variants", gone, "archived").await?;
    api.publish(OPEN, &format!("/products/{shirt}")).await?;
    let (pants, _) = api.seed_published(OPEN, "Calça", "calca", "100").await?;
    let (draft, _) = api
        .seed_published(OPEN, "Rascunho 2", "rascunho-2", "1")
        .await?;
    api.set_status("catalog_products", draft, "draft").await?;
    let (old, _) = api.seed_published(OPEN, "Antigo", "antigo", "1").await?;
    api.set_status("catalog_products", old, "archived").await?;
    api.seed_published(OTHER, "Alheio", "alheio", "1").await?;
    let hidden = api
        .seed_product(OPEN, "Não publicado", "nao-publicado", Some("1"))
        .await?;
    api.seed_variant(OPEN, hidden, "Única", None).await?;

    let list = api.catalog("/products?tenant_id=x").await?;
    let money = |amount: &str| json!({"amount": amount, "currency": "BRL"});
    let item = |id: Uuid, name: &str, slug: &str, min: &str, max: &str| {
        json!({
            "id": id,
            "name": name,
            "slug": slug,
            "price_range": {"min": money(min), "max": money(max)},
            "photo": null,
            "purchase_state": "unavailable",
            "requires_height": true,
        })
    };
    let shirt_item = item(shirt, "Camiseta", "camiseta", "59.90", "69.90");
    let pants_item = item(pants, "Calça", "calca", "100.00", "100.00");
    ensure(
        list == json!({
            "items": [pants_item, shirt_item],
            "total": 2,
            "limit": 24,
            "offset": 0,
        }),
        format!("visible products, newest first: {list}"),
    )?;
    let page = api.catalog("/products?limit=1&offset=1").await?;
    ensure(
        page == json!({"items": [shirt_item], "total": 2, "limit": 1, "offset": 1}),
        format!("second page: {page}"),
    )?;

    let slug = api.fixture.slug(OPEN);
    for query in [
        "limit=0",
        "limit=49",
        "offset=-1",
        "offset=10001",
        "limit=x",
    ] {
        api.refused(
            &slug,
            &format!("/products?{query}"),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await?;
    }
    for store in [
        api.fixture.slug(CLOSED),
        "nao-existe".to_owned(),
        "%00".to_owned(),
    ] {
        for path in ["/products", "/categories"] {
            api.refused(&store, path, StatusCode::NOT_FOUND).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn public_categories_list_only_those_with_visible_products_and_their_ancestors() {
    with_api(categories_flow).await;
}

async fn categories_flow(api: Api) -> TestResult<()> {
    let clothes = api.seed_category("Roupas", "roupas", None).await?;
    let shirts = api
        .seed_category("Camisetas", "camisetas", Some(clothes))
        .await?;
    api.seed_category("Vestidos", "vestidos", Some(clothes))
        .await?;
    let shoes = api.seed_category("Calçados", "calcados", None).await?;
    api.seed_category("Acessórios", "acessorios", None).await?;
    let hidden = api.seed_product(OPEN, "Tênis", "tenis", Some("10")).await?;
    api.seed_variant(OPEN, hidden, "Única", None).await?;
    api.categorize(hidden, shoes).await?;
    let empty = api.catalog("/categories").await?;
    ensure(empty == json!({"items": []}), format!("none: {empty}"))?;

    let (shirt, _) = api
        .seed_published(OPEN, "Camiseta", "camiseta", "10")
        .await?;
    api.categorize(shirt, shirts).await?;
    let categories = api.catalog("/categories").await?;
    ensure(
        categories
            == json!({"items": [
                {"name": "Camisetas", "slug": "camisetas", "parent_slug": "roupas"},
                {"name": "Roupas", "slug": "roupas", "parent_slug": null},
            ]}),
        format!("visible categories by name: {categories}"),
    )?;
    let other = api.visit(&api.fixture.slug(OTHER), "/categories").await?;
    ensure(
        other.body == json!({"items": []}),
        "categories are tenant scoped",
    )
}

impl Api {
    /// Foto de variante registrada como um envio deixaria, sem objeto no bucket.
    async fn seed_variant_photo(&self, variant: Uuid, position: i32) -> TestResult<Uuid> {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO catalog_variant_photos \
             (tenant_id, id, variant_id, storage_key, content_type, size_bytes, position) \
             VALUES ($1, $2, $3, $4, 'image/webp', 10, $5)",
        )
        .bind(self.fixture.tenants[OPEN])
        .bind(id)
        .bind(variant)
        .bind(format!(
            "tenants/{}/variants/{id}",
            self.fixture.tenants[OPEN]
        ))
        .bind(position)
        .execute(&self.database)
        .await?;
        Ok(id)
    }

    async fn seed_product_photo(&self, product: Uuid) -> TestResult<()> {
        sqlx::query(
            "UPDATE catalog_products SET photo_storage_key = $2, photo_content_type = 'image/jpeg', \
             photo_size_bytes = 10, photo_updated_at = now() WHERE id = $1",
        )
        .bind(product)
        .bind(format!("tenants/{}/products/{product}", self.fixture.tenants[OPEN]))
        .execute(&self.database)
        .await?;
        Ok(())
    }

    async fn seed_option(
        &self,
        product: Uuid,
        variant: Uuid,
        name: &str,
        value: &str,
    ) -> TestResult<()> {
        sqlx::query(
            "INSERT INTO catalog_variant_options \
             (tenant_id, product_id, variant_id, option_name, option_value, option_name_key, \
              option_value_key) VALUES ($1, $2, $3, $4, $5, lower($4), lower($5))",
        )
        .bind(self.fixture.tenants[OPEN])
        .bind(product)
        .bind(variant)
        .bind(name)
        .bind(value)
        .execute(&self.database)
        .await?;
        Ok(())
    }
}

#[tokio::test]
async fn public_product_detail_shows_variants_prices_and_ordered_photos() {
    with_api(detail_flow).await;
}

async fn detail_flow(api: Api) -> TestResult<()> {
    let slug = api.fixture.slug(OPEN);
    let clothes = api.seed_category("Roupas", "roupas", None).await?;
    let basics = api.seed_category("Básicos", "basicos", None).await?;
    let shirt = api
        .seed_product(OPEN, "Camiseta Básica", "camiseta-basica", Some("59.9"))
        .await?;
    sqlx::query("UPDATE catalog_products SET description = 'Algodão' WHERE id = $1")
        .bind(shirt)
        .execute(&api.database)
        .await?;
    api.categorize(shirt, clothes).await?;
    api.categorize(shirt, basics).await?;
    let small = api.seed_variant(OPEN, shirt, "P Azul", None).await?;
    api.seed_option(shirt, small, "Tamanho", "P").await?;
    api.seed_option(shirt, small, "Cor", "Azul").await?;
    sqlx::query(
        "INSERT INTO catalog_option_colors \
         (tenant_id, product_id, option_name_key, option_value_key, color) \
         VALUES ($1, $2, 'cor', 'azul', '#1f3a5f')",
    )
    .bind(api.fixture.tenants[OPEN])
    .bind(shirt)
    .execute(&api.database)
    .await?;
    let large = api.seed_variant(OPEN, shirt, "G", Some("69.00")).await?;
    let gone = api.seed_variant(OPEN, shirt, "XG", Some("1")).await?;
    api.set_status("catalog_variants", gone, "archived").await?;
    let second_photo = api.seed_variant_photo(small, 1).await?;
    let first_photo = api.seed_variant_photo(small, 0).await?;
    api.seed_variant_photo(gone, 0).await?;
    let path = "/products/camiseta-basica";
    api.refused(&slug, path, StatusCode::NOT_FOUND).await?;
    api.publish(OPEN, &format!("/products/{shirt}")).await?;

    // Sem foto do produto, a lista usa a principal da variante ativa mais antiga com foto.
    let photo = |id: Uuid| {
        json!({
            "id": id,
            "content_type": "image/webp",
            "url": format!("/api/v1/public/stores/{slug}/variant-photos/{id}"),
        })
    };
    let list = api.catalog("/products").await?;
    ensure(
        list["items"][0]["photo"] == photo(first_photo),
        format!("variant fallback photo: {list}"),
    )?;
    api.seed_product_photo(shirt).await?;
    let product_photo = json!({
        "content_type": "image/jpeg",
        "url": format!("/api/v1/public/stores/{slug}/products/camiseta-basica/photo"),
    });
    let list = api.catalog("/products").await?;
    ensure(
        list["items"][0]["photo"] == product_photo,
        format!("product photo wins: {list}"),
    )?;

    let detail = api.catalog("/products/CAMISETA-basica").await?;
    let money = |amount: &str| json!({"amount": amount, "currency": "BRL"});
    ensure(
        detail
            == json!({
                "id": shirt,
                "name": "Camiseta Básica",
                "slug": "camiseta-basica",
                "description": "Algodão",
                "categories": [
                    {"name": "Básicos", "slug": "basicos"},
                    {"name": "Roupas", "slug": "roupas"},
                ],
                "photo": product_photo,
                "purchase_state": "unavailable",
                "requires_height": true,
                "variants": [
                    {
                        "id": small,
                        "name": "P Azul",
                        "sku": format!("SKU-{small}"),
                        "options": [
                            {"name": "Cor", "value": "Azul", "color": "#1f3a5f"},
                            {"name": "Tamanho", "value": "P", "color": null},
                        ],
                        "price": money("59.90"),
                        "photos": [photo(first_photo), photo(second_photo)],
                        "purchase_state": "unavailable",
                    },
                    {
                        "id": large,
                        "name": "G",
                        "sku": format!("SKU-{large}"),
                        "options": [],
                        "price": money("69.00"),
                        "photos": [],
                        "purchase_state": "unavailable",
                    },
                ],
            }),
        format!("public detail: {detail}"),
    )?;

    let (draft, _) = api
        .seed_published(OPEN, "R", "rascunho-publicado", "1")
        .await?;
    api.set_status("catalog_products", draft, "draft").await?;
    let (old, _) = api.seed_published(OPEN, "A", "antigo", "1").await?;
    api.set_status("catalog_products", old, "archived").await?;
    api.seed_published(OTHER, "Alheio", "alheio", "1").await?;
    for hidden in [
        "rascunho-publicado",
        "antigo",
        "alheio",
        "nao-existe",
        "camisa",
        "%00",
        "a%20b",
    ] {
        api.refused(&slug, &format!("/products/{hidden}"), StatusCode::NOT_FOUND)
            .await?;
        api.refused(
            &slug,
            &format!("/products/{hidden}/photo"),
            StatusCode::NOT_FOUND,
        )
        .await?;
    }
    api.refused(&api.fixture.slug(CLOSED), path, StatusCode::NOT_FOUND)
        .await?;
    api.refused(&slug, "/variant-photos/abc", StatusCode::NOT_FOUND)
        .await?;
    api.admin(
        OPEN,
        Method::POST,
        &format!("/products/{shirt}/unpublish"),
        None,
    )
    .await?;
    api.refused(&slug, path, StatusCode::NOT_FOUND).await?;
    api.refused(
        &slug,
        &format!("/variant-photos/{first_photo}"),
        StatusCode::NOT_FOUND,
    )
    .await
}

struct Download {
    status: StatusCode,
    content_type: String,
    cache_control: String,
    bytes: Vec<u8>,
}

impl Api {
    /// Leitura anônima de um binário pela URL pública.
    async fn download(&self, path: &str) -> TestResult<Download> {
        let response = self
            .client
            .get(format!("{}{path}", self.base))
            .send()
            .await?;
        let header = |name: header::HeaderName| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_owned()
        };
        Ok(Download {
            status: response.status(),
            content_type: header(header::CONTENT_TYPE),
            cache_control: header(header::CACHE_CONTROL),
            bytes: response.bytes().await?.to_vec(),
        })
    }

    /// Envio de foto pela API administrativa do Catalog.
    async fn upload(
        &self,
        store: usize,
        method: Method,
        path: &str,
        bytes: Vec<u8>,
    ) -> TestResult<Value> {
        let response = self
            .client
            .request(method, format!("{}/api/v1/admin/catalog{path}", self.base))
            .bearer_auth(&self.tokens[store])
            .body(bytes)
            .send()
            .await?;
        ensure(
            response.status().is_success(),
            format!("upload {path}: {}", response.status()),
        )?;
        Ok(response.json().await?)
    }
}

fn png(marker: u8) -> Vec<u8> {
    vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, marker]
}

async fn test_storage_client() -> aws_sdk_s3::Client {
    let setting = |name: &str, default: &str| env::var(name).unwrap_or_else(|_| default.to_owned());
    let credentials = aws_credential_types::Credentials::new(
        setting("TEST_S3_ACCESS_KEY_ID", "fdc-local-access-key"),
        setting("TEST_S3_SECRET_ACCESS_KEY", "fdc-local-secret-key"),
        None,
        None,
        "fdc-test",
    );
    let shared = aws_config::defaults(aws_config::BehaviorVersion::latest())
        .region(aws_config::Region::new("us-east-1"))
        .credentials_provider(credentials)
        .load()
        .await;
    aws_sdk_s3::Client::from_conf(
        aws_sdk_s3::config::Builder::from(&shared)
            .endpoint_url(setting("TEST_S3_ENDPOINT", "http://127.0.0.1:8333"))
            .force_path_style(true)
            .build(),
    )
}

async fn remove_bucket(storage: &aws_sdk_s3::Client, bucket: &str) -> TestResult<()> {
    let listed = storage.list_objects_v2().bucket(bucket).send().await?;
    for key in listed.contents().iter().filter_map(|object| object.key()) {
        storage
            .delete_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await?;
    }
    storage.delete_bucket().bucket(bucket).send().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and local SeaweedFS at TEST_S3_ENDPOINT"]
async fn public_catalog_photos_are_served_from_object_storage() {
    let storage = test_storage_client().await;
    let bucket = format!("fdc-public-catalog-{}", Uuid::new_v4());
    storage
        .create_bucket()
        .bucket(&bucket)
        .send()
        .await
        .unwrap_or_else(|error| panic!("temporary photo bucket must be created: {error}"));
    // Numa tarefa própria para que o bucket seja removido mesmo se o fluxo falhar.
    let result = tokio::spawn({
        let configured = bucket.clone();
        async move {
            with_configured_api(
                move |config| config.object_storage.bucket = configured,
                public_photos_flow,
            )
            .await;
        }
    })
    .await;
    let cleanup = remove_bucket(&storage, &bucket).await;
    cleanup.unwrap_or_else(|error| panic!("temporary photo bucket must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("public photo flow failed: {error}"));
}

async fn public_photos_flow(api: Api) -> TestResult<()> {
    let (product, variant) = api
        .seed_published(OPEN, "Camisa", "camisa-foto", "10")
        .await?;
    let photo_path = format!(
        "/api/v1/public/stores/{}/products/camisa-foto/photo",
        api.fixture.slug(OPEN)
    );
    let missing = api.download(&photo_path).await?;
    ensure(missing.status == StatusCode::NOT_FOUND, "no photo yet")?;

    api.upload(
        OPEN,
        Method::PUT,
        &format!("/products/{product}/photo"),
        png(1),
    )
    .await?;
    let uploaded = api
        .upload(
            OPEN,
            Method::POST,
            &format!("/variants/{variant}/photos"),
            png(2),
        )
        .await?;
    let photo_id = id_of(&uploaded)?;
    let variant_path = format!(
        "/api/v1/public/stores/{}/variant-photos/{photo_id}",
        api.fixture.slug(OPEN)
    );

    let photo = api.download(&photo_path).await?;
    ensure(
        photo.status == StatusCode::OK
            && photo.bytes == png(1)
            && photo.content_type == "image/png"
            && photo.cache_control == "public, max-age=60",
        format!("product photo: {} {}", photo.status, photo.cache_control),
    )?;
    let photo = api.download(&variant_path).await?;
    ensure(
        photo.status == StatusCode::OK
            && photo.bytes == png(2)
            && photo.content_type == "image/png"
            && photo.cache_control == "public, max-age=31536000, immutable",
        format!("variant photo: {} {}", photo.status, photo.cache_control),
    )?;
    api.upload(
        OPEN,
        Method::PUT,
        &format!("/products/{product}/photo"),
        png(3),
    )
    .await?;
    ensure(
        api.download(&photo_path).await?.bytes == png(3),
        "a replaced photo is served",
    )?;

    let (_, foreign_variant) = api.seed_published(OTHER, "Alheia", "alheia", "10").await?;
    let foreign = api
        .upload(
            OTHER,
            Method::POST,
            &format!("/variants/{foreign_variant}/photos"),
            png(4),
        )
        .await?;
    let foreign_id = id_of(&foreign)?;
    let own = api
        .download(&format!(
            "/api/v1/public/stores/{}/variant-photos/{foreign_id}",
            api.fixture.slug(OTHER)
        ))
        .await?;
    ensure(own.status == StatusCode::OK, "served by its own store")?;

    let not_found = |reply: &Download| {
        reply.status == StatusCode::NOT_FOUND && reply.cache_control == "no-store"
    };
    let base = format!(
        "/api/v1/public/stores/{}/variant-photos",
        api.fixture.slug(OPEN)
    );
    for hidden in [
        foreign_id.to_string(),
        Uuid::new_v4().to_string(),
        "x".to_owned(),
    ] {
        ensure(
            not_found(&api.download(&format!("{base}/{hidden}")).await?),
            format!("variant photo {hidden}"),
        )?;
    }
    api.set_status("catalog_variants", variant, "archived")
        .await?;
    ensure(
        not_found(&api.download(&variant_path).await?),
        "archived variant",
    )?;
    api.set_status("catalog_variants", variant, "active")
        .await?;
    api.admin(
        OPEN,
        Method::POST,
        &format!("/products/{product}/unpublish"),
        None,
    )
    .await?;
    for path in [&photo_path, &variant_path] {
        ensure(
            not_found(&api.download(path).await?),
            format!("withdrawn product: {path}"),
        )?;
    }
    Ok(())
}

impl Api {
    /// Define o saldo pela API administrativa do Inventory.
    async fn set_stock(&self, variant: Uuid, quantity: i64) -> TestResult<()> {
        let response = self
            .client
            .put(format!(
                "{}/api/v1/admin/inventory/variants/{variant}/stock",
                self.base
            ))
            .bearer_auth(&self.tokens[OPEN])
            .header("idempotency-key", Uuid::new_v4().to_string())
            .json(&json!({"quantity": quantity}))
            .send()
            .await?;
        let status = response.status();
        ensure(
            status.is_success(),
            format!("set stock: {status} {}", response.text().await?),
        )
    }
}

#[tokio::test]
async fn public_availability_reflects_stock_without_quantities() {
    with_api(availability_flow).await;
}

async fn availability_flow(api: Api) -> TestResult<()> {
    let (shirt, stocked) = api.seed_published(OPEN, "Camisa", "camisa-x", "10").await?;
    let empty = api.seed_variant(OPEN, shirt, "Zerada", None).await?;
    let never = api.seed_variant(OPEN, shirt, "Sem saldo", None).await?;
    let (_, lonely) = api.seed_published(OPEN, "Meia", "meia", "5").await?;
    api.set_stock(stocked, 3).await?;
    api.set_stock(empty, 0).await?;
    api.set_stock(lonely, 1).await?;
    api.set_stock(lonely, 0).await?;

    let states = |list: &Value| -> Vec<(String, String)> {
        field(&list["items"], "slug")
            .into_iter()
            .map(str::to_owned)
            .zip(
                field(&list["items"], "purchase_state")
                    .into_iter()
                    .map(str::to_owned),
            )
            .collect()
    };
    let list = api.catalog("/products").await?;
    ensure(
        states(&list)
            == [
                ("meia".to_owned(), "unavailable".to_owned()),
                ("camisa-x".to_owned(), "purchasable".to_owned()),
            ],
        format!("list states: {list}"),
    )?;
    let detail = api.catalog("/products/camisa-x").await?;
    ensure(
        detail["purchase_state"] == "purchasable"
            && detail["variants"][0]["id"] == stocked.to_string()
            && detail["variants"][1]["id"] == empty.to_string()
            && detail["variants"][2]["id"] == never.to_string()
            && field(&detail["variants"], "purchase_state")
                == ["purchasable", "unavailable", "unavailable"],
        format!("detail states: {detail}"),
    )
}

#[tokio::test]
async fn variant_availability_reader_is_scoped_by_tenant_and_balance() {
    with_api(availability_reader_flow).await;
}

async fn availability_reader_flow(api: Api) -> TestResult<()> {
    let (_, stocked) = api.seed_published(OPEN, "A", "a", "1").await?;
    let (_, zero) = api.seed_published(OPEN, "B", "b", "1").await?;
    let (_, split) = api.seed_published(OPEN, "C", "c", "1").await?;
    api.set_stock(stocked, 2).await?;
    api.set_stock(zero, 0).await?;
    api.set_stock(split, 4).await?;
    let reader = PgInventoryRepository::new(api.database.clone());
    let ids = [stocked, zero, split, Uuid::new_v4()];
    let own = reader
        .purchasable_variants(TenantId(api.fixture.tenants[OPEN]), &ids, 0)
        .await?;
    ensure(
        own == HashSet::from([stocked, split]),
        format!("purchasable: {own:?}"),
    )?;
    let foreign = reader
        .purchasable_variants(TenantId(api.fixture.tenants[OTHER]), &ids, 0)
        .await?;
    ensure(foreign.is_empty(), format!("tenant scoped: {foreign:?}"))
}

#[tokio::test]
async fn public_catalog_search_filters_and_sorts_within_the_store() {
    with_api(search_flow).await;
}

async fn search_flow(api: Api) -> TestResult<()> {
    let clothes = api.seed_category("Roupas", "roupas", None).await?;
    let shirts = api
        .seed_category("Camisas", "camisas", Some(clothes))
        .await?;
    let (dress, _) = api.seed_published(OPEN, "Camisão", "camisao", "80").await?;
    let (shirt, stocked) = api
        .seed_published(OPEN, "camisa 100%", "camisa-cem", "40")
        .await?;
    let large = api.seed_variant(OPEN, shirt, "G", Some("120")).await?;
    let (water, _) = api
        .seed_published(OPEN, "Água_fresca", "agua", "10")
        .await?;
    api.seed_published(OTHER, "Camisa alheia", "alheia", "40")
        .await?;
    let hidden = api
        .seed_product(OPEN, "Camisa oculta", "oculta", Some("40"))
        .await?;
    api.seed_variant(OPEN, hidden, "Única", None).await?;
    api.categorize(shirt, shirts).await?;
    api.categorize(dress, clothes).await?;
    api.categorize(hidden, shirts).await?;
    api.set_stock(large, 1).await?;
    api.set_stock(stocked, 0).await?;

    let cases: [(&str, &[Uuid]); 20] = [
        ("q=camisa", &[shirt, dress]),
        ("q=CAMISAO", &[dress]),
        ("q=cam%C3%ADs%C3%A3o", &[dress]),
        ("q=%20agua", &[water]),
        ("q=0%25", &[shirt]),
        ("q=%25%25", &[]),
        ("q=a_f", &[water]),
        ("q=c_m", &[]),
        ("q=%5C%5C", &[]),
        ("category=roupas", &[shirt, dress]),
        ("category=camisas", &[shirt]),
        ("category=nao-existe", &[]),
        ("min_price=80&max_price=80", &[dress]),
        ("min_price=100", &[shirt]),
        ("max_price=10.00", &[water]),
        ("available_only=true", &[shirt]),
        ("sort=name_asc", &[water, shirt, dress]),
        ("sort=price_asc", &[water, shirt, dress]),
        ("sort=price_desc", &[dress, shirt, water]),
        ("sort=newest&q=camis&category=roupas&max_price=50", &[shirt]),
    ];
    for (query, expected) in cases {
        let list = api.catalog(&format!("/products?{query}")).await?;
        let found = field(&list["items"], "id");
        let expected: Vec<String> = expected.iter().map(Uuid::to_string).collect();
        ensure(
            found == expected && list["total"] == expected.len(),
            format!("{query}: {list}"),
        )?;
    }
    let page = api
        .catalog("/products?sort=price_asc&limit=1&offset=2")
        .await?;
    ensure(
        page["total"] == 3 && field(&page["items"], "slug") == ["camisao"],
        format!("filtered page: {page}"),
    )?;

    let slug = api.fixture.slug(OPEN);
    let long = "a".repeat(101);
    let long_query = format!("q={long}");
    for query in [
        "q=a",
        "q=",
        long_query.as_str(),
        "q=a%00",
        "category=Roupas",
        "category=a%20b",
        "min_price=2&max_price=1",
        "min_price=-1",
        "max_price=1.234",
        "sort=name_desc",
        "available_only=sim",
        "limit=1&limit=2",
    ] {
        api.refused(
            &slug,
            &format!("/products?{query}"),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await?;
    }
    let ignored = api.catalog("/products?color=blue").await?;
    ensure(ignored["total"] == 3, "unknown parameters are ignored")
}

#[tokio::test]
async fn reserved_units_are_not_shown_as_purchasable() {
    with_api(reserved_availability_flow).await;
}

async fn reserved_availability_flow(api: Api) -> TestResult<()> {
    let tenant = TenantId(api.fixture.tenants[OPEN]);
    let (_, variant) = api.seed_published(OPEN, "Saia", "saia", "10").await?;
    api.set_stock(variant, 2).await?;
    let now: i64 = sqlx::query_scalar("SELECT extract(epoch FROM now())::bigint")
        .fetch_one(&api.database)
        .await?;

    let shows = async |purchasable: bool, moment: &str| -> TestResult<()> {
        let expected = if purchasable {
            "purchasable"
        } else {
            "unavailable"
        };
        let detail = api.catalog("/products/saia").await?;
        ensure(
            detail["purchase_state"] == expected
                && detail["variants"][0]["purchase_state"] == expected,
            format!("{moment}: {detail}"),
        )?;
        let list = api.catalog("/products").await?;
        ensure(
            list["items"][0]["purchase_state"] == expected,
            format!("{moment}: {list}"),
        )?;
        let available = api.catalog("/products?available_only=true").await?;
        ensure(
            field(&available["items"], "slug").len() == usize::from(purchasable),
            format!("{moment}: {available}"),
        )?;
        for body in [detail.to_string(), list.to_string()] {
            ensure(
                !body.contains("quantity") && !body.contains("reserv"),
                format!("{moment}: {body}"),
            )?;
        }
        Ok(())
    };
    let reserve = async |quantity: u32, expires_at: i64| -> TestResult<Uuid> {
        let order = Uuid::new_v4();
        let mut transaction = api.database.begin().await?;
        reserve_variants_on_connection(
            &mut transaction,
            tenant,
            order,
            &[(variant, quantity)],
            expires_at,
            now - 10,
        )
        .await?;
        transaction.commit().await?;
        Ok(order)
    };

    shows(true, "nothing reserved").await?;
    reserve(1, now + 3600).await?;
    shows(true, "one unit left").await?;
    let order = reserve(1, now + 3600).await?;
    shows(false, "everything reserved").await?;

    let mut connection = api.database.acquire().await?;
    release_reservations_on_connection(
        &mut connection,
        tenant,
        order,
        ReleaseReason::Cancelled,
        now,
    )
    .await?;
    shows(true, "after a cancellation").await?;
    let order = reserve(1, now + 3600).await?;
    shows(false, "reserved again").await?;
    sqlx::query(
        "UPDATE inventory_stock_reservations SET created_at = created_at - interval '2 hours', \
         expires_at = now() - interval '1 second' WHERE tenant_id = $1 AND reference_id = $2",
    )
    .bind(tenant.0)
    .bind(order)
    .execute(&api.database)
    .await?;
    shows(true, "after the deadline").await
}
