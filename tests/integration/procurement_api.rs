use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
};
use reqwest::{Client, StatusCode};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};
use std::{env, error::Error, str::FromStr};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

struct Fixture {
    tenant_id: Uuid,
    foreign_tenant_id: Uuid,
    user_id: Uuid,
    inventory_manager_id: Uuid,
    email: String,
    inventory_manager_email: String,
    material_id: Uuid,
    second_material_id: Uuid,
    foreign_material_id: Uuid,
}

impl Fixture {
    fn new() -> Self {
        let suffix = Uuid::new_v4();
        Self {
            tenant_id: Uuid::new_v4(),
            foreign_tenant_id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            inventory_manager_id: Uuid::new_v4(),
            email: format!("procurement-{suffix}@example.test"),
            inventory_manager_email: format!("inventory-manager-{suffix}@example.test"),
            material_id: Uuid::new_v4(),
            second_material_id: Uuid::new_v4(),
            foreign_material_id: Uuid::new_v4(),
        }
    }
}

#[tokio::test]
async fn procurement_receipts_are_tenant_scoped_idempotent_and_atomic_with_inventory() {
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
                panic!("procurement fixture setup failed: {error}; cleanup failed: {cleanup_error}")
            });
        panic!("procurement fixture must be inserted: {error}");
    }

    let result = run_procurement_server(&database, &fixture).await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("procurement fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("procurement HTTP flow failed: {error}"));
}

#[tokio::test]
async fn purchase_receipts_value_material_stock_with_allocated_costs() {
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
                panic!("procurement fixture setup failed: {error}; cleanup failed: {cleanup_error}")
            });
        panic!("procurement fixture must be inserted: {error}");
    }

    let result = run_valuation_server(&database, &fixture).await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("procurement fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("procurement valuation flow failed: {error}"));
}

async fn run_valuation_server(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    let app = build_app(AppConfig::from_env()?).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let application_url = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    });
    let result = run_receipt_valuation_flow(&application_url, database, fixture).await;
    server.abort();
    let _ = server.await;
    result
}

/// US1 (ADR-018): o recebimento valoriza a entrada pelo custo de aquisição com frete, outros
/// custos e desconto rateados; a repetição não muda valores; o saldo antigo sem custo é
/// valorizado automaticamente, com o movimento do recebimento como origem.
async fn run_receipt_valuation_flow(
    application_url: &str,
    database: &PgPool,
    fixture: &Fixture,
) -> TestResult<()> {
    let client = Client::new();
    let token = login_and_select_tenant(
        &client,
        application_url,
        &fixture.email,
        "procurement-test-password-123",
        fixture.tenant_id,
    )
    .await?;
    let supplier = client
        .post(format!(
            "{application_url}/api/v1/admin/procurement/suppliers"
        ))
        .bearer_auth(&token)
        .json(&json!({"name": "Valued supplier"}))
        .send()
        .await?;
    assert_eq!(supplier.status(), StatusCode::CREATED);
    let supplier_id = supplier.json::<Value>().await?["id"]
        .as_str()
        .ok_or("supplier response did not contain an id")?
        .to_owned();

    // Cenário 1: material sem saldo recebe 10 a R$ 20,00.
    let (first_order_id, first_items) = create_approved_order(
        &client,
        application_url,
        &token,
        &supplier_id,
        json!([{"material_id": fixture.material_id, "quantity": "10", "unit_code": "unit", "unit_cost": "20.00"}]),
        ("0.00", "0.00", "0.00"),
    )
    .await?;
    let first_key = Uuid::new_v4();
    let first = receive(
        &client,
        application_url,
        &token,
        &first_order_id,
        first_key,
        &first_items[0],
        "10",
    )
    .await?;
    assert_eq!(first.status(), StatusCode::CREATED);
    assert_eq!(
        material_valuation(database, fixture.tenant_id, fixture.material_id).await?,
        (decimal("10"), Some(decimal("200.00")), Some(decimal("20")))
    );

    // Cenário 2: mais 30 a R$ 24,00 → custo médio R$ 23,00 e valor R$ 920,00.
    let (order_id, items) = create_approved_order(
        &client,
        application_url,
        &token,
        &supplier_id,
        json!([{"material_id": fixture.material_id, "quantity": "30", "unit_code": "unit", "unit_cost": "24.00"}]),
        ("0.00", "0.00", "0.00"),
    )
    .await?;
    let second = receive(
        &client,
        application_url,
        &token,
        &order_id,
        Uuid::new_v4(),
        &items[0],
        "30",
    )
    .await?;
    assert_eq!(second.status(), StatusCode::CREATED);
    assert_eq!(
        material_valuation(database, fixture.tenant_id, fixture.material_id).await?,
        (decimal("40"), Some(decimal("920.00")), Some(decimal("23")))
    );
    let (unit_cost, value_delta): (Option<Decimal>, Option<Decimal>) = sqlx::query_as(
        "SELECT unit_cost, value_delta FROM inventory_material_stock_movements \
         WHERE tenant_id = $1 AND material_id = $2 ORDER BY movement_sequence DESC LIMIT 1",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.material_id)
    .fetch_one(database)
    .await?;
    assert_eq!(
        (unit_cost, value_delta),
        (Some(decimal("24")), Some(decimal("720.00")))
    );

    // Cenário 4: repetir o primeiro recebimento com a mesma chave não muda valores.
    let replay = receive(
        &client,
        application_url,
        &token,
        &first_order_id,
        first_key,
        &first_items[0],
        "10",
    )
    .await?;
    assert_eq!(replay.status(), StatusCode::OK);
    assert_eq!(
        material_valuation(database, fixture.tenant_id, fixture.material_id).await?,
        (decimal("40"), Some(decimal("920.00")), Some(decimal("23")))
    );

    // Saldo antigo sem custo no segundo material: 2 unidades sem valor.
    let uncosted = client
        .post(format!(
            "{application_url}/api/v1/admin/inventory/materials/{}/movements",
            fixture.second_material_id
        ))
        .bearer_auth(&token)
        .header("Idempotency-Key", Uuid::new_v4().to_string())
        .json(&json!({
            "movement_type": "inbound",
            "quantity": "2",
            "unit_code": "unit",
            "reason": "opening_stock"
        }))
        .send()
        .await?;
    assert_eq!(uncosted.status(), StatusCode::CREATED);
    assert_eq!(
        material_valuation(database, fixture.tenant_id, fixture.second_material_id).await?,
        (decimal("2"), None, None)
    );

    // Cenário 3: subtotal 250,00; total 250 + 25 − 50 = 225,00; fator 0,9.
    let (order_id, items) = create_approved_order(
        &client,
        application_url,
        &token,
        &supplier_id,
        json!([
            {"material_id": fixture.material_id, "quantity": "10", "unit_code": "unit", "unit_cost": "20.00"},
            {"material_id": fixture.second_material_id, "quantity": "5", "unit_code": "unit", "unit_cost": "10.00"}
        ]),
        ("25.00", "50.00", "0.00"),
    )
    .await?;
    let allocated = client
        .post(format!(
            "{application_url}/api/v1/admin/procurement/orders/{order_id}/receipts"
        ))
        .bearer_auth(&token)
        .header("Idempotency-Key", Uuid::new_v4().to_string())
        .json(&json!({"items": [
            {"purchase_order_item_id": items[0], "quantity": "10"},
            {"purchase_order_item_id": items[1], "quantity": "3"}
        ]}))
        .send()
        .await?;
    assert_eq!(allocated.status(), StatusCode::CREATED);
    assert_eq!(
        material_valuation(database, fixture.tenant_id, fixture.material_id).await?,
        (decimal("50"), Some(decimal("1100.00")), Some(decimal("22")))
    );
    // 3 × 10,00 × 0,9 = 27,00 → custo-base 9,00; os 2 antigos valem 18,00 (automático).
    assert_eq!(
        material_valuation(database, fixture.tenant_id, fixture.second_material_id).await?,
        (decimal("5"), Some(decimal("45.00")), Some(decimal("9")))
    );
    let openings: Vec<OpeningValuationRow> = sqlx::query_as(
        "SELECT source, quantity, unit_cost, value, origin_movement_id, idempotency_key \
         FROM inventory_material_stock_opening_valuations \
         WHERE tenant_id = $1 AND material_id = $2",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.second_material_id)
    .fetch_all(database)
    .await?;
    assert_eq!(openings.len(), 1);
    let (source, quantity, unit_cost, value, origin, key) = &openings[0];
    assert_eq!(source, "automatic");
    assert_eq!(
        (*quantity, *unit_cost, *value),
        (decimal("2"), decimal("9"), decimal("18.00"))
    );
    assert!(key.is_none());
    let receipt_movement: Uuid = sqlx::query_scalar(
        "SELECT ri.inventory_movement_id FROM procurement_receipt_items ri \
         JOIN procurement_purchase_order_items oi \
           ON oi.tenant_id = ri.tenant_id AND oi.id = ri.purchase_order_item_id \
         WHERE ri.tenant_id = $1 AND oi.material_id = $2",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.second_material_id)
    .fetch_one(database)
    .await?;
    assert_eq!(*origin, Some(receipt_movement));
    Ok(())
}

async fn create_approved_order(
    client: &Client,
    application_url: &str,
    token: &str,
    supplier_id: &str,
    items: Value,
    (freight, discount, additional_costs): (&str, &str, &str),
) -> TestResult<(String, Vec<String>)> {
    let order = client
        .post(format!("{application_url}/api/v1/admin/procurement/orders"))
        .bearer_auth(token)
        .json(&json!({
            "supplier_id": supplier_id,
            "items": items,
            "freight": freight,
            "discount": discount,
            "additional_costs": additional_costs
        }))
        .send()
        .await?;
    assert_eq!(order.status(), StatusCode::CREATED);
    let order: Value = order.json().await?;
    let order_id = order["id"].as_str().ok_or("order id missing")?.to_owned();
    let item_ids = order["items"]
        .as_array()
        .ok_or("order items missing")?
        .iter()
        .map(|item| {
            item["id"]
                .as_str()
                .map(ToOwned::to_owned)
                .ok_or("item id missing")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let approval = client
        .post(format!(
            "{application_url}/api/v1/admin/procurement/orders/{order_id}/approve"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(approval.status(), StatusCode::OK);
    Ok((order_id, item_ids))
}

async fn material_valuation(
    database: &PgPool,
    tenant_id: Uuid,
    material_id: Uuid,
) -> TestResult<(Decimal, Option<Decimal>, Option<Decimal>)> {
    Ok(sqlx::query_as(
        "SELECT quantity, stock_value, average_unit_cost FROM inventory_material_stock_balances \
         WHERE tenant_id = $1 AND material_id = $2",
    )
    .bind(tenant_id)
    .bind(material_id)
    .fetch_one(database)
    .await?)
}

fn decimal(value: &str) -> Decimal {
    Decimal::from_str(value).unwrap_or_else(|error| panic!("valid decimal {value}: {error}"))
}

async fn run_procurement_server(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    let app = build_app(AppConfig::from_env()?).await?;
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
        "INSERT INTO tenants (id, name, slug) VALUES ($1, 'Procurement A', $2), ($3, 'Procurement B', $4)",
    )
    .bind(fixture.tenant_id)
    .bind(format!("procurement-a-{}", fixture.tenant_id))
    .bind(fixture.foreign_tenant_id)
    .bind(format!("procurement-b-{}", fixture.foreign_tenant_id))
    .execute(database)
    .await?;
    let password_hash = Argon2::default()
        .hash_password(b"procurement-test-password-123")?
        .to_string();
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
        .bind(fixture.user_id)
        .bind(&fixture.email)
        .bind(password_hash)
        .execute(database)
        .await?;
    let inventory_manager_password_hash = Argon2::default()
        .hash_password(b"inventory-manager-test-password-123")?
        .to_string();
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
        .bind(fixture.inventory_manager_id)
        .bind(&fixture.inventory_manager_email)
        .bind(inventory_manager_password_hash)
        .execute(database)
        .await?;
    sqlx::query(
        "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
         VALUES ($1, $2, TRUE, 'owner'), ($3, $2, FALSE, 'inventory_manager')",
    )
    .bind(fixture.user_id)
    .bind(fixture.tenant_id)
    .bind(fixture.inventory_manager_id)
    .execute(database)
    .await?;
    for (tenant_id, material_id) in [
        (fixture.tenant_id, fixture.material_id),
        (fixture.tenant_id, fixture.second_material_id),
        (fixture.foreign_tenant_id, fixture.foreign_material_id),
    ] {
        let category_id = Uuid::new_v4();
        sqlx::query("INSERT INTO materials_categories (id, tenant_id, name) VALUES ($1, $2, $3)")
            .bind(category_id)
            .bind(tenant_id)
            .bind(format!("Supplies-{material_id}"))
            .execute(database)
            .await?;
        sqlx::query(
            "INSERT INTO materials \
             (id, tenant_id, category_id, name, base_unit_code, unit_dimension) \
             VALUES ($1, $2, $3, 'Thread', 'unit', 'count')",
        )
        .bind(material_id)
        .bind(tenant_id)
        .bind(category_id)
        .execute(database)
        .await?;
    }
    Ok(())
}

async fn run_http_flow(
    application_url: &str,
    database: &PgPool,
    fixture: &Fixture,
) -> TestResult<()> {
    let client = Client::new();
    let login = client
        .post(format!("{application_url}/api/v1/auth/login"))
        .json(&json!({
            "email": fixture.email,
            "password": "procurement-test-password-123"
        }))
        .send()
        .await?;
    assert_eq!(login.status(), StatusCode::OK);
    let login_body: Value = login.json().await?;
    let token = login_body["access_token"]
        .as_str()
        .ok_or("login response did not contain an access token")?;
    let tenant_selection = client
        .put(format!("{application_url}/api/v1/identity/tenant"))
        .bearer_auth(token)
        .json(&json!({"tenant_id": fixture.tenant_id}))
        .send()
        .await?;
    assert_eq!(tenant_selection.status(), StatusCode::OK);

    let supplier_response = client
        .post(format!(
            "{application_url}/api/v1/admin/procurement/suppliers"
        ))
        .bearer_auth(token)
        .json(&json!({
            "name": "  Local supplier  ",
            "contact_name": "Buyer",
            "email": "buyer@example.test",
            "phone": null,
            "notes": null
        }))
        .send()
        .await?;
    assert_eq!(supplier_response.status(), StatusCode::CREATED);
    let supplier: Value = supplier_response.json().await?;
    let supplier_id = supplier["id"]
        .as_str()
        .ok_or("supplier response did not contain an id")?;

    let cross_tenant_order = create_order(
        &client,
        application_url,
        token,
        supplier_id,
        fixture.foreign_material_id,
        "10",
    )
    .await?;
    assert_eq!(cross_tenant_order.status(), StatusCode::NOT_FOUND);

    let order_response = create_order(
        &client,
        application_url,
        token,
        supplier_id,
        fixture.material_id,
        "10",
    )
    .await?;
    assert_eq!(order_response.status(), StatusCode::CREATED);
    let order: Value = order_response.json().await?;
    let order_id = order["id"]
        .as_str()
        .ok_or("purchase order response did not contain an id")?;
    let item_id = order["items"][0]["id"]
        .as_str()
        .ok_or("purchase order response did not contain an item id")?;
    assert_eq!(order["currency"], "BRL");
    assert_eq!(order["total"], "127");

    let approval = client
        .post(format!(
            "{application_url}/api/v1/admin/procurement/orders/{order_id}/approve"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(approval.status(), StatusCode::OK);
    assert_eq!(approval.json::<Value>().await?["status"], "approved");

    let inventory_manager_token = login_and_select_tenant(
        &client,
        application_url,
        &fixture.inventory_manager_email,
        "inventory-manager-test-password-123",
        fixture.tenant_id,
    )
    .await?;
    let denied_receipt = receive(
        &client,
        application_url,
        &inventory_manager_token,
        order_id,
        Uuid::new_v4(),
        item_id,
        "1",
    )
    .await?;
    assert_eq!(denied_receipt.status(), StatusCode::FORBIDDEN);
    let receipt_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM procurement_receipts \
         WHERE tenant_id = $1 AND purchase_order_id = $2",
    )
    .bind(fixture.tenant_id)
    .bind(Uuid::parse_str(order_id)?)
    .fetch_one(database)
    .await?;
    assert_eq!(receipt_count, 0);

    let receipt_key = Uuid::new_v4();
    let partial = receive(
        &client,
        application_url,
        token,
        order_id,
        receipt_key,
        item_id,
        "4",
    )
    .await?;
    assert_eq!(partial.status(), StatusCode::CREATED);
    let partial: Value = partial.json().await?;
    assert_eq!(partial["order_status"], "partially_received");
    let receipt_history = client
        .get(format!(
            "{application_url}/api/v1/admin/procurement/orders/{order_id}/receipts"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(receipt_history.status(), StatusCode::OK);
    assert_eq!(
        receipt_history
            .json::<Value>()
            .await?
            .as_array()
            .map(Vec::len),
        Some(1)
    );

    let replay = receive(
        &client,
        application_url,
        token,
        order_id,
        receipt_key,
        item_id,
        "4",
    )
    .await?;
    assert_eq!(replay.status(), StatusCode::OK);
    assert_eq!(replay.json::<Value>().await?["id"], partial["id"]);
    assert_eq!(
        material_stock(&client, application_url, token, fixture.material_id).await?,
        "4"
    );
    assert_eq!(count_material_movements(database, fixture).await?, 1);

    let conflicting_replay = receive(
        &client,
        application_url,
        token,
        order_id,
        receipt_key,
        item_id,
        "5",
    )
    .await?;
    assert_eq!(conflicting_replay.status(), StatusCode::CONFLICT);

    let final_receipt = receive(
        &client,
        application_url,
        token,
        order_id,
        Uuid::new_v4(),
        item_id,
        "6",
    )
    .await?;
    assert_eq!(final_receipt.status(), StatusCode::CREATED);
    assert_eq!(
        final_receipt.json::<Value>().await?["order_status"],
        "received"
    );
    assert_eq!(
        material_stock(&client, application_url, token, fixture.material_id).await?,
        "10"
    );
    assert_eq!(count_material_movements(database, fixture).await?, 2);
    let receipt_history = client
        .get(format!(
            "{application_url}/api/v1/admin/procurement/orders/{order_id}/receipts"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(receipt_history.status(), StatusCode::OK);
    assert_eq!(
        receipt_history
            .json::<Value>()
            .await?
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    let late_replay = receive(
        &client,
        application_url,
        token,
        order_id,
        receipt_key,
        item_id,
        "4",
    )
    .await?;
    assert_eq!(late_replay.status(), StatusCode::OK);
    assert_eq!(
        late_replay.json::<Value>().await?["order_status"],
        "partially_received"
    );
    assert_eq!(
        material_stock(&client, application_url, token, fixture.material_id).await?,
        "10"
    );

    let cancel_order = create_order(
        &client,
        application_url,
        token,
        supplier_id,
        fixture.material_id,
        "5",
    )
    .await?;
    let cancel_order: Value = cancel_order.json().await?;
    let cancel_order_id = cancel_order["id"]
        .as_str()
        .ok_or("purchase order response did not contain an id")?;
    let cancel_item_id = cancel_order["items"][0]["id"]
        .as_str()
        .ok_or("purchase order response did not contain an item id")?;
    let approval = client
        .post(format!(
            "{application_url}/api/v1/admin/procurement/orders/{cancel_order_id}/approve"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(approval.status(), StatusCode::OK);
    let partial = receive(
        &client,
        application_url,
        token,
        cancel_order_id,
        Uuid::new_v4(),
        cancel_item_id,
        "2",
    )
    .await?;
    assert_eq!(partial.status(), StatusCode::CREATED);
    let cancellation = client
        .post(format!(
            "{application_url}/api/v1/admin/procurement/orders/{cancel_order_id}/cancel"
        ))
        .bearer_auth(token)
        .json(&json!({"reason": "Supplier shortage"}))
        .send()
        .await?;
    assert_eq!(cancellation.status(), StatusCode::OK);
    assert_eq!(cancellation.json::<Value>().await?["status"], "cancelled");
    let late_receipt = receive(
        &client,
        application_url,
        token,
        cancel_order_id,
        Uuid::new_v4(),
        cancel_item_id,
        "1",
    )
    .await?;
    assert_eq!(late_receipt.status(), StatusCode::CONFLICT);
    assert_eq!(
        material_stock(&client, application_url, token, fixture.material_id).await?,
        "12"
    );
    assert_eq!(count_material_movements(database, fixture).await?, 3);

    let concurrent_order = create_order(
        &client,
        application_url,
        token,
        supplier_id,
        fixture.material_id,
        "6",
    )
    .await?;
    let concurrent_order: Value = concurrent_order.json().await?;
    let concurrent_order_id = concurrent_order["id"]
        .as_str()
        .ok_or("purchase order response did not contain an id")?;
    let concurrent_item_id = concurrent_order["items"][0]["id"]
        .as_str()
        .ok_or("purchase order response did not contain an item id")?;
    let approval = client
        .post(format!(
            "{application_url}/api/v1/admin/procurement/orders/{concurrent_order_id}/approve"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(approval.status(), StatusCode::OK);
    let (receipt_a, receipt_b) = tokio::join!(
        receive(
            &client,
            application_url,
            token,
            concurrent_order_id,
            Uuid::new_v4(),
            concurrent_item_id,
            "4"
        ),
        receive(
            &client,
            application_url,
            token,
            concurrent_order_id,
            Uuid::new_v4(),
            concurrent_item_id,
            "4"
        )
    );
    let receipt_a = receipt_a?;
    let receipt_b = receipt_b?;
    let statuses = [receipt_a.status(), receipt_b.status()];
    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::CREATED)
            .count(),
        1
    );
    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::CONFLICT)
            .count(),
        1
    );
    assert_eq!(
        material_stock(&client, application_url, token, fixture.material_id).await?,
        "16"
    );

    let atomic_order_response = client
        .post(format!("{application_url}/api/v1/admin/procurement/orders"))
        .bearer_auth(token)
        .json(&json!({
            "supplier_id": supplier_id,
            "items": [
                {
                    "material_id": fixture.material_id,
                    "quantity": "1",
                    "unit_code": "unit",
                    "unit_cost": "1.00"
                },
                {
                    "material_id": fixture.second_material_id,
                    "quantity": "1",
                    "unit_code": "unit",
                    "unit_cost": "1.00"
                }
            ],
            "freight": "0",
            "discount": "0",
            "additional_costs": "0"
        }))
        .send()
        .await?;
    assert_eq!(atomic_order_response.status(), StatusCode::CREATED);
    let atomic_order: Value = atomic_order_response.json().await?;
    let atomic_order_id = atomic_order["id"]
        .as_str()
        .ok_or("purchase order response did not contain an id")?;
    let item_a = &atomic_order["items"][0];
    let item_b = &atomic_order["items"][1];
    let item_a_id = Uuid::parse_str(item_a["id"].as_str().ok_or("item id missing")?)?;
    let item_b_id = Uuid::parse_str(item_b["id"].as_str().ok_or("item id missing")?)?;
    let rejected_material_id = if item_a_id > item_b_id {
        fixture.material_id
    } else {
        fixture.second_material_id
    };
    let approval = client
        .post(format!(
            "{application_url}/api/v1/admin/procurement/orders/{atomic_order_id}/approve"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(approval.status(), StatusCode::OK);
    let function_name = format!("procurement_fail_receipt_{}", fixture.tenant_id.simple());
    let trigger_name = format!(
        "procurement_fail_receipt_trigger_{}",
        fixture.tenant_id.simple()
    );
    sqlx::query(AssertSqlSafe(format!(
        "CREATE FUNCTION {function_name}() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN IF NEW.material_id = '{rejected_material_id}'::uuid THEN \
         RAISE EXCEPTION 'injected receipt movement failure'; END IF; RETURN NEW; END $$"
    )))
    .execute(database)
    .await?;
    sqlx::query(AssertSqlSafe(format!(
        "CREATE TRIGGER {trigger_name} BEFORE INSERT ON inventory_material_stock_movements \
         FOR EACH ROW EXECUTE FUNCTION {function_name}()"
    )))
    .execute(database)
    .await?;
    let atomic_receipt = client
        .post(format!(
            "{application_url}/api/v1/admin/procurement/orders/{atomic_order_id}/receipts"
        ))
        .bearer_auth(token)
        .header("Idempotency-Key", Uuid::new_v4().to_string())
        .json(&json!({
            "items": [
                {"purchase_order_item_id": item_a_id, "quantity": "1"},
                {"purchase_order_item_id": item_b_id, "quantity": "1"}
            ]
        }))
        .send()
        .await?;
    sqlx::query(AssertSqlSafe(format!(
        "DROP TRIGGER IF EXISTS {trigger_name} ON inventory_material_stock_movements"
    )))
    .execute(database)
    .await?;
    sqlx::query(AssertSqlSafe(format!(
        "DROP FUNCTION IF EXISTS {function_name}()"
    )))
    .execute(database)
    .await?;
    assert_eq!(atomic_receipt.status(), StatusCode::SERVICE_UNAVAILABLE);
    let atomic_order_after_failure = client
        .get(format!(
            "{application_url}/api/v1/admin/procurement/orders/{atomic_order_id}"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    let atomic_order_after_failure: Value = atomic_order_after_failure.json().await?;
    assert_eq!(atomic_order_after_failure["status"], "approved");
    assert!(
        atomic_order_after_failure["items"]
            .as_array()
            .is_some_and(|items| items.iter().all(|item| item["received_quantity"] == "0"))
    );
    assert_eq!(
        material_stock(&client, application_url, token, fixture.material_id).await?,
        "16"
    );
    assert_eq!(
        material_stock(&client, application_url, token, fixture.second_material_id).await?,
        "0"
    );
    let persisted_receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM procurement_receipts WHERE tenant_id = $1 AND purchase_order_id = $2",
    )
    .bind(fixture.tenant_id)
    .bind(Uuid::parse_str(atomic_order_id)?)
    .fetch_one(database)
    .await?;
    assert_eq!(persisted_receipts, 0);

    let corrupt_order_response = create_order(
        &client,
        application_url,
        token,
        supplier_id,
        fixture.second_material_id,
        "1",
    )
    .await?;
    let corrupt_order: Value = corrupt_order_response.json().await?;
    let corrupt_order_id = Uuid::parse_str(
        corrupt_order["id"]
            .as_str()
            .ok_or("purchase order response did not contain an id")?,
    )?;
    sqlx::query(
        "UPDATE procurement_purchase_orders SET subtotal = 2, total = 4 \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(fixture.tenant_id)
    .bind(corrupt_order_id)
    .execute(database)
    .await?;
    let corrupt_order_response = client
        .get(format!(
            "{application_url}/api/v1/admin/procurement/orders/{corrupt_order_id}"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    let corrupt_order_status = corrupt_order_response.status();
    sqlx::query(
        "UPDATE procurement_purchase_orders SET subtotal = 12.5, total = 14.5 \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(fixture.tenant_id)
    .bind(corrupt_order_id)
    .execute(database)
    .await?;
    if corrupt_order_status != StatusCode::SERVICE_UNAVAILABLE {
        return Err(format!(
            "expected inconsistent persisted subtotal to fail closed, got {corrupt_order_status}"
        )
        .into());
    }

    Ok(())
}

async fn create_order(
    client: &Client,
    application_url: &str,
    token: &str,
    supplier_id: &str,
    material_id: Uuid,
    quantity: &str,
) -> TestResult<reqwest::Response> {
    Ok(client
        .post(format!("{application_url}/api/v1/admin/procurement/orders"))
        .bearer_auth(token)
        .json(&json!({
            "supplier_id": supplier_id,
            "items": [{
                "material_id": material_id,
                "quantity": quantity,
                "unit_code": "unit",
                "unit_cost": "12.50"
            }],
            "freight": "2.00",
            "discount": "0.00",
            "additional_costs": "0.00"
        }))
        .send()
        .await?)
}

async fn login_and_select_tenant(
    client: &Client,
    application_url: &str,
    email: &str,
    password: &str,
    tenant_id: Uuid,
) -> TestResult<String> {
    let login = client
        .post(format!("{application_url}/api/v1/auth/login"))
        .json(&json!({"email": email, "password": password}))
        .send()
        .await?;
    assert_eq!(login.status(), StatusCode::OK);
    let login: Value = login.json().await?;
    let token = login["access_token"]
        .as_str()
        .ok_or("login response did not contain an access token")?
        .to_owned();
    let selection = client
        .put(format!("{application_url}/api/v1/identity/tenant"))
        .bearer_auth(&token)
        .json(&json!({"tenant_id": tenant_id}))
        .send()
        .await?;
    assert_eq!(selection.status(), StatusCode::OK);
    Ok(token)
}

async fn receive(
    client: &Client,
    application_url: &str,
    token: &str,
    order_id: &str,
    idempotency_key: Uuid,
    item_id: &str,
    quantity: &str,
) -> TestResult<reqwest::Response> {
    Ok(client
        .post(format!(
            "{application_url}/api/v1/admin/procurement/orders/{order_id}/receipts"
        ))
        .bearer_auth(token)
        .header("Idempotency-Key", idempotency_key.to_string())
        .json(&json!({
            "items": [{
                "purchase_order_item_id": item_id,
                "quantity": quantity
            }]
        }))
        .send()
        .await?)
}

async fn material_stock(
    client: &Client,
    application_url: &str,
    token: &str,
    material_id: Uuid,
) -> TestResult<String> {
    let response = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/materials/{material_id}/stock"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    Ok(response.json::<Value>().await?["quantity"]
        .as_str()
        .ok_or("material stock response did not contain a quantity")?
        .to_owned())
}

async fn count_material_movements(database: &PgPool, fixture: &Fixture) -> TestResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM inventory_material_stock_movements \
         WHERE tenant_id = $1 AND material_id = $2",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.material_id)
    .fetch_one(database)
    .await?)
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    let suffix = fixture.tenant_id.simple();
    let function_name = format!("procurement_fail_receipt_{suffix}");
    let trigger_name = format!("procurement_fail_receipt_trigger_{suffix}");
    sqlx::query(AssertSqlSafe(format!(
        "DROP TRIGGER IF EXISTS {trigger_name} ON inventory_material_stock_movements"
    )))
    .execute(database)
    .await?;
    sqlx::query(AssertSqlSafe(format!(
        "DROP FUNCTION IF EXISTS {function_name}()"
    )))
    .execute(database)
    .await?;
    sqlx::query("DELETE FROM auth_sessions WHERE user_id IN ($1, $2)")
        .bind(fixture.user_id)
        .bind(fixture.inventory_manager_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM procurement_receipts WHERE tenant_id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM procurement_purchase_orders WHERE tenant_id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM procurement_suppliers WHERE tenant_id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM inventory_material_stock_movements WHERE tenant_id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM inventory_material_stock_balances WHERE tenant_id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM materials_unit_conversions WHERE tenant_id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM materials WHERE tenant_id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM materials_categories WHERE tenant_id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM tenants WHERE id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM users WHERE id IN ($1, $2)")
        .bind(fixture.user_id)
        .bind(fixture.inventory_manager_id)
        .execute(database)
        .await?;
    Ok(())
}

/// Valorização do saldo existente: fonte, quantidade, custo, valor, origem e chave.
type OpeningValuationRow = (
    String,
    Decimal,
    Decimal,
    Decimal,
    Option<Uuid>,
    Option<Uuid>,
);
