use std::{env, fmt, fs, io, net::IpAddr, str::FromStr};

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

impl From<String> for Secret {
    fn from(value: String) -> Self {
        Self(value)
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
    pub rate_limit_secret: Secret,
    pub trusted_proxies: Vec<IpNetwork>,
    /// Requisições por minuto por endereço IP em cada operação pública de credencial
    /// (ADR-012, ADR-020).
    pub auth_rate_limit_per_minute: u32,
    /// Cota geral por endereço das leituras da loja pública (ADR-036).
    pub store_read_rate_limit_per_minute: u32,
    /// Cota geral por endereço das escritas da loja pública sem cota própria (ADR-036).
    pub store_write_rate_limit_per_minute: u32,
    pub health_ready_token: Option<Secret>,
    pub cors_allowed_origins: Vec<String>,
    pub object_storage: ObjectStorageConfig,
    pub local_smtp: Option<LocalSmtpConfig>,
    /// URL pública do painel Admin para os links dos e-mails (ADR-026); sem ela, o e-mail de
    /// redefinição traz só o token.
    pub admin_app_url: Option<String>,
    /// Frete pelo SuperFrete (ADR-039); `None` deixa a integração desligada.
    pub superfrete: Option<SuperFreteConfig>,
}

/// Acesso ao SuperFrete e chave que cifra os tokens das lojas.
pub struct SuperFreteConfig {
    /// Sem ela a loja só se conecta com o token da própria conta.
    pub oauth: Option<SuperFreteOAuth>,
    /// Nome da aplicação e contato técnico, exigidos pelo SuperFrete.
    pub user_agent: String,
    /// 32 bytes em hexadecimal.
    pub credentials_key: Secret,
    pub endpoints: SuperFreteEndpoints,
}

/// Credenciais da plataforma, fornecidas pelo SuperFrete.
pub struct SuperFreteOAuth {
    pub client_id: String,
    pub client_secret: Secret,
    /// Página do Admin cadastrada no SuperFrete, que recebe `code` e `state`.
    pub redirect_uri: String,
}

pub struct SuperFreteEndpoints {
    pub authorize_url: String,
    pub token_url: String,
    pub calculator_url: String,
}

impl SuperFreteEndpoints {
    /// Só `production` usa o ambiente real.
    fn for_environment(environment: AppEnvironment) -> Self {
        let (authorize_url, token_url, calculator_url) = match environment {
            AppEnvironment::Production => (
                "https://web.superfrete.com/#/auth/authorize",
                "https://api.superfrete.com/api/v0/oauth/token",
                "https://api.superfrete.com/api/v0/calculator",
            ),
            AppEnvironment::Local | AppEnvironment::Staging => (
                "https://sandbox.superfrete.com/#/auth/authorize",
                "https://us-central1-sandbox-api-superfrete.cloudfunctions.net/apiIntegrationOAuth/api/v0/oauth/token",
                "https://sandbox.superfrete.com/api/v0/calculator",
            ),
        };
        Self {
            authorize_url: authorize_url.to_owned(),
            token_url: token_url.to_owned(),
            calculator_url: calculator_url.to_owned(),
        }
    }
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
    #[error("RATE_LIMIT_SECRET must contain at least 32 bytes and differ from JWT_SECRET")]
    InvalidRateLimitSecret,
    #[error("HEALTH_READY_TOKEN must contain at least 32 bytes and is required outside local")]
    InvalidHealthReadyToken,
    #[error("{0} still uses an example value; set a unique secret outside local")]
    ExampleSecret(&'static str),
    #[error(
        "AUTH_RATE_LIMIT_PER_MINUTE must be an integer from 1 to 100000 and at most 30 outside local"
    )]
    InvalidAuthRateLimit,
    #[error("{0} must be an integer from 1 to 100000 and at most its default outside local")]
    InvalidStoreRateLimit(&'static str),
    #[error("TRUSTED_PROXIES contains an invalid IP address or CIDR block")]
    InvalidTrustedProxy,
    #[error("CORS_ALLOWED_ORIGINS contains an invalid origin")]
    InvalidCorsOrigin,
    #[error("SMTP_PORT must be a valid port number")]
    InvalidSmtpPort,
    #[error(
        "ADMIN_APP_URL must be an http(s) URL without query, fragment or credentials, and https outside local"
    )]
    InvalidAdminAppUrl,
    #[error("{0} is missing or invalid; set every SUPERFRETE_* variable or none")]
    InvalidSuperFrete(&'static str),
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
        let rate_limit_secret = required("RATE_LIMIT_SECRET")?;
        let health_ready_token = env::var("HEALTH_READY_TOKEN")
            .ok()
            .filter(|token| !token.is_empty());
        validate_secrets(
            environment,
            &jwt_secret,
            &rate_limit_secret,
            health_ready_token.as_deref(),
        )?;
        let auth_rate_limit_per_minute = parse_auth_rate_limit(
            environment,
            env::var("AUTH_RATE_LIMIT_PER_MINUTE").ok().as_deref(),
        )?;
        let store_read_rate_limit_per_minute = store_rate_limit_from_env(
            "STORE_READ_RATE_LIMIT_PER_MINUTE",
            environment,
            DEFAULT_STORE_READ_RATE_LIMIT_PER_MINUTE,
        )?;
        let store_write_rate_limit_per_minute = store_rate_limit_from_env(
            "STORE_WRITE_RATE_LIMIT_PER_MINUTE",
            environment,
            DEFAULT_STORE_WRITE_RATE_LIMIT_PER_MINUTE,
        )?;
        let trusted_proxies =
            parse_trusted_proxies(&env::var("TRUSTED_PROXIES").unwrap_or_default())?;
        let cors_allowed_origins =
            parse_cors_origins(&env::var("CORS_ALLOWED_ORIGINS").unwrap_or_default())?;
        let admin_app_url =
            parse_admin_app_url(environment, env::var("ADMIN_APP_URL").ok().as_deref())?;
        let superfrete = parse_superfrete(
            environment,
            SuperFreteVariables {
                client_id: env::var("SUPERFRETE_CLIENT_ID").ok(),
                client_secret: env::var("SUPERFRETE_CLIENT_SECRET").ok(),
                redirect_uri: env::var("SUPERFRETE_REDIRECT_URI").ok(),
                user_agent: env::var("SUPERFRETE_USER_AGENT").ok(),
                credentials_key: env::var("SUPERFRETE_CREDENTIALS_KEY").ok(),
            },
        )?;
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
            rate_limit_secret: Secret(rate_limit_secret),
            trusted_proxies,
            auth_rate_limit_per_minute,
            store_read_rate_limit_per_minute,
            store_write_rate_limit_per_minute,
            health_ready_token: health_ready_token.map(Secret),
            cors_allowed_origins,
            local_smtp,
            admin_app_url,
            superfrete,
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

/// Limite por IP do ADR-012, usado quando `AUTH_RATE_LIMIT_PER_MINUTE` está ausente ou vazio e
/// teto fora do ambiente local (ADR-020).
pub const DEFAULT_AUTH_RATE_LIMIT_PER_MINUTE: u32 = 30;
pub(crate) const MAX_AUTH_RATE_LIMIT_PER_MINUTE: u32 = 100_000;

/// Cotas gerais da loja pública por endereço (ADR-036), com a regra do ADR-020.
pub const DEFAULT_STORE_READ_RATE_LIMIT_PER_MINUTE: u32 = 600;
pub const DEFAULT_STORE_WRITE_RATE_LIMIT_PER_MINUTE: u32 = 120;

/// Lê o limite por IP da autenticação: só pode ser aumentado em `APP_ENV=local` (ADR-020).
fn parse_auth_rate_limit(
    environment: AppEnvironment,
    value: Option<&str>,
) -> Result<u32, ConfigError> {
    parse_rate_limit(environment, value, DEFAULT_AUTH_RATE_LIMIT_PER_MINUTE)
        .ok_or(ConfigError::InvalidAuthRateLimit)
}

fn store_rate_limit_from_env(
    name: &'static str,
    environment: AppEnvironment,
    default: u32,
) -> Result<u32, ConfigError> {
    parse_store_rate_limit(name, environment, env::var(name).ok().as_deref(), default)
}

fn parse_store_rate_limit(
    name: &'static str,
    environment: AppEnvironment,
    value: Option<&str>,
    default: u32,
) -> Result<u32, ConfigError> {
    parse_rate_limit(environment, value, default).ok_or(ConfigError::InvalidStoreRateLimit(name))
}

/// Ausente ou vazio é o padrão; acima dele só em `local`.
fn parse_rate_limit(environment: AppEnvironment, value: Option<&str>, default: u32) -> Option<u32> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Some(default);
    };
    let ceiling = if environment == AppEnvironment::Local {
        MAX_AUTH_RATE_LIMIT_PER_MINUTE
    } else {
        default
    };
    value
        .parse::<u32>()
        .ok()
        .filter(|limit| (1..=ceiling).contains(limit))
}

const MIN_SECRET_BYTES: usize = 32;
/// Prefixo dos valores de exemplo versionados em `.env.example` (ADR-015).
const EXAMPLE_SECRET_PREFIX: &str = "replace-this-";

/// Valida tamanho, separação e uso de valores de exemplo dos segredos (ADR-015).
fn validate_secrets(
    environment: AppEnvironment,
    jwt_secret: &str,
    rate_limit_secret: &str,
    health_ready_token: Option<&str>,
) -> Result<(), ConfigError> {
    if jwt_secret.len() < MIN_SECRET_BYTES {
        return Err(ConfigError::InvalidJwtSecret);
    }
    if rate_limit_secret.len() < MIN_SECRET_BYTES || rate_limit_secret == jwt_secret {
        return Err(ConfigError::InvalidRateLimitSecret);
    }
    match health_ready_token {
        Some(token) if token.len() < MIN_SECRET_BYTES => {
            return Err(ConfigError::InvalidHealthReadyToken);
        }
        None if environment != AppEnvironment::Local => {
            return Err(ConfigError::InvalidHealthReadyToken);
        }
        _ => {}
    }
    if environment != AppEnvironment::Local {
        for (name, value) in [
            ("JWT_SECRET", Some(jwt_secret)),
            ("RATE_LIMIT_SECRET", Some(rate_limit_secret)),
            ("HEALTH_READY_TOKEN", health_ready_token),
        ] {
            if value.is_some_and(|value| value.starts_with(EXAMPLE_SECRET_PREFIX)) {
                return Err(ConfigError::ExampleSecret(name));
            }
        }
    }
    Ok(())
}

/// Endereço IP ou bloco CIDR de um proxy reverso confiável.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IpNetwork {
    address: IpAddr,
    prefix_len: u8,
}

impl IpNetwork {
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.address, ip.to_canonical()) {
            (IpAddr::V4(network), IpAddr::V4(ip)) => {
                prefix_matches(&network.octets(), &ip.octets(), self.prefix_len)
            }
            (IpAddr::V6(network), IpAddr::V6(ip)) => {
                prefix_matches(&network.octets(), &ip.octets(), self.prefix_len)
            }
            _ => false,
        }
    }
}

impl FromStr for IpNetwork {
    type Err = ConfigError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (address, prefix) = match value.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (value, None),
        };
        let address = address
            .parse::<IpAddr>()
            .map_err(|_| ConfigError::InvalidTrustedProxy)?
            .to_canonical();
        let max_prefix = if address.is_ipv4() { 32 } else { 128 };
        let prefix_len = match prefix {
            Some(prefix) => prefix
                .parse::<u8>()
                .ok()
                .filter(|prefix| (1..=max_prefix).contains(prefix))
                .ok_or(ConfigError::InvalidTrustedProxy)?,
            None => max_prefix,
        };
        Ok(Self {
            address,
            prefix_len,
        })
    }
}

fn prefix_matches(network: &[u8], ip: &[u8], prefix_len: u8) -> bool {
    let full_bytes = usize::from(prefix_len / 8);
    let remaining_bits = prefix_len % 8;
    if network[..full_bytes] != ip[..full_bytes] {
        return false;
    }
    if remaining_bits == 0 {
        return true;
    }
    let mask = u8::MAX << (8 - remaining_bits);
    network[full_bytes] & mask == ip[full_bytes] & mask
}

fn parse_trusted_proxies(value: &str) -> Result<Vec<IpNetwork>, ConfigError> {
    value
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(IpNetwork::from_str)
        .collect()
}

fn required(name: &'static str) -> Result<String, ConfigError> {
    env::var(name).map_err(|_| ConfigError::MissingVariable(name))
}

/// URL pública do painel Admin usada nos links dos e-mails (ADR-026). Opcional; quando
/// definida, precisa ser `http(s)://host[:porta][/caminho]` sem query, fragmento, credenciais
/// ou curinga, e `https` fora do local, porque o link carrega o token de redefinição. A barra
/// final é removida para compor `{url}/redefinir-senha`.
fn parse_admin_app_url(
    environment: AppEnvironment,
    value: Option<&str>,
) -> Result<Option<String>, ConfigError> {
    let Some(url) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let url = url.trim_end_matches('/');
    let rest = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
        (Some(rest), _) => rest,
        (None, Some(rest)) if environment == AppEnvironment::Local => rest,
        _ => return Err(ConfigError::InvalidAdminAppUrl),
    };
    let host = rest.split('/').next().unwrap_or_default();
    let valid = !host.is_empty()
        && !url.contains(['?', '#', '@', '*', '\\'])
        && !url
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
        && axum::http::Uri::try_from(url).is_ok();
    if valid {
        Ok(Some(url.to_owned()))
    } else {
        Err(ConfigError::InvalidAdminAppUrl)
    }
}

struct SuperFreteVariables {
    client_id: Option<String>,
    client_secret: Option<String>,
    redirect_uri: Option<String>,
    user_agent: Option<String>,
    credentials_key: Option<String>,
}

/// Contato e chave ligam a integração; as três do OAuth são opcionais, juntas. Configuração parcial
/// impede a inicialização (ADR-039).
fn parse_superfrete(
    environment: AppEnvironment,
    variables: SuperFreteVariables,
) -> Result<Option<SuperFreteConfig>, ConfigError> {
    let present = |value: Option<String>| {
        value
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let client_id = present(variables.client_id);
    let client_secret = present(variables.client_secret);
    let redirect_uri = present(variables.redirect_uri);
    let user_agent = present(variables.user_agent);
    let credentials_key = present(variables.credentials_key);
    if [
        &client_id,
        &client_secret,
        &redirect_uri,
        &user_agent,
        &credentials_key,
    ]
    .into_iter()
    .all(Option::is_none)
    {
        return Ok(None);
    }
    let require = |value: Option<String>, name, valid: &dyn Fn(&str) -> bool| {
        value
            .filter(|value| valid(value))
            .ok_or(ConfigError::InvalidSuperFrete(name))
    };
    let real_secret = |value: &str| {
        environment == AppEnvironment::Local || !value.starts_with(EXAMPLE_SECRET_PREFIX)
    };
    let header = |value: &str| axum::http::HeaderValue::from_str(value).is_ok();
    let key = |value: &str| hex::decode(value).is_ok_and(|key| key.len() == 32);
    let url = |value: &str| matches!(parse_admin_app_url(environment, Some(value)), Ok(Some(_)));
    let oauth = if client_id.is_none() && client_secret.is_none() && redirect_uri.is_none() {
        None
    } else {
        Some(SuperFreteOAuth {
            client_id: require(client_id, "SUPERFRETE_CLIENT_ID", &|_| true)?,
            client_secret: require(client_secret, "SUPERFRETE_CLIENT_SECRET", &real_secret)
                .map(Secret)?,
            redirect_uri: require(redirect_uri, "SUPERFRETE_REDIRECT_URI", &url)?,
        })
    };
    Ok(Some(SuperFreteConfig {
        oauth,
        user_agent: require(user_agent, "SUPERFRETE_USER_AGENT", &header)?,
        credentials_key: require(credentials_key, "SUPERFRETE_CREDENTIALS_KEY", &key)
            .map(Secret)?,
        endpoints: SuperFreteEndpoints::for_environment(environment),
    }))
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
