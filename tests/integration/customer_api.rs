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
    foreign_owner_id: Uuid,
    auditor_id: Uuid,
    owner_email: String,
    foreign_owner_email: String,
    auditor_email: String,
}

impl Fixture {
    fn new() -> Self {
        let suffix = Uuid::new_v4();
        Self {
            tenant_id: Uuid::new_v4(),
            foreign_tenant_id: Uuid::new_v4(),
            owner_id: Uuid::new_v4(),
            foreign_owner_id: Uuid::new_v4(),
            auditor_id: Uuid::new_v4(),
            owner_email: format!("customers-owner-{suffix}@example.test"),
            foreign_owner_email: format!("customers-foreign-{suffix}@example.test"),
            auditor_email: format!("customers-auditor-{suffix}@example.test"),
        }
    }
}

#[tokio::test]
async fn customer_api_enforces_tenant_permissions_and_privacy_lifecycle() {
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|_| panic!("test database migrations must apply"));
    let fixture = Fixture::new();
    insert_fixture(&database, &fixture)
        .await
        .unwrap_or_else(|error| panic!("customer fixture must be inserted: {error}"));

    let result = run_customer_server(&database, &fixture).await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("customer fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("customer HTTP flow failed: {error}"));
}

async fn run_customer_server(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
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
        "INSERT INTO tenants (id, name, slug) VALUES ($1, 'Customer A', $2), ($3, 'Customer B', $4)",
    )
    .bind(fixture.tenant_id)
    .bind(format!("customers-a-{}", fixture.tenant_id))
    .bind(fixture.foreign_tenant_id)
    .bind(format!("customers-b-{}", fixture.foreign_tenant_id))
    .execute(database)
    .await?;

    let password_hash = Argon2::default()
        .hash_password(b"customers-test-password-123")?
        .to_string();
    for (user_id, email) in [
        (fixture.owner_id, &fixture.owner_email),
        (fixture.foreign_owner_id, &fixture.foreign_owner_email),
        (fixture.auditor_id, &fixture.auditor_email),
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
         VALUES ($1, $2, TRUE, 'owner'), ($3, $4, TRUE, 'owner'), ($5, $2, FALSE, 'auditor')",
    )
    .bind(fixture.owner_id)
    .bind(fixture.tenant_id)
    .bind(fixture.foreign_owner_id)
    .bind(fixture.foreign_tenant_id)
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
    let owner_token = login(
        &client,
        application_url,
        &fixture.owner_email,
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
    let auditor_token = login(
        &client,
        application_url,
        &fixture.auditor_email,
        fixture.tenant_id,
    )
    .await?;

    let unauthenticated = client
        .get(format!("{application_url}/api/v1/admin/customers"))
        .send()
        .await?;
    ensure_status(
        unauthenticated.status(),
        StatusCode::UNAUTHORIZED,
        "require customer authentication",
    )?;

    let invalid_contact = client
        .post(format!("{application_url}/api/v1/admin/customers"))
        .bearer_auth(&owner_token)
        .json(&json!({
            "name": "Invalid contact",
            "contacts": [{"kind": "email", "value": "invalid"}]
        }))
        .send()
        .await?;
    ensure_status(
        invalid_contact.status(),
        StatusCode::UNPROCESSABLE_ENTITY,
        "reject invalid e-mail",
    )?;

    let mut create_body = customer_body("Ada Lovelace", "ada@example.test");
    create_body["tenant_id"] = json!(fixture.foreign_tenant_id);
    let created = client
        .post(format!("{application_url}/api/v1/admin/customers"))
        .bearer_auth(&owner_token)
        .json(&create_body)
        .send()
        .await?;
    ensure_status(created.status(), StatusCode::CREATED, "create customer")?;
    let created: Value = created.json().await?;
    let customer_id = created["id"]
        .as_str()
        .ok_or("customer response did not contain an id")?;
    let persisted_tenant: Uuid =
        sqlx::query_scalar("SELECT tenant_id FROM customers WHERE id = $1")
            .bind(Uuid::parse_str(customer_id)?)
            .fetch_one(database)
            .await?;
    assert_eq!(persisted_tenant, fixture.tenant_id);

    let details = client
        .get(format!(
            "{application_url}/api/v1/admin/customers/{customer_id}"
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    ensure_status(details.status(), StatusCode::OK, "get customer details")?;
    let details: Value = details.json().await?;
    ensure(
        details["contacts"][0]["value"] == "ada@example.test",
        "customer response did not include its contact",
    )?;
    ensure(
        details["addresses"][0]["city"] == "London",
        "customer response did not include its address",
    )?;

    let duplicate = client
        .post(format!("{application_url}/api/v1/admin/customers"))
        .bearer_auth(&owner_token)
        .json(&customer_body("Duplicate", "ADA@example.test"))
        .send()
        .await?;
    ensure_status(
        duplicate.status(),
        StatusCode::CONFLICT,
        "reject duplicate email",
    )?;

    let second_customer = client
        .post(format!("{application_url}/api/v1/admin/customers"))
        .bearer_auth(&owner_token)
        .json(&customer_body("Grace Hopper", "grace@example.test"))
        .send()
        .await?;
    ensure_status(
        second_customer.status(),
        StatusCode::CREATED,
        "create second customer for update rollback scenario",
    )?;

    let list = client
        .get(format!(
            "{application_url}/api/v1/admin/customers?query=Ada&limit=1&offset=0"
        ))
        .bearer_auth(&auditor_token)
        .send()
        .await?;
    ensure_status(list.status(), StatusCode::OK, "list customers")?;
    let list: Value = list.json().await?;
    ensure(
        list.as_array().map(Vec::len) == Some(1),
        "customer search did not return the matching page",
    )?;
    ensure(
        list[0].get("contacts").is_none()
            && list[0].get("addresses").is_none()
            && list[0].get("email").is_none(),
        "customer list exposed contact or address data",
    )?;

    let contact_search = client
        .get(format!(
            "{application_url}/api/v1/admin/customers?query=ada%40example.test"
        ))
        .bearer_auth(&auditor_token)
        .send()
        .await?;
    ensure_status(
        contact_search.status(),
        StatusCode::OK,
        "search customers by contact",
    )?;
    let contact_search: Value = contact_search.json().await?;
    ensure(
        contact_search.as_array().is_some_and(|customers| {
            customers
                .iter()
                .any(|customer| customer["id"] == customer_id)
        }),
        "contact search did not return the matching customer",
    )?;

    let forbidden = client
        .post(format!("{application_url}/api/v1/admin/customers"))
        .bearer_auth(&auditor_token)
        .json(&customer_body("Forbidden", "forbidden@example.test"))
        .send()
        .await?;
    ensure_status(
        forbidden.status(),
        StatusCode::FORBIDDEN,
        "forbid auditor write",
    )?;

    let foreign = client
        .post(format!("{application_url}/api/v1/admin/customers"))
        .bearer_auth(&foreign_token)
        .json(&customer_body("Foreign", "ada@example.test"))
        .send()
        .await?;
    ensure_status(
        foreign.status(),
        StatusCode::CREATED,
        "create foreign customer",
    )?;
    let foreign: Value = foreign.json().await?;
    let foreign_customer_id = foreign["id"]
        .as_str()
        .ok_or("foreign customer response did not contain an id")?;
    let cross_tenant = client
        .get(format!(
            "{application_url}/api/v1/admin/customers/{}",
            foreign_customer_id
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    ensure_status(
        cross_tenant.status(),
        StatusCode::NOT_FOUND,
        "hide cross-tenant customer",
    )?;
    for (method, suffix) in [
        (reqwest::Method::GET, ""),
        (reqwest::Method::PUT, ""),
        (reqwest::Method::POST, "/anonymize"),
    ] {
        let missing = Uuid::new_v4().to_string();
        let mut responses = Vec::new();
        for id in [foreign_customer_id, missing.as_str()] {
            let response = client
                .request(
                    method.clone(),
                    format!("{application_url}/api/v1/admin/customers/{id}{suffix}"),
                )
                .bearer_auth(&owner_token)
                .json(&customer_body("Attempt", "attempt@example.test"))
                .send()
                .await?;
            responses.push((response.status(), response.text().await?));
        }
        assert_eq!(responses[0], responses[1], "{method} customer{suffix}");
        assert_eq!(responses[0].0, StatusCode::NOT_FOUND);
    }

    let tenant_scoped_search = client
        .get(format!(
            "{application_url}/api/v1/admin/customers?query=ada%40example.test"
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    ensure_status(
        tenant_scoped_search.status(),
        StatusCode::OK,
        "search only within active tenant",
    )?;
    let tenant_scoped_search: Value = tenant_scoped_search.json().await?;
    ensure(
        tenant_scoped_search.as_array().is_some_and(|customers| {
            customers
                .iter()
                .any(|customer| customer["id"] == customer_id)
                && customers
                    .iter()
                    .all(|customer| customer["id"] != foreign_customer_id)
        }),
        "search returned a customer outside the active tenant",
    )?;

    let conflicting_update = client
        .put(format!(
            "{application_url}/api/v1/admin/customers/{customer_id}"
        ))
        .bearer_auth(&owner_token)
        .json(&customer_body("Should Roll Back", "grace@example.test"))
        .send()
        .await?;
    ensure_status(
        conflicting_update.status(),
        StatusCode::CONFLICT,
        "reject conflicting customer update",
    )?;
    let after_conflict = client
        .get(format!(
            "{application_url}/api/v1/admin/customers/{customer_id}"
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    ensure_status(
        after_conflict.status(),
        StatusCode::OK,
        "read customer after rejected update",
    )?;
    let after_conflict: Value = after_conflict.json().await?;
    ensure(
        after_conflict["name"] == "Ada Lovelace"
            && after_conflict["contacts"]
                .as_array()
                .is_some_and(|contacts| {
                    contacts
                        .iter()
                        .any(|contact| contact["value"] == "ada@example.test")
                })
            && after_conflict["addresses"][0]["city"] == "London",
        "failed profile update left partially modified customer data",
    )?;

    let corrected = client
        .put(format!(
            "{application_url}/api/v1/admin/customers/{customer_id}"
        ))
        .bearer_auth(&owner_token)
        .json(&customer_body("Ada Byron", "ada.updated@example.test"))
        .send()
        .await?;
    ensure_status(
        corrected.status(),
        StatusCode::OK,
        "correct customer profile",
    )?;
    let corrected: Value = corrected.json().await?;
    ensure(
        corrected["name"] == "Ada Byron"
            && corrected["contacts"].as_array().is_some_and(|contacts| {
                contacts.len() == 2
                    && contacts
                        .iter()
                        .any(|contact| contact["value"] == "ada.updated@example.test")
                    && contacts
                        .iter()
                        .all(|contact| contact["value"] != "ada@example.test")
            })
            && corrected["addresses"][0]["city"] == "London",
        "customer correction did not replace the complete profile",
    )?;

    let anonymized = client
        .post(format!(
            "{application_url}/api/v1/admin/customers/{customer_id}/anonymize"
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    ensure_status(anonymized.status(), StatusCode::OK, "anonymize customer")?;
    let anonymized: Value = anonymized.json().await?;
    ensure(
        anonymized["status"] == "anonymized"
            && anonymized["contacts"].as_array().map(Vec::len) == Some(0)
            && anonymized["addresses"].as_array().map(Vec::len) == Some(0)
            && anonymized["name"] != "Ada Byron",
        "anonymized customer retained personal data",
    )?;

    let repeated_anonymization = client
        .post(format!(
            "{application_url}/api/v1/admin/customers/{customer_id}/anonymize"
        ))
        .bearer_auth(&owner_token)
        .send()
        .await?;
    ensure_status(
        repeated_anonymization.status(),
        StatusCode::OK,
        "repeat anonymization",
    )?;

    let immutable_profile = client
        .put(format!(
            "{application_url}/api/v1/admin/customers/{customer_id}"
        ))
        .bearer_auth(&owner_token)
        .json(&customer_body("Reidentified", "ada@example.test"))
        .send()
        .await?;
    ensure_status(
        immutable_profile.status(),
        StatusCode::CONFLICT,
        "prevent editing anonymized customer",
    )?;

    let anonymized_filter = client
        .get(format!(
            "{application_url}/api/v1/admin/customers?status=anonymized"
        ))
        .bearer_auth(&auditor_token)
        .send()
        .await?;
    ensure_status(
        anonymized_filter.status(),
        StatusCode::OK,
        "filter anonymized customers",
    )?;
    let anonymized_filter: Value = anonymized_filter.json().await?;
    ensure(
        anonymized_filter.as_array().is_some_and(|customers| {
            customers
                .iter()
                .any(|customer| customer["id"] == customer_id)
        }),
        "anonymized customer status filter returned no matching profile",
    )?;

    let released_email = client
        .post(format!("{application_url}/api/v1/admin/customers"))
        .bearer_auth(&owner_token)
        .json(&customer_body("New Ada", "ada@example.test"))
        .send()
        .await?;
    ensure_status(
        released_email.status(),
        StatusCode::CREATED,
        "reuse anonymized customer email",
    )?;

    let customer_rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM customers WHERE tenant_id = $1")
            .bind(fixture.tenant_id)
            .fetch_one(database)
            .await?;
    ensure(
        customer_rows == 3,
        "customer identity was deleted instead of retained after anonymization",
    )?;
    Ok(())
}

async fn login(
    client: &Client,
    application_url: &str,
    email: &str,
    tenant_id: Uuid,
) -> TestResult<String> {
    let response = client
        .post(format!("{application_url}/api/v1/auth/login"))
        .json(&json!({"email": email, "password": "customers-test-password-123"}))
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

fn customer_body(name: &str, email: &str) -> Value {
    json!({
        "name": name,
        "contacts": [
            {"kind": "email", "value": email, "is_primary": true},
            {"kind": "phone", "value": "+44 20 7946 0958", "is_primary": true}
        ],
        "addresses": [{
            "label": "Home",
            "street": "12 St James's Square",
            "complement": null,
            "city": "London",
            "region": "London",
            "postal_code": "SW1Y 4LB",
            "country_code": "GB"
        }]
    })
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query("DELETE FROM auth_sessions WHERE user_id IN ($1, $2, $3)")
        .bind(fixture.owner_id)
        .bind(fixture.foreign_owner_id)
        .bind(fixture.auditor_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM tenants WHERE id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM users WHERE id IN ($1, $2, $3)")
        .bind(fixture.owner_id)
        .bind(fixture.foreign_owner_id)
        .bind(fixture.auditor_id)
        .execute(database)
        .await?;
    Ok(())
}
