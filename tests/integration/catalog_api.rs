use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    catalog::{Product, ProductId},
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
    user_id: Uuid,
    email: String,
    foreign_product_id: Uuid,
    foreign_variant_id: Uuid,
}

impl Fixture {
    fn new() -> Self {
        let suffix = Uuid::new_v4();
        Self {
            tenant_id: Uuid::new_v4(),
            foreign_tenant_id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            email: format!("catalog-{suffix}@example.test"),
            foreign_product_id: Uuid::new_v4(),
            foreign_variant_id: Uuid::new_v4(),
        }
    }
}

#[tokio::test]
async fn catalog_http_endpoints_enforce_tenant_scope_and_manage_catalog() {
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|_| panic!("test database migrations must apply"));
    let fixture = Fixture::new();
    let setup_result = insert_fixture(&database, &fixture).await;
    if let Err(error) = setup_result {
        if let Err(cleanup_error) = cleanup_fixture(&database, &fixture).await {
            panic!("catalog API fixture setup failed: {error}; cleanup failed: {cleanup_error}");
        }
        panic!("catalog API fixture must be inserted: {error}");
    }

    let result = run_catalog_server(&fixture).await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("catalog API fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("catalog API HTTP flow failed: {error}"));
}

async fn run_catalog_server(fixture: &Fixture) -> TestResult<()> {
    let app_config = AppConfig::from_env()?;
    let app = build_app(app_config).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let application_url = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    });
    let result = run_http_flow(&application_url, fixture).await;
    server.abort();
    let _ = server.await;
    result
}

async fn insert_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query(
        "INSERT INTO tenants (id, name, slug) VALUES ($1, 'Catalog A', $2), ($3, 'Catalog B', $4)",
    )
    .bind(fixture.tenant_id)
    .bind(format!("catalog-a-{}", fixture.tenant_id))
    .bind(fixture.foreign_tenant_id)
    .bind(format!("catalog-b-{}", fixture.foreign_tenant_id))
    .execute(database)
    .await?;
    let password_hash = Argon2::default()
        .hash_password(b"catalog-test-password-123")?
        .to_string();
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
        .bind(fixture.user_id)
        .bind(&fixture.email)
        .bind(password_hash)
        .execute(database)
        .await?;
    sqlx::query(
        "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
         VALUES ($1, $2, TRUE, 'owner')",
    )
    .bind(fixture.user_id)
    .bind(fixture.tenant_id)
    .execute(database)
    .await?;
    let foreign_product = Product::new(
        ProductId(fixture.foreign_product_id),
        fdc_backend::identity::TenantId(fixture.foreign_tenant_id),
        "Foreign product".to_owned(),
        Some("foreign-product"),
    )?;
    sqlx::query(
        "INSERT INTO catalog_products (id, tenant_id, name, slug, status) \
         VALUES ($1, $2, $3, $4, 'draft')",
    )
    .bind(foreign_product.id().0)
    .bind(foreign_product.tenant_id().0)
    .bind(foreign_product.name())
    .bind(foreign_product.slug())
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) \
         VALUES ($1, $2, $3, 'FOREIGN-SKU', '')",
    )
    .bind(fixture.foreign_variant_id)
    .bind(fixture.foreign_tenant_id)
    .bind(fixture.foreign_product_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO pricing_product_prices (tenant_id, variant_id, amount, currency) \
         VALUES ($1, $2, 55.00, 'BRL')",
    )
    .bind(fixture.foreign_tenant_id)
    .bind(fixture.foreign_variant_id)
    .execute(database)
    .await?;
    Ok(())
}

async fn run_http_flow(application_url: &str, fixture: &Fixture) -> TestResult<()> {
    let client = Client::new();
    let login = client
        .post(format!("{application_url}/api/v1/auth/login"))
        .json(&json!({"email": fixture.email, "password": "catalog-test-password-123"}))
        .send()
        .await?;
    assert_eq!(login.status(), StatusCode::OK);
    let login_body: Value = login.json().await?;
    let token = login_body["access_token"]
        .as_str()
        .ok_or("login response did not contain an access token")?;
    let authorized = client
        .put(format!("{application_url}/api/v1/identity/tenant"))
        .bearer_auth(token)
        .json(&json!({"tenant_id": fixture.tenant_id}))
        .send()
        .await?;
    assert_eq!(authorized.status(), StatusCode::OK);

    let category_response = client
        .post(format!("{application_url}/api/v1/admin/catalog/categories"))
        .bearer_auth(token)
        .json(&json!({"name": "Clothing", "slug": "clothing"}))
        .send()
        .await?;
    assert_eq!(category_response.status(), StatusCode::CREATED);
    let category_body: Value = category_response.json().await?;
    let category_id = category_body["id"].as_str().ok_or("category id missing")?;
    let update_category = client
        .put(format!(
            "{application_url}/api/v1/admin/catalog/categories/{category_id}"
        ))
        .bearer_auth(token)
        .json(&json!({"name": "Clothing", "slug": "clothing", "parent_category_id": null}))
        .send()
        .await?;
    assert_eq!(update_category.status(), StatusCode::NO_CONTENT);
    let ambiguous_category_update = client
        .put(format!(
            "{application_url}/api/v1/admin/catalog/categories/{category_id}"
        ))
        .bearer_auth(token)
        .json(&json!({"name": "Clothing", "slug": "clothing"}))
        .send()
        .await?;
    assert_eq!(
        ambiguous_category_update.status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );

    let product_response = client
        .post(format!("{application_url}/api/v1/admin/catalog/products"))
        .bearer_auth(token)
        .json(&json!({"name": "Local product", "slug": "local-product"}))
        .send()
        .await?;
    assert_eq!(product_response.status(), StatusCode::CREATED);
    let product_body: Value = product_response.json().await?;
    let product_id = product_body["id"].as_str().ok_or("product id missing")?;

    let assignment_response = client
        .put(format!(
            "{application_url}/api/v1/admin/catalog/products/{product_id}/categories"
        ))
        .bearer_auth(token)
        .json(&json!({"category_ids": [category_id]}))
        .send()
        .await?;
    assert_eq!(assignment_response.status(), StatusCode::NO_CONTENT);

    let variant_response = client
        .post(format!(
            "{application_url}/api/v1/admin/catalog/products/{product_id}/variants"
        ))
        .bearer_auth(token)
        .json(&json!({"sku": "LOCAL-SKU", "options": [{"name": "Color", "value": "Blue"}]}))
        .send()
        .await?;
    assert_eq!(variant_response.status(), StatusCode::CREATED);
    let variant_body: Value = variant_response.json().await?;
    let variant_id = variant_body["id"].as_str().ok_or("variant id missing")?;
    let update_variant = client
        .put(format!(
            "{application_url}/api/v1/admin/catalog/products/{product_id}/variants/{variant_id}"
        ))
        .bearer_auth(token)
        .json(&json!({"sku": "LOCAL-SKU-UPDATED", "options": [{"name": "Color", "value": "Navy"}]}))
        .send()
        .await?;
    assert_eq!(update_variant.status(), StatusCode::NO_CONTENT);

    let price_response = client
        .put(format!(
            "{application_url}/api/v1/admin/catalog/variants/{variant_id}/price"
        ))
        .bearer_auth(token)
        .json(&json!({"amount": "12.34"}))
        .send()
        .await?;
    assert_eq!(price_response.status(), StatusCode::NO_CONTENT);
    let price_response = client
        .get(format!(
            "{application_url}/api/v1/admin/catalog/variants/{variant_id}/price"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(price_response.status(), StatusCode::OK);
    let price_body: Value = price_response.json().await?;
    assert_eq!(price_body["amount"], "12.34");
    assert_eq!(price_body["currency"], "BRL");

    let activate_product = client
        .post(format!(
            "{application_url}/api/v1/admin/catalog/products/{product_id}/activate"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(activate_product.status(), StatusCode::NO_CONTENT);

    let products_response = client
        .get(format!(
            "{application_url}/api/v1/admin/catalog/products?limit=25&offset=0"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(products_response.status(), StatusCode::OK);
    let products: Value = products_response.json().await?;
    assert!(products.as_array().is_some_and(|products| {
        products.iter().any(|product| product["id"] == product_id)
            && products
                .iter()
                .all(|product| product["id"] != fixture.foreign_product_id.to_string())
    }));

    let categories_response = client
        .get(format!("{application_url}/api/v1/admin/catalog/categories"))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(categories_response.status(), StatusCode::OK);
    let categories: Value = categories_response.json().await?;
    assert!(categories.as_array().is_some_and(|categories| {
        categories
            .iter()
            .any(|category| category["id"] == category_id)
    }));

    let variants_response = client
        .get(format!(
            "{application_url}/api/v1/admin/catalog/products/{product_id}/variants"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(variants_response.status(), StatusCode::OK);
    let variants: Value = variants_response.json().await?;
    assert!(
        variants
            .as_array()
            .is_some_and(|variants| { variants.iter().any(|variant| variant["id"] == variant_id) })
    );

    let archive_last_variant = client
        .post(format!(
            "{application_url}/api/v1/admin/catalog/variants/{variant_id}/archive"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(archive_last_variant.status(), StatusCode::CONFLICT);
    let archive_product = client
        .post(format!(
            "{application_url}/api/v1/admin/catalog/products/{product_id}/archive"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(archive_product.status(), StatusCode::NO_CONTENT);
    let archive_variant = client
        .post(format!(
            "{application_url}/api/v1/admin/catalog/variants/{variant_id}/archive"
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(archive_variant.status(), StatusCode::NO_CONTENT);

    let cross_tenant_update = client
        .put(format!(
            "{application_url}/api/v1/admin/catalog/products/{}",
            fixture.foreign_product_id
        ))
        .bearer_auth(token)
        .json(&json!({"name": "Attempted change"}))
        .send()
        .await?;
    assert_eq!(cross_tenant_update.status(), StatusCode::NOT_FOUND);
    let cross_tenant_price = client
        .get(format!(
            "{application_url}/api/v1/admin/catalog/variants/{}/price",
            fixture.foreign_variant_id
        ))
        .bearer_auth(token)
        .send()
        .await?;
    assert_eq!(cross_tenant_price.status(), StatusCode::NOT_FOUND);

    Ok(())
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM auth_sessions WHERE user_id = $1")
        .bind(fixture.user_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM tenants WHERE id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(fixture.user_id)
        .execute(database)
        .await?;
    Ok(())
}
