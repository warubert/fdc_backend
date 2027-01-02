//! API administrativa de conteúdo e vitrine (Parte 2, Ciclo 1; ADR-028) contra PostgreSQL real.
//!
//! Exige `TEST_DATABASE_URL` (base dedicada) e as variáveis de `.env.example`.

use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
    identity::TenantId,
    storefront::{
        application::{PublicStoreAddress, StorefrontResolver},
        infrastructure::PgStorefrontRepository,
    },
};
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{env, error::Error, future::Future, sync::Arc};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const PASSWORD: &str = "storefront-test-password-123";
const PREFIX: &str = "/api/v1/admin/storefront";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Actor {
    Owner,
    Administrator,
    CatalogManager,
    Auditor,
    CustomerManager,
    Foreign,
}

const ACTORS: [(Actor, &str); 6] = [
    (Actor::Owner, "owner"),
    (Actor::Administrator, "administrator"),
    (Actor::CatalogManager, "catalog_manager"),
    (Actor::Auditor, "auditor"),
    (Actor::CustomerManager, "customer_manager"),
    (Actor::Foreign, "owner"),
];

struct Fixture {
    tenant_id: Uuid,
    foreign_tenant_id: Uuid,
    users: Vec<(Actor, &'static str, Uuid, String)>,
    products: [Uuid; 3],
    foreign_product: Uuid,
}

impl Fixture {
    fn new() -> Self {
        Self {
            tenant_id: Uuid::new_v4(),
            foreign_tenant_id: Uuid::new_v4(),
            users: ACTORS
                .iter()
                .map(|(actor, role)| {
                    let id = Uuid::new_v4();
                    (*actor, *role, id, format!("storefront-{id}@example.test"))
                })
                .collect(),
            products: [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()],
            foreign_product: Uuid::new_v4(),
        }
    }

    fn tenant_of(&self, actor: Actor) -> Uuid {
        if actor == Actor::Foreign {
            self.foreign_tenant_id
        } else {
            self.tenant_id
        }
    }

    fn slug(&self) -> String {
        format!("storefront-{}", self.tenant_id)
    }

    fn user_id(&self, actor: Actor) -> Uuid {
        self.users
            .iter()
            .find(|(candidate, ..)| *candidate == actor)
            .map_or_else(Uuid::nil, |(_, _, id, _)| *id)
    }
}

struct Api {
    base: String,
    client: Client,
    database: PgPool,
    fixture: Arc<Fixture>,
    tokens: Vec<(Actor, String)>,
}

impl Api {
    fn token(&self, actor: Actor) -> &str {
        self.tokens
            .iter()
            .find(|(candidate, _)| *candidate == actor)
            .map_or("", |(_, token)| token.as_str())
    }

    /// Chamada a `/api/v1/admin/storefront{path}`; corpo vazio vira `Value::Null`.
    async fn call(
        &self,
        actor: Option<Actor>,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> TestResult<(StatusCode, Value)> {
        let mut request = self
            .client
            .request(method, format!("{}{PREFIX}{path}", self.base));
        if let Some(actor) = actor {
            request = request.bearer_auth(self.token(actor));
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await?;
        let status = response.status();
        let text = response.text().await?;
        let value = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text)?
        };
        Ok((status, value))
    }

    async fn expect(
        &self,
        actor: Actor,
        method: Method,
        path: &str,
        body: Option<Value>,
        expected: StatusCode,
    ) -> TestResult<Value> {
        let (status, value) = self.call(Some(actor), method.clone(), path, body).await?;
        ensure(
            status == expected,
            format!("{method} {path} as {actor:?}: expected {expected}, got {status} {value}"),
        )?;
        Ok(value)
    }

    async fn get(&self, path: &str) -> TestResult<Value> {
        self.expect(Actor::Owner, Method::GET, path, None, StatusCode::OK)
            .await
    }

    async fn post(&self, path: &str, body: Value, expected: StatusCode) -> TestResult<Value> {
        self.expect(Actor::Owner, Method::POST, path, Some(body), expected)
            .await
    }

    async fn put(&self, path: &str, body: Value, expected: StatusCode) -> TestResult<Value> {
        self.expect(Actor::Owner, Method::PUT, path, Some(body), expected)
            .await
    }

    async fn delete(&self, path: &str, expected: StatusCode) -> TestResult<Value> {
        self.expect(Actor::Owner, Method::DELETE, path, None, expected)
            .await
    }

    /// Recusa com o código de erro documentado.
    async fn refused(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        status: StatusCode,
        code: &str,
    ) -> TestResult<()> {
        let value = self
            .expect(Actor::Owner, method, path, body, status)
            .await?;
        ensure(
            value["error"]["code"] == code,
            format!("{path}: expected code {code}, got {value}"),
        )
    }

    /// Ações de auditoria registradas para a entidade, pela API administrativa existente.
    async fn audit_actions(&self, entity_type: &str, entity_id: Uuid) -> TestResult<Vec<String>> {
        let response = self
            .client
            .get(format!(
                "{}/api/v1/admin/audit/events?entity_type={entity_type}&limit=100",
                self.base
            ))
            .bearer_auth(self.token(Actor::Owner))
            .send()
            .await?;
        ensure(
            response.status() == StatusCode::OK,
            "audit must be readable",
        )?;
        let events: Vec<Value> = response.json().await?;
        let mut actions = Vec::new();
        for event in events.iter().rev() {
            if event["entity_id"] == entity_id.to_string() {
                ensure(
                    event["actor_user_id"] == self.fixture.user_id(Actor::Owner).to_string(),
                    "audit must record the actor",
                )?;
                actions.push(event["action"].as_str().unwrap_or_default().to_owned());
            }
        }
        Ok(actions)
    }
}

/// Sobe a API com duas lojas isoladas, executa `flow` e remove os dados mesmo em falha.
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
            for (actor, _, _, email) in &fixture.users {
                let token = login(&client, &base, email, fixture.tenant_of(*actor)).await?;
                tokens.push((*actor, token));
            }
            let result = flow(Api {
                base,
                client,
                database,
                fixture,
                tokens,
            })
            .await;
            server.abort();
            let _ = server.await;
            result
        }
    });
    let result = task.await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("storefront fixtures must be removed: {error}"));
    result
        .unwrap_or_else(|error| panic!("storefront flow panicked: {error}"))
        .unwrap_or_else(|error| panic!("storefront flow failed: {error}"));
}

async fn insert_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query(
        "INSERT INTO tenants (id, name, slug) VALUES ($1, 'Loja', $2), ($3, 'Outra loja', $4)",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.slug())
    .bind(fixture.foreign_tenant_id)
    .bind(format!("storefront-{}", fixture.foreign_tenant_id))
    .execute(database)
    .await?;
    let password_hash = Argon2::default()
        .hash_password(PASSWORD.as_bytes())?
        .to_string();
    for (actor, role, user_id, email) in &fixture.users {
        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
            .bind(user_id)
            .bind(email)
            .bind(&password_hash)
            .execute(database)
            .await?;
        sqlx::query(
            "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(user_id)
        .bind(fixture.tenant_of(*actor))
        .bind(*role == "owner")
        .bind(role)
        .execute(database)
        .await?;
    }
    for (product_id, tenant_id) in fixture
        .products
        .iter()
        .map(|product| (*product, fixture.tenant_id))
        .chain([(fixture.foreign_product, fixture.foreign_tenant_id)])
    {
        sqlx::query(
            "INSERT INTO catalog_products (id, tenant_id, name, slug, status) \
             VALUES ($1, $2, 'Produto', $3, 'active')",
        )
        .bind(product_id)
        .bind(tenant_id)
        .bind(format!("produto-{product_id}"))
        .execute(database)
        .await?;
    }
    Ok(())
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    let users: Vec<Uuid> = fixture.users.iter().map(|(_, _, id, _)| *id).collect();
    sqlx::query("DELETE FROM auth_sessions WHERE user_id = ANY($1)")
        .bind(&users)
        .execute(database)
        .await?;
    // A cascata do tenant remove conteúdo, vitrine, catálogo, memberships e auditoria.
    sqlx::query("DELETE FROM tenants WHERE id = ANY($1)")
        .bind([fixture.tenant_id, fixture.foreign_tenant_id].as_slice())
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = ANY($1)")
        .bind(&users)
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

fn information(name: &str) -> Value {
    json!({
        "display_name": name,
        "description": "Moda autoral",
        "legal_name": " Loja Comércio de Roupas Ltda ",
        "cnpj": "12.abc.345/01de-35",
        "contact_email": "Contato@Loja.com",
        "contact_phone": "+55 81 99999-0000",
        "address": {"city": "Recife", "state": "PE", "postal_code": "50000-123"},
        "social_links": {"instagram_url": "https://instagram.com/loja"},
        "seo": {"title": "Loja", "description": "Moda"},
        "announcement": {"text": " Frete grátis ", "target_url": "/paginas/frete"}
    })
}

fn page(slug: &str, title: &str) -> Value {
    json!({"slug": slug, "title": title, "body": "Corpo da página", "seo": {"title": "SEO"}})
}

fn banner() -> Value {
    json!({
        "placement": "home_hero",
        "sort_order": 1,
        "title": "Verão",
        "subtitle": null,
        "target_url": "/colecoes/verao"
    })
}

#[tokio::test]
async fn store_information_is_drafted_published_and_audited() {
    with_api(store_information_flow).await;
}

async fn store_information_flow(api: Api) -> TestResult<()> {
    let path = "/store-information";
    let empty = api.get(path).await?;
    ensure(
        empty["draft"].is_null() && empty["published"].is_null(),
        format!("a new store has no information: {empty}"),
    )?;
    api.refused(
        Method::POST,
        "/store-information/publish",
        None,
        StatusCode::CONFLICT,
        "store_information_draft_missing",
    )
    .await?;

    let saved = api.put(path, information("Loja A"), StatusCode::OK).await?;
    ensure(
        saved["published"].is_null()
            && saved["draft"]["legal_name"] == "Loja Comércio de Roupas Ltda"
            && saved["draft"]["cnpj"] == "12ABC34501DE35"
            && saved["draft"]["announcement"]
                == json!({"text": "Frete grátis", "target_url": "/paginas/frete"})
            && saved["draft"]["contact_email"] == "contato@loja.com"
            && saved["draft"]["address"]["postal_code"] == "50000123"
            && saved["draft"]["seo"]["title"] == "Loja",
        format!("draft must be normalized and unpublished: {saved}"),
    )?;
    let published = api
        .post("/store-information/publish", json!({}), StatusCode::OK)
        .await?;
    ensure(
        published["published"] == published["draft"]
            && published["published_at"].as_i64().is_some()
            && published["published_by_user_id"] == api.fixture.user_id(Actor::Owner).to_string(),
        format!("publication must record author and instant: {published}"),
    )?;
    api.post("/store-information/publish", json!({}), StatusCode::OK)
        .await?;

    api.put(path, information("Loja nova"), StatusCode::OK)
        .await?;
    for invalid in [
        json!({"display_name": " "}),
        json!({"display_name": "x", "contact_email": "invalido"}),
        json!({"display_name": "x", "cnpj": "11.222.333/0001-82"}),
        json!({"display_name": "x", "announcement": {"text": "x".repeat(121)}}),
        json!({"display_name": "x", "announcement": {"text": "x", "target_url": "http://x.com"}}),
        json!({"display_name": "x", "announcement": {"target_url": "/x"}}),
        json!({"display_name": "x", "social_links": {"instagram_url": "http://x.com"}}),
        json!({"description": "sem nome"}),
    ] {
        api.refused(
            Method::PUT,
            path,
            Some(invalid),
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
        )
        .await?;
    }
    let current = api.get(path).await?;
    ensure(
        current["draft"]["display_name"] == "Loja nova"
            && current["published"]["display_name"] == "Loja A",
        format!("the published version must not follow the draft: {current}"),
    )?;
    // O PUT substitui tudo: sem o campo, a faixa sai do rascunho; a publicada continua.
    let replaced = api
        .put(path, json!({"display_name": "Sem faixa"}), StatusCode::OK)
        .await?;
    ensure(
        replaced["draft"]["announcement"].is_null()
            && replaced["published"]["announcement"]["text"] == "Frete grátis",
        format!("an omitted announcement is cleared from the draft: {replaced}"),
    )?;
    let actions = api
        .audit_actions("store_information", api.fixture.tenant_id)
        .await?;
    ensure(
        actions == ["content.store_information.published"],
        format!("unexpected audit: {actions:?}"),
    )
}

/// ADR-041: a escolha do menu segue rascunho e publicação; omitida, não muda.
#[tokio::test]
async fn the_menu_choice_of_a_page_follows_its_publication() {
    with_api(menu_choice_flow).await;
}

async fn menu_choice_flow(api: Api) -> TestResult<()> {
    let with_menu = |title: &str, value: Value| {
        let mut body = page("guia", title);
        body["show_in_menu"] = value;
        body
    };
    let created = api
        .post("/pages", page("guia", "v1"), StatusCode::CREATED)
        .await?;
    ensure(
        created["draft"]["show_in_menu"] == false,
        format!("new pages stay out of the menu: {created}"),
    )?;
    let path = format!("/pages/{}", id_of(&created)?);
    api.post(&format!("{path}/publish"), json!({}), StatusCode::OK)
        .await?;
    let marked = api
        .put(&path, with_menu("v1", json!(true)), StatusCode::OK)
        .await?;
    ensure(
        marked["draft"]["show_in_menu"] == true && marked["published"]["show_in_menu"] == false,
        format!("the choice waits for the publication: {marked}"),
    )?;
    api.refused(
        Method::PUT,
        &path,
        Some(with_menu("v1", json!("sim"))),
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
    )
    .await?;
    let omitted = api.put(&path, page("guia", "v2"), StatusCode::OK).await?;
    ensure(
        omitted["draft"]["show_in_menu"] == true && omitted["draft"]["title"] == "v2",
        format!("an omitted choice is kept: {omitted}"),
    )?;
    let published = api
        .post(&format!("{path}/publish"), json!({}), StatusCode::OK)
        .await?;
    ensure(
        published["published"]["show_in_menu"] == true,
        format!("published choice: {published}"),
    )?;
    let listed = api.get("/pages").await?;
    ensure(
        listed["items"][0]["published"]["show_in_menu"] == true,
        format!("the list carries the choice: {listed}"),
    )
}

#[tokio::test]
async fn pages_and_banners_follow_the_publication_lifecycle() {
    with_api(pages_and_banners_flow).await;
}

async fn pages_and_banners_flow(api: Api) -> TestResult<()> {
    let created = api
        .post(
            "/pages",
            page("Trocas e Devoluções", "v1"),
            StatusCode::CREATED,
        )
        .await?;
    let page_id = id_of(&created)?;
    let path = format!("/pages/{page_id}");
    ensure(
        created["slug"] == "trocas-e-devolucoes"
            && created["status"] == "draft"
            && created["is_live"] == false
            && created["published"].is_null(),
        format!("new pages are drafts: {created}"),
    )?;
    api.refused(
        Method::POST,
        "/pages",
        Some(page("trocas-e-devolucoes", "x")),
        StatusCode::CONFLICT,
        "page_slug_taken",
    )
    .await?;
    api.expect(
        Actor::Foreign,
        Method::POST,
        "/pages",
        Some(page("trocas-e-devolucoes", "x")),
        StatusCode::CREATED,
    )
    .await?;
    api.refused(
        Method::POST,
        &format!("{path}/unpublish"),
        None,
        StatusCode::CONFLICT,
        "invalid_transition",
    )
    .await?;

    let start = now() + 3_600;
    for (starts_at, ends_at) in [
        (start, Some(start)),
        (start, Some(start - 1)),
        (now() - 7_200, Some(now() - 3_600)),
    ] {
        api.refused(
            Method::POST,
            &format!("{path}/schedule"),
            Some(json!({"starts_at": starts_at, "ends_at": ends_at})),
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
        )
        .await?;
    }
    let scheduled = api
        .post(
            &format!("{path}/schedule"),
            json!({"starts_at": start, "ends_at": start + 60}),
            StatusCode::OK,
        )
        .await?;
    ensure(
        scheduled["status"] == "scheduled"
            && scheduled["scheduled_start_at"] == start
            && scheduled["scheduled_end_at"] == start + 60
            && scheduled["is_live"] == false,
        format!("future schedule is not live: {scheduled}"),
    )?;
    let live = api
        .post(
            &format!("{path}/schedule"),
            json!({"starts_at": now() - 60, "ends_at": null}),
            StatusCode::OK,
        )
        .await?;
    ensure(
        live["is_live"] == true,
        format!("started schedule is live: {live}"),
    )?;

    let published = api
        .post(&format!("{path}/publish"), json!({}), StatusCode::OK)
        .await?;
    ensure(
        published["status"] == "published"
            && published["scheduled_start_at"].is_null()
            && published["is_live"] == true,
        format!("page must be published: {published}"),
    )?;
    api.refused(
        Method::PUT,
        &path,
        Some(page("outro-endereco", "v2")),
        StatusCode::CONFLICT,
        "page_slug_locked",
    )
    .await?;
    let edited = api
        .put(&path, page("trocas-e-devolucoes", "v2"), StatusCode::OK)
        .await?;
    ensure(
        edited["draft"]["title"] == "v2" && edited["published"]["title"] == "v1",
        format!("editing changes only the draft: {edited}"),
    )?;
    api.refused(
        Method::DELETE,
        &path,
        None,
        StatusCode::CONFLICT,
        "content_published",
    )
    .await?;

    // Duas publicações simultâneas resultam em um único estado e um único evento.
    let publish_path = format!("{path}/publish");
    let (first, second) = tokio::join!(
        api.call(Some(Actor::Owner), Method::POST, &publish_path, None),
        api.call(Some(Actor::Owner), Method::POST, &publish_path, None)
    );
    ensure(
        first?.0 == StatusCode::OK && second?.0 == StatusCode::OK,
        "concurrent publications must both succeed",
    )?;
    let current = api.get(&path).await?;
    ensure(
        current["published"]["title"] == "v2" && current["draft"]["title"] == "v2",
        format!("concurrent publication must be consistent: {current}"),
    )?;

    let withdrawn = api
        .post(&format!("{path}/unpublish"), json!({}), StatusCode::OK)
        .await?;
    ensure(
        withdrawn["status"] == "draft"
            && withdrawn["published"].is_null()
            && withdrawn["is_live"] == false
            && withdrawn["unpublished_at"].as_i64().is_some()
            && withdrawn["unpublished_by_user_id"] == api.fixture.user_id(Actor::Owner).to_string(),
        format!("withdrawal must be recorded: {withdrawn}"),
    )?;
    let actions = api.audit_actions("content_page", page_id).await?;
    ensure(
        actions
            == [
                "content.page.scheduled",
                "content.page.scheduled",
                "content.page.published",
                "content.page.published",
                "content.page.unpublished",
            ],
        format!("unexpected audit: {actions:?}"),
    )?;
    let listed = api.get("/pages?status=draft&limit=10").await?;
    ensure(
        listed["items"]
            .as_array()
            .is_some_and(|items| items.len() == 1),
        format!("list must be tenant scoped: {listed}"),
    )?;
    for query in ["?limit=101", "?offset=10001", "?status=archived"] {
        api.expect(
            Actor::Owner,
            Method::GET,
            &format!("/pages{query}"),
            None,
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await?;
    }
    api.delete(&path, StatusCode::NO_CONTENT).await?;
    api.expect(
        Actor::Owner,
        Method::GET,
        &path,
        None,
        StatusCode::NOT_FOUND,
    )
    .await?;

    let created = api.post("/banners", banner(), StatusCode::CREATED).await?;
    let banner_id = id_of(&created)?;
    let path = format!("/banners/{banner_id}");
    ensure(
        created["status"] == "draft"
            && created["has_image"] == false
            && created["placement"] == "home_hero"
            && created["draft"]["target_url"] == "/colecoes/verao",
        format!("new banners are drafts: {created}"),
    )?;
    for (suffix, body) in [
        ("publish", json!({})),
        ("schedule", json!({"starts_at": start, "ends_at": null})),
    ] {
        api.refused(
            Method::POST,
            &format!("{path}/{suffix}"),
            Some(body),
            StatusCode::CONFLICT,
            "banner_image_required",
        )
        .await?;
    }
    api.refused(
        Method::POST,
        &format!("{path}/unpublish"),
        None,
        StatusCode::CONFLICT,
        "invalid_transition",
    )
    .await?;
    let mut invalid = banner();
    invalid["target_url"] = json!("http://inseguro.example.com");
    api.refused(
        Method::PUT,
        &path,
        Some(invalid),
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
    )
    .await?;
    let mut moved = banner();
    moved["placement"] = json!("home_secondary");
    let updated = api.put(&path, moved, StatusCode::OK).await?;
    ensure(
        updated["placement"] == "home_secondary" && updated["status"] == "draft",
        format!("banner must be editable: {updated}"),
    )?;
    let listed = api
        .get("/banners?placement=home_secondary&status=draft")
        .await?;
    ensure(
        listed["items"]
            .as_array()
            .is_some_and(|items| items.len() == 1),
        format!("banner filter: {listed}"),
    )?;
    let mut header = banner();
    header["placement"] = json!("store_header");
    let header = api.post("/banners", header, StatusCode::CREATED).await?;
    let listed = api.get("/banners?placement=store_header").await?;
    ensure(
        header["placement"] == "store_header" && listed["items"] == json!([header]),
        format!("the header image is a banner of its own placement: {listed}"),
    )?;
    ensure(
        api.audit_actions("banner", banner_id).await?.is_empty(),
        "refused banner publications are not audited",
    )?;
    api.delete(&path, StatusCode::NO_CONTENT).await?;
    api.expect(
        Actor::Owner,
        Method::GET,
        &path,
        None,
        StatusCode::NOT_FOUND,
    )
    .await?;
    Ok(())
}

/// Uma rota da matriz de autorização; `id` é o recurso da loja endereçado pelo caminho.
struct Route {
    method: Method,
    path: String,
    body: Option<Value>,
    id: Option<Uuid>,
}

fn route(method: Method, path: impl Into<String>, body: Option<Value>, id: Option<Uuid>) -> Route {
    Route {
        method,
        path: path.into(),
        body,
        id,
    }
}

/// 401 sem token, 403 sem permissão e a mesma resposta de ID inexistente para outra loja.
/// `writers` são os papéis autorizados a escrever nas rotas.
async fn check_matrix(api: &Api, routes: &[Route], writers: &[Actor]) -> TestResult<()> {
    for route in routes {
        let path = &route.path;
        let method = &route.method;
        let (status, _) = api
            .call(None, method.clone(), path, route.body.clone())
            .await?;
        ensure(
            status == StatusCode::UNAUTHORIZED,
            format!("{method} {path} without token: {status}"),
        )?;
        let reading = *method == Method::GET;
        let mut denied = vec![Actor::CustomerManager];
        if !reading {
            denied.extend(
                [Actor::Administrator, Actor::CatalogManager, Actor::Auditor]
                    .into_iter()
                    .filter(|actor| !writers.contains(actor)),
            );
        }
        for actor in denied {
            api.expect(
                actor,
                method.clone(),
                path,
                route.body.clone(),
                StatusCode::FORBIDDEN,
            )
            .await?;
        }
        if reading {
            for actor in [Actor::Administrator, Actor::CatalogManager, Actor::Auditor] {
                api.expect(actor, method.clone(), path, None, StatusCode::OK)
                    .await?;
            }
        }
        if let Some(id) = route.id {
            let foreign = api
                .call(
                    Some(Actor::Foreign),
                    method.clone(),
                    path,
                    route.body.clone(),
                )
                .await?;
            let missing_path = path.replace(&id.to_string(), &Uuid::new_v4().to_string());
            let missing = api
                .call(
                    Some(Actor::Foreign),
                    method.clone(),
                    &missing_path,
                    route.body.clone(),
                )
                .await?;
            ensure(
                foreign == missing && foreign.0 == StatusCode::NOT_FOUND,
                format!("{method} {path} cross-tenant: {foreign:?} vs {missing:?}"),
            )?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn content_routes_enforce_authentication_permission_and_tenant_scope() {
    with_api(content_authorization_flow).await;
}

async fn content_authorization_flow(api: Api) -> TestResult<()> {
    let page_id = id_of(
        &api.post("/pages", page("matriz", "Matriz"), StatusCode::CREATED)
            .await?,
    )?;
    let banner_id = id_of(&api.post("/banners", banner(), StatusCode::CREATED).await?)?;
    api.put("/store-information", information("Loja"), StatusCode::OK)
        .await?;
    let schedule = json!({"starts_at": now() + 60, "ends_at": null});

    let mut routes = vec![
        route(Method::GET, "/store-information", None, None),
        route(
            Method::PUT,
            "/store-information",
            Some(information("x")),
            None,
        ),
        route(Method::POST, "/store-information/publish", None, None),
        route(Method::GET, "/pages", None, None),
        route(Method::POST, "/pages", Some(page("nova", "n")), None),
        route(Method::GET, "/banners", None, None),
        route(Method::POST, "/banners", Some(banner()), None),
    ];
    for (base, id, body) in [
        ("pages", page_id, page("matriz", "alterado")),
        ("banners", banner_id, banner()),
    ] {
        let path = format!("/{base}/{id}");
        routes.push(route(Method::GET, &path, None, Some(id)));
        routes.push(route(Method::PUT, &path, Some(body), Some(id)));
        routes.push(route(Method::DELETE, &path, None, Some(id)));
        routes.push(route(
            Method::POST,
            format!("{path}/publish"),
            None,
            Some(id),
        ));
        routes.push(route(
            Method::POST,
            format!("{path}/schedule"),
            Some(schedule.clone()),
            Some(id),
        ));
        routes.push(route(
            Method::POST,
            format!("{path}/unpublish"),
            None,
            Some(id),
        ));
    }
    check_matrix(
        &api,
        &routes,
        &[Actor::Administrator, Actor::CatalogManager],
    )
    .await?;

    let untouched = api.get(&format!("/pages/{page_id}")).await?;
    ensure(
        untouched["status"] == "draft" && untouched["draft"]["title"] == "Matriz",
        format!("refused requests must not change the page: {untouched}"),
    )?;
    api.get(&format!("/banners/{banner_id}")).await?;

    // `catalog_manager` escreve conteúdo.
    api.expect(
        Actor::CatalogManager,
        Method::POST,
        &format!("/pages/{page_id}/publish"),
        None,
        StatusCode::OK,
    )
    .await?;
    Ok(())
}

fn ids(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.as_str()
                        .or_else(|| item["id"].as_str())
                        .map(str::to_owned)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn collection(slug: &str) -> Value {
    json!({"name": "Verão 2027", "slug": slug, "description": "Coleção"})
}

fn text_section(body: &str) -> Value {
    json!({"kind": "text", "title": "Sobre", "body": body})
}

async fn catalog_snapshot(api: &Api) -> TestResult<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT row_to_json(p)::text FROM catalog_products p \
         WHERE tenant_id = ANY($1) ORDER BY id",
    )
    .bind([api.fixture.tenant_id, api.fixture.foreign_tenant_id].as_slice())
    .fetch_all(&api.database)
    .await?)
}

#[tokio::test]
async fn collections_and_homepage_are_ordered_published_and_leave_the_catalog_alone() {
    with_api(collections_and_homepage_flow).await;
}

async fn collections_and_homepage_flow(api: Api) -> TestResult<()> {
    let catalog_before = catalog_snapshot(&api).await?;
    let [first, second, third] = api.fixture.products;

    let created = api
        .post(
            "/collections",
            collection("Verão 2027"),
            StatusCode::CREATED,
        )
        .await?;
    let collection_id = id_of(&created)?;
    let path = format!("/collections/{collection_id}");
    ensure(
        created["slug"] == "verao-2027"
            && created["status"] == "draft"
            && created["product_ids"] == json!([]),
        format!("new collections are empty drafts: {created}"),
    )?;
    api.refused(
        Method::POST,
        "/collections",
        Some(collection("verao-2027")),
        StatusCode::CONFLICT,
        "collection_slug_taken",
    )
    .await?;
    let foreign_collection = id_of(
        &api.expect(
            Actor::Foreign,
            Method::POST,
            "/collections",
            Some(collection("verao-2027")),
            StatusCode::CREATED,
        )
        .await?,
    )?;

    let products = format!("{path}/products");
    api.post(&products, json!({"product_id": first}), StatusCode::OK)
        .await?;
    // Inclusões simultâneas são serializadas pela coleção.
    let (left, right) = tokio::join!(
        api.call(
            Some(Actor::Owner),
            Method::POST,
            &products,
            Some(json!({"product_id": second}))
        ),
        api.call(
            Some(Actor::Owner),
            Method::POST,
            &products,
            Some(json!({"product_id": third}))
        )
    );
    ensure(
        left?.0 == StatusCode::OK && right?.0 == StatusCode::OK,
        "concurrent additions must both succeed",
    )?;
    api.refused(
        Method::POST,
        &products,
        Some(json!({"product_id": first})),
        StatusCode::CONFLICT,
        "collection_product_duplicate",
    )
    .await?;
    let foreign = api
        .call(
            Some(Actor::Owner),
            Method::POST,
            &products,
            Some(json!({"product_id": api.fixture.foreign_product})),
        )
        .await?;
    let missing = api
        .call(
            Some(Actor::Owner),
            Method::POST,
            &products,
            Some(json!({"product_id": Uuid::new_v4()})),
        )
        .await?;
    ensure(
        foreign == missing && foreign.0 == StatusCode::NOT_FOUND,
        format!("foreign product must look missing: {foreign:?} {missing:?}"),
    )?;

    let order = json!([third, first, second]);
    let order_path = format!("{products}/order");
    let reordered = api
        .put(&order_path, json!({"product_ids": order}), StatusCode::OK)
        .await?;
    ensure(
        reordered["product_ids"] == order,
        format!("order must be applied: {reordered}"),
    )?;
    for invalid in [
        json!([third, first]),
        json!([third, first, first]),
        json!([third, first, api.fixture.foreign_product]),
    ] {
        api.put(
            &order_path,
            json!({"product_ids": invalid}),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await?;
    }
    ensure(
        api.get(&path).await?["product_ids"] == order,
        "a refused reorder must not change the order",
    )?;
    let removed = api
        .delete(&format!("{products}/{first}"), StatusCode::OK)
        .await?;
    ensure(
        removed["product_ids"] == json!([third, second]),
        format!("product must be removed: {removed}"),
    )?;
    api.delete(&format!("{products}/{first}"), StatusCode::NOT_FOUND)
        .await?;

    api.refused(
        Method::POST,
        &format!("{path}/unpublish"),
        None,
        StatusCode::CONFLICT,
        "invalid_transition",
    )
    .await?;
    let published = api
        .post(&format!("{path}/publish"), json!({}), StatusCode::OK)
        .await?;
    ensure(
        published["status"] == "published"
            && published["published_by_user_id"] == api.fixture.user_id(Actor::Owner).to_string(),
        format!("collection must be published: {published}"),
    )?;
    api.post(&format!("{path}/publish"), json!({}), StatusCode::OK)
        .await?;
    api.refused(
        Method::PUT,
        &path,
        Some(collection("outro")),
        StatusCode::CONFLICT,
        "collection_slug_locked",
    )
    .await?;
    api.put(&path, collection("verao-2027"), StatusCode::OK)
        .await?;
    api.post(&format!("{path}/unpublish"), json!({}), StatusCode::OK)
        .await?;
    let actions = api.audit_actions("collection", collection_id).await?;
    ensure(
        actions
            == [
                "storefront.collection.published",
                "storefront.collection.unpublished",
            ],
        format!("unexpected collection audit: {actions:?}"),
    )?;
    let listed = api.get("/collections?status=draft").await?;
    ensure(
        ids(&listed["items"]) == [collection_id.to_string()]
            && listed["items"][0]["product_count"] == 2,
        format!("collection list must be tenant scoped: {listed}"),
    )?;

    // Homepage
    let empty = api.get("/homepage").await?;
    ensure(
        empty["status"] == "draft"
            && empty["draft_sections"] == json!([])
            && empty["published_sections"] == json!([]),
        format!("new homepage is empty: {empty}"),
    )?;
    api.refused(
        Method::POST,
        "/homepage/publish",
        None,
        StatusCode::CONFLICT,
        "homepage_empty",
    )
    .await?;
    api.refused(
        Method::POST,
        "/homepage/unpublish",
        None,
        StatusCode::CONFLICT,
        "invalid_transition",
    )
    .await?;
    let sections = "/homepage/sections";
    for unknown in [
        json!({"kind": "featured_collection", "collection_id": foreign_collection}),
        json!({"kind": "featured_collection", "collection_id": Uuid::new_v4()}),
        json!({"kind": "featured_products", "product_ids": [api.fixture.foreign_product]}),
    ] {
        api.post(sections, unknown, StatusCode::NOT_FOUND).await?;
    }
    for invalid in [
        json!({"kind": "text"}),
        json!({"kind": "carousel"}),
        json!({"kind": "hero_banners", "banner_placement": "footer"}),
        json!({"kind": "hero_banners", "banner_placement": "store_header"}),
        json!({"kind": "text", "body": "x", "collection_id": collection_id}),
    ] {
        api.post(sections, invalid, StatusCode::UNPROCESSABLE_ENTITY)
            .await?;
    }
    let mut section_ids = Vec::new();
    for body in [
        json!({"kind": "hero_banners", "banner_placement": "home_hero"}),
        json!({"kind": "featured_collection", "collection_id": collection_id}),
        json!({"kind": "featured_products", "product_ids": [second, first]}),
        text_section("Texto"),
    ] {
        section_ids.push(id_of(
            &api.post(sections, body, StatusCode::CREATED).await?,
        )?);
    }
    let order_path = "/homepage/sections/order";
    let reversed: Vec<String> = section_ids.iter().rev().map(Uuid::to_string).collect();
    let reordered = api
        .put(order_path, json!({"section_ids": reversed}), StatusCode::OK)
        .await?;
    ensure(
        ids(&reordered["draft_sections"]) == reversed
            && reordered["draft_sections"][1]["product_ids"] == json!([second, first])
            && reordered["draft_sections"][3]["position"] == 3,
        format!("sections must be reordered: {reordered}"),
    )?;
    api.put(
        order_path,
        json!({"section_ids": [section_ids[0]]}),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await?;
    ensure(
        ids(&api.get("/homepage").await?["draft_sections"]) == reversed,
        "a refused reorder must not change the homepage",
    )?;
    let text_path = format!("{sections}/{}", section_ids[3]);
    api.put(
        &text_path,
        json!({"kind": "hero_banners", "banner_placement": "home_hero"}),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await?;

    let publish = "/homepage/publish";
    let (left, right) = tokio::join!(
        api.call(Some(Actor::Owner), Method::POST, publish, None),
        api.call(Some(Actor::Owner), Method::POST, publish, None)
    );
    ensure(
        left?.0 == StatusCode::OK && right?.0 == StatusCode::OK,
        "concurrent homepage publications must both succeed",
    )?;
    let published = api.get("/homepage").await?;
    let published_ids = ids(&published["published_sections"]);
    ensure(
        published["status"] == "published"
            && published_ids.len() == 4
            && published["published_at"].as_i64().is_some(),
        format!("homepage must be published: {published}"),
    )?;
    api.put(
        &format!("{sections}/{}", published_ids[0]),
        text_section("não editável"),
        StatusCode::NOT_FOUND,
    )
    .await?;
    api.put(&text_path, text_section("Novo texto"), StatusCode::OK)
        .await?;
    let edited = api.get("/homepage").await?;
    ensure(
        edited["draft_sections"][0]["body"] == "Novo texto"
            && edited["published_sections"][0]["body"] == "Texto",
        format!("editing changes only the draft: {edited}"),
    )?;

    // A coleção referenciada por qualquer seção não pode ser excluída.
    api.refused(
        Method::DELETE,
        &path,
        None,
        StatusCode::CONFLICT,
        "collection_in_use",
    )
    .await?;
    api.delete(
        &format!("{sections}/{}", section_ids[1]),
        StatusCode::NO_CONTENT,
    )
    .await?;
    api.refused(
        Method::DELETE,
        &path,
        None,
        StatusCode::CONFLICT,
        "collection_in_use",
    )
    .await?;
    api.post(publish, json!({}), StatusCode::OK).await?;
    api.delete(&path, StatusCode::NO_CONTENT).await?;
    api.expect(
        Actor::Owner,
        Method::GET,
        &path,
        None,
        StatusCode::NOT_FOUND,
    )
    .await?;

    let withdrawn = api
        .post("/homepage/unpublish", json!({}), StatusCode::OK)
        .await?;
    ensure(
        withdrawn["status"] == "draft"
            && withdrawn["published_sections"] == json!([])
            && ids(&withdrawn["draft_sections"]).len() == 3,
        format!("withdrawal keeps the draft: {withdrawn}"),
    )?;
    let actions = api.audit_actions("homepage", api.fixture.tenant_id).await?;
    ensure(
        actions
            == [
                "storefront.homepage.published",
                "storefront.homepage.published",
                "storefront.homepage.unpublished",
            ],
        format!("unexpected homepage audit: {actions:?}"),
    )?;
    ensure(
        catalog_snapshot(&api).await? == catalog_before,
        "storefront operations must not change the catalog",
    )
}

fn domain(hostname: &str) -> Value {
    json!({"hostname": hostname})
}

#[tokio::test]
async fn settings_domains_and_public_resolution() {
    with_api(settings_and_domains_flow).await;
}

async fn settings_and_domains_flow(api: Api) -> TestResult<()> {
    let tenant_id = api.fixture.tenant_id;
    let defaults = api.get("/settings").await?;
    ensure(
        defaults
            == json!({
                "public_slug": api.fixture.slug(),
                "is_open": false,
                "currency": "BRL",
                "timezone": "America/Sao_Paulo",
                "updated_at": null
            }),
        format!("unexpected default settings: {defaults}"),
    )?;
    api.put(
        "/settings",
        json!({"is_open": false, "timezone": "America/Sao_Paulo"}),
        StatusCode::OK,
    )
    .await?;
    for invalid in [
        json!({"is_open": true, "timezone": "Europe/Lisbon"}),
        json!({"is_open": true, "timezone": "America/Manaus", "currency": "USD"}),
        json!({"timezone": "America/Manaus"}),
    ] {
        api.put("/settings", invalid, StatusCode::UNPROCESSABLE_ENTITY)
            .await?;
    }

    let resolver =
        StorefrontResolver::new(Arc::new(PgStorefrontRepository::new(api.database.clone())));
    let slug = PublicStoreAddress::Slug(api.fixture.slug());
    ensure(
        resolver.resolve(slug.clone()).await?.is_none(),
        "a closed storefront must not resolve",
    )?;
    let open = json!({"is_open": true, "timezone": "America/Manaus", "currency": "BRL"});
    let updated = api.put("/settings", open.clone(), StatusCode::OK).await?;
    ensure(
        updated["is_open"] == true && updated["updated_at"].as_i64().is_some(),
        format!("settings must be saved: {updated}"),
    )?;
    api.put("/settings", open, StatusCode::OK).await?;
    ensure(
        api.audit_actions("storefront_settings", tenant_id).await?
            == ["storefront.settings.updated"],
        "only real changes are audited",
    )?;
    ensure(
        resolver.resolve(slug.clone()).await? == Some(TenantId(tenant_id)),
        "an open storefront resolves by slug",
    )?;

    let hostname = format!("loja-{}.example.com", tenant_id.simple());
    let created = api
        .post(
            "/domains",
            domain(&hostname.to_uppercase()),
            StatusCode::CREATED,
        )
        .await?;
    let domain_id = id_of(&created)?;
    ensure(
        created["hostname"] == hostname && created["status"] == "pending",
        format!("domains start pending: {created}"),
    )?;
    let host = PublicStoreAddress::Host(hostname.clone());
    ensure(
        resolver.resolve(host.clone()).await?.is_none(),
        "a pending domain must not resolve",
    )?;
    let taken = api
        .expect(
            Actor::Foreign,
            Method::POST,
            "/domains",
            Some(domain(&hostname)),
            StatusCode::CONFLICT,
        )
        .await?;
    ensure(
        taken["error"]["code"] == "domain_taken"
            && !taken.to_string().contains(&tenant_id.to_string()),
        format!("the owner must not be revealed: {taken}"),
    )?;
    for invalid in [
        "https://loja.com",
        "loja.com/x",
        "loja.com:80",
        "10.0.0.1",
        "semponto",
    ] {
        api.post(
            "/domains",
            domain(invalid),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await?;
    }
    // A verificação é futura: simula-se o estado direto no banco para provar a consulta real.
    sqlx::query("UPDATE storefront_domains SET status = 'verified' WHERE id = $1")
        .bind(domain_id)
        .execute(&api.database)
        .await?;
    ensure(
        resolver.resolve(host.clone()).await? == Some(TenantId(tenant_id)),
        "a verified domain of an open storefront resolves",
    )?;

    // Duas lojas disputando o mesmo domínio: exatamente uma vence.
    let disputed = format!("disputa-{}.example.com", tenant_id.simple());
    let (left, right) = tokio::join!(
        api.call(
            Some(Actor::Owner),
            Method::POST,
            "/domains",
            Some(domain(&disputed))
        ),
        api.call(
            Some(Actor::Foreign),
            Method::POST,
            "/domains",
            Some(domain(&disputed))
        )
    );
    let mut statuses = [left?.0.as_u16(), right?.0.as_u16()];
    statuses.sort_unstable();
    ensure(
        statuses == [201, 409],
        format!("disputed domain: {statuses:?}"),
    )?;

    // Completa até quatro e disputa a última vaga.
    let mut count = api.get("/domains").await?["items"]
        .as_array()
        .map_or(0, Vec::len);
    while count < 4 {
        let name = format!("extra{count}-{}.example.com", tenant_id.simple());
        api.post("/domains", domain(&name), StatusCode::CREATED)
            .await?;
        count += 1;
    }
    let fifth = domain(&format!("quinto-{}.example.com", tenant_id.simple()));
    let sixth = domain(&format!("sexto-{}.example.com", tenant_id.simple()));
    let (left, right) = tokio::join!(
        api.call(Some(Actor::Owner), Method::POST, "/domains", Some(fifth)),
        api.call(Some(Actor::Owner), Method::POST, "/domains", Some(sixth))
    );
    let mut statuses = [left?.0.as_u16(), right?.0.as_u16()];
    statuses.sort_unstable();
    ensure(
        statuses == [201, 422],
        format!("the limit must hold under concurrency: {statuses:?}"),
    )?;

    api.delete(&format!("/domains/{domain_id}"), StatusCode::NO_CONTENT)
        .await?;
    api.delete(&format!("/domains/{domain_id}"), StatusCode::NOT_FOUND)
        .await?;
    api.expect(
        Actor::Foreign,
        Method::POST,
        "/domains",
        Some(domain(&hostname)),
        StatusCode::CREATED,
    )
    .await?;
    ensure(
        api.audit_actions("store_domain", domain_id).await?
            == ["storefront.domain.registered", "storefront.domain.removed"],
        "domain registration and removal are audited",
    )
}

#[tokio::test]
async fn layout_routes_enforce_authentication_permission_and_tenant_scope() {
    with_api(layout_authorization_flow).await;
}

async fn layout_authorization_flow(api: Api) -> TestResult<()> {
    let [first, second, _] = api.fixture.products;
    let collection_id = id_of(
        &api.post("/collections", collection("matriz"), StatusCode::CREATED)
            .await?,
    )?;
    let collection_path = format!("/collections/{collection_id}");
    api.post(
        &format!("{collection_path}/products"),
        json!({"product_id": first}),
        StatusCode::OK,
    )
    .await?;
    let section_id = id_of(
        &api.post(
            "/homepage/sections",
            text_section("Texto"),
            StatusCode::CREATED,
        )
        .await?,
    )?;
    let domain_id = id_of(
        &api.post(
            "/domains",
            domain(&format!("m-{}.example.com", api.fixture.tenant_id.simple())),
            StatusCode::CREATED,
        )
        .await?,
    )?;

    let id = Some(collection_id);
    let section = format!("/homepage/sections/{section_id}");
    let content_routes = [
        route(Method::GET, "/collections", None, None),
        route(Method::POST, "/collections", Some(collection("n")), None),
        route(Method::GET, &collection_path, None, id),
        route(Method::PUT, &collection_path, Some(collection("m")), id),
        route(Method::DELETE, &collection_path, None, id),
        route(Method::POST, format!("{collection_path}/publish"), None, id),
        route(
            Method::POST,
            format!("{collection_path}/unpublish"),
            None,
            id,
        ),
        route(
            Method::POST,
            format!("{collection_path}/products"),
            Some(json!({"product_id": second})),
            id,
        ),
        route(
            Method::DELETE,
            format!("{collection_path}/products/{first}"),
            None,
            id,
        ),
        route(
            Method::PUT,
            format!("{collection_path}/products/order"),
            Some(json!({"product_ids": [first]})),
            id,
        ),
        route(Method::GET, "/homepage", None, None),
        route(
            Method::POST,
            "/homepage/sections",
            Some(text_section("x")),
            None,
        ),
        route(
            Method::PUT,
            &section,
            Some(text_section("x")),
            Some(section_id),
        ),
        route(Method::DELETE, &section, None, Some(section_id)),
        route(
            Method::PUT,
            "/homepage/sections/order",
            Some(json!({"section_ids": [section_id]})),
            None,
        ),
        route(Method::POST, "/homepage/publish", None, None),
        route(Method::POST, "/homepage/unpublish", None, None),
    ];
    check_matrix(
        &api,
        &content_routes,
        &[Actor::Administrator, Actor::CatalogManager],
    )
    .await?;

    let settings_routes = [
        route(Method::GET, "/settings", None, None),
        route(
            Method::PUT,
            "/settings",
            Some(json!({"is_open": true, "timezone": "America/Recife"})),
            None,
        ),
        route(Method::GET, "/domains", None, None),
        route(
            Method::POST,
            "/domains",
            Some(domain("outra.example.com")),
            None,
        ),
        route(
            Method::DELETE,
            format!("/domains/{domain_id}"),
            None,
            Some(domain_id),
        ),
    ];
    check_matrix(&api, &settings_routes, &[Actor::Administrator]).await?;

    let untouched = api.get(&collection_path).await?;
    ensure(
        untouched["status"] == "draft" && untouched["product_ids"] == json!([first]),
        format!("refused requests must not change the collection: {untouched}"),
    )?;
    ensure(
        api.get("/settings").await?["is_open"] == false,
        "settings must be unchanged",
    )
}

#[tokio::test]
async fn malformed_path_identifiers_use_the_common_error() {
    with_api(malformed_identifier_flow).await;
}

async fn malformed_identifier_flow(api: Api) -> TestResult<()> {
    let id = Uuid::new_v4();
    let routes = [
        (Method::GET, "/pages/abc".to_owned()),
        (Method::DELETE, "/pages/abc".to_owned()),
        (Method::POST, "/pages/abc/publish".to_owned()),
        (Method::POST, "/pages/abc/unpublish".to_owned()),
        (Method::GET, "/banners/abc".to_owned()),
        (Method::DELETE, "/banners/abc".to_owned()),
        (Method::POST, "/banners/abc/publish".to_owned()),
        (Method::POST, "/banners/abc/unpublish".to_owned()),
        (Method::GET, "/collections/abc".to_owned()),
        (Method::DELETE, "/collections/abc".to_owned()),
        (Method::POST, "/collections/abc/publish".to_owned()),
        (Method::POST, "/collections/abc/unpublish".to_owned()),
        (Method::DELETE, format!("/collections/{id}/products/abc")),
        (Method::DELETE, "/homepage/sections/abc".to_owned()),
        (Method::DELETE, "/domains/abc".to_owned()),
    ];
    let with_body = [
        (Method::PUT, "/pages/abc", page("x", "x")),
        (
            Method::POST,
            "/pages/abc/schedule",
            json!({"starts_at": now() + 60}),
        ),
        (Method::PUT, "/banners/abc", banner()),
        (
            Method::POST,
            "/banners/abc/schedule",
            json!({"starts_at": now() + 60}),
        ),
        (Method::PUT, "/collections/abc", collection("x")),
        (
            Method::POST,
            "/collections/abc/products",
            json!({"product_id": id}),
        ),
        (
            Method::PUT,
            "/collections/abc/products/order",
            json!({"product_ids": []}),
        ),
        (Method::PUT, "/homepage/sections/abc", text_section("x")),
    ];
    let cases = routes
        .into_iter()
        .map(|(method, path)| (method, path, None))
        .chain(
            with_body
                .into_iter()
                .map(|(method, path, body)| (method, path.to_owned(), Some(body))),
        );
    for (method, path, body) in cases {
        let (status, _) = api.call(None, method.clone(), &path, body.clone()).await?;
        ensure(
            status == StatusCode::UNAUTHORIZED,
            format!("{method} {path} without token: {status}"),
        )?;
        api.refused(
            method,
            &path,
            body,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
        )
        .await?;
    }
    Ok(())
}

const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3];
const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 4, 5, 6];

impl Api {
    /// Envia o corpo binário cru para uma rota de imagem.
    async fn upload(
        &self,
        actor: Option<Actor>,
        path: &str,
        bytes: Vec<u8>,
    ) -> TestResult<(StatusCode, Value)> {
        let mut request = self
            .client
            .put(format!("{}{PREFIX}{path}", self.base))
            .header("content-type", "text/plain")
            .body(bytes);
        if let Some(actor) = actor {
            request = request.bearer_auth(self.token(actor));
        }
        let response = request.send().await?;
        let status = response.status();
        let text = response.text().await?;
        let value = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::String(text))
        };
        Ok((status, value))
    }

    async fn uploaded(&self, path: &str, bytes: &[u8]) -> TestResult<Value> {
        let (status, value) = self
            .upload(Some(Actor::Owner), path, bytes.to_vec())
            .await?;
        ensure(
            status == StatusCode::OK,
            format!("{path}: {status} {value}"),
        )?;
        Ok(value)
    }

    /// Referência de imagem como um envio deixaria, sem objeto no bucket.
    async fn seed_image(&self) -> TestResult<Uuid> {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO content_images \
             (id, tenant_id, storage_key, content_type, size_bytes, created_by_user_id) \
             VALUES ($1, $2, $3, 'image/png', 10, $4)",
        )
        .bind(id)
        .bind(self.fixture.tenant_id)
        .bind(format!(
            "tenants/{}/content/images/{id}",
            self.fixture.tenant_id
        ))
        .bind(self.fixture.user_id(Actor::Owner))
        .execute(&self.database)
        .await?;
        Ok(id)
    }

    async fn image_count(&self) -> TestResult<i64> {
        Ok(
            sqlx::query_scalar("SELECT count(*) FROM content_images WHERE tenant_id = $1")
                .bind(self.fixture.tenant_id)
                .fetch_one(&self.database)
                .await?,
        )
    }
}

fn assert_image(value: &Value, id: Uuid) -> TestResult<()> {
    let fields: Vec<&str> = value
        .as_object()
        .map(|object| object.keys().map(String::as_str).collect())
        .unwrap_or_default();
    ensure(
        value["id"] == id.to_string()
            && value["content_type"] == "image/png"
            && value["size_bytes"] == 10
            && value["uploaded_at"].is_i64()
            && fields.len() == 4,
        format!("image metadata without storage key: {value}"),
    )
}

#[tokio::test]
async fn content_image_routes_validate_authorize_and_version_metadata() {
    // Storage inacessível: só os casos que terminam antes dele ou leem metadados.
    with_configured_api(
        |config| config.object_storage.endpoint = "http://127.0.0.1:1".into(),
        content_images_without_storage_flow,
    )
    .await;
}

async fn content_images_without_storage_flow(api: Api) -> TestResult<()> {
    let banner_id = id_of(&api.post("/banners", banner(), StatusCode::CREATED).await?)?;
    let path = format!("/banners/{banner_id}");
    let image_path = format!("{path}/image");
    let logo_path = "/store-information/logo";

    let mut too_large = PNG.to_vec();
    too_large.resize(5 * 1024 * 1024 + 1, 0);
    for target in [image_path.as_str(), logo_path] {
        for (bytes, code) in [
            (Vec::new(), "validation_error"),
            (b"GIF89a".to_vec(), "unsupported_photo_type"),
            (too_large.clone(), "photo_too_large"),
        ] {
            let (status, value) = api.upload(Some(Actor::Owner), target, bytes).await?;
            ensure(
                status == StatusCode::UNPROCESSABLE_ENTITY && value["error"]["code"] == code,
                format!("{target}: {status} {value}, expected {code}"),
            )?;
        }
        for (actor, expected) in [
            (None, StatusCode::UNAUTHORIZED),
            (Some(Actor::Auditor), StatusCode::FORBIDDEN),
            (Some(Actor::CustomerManager), StatusCode::FORBIDDEN),
        ] {
            let (status, _) = api.upload(actor, target, PNG.to_vec()).await?;
            ensure(
                status == expected,
                format!("PUT {target} {actor:?}: {status}"),
            )?;
            let (status, _) = api.call(actor, Method::DELETE, target, None).await?;
            ensure(
                status == expected,
                format!("DELETE {target} {actor:?}: {status}"),
            )?;
        }
        for (actor, expected) in [
            (None, StatusCode::UNAUTHORIZED),
            (Some(Actor::CustomerManager), StatusCode::FORBIDDEN),
            (Some(Actor::Auditor), StatusCode::NOT_FOUND),
        ] {
            let (status, _) = api.call(actor, Method::GET, target, None).await?;
            ensure(
                status == expected,
                format!("GET {target} {actor:?}: {status}"),
            )?;
        }
    }

    api.refused(
        Method::DELETE,
        &image_path,
        None,
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await?;
    let (status, value) = api
        .upload(Some(Actor::Owner), logo_path, PNG.to_vec())
        .await?;
    ensure(
        status == StatusCode::CONFLICT
            && value["error"]["code"] == "store_information_draft_missing",
        format!("logo needs a draft: {status} {value}"),
    )?;
    let (status, value) = api
        .upload(Some(Actor::Owner), &image_path, PNG.to_vec())
        .await?;
    ensure(
        status == StatusCode::SERVICE_UNAVAILABLE
            && value["error"]["code"] == "service_unavailable",
        format!("storage failure: {status} {value}"),
    )?;
    ensure(api.image_count().await? == 0, "no reference after failures")?;
    let unchanged = api.get(&path).await?;
    ensure(
        unchanged["has_image"] == false && unchanged["draft"]["image"].is_null(),
        format!("banner unchanged: {unchanged}"),
    )?;

    let image = api.seed_image().await?;
    sqlx::query(
        "UPDATE content_banner_versions SET image_id = $2 \
         WHERE banner_id = $1 AND version_kind = 'draft'",
    )
    .bind(banner_id)
    .bind(image)
    .execute(&api.database)
    .await?;
    let (status, _) = api
        .upload(Some(Actor::Foreign), &image_path, PNG.to_vec())
        .await?;
    ensure(status == StatusCode::NOT_FOUND, "foreign upload")?;
    for method in [Method::GET, Method::DELETE] {
        api.expect(
            Actor::Foreign,
            method,
            &image_path,
            None,
            StatusCode::NOT_FOUND,
        )
        .await?;
    }
    // O PUT do banner não toca na imagem, mesmo que o corpo tente.
    let mut edited = banner();
    edited["image"] = Value::Null;
    let draft = api.put(&path, edited, StatusCode::OK).await?;
    assert_image(&draft["draft"]["image"], image)?;
    ensure(draft["has_image"] == true, "has_image")?;
    let published = api
        .post(&format!("{path}/publish"), json!({}), StatusCode::OK)
        .await?;
    assert_image(&published["published"]["image"], image)?;
    api.expect(
        Actor::Owner,
        Method::GET,
        &image_path,
        None,
        StatusCode::SERVICE_UNAVAILABLE,
    )
    .await?;
    api.delete(&image_path, StatusCode::NO_CONTENT).await?;
    let removed = api.get(&path).await?;
    ensure(removed["draft"]["image"].is_null(), "draft image removed")?;
    assert_image(&removed["published"]["image"], image)?;
    api.refused(
        Method::POST,
        &format!("{path}/publish"),
        Some(json!({})),
        StatusCode::CONFLICT,
        "banner_image_required",
    )
    .await?;
    api.delete(&image_path, StatusCode::NOT_FOUND).await?;
    api.post(&format!("{path}/unpublish"), json!({}), StatusCode::OK)
        .await?;
    ensure(
        api.image_count().await? == 0,
        "withdrawn image loses its record even if the object removal fails",
    )?;

    api.put("/store-information", information("Loja"), StatusCode::OK)
        .await?;
    let logo = api.seed_image().await?;
    sqlx::query(
        "UPDATE content_store_information_versions SET logo_image_id = $2 WHERE tenant_id = $1",
    )
    .bind(api.fixture.tenant_id)
    .bind(logo)
    .execute(&api.database)
    .await?;
    let published = api
        .post("/store-information/publish", json!({}), StatusCode::OK)
        .await?;
    assert_image(&published["published"]["logo"], logo)?;
    let saved = api
        .put("/store-information", information("Nova"), StatusCode::OK)
        .await?;
    assert_image(&saved["draft"]["logo"], logo)?;
    api.delete(logo_path, StatusCode::NO_CONTENT).await?;
    api.delete(logo_path, StatusCode::NOT_FOUND).await?;
    let view = api.get("/store-information").await?;
    ensure(view["draft"]["logo"].is_null(), "draft logo removed")?;
    assert_image(&view["published"]["logo"], logo)
}

/// ADR-029: imagens de conteúdo com PostgreSQL e SeaweedFS reais, em um bucket temporário.
#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and local SeaweedFS at TEST_S3_ENDPOINT"]
async fn content_images_are_stored_in_object_storage() {
    let storage = test_storage_client().await;
    let bucket = format!("fdc-content-images-{}", Uuid::new_v4());
    storage
        .create_bucket()
        .bucket(&bucket)
        .send()
        .await
        .unwrap_or_else(|error| panic!("temporary image bucket must be created: {error}"));
    // Numa tarefa própria para que o bucket seja removido mesmo se o fluxo falhar.
    let result = tokio::spawn({
        let storage = storage.clone();
        let bucket = bucket.clone();
        async move {
            let configured = bucket.clone();
            with_configured_api(
                move |config| config.object_storage.bucket = configured,
                move |api| content_images_storage_flow(api, storage, bucket),
            )
            .await;
        }
    })
    .await;
    let cleanup = remove_bucket(&storage, &bucket).await;
    cleanup.unwrap_or_else(|error| panic!("temporary image bucket must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("content image flow failed: {error}"));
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

async fn stored_keys(storage: &aws_sdk_s3::Client, bucket: &str) -> TestResult<Vec<String>> {
    let listed = storage.list_objects_v2().bucket(bucket).send().await?;
    let mut keys: Vec<String> = listed
        .contents()
        .iter()
        .filter_map(|object| object.key().map(str::to_owned))
        .collect();
    keys.sort();
    Ok(keys)
}

async fn remove_bucket(storage: &aws_sdk_s3::Client, bucket: &str) -> TestResult<()> {
    for key in stored_keys(storage, bucket).await? {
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

impl Api {
    async fn download(&self, path: &str) -> TestResult<(StatusCode, String, String, Vec<u8>)> {
        let response = self
            .client
            .get(format!("{}{path}", self.base))
            .bearer_auth(self.token(Actor::Owner))
            .send()
            .await?;
        let status = response.status();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_owned()
        };
        let (content_type, cache_control) = (header("content-type"), header("cache-control"));
        Ok((
            status,
            content_type,
            cache_control,
            response.bytes().await?.to_vec(),
        ))
    }
}

async fn content_images_storage_flow(
    api: Api,
    storage: aws_sdk_s3::Client,
    bucket: String,
) -> TestResult<()> {
    let tenant = api.fixture.tenant_id;
    let slug = api.fixture.slug();
    let key = |image: &Value| -> TestResult<String> {
        Ok(format!("tenants/{tenant}/content/images/{}", id_of(image)?))
    };
    let keys = |expected: Vec<String>| {
        let (storage, bucket) = (storage.clone(), bucket.clone());
        async move {
            let mut expected = expected;
            expected.sort();
            let stored = stored_keys(&storage, &bucket).await?;
            ensure(
                stored == expected,
                format!("stored objects {stored:?}, expected {expected:?}"),
            )
        }
    };
    let public_path = |store: &str, image: &Value| -> TestResult<String> {
        Ok(format!(
            "/api/v1/public/stores/{store}/images/{}",
            id_of(image)?
        ))
    };
    let served = |image: Value, bytes: &'static [u8], content_type: &'static str| {
        let path = public_path(&slug, &image);
        let api = &api;
        async move {
            let (status, kind, cache, body) = api.download(&path?).await?;
            ensure(
                status == StatusCode::OK
                    && kind == content_type
                    && cache == "public, max-age=31536000, immutable"
                    && body == bytes,
                format!("public image: {status} {kind} {cache}"),
            )
        }
    };
    let hidden = |store: String, image: Value| {
        let path = public_path(&store, &image);
        let api = &api;
        async move {
            let path = path?;
            let (status, _, cache, _) = api.download(&path).await?;
            ensure(
                status == StatusCode::NOT_FOUND && cache == "no-store",
                format!("{path} must be hidden: {status} {cache}"),
            )
        }
    };
    api.put(
        "/settings",
        json!({"is_open": true, "timezone": "America/Sao_Paulo"}),
        StatusCode::OK,
    )
    .await?;

    let banner_id = id_of(&api.post("/banners", banner(), StatusCode::CREATED).await?)?;
    let path = format!("/banners/{banner_id}");
    let image_path = format!("{path}/image");
    let first = api.uploaded(&image_path, PNG).await?;
    keys(vec![key(&first)?]).await?;
    let (status, kind, cache, body) = api.download(&format!("{PREFIX}{image_path}")).await?;
    ensure(
        status == StatusCode::OK
            && kind == "image/png"
            && cache == "private, no-cache"
            && body == PNG,
        format!("admin image: {status} {kind} {cache}"),
    )?;
    hidden(slug.clone(), first.clone()).await?;

    let second = api.uploaded(&image_path, JPEG).await?;
    keys(vec![key(&second)?]).await?;
    api.post(&format!("{path}/publish"), json!({}), StatusCode::OK)
        .await?;
    served(second.clone(), JPEG, "image/jpeg").await?;
    hidden(
        format!("storefront-{}", api.fixture.foreign_tenant_id),
        second.clone(),
    )
    .await?;

    let third = api.uploaded(&image_path, PNG).await?;
    keys(vec![key(&second)?, key(&third)?]).await?;
    served(second.clone(), JPEG, "image/jpeg").await?;
    hidden(slug.clone(), third.clone()).await?;
    api.delete(&image_path, StatusCode::NO_CONTENT).await?;
    keys(vec![key(&second)?]).await?;

    let fourth = api.uploaded(&image_path, PNG).await?;
    api.post(&format!("{path}/publish"), json!({}), StatusCode::OK)
        .await?;
    keys(vec![key(&fourth)?]).await?;
    api.post(
        &format!("{path}/schedule"),
        json!({"starts_at": now() + 3600}),
        StatusCode::OK,
    )
    .await?;
    hidden(slug.clone(), fourth.clone()).await?;
    api.post(&format!("{path}/publish"), json!({}), StatusCode::OK)
        .await?;
    served(fourth.clone(), PNG, "image/png").await?;
    api.post(&format!("{path}/unpublish"), json!({}), StatusCode::OK)
        .await?;
    hidden(slug.clone(), fourth.clone()).await?;
    keys(vec![key(&fourth)?]).await?;

    // Envios concorrentes terminam com uma única imagem referenciada e um único objeto.
    let (left, right) = tokio::join!(
        api.uploaded(&image_path, PNG),
        api.uploaded(&image_path, JPEG)
    );
    let (left, right) = (left?, right?);
    let current = api.get(&path).await?["draft"]["image"].clone();
    ensure(
        current["id"] == left["id"] || current["id"] == right["id"],
        "one of the uploads wins",
    )?;
    ensure(api.image_count().await? == 1, "one referenced image")?;
    keys(vec![key(&current)?]).await?;
    api.delete(&path, StatusCode::NO_CONTENT).await?;
    keys(Vec::new()).await?;
    ensure(
        api.image_count().await? == 0,
        "banner removal drops the image",
    )?;

    api.put("/store-information", information("Loja"), StatusCode::OK)
        .await?;
    let logo = api.uploaded("/store-information/logo", PNG).await?;
    hidden(slug.clone(), logo.clone()).await?;
    api.post("/store-information/publish", json!({}), StatusCode::OK)
        .await?;
    served(logo.clone(), PNG, "image/png").await?;
    let replacement = api.uploaded("/store-information/logo", JPEG).await?;
    keys(vec![key(&logo)?, key(&replacement)?]).await?;
    let (status, kind, _, body) = api
        .download(&format!("{PREFIX}/store-information/logo"))
        .await?;
    ensure(
        status == StatusCode::OK && kind == "image/jpeg" && body == JPEG,
        "admin reads the draft logo",
    )?;
    api.delete("/store-information/logo", StatusCode::NO_CONTENT)
        .await?;
    keys(vec![key(&logo)?]).await?;
    api.post("/store-information/publish", json!({}), StatusCode::OK)
        .await?;
    hidden(slug.clone(), logo).await?;
    keys(Vec::new()).await
}

// --- Parte 2, Ciclo 3: publicação de produto na vitrine (ADR-030) ---

impl Api {
    /// Linha do cadastro no Catalog, para provar que publicar não a altera.
    async fn catalog_row(&self, product: Uuid) -> TestResult<String> {
        Ok(
            sqlx::query_scalar("SELECT row_to_json(p)::text FROM catalog_products p WHERE id = $1")
                .bind(product)
                .fetch_one(&self.database)
                .await?,
        )
    }

    async fn set_product_status(&self, product: Uuid, status: &str) -> TestResult<()> {
        sqlx::query("UPDATE catalog_products SET status = $2 WHERE id = $1")
            .bind(product)
            .bind(status)
            .execute(&self.database)
            .await?;
        Ok(())
    }

    async fn published_rows(&self, product: Uuid) -> TestResult<i64> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM storefront_product_publications WHERE product_id = $1",
        )
        .bind(product)
        .fetch_one(&self.database)
        .await?)
    }
}

#[tokio::test]
async fn product_publication_is_audited_and_leaves_the_catalog_alone() {
    with_api(product_publication_flow).await;
}

async fn product_publication_flow(api: Api) -> TestResult<()> {
    let [product, second, third] = api.fixture.products;
    let item = format!("/products/{product}");
    let publish = format!("{item}/publish");
    let unpublish = format!("{item}/unpublish");
    let unpublished = json!({
        "product_id": product,
        "published": false,
        "published_at": null,
        "catalog_status": "active",
        "visible": false
    });
    let state = api.get(&item).await?;
    ensure(state == unpublished, format!("initial state: {state}"))?;
    let empty = api.get("/products").await?;
    ensure(
        empty == json!({"items": [], "total": 0}),
        format!("nothing published yet: {empty}"),
    )?;

    let before = api.catalog_row(product).await?;
    let start = now();
    let published = api.post(&publish, json!({}), StatusCode::OK).await?;
    ensure(
        published["product_id"] == product.to_string()
            && published["published"] == true
            && published["visible"] == true
            && published["catalog_status"] == "active"
            && published["published_at"]
                .as_i64()
                .is_some_and(|at| (start - 5..=now() + 5).contains(&at)),
        format!("published state: {published}"),
    )?;
    let repeated = api.post(&publish, json!({}), StatusCode::OK).await?;
    ensure(repeated == published, format!("no-op: {repeated}"))?;
    ensure(
        api.catalog_row(product).await? == before,
        "publishing must not change the catalog",
    )?;

    api.post(
        &format!("/products/{second}/publish"),
        json!({}),
        StatusCode::OK,
    )
    .await?;
    sqlx::query(
        "UPDATE storefront_product_publications SET published_at = published_at - interval '1 hour' \
         WHERE product_id = $1",
    )
    .bind(product)
    .execute(&api.database)
    .await?;
    let list = api.get("/products").await?;
    let first = &list["items"][0];
    ensure(
        list["total"] == 2
            && first["product_id"] == second.to_string()
            && first["name"] == "Produto"
            && first["slug"] == format!("produto-{second}")
            && first["catalog_status"] == "active"
            && first["visible"] == true
            && first["published_at"].as_i64().is_some()
            && list["items"][1]["product_id"] == product.to_string(),
        format!("newest publication first: {list}"),
    )?;
    let page = api.get("/products?limit=1&offset=1").await?;
    ensure(
        page["total"] == 2
            && page["items"]
                .as_array()
                .is_some_and(|items| items.len() == 1)
            && page["items"][0]["product_id"] == product.to_string(),
        format!("second page: {page}"),
    )?;
    for query in ["limit=0", "limit=101", "offset=10001", "limit=x"] {
        api.refused(
            Method::GET,
            &format!("/products?{query}"),
            None,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
        )
        .await?;
    }
    api.refused(
        Method::GET,
        "/products/abc",
        None,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
    )
    .await?;

    // Arquivado some da vitrine e a publicação é preservada para quando voltar.
    api.set_product_status(product, "archived").await?;
    let archived = api.get(&item).await?;
    ensure(
        archived["published"] == true
            && archived["visible"] == false
            && archived["catalog_status"] == "archived",
        format!("archived: {archived}"),
    )?;
    api.refused(
        Method::POST,
        &publish,
        None,
        StatusCode::CONFLICT,
        "product_not_publishable",
    )
    .await?;
    api.set_product_status(product, "active").await?;
    ensure(api.get(&item).await?["visible"] == true, "visible again")?;

    let withdrawn = api.post(&unpublish, json!({}), StatusCode::OK).await?;
    ensure(withdrawn == unpublished, format!("withdrawn: {withdrawn}"))?;
    api.refused(
        Method::POST,
        &unpublish,
        None,
        StatusCode::CONFLICT,
        "invalid_transition",
    )
    .await?;
    let actions = api.audit_actions("product", product).await?;
    ensure(
        actions
            == [
                "storefront.product.published",
                "storefront.product.unpublished",
            ],
        format!("one event per effective change: {actions:?}"),
    )?;

    api.set_product_status(third, "draft").await?;
    api.refused(
        Method::POST,
        &format!("/products/{third}/publish"),
        None,
        StatusCode::CONFLICT,
        "product_not_publishable",
    )
    .await?;
    ensure(api.published_rows(third).await? == 0, "draft stays out")?;
    for product in [api.fixture.foreign_product, Uuid::new_v4()] {
        for (method, path) in [
            (Method::GET, format!("/products/{product}")),
            (Method::POST, format!("/products/{product}/publish")),
            (Method::POST, format!("/products/{product}/unpublish")),
        ] {
            api.refused(method, &path, None, StatusCode::NOT_FOUND, "not_found")
                .await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn product_publication_routes_enforce_authentication_permission_and_tenant_scope() {
    with_api(product_publication_authorization_flow).await;
}

async fn product_publication_authorization_flow(api: Api) -> TestResult<()> {
    let product = api.fixture.products[0];
    let item = format!("/products/{product}");
    let id = Some(product);
    let routes = [
        route(Method::GET, "/products", None, None),
        route(Method::GET, &item, None, id),
        route(Method::POST, format!("{item}/publish"), None, id),
        route(Method::POST, format!("{item}/unpublish"), None, id),
    ];
    check_matrix(
        &api,
        &routes,
        &[Actor::Administrator, Actor::CatalogManager],
    )
    .await?;
    ensure(
        api.published_rows(product).await? == 0,
        "refused calls publish nothing",
    )?;
    api.expect(
        Actor::CatalogManager,
        Method::POST,
        &format!("{item}/publish"),
        None,
        StatusCode::OK,
    )
    .await
    .map(drop)
}

#[tokio::test]
async fn product_publication_is_serialized_under_concurrency() {
    with_api(product_publication_concurrency_flow).await;
}

async fn product_publication_concurrency_flow(api: Api) -> TestResult<()> {
    for product in api.fixture.products {
        // O arquivamento pela API exige um produto `active` válido (com variante e preço).
        sqlx::query(
            "INSERT INTO catalog_variants \
             (id, tenant_id, product_id, sku, option_signature, name, price) \
             VALUES ($1, $2, $3, $4, 'unica', 'Única', 10.00)",
        )
        .bind(Uuid::new_v4())
        .bind(api.fixture.tenant_id)
        .bind(product)
        .bind(format!("SKU-{product}"))
        .execute(&api.database)
        .await?;
        let publish = format!("/products/{product}/publish");
        let (first, second) = tokio::join!(
            api.call(Some(Actor::Owner), Method::POST, &publish, None),
            api.call(Some(Actor::Owner), Method::POST, &publish, None),
        );
        let (first, second) = (first?, second?);
        ensure(
            first.0 == StatusCode::OK && second.0 == StatusCode::OK,
            format!("both publications succeed: {first:?} {second:?}"),
        )?;
        ensure(api.published_rows(product).await? == 1, "a single row")?;
        let actions = api.audit_actions("product", product).await?;
        ensure(
            actions == ["storefront.product.published"],
            format!("a single event: {actions:?}"),
        )?;
        let unpublish = format!("/products/{product}/unpublish");
        api.post(&unpublish, json!({}), StatusCode::OK).await?;

        // Publicar junto com o arquivamento termina em um de dois estados coerentes.
        let archive = api
            .client
            .post(format!(
                "{}/api/v1/admin/catalog/products/{product}/archive",
                api.base
            ))
            .bearer_auth(api.token(Actor::Owner))
            .send();
        let (published, archived) = tokio::join!(
            api.call(Some(Actor::Owner), Method::POST, &publish, None),
            archive,
        );
        let (status, body) = published?;
        let archived = archived?;
        ensure(
            archived.status().is_success(),
            format!("archive succeeds: {}", archived.status()),
        )?;
        let state = api.get(&format!("/products/{product}")).await?;
        let rows = api.published_rows(product).await?;
        let refused = status == StatusCode::CONFLICT
            && body["error"]["code"] == "product_not_publishable"
            && rows == 0;
        let accepted = status == StatusCode::OK && rows == 1;
        ensure(
            (refused || accepted)
                && state["catalog_status"] == "archived"
                && state["visible"] == false,
            format!("publish vs archive: {status} {body} {state}"),
        )?;
    }
    Ok(())
}

#[tokio::test]
async fn publishing_while_unpublishing_never_reports_an_unpublished_success() {
    with_api(publish_against_unpublish_flow).await;
}

/// Republicações de um produto publicado disputando com retiradas: todo `200` de publicação
/// precisa descrever um produto publicado, qualquer que seja a ordem.
async fn publish_against_unpublish_flow(api: Api) -> TestResult<()> {
    let product = api.fixture.products[0];
    let publish = format!("/products/{product}/publish");
    let unpublish = format!("/products/{product}/unpublish");
    for round in 0..30 {
        if api.published_rows(product).await? == 0 {
            api.post(&publish, json!({}), StatusCode::OK).await?;
        }
        let (publish, unpublish) = (publish.as_str(), unpublish.as_str());
        let call = |path| api.call(Some(Actor::Owner), Method::POST, path, None);
        let (p1, u1, p2, u2, p3, u3, p4, u4) = tokio::join!(
            call(publish),
            call(unpublish),
            call(publish),
            call(unpublish),
            call(publish),
            call(unpublish),
            call(publish),
            call(unpublish),
        );
        let (published, unpublished) = ([p1, p2, p3, p4], [u1, u2, u3, u4]);
        for result in unpublished {
            let (status, body) = result?;
            ensure(
                status == StatusCode::OK || status == StatusCode::CONFLICT,
                format!("round {round}: unpublish {status} {body}"),
            )?;
        }
        for result in published {
            let (status, body) = result?;
            ensure(
                status == StatusCode::OK
                    && body["published"] == true
                    && body["published_at"].is_i64(),
                format!("round {round}: a successful publish must be published: {status} {body}"),
            )?;
        }
    }
    Ok(())
}
