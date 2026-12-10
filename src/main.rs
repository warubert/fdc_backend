use fdc_backend::{bootstrap, config::AppConfig};

fn main() -> Result<(), fdc_backend::config::ConfigError> {
    let config = AppConfig::from_env()?;
    let _app_state = bootstrap::build_app(config);
    Ok(())
}
