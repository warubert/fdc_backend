//! Identidade do consumidor de uma loja (ADR-031), separada da identidade administrativa.

use std::fmt;
use thiserror::Error;
use uuid::Uuid;

pub mod application;
pub mod infrastructure;
pub mod recovery;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ConsumerAccountId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ConsumerSessionId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ConsumerError {
    #[error("consumer input is invalid")]
    Validation,
}

/// E-mail de login normalizado. Segue também as regras do contato de e-mail do CRM, para que o
/// registro nunca aceite um endereço que o perfil do cliente recusaria.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConsumerEmail(String);

impl ConsumerEmail {
    pub fn parse(value: &str) -> Result<Self, ConsumerError> {
        let value = value.trim().to_ascii_lowercase();
        let Some((local, domain)) = value.split_once('@') else {
            return Err(ConsumerError::Validation);
        };
        if value.len() > 254
            || value.chars().any(char::is_control)
            || local.is_empty()
            || domain.is_empty()
            || domain.contains('@')
            || domain.starts_with('.')
            || domain.ends_with('.')
        {
            return Err(ConsumerError::Validation);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Nome informado no registro, gravado no cliente do CRM.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegistrationName(String);

impl RegistrationName {
    pub fn parse(value: &str) -> Result<Self, ConsumerError> {
        let value = value.trim();
        if value.is_empty() || value.chars().count() > 160 || value.chars().any(char::is_control) {
            return Err(ConsumerError::Validation);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Token opaco de sessão em claro: existe só na resposta de emissão.
#[derive(Clone, Eq, PartialEq)]
pub struct SessionToken(String);

impl SessionToken {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SessionToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SessionToken([REDACTED])")
    }
}

#[cfg(test)]
#[path = "../tests/unit/consumers.rs"]
mod tests;
