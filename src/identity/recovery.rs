use async_trait::async_trait;
use rand::{TryRng, rngs::SysRng};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

use super::application::{IdentityError, RepositoryError, hash_password};

pub mod smtp;

const RESET_TOKEN_LIFETIME_SECONDS: u64 = 60 * 60;

#[async_trait]
pub trait PasswordRecoveryRepository: Send + Sync {
    async fn create_reset_token(
        &self,
        email: &str,
        token_hash: &[u8],
        expires_at_unix: i64,
    ) -> Result<bool, RepositoryError>;
    async fn remove_reset_token(&self, token_hash: &[u8]) -> Result<(), RepositoryError>;
    async fn complete_password_reset(
        &self,
        token_hash: &[u8],
        password_hash: &str,
    ) -> Result<bool, RepositoryError>;
}

#[async_trait]
pub trait RecoveryEmailSender: Send + Sync {
    fn is_available(&self) -> bool;
    async fn send_reset_link(&self, email: &str, token: &str) -> Result<(), RecoveryEmailError>;
}

#[derive(Debug, Error)]
pub enum RecoveryEmailError {
    #[error("email delivery is unavailable")]
    Unavailable,
    #[error("email delivery failed")]
    Failed,
}

/// Token de redefinição já persistido e ainda não enviado.
pub struct ResetDelivery {
    email: String,
    token: String,
    token_hash: Vec<u8>,
}

impl std::fmt::Debug for ResetDelivery {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ResetDelivery([REDACTED])")
    }
}

#[derive(Clone)]
pub struct PasswordRecoveryService {
    repository: std::sync::Arc<dyn PasswordRecoveryRepository>,
}

impl PasswordRecoveryService {
    pub fn new(repository: std::sync::Arc<dyn PasswordRecoveryRepository>) -> Self {
        Self { repository }
    }

    /// Valida o e-mail e persiste o hash de um novo token. Devolve a entrega pendente somente
    /// quando a conta existe; o envio fica a cargo de [`Self::deliver_reset`], para que a
    /// resposta HTTP não dependa da existência da conta nem do SMTP (ADR-015).
    pub async fn prepare_reset(
        &self,
        email: &str,
        sender: &dyn RecoveryEmailSender,
    ) -> Result<Option<ResetDelivery>, IdentityError> {
        if !sender.is_available() {
            return Err(IdentityError::Unavailable);
        }
        let email = super::application::normalize_email(email)?;
        let mut token_bytes = [0_u8; 32];
        SysRng
            .try_fill_bytes(&mut token_bytes)
            .map_err(|_| IdentityError::Internal)?;
        let token = hex::encode(token_bytes);
        let token_hash = Sha256::digest(token.as_bytes()).to_vec();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|duration| i64::try_from(duration.as_secs()).ok())
            .ok_or(IdentityError::Internal)?;
        let expires_at = now
            .checked_add(RESET_TOKEN_LIFETIME_SECONDS as i64)
            .ok_or(IdentityError::Internal)?;

        let created = self
            .repository
            .create_reset_token(&email, &token_hash, expires_at)
            .await
            .map_err(|_| IdentityError::Internal)?;
        Ok(created.then_some(ResetDelivery {
            email,
            token,
            token_hash,
        }))
    }

    /// Envia o token; em falha remove-o para que nenhum token não entregue permaneça válido.
    pub async fn deliver_reset(
        &self,
        delivery: ResetDelivery,
        sender: &dyn RecoveryEmailSender,
    ) -> Result<(), IdentityError> {
        if sender
            .send_reset_link(&delivery.email, &delivery.token)
            .await
            .is_err()
        {
            self.repository
                .remove_reset_token(&delivery.token_hash)
                .await
                .map_err(|_| IdentityError::Internal)?;
            return Err(IdentityError::Unavailable);
        }
        Ok(())
    }

    pub async fn complete_reset(
        &self,
        token: &str,
        new_password: &str,
    ) -> Result<(), IdentityError> {
        if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(IdentityError::Validation);
        }
        super::application::validate_password(new_password)?;
        let token_hash = Sha256::digest(token.as_bytes());
        let password_hash = hash_password(new_password)?;
        let updated = self
            .repository
            .complete_password_reset(&token_hash, &password_hash)
            .await
            .map_err(|_| IdentityError::Internal)?;
        if !updated {
            return Err(IdentityError::Unauthenticated);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/identity/recovery.rs"]
mod tests;
