use crate::config::{AppConfig, AppEnvironment, IpNetwork};
use crate::presentation::session_cookie::RefreshCookiePolicy;
use crate::{
    catalog::{application::CatalogService, infrastructure::PgCatalogRepository},
    config::LocalSmtpConfig,
    costing::{
        application::{CostingRepository, CostingService},
        infrastructure::PgCostingRepository,
    },
    customers::{
        application::{CustomersRepository, CustomersService},
        infrastructure::PgCustomersRepository,
    },
    engineering::{
        application::{EngineeringRepository, EngineeringService},
        infrastructure::PgEngineeringRepository,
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
    inventory::{
        application::InventoryService, infrastructure::PgInventoryRepository,
        reservation_infrastructure::PgMaterialAvailabilityRepository,
    },
    materials::{
        application::{MaterialsRepository, MaterialsService},
        infrastructure::PgMaterialsRepository,
    },
    notifications::{application::NotificationsService, infrastructure::PgNotificationRepository},
    pricing::{application::PricingService, infrastructure::PgPricingRepository},
    procurement::{
        application::{ProcurementRepository, ProcurementService},
        infrastructure::PgProcurementRepository,
    },
    production::{
        application::{ProductionRepository, ProductionService},
        infrastructure::PgProductionRepository,
    },
    promotions::{application::PromotionsService, infrastructure::PgPromotionsRepository},
    resources::{
        application::{Clock, ResourcesRepository, ResourcesService, SystemClock},
        infrastructure::PgResourcesRepository,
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
    pub(crate) pricing: PricingService,
    pub(crate) procurement: ProcurementService,
    pub(crate) customers: CustomersService,
    pub(crate) promotions: PromotionsService,
    pub(crate) notifications: NotificationsService,
    pub(crate) resources: ResourcesService,
    pub(crate) engineering: EngineeringService,
    pub(crate) costing: CostingService,
    pub(crate) production: ProductionService,
}

#[derive(Debug, Error)]
pub enum BootstrapError {
    #[error("failed to connect to the database")]
    Database(#[source] sqlx::Error),
    #[error("identity service configuration is invalid")]
    Identity(#[source] crate::identity::application::IdentityError),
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
    let catalog = CatalogService::new(
        identity.clone(),
        Arc::new(PgCatalogRepository::new(database.clone())),
    );
    let pricing = PricingService::new(
        identity.clone(),
        Arc::new(PgPricingRepository::new(database.clone())),
    );
    let materials_repository = Arc::new(PgMaterialsRepository::new(database.clone()));
    let materials_repository_port: Arc<dyn MaterialsRepository> = materials_repository;
    let materials = MaterialsService::new(identity.clone(), materials_repository_port);
    let inventory_repository = Arc::new(PgInventoryRepository::new(database.clone()));
    let inventory_repository_port: Arc<dyn crate::inventory::application::InventoryRepository> =
        inventory_repository.clone();
    let material_stock_repository_port: Arc<
        dyn crate::inventory::application::MaterialStockRepository,
    > = inventory_repository.clone();
    let stock_valuation_repository_port: Arc<
        dyn crate::inventory::application::StockValuationRepository,
    > = inventory_repository;
    let inventory = InventoryService::new(
        identity.clone(),
        inventory_repository_port,
        material_stock_repository_port,
        stock_valuation_repository_port,
        Arc::new(PgMaterialAvailabilityRepository::new(database.clone())),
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
        promotions_repository;
    let promotions = PromotionsService::new(identity.clone(), promotions_repository_port);
    let notification_repository = Arc::new(PgNotificationRepository::new(database.clone()));
    let notification_repository_port: Arc<
        dyn crate::notifications::application::NotificationRepository,
    > = notification_repository;
    let notifications = NotificationsService::new(identity.clone(), notification_repository_port);
    let resources_repository: Arc<dyn ResourcesRepository> =
        Arc::new(PgResourcesRepository::new(database.clone()));
    let resources_clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let resources = ResourcesService::new(identity.clone(), resources_repository, resources_clock);
    let engineering_repository: Arc<dyn EngineeringRepository> =
        Arc::new(PgEngineeringRepository::new(database.clone()));
    let engineering = EngineeringService::new(identity.clone(), engineering_repository);
    let costing_repository: Arc<dyn CostingRepository> =
        Arc::new(PgCostingRepository::new(database.clone()));
    let costing_clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let costing = CostingService::new(identity.clone(), costing_repository, costing_clock);
    let production_repository: Arc<dyn ProductionRepository> =
        Arc::new(PgProductionRepository::new(database.clone()));
    let production = ProductionService::new(identity.clone(), production_repository);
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
        pricing,
        procurement,
        customers,
        promotions,
        notifications,
        resources,
        engineering,
        costing,
        production,
        rate_limit_secret: Arc::from(config.rate_limit_secret.expose()),
        trusted_proxies: config.trusted_proxies.into(),
        // O teto mantém `limite + 1` dentro de INTEGER no contador do PostgreSQL.
        auth_rate_limit_per_minute: i32::try_from(
            config
                .auth_rate_limit_per_minute
                .min(crate::config::MAX_AUTH_RATE_LIMIT_PER_MINUTE),
        )
        .unwrap_or(i32::MAX),
        health_ready_token: config
            .health_ready_token
            .as_ref()
            .map(|token| Arc::from(token.expose())),
        strict_transport_security: config.environment != AppEnvironment::Local,
        database,
        object_storage: S3Client::from_conf(storage_config),
        bucket: config.object_storage.bucket,
    };

    Ok(crate::health::router(state, config.cors_allowed_origins))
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
