use crate::config::AppConfig;
use aws_config::{BehaviorVersion, Region};
use aws_credential_types::Credentials;
use aws_sdk_s3::Client as S3Client;
use sqlx::{PgPool, migrate::Migrator, postgres::PgPoolOptions};
use std::time::Duration;
use thiserror::Error;

static MIGRATOR: Migrator = sqlx::migrate!();

#[derive(Clone)]
pub struct AppState {
    pub(crate) database: PgPool,
    pub(crate) object_storage: S3Client,
    pub(crate) bucket: String,
}

#[derive(Debug, Error)]
pub enum BootstrapError {
    #[error("failed to connect to the database")]
    Database(#[source] sqlx::Error),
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
    let state = AppState {
        database,
        object_storage: S3Client::from_conf(storage_config),
        bucket: config.object_storage.bucket,
    };

    Ok(crate::health::router(state))
}
