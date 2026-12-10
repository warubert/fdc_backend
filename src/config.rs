use std::{env, fmt, fs, io, str::FromStr};

use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppEnvironment {
    Local,
    Staging,
    Production,
}

impl FromStr for AppEnvironment {
    type Err = ConfigError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "local" => Ok(Self::Local),
            "staging" => Ok(Self::Staging),
            "production" => Ok(Self::Production),
            _ => Err(ConfigError::InvalidEnvironment(value.to_owned())),
        }
    }
}

pub struct Secret(String);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

pub struct AppConfig {
    pub environment: AppEnvironment,
    pub database_url: Secret,
    pub object_storage: ObjectStorageConfig,
}

pub struct ObjectStorageConfig {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub access_key_id: Secret,
    pub secret_access_key: Secret,
    pub force_path_style: bool,
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to load .env: {0}")]
    Dotenv(#[from] dotenvy::Error),
    #[error("failed to inspect .env: {0}")]
    EnvFile(#[from] io::Error),
    #[error("required environment variable {0} is missing or not valid Unicode")]
    MissingVariable(&'static str),
    #[error("APP_ENV must be local, staging, or production; received {0}")]
    InvalidEnvironment(String),
    #[error("OBJECT_STORAGE_FORCE_PATH_STYLE must be true or false")]
    InvalidPathStyle,
}

impl AppConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        match fs::metadata(".env") {
            Ok(_) => {
                dotenvy::dotenv()?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(ConfigError::EnvFile(error)),
        }

        let environment = required("APP_ENV")?.parse()?;
        let force_path_style = required("OBJECT_STORAGE_FORCE_PATH_STYLE")?
            .parse()
            .map_err(|_| ConfigError::InvalidPathStyle)?;

        Ok(Self {
            environment,
            database_url: Secret(required("DATABASE_URL")?),
            object_storage: ObjectStorageConfig {
                endpoint: required("OBJECT_STORAGE_ENDPOINT")?,
                region: required("OBJECT_STORAGE_REGION")?,
                bucket: required("OBJECT_STORAGE_BUCKET")?,
                access_key_id: Secret(required("OBJECT_STORAGE_ACCESS_KEY_ID")?),
                secret_access_key: Secret(required("OBJECT_STORAGE_SECRET_ACCESS_KEY")?),
                force_path_style,
            },
        })
    }
}

fn required(name: &'static str) -> Result<String, ConfigError> {
    env::var(name).map_err(|_| ConfigError::MissingVariable(name))
}

#[cfg(test)]
mod tests {
    use super::{AppEnvironment, Secret};
    use std::str::FromStr;

    #[test]
    fn parses_supported_environments_case_insensitively() {
        assert!(matches!(
            AppEnvironment::from_str("local"),
            Ok(AppEnvironment::Local)
        ));
        assert!(matches!(
            AppEnvironment::from_str("STAGING"),
            Ok(AppEnvironment::Staging)
        ));
        assert!(matches!(
            AppEnvironment::from_str("Production"),
            Ok(AppEnvironment::Production)
        ));
    }

    #[test]
    fn rejects_unknown_environment() {
        assert!(AppEnvironment::from_str("development").is_err());
    }

    #[test]
    fn secret_debug_output_is_redacted() {
        let secret = Secret("do-not-log-this".to_owned());

        assert_eq!(format!("{secret:?}"), "[REDACTED]");
        assert_eq!(secret.expose(), "do-not-log-this");
    }
}
