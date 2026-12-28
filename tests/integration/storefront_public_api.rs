//! API pública da vitrine (Parte 2, Ciclo 2; ADR-029) contra PostgreSQL real.
//!
//! Exige `TEST_DATABASE_URL` (base dedicada) e as variáveis de `.env.example`. As imagens são
//! semeadas por SQL: as respostas JSON não dependem do bucket (os fluxos com objeto real ficam
//! em `storefront_admin_api content_images_are_stored_in_object_storage`).

use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
};
use reqwest::{Client, Method, StatusCode, header};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{env, error::Error, future::Future, sync::Arc};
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
            "seo": {"title": "SEO", "description": "Descrição SEO"}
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
            let app = build_app(AppConfig::from_env()?).await?;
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
        json!({"display_name": "Loja A", "seo": {"title": "Título", "description": "Desc"}}),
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
    let product = |id: Uuid, name: &str| json!({"id": id, "name": name, "slug": name});
    let ordered = json!([product(dress, "vestido"), product(shirt, "camisa")]);
    ensure(
        sections[1]["banners"][0]["title"] == "Destaque"
            && sections[2]["collection"]["slug"] == "verao"
            && sections[2]["collection"]["products"] == ordered
            && sections[3]["products"]
                == json!([product(shirt, "camisa"), product(dress, "vestido")]),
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
