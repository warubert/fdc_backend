use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
    identity::TenantId,
    promotions::{
        application::{CouponRedemptionService, RedeemCoupon},
        infrastructure::PgPromotionsRepository,
    },
};
use reqwest::{Client, StatusCode};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{env, error::Error, sync::Arc};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

struct Fixture {
    tenant_id: Uuid,
    foreign_tenant_id: Uuid,
    owner_id: Uuid,
    auditor_id: Uuid,
    foreign_owner_id: Uuid,
    owner_email: String,
    auditor_email: String,
    foreign_owner_email: String,
    variant_id: Uuid,
    material_id: Uuid,
}

impl Fixture {
    fn new() -> Self {
        let suffix = Uuid::new_v4();
        Self {
            tenant_id: Uuid::new_v4(),
            foreign_tenant_id: Uuid::new_v4(),
            owner_id: Uuid::new_v4(),
            auditor_id: Uuid::new_v4(),
            foreign_owner_id: Uuid::new_v4(),
            owner_email: format!("cycle10-owner-{suffix}@example.test"),
            auditor_email: format!("cycle10-auditor-{suffix}@example.test"),
            foreign_owner_email: format!("cycle10-foreign-{suffix}@example.test"),
            variant_id: Uuid::new_v4(),
            material_id: Uuid::new_v4(),
        }
    }
}

#[tokio::test]
async fn coupons_stock_thresholds_and_notifications_are_authorized_idempotent_and_tenant_scoped() {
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
                panic!("cycle 10 fixture setup failed: {error}; cleanup failed: {cleanup_error}")
            });
        panic!("cycle 10 fixture must be inserted: {error}");
    }

    let result = run_server(&database, &fixture).await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("cycle 10 fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("cycle 10 HTTP flow failed: {error}"));
}

#[tokio::test]
async fn the_admin_sees_how_many_times_each_coupon_was_redeemed() {
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|error| panic!("test database migrations must apply: {error}"));
    let fixture = Fixture::new();
    let result: TestResult<()> = async {
        insert_fixture(&database, &fixture).await?;
        let app = build_app(AppConfig::from_env()?).await?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", listener.local_addr()?);
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
        });
        let result = redemption_count_flow(&url, &database, &fixture).await;
        server.abort();
        let _ = server.await;
        result
    }
    .await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("redemption count fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("redemption count flow failed: {error}"));
}

async fn redemption_count_flow(url: &str, database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    let client = Client::new();
    let owner = login(&client, url, &fixture.owner_email, fixture.tenant_id).await?;
    let foreign = login(
        &client,
        url,
        &fixture.foreign_owner_email,
        fixture.foreign_tenant_id,
    )
    .await?;
    let coupons = format!("{url}/api/v1/admin/coupons");
    let body = json!({
        "code": "COUNTED",
        "discount_type": "fixed_brl",
        "discount_value": "5",
        "status": "active"
    });
    let created: Value = client
        .post(&coupons)
        .bearer_auth(&owner)
        .json(&body)
        .send()
        .await?
        .json()
        .await?;
    ensure(created["redemption_count"] == 0, "new coupons have no uses")?;
    let id = created["id"].as_str().ok_or("coupon without id")?;
    // O mesmo código na outra loja não recebe os usos desta.
    client
        .post(&coupons)
        .bearer_auth(&foreign)
        .json(&body)
        .send()
        .await?
        .error_for_status()?;

    let service =
        CouponRedemptionService::new(Arc::new(PgPromotionsRepository::new(database.clone())));
    for index in 0..3 {
        service
            .redeem(RedeemCoupon {
                tenant_id: TenantId(fixture.tenant_id),
                code: "COUNTED".to_owned(),
                customer_id: None,
                subtotal: Decimal::TEN,
                idempotency_key: format!("count-{index}"),
                now_unix: 0,
            })
            .await?;
    }
    let one = format!("{coupons}/{id}");
    for (operation, request, expected) in [
        ("detail", client.get(&one), 3),
        ("update", client.put(&one).json(&body), 3),
        ("archive", client.delete(&one), 3),
    ] {
        let response: Value = request.bearer_auth(&owner).send().await?.json().await?;
        ensure(
            response["redemption_count"] == expected,
            format!("{operation}: {response}"),
        )?;
    }
    for (token, expected) in [(&owner, 3), (&foreign, 0)] {
        let listed: Value = client
            .get(&coupons)
            .bearer_auth(token)
            .send()
            .await?
            .json()
            .await?;
        ensure(
            listed[0]["redemption_count"] == expected,
            format!("list: {listed}"),
        )?;
    }
    Ok(())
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
         VALUES ($1, 'Cycle 10', $2), ($3, 'Cycle 10 Foreign', $4)",
    )
    .bind(fixture.tenant_id)
    .bind(format!("cycle10-{}", fixture.tenant_id))
    .bind(fixture.foreign_tenant_id)
    .bind(format!("cycle10-{}", fixture.foreign_tenant_id))
    .execute(database)
    .await?;
    let password_hash = Argon2::default()
        .hash_password(b"cycle10-test-password-123")?
        .to_string();
    for (user_id, email) in [
        (fixture.owner_id, &fixture.owner_email),
        (fixture.auditor_id, &fixture.auditor_email),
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
                ($4, $5, TRUE, 'owner')",
    )
    .bind(fixture.owner_id)
    .bind(fixture.tenant_id)
    .bind(fixture.auditor_id)
    .bind(fixture.foreign_owner_id)
    .bind(fixture.foreign_tenant_id)
    .execute(database)
    .await?;

    let product_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO catalog_products (id, tenant_id, name, slug, status) \
         VALUES ($1, $2, 'Cycle 10 product', $3, 'active')",
    )
    .bind(product_id)
    .bind(fixture.tenant_id)
    .bind(format!("cycle10-product-{}", fixture.tenant_id))
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO catalog_variants \
         (id, tenant_id, product_id, sku, option_signature, name, price) \
         VALUES ($1, $2, $3, $4, '', $4, 10.00)",
    )
    .bind(fixture.variant_id)
    .bind(fixture.tenant_id)
    .bind(product_id)
    .bind(format!("C10-{}", fixture.tenant_id))
    .execute(database)
    .await?;
    let category_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO materials_categories (id, tenant_id, name) VALUES ($1, $2, 'Insumos C10')",
    )
    .bind(category_id)
    .bind(fixture.tenant_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO materials (id, tenant_id, category_id, name, base_unit_code, unit_dimension) \
         VALUES ($1, $2, $3, 'Material C10', 'kg', 'mass')",
    )
    .bind(fixture.material_id)
    .bind(fixture.tenant_id)
    .bind(category_id)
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
    let foreign_token = login(
        &client,
        application_url,
        &fixture.foreign_owner_email,
        fixture.foreign_tenant_id,
    )
    .await?;

    let unauthenticated_notifications = client
        .get(format!("{application_url}/api/v1/admin/notifications"))
        .send()
        .await?;
    ensure_status(
        unauthenticated_notifications.status(),
        StatusCode::UNAUTHORIZED,
        "require notification authentication",
    )?;

    let unknown_threshold = client
        .get(format!(
            "{application_url}/api/v1/admin/inventory/variants/{}/low-stock-threshold",
            Uuid::new_v4()
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    ensure_status(
        unknown_threshold.status(),
        StatusCode::NOT_FOUND,
        "hide unknown or cross-tenant stock item",
    )?;

    let created_response = client
        .post(format!("{application_url}/api/v1/admin/coupons"))
        .bearer_auth(&owner_token)
        .json(&json!({
            "code": "summer15",
            "discount_type": "percentage",
            "discount_value": "15",
            "starts_at": 1798761600,
            "expires_at": 1801440000,
            "usage_limit": 100,
            "per_customer_limit": 1,
            "priority": 10,
            "status": "active",
            "tenant_id": fixture.foreign_tenant_id
        }))
        .send()
        .await?;
    ensure_status(
        created_response.status(),
        StatusCode::CREATED,
        "create coupon",
    )?;
    let coupon: Value = created_response.json().await?;
    let coupon_id = coupon["id"]
        .as_str()
        .ok_or("coupon response did not contain an id")?;
    ensure(
        coupon["starts_at"].as_i64() == Some(1798761600)
            && coupon["expires_at"].as_i64() == Some(1801440000),
        "coupon validity timestamps were not preserved exactly",
    )?;

    let archived_on_create = client
        .post(format!("{application_url}/api/v1/admin/coupons"))
        .bearer_auth(&owner_token)
        .json(&json!({
            "code": "ARCHIVED-ON-CREATE",
            "discount_type": "percentage",
            "discount_value": "10",
            "status": "archived"
        }))
        .send()
        .await?;
    ensure_status(
        archived_on_create.status(),
        StatusCode::UNPROCESSABLE_ENTITY,
        "archive coupons only through the archive operation",
    )?;

    let duplicate = client
        .post(format!("{application_url}/api/v1/admin/coupons"))
        .bearer_auth(&owner_token)
        .json(&json!({
            "code": "SUMMER15",
            "discount_type": "percentage",
            "discount_value": "10",
            "status": "draft"
        }))
        .send()
        .await?;
    ensure_status(
        duplicate.status(),
        StatusCode::CONFLICT,
        "enforce tenant coupon code uniqueness",
    )?;

    let invalid = client
        .post(format!("{application_url}/api/v1/admin/coupons"))
        .bearer_auth(&owner_token)
        .json(&json!({
            "code": "INVALID",
            "discount_type": "percentage",
            "discount_value": "101",
            "status": "active"
        }))
        .send()
        .await?;
    ensure_status(
        invalid.status(),
        StatusCode::UNPROCESSABLE_ENTITY,
        "reject invalid coupon discount",
    )?;

    let foreign_coupon = client
        .get(format!(
            "{application_url}/api/v1/admin/coupons/{coupon_id}"
        ))
        .bearer_auth(&foreign_token)
        .send()
        .await?;
    ensure_status(
        foreign_coupon.status(),
        StatusCode::NOT_FOUND,
        "hide cross-tenant coupon",
    )?;
    let foreign_coupon_list = client
        .get(format!(
            "{application_url}/api/v1/admin/coupons?tenant_id={}",
            fixture.tenant_id
        ))
        .bearer_auth(&foreign_token)
        .send()
        .await?;
    assert_eq!(foreign_coupon_list.status(), StatusCode::OK);
    let foreign_coupon_list: Vec<Value> = foreign_coupon_list.json().await?;
    assert!(foreign_coupon_list.is_empty());
    for method in [
        reqwest::Method::GET,
        reqwest::Method::PUT,
        reqwest::Method::DELETE,
    ] {
        let missing = Uuid::new_v4().to_string();
        let mut responses = Vec::new();
        for id in [coupon_id, missing.as_str()] {
            let response = client
                .request(
                    method.clone(),
                    format!("{application_url}/api/v1/admin/coupons/{id}"),
                )
                .bearer_auth(&foreign_token)
                .json(&json!({
                    "code": "ATTEMPT",
                    "discount_type": "percentage",
                    "discount_value": "10",
                    "status": "draft"
                }))
                .send()
                .await?;
            responses.push((response.status(), response.text().await?));
        }
        assert_eq!(responses[0], responses[1], "{method} coupon");
        assert_eq!(responses[0].0, StatusCode::NOT_FOUND);
    }

    let forbidden = client
        .post(format!("{application_url}/api/v1/admin/coupons"))
        .bearer_auth(&auditor_token)
        .json(&json!({
            "code": "AUDITOR",
            "discount_type": "fixed_brl",
            "discount_value": "5.00",
            "status": "draft"
        }))
        .send()
        .await?;
    ensure_status(
        forbidden.status(),
        StatusCode::FORBIDDEN,
        "require coupon management permission",
    )?;
    let audit_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE entity_type = 'coupon' AND entity_id = $1",
    )
    .bind(Uuid::parse_str(coupon_id)?)
    .fetch_one(database)
    .await?;
    ensure(audit_count == 1, "coupon creation was not audited")?;
    let archived_on_update = put_json(
        &client,
        &owner_token,
        &format!("{application_url}/api/v1/admin/coupons/{coupon_id}"),
        json!({
            "code": "SUMMER15",
            "discount_type": "percentage",
            "discount_value": "15",
            "status": "archived"
        }),
    )
    .await?;
    ensure_status(
        archived_on_update.status(),
        StatusCode::UNPROCESSABLE_ENTITY,
        "archive coupons only through the archive operation",
    )?;

    let updated_coupon = put_json(
        &client,
        &owner_token,
        &format!("{application_url}/api/v1/admin/coupons/{coupon_id}"),
        json!({
            "code": "summer20",
            "discount_type": "fixed_brl",
            "discount_value": "20.00",
            "usage_limit": 50,
            "per_customer_limit": 1,
            "priority": 20,
            "status": "inactive"
        }),
    )
    .await?;
    ensure_status(updated_coupon.status(), StatusCode::OK, "update coupon")?;
    let archived_coupon = client
        .delete(format!(
            "{application_url}/api/v1/admin/coupons/{coupon_id}"
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    ensure_status(archived_coupon.status(), StatusCode::OK, "archive coupon")?;
    let archived_coupon: Value = archived_coupon.json().await?;
    ensure(
        archived_coupon["status"] == "archived",
        "coupon deletion must preserve an archived record",
    )?;
    let audit_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE entity_type = 'coupon' AND entity_id = $1",
    )
    .bind(Uuid::parse_str(coupon_id)?)
    .fetch_one(database)
    .await?;
    ensure(
        audit_count == 3,
        "coupon update and archive were not audited",
    )?;

    let variant_threshold = put_json(
        &client,
        &owner_token,
        &format!(
            "{application_url}/api/v1/admin/inventory/variants/{}/low-stock-threshold",
            fixture.variant_id
        ),
        json!({"threshold": "5"}),
    )
    .await?;
    ensure_status(
        variant_threshold.status(),
        StatusCode::OK,
        "configure finished-goods threshold",
    )?;

    let material_threshold = put_json(
        &client,
        &owner_token,
        &format!(
            "{application_url}/api/v1/admin/inventory/materials/{}/low-stock-threshold",
            fixture.material_id
        ),
        json!({"threshold": "3.5"}),
    )
    .await?;
    ensure_status(
        material_threshold.status(),
        StatusCode::OK,
        "configure material threshold",
    )?;
    let repeated_material_threshold = put_json(
        &client,
        &owner_token,
        &format!(
            "{application_url}/api/v1/admin/inventory/materials/{}/low-stock-threshold",
            fixture.material_id
        ),
        json!({"threshold": "3.5"}),
    )
    .await?;
    ensure_status(
        repeated_material_threshold.status(),
        StatusCode::OK,
        "idempotently repeat material threshold",
    )?;

    let variant_inbound = record_variant_movement(
        &client,
        application_url,
        &owner_token,
        fixture.variant_id,
        "inbound",
        6,
        Uuid::new_v4(),
    )
    .await?;
    ensure_status(
        variant_inbound.status(),
        StatusCode::CREATED,
        "record initial product stock",
    )?;
    let outbound_key = Uuid::new_v4();
    let variant_outbound = record_variant_movement(
        &client,
        application_url,
        &owner_token,
        fixture.variant_id,
        "outbound",
        2,
        outbound_key,
    )
    .await?;
    ensure_status(
        variant_outbound.status(),
        StatusCode::CREATED,
        "cross product threshold",
    )?;
    let replay = record_variant_movement(
        &client,
        application_url,
        &owner_token,
        fixture.variant_id,
        "outbound",
        2,
        outbound_key,
    )
    .await?;
    ensure_status(replay.status(), StatusCode::OK, "replay stock movement")?;

    let material_inbound = record_material_movement(
        &client,
        application_url,
        &owner_token,
        fixture.material_id,
        "inbound",
        "5",
        Uuid::new_v4(),
    )
    .await?;
    ensure_status(
        material_inbound.status(),
        StatusCode::CREATED,
        "record initial material stock",
    )?;
    let material_outbound = record_material_movement(
        &client,
        application_url,
        &owner_token,
        fixture.material_id,
        "outbound",
        "2",
        Uuid::new_v4(),
    )
    .await?;
    ensure_status(
        material_outbound.status(),
        StatusCode::CREATED,
        "cross material threshold",
    )?;

    let supplier_response = client
        .post(format!(
            "{application_url}/api/v1/admin/procurement/suppliers"
        ))
        .bearer_auth(&owner_token)
        .json(&json!({
            "name": "Cycle 10 supplier",
            "contact_name": null,
            "email": null,
            "phone": null,
            "notes": null
        }))
        .send()
        .await?;
    ensure_status(
        supplier_response.status(),
        StatusCode::CREATED,
        "create supplier for receipt event",
    )?;
    let supplier: Value = supplier_response.json().await?;
    let supplier_id = supplier["id"]
        .as_str()
        .ok_or("supplier response did not contain an id")?;
    let order_response = client
        .post(format!("{application_url}/api/v1/admin/procurement/orders"))
        .bearer_auth(&owner_token)
        .json(&json!({
            "supplier_id": supplier_id,
            "items": [{
                "material_id": fixture.material_id,
                "quantity": "1",
                "unit_code": "kg",
                "unit_cost": "5.00"
            }],
            "freight": "0",
            "discount": "0",
            "additional_costs": "0"
        }))
        .send()
        .await?;
    ensure_status(
        order_response.status(),
        StatusCode::CREATED,
        "create purchase order for receipt event",
    )?;
    let order: Value = order_response.json().await?;
    let order_id = order["id"]
        .as_str()
        .ok_or("purchase order response did not contain an id")?;
    let order_item_id = order["items"][0]["id"]
        .as_str()
        .ok_or("purchase order response did not contain an item id")?;
    let approval = client
        .post(format!(
            "{application_url}/api/v1/admin/procurement/orders/{order_id}/approve"
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    ensure_status(approval.status(), StatusCode::OK, "approve purchase order")?;
    let receipt_key = Uuid::new_v4();
    let receipt = receive_order(
        &client,
        application_url,
        &owner_token,
        order_id,
        order_item_id,
        receipt_key,
    )
    .await?;
    ensure_status(
        receipt.status(),
        StatusCode::CREATED,
        "record purchase receipt",
    )?;
    let receipt_replay = receive_order(
        &client,
        application_url,
        &owner_token,
        order_id,
        order_item_id,
        receipt_key,
    )
    .await?;
    ensure_status(
        receipt_replay.status(),
        StatusCode::OK,
        "replay purchase receipt",
    )?;

    let owner_notifications = client
        .get(format!(
            "{application_url}/api/v1/admin/notifications?limit=10"
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    ensure_status(
        owner_notifications.status(),
        StatusCode::OK,
        "list owner's notifications",
    )?;
    let owner_notifications: Value = owner_notifications.json().await?;
    ensure(
        owner_notifications.as_array().map(Vec::len) == Some(5),
        "expected low-stock transition and purchase-receipt notifications without duplicates",
    )?;
    let notification_id = owner_notifications[0]["id"]
        .as_str()
        .ok_or("notification response did not contain an id")?;
    let foreign_notifications = client
        .get(format!(
            "{application_url}/api/v1/admin/notifications?tenant_id={}",
            fixture.tenant_id
        ))
        .bearer_auth(&foreign_token)
        .send()
        .await?;
    assert_eq!(foreign_notifications.status(), StatusCode::OK);
    let foreign_notifications: Vec<Value> = foreign_notifications.json().await?;
    assert!(foreign_notifications.is_empty());
    let foreign_recipient_read = client
        .put(format!(
            "{application_url}/api/v1/admin/notifications/{notification_id}/read"
        ))
        .bearer_auth(&auditor_token)
        .send()
        .await?;
    ensure_status(
        foreign_recipient_read.status(),
        StatusCode::NOT_FOUND,
        "hide another member's notification",
    )?;
    let cross_tenant_read = client
        .put(format!(
            "{application_url}/api/v1/admin/notifications/{notification_id}/read"
        ))
        .bearer_auth(&foreign_token)
        .send()
        .await?;
    let unknown_read = client
        .put(format!(
            "{application_url}/api/v1/admin/notifications/{}/read",
            Uuid::new_v4()
        ))
        .bearer_auth(&foreign_token)
        .send()
        .await?;
    assert_eq!(cross_tenant_read.status(), StatusCode::NOT_FOUND);
    assert_eq!(unknown_read.status(), StatusCode::NOT_FOUND);
    assert_eq!(cross_tenant_read.text().await?, unknown_read.text().await?);
    let marked_read = client
        .put(format!(
            "{application_url}/api/v1/admin/notifications/{notification_id}/read"
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    ensure_status(
        marked_read.status(),
        StatusCode::OK,
        "mark notification read",
    )?;

    let auditor_notifications = client
        .get(format!(
            "{application_url}/api/v1/admin/notifications?unread=true"
        ))
        .bearer_auth(&auditor_token)
        .send()
        .await?;
    ensure_status(
        auditor_notifications.status(),
        StatusCode::OK,
        "list auditor's own notifications",
    )?;
    let auditor_notifications: Value = auditor_notifications.json().await?;
    ensure(
        auditor_notifications.as_array().map(Vec::len) == Some(5),
        "active tenant members should receive independent inbox entries",
    )?;
    ensure(
        auditor_notifications
            .as_array()
            .is_some_and(|items| items.iter().all(|item| item["read_at"].is_null())),
        "reading a notification for one member must not mark another member's copy",
    )?;
    Ok(())
}

async fn record_variant_movement(
    client: &Client,
    application_url: &str,
    token: &str,
    variant_id: Uuid,
    movement_type: &str,
    quantity: i64,
    idempotency_key: Uuid,
) -> TestResult<reqwest::Response> {
    Ok(client
        .post(format!(
            "{application_url}/api/v1/admin/inventory/variants/{variant_id}/movements"
        ))
        .bearer_auth(token)
        .header("Idempotency-Key", idempotency_key.to_string())
        .json(&json!({
            "movement_type": movement_type,
            "quantity": quantity,
            "reason": if movement_type == "inbound" { "opening_stock" } else { "loss" }
        }))
        .send()
        .await?)
}

async fn record_material_movement(
    client: &Client,
    application_url: &str,
    token: &str,
    material_id: Uuid,
    movement_type: &str,
    quantity: &str,
    idempotency_key: Uuid,
) -> TestResult<reqwest::Response> {
    Ok(client
        .post(format!(
            "{application_url}/api/v1/admin/inventory/materials/{material_id}/movements"
        ))
        .bearer_auth(token)
        .header("Idempotency-Key", idempotency_key.to_string())
        .json(&json!({
            "movement_type": movement_type,
            "quantity": quantity,
            "unit_code": "kg",
            "reason": if movement_type == "inbound" { "opening_stock" } else { "loss" }
        }))
        .send()
        .await?)
}

async fn receive_order(
    client: &Client,
    application_url: &str,
    token: &str,
    order_id: &str,
    order_item_id: &str,
    idempotency_key: Uuid,
) -> TestResult<reqwest::Response> {
    Ok(client
        .post(format!(
            "{application_url}/api/v1/admin/procurement/orders/{order_id}/receipts"
        ))
        .bearer_auth(token)
        .header("Idempotency-Key", idempotency_key.to_string())
        .json(&json!({
            "items": [{
                "purchase_order_item_id": order_item_id,
                "quantity": "1"
            }]
        }))
        .send()
        .await?)
}

async fn put_json(
    client: &Client,
    token: &str,
    url: &str,
    body: Value,
) -> TestResult<reqwest::Response> {
    Ok(client
        .put(url)
        .bearer_auth(token)
        .json(&body)
        .send()
        .await?)
}

async fn login(
    client: &Client,
    application_url: &str,
    email: &str,
    tenant_id: Uuid,
) -> TestResult<String> {
    let response = client
        .post(format!("{application_url}/api/v1/auth/login"))
        .json(&json!({"email": email, "password": "cycle10-test-password-123"}))
        .send()
        .await?;
    ensure_status(
        response.status(),
        StatusCode::OK,
        "authenticate fixture user",
    )?;
    let body: Value = response.json().await?;
    let token = body["access_token"]
        .as_str()
        .ok_or("login response did not contain an access token")?
        .to_owned();
    let selected = client
        .put(format!("{application_url}/api/v1/identity/tenant"))
        .bearer_auth(&token)
        .json(&json!({"tenant_id": tenant_id}))
        .send()
        .await?;
    ensure_status(selected.status(), StatusCode::OK, "select fixture tenant")?;
    Ok(token)
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    for statement in [
        "DELETE FROM promotions_coupon_redemptions WHERE tenant_id = ANY($1)",
        "DELETE FROM promotions_coupons WHERE tenant_id = ANY($1)",
    ] {
        sqlx::query(statement)
            .bind([fixture.tenant_id, fixture.foreign_tenant_id].as_slice())
            .execute(database)
            .await?;
    }
    sqlx::query("DELETE FROM auth_sessions WHERE user_id = ANY($1)")
        .bind(
            [
                fixture.owner_id,
                fixture.auditor_id,
                fixture.foreign_owner_id,
            ]
            .as_slice(),
        )
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM procurement_receipts WHERE tenant_id = $1")
        .bind(fixture.tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM procurement_purchase_orders WHERE tenant_id = $1")
        .bind(fixture.tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM procurement_suppliers WHERE tenant_id = $1")
        .bind(fixture.tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM inventory_material_stock_movements WHERE tenant_id = $1")
        .bind(fixture.tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM inventory_material_stock_balances WHERE tenant_id = $1")
        .bind(fixture.tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM materials_unit_conversions WHERE tenant_id = $1")
        .bind(fixture.tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM materials WHERE tenant_id = $1")
        .bind(fixture.tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM materials_categories WHERE tenant_id = $1")
        .bind(fixture.tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM tenants WHERE id = ANY($1)")
        .bind([fixture.tenant_id, fixture.foreign_tenant_id].as_slice())
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM users WHERE id = ANY($1)")
        .bind(
            [
                fixture.owner_id,
                fixture.auditor_id,
                fixture.foreign_owner_id,
            ]
            .as_slice(),
        )
        .execute(database)
        .await?;
    Ok(())
}

fn ensure_status(actual: StatusCode, expected: StatusCode, operation: &str) -> TestResult<()> {
    ensure(
        actual == expected,
        format!("{operation}: expected {expected}, got {actual}"),
    )
}

fn ensure(condition: bool, message: impl Into<String>) -> TestResult<()> {
    if condition {
        Ok(())
    } else {
        Err(message.into().into())
    }
}
