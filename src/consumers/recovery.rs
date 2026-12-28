//! Recuperação de acesso do consumidor (ADR-031): token de uso único com validade de uma hora,
//! entregue fora do caminho da resposta por uma porta de notificação, sem revelar se a conta
//! existe.

use super::{
    ConsumerEmail,
    application::{ConsumerApplicationError, ConsumerRepositoryError, StoreResolver},
};
use crate::{application::Clock, credentials, identity::TenantId};
use async_trait::async_trait;
use std::{fmt, sync::Arc};
use thiserror::Error;
use uuid::Uuid;

pub mod smtp;

pub const RESET_TOKEN_LIFETIME_SECONDS: i64 = 60 * 60;

#[derive(Clone)]
pub struct NewResetToken {
    pub id: Uuid,
    pub token_hash: Vec<u8>,
    pub expires_at_unix: i64,
}

#[async_trait]
pub trait ConsumerRecoveryRepository: Send + Sync {
    /// Invalida os tokens pendentes da conta e grava o novo; `false` se não há conta.
    async fn create_reset_token(
        &self,
        tenant_id: TenantId,
        email: &ConsumerEmail,
        token: NewResetToken,
    ) -> Result<bool, ConsumerRepositoryError>;

    async fn remove_reset_token(
        &self,
        tenant_id: TenantId,
        token_hash: &[u8],
    ) -> Result<(), ConsumerRepositoryError>;

    /// Atomicamente consome o token válido da loja, troca a senha e revoga as sessões da conta.
    async fn complete_password_reset(
        &self,
        tenant_id: TenantId,
        token_hash: &[u8],
        password_hash: &str,
    ) -> Result<bool, ConsumerRepositoryError>;
}

/// Falha de entrega, sem detalhes que possam carregar e-mail ou token.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
#[error("consumer notification delivery failed")]
pub struct NotificationError;

#[async_trait]
pub trait ConsumerAccountNotifier: Send + Sync {
    fn is_available(&self) -> bool;
    async fn send_password_reset(
        &self,
        email: &str,
        store_slug: &str,
        token: &str,
    ) -> Result<(), NotificationError>;
}

/// Token já persistido e ainda não enviado.
pub struct ResetDelivery {
    tenant_id: TenantId,
    email: ConsumerEmail,
    store_slug: String,
    token: String,
}

impl fmt::Debug for ResetDelivery {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ResetDelivery([REDACTED])")
    }
}

#[derive(Clone)]
pub struct ConsumerPasswordRecoveryService {
    stores: Arc<dyn StoreResolver>,
    repository: Arc<dyn ConsumerRecoveryRepository>,
    clock: Arc<dyn Clock>,
}

impl ConsumerPasswordRecoveryService {
    pub fn new(
        stores: Arc<dyn StoreResolver>,
        repository: Arc<dyn ConsumerRecoveryRepository>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            stores,
            repository,
            clock,
        }
    }

    /// Persiste o hash de um novo token e devolve a entrega pendente somente quando a conta
    /// existe; o envio fica a cargo de [`Self::deliver_reset`], fora do caminho da resposta.
    pub async fn prepare_reset(
        &self,
        store_slug: &str,
        email: &str,
        notifier: Option<&dyn ConsumerAccountNotifier>,
    ) -> Result<Option<ResetDelivery>, ConsumerApplicationError> {
        let tenant_id = self.store(store_slug).await?;
        if !notifier.is_some_and(|notifier| notifier.is_available()) {
            return Err(ConsumerApplicationError::Unavailable);
        }
        let email =
            ConsumerEmail::parse(email).map_err(|_| ConsumerApplicationError::Validation)?;
        let token =
            credentials::random_token_hex().map_err(|_| ConsumerApplicationError::Internal)?;
        let expires_at_unix = self
            .clock
            .now_unix()
            .checked_add(RESET_TOKEN_LIFETIME_SECONDS)
            .ok_or(ConsumerApplicationError::Internal)?;
        let created = self
            .repository
            .create_reset_token(
                tenant_id,
                &email,
                NewResetToken {
                    id: Uuid::new_v4(),
                    token_hash: credentials::token_hash(&token),
                    expires_at_unix,
                },
            )
            .await
            .map_err(|_| ConsumerApplicationError::Storage)?;
        Ok(created.then(|| ResetDelivery {
            tenant_id,
            email,
            store_slug: store_slug.trim().to_ascii_lowercase(),
            token,
        }))
    }

    /// Envia o token; em falha remove-o para que nenhum token não entregue permaneça válido.
    pub async fn deliver_reset(
        &self,
        delivery: ResetDelivery,
        notifier: &dyn ConsumerAccountNotifier,
    ) -> Result<(), ConsumerApplicationError> {
        let sent = notifier
            .send_password_reset(
                delivery.email.as_str(),
                &delivery.store_slug,
                &delivery.token,
            )
            .await;
        if sent.is_err() {
            self.repository
                .remove_reset_token(
                    delivery.tenant_id,
                    &credentials::token_hash(&delivery.token),
                )
                .await
                .map_err(|_| ConsumerApplicationError::Storage)?;
            return Err(ConsumerApplicationError::Unavailable);
        }
        Ok(())
    }

    /// Token inexistente, usado, expirado ou de outra loja recebe o mesmo erro.
    pub async fn complete_reset(
        &self,
        store_slug: &str,
        token: &str,
        new_password: &str,
    ) -> Result<(), ConsumerApplicationError> {
        let tenant_id = self.store(store_slug).await?;
        credentials::validate_password(new_password)
            .map_err(|_| ConsumerApplicationError::Validation)?;
        if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ConsumerApplicationError::Unauthenticated);
        }
        // Argon2 fica fora da transação da redefinição.
        let password_hash = credentials::hash_password(new_password)
            .map_err(|_| ConsumerApplicationError::Internal)?;
        let updated = self
            .repository
            .complete_password_reset(
                tenant_id,
                &credentials::token_hash(&token.to_ascii_lowercase()),
                &password_hash,
            )
            .await
            .map_err(|_| ConsumerApplicationError::Storage)?;
        if !updated {
            return Err(ConsumerApplicationError::Unauthenticated);
        }
        Ok(())
    }

    /// Loja ausente, fechada ou pendente é `NotFound`.
    pub async fn store(&self, slug: &str) -> Result<TenantId, ConsumerApplicationError> {
        self.stores
            .resolve_store(slug)
            .await
            .map_err(|_| ConsumerApplicationError::Storage)?
            .ok_or(ConsumerApplicationError::NotFound)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/consumers/recovery.rs"]
mod tests;
