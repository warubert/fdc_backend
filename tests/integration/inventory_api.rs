use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::{AppConfig, Secret},
    identity::{TenantId, UserId},
    inventory::{
        application::{MaterialStockRepository, MaterialStockRepositoryError},
        infrastructure::PgInventoryRepository,
        material_stock::{
            MaterialStockMovement, MaterialStockMovementReason, MaterialStockMovementType,
        },
    },
    materials::{Material, MaterialCategory, MaterialCategoryId, MaterialId, UnitOfMeasure},
};
use reqwest::{Client, StatusCode};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{env, error::Error};
use tokio::task::JoinSet;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

struct Fixture {
    tenant_id: Uuid,
    foreign_tenant_id: Uuid,
    user_id: Uuid,
    auditor_id: Uuid,
    email: String,
    auditor_email: String,
    variant_id: Uuid,
    foreign_variant_id: Uuid,
    foreign_category_id: Uuid,
    foreign_material_id: Uuid,
}

impl Fixture {
    fn new() -> Self {
        let suffix = Uuid::new_v4();
        Self {
            tenant_id: Uuid::new_v4(),
            foreign_tenant_id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            auditor_id: Uuid::new_v4(),
            email: format!("inventory-{suffix}@example.test"),
            auditor_email: format!("inventory-auditor-{suffix}@example.test"),
            variant_id: Uuid::new_v4(),
            foreign_variant_id: Uuid::new_v4(),
            foreign_category_id: Uuid::new_v4(),
            foreign_material_id: Uuid::new_v4(),
        }
    }
}

#[derive(Clone, Copy)]
struct MovementInput<'a> {
    idempotency_key: Uuid,
    movement_type: &'a str,
    quantity: i64,
    reason: &'a str,
    note: Option<&'a str>,
}

#[derive(Clone, Copy)]
struct MaterialMovementInput<'a> {
    idempotency_key: Uuid,
    movement_type: &'a str,
    quantity: &'a str,
    unit_code: &'a str,
    reason: &'a str,
}

#[tokio::test]
async fn inventory_api_is_tenant_scoped_auditable_and_concurrency_safe() {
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
                panic!("inventory fixture setup failed: {error}; cleanup failed: {cleanup_error}")
            });
        panic!("inventory fixture must be inserted: {error}");
    }

    let result = run_inventory_server(&database, &fixture).await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("inventory fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("inventory HTTP flow failed: {error}"));
}

#[tokio::test]
async fn valued_movements_use_average_cost_and_keep_the_response_contract() {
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
                panic!("inventory fixture setup failed: {error}; cleanup failed: {cleanup_error}")
            });
        panic!("inventory fixture must be inserted: {error}");
    }

    let result = run_valued_movements_server(&database, &fixture).await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("inventory fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("valued movement flow failed: {error}"));
}

async fn run_valued_movements_server(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    let app = build_app(inventory_app_config()?).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let application_url = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    });
    let result = run_valued_movements_flow(&application_url, database, fixture).await;
    server.abort();
    let _ = server.await;
    result
}

const MOVEMENT_RESPONSE_FIELDS: [&str; 10] = [
    "actor_user_id",
    "balance_after",
    "id",
    "location_id",
    "movement_type",
    "note",
    "occurred_at",
    "quantity_delta",
    "reason",
    "variant_id",
];

const MATERIAL_MOVEMENT_RESPONSE_FIELDS: [&str; 13] = [
    "actor_user_id",
    "balance_after",
    "base_unit",
    "id",
    "input_quantity",
    "input_unit",
    "location_id",
    "material_id",
    "movement_type",
    "note",
    "occurred_at",
    "quantity_delta",
    "reason",
];

fn field_names(value: &Value) -> Vec<String> {
    let mut names = value
        .as_object()
        .map(|object| object.keys().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    names.sort();
    names
}

async fn post_valued(
    client: &Client,
    url: &str,
    token: &str,
    idempotency_key: Uuid,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let response = client
        .post(url)
        .bearer_auth(token)
        .header("Idempotency-Key", idempotency_key.to_string())
        .json(&body)
        .send()
        .await?;
    let status = response.status();
    let body = response.json::<Value>().await.unwrap_or(Value::Null);
    Ok((status, body))
}

type StoredValuation = (Decimal, Option<Decimal>, Option<Decimal>);

async fn stored_valuation(
    database: &PgPool,
    table: &str,
    column: &str,
    tenant_id: Uuid,
    item_id: Uuid,
) -> TestResult<StoredValuation> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT quantity::numeric, stock_value, average_unit_cost FROM {table} \
         WHERE tenant_id = $1 AND {column} = $2"
    )))
    .bind(tenant_id)
    .bind(item_id)
    .fetch_one(database)
    .await?)
}

async fn value_delta_of(
    database: &PgPool,
    table: &str,
    movement_id: &str,
) -> TestResult<Option<Decimal>> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT value_delta FROM {table} WHERE id = $1"
    )))
    .bind(Uuid::parse_str(movement_id)?)
    .fetch_one(database)
    .await?)
}

async fn value_delta_sum(
    database: &PgPool,
    table: &str,
    column: &str,
    tenant_id: Uuid,
    item_id: Uuid,
) -> TestResult<Decimal> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COALESCE(SUM(value_delta), 0) FROM {table} WHERE tenant_id = $1 AND {column} = $2"
    )))
    .bind(tenant_id)
    .bind(item_id)
    .fetch_one(database)
    .await?)
}

fn dec(value: &str) -> Decimal {
    value
        .parse()
        .unwrap_or_else(|error| panic!("valid decimal {value}: {error}"))
}

/// US2 (ADR-018): saídas e ajustes usam o custo médio; `unit_cost` é opcional e só vale para
/// entradas; as respostas de movimento não ganham campos de custo (SC-006).
async fn run_valued_movements_flow(
    application_url: &str,
    database: &PgPool,
    fixture: &Fixture,
) -> TestResult<()> {
    let client = Client::new();
    let mut tokens = Vec::new();
    for email in [&fixture.email, &fixture.auditor_email] {
        let login = client
            .post(format!("{application_url}/api/v1/auth/login"))
            .json(&json!({"email": email, "password": "inventory-test-password-123"}))
            .send()
            .await?;
        assert_eq!(login.status(), StatusCode::OK);
        let token = login.json::<Value>().await?["access_token"]
            .as_str()
            .ok_or("login response did not contain an access token")?
            .to_owned();
        let selection = client
            .put(format!("{application_url}/api/v1/identity/tenant"))
            .bearer_auth(&token)
            .json(&json!({"tenant_id": fixture.tenant_id}))
            .send()
            .await?;
        assert_eq!(selection.status(), StatusCode::OK);
        tokens.push(token);
    }
    let (token, auditor_token) = (&tokens[0], &tokens[1]);
    let variant_url = format!(
        "{application_url}/api/v1/admin/inventory/variants/{}/movements",
        fixture.variant_id
    );
    let variant_state = || {
        stored_valuation(
            database,
            "inventory_stock_balances",
            "variant_id",
            fixture.tenant_id,
            fixture.variant_id,
        )
    };

    // Entrada manual de acabado com custo (US2 cenário 4) e resposta sem campos de custo.
    let first_key = Uuid::new_v4();
    let first_body = json!({"movement_type": "inbound", "quantity": 10, "reason": "opening_stock", "unit_cost": "20.00"});
    let (status, first) =
        post_valued(&client, &variant_url, token, first_key, first_body.clone()).await?;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(field_names(&first), MOVEMENT_RESPONSE_FIELDS);
    let (status, _) = post_valued(
        &client,
        &variant_url,
        token,
        Uuid::new_v4(),
        json!({"movement_type": "inbound", "quantity": 30, "reason": "return", "unit_cost": "24.00"}),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(
        variant_state().await?,
        (dec("40"), Some(dec("920.00")), Some(dec("23")))
    );

    // Guarda (Ciclo 22, T004): os motivos de produção de variante só nascem pela porta do
    // Inventory usada por Production; a rota manual os recusa.
    for (movement_type, reason) in [
        ("inbound", "production_output"),
        ("outbound", "production_output_reversal"),
    ] {
        let (status, _) = post_valued(
            &client,
            &variant_url,
            token,
            Uuid::new_v4(),
            json!({"movement_type": movement_type, "quantity": 1, "reason": reason}),
        )
        .await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{reason}");
    }
    assert_eq!(
        variant_state().await?,
        (dec("40"), Some(dec("920.00")), Some(dec("23")))
    );

    // Repetição: mesmo custo → resultado original; custo diferente ou ausente → conflito.
    let (status, replayed) =
        post_valued(&client, &variant_url, token, first_key, first_body).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replayed["id"], first["id"]);
    for body in [
        json!({"movement_type": "inbound", "quantity": 10, "reason": "opening_stock", "unit_cost": "21.00"}),
        json!({"movement_type": "inbound", "quantity": 10, "reason": "opening_stock"}),
    ] {
        let (status, _) = post_valued(&client, &variant_url, token, first_key, body).await?;
        assert_eq!(status, StatusCode::CONFLICT);
    }

    // US2 cenário 1: saída de 5 retira R$ 115,00 sem mudar o custo médio.
    let (status, outbound) = post_valued(
        &client,
        &variant_url,
        token,
        Uuid::new_v4(),
        json!({"movement_type": "outbound", "quantity": 5, "reason": "internal_use"}),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(field_names(&outbound), MOVEMENT_RESPONSE_FIELDS);
    let outbound_id = outbound["id"].as_str().ok_or("movement id missing")?;
    assert_eq!(
        value_delta_of(database, "inventory_stock_movements", outbound_id).await?,
        Some(dec("-115.00"))
    );
    assert_eq!(
        variant_state().await?,
        (dec("35"), Some(dec("805.00")), Some(dec("23")))
    );

    // US2 cenário 2: ajuste positivo sem custo entra pelo custo médio.
    let (status, _) = post_valued(
        &client,
        &variant_url,
        token,
        Uuid::new_v4(),
        json!({"movement_type": "adjustment", "quantity": 2, "reason": "inventory_count"}),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(
        variant_state().await?,
        (dec("37"), Some(dec("851.00")), Some(dec("23")))
    );

    // Custo informado em saída ou ajuste negativo: 422, sem alterar o item.
    for body in [
        json!({"movement_type": "outbound", "quantity": 1, "reason": "loss", "unit_cost": "1.00"}),
        json!({"movement_type": "adjustment", "quantity": -1, "reason": "inventory_count", "unit_cost": "1.00"}),
        json!({"movement_type": "inbound", "quantity": 1, "reason": "return", "unit_cost": "-1.00"}),
        json!({"movement_type": "inbound", "quantity": 1, "reason": "return", "unit_cost": "1.0000001"}),
        json!({"movement_type": "inbound", "quantity": 1, "reason": "return", "unit_cost": 1}),
    ] {
        let (status, _) = post_valued(&client, &variant_url, token, Uuid::new_v4(), body).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    // Sem `inventory.stock.adjust` (auditor), o custo não autoriza o movimento.
    let (status, _) = post_valued(
        &client,
        &variant_url,
        auditor_token,
        Uuid::new_v4(),
        json!({"movement_type": "inbound", "quantity": 1, "reason": "return", "unit_cost": "1.00"}),
    )
    .await?;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        variant_state().await?,
        (dec("37"), Some(dec("851.00")), Some(dec("23")))
    );

    // Saída que zera leva exatamente o valor restante.
    let (status, emptying) = post_valued(
        &client,
        &variant_url,
        token,
        Uuid::new_v4(),
        json!({"movement_type": "outbound", "quantity": 37, "reason": "loss"}),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    let emptying_id = emptying["id"].as_str().ok_or("movement id missing")?;
    assert_eq!(
        value_delta_of(database, "inventory_stock_movements", emptying_id).await?,
        Some(dec("-851.00"))
    );
    assert_eq!(
        variant_state().await?,
        (dec("0"), Some(dec("0.00")), Some(dec("23")))
    );

    // US2 cenário 3: depois do saldo zero, a nova entrada com custo define o custo médio.
    let (status, _) = post_valued(
        &client,
        &variant_url,
        token,
        Uuid::new_v4(),
        json!({"movement_type": "inbound", "quantity": 4, "reason": "return", "unit_cost": "30.00"}),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(
        variant_state().await?,
        (dec("4"), Some(dec("120.00")), Some(dec("30")))
    );
    // US2 cenário 5: o valor em estoque é a soma dos valores dos movimentos.
    assert_eq!(
        value_delta_sum(
            database,
            "inventory_stock_movements",
            "variant_id",
            fixture.tenant_id,
            fixture.variant_id
        )
        .await?,
        dec("120.00")
    );

    // As listagens de movimento e o saldo também continuam sem campos de custo.
    let movements = client
        .get(format!("{variant_url}?limit=100"))
        .bearer_auth(token)
        .send()
        .await?
        .json::<Value>()
        .await?;
    for movement in movements
        .as_array()
        .ok_or("movement list must be an array")?
    {
        assert_eq!(field_names(movement), MOVEMENT_RESPONSE_FIELDS);
    }
    let stock = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/variants/{}/stock",
            fixture.variant_id
        ))
        .bearer_auth(token)
        .send()
        .await?
        .json::<Value>()
        .await?;
    assert_eq!(
        field_names(&stock),
        [
            "location_id",
            "location_name",
            "quantity",
            "unit",
            "variant_id"
        ]
    );

    // Material: custo informado na unidade da requisição (cm) e saída pelo custo médio.
    let category = client
        .post(format!(
            "{application_url}/api/v1/admin/materials/categories"
        ))
        .bearer_auth(token)
        .json(&json!({"name": "Valued fabrics"}))
        .send()
        .await?;
    assert_eq!(category.status(), StatusCode::CREATED);
    let category_id = category.json::<Value>().await?["id"]
        .as_str()
        .ok_or("category id missing")?
        .to_owned();
    let material = client
        .post(format!("{application_url}/api/v1/admin/materials"))
        .bearer_auth(token)
        .json(&json!({"name": "Valued linen", "category_id": category_id, "base_unit": "m"}))
        .send()
        .await?;
    assert_eq!(material.status(), StatusCode::CREATED);
    let material_id = Uuid::parse_str(
        material.json::<Value>().await?["material"]["id"]
            .as_str()
            .ok_or("material id missing")?,
    )?;
    let conversion = client
        .post(format!(
            "{application_url}/api/v1/admin/materials/{material_id}/conversions"
        ))
        .bearer_auth(token)
        .json(&json!({"unit_code": "cm"}))
        .send()
        .await?;
    assert_eq!(conversion.status(), StatusCode::CREATED);
    let material_url =
        format!("{application_url}/api/v1/admin/inventory/materials/{material_id}/movements");
    let material_state = || {
        stored_valuation(
            database,
            "inventory_material_stock_balances",
            "material_id",
            fixture.tenant_id,
            material_id,
        )
    };
    // 1000 cm a R$ 0,20/cm = R$ 200,00 por 10 m → R$ 20,00/m.
    let (status, inbound) = post_valued(
        &client,
        &material_url,
        token,
        Uuid::new_v4(),
        json!({"movement_type": "inbound", "quantity": "1000", "unit_code": "cm", "reason": "opening_stock", "unit_cost": "0.20"}),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(field_names(&inbound), MATERIAL_MOVEMENT_RESPONSE_FIELDS);
    assert_eq!(
        material_state().await?,
        (dec("10"), Some(dec("200.00")), Some(dec("20")))
    );
    let (status, _) = post_valued(
        &client,
        &material_url,
        token,
        Uuid::new_v4(),
        json!({"movement_type": "inbound", "quantity": "30", "unit_code": "m", "reason": "return", "unit_cost": "24.00"}),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(
        material_state().await?,
        (dec("40"), Some(dec("920.00")), Some(dec("23")))
    );
    let (status, material_outbound) = post_valued(
        &client,
        &material_url,
        token,
        Uuid::new_v4(),
        json!({"movement_type": "outbound", "quantity": "5", "unit_code": "m", "reason": "internal_use"}),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    let material_outbound_id = material_outbound["id"]
        .as_str()
        .ok_or("movement id missing")?;
    assert_eq!(
        value_delta_of(
            database,
            "inventory_material_stock_movements",
            material_outbound_id
        )
        .await?,
        Some(dec("-115.00"))
    );
    assert_eq!(
        material_state().await?,
        (dec("35"), Some(dec("805.00")), Some(dec("23")))
    );
    let (status, _) = post_valued(
        &client,
        &material_url,
        token,
        Uuid::new_v4(),
        json!({"movement_type": "outbound", "quantity": "1", "unit_code": "m", "reason": "loss", "unit_cost": "1.00"}),
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = post_valued(
        &client,
        &material_url,
        token,
        Uuid::new_v4(),
        json!({"movement_type": "outbound", "quantity": "3500", "unit_code": "cm", "reason": "loss"}),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(
        material_state().await?,
        (dec("0"), Some(dec("0.00")), Some(dec("23")))
    );
    assert_eq!(
        value_delta_sum(
            database,
            "inventory_material_stock_movements",
            "material_id",
            fixture.tenant_id,
            material_id
        )
        .await?,
        Decimal::ZERO
    );
    Ok(())
}

/// Instância da API cujas sessões no PostgreSQL não esperam o flush durável do WAL no commit.
///
/// As rajadas concorrentes disputam uma única linha de saldo, e cada movimento a mantém bloqueada
/// até o commit. Com o fsync lento de armazenamento local (dezenas a centenas de ms por commit em
/// volume Docker), as 20 requisições serializadas excediam o `acquire_timeout` de 2 s do pool e as
/// últimas recebiam 503 (`PoolTimedOut`). Em produção o commit continua durável: movimentos de
/// estoque são registros auditáveis. `synchronous_commit` só altera a espera pelo flush; bloqueios,
/// isolamento e constraints são os mesmos, então a concorrência verificada aqui é real.
fn inventory_app_config() -> TestResult<AppConfig> {
    let mut config = AppConfig::from_env()?;
    let url = config.database_url.expose();
    let separator = if url.contains('?') { '&' } else { '?' };
    config.database_url = Secret::from(format!("{url}{separator}options[synchronous_commit]=off"));
    Ok(config)
}

async fn run_inventory_server(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    let app = build_app(inventory_app_config()?).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let application_url = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    });
    let result = run_http_flow(&application_url, database, fixture).await;
    server.abort();
    let _ = server.await;
    result
}

async fn insert_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query(
        "INSERT INTO tenants (id, name, slug) VALUES ($1, 'Inventory A', $2), ($3, 'Inventory B', $4)",
    )
    .bind(fixture.tenant_id)
    .bind(format!("inventory-a-{}", fixture.tenant_id))
    .bind(fixture.foreign_tenant_id)
    .bind(format!("inventory-b-{}", fixture.foreign_tenant_id))
    .execute(database)
    .await?;
    let password_hash = Argon2::default()
        .hash_password(b"inventory-test-password-123")?
        .to_string();
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
        .bind(fixture.user_id)
        .bind(&fixture.email)
        .bind(&password_hash)
        .execute(database)
        .await?;
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
        .bind(fixture.auditor_id)
        .bind(&fixture.auditor_email)
        .bind(password_hash)
        .execute(database)
        .await?;
    sqlx::query(
        "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
         VALUES ($1, $2, TRUE, 'owner'), ($3, $2, FALSE, 'auditor')",
    )
    .bind(fixture.user_id)
    .bind(fixture.tenant_id)
    .bind(fixture.auditor_id)
    .execute(database)
    .await?;
    for (tenant_id, variant_id, slug) in [
        (fixture.tenant_id, fixture.variant_id, "inventory-product-a"),
        (
            fixture.foreign_tenant_id,
            fixture.foreign_variant_id,
            "inventory-product-b",
        ),
    ] {
        let product_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO catalog_products (id, tenant_id, name, slug, status) \
             VALUES ($1, $2, 'Inventory product', $3, 'active')",
        )
        .bind(product_id)
        .bind(tenant_id)
        .bind(format!("{slug}-{}", tenant_id))
        .execute(database)
        .await?;
        sqlx::query(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) \
             VALUES ($1, $2, $3, $4, '')",
        )
        .bind(variant_id)
        .bind(tenant_id)
        .bind(product_id)
        .bind(format!("SKU-{tenant_id}"))
        .execute(database)
        .await?;
    }
    sqlx::query(
        "INSERT INTO materials_categories (id, tenant_id, name) VALUES ($1, $2, 'Insumos')",
    )
    .bind(fixture.foreign_category_id)
    .bind(fixture.foreign_tenant_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO materials \
         (id, tenant_id, category_id, name, base_unit_code, unit_dimension) \
         VALUES ($1, $2, $3, 'Linha', 'unit', 'count')",
    )
    .bind(fixture.foreign_material_id)
    .bind(fixture.foreign_tenant_id)
    .bind(fixture.foreign_category_id)
    .execute(database)
    .await?;
    Ok(())
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query("DELETE FROM auth_sessions WHERE user_id = $1")
        .bind(fixture.user_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM auth_sessions WHERE user_id = $1")
        .bind(fixture.auditor_id)
        .execute(database)
        .await?;
    for query in [
        "DELETE FROM inventory_material_stock_movements WHERE tenant_id IN ($1, $2)",
        "DELETE FROM inventory_material_stock_balances WHERE tenant_id IN ($1, $2)",
        "DELETE FROM materials_unit_conversions WHERE tenant_id IN ($1, $2)",
        "DELETE FROM materials WHERE tenant_id IN ($1, $2)",
        "DELETE FROM materials_categories WHERE tenant_id IN ($1, $2)",
    ] {
        sqlx::query(query)
            .bind(fixture.tenant_id)
            .bind(fixture.foreign_tenant_id)
            .execute(database)
            .await?;
    }
    sqlx::query("DELETE FROM tenants WHERE id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(fixture.user_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(fixture.auditor_id)
        .execute(database)
        .await?;
    Ok(())
}

async fn run_http_flow(
    application_url: &str,
    database: &PgPool,
    fixture: &Fixture,
) -> TestResult<()> {
    let client = Client::new();
    let unauthenticated = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/variants/{}/stock",
            fixture.variant_id
        ))
        .send()
        .await?;
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);
    let login = client
        .post(format!("{application_url}/api/v1/auth/login"))
        .json(&json!({"email": fixture.email, "password": "inventory-test-password-123"}))
        .send()
        .await?;
    assert_eq!(login.status(), StatusCode::OK);
    let login_body: Value = login.json().await?;
    let token = login_body["access_token"]
        .as_str()
        .ok_or("login response did not contain an access token")?;
    let selection = client
        .put(format!("{application_url}/api/v1/identity/tenant"))
        .bearer_auth(token)
        .json(&json!({"tenant_id": fixture.tenant_id}))
        .send()
        .await?;
    assert_eq!(selection.status(), StatusCode::OK);

    let stock_url = format!(
        "{application_url}/api/v1/admin/inventory/variants/{}/stock",
        fixture.variant_id
    );
    let initial_stock = client.get(&stock_url).bearer_auth(token).send().await?;
    assert_eq!(initial_stock.status(), StatusCode::OK);
    let initial_stock: Value = initial_stock.json().await?;
    assert_eq!(initial_stock["quantity"], 0);
    assert_eq!(initial_stock["location_name"], "Principal");

    let movements_url = format!(
        "{application_url}/api/v1/admin/inventory/variants/{}/movements",
        fixture.variant_id
    );
    let missing_other_note = post_movement(
        &client,
        &movements_url,
        token,
        MovementInput {
            idempotency_key: Uuid::new_v4(),
            movement_type: "inbound",
            quantity: 1,
            reason: "other",
            note: None,
        },
    )
    .await?;
    assert_eq!(
        missing_other_note.status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );

    let inbound_key = Uuid::new_v4();
    let inbound = post_movement(
        &client,
        &movements_url,
        token,
        MovementInput {
            idempotency_key: inbound_key,
            movement_type: "inbound",
            quantity: 10,
            reason: "opening_stock",
            note: None,
        },
    )
    .await?;
    assert_eq!(inbound.status(), StatusCode::CREATED);
    let inbound: Value = inbound.json().await?;
    let first_movement_id = inbound["id"].as_str().ok_or("movement id missing")?;
    let replayed_inbound = post_movement(
        &client,
        &movements_url,
        token,
        MovementInput {
            idempotency_key: inbound_key,
            movement_type: "inbound",
            quantity: 10,
            reason: "opening_stock",
            note: None,
        },
    )
    .await?;
    assert_eq!(replayed_inbound.status(), StatusCode::OK);
    let replayed_inbound: Value = replayed_inbound.json().await?;
    assert_eq!(replayed_inbound["id"], first_movement_id);
    let conflicting_replay = post_movement(
        &client,
        &movements_url,
        token,
        MovementInput {
            idempotency_key: inbound_key,
            movement_type: "inbound",
            quantity: 11,
            reason: "opening_stock",
            note: None,
        },
    )
    .await?;
    assert_eq!(conflicting_replay.status(), StatusCode::CONFLICT);

    let outbound = post_movement(
        &client,
        &movements_url,
        token,
        MovementInput {
            idempotency_key: Uuid::new_v4(),
            movement_type: "outbound",
            quantity: 2,
            reason: "internal_use",
            note: None,
        },
    )
    .await?;
    assert_eq!(outbound.status(), StatusCode::CREATED);
    let adjustment = post_movement(
        &client,
        &movements_url,
        token,
        MovementInput {
            idempotency_key: Uuid::new_v4(),
            movement_type: "adjustment",
            quantity: -1,
            reason: "inventory_count",
            note: None,
        },
    )
    .await?;
    assert_eq!(adjustment.status(), StatusCode::CREATED);

    let invalid_negative_stock = post_movement(
        &client,
        &movements_url,
        token,
        MovementInput {
            idempotency_key: Uuid::new_v4(),
            movement_type: "outbound",
            quantity: 100,
            reason: "loss",
            note: None,
        },
    )
    .await?;
    assert_eq!(invalid_negative_stock.status(), StatusCode::CONFLICT);

    let mut concurrent_requests = JoinSet::new();
    for _ in 0..5 {
        let client = client.clone();
        let url = movements_url.clone();
        let token = token.to_owned();
        let idempotency_key = Uuid::new_v4();
        concurrent_requests.spawn(async move {
            post_movement(
                &client,
                &url,
                &token,
                MovementInput {
                    idempotency_key,
                    movement_type: "inbound",
                    quantity: 1,
                    reason: "return",
                    note: None,
                },
            )
            .await
        });
    }
    for _ in 0..15 {
        let client = client.clone();
        let url = movements_url.clone();
        let token = token.to_owned();
        let idempotency_key = Uuid::new_v4();
        concurrent_requests.spawn(async move {
            post_movement(
                &client,
                &url,
                &token,
                MovementInput {
                    idempotency_key,
                    movement_type: "outbound",
                    quantity: 1,
                    reason: "loss",
                    note: None,
                },
            )
            .await
        });
    }

    let mut concurrent_inbound_successes = 0;
    let mut concurrent_outbound_successes = 0;
    while let Some(result) = concurrent_requests.join_next().await {
        let response = result??;
        match response.status() {
            StatusCode::CREATED => {
                let movement: Value = response.json().await?;
                match movement["movement_type"].as_str() {
                    Some("inbound") => concurrent_inbound_successes += 1,
                    Some("outbound") => concurrent_outbound_successes += 1,
                    _ => return Err("unexpected concurrent movement type".into()),
                }
            }
            StatusCode::CONFLICT => {}
            status => return Err(format!("unexpected concurrent movement status: {status}").into()),
        }
    }

    let final_stock = client.get(&stock_url).bearer_auth(token).send().await?;
    assert_eq!(final_stock.status(), StatusCode::OK);
    let final_stock: Value = final_stock.json().await?;
    assert_eq!(concurrent_inbound_successes, 5);
    assert_eq!(
        final_stock["quantity"],
        7 + concurrent_inbound_successes - concurrent_outbound_successes
    );
    assert!(
        final_stock["quantity"]
            .as_i64()
            .is_some_and(|quantity| quantity >= 0)
    );

    let movements = client
        .get(format!("{movements_url}?limit=100"))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(movements.status(), StatusCode::OK);
    let movements: Value = movements.json().await?;
    let movements = movements
        .as_array()
        .ok_or("movement response must be an array")?;
    assert_eq!(
        movements.len(),
        3 + concurrent_inbound_successes + concurrent_outbound_successes
    );
    for pair in movements.windows(2) {
        let newer = &pair[0];
        let older = &pair[1];
        let balance_before_newer = newer["balance_after"]
            .as_i64()
            .ok_or("movement balance must be an integer")?
            - newer["quantity_delta"]
                .as_i64()
                .ok_or("movement delta must be an integer")?;
        assert_eq!(Some(balance_before_newer), older["balance_after"].as_i64());
    }

    let foreign_stock = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/variants/{}/stock",
            fixture.foreign_variant_id
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(foreign_stock.status(), StatusCode::NOT_FOUND);

    let material_id = run_materials_inventory_flow(
        application_url,
        database,
        &client,
        token,
        fixture,
        fixture.foreign_category_id,
        fixture.foreign_material_id,
    )
    .await?;

    let auditor_login = client
        .post(format!("{application_url}/api/v1/auth/login"))
        .json(&json!({
            "email": fixture.auditor_email,
            "password": "inventory-test-password-123"
        }))
        .send()
        .await?;
    assert_eq!(auditor_login.status(), StatusCode::OK);
    let auditor_login: Value = auditor_login.json().await?;
    let auditor_token = auditor_login["access_token"]
        .as_str()
        .ok_or("auditor login response did not contain an access token")?;
    let auditor_selection = client
        .put(format!("{application_url}/api/v1/identity/tenant"))
        .bearer_auth(auditor_token)
        .json(&json!({"tenant_id": fixture.tenant_id}))
        .send()
        .await?;
    assert_eq!(auditor_selection.status(), StatusCode::OK);
    run_materials_inventory_auditor_flow(application_url, &client, auditor_token, &material_id)
        .await?;

    Ok(())
}

async fn run_materials_inventory_flow(
    application_url: &str,
    database: &PgPool,
    client: &Client,
    token: &str,
    fixture: &Fixture,
    foreign_category_id: Uuid,
    foreign_material_id: Uuid,
) -> TestResult<String> {
    let units = client
        .get(format!("{application_url}/api/v1/admin/materials/units"))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(units.status(), StatusCode::OK);
    let units: Value = units.json().await?;
    assert!(units.as_array().is_some_and(|units| {
        units.iter().any(|unit| unit["code"] == "m")
            && units.iter().any(|unit| unit["code"] == "kg")
    }));

    let category_response = client
        .post(format!(
            "{application_url}/api/v1/admin/materials/categories"
        ))
        .bearer_auth(token)
        .json(&json!({"name": "  Tecidos  "}))
        .send()
        .await?;
    assert_eq!(category_response.status(), StatusCode::CREATED);
    let category: Value = category_response.json().await?;
    assert_eq!(category["name"], "Tecidos");
    let category_id = category["id"].as_str().ok_or("category ID missing")?;

    let duplicate_category = client
        .post(format!(
            "{application_url}/api/v1/admin/materials/categories"
        ))
        .bearer_auth(token)
        .json(&json!({"name": "tecidos"}))
        .send()
        .await?;
    assert_eq!(duplicate_category.status(), StatusCode::CONFLICT);

    let cross_tenant_category = client
        .post(format!("{application_url}/api/v1/admin/materials"))
        .bearer_auth(token)
        .json(&json!({
            "name": "Linha",
            "category_id": foreign_category_id,
            "base_unit": "unit"
        }))
        .send()
        .await?;
    assert_eq!(cross_tenant_category.status(), StatusCode::NOT_FOUND);

    let material_response = client
        .post(format!("{application_url}/api/v1/admin/materials"))
        .bearer_auth(token)
        .json(&json!({
            "name": "Linho",
            "category_id": category_id,
            "base_unit": "m"
        }))
        .send()
        .await?;
    assert_eq!(material_response.status(), StatusCode::CREATED);
    let material: Value = material_response.json().await?;
    assert_eq!(material["material"]["status"], "active");
    assert_eq!(material["material"]["base_unit"], "m");
    let material_id = material["material"]["id"]
        .as_str()
        .ok_or("material ID missing")?;
    let material_url = format!("{application_url}/api/v1/admin/materials/{material_id}");
    let conversion_url = format!("{material_url}/conversions");
    let stock_url =
        format!("{application_url}/api/v1/admin/inventory/materials/{material_id}/stock");
    let movements_url =
        format!("{application_url}/api/v1/admin/inventory/materials/{material_id}/movements");
    let availability_url =
        format!("{application_url}/api/v1/admin/inventory/materials/{material_id}/availability");

    // Disponibilidade (Ciclo 20): material sem movimento tem saldo 0 e nenhuma reserva.
    let availability = client
        .get(&availability_url)
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(availability.status(), StatusCode::OK);
    let availability: Value = availability.json().await?;
    assert_eq!(availability["material_id"], material_id);
    assert_eq!(availability["base_unit"], "m");
    assert_eq!(availability["on_hand"], "0");
    assert_eq!(availability["reserved"], "0");
    assert_eq!(availability["available"], "0");
    assert_eq!(availability["reservations"], json!([]));
    assert_eq!(availability["reservations_truncated"], false);
    let foreign_availability = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/materials/{foreign_material_id}/availability"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(foreign_availability.status(), StatusCode::NOT_FOUND);
    let missing_availability = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/materials/{}/availability",
            Uuid::new_v4()
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(missing_availability.status(), StatusCode::NOT_FOUND);
    let foreign_body: Value = foreign_availability.json().await?;
    let missing_body: Value = missing_availability.json().await?;
    assert_eq!(foreign_body, missing_body);

    let conversion_response = client
        .post(&conversion_url)
        .bearer_auth(token)
        .json(&json!({"unit_code": "cm"}))
        .send()
        .await?;
    assert_eq!(conversion_response.status(), StatusCode::CREATED);
    let conversion: Value = conversion_response.json().await?;
    assert_eq!(conversion["unit_code"], "cm");
    assert_eq!(conversion["base_unit"], "m");
    assert_eq!(conversion["factor_to_base"], "0.01");
    let duplicate_conversion = client
        .post(&conversion_url)
        .bearer_auth(token)
        .json(&json!({"unit_code": "cm"}))
        .send()
        .await?;
    assert_eq!(duplicate_conversion.status(), StatusCode::CONFLICT);
    let delete_base_conversion = client
        .delete(format!("{conversion_url}/m"))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(delete_base_conversion.status(), StatusCode::CONFLICT);

    let incompatible_conversion = client
        .post(&conversion_url)
        .bearer_auth(token)
        .json(&json!({"unit_code": "kg"}))
        .send()
        .await?;
    assert_eq!(
        incompatible_conversion.status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );

    let initial_stock = client.get(&stock_url).bearer_auth(token).send().await?;
    assert_eq!(initial_stock.status(), StatusCode::OK);
    let initial_stock: Value = initial_stock.json().await?;
    assert_eq!(initial_stock["quantity"], "0");
    assert_eq!(initial_stock["unit"], "m");

    let inbound_key = Uuid::new_v4();
    let inbound = post_material_movement(
        client,
        &movements_url,
        token,
        MaterialMovementInput {
            idempotency_key: inbound_key,
            movement_type: "inbound",
            quantity: "100",
            unit_code: "cm",
            reason: "opening_stock",
        },
    )
    .await?;
    assert_eq!(inbound.status(), StatusCode::CREATED);
    let inbound: Value = inbound.json().await?;
    assert_eq!(inbound["quantity_delta"], "1");
    assert_eq!(inbound["input_quantity"], "100");
    assert_eq!(inbound["input_unit"], "cm");
    assert_eq!(inbound["base_unit"], "m");

    let replayed = post_material_movement(
        client,
        &movements_url,
        token,
        MaterialMovementInput {
            idempotency_key: inbound_key,
            movement_type: "inbound",
            quantity: "100",
            unit_code: "cm",
            reason: "opening_stock",
        },
    )
    .await?;
    assert_eq!(replayed.status(), StatusCode::OK);
    let replayed: Value = replayed.json().await?;
    assert_eq!(replayed["id"], inbound["id"]);

    let conflicting_replay = post_material_movement(
        client,
        &movements_url,
        token,
        MaterialMovementInput {
            idempotency_key: inbound_key,
            movement_type: "inbound",
            quantity: "101",
            unit_code: "cm",
            reason: "opening_stock",
        },
    )
    .await?;
    assert_eq!(conflicting_replay.status(), StatusCode::CONFLICT);

    let negative_stock = post_material_movement(
        client,
        &movements_url,
        token,
        MaterialMovementInput {
            idempotency_key: Uuid::new_v4(),
            movement_type: "outbound",
            quantity: "200",
            unit_code: "cm",
            reason: "loss",
        },
    )
    .await?;
    assert_eq!(negative_stock.status(), StatusCode::CONFLICT);

    let invalid_precision = post_material_movement(
        client,
        &movements_url,
        token,
        MaterialMovementInput {
            idempotency_key: Uuid::new_v4(),
            movement_type: "inbound",
            quantity: "0.0000001",
            unit_code: "m",
            reason: "return",
        },
    )
    .await?;
    assert_eq!(invalid_precision.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let conversion_precision = post_material_movement(
        client,
        &movements_url,
        token,
        MaterialMovementInput {
            idempotency_key: Uuid::new_v4(),
            movement_type: "inbound",
            quantity: "0.000001",
            unit_code: "cm",
            reason: "return",
        },
    )
    .await?;
    assert_eq!(
        conversion_precision.status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );

    // Guarda (Ciclo 21, T037): motivos da produção só nascem pela porta do Inventory usada por
    // Production; a rota manual os recusa como qualquer motivo fora da lista manual.
    for (movement_type, reason) in [
        ("outbound", "production_consumption"),
        ("outbound", "production_loss"),
        ("inbound", "production_return"),
    ] {
        let production_reason = post_material_movement(
            client,
            &movements_url,
            token,
            MaterialMovementInput {
                idempotency_key: Uuid::new_v4(),
                movement_type,
                quantity: "1",
                unit_code: "m",
                reason,
            },
        )
        .await?;
        assert_eq!(
            production_reason.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{reason}"
        );
    }

    let foreign_material = client
        .get(format!(
            "{application_url}/api/v1/admin/materials/{}",
            foreign_material_id
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(foreign_material.status(), StatusCode::NOT_FOUND);
    let foreign_stock = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/materials/{foreign_material_id}/stock"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(foreign_stock.status(), StatusCode::NOT_FOUND);

    let mut concurrent_requests = JoinSet::new();
    for (movement_type, reason, count) in [("inbound", "return", 5), ("outbound", "loss", 15)] {
        for _ in 0..count {
            let client = client.clone();
            let url = movements_url.clone();
            let token = token.to_owned();
            let reason = reason.to_owned();
            concurrent_requests.spawn(async move {
                let response = client
                    .post(url)
                    .bearer_auth(token)
                    .header("Idempotency-Key", Uuid::new_v4().to_string())
                    .json(&json!({
                        "movement_type": movement_type,
                        "quantity": "10",
                        "unit_code": "cm",
                        "reason": reason
                    }))
                    .send()
                    .await?;
                Ok::<_, reqwest::Error>(response)
            });
        }
    }
    let mut concurrent_inbound_successes = 0;
    let mut concurrent_outbound_successes = 0;
    while let Some(result) = concurrent_requests.join_next().await {
        let response = result??;
        match response.status() {
            StatusCode::CREATED => {
                let movement: Value = response.json().await?;
                match movement["movement_type"].as_str() {
                    Some("inbound") => concurrent_inbound_successes += 1,
                    Some("outbound") => concurrent_outbound_successes += 1,
                    _ => return Err("unexpected material movement type".into()),
                }
            }
            StatusCode::CONFLICT => {}
            status => {
                return Err(format!("unexpected material movement status: {status}").into());
            }
        }
    }
    assert_eq!(concurrent_inbound_successes, 5);
    let expected_balance = Decimal::ONE
        + Decimal::new(i64::try_from(concurrent_inbound_successes)?, 1)
        - Decimal::new(i64::try_from(concurrent_outbound_successes)?, 1);
    let final_stock = client.get(&stock_url).bearer_auth(token).send().await?;
    assert_eq!(final_stock.status(), StatusCode::OK);
    let final_stock: Value = final_stock.json().await?;
    assert_eq!(decimal_field(&final_stock, "quantity")?, expected_balance);

    let deactivate = client
        .put(format!("{material_url}/status"))
        .bearer_auth(token)
        .json(&json!({"status": "inactive"}))
        .send()
        .await?;
    assert_eq!(deactivate.status(), StatusCode::OK);
    let inactive_movement = post_material_movement(
        client,
        &movements_url,
        token,
        MaterialMovementInput {
            idempotency_key: Uuid::new_v4(),
            movement_type: "inbound",
            quantity: "1",
            unit_code: "m",
            reason: "return",
        },
    )
    .await?;
    assert_eq!(inactive_movement.status(), StatusCode::CONFLICT);
    let category = MaterialCategory::new(
        MaterialCategoryId(Uuid::parse_str(category_id)?),
        TenantId(fixture.tenant_id),
        "tecidos",
    )?;
    let mut domain_material = Material::new(
        MaterialId(Uuid::parse_str(material_id)?),
        TenantId(fixture.tenant_id),
        "Linho".to_owned(),
        &category,
        UnitOfMeasure::Meter,
    )?;
    domain_material.allow_conversion(UnitOfMeasure::Centimeter)?;
    let repository_movement = MaterialStockMovement::new(
        MaterialStockMovementType::Inbound,
        Decimal::ONE,
        UnitOfMeasure::Meter,
        &domain_material,
        MaterialStockMovementReason::Return,
        None,
    )?;
    let repository = PgInventoryRepository::new(database.clone());
    let stock_material_id = MaterialId(Uuid::parse_str(material_id)?);
    let tenant_id = TenantId(fixture.tenant_id);
    let actor_user_id = UserId(fixture.user_id);
    let mut deactivation = database.begin().await?;
    sqlx::query("UPDATE materials SET status = 'inactive' WHERE tenant_id = $1 AND id = $2")
        .bind(fixture.tenant_id)
        .bind(stock_material_id.0)
        .execute(&mut *deactivation)
        .await?;
    let mut pending_movement = tokio::spawn(async move {
        repository
            .record_material_movement(
                tenant_id,
                stock_material_id,
                actor_user_id,
                Uuid::new_v4(),
                repository_movement,
            )
            .await
    });
    match tokio::time::timeout(std::time::Duration::from_millis(250), &mut pending_movement).await {
        Err(_) => {}
        Ok(result) => {
            return Err(
                format!("movement should wait for the in-flight deactivation: {result:?}").into(),
            );
        }
    }
    deactivation.commit().await?;
    let inactive_repository_movement = pending_movement.await?;
    assert_eq!(
        inactive_repository_movement,
        Err(MaterialStockRepositoryError::InactiveMaterial)
    );
    let reactivate = client
        .put(format!("{material_url}/status"))
        .bearer_auth(token)
        .json(&json!({"status": "active"}))
        .send()
        .await?;
    assert_eq!(reactivate.status(), StatusCode::OK);
    let reactivated_movement = post_material_movement(
        client,
        &movements_url,
        token,
        MaterialMovementInput {
            idempotency_key: Uuid::new_v4(),
            movement_type: "inbound",
            quantity: "1",
            unit_code: "m",
            reason: "return",
        },
    )
    .await?;
    assert_eq!(reactivated_movement.status(), StatusCode::CREATED);

    let delete_used_conversion = client
        .delete(format!("{conversion_url}/cm"))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(delete_used_conversion.status(), StatusCode::CONFLICT);
    let delete_used_category = client
        .delete(format!(
            "{application_url}/api/v1/admin/materials/categories/{category_id}"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(delete_used_category.status(), StatusCode::CONFLICT);

    let final_stock = client.get(&stock_url).bearer_auth(token).send().await?;
    assert_eq!(final_stock.status(), StatusCode::OK);
    let final_stock: Value = final_stock.json().await?;
    let expected_final_balance = expected_balance + Decimal::ONE;
    assert_eq!(
        decimal_field(&final_stock, "quantity")?,
        expected_final_balance
    );
    let movements = client.get(&movements_url).bearer_auth(token).send().await?;
    assert_eq!(movements.status(), StatusCode::OK);
    let movements: Value = movements.json().await?;
    assert_eq!(
        movements.as_array().map(Vec::len),
        Some(2 + concurrent_inbound_successes + concurrent_outbound_successes)
    );
    for pair in movements
        .as_array()
        .ok_or("movements must be an array")?
        .windows(2)
    {
        let newer = &pair[0];
        let older = &pair[1];
        let balance_before_newer =
            decimal_field(newer, "balance_after")? - decimal_field(newer, "quantity_delta")?;
        assert_eq!(balance_before_newer, decimal_field(older, "balance_after")?);
    }
    // A disponibilidade sem reservas acompanha o saldo físico.
    let stock: Value = client
        .get(&stock_url)
        .bearer_auth(token)
        .send()
        .await?
        .json()
        .await?;
    let availability: Value = client
        .get(&availability_url)
        .bearer_auth(token)
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(
        decimal_field(&availability, "on_hand")?,
        decimal_field(&stock, "quantity")?
    );
    assert_eq!(
        decimal_field(&availability, "available")?,
        decimal_field(&stock, "quantity")?
    );
    Ok(material_id.to_owned())
}

fn decimal_field(value: &Value, field: &str) -> TestResult<Decimal> {
    let value = value[field]
        .as_str()
        .ok_or_else(|| format!("{field} must be a decimal string"))?;
    Ok(Decimal::from_str_exact(value)?)
}

async fn run_materials_inventory_auditor_flow(
    application_url: &str,
    client: &Client,
    auditor_token: &str,
    material_id: &str,
) -> TestResult<()> {
    let categories = client
        .get(format!(
            "{application_url}/api/v1/admin/materials/categories"
        ))
        .bearer_auth(auditor_token)
        .send()
        .await?;
    assert_eq!(categories.status(), StatusCode::OK);
    let material = client
        .get(format!(
            "{application_url}/api/v1/admin/materials/{material_id}"
        ))
        .bearer_auth(auditor_token)
        .send()
        .await?;
    assert_eq!(material.status(), StatusCode::OK);
    let stock = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/materials/{material_id}/stock"
        ))
        .bearer_auth(auditor_token)
        .send()
        .await?;
    assert_eq!(stock.status(), StatusCode::OK);
    let availability = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/materials/{material_id}/availability"
        ))
        .bearer_auth(auditor_token)
        .send()
        .await?;
    assert_eq!(availability.status(), StatusCode::OK);
    let create_category = client
        .post(format!(
            "{application_url}/api/v1/admin/materials/categories"
        ))
        .bearer_auth(auditor_token)
        .json(&json!({"name": "Não autorizado"}))
        .send()
        .await?;
    assert_eq!(create_category.status(), StatusCode::FORBIDDEN);
    let movement = post_material_movement(
        client,
        &format!("{application_url}/api/v1/admin/inventory/materials/{material_id}/movements"),
        auditor_token,
        MaterialMovementInput {
            idempotency_key: Uuid::new_v4(),
            movement_type: "inbound",
            quantity: "1",
            unit_code: "m",
            reason: "return",
        },
    )
    .await?;
    assert_eq!(movement.status(), StatusCode::FORBIDDEN);
    Ok(())
}

async fn post_material_movement(
    client: &Client,
    url: &str,
    token: &str,
    input: MaterialMovementInput<'_>,
) -> Result<reqwest::Response, reqwest::Error> {
    client
        .post(url)
        .bearer_auth(token)
        .header("Idempotency-Key", input.idempotency_key.to_string())
        .json(&json!({
            "movement_type": input.movement_type,
            "quantity": input.quantity,
            "unit_code": input.unit_code,
            "reason": input.reason
        }))
        .send()
        .await
}

async fn post_movement(
    client: &Client,
    url: &str,
    token: &str,
    movement: MovementInput<'_>,
) -> Result<reqwest::Response, reqwest::Error> {
    client
        .post(url)
        .bearer_auth(token)
        .header("Idempotency-Key", movement.idempotency_key.to_string())
        .json(&json!({
            "movement_type": movement.movement_type,
            "quantity": movement.quantity,
            "reason": movement.reason,
            "note": movement.note
        }))
        .send()
        .await
}
