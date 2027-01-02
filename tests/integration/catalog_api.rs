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
        "INSERT INTO catalog_variants \
         (id, tenant_id, product_id, sku, option_signature, name, price) \
         VALUES ($1, $2, $3, 'FOREIGN-SKU', '', 'Foreign variant', 55.00)",
    )
    .bind(fixture.foreign_variant_id)
    .bind(fixture.foreign_tenant_id)
    .bind(fixture.foreign_product_id)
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
            "description": null,
            "price": null,
            "currency": "BRL",
            "status": "draft",
            "variant_count": 0,
            "photo": null,
            "requires_height": true,
            "package": null
        })
    );

    for (body, expected) in [
        (
            json!({"name": "Local product", "requires_height": false}),
            false,
        ),
        (json!({"name": "Local product"}), true),
    ] {
        let updated = client
            .put(format!(
                "{application_url}/api/v1/admin/catalog/products/{product_id}"
            ))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await?;
        assert_eq!(updated.status(), StatusCode::NO_CONTENT);
        let (_, stored) = product(&client, application_url, Some(token), product_id).await?;
        assert_eq!(stored["requires_height"], expected, "{body}");
    }
    let package = json!({"weight_grams": 300, "height_cm": 4, "width_cm": 25, "length_cm": 30});
    let mut oversized = package.clone();
    oversized["weight_grams"] = json!(30_001);
    let mut incomplete = package.clone();
    incomplete["length_cm"] = Value::Null;
    // Ausente apaga: o `PUT` substitui o produto inteiro. Recusa não muda nada.
    for (sent, status, expected) in [
        (Some(&package), StatusCode::NO_CONTENT, package.clone()),
        (
            Some(&oversized),
            StatusCode::UNPROCESSABLE_ENTITY,
            package.clone(),
        ),
        (
            Some(&incomplete),
            StatusCode::UNPROCESSABLE_ENTITY,
            package.clone(),
        ),
        (None, StatusCode::NO_CONTENT, Value::Null),
    ] {
        let mut body = json!({"name": "Local product"});
        if let Some(sent) = sent {
            body["package"] = sent.clone();
        }
        let updated = client
            .put(format!(
                "{application_url}/api/v1/admin/catalog/products/{product_id}"
            ))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await?;
        assert_eq!(updated.status(), status, "{body}");
        let (_, stored) = product(&client, application_url, Some(token), product_id).await?;
        assert_eq!(stored["package"], expected, "{body}");
    }
    let bag = client
        .post(format!("{application_url}/api/v1/admin/catalog/products"))
        .bearer_auth(token)
        .json(&json!({"name": "Bag", "slug": "bag", "requires_height": false}))
        .send()
        .await?;
    assert_eq!(bag.status(), StatusCode::CREATED);
    let bag: Value = bag.json().await?;
    let bag_id = bag["id"].as_str().ok_or("product id missing")?;
    let (_, bag) = product(&client, application_url, Some(token), bag_id).await?;
    assert_eq!(bag["requires_height"], false);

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
        .json(&json!({"name": "Blue", "sku": "LOCAL-SKU", "options": [{"name": "Color", "value": "Blue"}]}))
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
        .json(&json!({"name": "Navy", "sku": "LOCAL-SKU-UPDATED", "options": [{"name": "Color", "value": "Navy"}]}))
        .send()
        .await?;
    assert_eq!(update_variant.status(), StatusCode::NO_CONTENT);
    verify_variant_conflict_codes(&client, application_url, token).await?;

    verify_prices_and_activation(&client, application_url, token, product_id, variant_id).await?;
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
    let cross_tenant_variant_update = client
        .put(format!(
            "{application_url}/api/v1/admin/catalog/products/{}/variants/{}",
            fixture.foreign_product_id, fixture.foreign_variant_id
        ))
        .bearer_auth(token)
        .json(&json!({"name": "Attempt", "sku": "FOREIGN-SKU", "options": [], "price": "1.00"}))
        .send()
        .await?;
    assert_eq!(cross_tenant_variant_update.status(), StatusCode::NOT_FOUND);
    let foreign_price: Option<rust_decimal::Decimal> =
        sqlx::query_scalar("SELECT price FROM catalog_variants WHERE id = $1")
            .bind(fixture.foreign_variant_id)
            .fetch_one(database)
            .await?;
    assert_eq!(foreign_price, Some(rust_decimal::Decimal::new(5500, 2)));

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

/// ADR-027 (R3): preço do produto com exceção na variante, preço efetivo nas respostas,
/// ativação exige preço efetivo e o produto ativo não perde preço de variante ativa.
async fn verify_prices_and_activation(
    client: &Client,
    application_url: &str,
    token: &str,
    product_id: &str,
    variant_id: &str,
) -> TestResult<()> {
    let product_url = format!("{application_url}/api/v1/admin/catalog/products/{product_id}");
    let variants_url = format!("{product_url}/variants");
    let activate_url = format!("{product_url}/activate");
    let send = |method: reqwest::Method, url: String, body: Option<Value>| {
        let mut request = client.request(method, url).bearer_auth(token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        request.send()
    };

    // Sem preço do produto nem da variante, a ativação é recusada com código próprio.
    let refused = send(reqwest::Method::POST, activate_url.clone(), None).await?;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let refused: Value = refused.json().await?;
    assert_eq!(refused["error"]["code"], "product_needs_price");

    // Preço inválido (número JSON, negativo, três casas) e descrição longa demais.
    for body in [
        json!({"name": "Local product", "price": 89.9}),
        json!({"name": "Local product", "price": "-1"}),
        json!({"name": "Local product", "price": "1.001"}),
        json!({"name": "Local product", "description": "x".repeat(2001)}),
    ] {
        let response = send(
            reqwest::Method::PUT,
            product_url.clone(),
            Some(body.clone()),
        )
        .await?;
        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body}"
        );
    }

    // Preço e descrição do produto; o slug não muda sem ser informado.
    let updated = send(
        reqwest::Method::PUT,
        product_url.clone(),
        Some(json!({"name": "Local product", "description": "  Algodão orgânico  ", "price": "89.9"})),
    )
    .await?;
    assert_eq!(updated.status(), StatusCode::NO_CONTENT);
    let (status, priced) = product(client, application_url, Some(token), product_id).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(priced["slug"], "local-product");
    assert_eq!(priced["description"], "Algodão orgânico");
    assert_eq!(priced["price"], "89.90");
    assert_eq!(priced["currency"], "BRL");

    // A variante sem preço próprio herda o do produto.
    let variant = variant_by_id(client, &variants_url, token, variant_id).await?;
    assert_eq!(variant["name"], "Navy");
    assert_eq!(variant["price"], Value::Null);
    assert_eq!(variant["effective_price"], "89.90");
    assert_eq!(variant["currency"], "BRL");

    let activated = send(reqwest::Method::POST, activate_url, None).await?;
    assert_eq!(activated.status(), StatusCode::NO_CONTENT);

    // Produto ativo: limpar o preço deixaria a variante sem preço efetivo.
    let cleared = send(
        reqwest::Method::PUT,
        product_url.clone(),
        Some(json!({"name": "Local product", "price": null})),
    )
    .await?;
    assert_eq!(cleared.status(), StatusCode::CONFLICT);
    let cleared: Value = cleared.json().await?;
    assert_eq!(cleared["error"]["code"], "active_variant_needs_price");

    // Preço próprio da variante substitui o do produto; com ele, o produto pode ficar sem preço.
    let own_price = send(
        reqwest::Method::PUT,
        format!("{variants_url}/{variant_id}"),
        Some(json!({"name": "Navy", "sku": "LOCAL-SKU-UPDATED", "options": [{"name": "Color", "value": "Navy"}], "price": "99.9"})),
    )
    .await?;
    assert_eq!(own_price.status(), StatusCode::NO_CONTENT);
    let variant = variant_by_id(client, &variants_url, token, variant_id).await?;
    assert_eq!(variant["price"], "99.90");
    assert_eq!(variant["effective_price"], "99.90");
    let cleared = send(
        reqwest::Method::PUT,
        product_url.clone(),
        Some(json!({"name": "Local product", "description": "Algodão orgânico", "price": null})),
    )
    .await?;
    assert_eq!(cleared.status(), StatusCode::NO_CONTENT);

    // Variante nova sem preço em produto ativo sem preço: recusada sem gravar.
    let unpriced = send(
        reqwest::Method::POST,
        variants_url.clone(),
        Some(json!({"name": "Green", "sku": "LOCAL-SKU-GREEN", "options": [{"name": "Color", "value": "Green"}]})),
    )
    .await?;
    assert_eq!(unpriced.status(), StatusCode::CONFLICT);
    let unpriced: Value = unpriced.json().await?;
    assert_eq!(unpriced["error"]["code"], "active_variant_needs_price");
    // Nome ausente, em branco ou longo demais: 422.
    for body in [
        json!({"sku": "LOCAL-SKU-X", "options": []}),
        json!({"name": "  ", "sku": "LOCAL-SKU-X", "options": []}),
        json!({"name": "x".repeat(201), "sku": "LOCAL-SKU-X", "options": []}),
    ] {
        let response = send(
            reqwest::Method::POST,
            variants_url.clone(),
            Some(body.clone()),
        )
        .await?;
        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body}"
        );
    }
    let variants = client
        .get(&variants_url)
        .bearer_auth(token)
        .send()
        .await?
        .json::<Value>()
        .await?;
    assert_eq!(variants.as_array().map(Vec::len), Some(1));

    // O preço volta ao produto para os passos seguintes do fluxo.
    let restored = send(
        reqwest::Method::PUT,
        product_url,
        Some(json!({"name": "Local product", "description": "Algodão orgânico", "price": "89.90"})),
    )
    .await?;
    assert_eq!(restored.status(), StatusCode::NO_CONTENT);
    Ok(())
}

/// ADR-040: o tom pertence ao par opção + valor do produto e vale para todas as variantes dele.
#[tokio::test]
async fn option_colors_are_shared_by_the_product_variants() {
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
        if let Err(cleanup_error) = cleanup_fixture(&database, &fixture).await {
            panic!("catalog API fixture setup failed: {error}; cleanup failed: {cleanup_error}");
        }
        panic!("catalog API fixture must be inserted: {error}");
    }

    let result = run_colors_server(&fixture).await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("catalog API fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("variant cost flow failed: {error}"));
}

async fn run_colors_server(fixture: &Fixture) -> TestResult<()> {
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
    let result = run_colors_flow(&application_url, fixture).await;
    server.abort();
    let _ = server.await;
    result
}

async fn run_colors_flow(application_url: &str, fixture: &Fixture) -> TestResult<()> {
    let client = Client::new();
    let token = catalog_login(&client, application_url, &fixture.email, fixture.tenant_id).await?;
    let post = |url: String, body: Value| client.post(url).bearer_auth(&token).json(&body).send();
    let products_url = format!("{application_url}/api/v1/admin/catalog/products");
    let mut urls = Vec::new();
    for name in ["Vestido", "Saia"] {
        let id = created_id(
            post(products_url.clone(), json!({"name": name})).await?,
            "/id",
        )
        .await?;
        urls.push(format!("{products_url}/{id}/variants"));
    }
    let [dress, skirt] = [urls[0].clone(), urls[1].clone()];
    let body = |sku: &str, size: &str, color: Value| {
        let mut option = json!({"name": "Cor", "value": "Azul"});
        if color != json!("ausente") {
            option["color"] = color;
        }
        json!({"name": sku, "sku": sku, "options": [option, {"name": "Tamanho", "value": size}]})
    };
    let absent = || json!("ausente");
    let color_of = |variant: &Value| variant["options"][0]["color"].clone();

    for invalid in [json!("azul"), json!("#12345"), json!(""), json!(123)] {
        let refused = post(dress.clone(), body("COR-X", "X", invalid.clone())).await?;
        assert_eq!(
            refused.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{invalid}"
        );
    }

    let small = created_id(
        post(dress.clone(), body("COR-P", "P", json!("#1F3A5F"))).await?,
        "/id",
    )
    .await?;
    let other_product = created_id(
        post(skirt.clone(), body("COR-SAIA", "P", absent())).await?,
        "/id",
    )
    .await?;
    // Sem informar o tom, a variante nova usa o que o produto já tem para "azul".
    let mut lower = body("COR-M", "M", absent());
    lower["options"][0]["value"] = json!("azul");
    let medium = created_id(post(dress.clone(), lower).await?, "/id").await?;

    let variant = variant_by_id(&client, &dress, &token, &small).await?;
    assert_eq!(
        variant["options"],
        json!([
            {"name": "Cor", "value": "Azul", "color": "#1f3a5f"},
            {"name": "Tamanho", "value": "P", "color": null},
        ])
    );
    let variant = variant_by_id(&client, &dress, &token, &medium).await?;
    assert_eq!(color_of(&variant), "#1f3a5f");
    // O tom é do produto: o mesmo nome em outro produto não o recebe.
    let variant = variant_by_id(&client, &skirt, &token, &other_product).await?;
    assert_eq!(color_of(&variant), Value::Null);

    // Trocar em uma variante troca em todas; um cliente que não conhece o campo não apaga; nulo apaga.
    for (change, expected) in [
        (json!("#004488"), json!("#004488")),
        (absent(), json!("#004488")),
        (Value::Null, Value::Null),
    ] {
        let updated = client
            .put(format!("{dress}/{medium}"))
            .bearer_auth(&token)
            .json(&body("COR-M", "M", change.clone()))
            .send()
            .await?;
        assert_eq!(updated.status(), StatusCode::NO_CONTENT, "{change}");
        for id in [&small, &medium] {
            let variant = variant_by_id(&client, &dress, &token, id).await?;
            assert_eq!(color_of(&variant), expected, "{change}");
        }
    }

    // Uma gravação recusada não deixa o tom para trás.
    let duplicated = post(dress.clone(), body("COR-P", "G", json!("#ff0000"))).await?;
    assert_eq!(duplicated.status(), StatusCode::CONFLICT);
    let variant = variant_by_id(&client, &dress, &token, &small).await?;
    assert_eq!(color_of(&variant), Value::Null);
    Ok(())
}

async fn variant_by_id(
    client: &Client,
    variants_url: &str,
    token: &str,
    variant_id: &str,
) -> TestResult<Value> {
    let variants = client
        .get(variants_url)
        .bearer_auth(token)
        .send()
        .await?
        .json::<Value>()
        .await?;
    variants
        .as_array()
        .and_then(|variants| {
            variants
                .iter()
                .find(|variant| variant["id"] == variant_id)
                .cloned()
        })
        .ok_or_else(|| "variant missing from listing".into())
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
        json!({"name": "Variant", "sku": "CONFLICT-A", "options": [{"name": "Size", "value": "M"}]}),
        json!({"name": "Variant", "sku": "CONFLICT-B", "options": [{"name": "Size", "value": "G"}]}),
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
            json!({"name": "Variant", "sku": "conflict-a", "options": [{"name": "Size", "value": "P"}]}),
            "duplicate_sku",
        ),
        (
            reqwest::Method::POST,
            variants_url.as_str(),
            json!({"name": "Variant", "sku": "LOCAL-SKU-UPDATED", "options": [{"name": "Size", "value": "P"}]}),
            "duplicate_sku",
        ),
        (
            reqwest::Method::POST,
            variants_url.as_str(),
            json!({"name": "Variant", "sku": "CONFLICT-C", "options": [{"name": "size", "value": "m"}]}),
            "duplicate_variant_combination",
        ),
        (
            reqwest::Method::PUT,
            second_variant_url.as_str(),
            json!({"name": "Variant", "sku": "CONFLICT-A", "options": [{"name": "Size", "value": "G"}]}),
            "duplicate_sku",
        ),
        (
            reqwest::Method::PUT,
            second_variant_url.as_str(),
            json!({"name": "Variant", "sku": "CONFLICT-B", "options": [{"name": "Size", "value": "M"}]}),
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
        "/api/v1/admin/catalog/variants/00000000-0000-0000-0000-000000000001/price",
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

#[tokio::test]
async fn variant_costs_are_calculated_from_material_costs() {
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
        if let Err(cleanup_error) = cleanup_fixture(&database, &fixture).await {
            panic!("catalog API fixture setup failed: {error}; cleanup failed: {cleanup_error}");
        }
        panic!("catalog API fixture must be inserted: {error}");
    }

    let result = run_costs_server(&fixture).await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("catalog API fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("variant cost flow failed: {error}"));
}

async fn run_costs_server(fixture: &Fixture) -> TestResult<()> {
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
    let result = run_costs_flow(&application_url, fixture).await;
    server.abort();
    let _ = server.await;
    result
}

async fn created_id(response: reqwest::Response, pointer: &str) -> TestResult<String> {
    assert_eq!(response.status(), StatusCode::CREATED);
    let body: Value = response.json().await?;
    Ok(body
        .pointer(pointer)
        .and_then(Value::as_str)
        .ok_or("created id missing")?
        .to_owned())
}

/// ADR-027 (R5): lista de materiais, mão de obra, máquina e perda da variante; o backend
/// calcula custo e margem com o custo unitário atual dos materiais (exemplo do teste de domínio).
async fn run_costs_flow(application_url: &str, fixture: &Fixture) -> TestResult<()> {
    let client = Client::new();
    let login = client
        .post(format!("{application_url}/api/v1/auth/login"))
        .json(&json!({"email": fixture.email, "password": "catalog-test-password-123"}))
        .send()
        .await?;
    assert_eq!(login.status(), StatusCode::OK);
    let token = login.json::<Value>().await?["access_token"]
        .as_str()
        .ok_or("login response did not contain an access token")?
        .to_owned();
    let selected = client
        .put(format!("{application_url}/api/v1/identity/tenant"))
        .bearer_auth(&token)
        .json(&json!({"tenant_id": fixture.tenant_id}))
        .send()
        .await?;
    assert_eq!(selected.status(), StatusCode::OK);
    let post = |path: &str, body: Value| {
        client
            .post(format!("{application_url}{path}"))
            .bearer_auth(&token)
            .json(&body)
            .send()
    };

    let category = created_id(
        post(
            "/api/v1/admin/materials/categories",
            json!({"name": "Aviamentos"}),
        )
        .await?,
        "/id",
    )
    .await?;
    let mut materials = Vec::new();
    for (name, unit, cost) in [
        ("Linho", "m", Some("20")),
        ("Botão", "unit", Some("0.35")),
        ("Forro", "m", None),
    ] {
        let id = created_id(
            post(
                "/api/v1/admin/materials",
                json!({"name": name, "category_id": category, "base_unit": unit}),
            )
            .await?,
            "/material/id",
        )
        .await?;
        if let Some(cost) = cost {
            let stored = client
                .put(format!(
                    "{application_url}/api/v1/admin/materials/{id}/unit-cost"
                ))
                .bearer_auth(&token)
                .json(&json!({"unit_cost": cost}))
                .send()
                .await?;
            assert_eq!(stored.status(), StatusCode::NO_CONTENT);
        }
        materials.push(id);
    }
    let (linen, button, lining) = (&materials[0], &materials[1], &materials[2]);
    let product = created_id(
        post(
            "/api/v1/admin/catalog/products",
            json!({"name": "Camisa de linho", "price": "89.90"}),
        )
        .await?,
        "/id",
    )
    .await?;
    let variant = created_id(
        post(
            &format!("/api/v1/admin/catalog/products/{product}/variants"),
            json!({"name": "Azul P", "sku": "LINHO-AZUL-P", "options": []}),
        )
        .await?,
        "/id",
    )
    .await?;
    let costs_url = format!("{application_url}/api/v1/admin/catalog/variants/{variant}/costs");
    let get_costs = || client.get(&costs_url).bearer_auth(&token).send();
    let put_costs = |body: Value| {
        client
            .put(&costs_url)
            .bearer_auth(&token)
            .json(&body)
            .send()
    };

    // Variante nova: sem materiais e sem custos; a margem é o preço inteiro.
    let empty = get_costs().await?;
    assert_eq!(empty.status(), StatusCode::OK);
    let empty: Value = empty.json().await?;
    assert_eq!(empty["materials"], json!([]));
    assert_eq!(empty["total_cost"], "0.00");
    assert_eq!(empty["margin"], "89.90");
    assert_eq!(empty["margin_percent"], "100.00");

    let saved = put_costs(json!({
        "materials": [
            {"material_id": linen, "quantity": "1.5"},
            {"material_id": button, "quantity": "2"}
        ],
        "labor_cost": "12",
        "machine_cost": "3.5",
        "loss_percent": "10"
    }))
    .await?;
    assert_eq!(saved.status(), StatusCode::NO_CONTENT);
    let costs = get_costs().await?;
    assert_eq!(costs.status(), StatusCode::OK);
    let costs: Value = costs.json().await?;
    assert_eq!(
        costs,
        json!({
            "variant_id": variant,
            "currency": "BRL",
            "materials": [
                {"material_id": linen, "material_name": "Linho", "base_unit": "m",
                 "quantity": "1.5", "unit_cost": "20.000000", "cost": "30.00"},
                {"material_id": button, "material_name": "Botão", "base_unit": "unit",
                 "quantity": "2", "unit_cost": "0.350000", "cost": "0.70"}
            ],
            "labor_cost": "12.00",
            "machine_cost": "3.50",
            "loss_percent": "10.00",
            "materials_cost": "30.70",
            "loss_cost": "3.07",
            "total_cost": "49.27",
            "effective_price": "89.90",
            "margin": "40.63",
            "margin_percent": "45.19",
            "materials_without_cost": []
        })
    );

    // Material sem custo: totais pendentes e o material listado.
    let saved = put_costs(json!({
        "materials": [
            {"material_id": linen, "quantity": "1.5"},
            {"material_id": lining, "quantity": "0.8"}
        ],
        "labor_cost": "12",
        "machine_cost": "3.5",
        "loss_percent": "10"
    }))
    .await?;
    assert_eq!(saved.status(), StatusCode::NO_CONTENT);
    let pending: Value = get_costs().await?.json().await?;
    assert_eq!(pending["materials_without_cost"], json!([lining]));
    assert_eq!(pending["materials"][1]["unit_cost"], Value::Null);
    assert_eq!(pending["materials"][1]["cost"], Value::Null);
    assert_eq!(pending["total_cost"], Value::Null);
    assert_eq!(pending["margin"], Value::Null);
    assert_eq!(pending["labor_cost"], "12.00");

    // Entradas inválidas não alteram a lista gravada.
    for body in [
        json!({"materials": [{"material_id": linen, "quantity": "1"}, {"material_id": linen, "quantity": "2"}], "labor_cost": "0", "machine_cost": "0", "loss_percent": "0"}),
        json!({"materials": [{"material_id": linen, "quantity": "0"}], "labor_cost": "0", "machine_cost": "0", "loss_percent": "0"}),
        json!({"materials": [{"material_id": linen, "quantity": 1}], "labor_cost": "0", "machine_cost": "0", "loss_percent": "0"}),
        json!({"materials": [], "labor_cost": "-1", "machine_cost": "0", "loss_percent": "0"}),
        json!({"materials": [], "labor_cost": "0", "machine_cost": "0", "loss_percent": "100.01"}),
        json!({"materials": [], "labor_cost": "0", "machine_cost": "0"}),
    ] {
        let response = put_costs(body.clone()).await?;
        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body}"
        );
    }
    let unchanged: Value = get_costs().await?.json().await?;
    assert_eq!(unchanged["materials"].as_array().map(Vec::len), Some(2));

    // Material ou variante de outro tenant: 404 sem alterar nada.
    let foreign_material = Uuid::new_v4();
    let response = put_costs(json!({
        "materials": [{"material_id": foreign_material, "quantity": "1"}],
        "labor_cost": "0", "machine_cost": "0", "loss_percent": "0"
    }))
    .await?;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let foreign_costs_url = format!(
        "{application_url}/api/v1/admin/catalog/variants/{}/costs",
        fixture.foreign_variant_id
    );
    let response = client
        .get(&foreign_costs_url)
        .bearer_auth(&token)
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let response = client
        .put(&foreign_costs_url)
        .bearer_auth(&token)
        .json(
            &json!({"materials": [], "labor_cost": "1", "machine_cost": "0", "loss_percent": "0"}),
        )
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let unchanged: Value = get_costs().await?.json().await?;
    assert_eq!(unchanged["materials"].as_array().map(Vec::len), Some(2));
    let response = client.get(&costs_url).send().await?;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    Ok(())
}

const JPEG_PHOTO: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];
const PNG_PHOTO: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01];
const WEBP_PHOTO: &[u8] = b"RIFF\x24\x00\x00\x00WEBPVP8 \x00\x01";

/// ADR-027 (R6): fotos da variante no object storage. Exige o SeaweedFS local e usa um bucket
/// temporário, removido ao final.
#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and local SeaweedFS at TEST_S3_ENDPOINT"]
async fn variant_photos_are_stored_in_object_storage() {
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|_| panic!("test database migrations must apply"));
    let storage = test_storage_client().await;
    let bucket = format!("fdc-photos-{}", Uuid::new_v4());
    storage
        .create_bucket()
        .bucket(&bucket)
        .send()
        .await
        .unwrap_or_else(|error| panic!("temporary photo bucket must be created: {error}"));
    let fixture = std::sync::Arc::new(Fixture::new());
    let setup = insert_fixture(&database, &fixture).await;
    let result = match setup {
        // O fluxo roda numa task: uma asserção que falha vira erro aqui, e a limpeza abaixo
        // acontece mesmo assim, sem deixar bucket nem registros para trás.
        Ok(()) => {
            let (fixture, storage, bucket) = (fixture.clone(), storage.clone(), bucket.clone());
            tokio::spawn(async move { run_photos_server(&fixture, &storage, &bucket).await })
                .await
                .unwrap_or_else(|error| Err(format!("variant photo flow panicked: {error}").into()))
        }
        Err(error) => Err(error),
    };
    let cleanup = cleanup_fixture(&database, &fixture).await;
    let bucket_cleanup = remove_bucket(&storage, &bucket).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("catalog API fixtures must be removed: {error}"));
    bucket_cleanup
        .unwrap_or_else(|error| panic!("temporary photo bucket must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("variant photo flow failed: {error}"));
}

async fn test_storage_client() -> aws_sdk_s3::Client {
    let endpoint =
        env::var("TEST_S3_ENDPOINT").unwrap_or_else(|_| "http://127.0.0.1:8333".to_owned());
    let access_key =
        env::var("TEST_S3_ACCESS_KEY_ID").unwrap_or_else(|_| "fdc-local-access-key".to_owned());
    let secret_key =
        env::var("TEST_S3_SECRET_ACCESS_KEY").unwrap_or_else(|_| "fdc-local-secret-key".to_owned());
    let credentials =
        aws_credential_types::Credentials::new(access_key, secret_key, None, None, "fdc-test");
    let shared = aws_config::defaults(aws_config::BehaviorVersion::latest())
        .region(aws_config::Region::new("us-east-1"))
        .credentials_provider(credentials)
        .load()
        .await;
    aws_sdk_s3::Client::from_conf(
        aws_sdk_s3::config::Builder::from(&shared)
            .endpoint_url(endpoint)
            .force_path_style(true)
            .build(),
    )
}

async fn stored_keys(storage: &aws_sdk_s3::Client, bucket: &str) -> TestResult<Vec<String>> {
    let listed = storage.list_objects_v2().bucket(bucket).send().await?;
    let mut keys = listed
        .contents()
        .iter()
        .filter_map(|object| object.key().map(str::to_owned))
        .collect::<Vec<_>>();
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

async fn run_photos_server(
    fixture: &Fixture,
    storage: &aws_sdk_s3::Client,
    bucket: &str,
) -> TestResult<()> {
    let mut config = AppConfig::from_env()?;
    config.object_storage.bucket = bucket.to_owned();
    let app = build_app(config).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let application_url = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    });
    let result = run_photos_flow(&application_url, fixture, storage, bucket).await;
    server.abort();
    let _ = server.await;
    result
}

fn photo_ids(photos: &Value) -> Vec<&str> {
    photos
        .as_array()
        .map(|photos| {
            photos
                .iter()
                .filter_map(|photo| photo["id"].as_str())
                .collect()
        })
        .unwrap_or_default()
}

async fn run_photos_flow(
    application_url: &str,
    fixture: &Fixture,
    storage: &aws_sdk_s3::Client,
    bucket: &str,
) -> TestResult<()> {
    let client = Client::new();
    let login = client
        .post(format!("{application_url}/api/v1/auth/login"))
        .json(&json!({"email": fixture.email, "password": "catalog-test-password-123"}))
        .send()
        .await?;
    assert_eq!(login.status(), StatusCode::OK);
    let token = login.json::<Value>().await?["access_token"]
        .as_str()
        .ok_or("login response did not contain an access token")?
        .to_owned();
    let selected = client
        .put(format!("{application_url}/api/v1/identity/tenant"))
        .bearer_auth(&token)
        .json(&json!({"tenant_id": fixture.tenant_id}))
        .send()
        .await?;
    assert_eq!(selected.status(), StatusCode::OK);
    let product = created_id(
        client
            .post(format!("{application_url}/api/v1/admin/catalog/products"))
            .bearer_auth(&token)
            .json(&json!({"name": "Vestido", "price": "120.00"}))
            .send()
            .await?,
        "/id",
    )
    .await?;
    let mut variants = Vec::new();
    for sku in ["VESTIDO-P", "VESTIDO-M"] {
        variants.push(
            created_id(
                client
                    .post(format!(
                        "{application_url}/api/v1/admin/catalog/products/{product}/variants"
                    ))
                    .bearer_auth(&token)
                    .json(&json!({"name": sku, "sku": sku, "options": [{"name": "Tamanho", "value": sku}]}))
                    .send()
                    .await?,
                "/id",
            )
            .await?,
        );
    }
    let variant = &variants[0];
    let photos_url =
        |variant: &str| format!("{application_url}/api/v1/admin/catalog/variants/{variant}/photos");
    let upload = |variant: &str, content_type: &'static str, bytes: Vec<u8>| {
        client
            .post(photos_url(variant))
            .bearer_auth(&token)
            .header("content-type", content_type)
            .body(bytes)
            .send()
    };
    let list = |variant: &str| client.get(photos_url(variant)).bearer_auth(&token).send();

    // Upload: o formato vem da assinatura do arquivo, não do tipo declarado.
    let mut uploaded = Vec::new();
    for (bytes, declared, expected) in [
        (JPEG_PHOTO, "image/jpeg", "image/jpeg"),
        (PNG_PHOTO, "image/png", "image/png"),
        (WEBP_PHOTO, "image/jpeg", "image/webp"),
    ] {
        let response = upload(variant, declared, bytes.to_vec()).await?;
        assert_eq!(response.status(), StatusCode::CREATED);
        let photo: Value = response.json().await?;
        assert_eq!(photo["variant_id"], variant.as_str());
        assert_eq!(photo["content_type"], expected);
        assert_eq!(photo["size_bytes"], bytes.len());
        assert_eq!(photo["position"], uploaded.len());
        assert!(photo["created_at"].is_string());
        uploaded.push(
            photo["id"]
                .as_str()
                .ok_or("uploaded photo id missing")?
                .to_owned(),
        );
    }
    let (jpeg, png, webp) = (&uploaded[0], &uploaded[1], &uploaded[2]);
    let listed: Value = list(variant).await?.json().await?;
    assert_eq!(photo_ids(&listed), vec![jpeg, png, webp]);
    let mut expected_keys = uploaded
        .iter()
        .map(|id| {
            format!(
                "tenants/{}/catalog/variants/{variant}/photos/{id}",
                fixture.tenant_id
            )
        })
        .collect::<Vec<_>>();
    expected_keys.sort();
    assert_eq!(stored_keys(storage, bucket).await?, expected_keys);

    let content = client
        .get(format!("{}/{png}", photos_url(variant)))
        .bearer_auth(&token)
        .send()
        .await?;
    assert_eq!(content.status(), StatusCode::OK);
    assert_eq!(content.headers()["content-type"], "image/png");
    assert_eq!(content.headers()["x-content-type-options"], "nosniff");
    assert_eq!(content.bytes().await?.as_ref(), PNG_PHOTO);

    // Arquivos inválidos não chegam ao storage.
    let mut too_large = vec![0_u8; 5 * 1024 * 1024 + 1];
    too_large[..JPEG_PHOTO.len()].copy_from_slice(JPEG_PHOTO);
    for (bytes, code) in [
        (b"GIF89a....".to_vec(), "unsupported_photo_type"),
        (too_large, "photo_too_large"),
        (Vec::new(), "validation_error"),
    ] {
        let response = upload(variant, "image/jpeg", bytes).await?;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(response.json::<Value>().await?["error"]["code"], code);
    }
    assert_eq!(stored_keys(storage, bucket).await?.len(), 3);

    // Reordenação: a primeira foto passa a ser a principal.
    let reorder = |variant: &str, body: Value| {
        client
            .put(photos_url(variant))
            .bearer_auth(&token)
            .json(&body)
            .send()
    };
    let reordered = reorder(variant, json!({"photo_ids": [png, webp, jpeg]})).await?;
    assert_eq!(reordered.status(), StatusCode::NO_CONTENT);
    let listed: Value = list(variant).await?.json().await?;
    assert_eq!(photo_ids(&listed), vec![png, webp, jpeg]);
    assert_eq!(listed[2]["position"], 2);
    for invalid in [
        json!({"photo_ids": [png, webp]}),
        json!({"photo_ids": [png, webp, webp]}),
        json!({"photo_ids": [png, webp, jpeg, Uuid::new_v4()]}),
        json!({"photo_ids": [png, webp, jpeg], "extra": true}),
        json!({}),
    ] {
        assert_eq!(
            reorder(variant, invalid).await?.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }

    // Remoção: fecha a ordem e apaga o objeto.
    let delete = |variant: &str, photo: &str| {
        client
            .delete(format!("{}/{photo}", photos_url(variant)))
            .bearer_auth(&token)
            .send()
    };
    assert_eq!(
        delete(variant, webp).await?.status(),
        StatusCode::NO_CONTENT
    );
    let listed: Value = list(variant).await?.json().await?;
    assert_eq!(photo_ids(&listed), vec![png, jpeg]);
    assert_eq!(listed[1]["position"], 1);
    assert_eq!(stored_keys(storage, bucket).await?.len(), 2);
    assert_eq!(delete(variant, webp).await?.status(), StatusCode::NOT_FOUND);

    // Isolamento: variante de outro tenant e foto acessada por outra variante.
    let foreign = fixture.foreign_variant_id.to_string();
    assert_eq!(list(&foreign).await?.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        upload(&foreign, "image/jpeg", JPEG_PHOTO.to_vec())
            .await?
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        reorder(&foreign, json!({"photo_ids": []})).await?.status(),
        StatusCode::NOT_FOUND
    );
    let other = &variants[1];
    let crossed = client
        .get(format!("{}/{png}", photos_url(other)))
        .bearer_auth(&token)
        .send()
        .await?;
    assert_eq!(crossed.status(), StatusCode::NOT_FOUND);
    assert_eq!(delete(other, png).await?.status(), StatusCode::NOT_FOUND);
    assert_eq!(stored_keys(storage, bucket).await?.len(), 2);
    let anonymous = client.get(photos_url(variant)).send().await?;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

    // Envios concorrentes na mesma variante recebem posições distintas e respeitam o limite.
    let concurrent = futures_join_all(
        (0..22)
            .map(|_| upload(other, "image/png", PNG_PHOTO.to_vec()))
            .collect(),
    )
    .await;
    let mut created = 0;
    for response in concurrent {
        let response = response?;
        match response.status() {
            StatusCode::CREATED => created += 1,
            StatusCode::CONFLICT => assert_eq!(
                response.json::<Value>().await?["error"]["code"],
                "photo_limit_reached"
            ),
            status => return Err(format!("unexpected upload status {status}").into()),
        }
    }
    assert_eq!(created, 20);
    let listed: Value = list(other).await?.json().await?;
    let positions = listed
        .as_array()
        .ok_or("photo list must be an array")?
        .iter()
        .filter_map(|photo| photo["position"].as_u64())
        .collect::<Vec<_>>();
    assert_eq!(positions, (0..20).collect::<Vec<u64>>());
    assert_eq!(stored_keys(storage, bucket).await?.len(), 22);
    Ok(())
}

/// Aguarda todas as requisições em paralelo sem depender de crate extra.
async fn futures_join_all<F, T>(futures: Vec<F>) -> Vec<T>
where
    F: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let handles = futures.into_iter().map(tokio::spawn).collect::<Vec<_>>();
    let mut results = Vec::with_capacity(handles.len());
    for handle in handles {
        match handle.await {
            Ok(result) => results.push(result),
            Err(error) => panic!("concurrent upload task failed: {error}"),
        }
    }
    results
}

/// ADR-027 (R8): foto opcional do produto com PostgreSQL e SeaweedFS reais. Opt-in como o teste das
/// fotos da variante; o fluxo roda numa task para que a limpeza aconteça mesmo quando uma asserção
/// falha.
#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and local SeaweedFS at TEST_S3_ENDPOINT"]
async fn product_photo_is_stored_in_object_storage() {
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|_| panic!("test database migrations must apply"));
    let storage = test_storage_client().await;
    let bucket = format!("fdc-product-photos-{}", Uuid::new_v4());
    storage
        .create_bucket()
        .bucket(&bucket)
        .send()
        .await
        .unwrap_or_else(|error| panic!("temporary photo bucket must be created: {error}"));
    let fixture = std::sync::Arc::new(Fixture::new());
    let reader_id = Uuid::new_v4();
    let reader_email = format!("catalog-reader-{reader_id}@example.test");
    let setup = match insert_fixture(&database, &fixture).await {
        Ok(()) => {
            insert_catalog_reader(&database, fixture.tenant_id, reader_id, &reader_email).await
        }
        Err(error) => Err(error),
    };
    let result = match setup {
        Ok(()) => {
            let (fixture, storage, bucket, reader_email) = (
                fixture.clone(),
                storage.clone(),
                bucket.clone(),
                reader_email.clone(),
            );
            tokio::spawn(async move {
                run_product_photo_server(&fixture, &reader_email, &storage, &bucket).await
            })
            .await
            .unwrap_or_else(|error| Err(format!("product photo flow panicked: {error}").into()))
        }
        Err(error) => Err(error),
    };
    let reader_cleanup = async {
        sqlx::query("DELETE FROM auth_sessions WHERE user_id = $1")
            .bind(reader_id)
            .execute(&database)
            .await?;
        sqlx::query("DELETE FROM memberships WHERE user_id = $1")
            .bind(reader_id)
            .execute(&database)
            .await?;
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(reader_id)
            .execute(&database)
            .await
    }
    .await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    let bucket_cleanup = remove_bucket(&storage, &bucket).await;
    database.close().await;
    reader_cleanup.unwrap_or_else(|error| panic!("catalog reader must be removed: {error}"));
    cleanup.unwrap_or_else(|error| panic!("catalog API fixtures must be removed: {error}"));
    bucket_cleanup
        .unwrap_or_else(|error| panic!("temporary photo bucket must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("product photo flow failed: {error}"));
}

/// Usuário com papel `auditor`: lê o catálogo, mas não o altera.
async fn insert_catalog_reader(
    database: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    email: &str,
) -> TestResult<()> {
    let password_hash = Argon2::default()
        .hash_password(b"catalog-test-password-123")?
        .to_string();
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
        .bind(user_id)
        .bind(email)
        .bind(password_hash)
        .execute(database)
        .await?;
    sqlx::query(
        "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
         VALUES ($1, $2, FALSE, 'auditor')",
    )
    .bind(user_id)
    .bind(tenant_id)
    .execute(database)
    .await?;
    Ok(())
}

async fn run_product_photo_server(
    fixture: &Fixture,
    reader_email: &str,
    storage: &aws_sdk_s3::Client,
    bucket: &str,
) -> TestResult<()> {
    let mut config = AppConfig::from_env()?;
    config.object_storage.bucket = bucket.to_owned();
    let app = build_app(config).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let application_url = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    });
    let result =
        run_product_photo_flow(&application_url, fixture, reader_email, storage, bucket).await;
    server.abort();
    let _ = server.await;
    result
}

async fn catalog_login(
    client: &Client,
    application_url: &str,
    email: &str,
    tenant_id: Uuid,
) -> TestResult<String> {
    let login = client
        .post(format!("{application_url}/api/v1/auth/login"))
        .json(&json!({"email": email, "password": "catalog-test-password-123"}))
        .send()
        .await?;
    assert_eq!(login.status(), StatusCode::OK);
    let token = login.json::<Value>().await?["access_token"]
        .as_str()
        .ok_or("login response did not contain an access token")?
        .to_owned();
    let selected = client
        .put(format!("{application_url}/api/v1/identity/tenant"))
        .bearer_auth(&token)
        .json(&json!({"tenant_id": tenant_id}))
        .send()
        .await?;
    assert_eq!(selected.status(), StatusCode::OK);
    Ok(token)
}

async fn run_product_photo_flow(
    application_url: &str,
    fixture: &Fixture,
    reader_email: &str,
    storage: &aws_sdk_s3::Client,
    bucket: &str,
) -> TestResult<()> {
    const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];
    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00];
    let client = Client::new();
    let token = catalog_login(&client, application_url, &fixture.email, fixture.tenant_id).await?;
    let product_id = created_id(
        client
            .post(format!("{application_url}/api/v1/admin/catalog/products"))
            .bearer_auth(&token)
            .json(&json!({"name": "Camisa com foto", "price": "89.90"}))
            .send()
            .await?,
        "/id",
    )
    .await?;
    let product_url = format!("{application_url}/api/v1/admin/catalog/products/{product_id}");
    let photo_url = format!("{product_url}/photo");
    let put = |url: String, body: Vec<u8>| {
        let client = client.clone();
        let token = token.clone();
        async move {
            client
                .put(url)
                .bearer_auth(token)
                .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                .body(body)
                .send()
                .await
        }
    };
    let product = |token: String| {
        let client = client.clone();
        let url = product_url.clone();
        async move {
            client
                .get(url)
                .bearer_auth(token)
                .send()
                .await?
                .json::<Value>()
                .await
        }
    };

    // A foto é opcional: o produto nasce sem foto, e conteúdo e remoção respondem 404.
    assert_eq!(
        product(token.clone()).await?.get("photo"),
        Some(&Value::Null)
    );
    let missing = client.get(&photo_url).bearer_auth(&token).send().await?;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    let missing = client.delete(&photo_url).bearer_auth(&token).send().await?;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    let uploaded = put(photo_url.clone(), JPEG.to_vec()).await?;
    assert_eq!(uploaded.status(), StatusCode::OK);
    let uploaded: Value = uploaded.json().await?;
    assert_eq!(uploaded["content_type"], "image/jpeg");
    assert_eq!(uploaded["size_bytes"], 10);
    let keys = stored_keys(storage, bucket).await?;
    assert_eq!(keys.len(), 1);
    let prefix = format!(
        "tenants/{}/catalog/products/{product_id}/photo/",
        fixture.tenant_id
    );
    assert!(keys[0].starts_with(&prefix), "{keys:?}");
    assert_eq!(product(token.clone()).await?["photo"], uploaded);
    let listed: Value = client
        .get(format!("{application_url}/api/v1/admin/catalog/products"))
        .bearer_auth(&token)
        .send()
        .await?
        .json()
        .await?;
    let listed_photo = listed
        .as_array()
        .and_then(|products| products.iter().find(|product| product["id"] == product_id))
        .map(|product| product["photo"].clone())
        .ok_or("product must be listed")?;
    assert_eq!(listed_photo, uploaded);

    let content = client.get(&photo_url).bearer_auth(&token).send().await?;
    assert_eq!(content.status(), StatusCode::OK);
    assert_eq!(
        content
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .map(|value| value.as_bytes()),
        Some(&b"image/jpeg"[..])
    );
    // A URL é fixa e a foto pode ser trocada: o navegador revalida em vez de reusar a cópia.
    assert_eq!(
        content
            .headers()
            .get(reqwest::header::CACHE_CONTROL)
            .map(|value| value.as_bytes()),
        Some(&b"private, no-cache"[..])
    );
    assert_eq!(content.bytes().await?.as_ref(), JPEG);

    // Arquivos inválidos e produtos de outro tenant não chegam ao storage.
    let unsupported = put(photo_url.clone(), b"GIF89a....".to_vec()).await?;
    assert_eq!(unsupported.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        unsupported.json::<Value>().await?["error"]["code"],
        "unsupported_photo_type"
    );
    let mut too_large = vec![0_u8; 5 * 1024 * 1024 + 1];
    too_large[..JPEG.len()].copy_from_slice(JPEG);
    let too_large = put(photo_url.clone(), too_large).await?;
    assert_eq!(too_large.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        too_large.json::<Value>().await?["error"]["code"],
        "photo_too_large"
    );
    let foreign_url = format!(
        "{application_url}/api/v1/admin/catalog/products/{}/photo",
        fixture.foreign_product_id
    );
    let foreign = put(foreign_url.clone(), JPEG.to_vec()).await?;
    assert_eq!(foreign.status(), StatusCode::NOT_FOUND);
    let foreign = client.get(&foreign_url).bearer_auth(&token).send().await?;
    assert_eq!(foreign.status(), StatusCode::NOT_FOUND);
    let foreign = client
        .delete(&foreign_url)
        .bearer_auth(&token)
        .send()
        .await?;
    assert_eq!(foreign.status(), StatusCode::NOT_FOUND);
    assert_eq!(stored_keys(storage, bucket).await?, keys);

    // Quem só lê o catálogo vê a foto, mas não a troca nem remove.
    let reader = catalog_login(&client, application_url, reader_email, fixture.tenant_id).await?;
    let read = client.get(&photo_url).bearer_auth(&reader).send().await?;
    assert_eq!(read.status(), StatusCode::OK);
    let denied = client
        .put(&photo_url)
        .bearer_auth(&reader)
        .body(PNG.to_vec())
        .send()
        .await?;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let denied = client
        .delete(&photo_url)
        .bearer_auth(&reader)
        .send()
        .await?;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let anonymous = client.get(&photo_url).send().await?;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(stored_keys(storage, bucket).await?, keys);

    // Envios concorrentes terminam com uma única foto e um único objeto no bucket.
    let concurrent = futures_join_all(
        (0..8)
            .map(|index| {
                put(
                    photo_url.clone(),
                    if index % 2 == 0 { JPEG } else { PNG }.to_vec(),
                )
            })
            .collect(),
    )
    .await;
    for response in concurrent {
        assert_eq!(response?.status(), StatusCode::OK);
    }
    let final_keys = stored_keys(storage, bucket).await?;
    assert_eq!(final_keys.len(), 1, "{final_keys:?}");
    assert_ne!(final_keys, keys);

    let removed = client.delete(&photo_url).bearer_auth(&token).send().await?;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    assert!(stored_keys(storage, bucket).await?.is_empty());
    assert_eq!(
        product(token.clone()).await?.get("photo"),
        Some(&Value::Null)
    );
    Ok(())
}
