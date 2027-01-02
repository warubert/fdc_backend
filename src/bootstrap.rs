use crate::config::{AppConfig, AppEnvironment, IpNetwork};
use crate::presentation::session_cookie::RefreshCookiePolicy;
use crate::{
    application::SystemClock,
    catalog::{application::CatalogService, infrastructure::PgCatalogRepository},
    config::LocalSmtpConfig,
    consumers::infrastructure::ConsumerCheckoutAddressBook,
    consumers::{
        application::ConsumerAccountService,
        infrastructure::{CustomersProfileAdapter, PgConsumerAccountRepository},
        recovery::{
            ConsumerAccountNotifier, ConsumerPasswordRecoveryService,
            smtp::SmtpConsumerAccountNotifier,
        },
    },
    content::{
        application::{ContentService, PublicContentService},
        infrastructure::PgContentRepository,
    },
    customers::{
        application::{CustomersRepository, CustomersService},
        infrastructure::PgCustomersRepository,
    },
    identity::{
        application::{IdentityRepository, IdentityService},
        infrastructure::PgIdentityRepository,
        recovery::{
            PasswordRecoveryRepository, PasswordRecoveryService, RecoveryEmailSender,
            smtp::SmtpRecoveryEmailSender,
        },
        session_refresh::{SessionRefreshRepository, SessionRefreshService},
        team::{TeamInvitationEmailSender, TeamRepository, TeamService},
    },
    inventory::{application::InventoryService, infrastructure::PgInventoryRepository},
    materials::{
        application::{MaterialsRepository, MaterialsService},
        infrastructure::PgMaterialsRepository,
    },
    media::infrastructure::S3PhotoStorage,
    notifications::{application::NotificationsService, infrastructure::PgNotificationRepository},
    order_transactions::{ExpiringCouponEvaluator, PgOrderTransactions},
    procurement::{
        application::{ProcurementRepository, ProcurementService},
        infrastructure::PgProcurementRepository,
    },
    promotions::{
        application::{CouponEvaluationService, PromotionsService},
        infrastructure::PgPromotionsRepository,
    },
    sales::{admin::OrderAdminService, checkout::CheckoutService, infrastructure::PgOrderReader},
    sales::{application::CartService, infrastructure::PgCartRepository},
    shipping::{
        application::{ShippingQuoteService, ShippingRulesService},
        carrier_service::{CarrierAuthorizer, CarrierGateway, CarrierQuoter, CarrierService},
        infrastructure::{ConsumerPostalCodeAdapter, PgShippingRepository, SalesCartQuoteSource},
        infrastructure::{
            carrier::{PgCarrierRepository, TokenCipher},
            superfrete::{REQUEST_TIMEOUT, SuperFreteAuthorizer, SuperFreteGateway},
        },
    },
    shipping::{
        infrastructure::{ShippingCheckoutAdapter, shipments::PgShipmentRepository},
        shipments::ShipmentService,
    },
    storefront::{
        application::{
            PublicCatalogService, PublicStorefrontService, StorefrontResolver, StorefrontService,
        },
        infrastructure::PgStorefrontRepository,
    },
};
use aws_config::{BehaviorVersion, Region};
use aws_credential_types::Credentials;
use aws_sdk_s3::Client as S3Client;
use sqlx::{PgPool, migrate::Migrator, postgres::PgPoolOptions};
use std::{sync::Arc, time::Duration};
use thiserror::Error;

static MIGRATOR: Migrator = sqlx::migrate!();

#[derive(Clone)]
pub struct AppState {
    pub(crate) database: PgPool,
    pub(crate) rate_limit_secret: Arc<str>,
    pub(crate) trusted_proxies: Arc<[IpNetwork]>,
    /// Limite por IP das operações públicas de credencial (ADR-012, ADR-020).
    pub(crate) auth_rate_limit_per_minute: i32,
    /// Cotas gerais por IP da loja pública (ADR-036).
    pub(crate) store_read_rate_limit_per_minute: i32,
    pub(crate) store_write_rate_limit_per_minute: i32,
    /// Exigido no cabeçalho `x-health-token` de `/health/ready` quando definido (ADR-015).
    pub(crate) health_ready_token: Option<Arc<str>>,
    /// Envia `Strict-Transport-Security`; desligado só no ambiente local.
    pub(crate) strict_transport_security: bool,
    pub(crate) object_storage: S3Client,
    pub(crate) bucket: String,
    pub(crate) identity: IdentityService,
    pub(crate) session_refresh: SessionRefreshService,
    pub(crate) refresh_cookie: RefreshCookiePolicy,
    pub(crate) password_recovery: PasswordRecoveryService,
    pub(crate) recovery_email_sender: Option<Arc<dyn RecoveryEmailSender>>,
    pub(crate) team: TeamService,
    pub(crate) team_invitation_email_sender: Option<Arc<dyn TeamInvitationEmailSender>>,
    pub(crate) catalog: CatalogService,
    pub(crate) inventory: InventoryService,
    pub(crate) materials: MaterialsService,
    pub(crate) procurement: ProcurementService,
    pub(crate) customers: CustomersService,
    pub(crate) promotions: PromotionsService,
    pub(crate) notifications: NotificationsService,
    pub(crate) content: ContentService,
    pub(crate) storefront: StorefrontService,
    pub(crate) public_content: PublicContentService,
    pub(crate) public_storefront: PublicStorefrontService,
    pub(crate) public_catalog: PublicCatalogService,
    pub(crate) consumer_accounts: ConsumerAccountService,
    pub(crate) carts: CartService,
    pub(crate) checkout: CheckoutService,
    pub(crate) order_admin: OrderAdminService,
    pub(crate) shipments: ShipmentService,
    pub(crate) shipping_rules: ShippingRulesService,
    pub(crate) shipping_carrier: CarrierService,
    pub(crate) shipping_quotes: ShippingQuoteService,
    pub(crate) consumer_recovery: ConsumerPasswordRecoveryService,
    /// Só existe com SMTP local configurado (ADR-031).
    pub(crate) consumer_notifier: Option<Arc<dyn ConsumerAccountNotifier>>,
}

#[derive(Debug, Error)]
pub enum BootstrapError {
    #[error("failed to connect to the database")]
    Database(#[source] sqlx::Error),
    #[error("identity service configuration is invalid")]
    Identity(#[source] crate::identity::application::IdentityError),
    #[error("carrier client could not be created")]
    Carrier(#[source] reqwest::Error),
    #[error("carrier credentials key is invalid")]
    CarrierKey,
}

pub async fn connect_database(database_url: &str) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(2))
        .connect(database_url)
        .await
}

pub async fn run_migrations(database: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    MIGRATOR.run(database).await
}

pub async fn build_app(config: AppConfig) -> Result<axum::Router, BootstrapError> {
    let notifier = config.local_smtp.as_ref().map(|smtp| {
        Arc::new(SmtpConsumerAccountNotifier::new(
            &smtp.host,
            smtp.port,
            smtp.from.clone(),
        )) as Arc<dyn ConsumerAccountNotifier>
    });
    build_app_with_consumer_notifier(config, notifier).await
}

/// Como [`build_app`], escolhendo o entregador das mensagens de conta do consumidor.
pub async fn build_app_with_consumer_notifier(
    config: AppConfig,
    consumer_notifier: Option<Arc<dyn ConsumerAccountNotifier>>,
) -> Result<axum::Router, BootstrapError> {
    let database = connect_database(config.database_url.expose())
        .await
        .map_err(BootstrapError::Database)?;
    let credentials = Credentials::new(
        config.object_storage.access_key_id.expose(),
        config.object_storage.secret_access_key.expose(),
        None,
        None,
        "fdc-backend",
    );
    let shared_config = aws_config::defaults(BehaviorVersion::latest())
        .region(Region::new(config.object_storage.region))
        .credentials_provider(credentials)
        .load()
        .await;
    let storage_config = aws_sdk_s3::config::Builder::from(&shared_config)
        .endpoint_url(config.object_storage.endpoint)
        .force_path_style(config.object_storage.force_path_style)
        .build();
    let repository = Arc::new(PgIdentityRepository::new(database.clone()));
    let identity_repository: Arc<dyn IdentityRepository> = repository.clone();
    let recovery_repository: Arc<dyn PasswordRecoveryRepository> = repository.clone();
    let team_repository: Arc<dyn TeamRepository> = repository.clone();
    let refresh_repository: Arc<dyn SessionRefreshRepository> = repository.clone();
    let password_recovery = PasswordRecoveryService::new(recovery_repository);
    let admin_app_url = config.admin_app_url;
    let local_smtp_sender = config
        .local_smtp
        .map(|smtp| local_smtp_sender(smtp, admin_app_url));
    let recovery_email_sender: Option<Arc<dyn RecoveryEmailSender>> = local_smtp_sender
        .as_ref()
        .map(|sender| sender.clone() as Arc<dyn RecoveryEmailSender>);
    let team_invitation_email_sender: Option<Arc<dyn TeamInvitationEmailSender>> =
        local_smtp_sender.map(|sender| sender as Arc<dyn TeamInvitationEmailSender>);
    let identity = IdentityService::new(identity_repository, config.jwt_secret.expose().as_bytes())
        .map_err(BootstrapError::Identity)?;
    let session_refresh = SessionRefreshService::new(identity.clone(), refresh_repository);
    let refresh_cookie = RefreshCookiePolicy::new(
        config.environment != AppEnvironment::Local,
        &config.cors_allowed_origins,
    );
    let team = TeamService::new(identity.clone(), team_repository);
    let inventory_repository = Arc::new(PgInventoryRepository::new(database.clone()));
    let catalog_repository = Arc::new(PgCatalogRepository::new(database.clone()));
    let variant_packages = catalog_repository.clone();
    let object_storage = S3Client::from_conf(storage_config);
    let photo_storage = Arc::new(S3PhotoStorage::new(
        object_storage.clone(),
        config.object_storage.bucket.clone(),
    ));
    let materials_repository = Arc::new(PgMaterialsRepository::new(database.clone()));
    let catalog = CatalogService::new(
        identity.clone(),
        catalog_repository.clone(),
        inventory_repository.clone(),
        materials_repository.clone(),
        catalog_repository.clone(),
        catalog_repository,
        photo_storage.clone(),
    );
    let materials_repository_port: Arc<dyn MaterialsRepository> = materials_repository.clone();
    let materials = MaterialsService::new(
        identity.clone(),
        materials_repository_port,
        materials_repository,
        photo_storage.clone(),
    );
    let inventory_repository_port: Arc<dyn crate::inventory::application::InventoryRepository> =
        inventory_repository.clone();
    let material_stock_repository_port: Arc<
        dyn crate::inventory::application::MaterialStockRepository,
    > = inventory_repository.clone();
    let inventory = InventoryService::new(
        identity.clone(),
        inventory_repository_port,
        material_stock_repository_port,
        materials.clone(),
    );
    let procurement_repository: Arc<dyn ProcurementRepository> =
        Arc::new(PgProcurementRepository::new(database.clone()));
    let procurement =
        ProcurementService::new(identity.clone(), procurement_repository, materials.clone());
    let customers_repository: Arc<dyn CustomersRepository> =
        Arc::new(PgCustomersRepository::new(database.clone()));
    let customers = CustomersService::new(identity.clone(), customers_repository);
    let promotions_repository = Arc::new(PgPromotionsRepository::new(database.clone()));
    let promotions_repository_port: Arc<dyn crate::promotions::application::PromotionsRepository> =
        promotions_repository.clone();
    let promotions = PromotionsService::new(identity.clone(), promotions_repository_port);
    let notification_repository = Arc::new(PgNotificationRepository::new(database.clone()));
    let notification_repository_port: Arc<
        dyn crate::notifications::application::NotificationRepository,
    > = notification_repository;
    let notifications = NotificationsService::new(identity.clone(), notification_repository_port);
    let clock = Arc::new(SystemClock);
    let content_repository = Arc::new(PgContentRepository::new(database.clone()));
    let content = ContentService::new(
        identity.clone(),
        content_repository.clone(),
        photo_storage.clone(),
        clock.clone(),
    );
    let storefront_repository = Arc::new(PgStorefrontRepository::new(database.clone()));
    let storefront = StorefrontService::new(
        identity.clone(),
        storefront_repository.clone(),
        clock.clone(),
    );
    let store_resolver = StorefrontResolver::new(storefront_repository.clone());
    let public_content = PublicContentService::new(
        Arc::new(store_resolver.clone()),
        content_repository,
        photo_storage.clone(),
        clock.clone(),
    );
    let public_catalog = PublicCatalogService::new(
        store_resolver.clone(),
        storefront_repository.clone(),
        inventory_repository.clone(),
        photo_storage.clone(),
        clock.clone(),
    );
    let public_storefront = PublicStorefrontService::new(
        store_resolver.clone(),
        storefront_repository.clone(),
        inventory_repository.clone(),
        clock.clone(),
    );
    let consumer_repository = Arc::new(PgConsumerAccountRepository::new(database.clone()));
    let consumer_profiles = Arc::new(CustomersProfileAdapter::new(customers.clone()));
    let consumer_accounts = ConsumerAccountService::new(
        Arc::new(store_resolver.clone()),
        consumer_repository.clone(),
        consumer_profiles.clone(),
        clock.clone(),
    );
    let order_transactions = Arc::new(PgOrderTransactions::new(database.clone()));
    let carts = CartService::new(
        Arc::new(store_resolver.clone()),
        Arc::new(PgCartRepository::new(database.clone())),
        storefront_repository.clone(),
        inventory_repository.clone(),
        Arc::new(ExpiringCouponEvaluator::new(
            Arc::new(CouponEvaluationService::new(promotions_repository)),
            order_transactions.as_ref().clone(),
        )),
        clock.clone(),
        Arc::new(consumer_accounts.clone()),
    );
    let shipping_repository = Arc::new(PgShippingRepository::new(database.clone()));
    let shipping_rules =
        ShippingRulesService::new(identity.clone(), shipping_repository.clone(), clock.clone());
    let shipping_quotes = ShippingQuoteService::new(
        Arc::new(SalesCartQuoteSource::new(carts.clone())),
        storefront_repository.clone(),
        Arc::new(ConsumerPostalCodeAdapter::new(consumer_accounts.clone())),
        shipping_repository.clone(),
        shipping_repository,
        clock.clone(),
    );
    let (carrier_gateway, carrier_authorizer, carrier_cipher) = match &config.superfrete {
        Some(superfrete) => {
            let gateway = SuperFreteGateway::new(superfrete, REQUEST_TIMEOUT)
                .map_err(BootstrapError::Carrier)?;
            let authorizer = SuperFreteAuthorizer::new(superfrete, REQUEST_TIMEOUT)
                .map_err(BootstrapError::Carrier)?;
            let cipher = TokenCipher::from_hex(superfrete.credentials_key.expose())
                .ok_or(BootstrapError::CarrierKey)?;
            (
                Some(Arc::new(gateway) as Arc<dyn CarrierGateway>),
                authorizer.map(|authorizer| Arc::new(authorizer) as Arc<dyn CarrierAuthorizer>),
                Some(cipher),
            )
        }
        None => (None, None, None),
    };
    let carrier_repository = Arc::new(PgCarrierRepository::new(database.clone(), carrier_cipher));
    let shipping_quotes = match &carrier_gateway {
        Some(gateway) => shipping_quotes.with_carrier(CarrierQuoter::new(
            carrier_repository.clone(),
            gateway.clone(),
            variant_packages,
            clock.clone(),
        )),
        None => shipping_quotes,
    };
    let shipping_carrier = CarrierService::new(
        identity.clone(),
        carrier_repository,
        carrier_gateway,
        carrier_authorizer,
        clock.clone(),
    );
    let order_reader = Arc::new(PgOrderReader::new(database.clone()));
    let shipment_repository = Arc::new(PgShipmentRepository::new(database.clone()));
    let order_admin = OrderAdminService::new(
        order_reader.clone(),
        order_transactions.clone(),
        storefront_repository.clone(),
        shipment_repository.clone(),
        order_reader.clone(),
        clock.clone(),
    );
    let shipments = ShipmentService::new(
        identity.clone(),
        order_transactions.clone(),
        shipment_repository.clone(),
        clock.clone(),
    );
    let checkout = CheckoutService::new(
        carts.clone(),
        Arc::new(ShippingCheckoutAdapter::new(shipping_quotes.clone())),
        Arc::new(ConsumerCheckoutAddressBook::new(
            consumer_repository.clone(),
            consumer_profiles,
        )),
        order_transactions,
        order_reader,
        shipment_repository,
        Arc::new(catalog.clone()),
        clock.clone(),
    );
    let consumer_recovery =
        ConsumerPasswordRecoveryService::new(Arc::new(store_resolver), consumer_repository, clock);
    let state = AppState {
        identity,
        session_refresh,
        refresh_cookie,
        password_recovery,
        recovery_email_sender,
        team,
        team_invitation_email_sender,
        catalog,
        inventory,
        materials,
        procurement,
        customers,
        promotions,
        notifications,
        content,
        storefront,
        public_content,
        public_storefront,
        public_catalog,
        consumer_accounts,
        carts,
        checkout,
        order_admin,
        shipments,
        shipping_rules,
        shipping_carrier,
        shipping_quotes,
        consumer_recovery,
        consumer_notifier,
        rate_limit_secret: Arc::from(config.rate_limit_secret.expose()),
        trusted_proxies: config.trusted_proxies.into(),
        auth_rate_limit_per_minute: counter_limit(config.auth_rate_limit_per_minute),
        store_read_rate_limit_per_minute: counter_limit(config.store_read_rate_limit_per_minute),
        store_write_rate_limit_per_minute: counter_limit(config.store_write_rate_limit_per_minute),
        health_ready_token: config
            .health_ready_token
            .as_ref()
            .map(|token| Arc::from(token.expose())),
        strict_transport_security: config.environment != AppEnvironment::Local,
        database,
        object_storage,
        bucket: config.object_storage.bucket,
    };

    Ok(crate::health::router(state, config.cors_allowed_origins))
}

/// O teto mantém `limite + 1` dentro de INTEGER no contador do PostgreSQL.
fn counter_limit(limit: u32) -> i32 {
    i32::try_from(limit.min(crate::config::MAX_AUTH_RATE_LIMIT_PER_MINUTE)).unwrap_or(i32::MAX)
}

fn local_smtp_sender(
    config: LocalSmtpConfig,
    admin_app_url: Option<String>,
) -> Arc<SmtpRecoveryEmailSender> {
    Arc::new(SmtpRecoveryEmailSender::new(
        &config.host,
        config.port,
        config.from,
        admin_app_url,
    ))
}
