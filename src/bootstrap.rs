use crate::config::AppConfig;

pub struct AppState {
    pub config: AppConfig,
}

pub fn build_app(config: AppConfig) -> AppState {
    AppState { config }
}
