use fdc_backend::identity::{application::IdentityService, infrastructure::PgIdentityRepository};
use fdc_backend::{bootstrap, config::AppConfig};
use std::{env, error::Error, sync::Arc};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("fdc_backend=info,tower_http=info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let config = AppConfig::from_env()?;
    if env::args().nth(1).as_deref() == Some("bootstrap-owner") {
        let database = bootstrap::connect_database(config.database_url.expose()).await?;
        let identity = IdentityService::new(
            Arc::new(PgIdentityRepository::new(database.clone())),
            config.jwt_secret.expose().as_bytes(),
        )?;
        identity
            .bootstrap_owner(
                &required_bootstrap_variable("FDC_BOOTSTRAP_ADMIN_EMAIL")?,
                &required_bootstrap_variable("FDC_BOOTSTRAP_ADMIN_PASSWORD")?,
                &required_bootstrap_variable("FDC_BOOTSTRAP_TENANT_NAME")?,
                &required_bootstrap_variable("FDC_BOOTSTRAP_TENANT_SLUG")?,
            )
            .await?;
        database.close().await;
        println!("Initial administrative tenant created.");
        return Ok(());
    }

    let app = bootstrap::build_app(config).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}

fn required_bootstrap_variable(name: &'static str) -> Result<String, env::VarError> {
    env::var(name)
}
