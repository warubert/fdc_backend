use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{env, error::Error};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

struct Fixture {
    tenant_id: Uuid,
    foreign_tenant_id: Uuid,
    owner_id: Uuid,
    auditor_id: Uuid,
    customer_manager_id: Uuid,
    foreign_owner_id: Uuid,
    owner_email: String,
    auditor_email: String,
    customer_manager_email: String,
    foreign_owner_email: String,
    catalog_category_id: Uuid,
    variant_id: Uuid,
    second_variant_id: Uuid,
    material_id: Uuid,
    second_material_id: Uuid,
    supplier_id: Uuid,
    order_id: Uuid,
    second_order_id: Uuid,
    partially_received_order_id: Uuid,
}

impl Fixture {
    fn new() -> Self {
        let suffix = Uuid::new_v4();
        Self {
            tenant_id: Uuid::new_v4(),
            foreign_tenant_id: Uuid::new_v4(),
            owner_id: Uuid::new_v4(),
            auditor_id: Uuid::new_v4(),
            customer_manager_id: Uuid::new_v4(),
            foreign_owner_id: Uuid::new_v4(),
            owner_email: format!("cycle11-owner-{suffix}@example.test"),
            auditor_email: format!("cycle11-auditor-{suffix}@example.test"),
            customer_manager_email: format!("cycle11-customer-{suffix}@example.test"),
            foreign_owner_email: format!("cycle11-foreign-{suffix}@example.test"),
            catalog_category_id: Uuid::new_v4(),
            variant_id: Uuid::new_v4(),
            second_variant_id: Uuid::new_v4(),
            material_id: Uuid::new_v4(),
            second_material_id: Uuid::new_v4(),
            supplier_id: Uuid::new_v4(),
            order_id: Uuid::new_v4(),
            second_order_id: Uuid::new_v4(),
            partially_received_order_id: Uuid::new_v4(),
        }
    }
}

#[tokio::test]
async fn operational_queries_are_authorized_tenant_scoped_and_paginated() {
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|error| panic!("test database migrations must apply: {error}"));
    let fixture = Fixture::new();
    if let Err(error) = insert_fixture(&database, &fixture).await {
        cleanup_fixture(&database, &fixture)
            .await
            .unwrap_or_else(|cleanup_error| {
                panic!("cycle 11 fixture setup failed: {error}; cleanup failed: {cleanup_error}")
            });
        panic!("cycle 11 fixture must be inserted: {error}");
    }

    let result = run_server(&database, &fixture).await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("cycle 11 fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("cycle 11 HTTP flow failed: {error}"));
}

async fn run_server(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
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
        "INSERT INTO tenants (id, name, slug) \
         VALUES ($1, 'Cycle 11', $2), ($3, 'Cycle 11 Foreign', $4)",
    )
    .bind(fixture.tenant_id)
    .bind(format!("cycle11-{}", fixture.tenant_id))
    .bind(fixture.foreign_tenant_id)
    .bind(format!("cycle11-{}", fixture.foreign_tenant_id))
    .execute(database)
    .await?;

    let password_hash = Argon2::default()
        .hash_password(b"cycle11-test-password-123")?
        .to_string();
    for (user_id, email) in [
        (fixture.owner_id, &fixture.owner_email),
        (fixture.auditor_id, &fixture.auditor_email),
        (fixture.customer_manager_id, &fixture.customer_manager_email),
        (fixture.foreign_owner_id, &fixture.foreign_owner_email),
    ] {
        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
            .bind(user_id)
            .bind(email)
            .bind(&password_hash)
            .execute(database)
            .await?;
    }
    sqlx::query(
        "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
         VALUES ($1, $2, TRUE, 'owner'), ($3, $2, FALSE, 'auditor'), \
                ($4, $2, FALSE, 'customer_manager'), ($5, $6, TRUE, 'owner')",
    )
    .bind(fixture.owner_id)
    .bind(fixture.tenant_id)
    .bind(fixture.auditor_id)
    .bind(fixture.customer_manager_id)
    .bind(fixture.foreign_owner_id)
    .bind(fixture.foreign_tenant_id)
    .execute(database)
    .await?;

    sqlx::query(
        "INSERT INTO catalog_categories (id, tenant_id, name, slug) \
         VALUES ($1, $2, 'Cycle 11 category', $3)",
    )
    .bind(fixture.catalog_category_id)
    .bind(fixture.tenant_id)
    .bind(format!("cycle11-category-{}", fixture.tenant_id))
    .execute(database)
    .await?;
    let product_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO catalog_products (id, tenant_id, name, slug, status) \
         VALUES ($1, $2, 'Cycle 11 product', $3, 'active')",
    )
    .bind(product_id)
    .bind(fixture.tenant_id)
    .bind(format!("cycle11-product-{}", fixture.tenant_id))
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO catalog_products (id, tenant_id, name, slug, status) \
         VALUES ($1, $2, 'Cycle 11 draft', $3, 'draft')",
    )
    .bind(Uuid::new_v4())
    .bind(fixture.tenant_id)
    .bind(format!("cycle11-draft-{}", fixture.tenant_id))
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) \
         VALUES ($1, $2, $3, $4, '')",
    )
    .bind(fixture.variant_id)
    .bind(fixture.tenant_id)
    .bind(product_id)
    .bind(format!("C11-{}", fixture.tenant_id))
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) \
         VALUES ($1, $2, $3, $4, 'second')",
    )
    .bind(fixture.second_variant_id)
    .bind(fixture.tenant_id)
    .bind(product_id)
    .bind(format!("C11B-{}", fixture.tenant_id))
    .execute(database)
    .await?;

    let location_id: Uuid =
        sqlx::query_scalar("SELECT id FROM inventory_locations WHERE tenant_id = $1")
            .bind(fixture.tenant_id)
            .fetch_one(database)
            .await?;
    sqlx::query(
        "INSERT INTO inventory_stock_balances (tenant_id, location_id, variant_id, quantity) \
         VALUES ($1, $2, $3, 2)",
    )
    .bind(fixture.tenant_id)
    .bind(location_id)
    .bind(fixture.variant_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO inventory_stock_balances (tenant_id, location_id, variant_id, quantity) \
         VALUES ($1, $2, $3, 1)",
    )
    .bind(fixture.tenant_id)
    .bind(location_id)
    .bind(fixture.second_variant_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO inventory_variant_low_stock_thresholds \
         (tenant_id, variant_id, threshold_quantity, is_low_stock) VALUES ($1, $2, 3, TRUE)",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.second_variant_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO inventory_variant_low_stock_thresholds \
         (tenant_id, variant_id, threshold_quantity, is_low_stock) VALUES ($1, $2, 3, TRUE)",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.variant_id)
    .execute(database)
    .await?;

    let category_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO materials_categories (id, tenant_id, name) \
         VALUES ($1, $2, 'Cycle 11 materials')",
    )
    .bind(category_id)
    .bind(fixture.tenant_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO materials \
         (id, tenant_id, category_id, name, base_unit_code, unit_dimension) \
         VALUES ($1, $2, $3, 'Cycle 11 material', 'kg', 'mass')",
    )
    .bind(fixture.material_id)
    .bind(fixture.tenant_id)
    .bind(category_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO inventory_material_stock_balances \
         (tenant_id, location_id, material_id, quantity) VALUES ($1, $2, $3, 1.5)",
    )
    .bind(fixture.tenant_id)
    .bind(location_id)
    .bind(fixture.material_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO materials \
         (id, tenant_id, category_id, name, status, base_unit_code, unit_dimension) \
         VALUES ($1, $2, $3, 'Cycle 11 material B', 'inactive', 'kg', 'mass')",
    )
    .bind(fixture.second_material_id)
    .bind(fixture.tenant_id)
    .bind(category_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO inventory_material_low_stock_thresholds \
         (tenant_id, material_id, threshold_quantity, is_low_stock) \
         VALUES ($1, $2, 2, TRUE)",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.material_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO inventory_material_stock_balances \
         (tenant_id, location_id, material_id, quantity) VALUES ($1, $2, $3, 1)",
    )
    .bind(fixture.tenant_id)
    .bind(location_id)
    .bind(fixture.second_material_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO inventory_material_low_stock_thresholds \
         (tenant_id, material_id, threshold_quantity, is_low_stock) \
         VALUES ($1, $2, 2, TRUE)",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.second_material_id)
    .execute(database)
    .await?;

    sqlx::query(
        "INSERT INTO procurement_suppliers (id, tenant_id, name) \
         VALUES ($1, $2, 'Cycle 11 supplier')",
    )
    .bind(fixture.supplier_id)
    .bind(fixture.tenant_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO procurement_purchase_orders \
         (id, tenant_id, supplier_id, status, subtotal, freight, discount, additional_costs, \
          total, created_by, approved_by, approved_at) \
         VALUES ($1, $2, $3, 'approved', 20, 0, 0, 0, 20, $4, $4, now())",
    )
    .bind(fixture.order_id)
    .bind(fixture.tenant_id)
    .bind(fixture.supplier_id)
    .bind(fixture.owner_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO procurement_purchase_orders \
         (id, tenant_id, supplier_id, status, subtotal, freight, discount, additional_costs, \
          total, created_by, approved_by, approved_at) \
         VALUES ($1, $2, $3, 'approved', 12, 0, 0, 0, 12, $4, $4, now())",
    )
    .bind(fixture.second_order_id)
    .bind(fixture.tenant_id)
    .bind(fixture.supplier_id)
    .bind(fixture.owner_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO procurement_purchase_orders \
         (id, tenant_id, supplier_id, status, subtotal, freight, discount, additional_costs, \
          total, created_by, approved_by, approved_at, created_at) \
         VALUES ($1, $2, $3, 'partially_received', 16, 0, 0, 0, 16, $4, $4, now(), \
                 now() - interval '1 hour')",
    )
    .bind(fixture.partially_received_order_id)
    .bind(fixture.tenant_id)
    .bind(fixture.supplier_id)
    .bind(fixture.owner_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO procurement_purchase_order_items \
         (tenant_id, purchase_order_id, material_id, unit_code, ordered_quantity, unit_cost) \
         VALUES ($1, $2, $3, 'kg', 3, 4)",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.second_order_id)
    .bind(fixture.material_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO procurement_purchase_order_items \
         (tenant_id, purchase_order_id, material_id, unit_code, ordered_quantity, unit_cost) \
         VALUES ($1, $2, $3, 'kg', 5, 4)",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.order_id)
    .bind(fixture.material_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO procurement_purchase_order_items \
         (tenant_id, purchase_order_id, material_id, unit_code, ordered_quantity, \
          received_quantity, unit_cost) VALUES ($1, $2, $3, 'kg', 4, 1, 4)",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.partially_received_order_id)
    .bind(fixture.material_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO audit_events \
         (tenant_id, actor_user_id, action, entity_type, entity_id, reason) \
         VALUES ($1, $2, 'inventory.variant_threshold.updated', \
                 'variant_stock_threshold', $3, 'private@example.test secret-value')",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.owner_id)
    .bind(fixture.variant_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO audit_events \
         (tenant_id, actor_user_id, action, entity_type, entity_id, reason) \
         VALUES ($1, $2, 'inventory.variant_threshold.updated', \
                 'variant_stock_threshold', $3, 'foreign tenant private reason')",
    )
    .bind(fixture.foreign_tenant_id)
    .bind(fixture.foreign_owner_id)
    .bind(Uuid::new_v4())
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
    let owner_token = login(
        &client,
        application_url,
        &fixture.owner_email,
        fixture.tenant_id,
    )
    .await?;
    let auditor_token = login(
        &client,
        application_url,
        &fixture.auditor_email,
        fixture.tenant_id,
    )
    .await?;
    let customer_manager_token = login(
        &client,
        application_url,
        &fixture.customer_manager_email,
        fixture.tenant_id,
    )
    .await?;
    let foreign_token = login(
        &client,
        application_url,
        &fixture.foreign_owner_email,
        fixture.foreign_tenant_id,
    )
    .await?;

    let units_url = format!("{application_url}/api/v1/admin/materials/units");
    let unauthenticated_units = client.get(&units_url).send().await?;
    assert_eq!(unauthenticated_units.status(), StatusCode::UNAUTHORIZED);
    let mut unit_catalogs = Vec::new();
    for token in [&owner_token, &foreign_token] {
        let response = client.get(&units_url).bearer_auth(token).send().await?;
        assert_eq!(response.status(), StatusCode::OK);
        unit_catalogs.push(response.json::<Value>().await?);
    }
    assert!(
        unit_catalogs[0]
            .as_array()
            .is_some_and(|units| !units.is_empty())
    );
    assert_eq!(unit_catalogs[0], unit_catalogs[1]);

    verify_cross_tenant_resource_matrix(
        &client,
        application_url,
        database,
        fixture,
        &foreign_token,
    )
    .await?;

    let draft_products = client
        .get(format!(
            "{application_url}/api/v1/admin/catalog/products?status=draft"
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    assert_eq!(draft_products.status(), StatusCode::OK);
    let draft_products: Vec<Value> = draft_products.json().await?;
    assert_eq!(draft_products.len(), 1);
    assert_eq!(draft_products[0]["status"], "draft");

    let inactive_materials = client
        .get(format!(
            "{application_url}/api/v1/admin/materials?status=inactive"
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    assert_eq!(inactive_materials.status(), StatusCode::OK);
    let inactive_materials: Vec<Value> = inactive_materials.json().await?;
    assert_eq!(inactive_materials.len(), 1);
    assert_eq!(
        inactive_materials[0]["id"],
        fixture.second_material_id.to_string()
    );

    let unauthenticated = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/low-stock/variants"
        ))
        .send()
        .await?;
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

    let variants = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/low-stock/variants?limit=1"
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    assert_eq!(variants.status(), StatusCode::OK);
    let variants: Vec<Value> = variants.json().await?;
    assert_eq!(variants.len(), 1);
    assert_eq!(variants[0]["threshold"], 3);
    let first_variant_id = variants[0]["variant_id"]
        .as_str()
        .ok_or("variant query response must contain a UUID")?;
    let next_variants = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/low-stock/variants?limit=1&offset=1"
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    assert_eq!(next_variants.status(), StatusCode::OK);
    let next_variants: Vec<Value> = next_variants.json().await?;
    assert_eq!(next_variants.len(), 1);
    assert_ne!(
        first_variant_id,
        next_variants[0]["variant_id"]
            .as_str()
            .ok_or("variant query response must contain a UUID")?
    );
    assert!(matches!(
        Uuid::parse_str(first_variant_id)?,
        id if id == fixture.variant_id || id == fixture.second_variant_id
    ));

    let materials = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/low-stock/materials?limit=1"
        ))
        .bearer_auth(&auditor_token)
        .send()
        .await?;
    assert_eq!(materials.status(), StatusCode::OK);
    let materials: Vec<Value> = materials.json().await?;
    assert_eq!(materials.len(), 1);
    assert_eq!(materials[0]["threshold"], "2");
    let first_material_id = materials[0]["material_id"]
        .as_str()
        .ok_or("material query response must contain a UUID")?;
    let next_materials = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/low-stock/materials?limit=1&offset=1"
        ))
        .bearer_auth(&auditor_token)
        .send()
        .await?;
    assert_eq!(next_materials.status(), StatusCode::OK);
    let next_materials: Vec<Value> = next_materials.json().await?;
    assert_eq!(next_materials.len(), 1);
    assert_ne!(
        first_material_id,
        next_materials[0]["material_id"]
            .as_str()
            .ok_or("material query response must contain a UUID")?
    );
    assert!(matches!(
        Uuid::parse_str(first_material_id)?,
        id if id == fixture.material_id || id == fixture.second_material_id
    ));
    let expected_quantity = if first_material_id == fixture.material_id.to_string() {
        "1.5"
    } else {
        "1"
    };
    assert_eq!(materials[0]["quantity"], expected_quantity);

    let pending = client
        .get(format!(
            "{application_url}/api/v1/admin/procurement/orders/pending?limit=1&supplier_id={}&material_id={}",
            fixture.supplier_id, fixture.material_id
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    assert_eq!(pending.status(), StatusCode::OK);
    let pending: Vec<Value> = pending.json().await?;
    assert_eq!(pending.len(), 1);
    let first_order_id = pending[0]["id"]
        .as_str()
        .ok_or("pending order response must contain a UUID")?;
    let next_pending = client
        .get(format!(
            "{application_url}/api/v1/admin/procurement/orders/pending?limit=1&offset=1&supplier_id={}&material_id={}",
            fixture.supplier_id, fixture.material_id
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    assert_eq!(next_pending.status(), StatusCode::OK);
    let next_pending: Vec<Value> = next_pending.json().await?;
    assert_eq!(next_pending.len(), 1);
    assert_ne!(
        first_order_id,
        next_pending[0]["id"]
            .as_str()
            .ok_or("pending order response must contain a UUID")?
    );
    for order in pending.iter().chain(next_pending.iter()) {
        assert_eq!(order["status"], "approved");
        assert!(
            [fixture.order_id, fixture.second_order_id].contains(&Uuid::parse_str(
                order["id"].as_str().ok_or("order id missing")?
            )?)
        );
    }
    let partially_received = client
        .get(format!(
            "{application_url}/api/v1/admin/procurement/orders/pending?limit=1&offset=2&supplier_id={}&material_id={}",
            fixture.supplier_id, fixture.material_id
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    assert_eq!(partially_received.status(), StatusCode::OK);
    let partially_received: Vec<Value> = partially_received.json().await?;
    assert_eq!(partially_received.len(), 1);
    assert_eq!(
        partially_received[0]["id"],
        fixture.partially_received_order_id.to_string()
    );
    assert_eq!(partially_received[0]["status"], "partially_received");

    for query in [
        format!("supplier_id={}", Uuid::new_v4()),
        format!("material_id={}", Uuid::new_v4()),
    ] {
        let no_pending_orders = client
            .get(format!(
                "{application_url}/api/v1/admin/procurement/orders/pending?{query}"
            ))
            .bearer_auth(&owner_token)
            .send()
            .await?;
        assert_eq!(no_pending_orders.status(), StatusCode::OK);
        let no_pending_orders: Vec<Value> = no_pending_orders.json().await?;
        assert!(no_pending_orders.is_empty());
    }

    let audit = client
        .get(format!(
            "{application_url}/api/v1/admin/audit/events?limit=10&action=inventory.variant_threshold.updated&entity_type=variant_stock_threshold"
        ))
        .bearer_auth(&auditor_token)
        .send()
        .await?;
    assert_eq!(audit.status(), StatusCode::OK);
    let audit: Vec<Value> = audit.json().await?;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0]["actor_user_id"], fixture.owner_id.to_string());
    assert_eq!(audit[0]["entity_id"], fixture.variant_id.to_string());
    assert!(audit[0].get("reason").is_none());
    assert!(audit[0].get("private@example.test").is_none());

    let foreign_audit = client
        .get(format!(
            "{application_url}/api/v1/admin/audit/events?limit=10&action=inventory.variant_threshold.updated&entity_type=variant_stock_threshold"
        ))
        .bearer_auth(&foreign_token)
        .send()
        .await?;
    assert_eq!(foreign_audit.status(), StatusCode::OK);
    let foreign_audit: Vec<Value> = foreign_audit.json().await?;
    assert_eq!(foreign_audit.len(), 1);
    assert_eq!(
        foreign_audit[0]["actor_user_id"],
        fixture.foreign_owner_id.to_string()
    );
    assert!(foreign_audit[0].get("reason").is_none());

    let forbidden_audit = client
        .get(format!("{application_url}/api/v1/admin/audit/events"))
        .bearer_auth(&customer_manager_token)
        .send()
        .await?;
    assert_eq!(forbidden_audit.status(), StatusCode::FORBIDDEN);

    let product_id: Uuid = sqlx::query_scalar(
        "SELECT product_id FROM catalog_variants WHERE tenant_id = $1 AND id = $2",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.variant_id)
    .fetch_one(database)
    .await?;
    let forbidden_product = client
        .get(format!(
            "{application_url}/api/v1/admin/catalog/products/{product_id}"
        ))
        .bearer_auth(&customer_manager_token)
        .send()
        .await?;
    assert_eq!(forbidden_product.status(), StatusCode::FORBIDDEN);
    let forbidden_product_categories = client
        .get(format!(
            "{application_url}/api/v1/admin/catalog/products/{product_id}/categories"
        ))
        .bearer_auth(&customer_manager_token)
        .send()
        .await?;
    assert_eq!(forbidden_product_categories.status(), StatusCode::FORBIDDEN);
    let forbidden_product_categories: Value = forbidden_product_categories.json().await?;
    assert_eq!(forbidden_product_categories["error"]["code"], "forbidden");
    let auditor_product_categories = client
        .get(format!(
            "{application_url}/api/v1/admin/catalog/products/{product_id}/categories"
        ))
        .bearer_auth(&auditor_token)
        .send()
        .await?;
    assert_eq!(auditor_product_categories.status(), StatusCode::OK);

    let foreign_low_stock = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/low-stock/variants"
        ))
        .bearer_auth(&foreign_token)
        .send()
        .await?;
    assert_eq!(foreign_low_stock.status(), StatusCode::OK);
    let foreign_low_stock: Vec<Value> = foreign_low_stock.json().await?;
    assert!(foreign_low_stock.is_empty());

    let foreign_pending = client
        .get(format!(
            "{application_url}/api/v1/admin/procurement/orders/pending"
        ))
        .bearer_auth(&foreign_token)
        .send()
        .await?;
    assert_eq!(foreign_pending.status(), StatusCode::OK);
    let foreign_pending: Vec<Value> = foreign_pending.json().await?;
    assert!(foreign_pending.is_empty());

    let invalid_audit_filter = client
        .get(format!(
            "{application_url}/api/v1/admin/audit/events?action=unknown.event"
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    assert_eq!(
        invalid_audit_filter.status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );

    for index_name in [
        "catalog_products_tenant_status_created_idx",
        "inventory_variant_low_stock_tenant_idx",
        "inventory_material_low_stock_tenant_idx",
        "procurement_orders_tenant_status_time_idx",
        "procurement_order_items_tenant_material_idx",
        "audit_events_tenant_occurred_idx",
    ] {
        let index_exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_indexes \
             WHERE schemaname = current_schema() AND indexname = $1)",
        )
        .bind(index_name)
        .fetch_one(database)
        .await?;
        assert!(index_exists, "expected supporting index {index_name}");
    }
    verify_populated_nested_histories(
        &client,
        application_url,
        database,
        fixture,
        &owner_token,
        &foreign_token,
    )
    .await?;
    Ok(())
}

async fn verify_populated_nested_histories(
    client: &Client,
    application_url: &str,
    database: &PgPool,
    fixture: &Fixture,
    owner_token: &str,
    foreign_token: &str,
) -> TestResult<()> {
    let item_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM procurement_purchase_order_items WHERE tenant_id = $1 AND purchase_order_id = $2",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.order_id)
    .fetch_one(database)
    .await?;
    let cases = [
        (
            format!(
                "/api/v1/admin/inventory/variants/{}/movements",
                fixture.variant_id
            ),
            format!(
                "/api/v1/admin/inventory/variants/{}/movements",
                Uuid::new_v4()
            ),
            json!({"movement_type":"inbound","quantity":1,"reason":"opening_stock"}),
        ),
        (
            format!(
                "/api/v1/admin/inventory/materials/{}/movements",
                fixture.material_id
            ),
            format!(
                "/api/v1/admin/inventory/materials/{}/movements",
                Uuid::new_v4()
            ),
            json!({"movement_type":"inbound","quantity":"1","unit_code":"kg","reason":"opening_stock"}),
        ),
        (
            format!(
                "/api/v1/admin/procurement/orders/{}/receipts",
                fixture.order_id
            ),
            format!(
                "/api/v1/admin/procurement/orders/{}/receipts",
                Uuid::new_v4()
            ),
            json!({"items":[{"purchase_order_item_id":item_id,"quantity":"1"}]}),
        ),
    ];
    for (path, missing_path, body) in cases {
        let response = client
            .post(format!("{application_url}{path}"))
            .bearer_auth(owner_token)
            .header("idempotency-key", Uuid::new_v4().to_string())
            .json(&body)
            .send()
            .await?;
        assert_eq!(response.status(), StatusCode::CREATED, "seed {path}");
        let response = client
            .get(format!("{application_url}{path}"))
            .bearer_auth(owner_token)
            .send()
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!response.json::<Vec<Value>>().await?.is_empty(), "{path}");
        let mut responses = Vec::new();
        for requested_path in [&path, &missing_path] {
            let response = client
                .get(format!("{application_url}{requested_path}"))
                .bearer_auth(foreign_token)
                .send()
                .await?;
            responses.push((response.status(), response.text().await?));
        }
        assert_eq!(responses[0], responses[1], "{path}");
        assert!(
            responses[0].0 == StatusCode::NOT_FOUND
                || (responses[0].0 == StatusCode::OK && responses[0].1 == "[]"),
            "{path}: {:?}",
            responses[0]
        );
    }
    Ok(())
}

async fn verify_cross_tenant_resource_matrix(
    client: &Client,
    application_url: &str,
    database: &PgPool,
    fixture: &Fixture,
    token: &str,
) -> TestResult<()> {
    let product_id: Uuid = sqlx::query_scalar(
        "SELECT product_id FROM catalog_variants WHERE tenant_id = $1 AND id = $2",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.variant_id)
    .fetch_one(database)
    .await?;
    let category_id: Uuid =
        sqlx::query_scalar("SELECT category_id FROM materials WHERE tenant_id = $1 AND id = $2")
            .bind(fixture.tenant_id)
            .bind(fixture.material_id)
            .fetch_one(database)
            .await?;
    let missing = Uuid::new_v4();
    let item_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM procurement_purchase_order_items WHERE tenant_id = $1 AND purchase_order_id = $2",
    )
    .bind(fixture.tenant_id)
    .bind(fixture.order_id)
    .fetch_one(database)
    .await?;
    let before = protected_fixture_snapshot(database, fixture, product_id).await?;
    let cases = vec![
        (
            "GET",
            "/api/v1/admin/catalog/products/{id}".to_owned(),
            product_id,
            json!({}),
        ),
        (
            "PUT",
            "/api/v1/admin/catalog/products/{id}".to_owned(),
            product_id,
            json!({"name":"Attempt"}),
        ),
        (
            "POST",
            "/api/v1/admin/catalog/products/{id}/activate".to_owned(),
            product_id,
            json!({}),
        ),
        (
            "POST",
            "/api/v1/admin/catalog/products/{id}/archive".to_owned(),
            product_id,
            json!({}),
        ),
        (
            "GET",
            "/api/v1/admin/catalog/products/{id}/categories".to_owned(),
            product_id,
            json!({}),
        ),
        (
            "PUT",
            "/api/v1/admin/catalog/products/{id}/categories".to_owned(),
            product_id,
            json!({"category_ids":[]}),
        ),
        (
            "GET",
            "/api/v1/admin/catalog/products/{id}/variants".to_owned(),
            product_id,
            json!({}),
        ),
        (
            "POST",
            "/api/v1/admin/catalog/products/{id}/variants".to_owned(),
            product_id,
            json!({"sku":"CROSS-TEST","options":[]}),
        ),
        (
            "PUT",
            format!(
                "/api/v1/admin/catalog/products/{{id}}/variants/{}",
                fixture.variant_id
            ),
            product_id,
            json!({"sku":"CROSS-TEST","options":[]}),
        ),
        (
            "POST",
            "/api/v1/admin/catalog/variants/{id}/archive".to_owned(),
            fixture.variant_id,
            json!({}),
        ),
        (
            "GET",
            "/api/v1/admin/catalog/variants/{id}/price".to_owned(),
            fixture.variant_id,
            json!({}),
        ),
        (
            "PUT",
            "/api/v1/admin/catalog/variants/{id}/price".to_owned(),
            fixture.variant_id,
            json!({"amount":"10.00"}),
        ),
        (
            "PUT",
            "/api/v1/admin/catalog/categories/{id}".to_owned(),
            fixture.catalog_category_id,
            json!({"name":"Attempt","parent_category_id":null}),
        ),
        (
            "DELETE",
            "/api/v1/admin/catalog/categories/{id}".to_owned(),
            fixture.catalog_category_id,
            json!({}),
        ),
        (
            "GET",
            "/api/v1/admin/inventory/variants/{id}/stock".to_owned(),
            fixture.variant_id,
            json!({}),
        ),
        (
            "GET",
            "/api/v1/admin/inventory/variants/{id}/movements".to_owned(),
            fixture.variant_id,
            json!({}),
        ),
        (
            "POST",
            "/api/v1/admin/inventory/variants/{id}/movements".to_owned(),
            fixture.variant_id,
            json!({"movement_type":"inbound","quantity":1,"reason":"opening_stock"}),
        ),
        (
            "GET",
            "/api/v1/admin/inventory/variants/{id}/low-stock-threshold".to_owned(),
            fixture.variant_id,
            json!({}),
        ),
        (
            "PUT",
            "/api/v1/admin/inventory/variants/{id}/low-stock-threshold".to_owned(),
            fixture.variant_id,
            json!({"threshold":"1"}),
        ),
        (
            "DELETE",
            "/api/v1/admin/inventory/variants/{id}/low-stock-threshold".to_owned(),
            fixture.variant_id,
            json!({}),
        ),
        (
            "PUT",
            "/api/v1/admin/materials/categories/{id}".to_owned(),
            category_id,
            json!({"name":"Attempt"}),
        ),
        (
            "DELETE",
            "/api/v1/admin/materials/categories/{id}".to_owned(),
            category_id,
            json!({}),
        ),
        (
            "GET",
            "/api/v1/admin/materials/{id}".to_owned(),
            fixture.material_id,
            json!({}),
        ),
        (
            "PUT",
            "/api/v1/admin/materials/{id}".to_owned(),
            fixture.material_id,
            json!({"name":"Attempt","category_id":category_id}),
        ),
        (
            "PUT",
            "/api/v1/admin/materials/{id}/status".to_owned(),
            fixture.material_id,
            json!({"status":"inactive"}),
        ),
        (
            "GET",
            "/api/v1/admin/materials/{id}/conversions".to_owned(),
            fixture.material_id,
            json!({}),
        ),
        (
            "POST",
            "/api/v1/admin/materials/{id}/conversions".to_owned(),
            fixture.material_id,
            json!({"unit_code":"g"}),
        ),
        (
            "DELETE",
            "/api/v1/admin/materials/{id}/conversions/g".to_owned(),
            fixture.material_id,
            json!({}),
        ),
        (
            "GET",
            "/api/v1/admin/inventory/materials/{id}/stock".to_owned(),
            fixture.material_id,
            json!({}),
        ),
        (
            "GET",
            "/api/v1/admin/inventory/materials/{id}/movements".to_owned(),
            fixture.material_id,
            json!({}),
        ),
        (
            "POST",
            "/api/v1/admin/inventory/materials/{id}/movements".to_owned(),
            fixture.material_id,
            json!({"movement_type":"inbound","quantity":"1","unit_code":"kg","reason":"opening_stock"}),
        ),
        (
            "GET",
            "/api/v1/admin/inventory/materials/{id}/low-stock-threshold".to_owned(),
            fixture.material_id,
            json!({}),
        ),
        (
            "PUT",
            "/api/v1/admin/inventory/materials/{id}/low-stock-threshold".to_owned(),
            fixture.material_id,
            json!({"threshold":"1"}),
        ),
        (
            "DELETE",
            "/api/v1/admin/inventory/materials/{id}/low-stock-threshold".to_owned(),
            fixture.material_id,
            json!({}),
        ),
        (
            "GET",
            "/api/v1/admin/inventory/variants/{id}/valuation".to_owned(),
            fixture.variant_id,
            json!({}),
        ),
        (
            "GET",
            "/api/v1/admin/inventory/variants/{id}/valuation/entries".to_owned(),
            fixture.variant_id,
            json!({}),
        ),
        (
            "POST",
            "/api/v1/admin/inventory/variants/{id}/opening-valuation".to_owned(),
            fixture.variant_id,
            json!({"unit_cost":"1.00"}),
        ),
        (
            "POST",
            "/api/v1/admin/inventory/variants/{id}/revaluations".to_owned(),
            fixture.variant_id,
            json!({"stock_value":"1.00","reason":"Cross-tenant attempt"}),
        ),
        (
            "GET",
            "/api/v1/admin/inventory/materials/{id}/valuation".to_owned(),
            fixture.material_id,
            json!({}),
        ),
        (
            "GET",
            "/api/v1/admin/inventory/materials/{id}/valuation/entries".to_owned(),
            fixture.material_id,
            json!({}),
        ),
        (
            "POST",
            "/api/v1/admin/inventory/materials/{id}/opening-valuation".to_owned(),
            fixture.material_id,
            json!({"unit_cost":"1.00"}),
        ),
        (
            "POST",
            "/api/v1/admin/inventory/materials/{id}/revaluations".to_owned(),
            fixture.material_id,
            json!({"stock_value":"1.00","reason":"Cross-tenant attempt"}),
        ),
        (
            "GET",
            "/api/v1/admin/procurement/suppliers/{id}".to_owned(),
            fixture.supplier_id,
            json!({}),
        ),
        (
            "PUT",
            "/api/v1/admin/procurement/suppliers/{id}".to_owned(),
            fixture.supplier_id,
            json!({"name":"Attempt"}),
        ),
        (
            "PUT",
            "/api/v1/admin/procurement/suppliers/{id}/status".to_owned(),
            fixture.supplier_id,
            json!({"status":"inactive"}),
        ),
        (
            "GET",
            "/api/v1/admin/procurement/orders/{id}".to_owned(),
            fixture.order_id,
            json!({}),
        ),
        (
            "POST",
            "/api/v1/admin/procurement/orders/{id}/approve".to_owned(),
            fixture.order_id,
            json!({}),
        ),
        (
            "GET",
            "/api/v1/admin/procurement/orders/{id}/receipts".to_owned(),
            fixture.order_id,
            json!({}),
        ),
        (
            "POST",
            "/api/v1/admin/procurement/orders/{id}/receipts".to_owned(),
            fixture.order_id,
            json!({"items":[{"purchase_order_item_id":item_id,"quantity":"1"}]}),
        ),
        (
            "POST",
            "/api/v1/admin/procurement/orders/{id}/cancel".to_owned(),
            fixture.order_id,
            json!({"reason":"Attempt"}),
        ),
        (
            "PUT",
            "/api/v1/identity/team/{id}/role".to_owned(),
            fixture.owner_id,
            json!({"role":"auditor"}),
        ),
    ];

    for (method, pattern, foreign_id, body) in cases {
        let method = reqwest::Method::from_bytes(method.as_bytes())?;
        let key = Uuid::new_v4().to_string();
        let mut responses = Vec::new();
        for id in [foreign_id, missing] {
            let path = pattern.replace("{id}", &id.to_string());
            let response = client
                .request(method.clone(), format!("{application_url}{path}"))
                .bearer_auth(token)
                .header("idempotency-key", &key)
                .json(&body)
                .send()
                .await?;
            let status = response.status();
            let text = response.text().await?;
            responses.push((status, text));
        }
        assert_eq!(responses[0], responses[1], "{method} {pattern}");
        assert!(
            responses[0].0 == StatusCode::NOT_FOUND
                || (pattern == "/api/v1/identity/team/{id}/role"
                    && responses[0].0 == StatusCode::FORBIDDEN)
                || (method == reqwest::Method::GET
                    && responses[0].0 == StatusCode::OK
                    && responses[0].1 == "[]"
                    && (pattern.ends_with("/variants")
                        || pattern.ends_with("/movements")
                        || pattern.ends_with("/receipts"))),
            "unexpected response for foreign resource: {method} {pattern}: {:?}",
            responses[0]
        );
    }
    for path in [
        "/api/v1/admin/catalog/products",
        "/api/v1/admin/catalog/categories",
        "/api/v1/admin/materials",
        "/api/v1/admin/materials/categories",
        "/api/v1/admin/inventory/low-stock/variants",
        "/api/v1/admin/inventory/low-stock/materials",
        "/api/v1/admin/inventory/valuation",
        "/api/v1/admin/procurement/suppliers",
        "/api/v1/admin/procurement/orders",
        "/api/v1/admin/procurement/orders/pending",
        "/api/v1/admin/audit/events",
        "/api/v1/identity/team",
    ] {
        let response = client
            .get(format!(
                "{application_url}{path}?tenant_id={}",
                fixture.tenant_id
            ))
            .bearer_auth(token)
            .send()
            .await?;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let body = response.text().await?;
        for id in [
            product_id,
            fixture.catalog_category_id,
            fixture.material_id,
            category_id,
            fixture.variant_id,
            fixture.supplier_id,
            fixture.order_id,
            fixture.owner_id,
        ] {
            assert!(!body.contains(&id.to_string()), "{path} leaked {id}");
        }
    }

    let foreign_category = create_matrix_fixture(
        client,
        application_url,
        token,
        "/api/v1/admin/materials/categories",
        json!({"name":"Matrix material category","tenant_id":fixture.tenant_id}),
    )
    .await?;
    let foreign_category_id = foreign_category["id"]
        .as_str()
        .ok_or("category ID missing")?;
    let foreign_material = create_matrix_fixture(
        client, application_url, token, "/api/v1/admin/materials",
        json!({"name":"Matrix material","category_id":foreign_category_id,"base_unit":"kg","tenant_id":fixture.tenant_id}),
    ).await?;
    let foreign_material_id = foreign_material["material"]["id"]
        .as_str()
        .ok_or("material ID missing")?;
    let foreign_supplier = create_matrix_fixture(
        client,
        application_url,
        token,
        "/api/v1/admin/procurement/suppliers",
        json!({"name":"Matrix supplier","tenant_id":fixture.tenant_id}),
    )
    .await?;
    let foreign_supplier_id = foreign_supplier["id"]
        .as_str()
        .ok_or("supplier ID missing")?;
    let foreign_product = create_matrix_fixture(
        client,
        application_url,
        token,
        "/api/v1/admin/catalog/products",
        json!({"name":"Matrix product","tenant_id":fixture.tenant_id}),
    )
    .await?;
    let foreign_product_id = foreign_product["id"].as_str().ok_or("product ID missing")?;
    let foreign_variant = create_matrix_fixture(
        client,
        application_url,
        token,
        &format!("/api/v1/admin/catalog/products/{foreign_product_id}/variants"),
        json!({"sku":"MATRIX-VARIANT","options":[],"tenant_id":fixture.tenant_id}),
    )
    .await?;
    let foreign_variant_id = foreign_variant["id"].as_str().ok_or("variant ID missing")?;
    let foreign_catalog_category = create_matrix_fixture(
        client,
        application_url,
        token,
        "/api/v1/admin/catalog/categories",
        json!({"name":"Matrix category","tenant_id":fixture.tenant_id}),
    )
    .await?;
    let foreign_catalog_category_id = foreign_catalog_category["id"]
        .as_str()
        .ok_or("catalog category ID missing")?;
    let foreign_order = create_matrix_fixture(
        client, application_url, token, "/api/v1/admin/procurement/orders",
        json!({"supplier_id":foreign_supplier_id,"items":[{"material_id":foreign_material_id,"quantity":"1","unit_code":"kg","unit_cost":"1"}],"freight":"0","discount":"0","additional_costs":"0","tenant_id":fixture.tenant_id}),
    ).await?;
    let foreign_order_id = foreign_order["id"].as_str().ok_or("order ID missing")?;
    for (query, id) in [
        (
            "SELECT tenant_id FROM materials_categories WHERE id = $1",
            foreign_category_id,
        ),
        (
            "SELECT tenant_id FROM materials WHERE id = $1",
            foreign_material_id,
        ),
        (
            "SELECT tenant_id FROM procurement_suppliers WHERE id = $1",
            foreign_supplier_id,
        ),
        (
            "SELECT tenant_id FROM catalog_products WHERE id = $1",
            foreign_product_id,
        ),
        (
            "SELECT tenant_id FROM catalog_variants WHERE id = $1",
            foreign_variant_id,
        ),
        (
            "SELECT tenant_id FROM catalog_categories WHERE id = $1",
            foreign_catalog_category_id,
        ),
        (
            "SELECT tenant_id FROM procurement_purchase_orders WHERE id = $1",
            foreign_order_id,
        ),
    ] {
        let actual: Uuid = sqlx::query_scalar(query)
            .bind(Uuid::parse_str(id)?)
            .fetch_one(database)
            .await?;
        assert_eq!(
            actual, fixture.foreign_tenant_id,
            "forged tenant accepted: {query}"
        );
    }

    for kind in [
        "category_parent",
        "assign_category",
        "update_variant",
        "material_category",
        "update_material_category",
        "order_supplier",
        "order_material",
    ] {
        let mut responses = Vec::new();
        for id in [
            match kind {
                "category_parent" | "assign_category" => fixture.catalog_category_id,
                "update_variant" => fixture.variant_id,
                "material_category" | "update_material_category" => category_id,
                "order_supplier" => fixture.supplier_id,
                _ => fixture.material_id,
            },
            missing,
        ] {
            let (method, path, body) = match kind {
                "category_parent" => (
                    reqwest::Method::POST,
                    "/api/v1/admin/catalog/categories".to_owned(),
                    json!({"name":"Cross category","parent_category_id":id}),
                ),
                "assign_category" => (
                    reqwest::Method::PUT,
                    format!("/api/v1/admin/catalog/products/{foreign_product_id}/categories"),
                    json!({"category_ids":[id]}),
                ),
                "update_variant" => (
                    reqwest::Method::PUT,
                    format!("/api/v1/admin/catalog/products/{foreign_product_id}/variants/{id}"),
                    json!({"sku":"ATTEMPT","options":[]}),
                ),
                "material_category" => (
                    reqwest::Method::POST,
                    "/api/v1/admin/materials".to_owned(),
                    json!({"name":"Cross material","category_id":id,"base_unit":"kg"}),
                ),
                "update_material_category" => (
                    reqwest::Method::PUT,
                    format!("/api/v1/admin/materials/{foreign_material_id}"),
                    json!({"name":"Cross material","category_id":id}),
                ),
                "order_supplier" => (
                    reqwest::Method::POST,
                    "/api/v1/admin/procurement/orders".to_owned(),
                    json!({"supplier_id":id,"items":[{"material_id":foreign_material_id,"quantity":"1","unit_code":"kg","unit_cost":"1"}],"freight":"0","discount":"0","additional_costs":"0"}),
                ),
                _ => (
                    reqwest::Method::POST,
                    "/api/v1/admin/procurement/orders".to_owned(),
                    json!({"supplier_id":foreign_supplier_id,"items":[{"material_id":id,"quantity":"1","unit_code":"kg","unit_cost":"1"}],"freight":"0","discount":"0","additional_costs":"0"}),
                ),
            };
            let response = client
                .request(method, format!("{application_url}{path}"))
                .bearer_auth(token)
                .json(&body)
                .send()
                .await?;
            responses.push((response.status(), response.text().await?));
        }
        assert_eq!(responses[0], responses[1], "{kind}");
        assert_eq!(responses[0].0, StatusCode::NOT_FOUND, "{kind}");
    }
    let foreign_material_state: (String, Uuid) =
        sqlx::query_as("SELECT name, category_id FROM materials WHERE id = $1 AND tenant_id = $2")
            .bind(Uuid::parse_str(foreign_material_id)?)
            .bind(fixture.foreign_tenant_id)
            .fetch_one(database)
            .await?;
    assert_eq!(
        foreign_material_state,
        (
            "Matrix material".to_owned(),
            Uuid::parse_str(foreign_category_id)?
        )
    );
    let foreign_assignments: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM catalog_product_categories WHERE tenant_id = $1 AND product_id = $2",
    )
    .bind(fixture.foreign_tenant_id)
    .bind(Uuid::parse_str(foreign_product_id)?)
    .fetch_one(database)
    .await?;
    assert_eq!(foreign_assignments, 0);
    let foreign_order_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM procurement_purchase_orders WHERE tenant_id = $1")
            .bind(fixture.foreign_tenant_id)
            .fetch_one(database)
            .await?;
    assert_eq!(foreign_order_count, 1);
    let after = protected_fixture_snapshot(database, fixture, product_id).await?;
    assert_eq!(
        before, after,
        "cross-tenant requests changed protected state"
    );
    Ok(())
}

async fn create_matrix_fixture(
    client: &Client,
    application_url: &str,
    token: &str,
    path: &str,
    body: Value,
) -> TestResult<Value> {
    let response = client
        .post(format!("{application_url}{path}"))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::CREATED, "{path}");
    Ok(response.json().await?)
}

async fn protected_fixture_snapshot(
    database: &PgPool,
    fixture: &Fixture,
    product_id: Uuid,
) -> TestResult<Value> {
    let snapshot: String = sqlx::query_scalar(
        "SELECT json_build_object( \
             'product', (SELECT row_to_json(p) FROM catalog_products p WHERE id = $1), \
             'variant', (SELECT row_to_json(v) FROM catalog_variants v WHERE id = $2), \
             'price', (SELECT row_to_json(p) FROM pricing_product_prices p WHERE tenant_id = $6 AND variant_id = $2), \
             'product_categories', (SELECT COALESCE(json_agg(category_id ORDER BY category_id), '[]'::json) FROM catalog_product_categories WHERE tenant_id = $6 AND product_id = $1), \
             'catalog_category', (SELECT row_to_json(c) FROM catalog_categories c WHERE id = $7), \
             'material', (SELECT row_to_json(m) FROM materials m WHERE id = $3), \
             'conversions', (SELECT COALESCE(json_agg(unit_code ORDER BY unit_code), '[]'::json) FROM materials_unit_conversions WHERE tenant_id = $6 AND material_id = $3), \
             'supplier', (SELECT row_to_json(s) FROM procurement_suppliers s WHERE id = $4), \
             'order', (SELECT row_to_json(o) FROM procurement_purchase_orders o WHERE id = $5), \
             'receipts', (SELECT count(*) FROM procurement_receipts WHERE tenant_id = $6 AND purchase_order_id = $5), \
             'variant_threshold', (SELECT row_to_json(t) FROM inventory_variant_low_stock_thresholds t WHERE variant_id = $2), \
             'material_threshold', (SELECT row_to_json(t) FROM inventory_material_low_stock_thresholds t WHERE material_id = $3), \
             'variant_movements', (SELECT count(*) FROM inventory_stock_movements WHERE tenant_id = $6 AND variant_id = $2), \
             'material_movements', (SELECT count(*) FROM inventory_material_stock_movements WHERE tenant_id = $6 AND material_id = $3), \
             'variant_valuation', (SELECT json_build_object('value', stock_value, 'average', average_unit_cost) FROM inventory_stock_balances WHERE tenant_id = $6 AND variant_id = $2), \
             'material_valuation', (SELECT json_build_object('value', stock_value, 'average', average_unit_cost) FROM inventory_material_stock_balances WHERE tenant_id = $6 AND material_id = $3), \
             'valuation_entries', (SELECT (SELECT count(*) FROM inventory_stock_opening_valuations WHERE tenant_id = $6) + (SELECT count(*) FROM inventory_material_stock_opening_valuations WHERE tenant_id = $6) + (SELECT count(*) FROM inventory_stock_revaluations WHERE tenant_id = $6) + (SELECT count(*) FROM inventory_material_stock_revaluations WHERE tenant_id = $6)), \
             'owner_role', (SELECT role_key FROM memberships WHERE tenant_id = $6 AND user_id = $8), \
             'audit_count', (SELECT count(*) FROM audit_events WHERE tenant_id = $6), \
             'notification_count', (SELECT count(*) FROM admin_notifications WHERE tenant_id = $6) \
         )::text",
    )
    .bind(product_id)
    .bind(fixture.variant_id)
    .bind(fixture.material_id)
    .bind(fixture.supplier_id)
    .bind(fixture.order_id)
    .bind(fixture.tenant_id)
    .bind(fixture.catalog_category_id)
    .bind(fixture.owner_id)
    .fetch_one(database)
    .await?;
    Ok(serde_json::from_str(&snapshot)?)
}

async fn login(
    client: &Client,
    application_url: &str,
    email: &str,
    tenant_id: Uuid,
) -> TestResult<String> {
    let response = client
        .post(format!("{application_url}/api/v1/auth/login"))
        .json(&json!({"email": email, "password": "cycle11-test-password-123"}))
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await?;
    let token = body["access_token"]
        .as_str()
        .ok_or("login response did not contain an access token")?
        .to_owned();
    let response = client
        .put(format!("{application_url}/api/v1/identity/tenant"))
        .bearer_auth(&token)
        .json(&json!({"tenant_id": tenant_id}))
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    Ok(token)
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query("DELETE FROM auth_sessions WHERE user_id IN ($1, $2, $3, $4)")
        .bind(fixture.owner_id)
        .bind(fixture.auditor_id)
        .bind(fixture.customer_manager_id)
        .bind(fixture.foreign_owner_id)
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
    for query in [
        "DELETE FROM inventory_material_stock_movements WHERE tenant_id IN ($1, $2)",
        "DELETE FROM inventory_stock_movements WHERE tenant_id IN ($1, $2)",
    ] {
        sqlx::query(query)
            .bind(fixture.tenant_id)
            .bind(fixture.foreign_tenant_id)
            .execute(database)
            .await?;
    }
    sqlx::query("DELETE FROM inventory_material_stock_balances WHERE tenant_id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM inventory_stock_balances WHERE tenant_id IN ($1, $2)")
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
    sqlx::query("DELETE FROM catalog_products WHERE tenant_id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM tenants WHERE id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM users WHERE id IN ($1, $2, $3, $4)")
        .bind(fixture.owner_id)
        .bind(fixture.auditor_id)
        .bind(fixture.customer_manager_id)
        .bind(fixture.foreign_owner_id)
        .execute(database)
        .await?;
    Ok(())
}
