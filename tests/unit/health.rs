use super::router;
use crate::bootstrap::{AppState, connect_database, run_migrations};
use crate::identity::{
    application::{IdentityRepository, IdentityService},
    infrastructure::PgIdentityRepository,
    recovery::{
        PasswordRecoveryRepository, PasswordRecoveryService, RecoveryEmailSender,
        smtp::SmtpRecoveryEmailSender,
    },
    session_refresh::{SessionRefreshRepository, SessionRefreshService},
    team::{TeamRepository, TeamService},
};
use crate::presentation::session_cookie::RefreshCookiePolicy;
use crate::{
    application::SystemClock,
    consumers::{
        application::ConsumerAccountService,
        infrastructure::{
            ConsumerCheckoutAddressBook, CustomersProfileAdapter, PgConsumerAccountRepository,
        },
        recovery::ConsumerPasswordRecoveryService,
    },
    content::{
        application::{ContentService, PublicContentService},
        infrastructure::PgContentRepository,
    },
    storefront::{
        application::{
            PublicCatalogService, PublicStorefrontService, StorefrontResolver, StorefrontService,
        },
        infrastructure::PgStorefrontRepository,
    },
};
use crate::{
    catalog::{application::CatalogService, infrastructure::PgCatalogRepository},
    customers::{application::CustomersService, infrastructure::PgCustomersRepository},
    inventory::{
        application::{InventoryRepository, InventoryService, MaterialStockRepository},
        infrastructure::PgInventoryRepository,
    },
    materials::{
        application::{MaterialsRepository, MaterialsService},
        infrastructure::PgMaterialsRepository,
    },
    media::infrastructure::S3PhotoStorage,
    notifications::{application::NotificationsService, infrastructure::PgNotificationRepository},
    order_transactions::PgOrderTransactions,
    procurement::{application::ProcurementService, infrastructure::PgProcurementRepository},
    promotions::{
        application::{CouponEvaluationService, PromotionsService},
        infrastructure::PgPromotionsRepository,
    },
    sales::{
        admin::OrderAdminService,
        application::CartService,
        checkout::CheckoutService,
        infrastructure::{PgCartRepository, PgOrderReader},
    },
    shipping::{
        application::{ShippingQuoteService, ShippingRulesService},
        carrier_service::CarrierService,
        infrastructure::carrier::PgCarrierRepository,
        infrastructure::{ConsumerPostalCodeAdapter, PgShippingRepository, SalesCartQuoteSource},
    },
    shipping::{
        infrastructure::{ShippingCheckoutAdapter, shipments::PgShipmentRepository},
        shipments::ShipmentService,
    },
};
use argon2::PasswordHasher;
use aws_config::BehaviorVersion;
use aws_credential_types::Credentials;
use aws_sdk_s3::Client as S3Client;
use axum::{body::Body, http::Request};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::{
    env,
    io::{self, Write},
    sync::{Arc, Mutex},
    time::Duration,
};
use tower::ServiceExt;
use tracing_subscriber::fmt::writer::MakeWriter;

async fn test_state() -> AppState {
    let database = PgPoolOptions::new()
        .connect_lazy("postgres://fdc:fdc@127.0.0.1/fdc")
        .unwrap_or_else(|error| panic!("test database URL must be valid: {error}"));
    database.close().await;
    test_state_with_recovery(database, None).await
}

async fn test_state_with_recovery(
    database: PgPool,
    recovery_email_sender: Option<Arc<dyn RecoveryEmailSender>>,
) -> AppState {
    let object_storage =
        test_object_storage_client("http://127.0.0.1:1", "test-access-key", "test-secret-key")
            .await;
    test_state_with_storage(
        database,
        recovery_email_sender,
        object_storage,
        "test-bucket".to_owned(),
    )
    .await
}

async fn test_state_with_storage(
    database: PgPool,
    recovery_email_sender: Option<Arc<dyn RecoveryEmailSender>>,
    object_storage: S3Client,
    bucket: String,
) -> AppState {
    let repository = Arc::new(PgIdentityRepository::new(database.clone()));
    let identity_repository: Arc<dyn IdentityRepository> = repository.clone();
    let recovery_repository: Arc<dyn PasswordRecoveryRepository> = repository.clone();
    let team_repository: Arc<dyn TeamRepository> = repository.clone();
    let refresh_repository: Arc<dyn SessionRefreshRepository> = repository;
    let identity = IdentityService::new(
        identity_repository,
        b"test-jwt-signing-secret-that-is-long-enough",
    )
    .unwrap_or_else(|error| panic!("test JWT secret must be valid: {error}"));
    let team = TeamService::new(identity.clone(), team_repository);
    let inventory_repository = Arc::new(PgInventoryRepository::new(database.clone()));
    let catalog_repository = Arc::new(PgCatalogRepository::new(database.clone()));
    let catalog = CatalogService::new(
        identity.clone(),
        catalog_repository.clone(),
        inventory_repository.clone(),
        Arc::new(PgMaterialsRepository::new(database.clone())),
        catalog_repository.clone(),
        catalog_repository,
        Arc::new(S3PhotoStorage::new(object_storage.clone(), bucket.clone())),
    );
    let materials_repository = Arc::new(PgMaterialsRepository::new(database.clone()));
    let materials_repository_port: Arc<dyn MaterialsRepository> = materials_repository.clone();
    let materials = MaterialsService::new(
        identity.clone(),
        materials_repository_port,
        materials_repository,
        Arc::new(S3PhotoStorage::new(object_storage.clone(), bucket.clone())),
    );
    let inventory_repository_port: Arc<dyn InventoryRepository> = inventory_repository.clone();
    let material_stock_repository_port: Arc<dyn MaterialStockRepository> = inventory_repository;
    let inventory = InventoryService::new(
        identity.clone(),
        inventory_repository_port,
        material_stock_repository_port,
        materials.clone(),
    );
    let procurement = ProcurementService::new(
        identity.clone(),
        Arc::new(PgProcurementRepository::new(database.clone())),
        materials.clone(),
    );
    let customers = CustomersService::new(
        identity.clone(),
        Arc::new(PgCustomersRepository::new(database.clone())),
    );
    let consumer_accounts = ConsumerAccountService::new(
        Arc::new(StorefrontResolver::new(Arc::new(
            PgStorefrontRepository::new(database.clone()),
        ))),
        Arc::new(PgConsumerAccountRepository::new(database.clone())),
        Arc::new(CustomersProfileAdapter::new(customers.clone())),
        Arc::new(SystemClock),
    );
    let consumer_recovery = ConsumerPasswordRecoveryService::new(
        Arc::new(StorefrontResolver::new(Arc::new(
            PgStorefrontRepository::new(database.clone()),
        ))),
        Arc::new(PgConsumerAccountRepository::new(database.clone())),
        Arc::new(SystemClock),
    );
    let promotions = PromotionsService::new(
        identity.clone(),
        Arc::new(PgPromotionsRepository::new(database.clone())),
    );
    let notifications = NotificationsService::new(
        identity.clone(),
        Arc::new(PgNotificationRepository::new(database.clone())),
    );
    let content_repository = Arc::new(PgContentRepository::new(database.clone()));
    let photo_storage = Arc::new(S3PhotoStorage::new(object_storage.clone(), bucket.clone()));
    let content = ContentService::new(
        identity.clone(),
        content_repository.clone(),
        photo_storage.clone(),
        Arc::new(SystemClock),
    );
    let storefront_repository = Arc::new(PgStorefrontRepository::new(database.clone()));
    let store_resolver = StorefrontResolver::new(storefront_repository.clone());
    let public_content = PublicContentService::new(
        Arc::new(store_resolver.clone()),
        content_repository,
        photo_storage.clone(),
        Arc::new(SystemClock),
    );
    let public_catalog = PublicCatalogService::new(
        store_resolver.clone(),
        storefront_repository.clone(),
        Arc::new(PgInventoryRepository::new(database.clone())),
        photo_storage.clone(),
        Arc::new(SystemClock),
    );
    let public_storefront = PublicStorefrontService::new(
        store_resolver,
        storefront_repository,
        Arc::new(PgInventoryRepository::new(database.clone())),
        Arc::new(SystemClock),
    );
    let carts = CartService::new(
        Arc::new(StorefrontResolver::new(Arc::new(
            PgStorefrontRepository::new(database.clone()),
        ))),
        Arc::new(PgCartRepository::new(database.clone())),
        Arc::new(PgStorefrontRepository::new(database.clone())),
        Arc::new(PgInventoryRepository::new(database.clone())),
        Arc::new(CouponEvaluationService::new(Arc::new(
            PgPromotionsRepository::new(database.clone()),
        ))),
        Arc::new(SystemClock),
        Arc::new(consumer_accounts.clone()),
    );
    let storefront = StorefrontService::new(
        identity.clone(),
        Arc::new(PgStorefrontRepository::new(database.clone())),
        Arc::new(SystemClock),
    );
    let shipping_rules = ShippingRulesService::new(
        identity.clone(),
        Arc::new(PgShippingRepository::new(database.clone())),
        Arc::new(SystemClock),
    );
    let shipping_repository = Arc::new(PgShippingRepository::new(database.clone()));
    let shipping_quotes = ShippingQuoteService::new(
        Arc::new(SalesCartQuoteSource::new(carts.clone())),
        Arc::new(PgStorefrontRepository::new(database.clone())),
        Arc::new(ConsumerPostalCodeAdapter::new(consumer_accounts.clone())),
        shipping_repository.clone(),
        shipping_repository,
        Arc::new(SystemClock),
    );
    let shipping_carrier = CarrierService::new(
        identity.clone(),
        Arc::new(PgCarrierRepository::new(database.clone(), None)),
        None,
        None,
        Arc::new(SystemClock),
    );
    let checkout = CheckoutService::new(
        carts.clone(),
        Arc::new(ShippingCheckoutAdapter::new(shipping_quotes.clone())),
        Arc::new(ConsumerCheckoutAddressBook::new(
            Arc::new(PgConsumerAccountRepository::new(database.clone())),
            Arc::new(CustomersProfileAdapter::new(customers.clone())),
        )),
        Arc::new(PgOrderTransactions::new(database.clone())),
        Arc::new(PgOrderReader::new(database.clone())),
        Arc::new(PgShipmentRepository::new(database.clone())),
        Arc::new(catalog.clone()),
        Arc::new(SystemClock),
    );
    let order_admin = OrderAdminService::new(
        Arc::new(PgOrderReader::new(database.clone())),
        Arc::new(PgOrderTransactions::new(database.clone())),
        Arc::new(PgStorefrontRepository::new(database.clone())),
        Arc::new(PgShipmentRepository::new(database.clone())),
        Arc::new(PgOrderReader::new(database.clone())),
        Arc::new(SystemClock),
    );
    let shipments = ShipmentService::new(
        identity.clone(),
        Arc::new(PgOrderTransactions::new(database.clone())),
        Arc::new(PgShipmentRepository::new(database.clone())),
        Arc::new(SystemClock),
    );
    AppState {
        checkout,
        order_admin,
        shipments,
        storefront,
        content,
        public_content,
        public_storefront,
        public_catalog,
        session_refresh: SessionRefreshService::new(identity.clone(), refresh_repository),
        refresh_cookie: RefreshCookiePolicy::new(false, &[]),
        identity,
        password_recovery: PasswordRecoveryService::new(recovery_repository),
        recovery_email_sender,
        team,
        team_invitation_email_sender: None,
        catalog,
        inventory,
        materials,
        procurement,
        customers,
        consumer_accounts,
        carts,
        shipping_rules,
        shipping_carrier,
        shipping_quotes,
        consumer_recovery,
        consumer_notifier: None,
        promotions,
        notifications,
        rate_limit_secret: Arc::from("test-rate-limit-secret-that-is-long-enough"),
        auth_rate_limit_per_minute: 30,
        store_read_rate_limit_per_minute: 600,
        store_write_rate_limit_per_minute: 120,
        trusted_proxies: Arc::from([]),
        health_ready_token: None,
        strict_transport_security: false,
        database,
        object_storage,
        bucket,
    }
}

async fn test_object_storage_client(
    endpoint: &str,
    access_key: &str,
    secret_key: &str,
) -> S3Client {
    let shared_config = aws_config::defaults(BehaviorVersion::latest())
        .region(aws_config::Region::new("us-east-1"))
        .credentials_provider(Credentials::new(
            access_key, secret_key, None, None, "tests",
        ))
        .load()
        .await;
    let storage_config = aws_sdk_s3::config::Builder::from(&shared_config)
        .endpoint_url(endpoint)
        .force_path_style(true)
        .build();
    S3Client::from_conf(storage_config)
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and local SeaweedFS at TEST_S3_ENDPOINT"]
async fn readiness_returns_ok_with_postgres_and_seaweedfs() {
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("set TEST_DATABASE_URL to a dedicated test database"));
    let endpoint =
        env::var("TEST_S3_ENDPOINT").unwrap_or_else(|_| "http://127.0.0.1:8333".to_owned());
    let access_key =
        env::var("TEST_S3_ACCESS_KEY_ID").unwrap_or_else(|_| "fdc-local-access-key".to_owned());
    let secret_key =
        env::var("TEST_S3_SECRET_ACCESS_KEY").unwrap_or_else(|_| "fdc-local-secret-key".to_owned());
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|error| panic!("test database must be available: {error}"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|error| panic!("test database migrations must apply: {error}"));

    let bucket = format!("fdc-ready-{}", uuid::Uuid::new_v4());
    let object_storage = test_object_storage_client(&endpoint, &access_key, &secret_key).await;
    object_storage
        .create_bucket()
        .bucket(&bucket)
        .send()
        .await
        .unwrap_or_else(|error| panic!("temporary readiness bucket must be created: {error}"));

    let app = router(
        test_state_with_storage(
            database.clone(),
            None,
            object_storage.clone(),
            bucket.clone(),
        )
        .await,
        Vec::new(),
    );
    let response_status = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/health/ready")
                .body(Body::empty())
                .unwrap_or_else(|error| panic!("request must be valid: {error}")),
        )
        .await
        .map(|response| response.status())
        .map_err(|_| "readiness router failed".to_owned());
    let bucket_cleanup = object_storage.delete_bucket().bucket(&bucket).send().await;
    database.close().await;

    bucket_cleanup
        .unwrap_or_else(|error| panic!("temporary readiness bucket must be deleted: {error}"));
    assert_eq!(
        response_status.unwrap_or_else(|error| panic!("router must respond: {error}")),
        axum::http::StatusCode::OK
    );
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and MailCatcher on localhost:1025/1080"]
async fn password_reset_flows_through_local_mailcatcher() {
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("set TEST_DATABASE_URL to a dedicated test database"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|error| panic!("test database must be available: {error}"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|error| panic!("test database migrations must apply: {error}"));

    let user_id = uuid::Uuid::new_v4();
    let email = format!("{user_id}@example.test");
    let old_password = "old-test-password-123";
    let password_hash = argon2::Argon2::default()
        .hash_password(old_password.as_bytes())
        .unwrap_or_else(|error| panic!("test password must hash: {error}"))
        .to_string();
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
        .bind(user_id)
        .bind(&email)
        .bind(password_hash)
        .execute(&database)
        .await
        .unwrap_or_else(|error| panic!("test user must be inserted: {error}"));

    let sender: Arc<dyn RecoveryEmailSender> = Arc::new(SmtpRecoveryEmailSender::new(
        "127.0.0.1",
        1025,
        "fdc-local@example.test".to_owned(),
        Some(LOCAL_ADMIN_APP_URL.to_owned()),
    ));
    let app = router(
        test_state_with_recovery(database.clone(), Some(sender)).await,
        Vec::new(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|error| panic!("test HTTP listener must bind: {error}"));
    let application_url = format!(
        "http://{}",
        listener.local_addr().unwrap_or_else(|error| panic!(
            "test HTTP listener address must be available: {error}"
        ))
    );
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    });
    let client = reqwest::Client::new();
    let result =
        run_local_password_reset_flow(&application_url, &client, &email, old_password).await;
    server.abort();
    let _ = server.await;

    let cleanup = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(&database)
        .await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("test user cleanup must succeed: {error}"));
    result.unwrap_or_else(|error| panic!("local password reset flow failed: {error}"));
}

async fn run_local_password_reset_flow(
    application_url: &str,
    client: &reqwest::Client,
    email: &str,
    old_password: &str,
) -> Result<(), String> {
    let login = post_json(
        client,
        application_url,
        "/api/v1/auth/login",
        serde_json::json!({"email": email, "password": old_password}),
    )
    .await?;
    if login.status() != axum::http::StatusCode::OK {
        return Err(format!("initial login returned {}", login.status()));
    }
    let login_body = response_json(login).await?;
    let session_token = login_body["access_token"]
        .as_str()
        .ok_or_else(|| "initial login did not return an access token".to_owned())?;

    let request = post_json(
        client,
        application_url,
        "/api/v1/auth/password-reset",
        serde_json::json!({"email": email}),
    )
    .await?;
    if request.status() != axum::http::StatusCode::ACCEPTED {
        return Err(format!(
            "password reset request returned {}",
            request.status()
        ));
    }

    let (subject, body) = reset_email_from_mailcatcher(client, email).await?;
    let token = body
        .split_ascii_whitespace()
        .find(|token| token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .map(str::to_owned)
        .ok_or_else(|| "reset token was not found in the captured email".to_owned())?;
    // ADR-026: assunto e corpo em português, link do painel e token em texto.
    if subject != "Redefinição de senha do FDC" {
        return Err(format!("unexpected reset email subject: {subject}"));
    }
    let link = format!("{LOCAL_ADMIN_APP_URL}/redefinir-senha?token={token}");
    if !body.lines().any(|line| line.trim() == link) {
        return Err(format!("reset email has no admin link {link}: {body}"));
    }
    for expected in ["uma hora", "novo código", "deixa de valer"] {
        if !body.contains(expected) {
            return Err(format!("reset email misses \"{expected}\": {body}"));
        }
    }
    let confirmation = post_json(
        client,
        application_url,
        "/api/v1/auth/password-reset/confirm",
        serde_json::json!({"token": token, "new_password": "new-test-password-456"}),
    )
    .await?;
    if confirmation.status() != axum::http::StatusCode::NO_CONTENT {
        return Err(format!(
            "password reset confirmation returned {}",
            confirmation.status()
        ));
    }

    let stale_session = client
        .get(format!("{application_url}/api/v1/identity"))
        .bearer_auth(session_token)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if stale_session.status() != axum::http::StatusCode::UNAUTHORIZED {
        return Err(format!(
            "pre-reset session returned {} after password reset",
            stale_session.status()
        ));
    }

    let old_login = post_json(
        client,
        application_url,
        "/api/v1/auth/login",
        serde_json::json!({"email": email, "password": old_password}),
    )
    .await?;
    if old_login.status() != axum::http::StatusCode::UNAUTHORIZED {
        return Err(format!(
            "old password login returned {}",
            old_login.status()
        ));
    }
    let new_login = post_json(
        client,
        application_url,
        "/api/v1/auth/login",
        serde_json::json!({"email": email, "password": "new-test-password-456"}),
    )
    .await?;
    if new_login.status() != axum::http::StatusCode::OK {
        return Err(format!(
            "new password login returned {}",
            new_login.status()
        ));
    }
    Ok(())
}

async fn post_json(
    client: &reqwest::Client,
    application_url: &str,
    uri: &str,
    payload: serde_json::Value,
) -> Result<reqwest::Response, String> {
    client
        .post(format!("{application_url}{uri}"))
        .json(&payload)
        .send()
        .await
        .map_err(|error| error.to_string())
}

async fn response_json(response: reqwest::Response) -> Result<serde_json::Value, String> {
    response.json().await.map_err(|error| error.to_string())
}

const LOCAL_ADMIN_APP_URL: &str = "http://localhost:5173";

/// Assunto e corpo em texto do e-mail de redefinição capturado pelo MailCatcher.
async fn reset_email_from_mailcatcher(
    client: &reqwest::Client,
    email: &str,
) -> Result<(String, String), String> {
    for _ in 0..50 {
        let response = client
            .get("http://127.0.0.1:1080/messages")
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let messages: Vec<serde_json::Value> = response
            .error_for_status()
            .map_err(|error| error.to_string())?
            .json()
            .await
            .map_err(|error| error.to_string())?;
        let matching_message = messages.iter().find(|message| {
            message
                .get("recipients")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|recipients| {
                    recipients.iter().any(|recipient| {
                        recipient
                            .as_str()
                            .is_some_and(|address| address.trim_matches(['<', '>']) == email)
                    })
                })
        });
        if let Some(message) = matching_message {
            let message_id = message["id"]
                .as_u64()
                .ok_or_else(|| "MailCatcher message has no numeric ID".to_owned())?;
            let subject = message["subject"]
                .as_str()
                .ok_or_else(|| "MailCatcher message has no subject".to_owned())?
                .to_owned();
            let body = client
                .get(format!("http://127.0.0.1:1080/messages/{message_id}.plain"))
                .send()
                .await
                .map_err(|error| error.to_string())?
                .error_for_status()
                .map_err(|error| error.to_string())?
                .text()
                .await
                .map_err(|error| error.to_string())?;
            return Ok((subject, body));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!(
        "MailCatcher did not receive a reset email for {email}"
    ))
}

#[tokio::test]
async fn liveness_returns_ok_without_checking_dependencies() {
    let response = router(test_state().await, Vec::new())
        .oneshot(
            Request::builder()
                .uri("/api/v1/health/live")
                .body(Body::empty())
                .unwrap_or_else(|error| panic!("request must be valid: {error}")),
        )
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));
    assert_eq!(response.status(), axum::http::StatusCode::OK);
}

#[tokio::test]
async fn catalog_product_listing_requires_authentication() {
    let response = router(test_state().await, Vec::new())
        .oneshot(
            Request::builder()
                .uri("/api/v1/admin/catalog/products")
                .body(Body::empty())
                .unwrap_or_else(|error| panic!("request must be valid: {error}")),
        )
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(response.status(), axum::http::StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn catalog_product_listing_maps_malformed_pagination_to_validation_error() {
    let response = router(test_state().await, Vec::new())
        .oneshot(
            Request::builder()
                .uri("/api/v1/admin/catalog/products?limit=invalid")
                .body(Body::empty())
                .unwrap_or_else(|error| panic!("request must be valid: {error}")),
        )
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(
        response.status(),
        axum::http::StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[tokio::test]
async fn readiness_hides_dependency_failure_details() {
    let response = tokio::time::timeout(
        Duration::from_secs(3),
        router(test_state().await, Vec::new()).oneshot(
            Request::builder()
                .uri("/api/v1/health/ready")
                .body(Body::empty())
                .unwrap_or_else(|error| panic!("request must be valid: {error}")),
        ),
    )
    .await
    .unwrap_or_else(|_| panic!("readiness check must be bounded"))
    .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(
        response.status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );
    let body = axum::body::to_bytes(response.into_body(), 1024)
        .await
        .unwrap_or_else(|error| panic!("response body must be readable: {error}"));
    let body = String::from_utf8_lossy(&body);
    assert_eq!(body, r#"{"status":"not_ready"}"#);
}

#[tokio::test]
async fn identity_requires_bearer_and_rate_limit_requires_connection_info() {
    let app = router(test_state().await, Vec::new());
    let identity_response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/identity")
                .body(Body::empty())
                .unwrap_or_else(|error| panic!("request must be valid: {error}")),
        )
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));
    assert_eq!(
        identity_response.status(),
        axum::http::StatusCode::UNAUTHORIZED
    );

    let recovery_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/password-reset")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"email":"admin@example.com"}"#))
                .unwrap_or_else(|error| panic!("request must be valid: {error}")),
        )
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));
    assert_eq!(
        recovery_response.status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );

    let database_unavailable_response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header("content-type", "application/json")
                .extension(axum::extract::connect_info::ConnectInfo(
                    std::net::SocketAddr::from(([127, 0, 0, 1], 12345)),
                ))
                .body(Body::from("{}"))
                .unwrap_or_else(|error| panic!("request must be valid: {error}")),
        )
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));
    assert_eq!(
        database_unavailable_response.status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
async fn cors_allows_only_configured_origins() {
    let app = router(
        test_state().await,
        vec!["https://admin.example.com".to_owned()],
    );
    let allowed = app
        .clone()
        .oneshot(
            Request::builder()
                .method("OPTIONS")
                .uri("/api/v1/identity")
                .header("origin", "https://admin.example.com")
                .header("access-control-request-method", "POST")
                .header(
                    "access-control-request-headers",
                    "authorization,content-type,idempotency-key",
                )
                .body(Body::empty())
                .unwrap_or_else(|error| panic!("request must be valid: {error}")),
        )
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));
    assert_eq!(
        allowed
            .headers()
            .get("access-control-allow-origin")
            .and_then(|value| value.to_str().ok()),
        Some("https://admin.example.com")
    );
    assert!(
        allowed
            .headers()
            .get("access-control-allow-headers")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|headers| headers.contains("idempotency-key"))
    );
    assert!(
        allowed
            .headers()
            .get("access-control-allow-methods")
            .and_then(|methods| methods.to_str().ok())
            .is_some_and(|methods| methods.contains("POST"))
    );

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/health/live")
                .header("origin", "https://admin.example.com")
                .body(Body::empty())
                .unwrap_or_else(|error| panic!("request must be valid: {error}")),
        )
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));
    assert!(
        response
            .headers()
            .get("access-control-expose-headers")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|headers| headers.contains("retry-after"))
    );

    let rejected = app
        .oneshot(
            Request::builder()
                .method("OPTIONS")
                .uri("/api/v1/identity")
                .header("origin", "https://evil.example")
                .header("access-control-request-method", "GET")
                .body(Body::empty())
                .unwrap_or_else(|error| panic!("request must be valid: {error}")),
        )
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));
    assert!(
        !rejected
            .headers()
            .contains_key("access-control-allow-origin")
    );
}

#[test]
fn request_id_is_generated_and_sensitive_request_data_is_not_logged() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_writer(CapturedWriter(Arc::clone(&captured)))
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let dispatch = tracing::Dispatch::new(subscriber);
    tracing::dispatcher::set_global_default(dispatch)
        .unwrap_or_else(|error| panic!("test subscriber must install: {error}"));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|error| panic!("test runtime must build: {error}"));

    let state = runtime.block_on(test_state());
    let response = runtime.block_on(async {
        router(state, Vec::new())
            .oneshot(
                Request::builder()
                    .uri("/api/v1/health/live?token=query-secret-token")
                    .header("authorization", "Bearer header-secret-token")
                    .header("x-request-id", "caller-supplied-id")
                    .body(Body::from("password=body-secret-password"))
                    .unwrap_or_else(|error| panic!("request must be valid: {error}")),
            )
            .await
            .unwrap_or_else(|error| panic!("router must respond: {error}"))
    });

    let request_id = response
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let Some(request_id) = request_id else {
        panic!("response must include a request ID");
    };
    assert!(uuid::Uuid::parse_str(&request_id).is_ok());

    let logs = captured
        .lock()
        .map(|buffer| String::from_utf8_lossy(&buffer).into_owned())
        .unwrap_or_else(|error| panic!("captured logs must be readable: {error}"));
    assert!(
        logs.contains(&request_id),
        "captured logs did not include request ID {request_id}: {logs:?}"
    );
    for sensitive_value in [
        "query-secret-token",
        "header-secret-token",
        "body-secret-password",
        "caller-supplied-id",
    ] {
        assert!(!logs.contains(sensitive_value));
    }
}

#[derive(Clone)]
struct CapturedWriter(Arc<Mutex<Vec<u8>>>);

struct CapturedWriterGuard(Arc<Mutex<Vec<u8>>>);

impl<'a> MakeWriter<'a> for CapturedWriter {
    type Writer = CapturedWriterGuard;

    fn make_writer(&'a self) -> Self::Writer {
        CapturedWriterGuard(Arc::clone(&self.0))
    }
}

impl Write for CapturedWriterGuard {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let Ok(mut captured) = self.0.lock() else {
            return Err(io::Error::other("log capture lock is poisoned"));
        };
        captured.extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

const READY_TOKEN: &str = "readiness-token-that-is-long-enough-000000";

async fn readiness_status(state: AppState, token: Option<&str>) -> axum::http::StatusCode {
    let mut request = Request::builder().uri("/api/v1/health/ready");
    if let Some(token) = token {
        request = request.header("x-health-token", token);
    }
    tokio::time::timeout(
        Duration::from_secs(3),
        router(state, Vec::new()).oneshot(
            request
                .body(Body::empty())
                .unwrap_or_else(|error| panic!("request must be valid: {error}")),
        ),
    )
    .await
    .unwrap_or_else(|_| panic!("readiness check must be bounded"))
    .unwrap_or_else(|error| panic!("router must respond: {error}"))
    .status()
}

#[tokio::test]
async fn readiness_requires_the_configured_token() {
    let with_token = || async {
        let mut state = test_state().await;
        state.health_ready_token = Some(Arc::from(READY_TOKEN));
        state
    };
    assert_eq!(
        readiness_status(with_token().await, None).await,
        axum::http::StatusCode::NOT_FOUND
    );
    assert_eq!(
        readiness_status(
            with_token().await,
            Some("readiness-token-that-is-long-enough-000001")
        )
        .await,
        axum::http::StatusCode::NOT_FOUND
    );
    assert_eq!(
        readiness_status(with_token().await, Some(READY_TOKEN)).await,
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        "a valid token reaches the dependency checks"
    );
    assert_eq!(
        readiness_status(test_state().await, None).await,
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        "without a configured token readiness stays open (local only)"
    );
}

async fn response_for(state: AppState, request: Request<Body>) -> axum::response::Response {
    router(state, vec!["https://admin.example.com".to_owned()])
        .oneshot(request)
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"))
}

#[tokio::test]
async fn security_headers_are_set_on_every_response() {
    let requests = || {
        [
            Request::builder()
                .uri("/api/v1/health/live")
                .body(Body::empty()),
            Request::builder()
                .uri("/api/v1/identity")
                .body(Body::empty()),
            Request::builder().uri("/missing").body(Body::empty()),
            Request::builder()
                .method("OPTIONS")
                .uri("/api/v1/identity")
                .header("origin", "https://admin.example.com")
                .header("access-control-request-method", "GET")
                .body(Body::empty()),
        ]
    };
    for request in requests() {
        let request = request.unwrap_or_else(|error| panic!("request must be valid: {error}"));
        let path = request.uri().path().to_owned();
        let response = response_for(test_state().await, request).await;
        let headers = response.headers();
        for (name, value) in [
            ("x-content-type-options", "nosniff"),
            ("x-frame-options", "DENY"),
            ("referrer-policy", "no-referrer"),
            (
                "content-security-policy",
                "default-src 'none'; frame-ancestors 'none'",
            ),
            ("cache-control", "no-store"),
        ] {
            assert_eq!(
                headers.get(name).and_then(|value| value.to_str().ok()),
                Some(value),
                "{path}: {name}"
            );
        }
        assert!(
            headers.get("strict-transport-security").is_none(),
            "{path}: HSTS is not sent locally"
        );
    }

    let mut state = test_state().await;
    state.strict_transport_security = true;
    let response = response_for(
        state,
        Request::builder()
            .uri("/api/v1/health/live")
            .body(Body::empty())
            .unwrap_or_else(|error| panic!("{error}")),
    )
    .await;
    assert_eq!(
        response
            .headers()
            .get("strict-transport-security")
            .and_then(|value| value.to_str().ok()),
        Some("max-age=31536000; includeSubDomains")
    );
}
