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
    pub jwt_secret: Secret,
    pub cors_allowed_origins: Vec<String>,
    pub object_storage: ObjectStorageConfig,
    pub local_smtp: Option<LocalSmtpConfig>,
}

pub struct LocalSmtpConfig {
    pub host: String,
    pub port: u16,
    pub from: String,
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
    #[error("JWT_SECRET must contain at least 32 bytes")]
    InvalidJwtSecret,
    #[error("CORS_ALLOWED_ORIGINS contains an invalid origin")]
    InvalidCorsOrigin,
    #[error("SMTP_PORT must be a valid port number")]
    InvalidSmtpPort,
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
        let jwt_secret = required("JWT_SECRET")?;
        if jwt_secret.len() < 32 {
            return Err(ConfigError::InvalidJwtSecret);
        }
        let cors_allowed_origins =
            parse_cors_origins(&env::var("CORS_ALLOWED_ORIGINS").unwrap_or_default())?;
        let local_smtp = local_smtp_config(
            environment,
            env::var("SMTP_HOST").ok(),
            env::var("SMTP_PORT").ok(),
            env::var("SMTP_FROM").ok(),
        )?;

        Ok(Self {
            environment,
            database_url: Secret(required("DATABASE_URL")?),
            jwt_secret: Secret(jwt_secret),
            cors_allowed_origins,
            local_smtp,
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

fn local_smtp_config(
    environment: AppEnvironment,
    host: Option<String>,
    port: Option<String>,
    from: Option<String>,
) -> Result<Option<LocalSmtpConfig>, ConfigError> {
    if environment != AppEnvironment::Local {
        return Ok(None);
    }
    let port = port
        .unwrap_or_else(|| "1025".to_owned())
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or(ConfigError::InvalidSmtpPort)?;
    Ok(Some(LocalSmtpConfig {
        host: host.unwrap_or_else(|| "127.0.0.1".to_owned()),
        port,
        from: from.unwrap_or_else(|| "fdc-local@example.test".to_owned()),
    }))
}

fn required(name: &'static str) -> Result<String, ConfigError> {
    env::var(name).map_err(|_| ConfigError::MissingVariable(name))
}

fn parse_cors_origins(value: &str) -> Result<Vec<String>, ConfigError> {
    value
        .split(',')
        .map(str::trim)
        .filter(|origin| !origin.is_empty())
        .map(|origin| {
            let authority = origin
                .strip_prefix("https://")
                .or_else(|| origin.strip_prefix("http://"));
            if authority.is_some_and(|authority| {
                !authority.is_empty() && !authority.contains(['/', '?', '#', '@', '*'])
            }) && axum::http::HeaderValue::from_str(origin).is_ok()
            {
                Ok(origin.to_owned())
            } else {
                Err(ConfigError::InvalidCorsOrigin)
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "../tests/unit/config.rs"]
mod tests;
