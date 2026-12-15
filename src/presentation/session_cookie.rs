//! Cookie HttpOnly do refresh token administrativo e proteção CSRF por `Origin` (ADR-014).

use axum::http::{HeaderMap, HeaderValue, header};
use std::sync::Arc;

pub(crate) const REFRESH_COOKIE_NAME: &str = "fdc_admin_refresh";
/// O cookie só acompanha as rotas de autenticação (refresh e logout).
const REFRESH_COOKIE_PATH: &str = "/api/v1/auth";
const CLEARED_COOKIE: &str =
    "fdc_admin_refresh=; HttpOnly; SameSite=Strict; Path=/api/v1/auth; Max-Age=0";
const CLEARED_SECURE_COOKIE: &str =
    "fdc_admin_refresh=; HttpOnly; SameSite=Strict; Path=/api/v1/auth; Max-Age=0; Secure";

#[derive(Clone)]
pub(crate) struct RefreshCookiePolicy {
    secure: bool,
    allowed_origins: Arc<[String]>,
}

impl RefreshCookiePolicy {
    /// `secure` é desligado apenas no ambiente local (HTTP); as origens são as mesmas do CORS.
    pub(crate) fn new(secure: bool, allowed_origins: &[String]) -> Self {
        Self {
            secure,
            allowed_origins: allowed_origins.into(),
        }
    }

    /// Requisições que usam o cookie precisam declarar uma origem configurada.
    pub(crate) fn origin_allowed(&self, headers: &HeaderMap) -> bool {
        headers
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|origin| self.allowed_origins.iter().any(|allowed| allowed == origin))
    }

    /// Cookie com o refresh token; `None` se o valor não puder formar um cabeçalho válido.
    pub(crate) fn issue(&self, token: &str, max_age_seconds: i64) -> Option<HeaderValue> {
        HeaderValue::from_str(&self.cookie(token, max_age_seconds.max(0))).ok()
    }

    pub(crate) fn clear(&self) -> HeaderValue {
        if self.secure {
            HeaderValue::from_static(CLEARED_SECURE_COOKIE)
        } else {
            HeaderValue::from_static(CLEARED_COOKIE)
        }
    }

    fn cookie(&self, value: &str, max_age: i64) -> String {
        let secure = if self.secure { "; Secure" } else { "" };
        format!(
            "{REFRESH_COOKIE_NAME}={value}; HttpOnly; SameSite=Strict; Path={REFRESH_COOKIE_PATH}; Max-Age={max_age}{secure}"
        )
    }
}

/// Valor do cookie de refresh, procurado em todos os cabeçalhos `Cookie`.
pub(crate) fn refresh_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == REFRESH_COOKIE_NAME)
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
#[path = "../../tests/unit/presentation/session_cookie.rs"]
mod tests;
