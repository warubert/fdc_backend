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

    let result = run_catalog_server(&database, &fixture).await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("catalog API fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("catalog API HTTP flow failed: {error}"));
}

async fn run_catalog_server(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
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
    let result = run_http_flow(&application_url, database, fixture).await;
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

async fn run_http_flow(
    application_url: &str,
    database: &PgPool,
    fixture: &Fixture,
) -> TestResult<()> {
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
    let (status, unauthenticated_product) =
        product(&client, application_url, None, product_id).await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(unauthenticated_product["error"]["code"], "unauthenticated");
    let (status, draft_product) =
        product(&client, application_url, Some(token), product_id).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        draft_product,
        json!({
            "id": product_id,
            "name": "Local product",
            "slug": "local-product",
            "status": "draft",
            "variant_count": 0
        })
    );

    let assignment_response = client
        .put(format!(
            "{application_url}/api/v1/admin/catalog/products/{product_id}/categories"
        ))
        .bearer_auth(token)
        .json(&json!({"category_ids": [category_id]}))
        .send()
        .await?;
    assert_eq!(assignment_response.status(), StatusCode::NO_CONTENT);
    verify_product_category_reading_and_replacement(
        &client,
        application_url,
        token,
        product_id,
        category_id,
    )
    .await?;
    verify_concurrent_category_replacement_is_serialized(
        &client,
        application_url,
        database,
        fixture,
        token,
        product_id,
    )
    .await?;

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
    verify_variant_conflict_codes(&client, application_url, token).await?;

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
    let (status, active_product) =
        product(&client, application_url, Some(token), product_id).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(active_product["status"], "active");
    assert_eq!(active_product["variant_count"], 1);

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
    let archive_last_variant: Value = archive_last_variant.json().await?;
    assert_eq!(archive_last_variant["error"]["code"], "conflict");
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
    let (status, archived_product) =
        product(&client, application_url, Some(token), product_id).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(archived_product["status"], "archived");
    assert_eq!(archived_product["variant_count"], 0);
    let (archived_status, archived_categories) =
        product_categories(&client, application_url, Some(token), product_id).await?;
    assert_eq!(archived_status, StatusCode::OK);
    assert_eq!(category_ids(&archived_categories), vec![category_id]);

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

async fn verify_product_category_reading_and_replacement(
    client: &Client,
    application_url: &str,
    token: &str,
    product_id: &str,
    clothing_id: &str,
) -> TestResult<()> {
    let (status, unauthenticated) =
        product_categories(client, application_url, None, product_id).await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(unauthenticated["error"]["code"], "unauthenticated");

    let (status, draft_categories) =
        product_categories(client, application_url, Some(token), product_id).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        draft_categories,
        json!([{
            "id": clothing_id,
            "name": "Clothing",
            "slug": "clothing",
            "parent_category_id": null
        }])
    );

    let accessories = client
        .post(format!("{application_url}/api/v1/admin/catalog/categories"))
        .bearer_auth(token)
        .json(&json!({"name": "accessories", "slug": "accessories", "parent_category_id": clothing_id}))
        .send()
        .await?;
    assert_eq!(accessories.status(), StatusCode::CREATED);
    let accessories: Value = accessories.json().await?;
    let accessories_id = accessories["id"].as_str().ok_or("category id missing")?;
    let boots = client
        .post(format!("{application_url}/api/v1/admin/catalog/categories"))
        .bearer_auth(token)
        .json(&json!({"name": "Boots", "slug": "boots"}))
        .send()
        .await?;
    assert_eq!(boots.status(), StatusCode::CREATED);
    let boots: Value = boots.json().await?;
    let boots_id = boots["id"].as_str().ok_or("category id missing")?;

    let repeated = replace_product_categories(
        client,
        application_url,
        token,
        product_id,
        json!({"category_ids": [clothing_id, boots_id, accessories_id, clothing_id, boots_id]}),
    )
    .await?;
    assert_eq!(repeated, StatusCode::NO_CONTENT);
    let (status, ordered) =
        product_categories(client, application_url, Some(token), product_id).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        category_ids(&ordered),
        vec![accessories_id, boots_id, clothing_id],
        "categories must be ordered case-insensitively by name"
    );
    assert_eq!(ordered[0]["slug"], "accessories");
    assert_eq!(ordered[0]["parent_category_id"], clothing_id);

    let missing_category = Uuid::new_v4().to_string();
    let mut previous = vec![accessories_id, boots_id, clothing_id];
    previous.sort_unstable();
    for body in [
        json!({"category_ids": [clothing_id, missing_category]}),
        json!({"category_ids": [missing_category]}),
    ] {
        let response = client
            .put(format!(
                "{application_url}/api/v1/admin/catalog/products/{product_id}/categories"
            ))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await?;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let error: Value = response.json().await?;
        assert_eq!(error["error"]["code"], "not_found");
        let (status, unchanged) =
            product_categories(client, application_url, Some(token), product_id).await?;
        assert_eq!(status, StatusCode::OK);
        let mut unchanged = category_ids(&unchanged);
        unchanged.sort_unstable();
        assert_eq!(unchanged, previous, "failed replacement must be atomic");
    }

    for body in [
        json!({"category_ids": ["not-a-uuid"]}),
        json!({"category_ids": null}),
        json!({}),
    ] {
        let malformed =
            replace_product_categories(client, application_url, token, product_id, body).await?;
        assert_eq!(malformed, StatusCode::UNPROCESSABLE_ENTITY);
    }

    let cleared = replace_product_categories(
        client,
        application_url,
        token,
        product_id,
        json!({"category_ids": []}),
    )
    .await?;
    assert_eq!(cleared, StatusCode::NO_CONTENT);
    let (status, empty) =
        product_categories(client, application_url, Some(token), product_id).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(empty, json!([]));

    let restored = replace_product_categories(
        client,
        application_url,
        token,
        product_id,
        json!({"category_ids": [clothing_id, boots_id]}),
    )
    .await?;
    assert_eq!(restored, StatusCode::NO_CONTENT);
    Ok(())
}

async fn verify_concurrent_category_replacement_is_serialized(
    client: &Client,
    application_url: &str,
    database: &PgPool,
    fixture: &Fixture,
    token: &str,
    product_id: &str,
) -> TestResult<()> {
    let (status, categories) =
        product_categories(client, application_url, Some(token), product_id).await?;
    assert_eq!(status, StatusCode::OK);
    let ids = category_ids(&categories);
    let [first_id, second_id] = ids.as_slice() else {
        return Err("concurrency check needs two assigned categories".into());
    };
    let (first_id, second_id) = (Uuid::parse_str(first_id)?, (*second_id).to_owned());
    let product_uuid = Uuid::parse_str(product_id)?;
    let cleared = replace_product_categories(
        client,
        application_url,
        token,
        product_id,
        json!({"category_ids": []}),
    )
    .await?;
    assert_eq!(cleared, StatusCode::NO_CONTENT);

    // Emulates another replacement in flight: it holds the product lock and
    // has written its own list, but has not committed yet.
    let mut concurrent_writer = database.begin().await?;
    sqlx::query("SELECT id FROM catalog_products WHERE tenant_id = $1 AND id = $2 FOR UPDATE")
        .bind(fixture.tenant_id)
        .bind(product_uuid)
        .fetch_one(&mut *concurrent_writer)
        .await?;
    sqlx::query("DELETE FROM catalog_product_categories WHERE tenant_id = $1 AND product_id = $2")
        .bind(fixture.tenant_id)
        .bind(product_uuid)
        .execute(&mut *concurrent_writer)
        .await?;
    sqlx::query(
        "INSERT INTO catalog_product_categories (tenant_id, product_id, category_id) \
         VALUES ($1, $2, $3)",
    )
    .bind(fixture.tenant_id)
    .bind(product_uuid)
    .bind(first_id)
    .execute(&mut *concurrent_writer)
    .await?;

    let request = {
        let client = client.clone();
        let application_url = application_url.to_owned();
        let token = token.to_owned();
        let product_id = product_id.to_owned();
        let second_id = second_id.clone();
        tokio::spawn(async move {
            replace_product_categories(
                &client,
                &application_url,
                &token,
                &product_id,
                json!({"category_ids": [second_id]}),
            )
            .await
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    concurrent_writer.commit().await?;
    let status = request
        .await
        .map_err(|error| format!("replacement task failed: {error}"))??;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, categories) =
        product_categories(client, application_url, Some(token), product_id).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        category_ids(&categories),
        vec![second_id.as_str()],
        "the later replacement must win instead of merging concurrent lists"
    );
    Ok(())
}

async fn verify_variant_conflict_codes(
    client: &Client,
    application_url: &str,
    token: &str,
) -> TestResult<()> {
    let product = client
        .post(format!("{application_url}/api/v1/admin/catalog/products"))
        .bearer_auth(token)
        .json(&json!({"name": "Conflict product", "slug": "conflict-product"}))
        .send()
        .await?;
    assert_eq!(product.status(), StatusCode::CREATED);
    let product: Value = product.json().await?;
    let product_id = product["id"].as_str().ok_or("product id missing")?;
    let variants_url =
        format!("{application_url}/api/v1/admin/catalog/products/{product_id}/variants");
    let mut variant_ids = Vec::new();
    for body in [
        json!({"sku": "CONFLICT-A", "options": [{"name": "Size", "value": "M"}]}),
        json!({"sku": "CONFLICT-B", "options": [{"name": "Size", "value": "G"}]}),
    ] {
        let created = client
            .post(&variants_url)
            .bearer_auth(token)
            .json(&body)
            .send()
            .await?;
        assert_eq!(created.status(), StatusCode::CREATED);
        let created: Value = created.json().await?;
        variant_ids.push(
            created["id"]
                .as_str()
                .ok_or("variant id missing")?
                .to_owned(),
        );
    }
    let second_variant_url = format!("{variants_url}/{}", variant_ids[1]);
    let cases = [
        (
            reqwest::Method::POST,
            variants_url.as_str(),
            json!({"sku": "conflict-a", "options": [{"name": "Size", "value": "P"}]}),
            "duplicate_sku",
        ),
        (
            reqwest::Method::POST,
            variants_url.as_str(),
            json!({"sku": "LOCAL-SKU-UPDATED", "options": [{"name": "Size", "value": "P"}]}),
            "duplicate_sku",
        ),
        (
            reqwest::Method::POST,
            variants_url.as_str(),
            json!({"sku": "CONFLICT-C", "options": [{"name": "size", "value": "m"}]}),
            "duplicate_variant_combination",
        ),
        (
            reqwest::Method::PUT,
            second_variant_url.as_str(),
            json!({"sku": "CONFLICT-A", "options": [{"name": "Size", "value": "G"}]}),
            "duplicate_sku",
        ),
        (
            reqwest::Method::PUT,
            second_variant_url.as_str(),
            json!({"sku": "CONFLICT-B", "options": [{"name": "Size", "value": "M"}]}),
            "duplicate_variant_combination",
        ),
    ];
    for (method, url, body, code) in cases {
        let response = client
            .request(method.clone(), url)
            .bearer_auth(token)
            .json(&body)
            .send()
            .await?;
        assert_eq!(response.status(), StatusCode::CONFLICT, "{method} {body}");
        let error: Value = response.json().await?;
        assert_eq!(error["error"]["code"], code, "{method} {body}");
        assert!(error["error"]["message"].is_string());
    }
    Ok(())
}

async fn product(
    client: &Client,
    application_url: &str,
    token: Option<&str>,
    product_id: &str,
) -> TestResult<(StatusCode, Value)> {
    let mut request = client.get(format!(
        "{application_url}/api/v1/admin/catalog/products/{product_id}"
    ));
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await?;
    let status = response.status();
    let body = response.json().await.unwrap_or(Value::Null);
    Ok((status, body))
}

async fn product_categories(
    client: &Client,
    application_url: &str,
    token: Option<&str>,
    product_id: &str,
) -> TestResult<(StatusCode, Value)> {
    let mut request = client.get(format!(
        "{application_url}/api/v1/admin/catalog/products/{product_id}/categories"
    ));
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await?;
    let status = response.status();
    let body = response.json().await.unwrap_or(Value::Null);
    Ok((status, body))
}

async fn replace_product_categories(
    client: &Client,
    application_url: &str,
    token: &str,
    product_id: &str,
    body: Value,
) -> TestResult<StatusCode> {
    Ok(client
        .put(format!(
            "{application_url}/api/v1/admin/catalog/products/{product_id}/categories"
        ))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await?
        .status())
}

fn category_ids(categories: &Value) -> Vec<&str> {
    categories
        .as_array()
        .map(|categories| {
            categories
                .iter()
                .filter_map(|category| category["id"].as_str())
                .collect()
        })
        .unwrap_or_default()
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

/// Refatoração de simplificação (R1 e R2, ADR-027): recursos, ficha técnica, custeio, produção e
/// valorização do estoque deixaram de existir. As rotas não são mais servidas: respondem `404` mesmo sem sessão,
/// em vez do `401` de uma rota administrativa existente.
#[tokio::test]
async fn removed_industrial_routes_are_not_served() {
    let result = verify_removed_industrial_routes().await;
    result.unwrap_or_else(|error| panic!("removed routes check failed: {error}"));
}

async fn verify_removed_industrial_routes() -> TestResult<()> {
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
    let client = Client::new();
    let mut served = Vec::new();
    for path in [
        "/api/v1/admin/resources/work-centers",
        "/api/v1/admin/resources/employees",
        "/api/v1/admin/engineering/variants/00000000-0000-0000-0000-000000000001/specification-versions",
        "/api/v1/admin/costing/overhead-rates",
        "/api/v1/admin/production/orders",
        "/api/v1/admin/production/reports/output",
        "/api/v1/admin/inventory/materials/00000000-0000-0000-0000-000000000001/availability",
        "/api/v1/admin/inventory/valuation",
        "/api/v1/admin/inventory/variants/00000000-0000-0000-0000-000000000001/valuation",
        "/api/v1/admin/inventory/materials/00000000-0000-0000-0000-000000000001/valuation/entries",
    ] {
        let status = client
            .get(format!("{application_url}{path}"))
            .send()
            .await?
            .status();
        if status != StatusCode::NOT_FOUND {
            served.push(format!("{path} -> {status}"));
        }
    }
    server.abort();
    let _ = server.await;
    if served.is_empty() {
        Ok(())
    } else {
        Err(format!("removed routes still served: {served:?}").into())
    }
}
