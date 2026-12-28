//! Casos de uso da conta do consumidor (ADR-031): registro, login e sessão por token opaco.
//! A loja vem sempre do slug resolvido; o cliente do CRM, sempre da sessão.

use super::{ConsumerAccountId, ConsumerEmail, ConsumerSessionId, RegistrationName, SessionToken};
use crate::{
    application::Clock,
    credentials,
    customers::{
        CustomerAddress, CustomerAddressId, CustomerId, DeliveryAddress,
        application::{ConsumerProfile, ConsumerProfileError},
    },
    identity::TenantId,
};
use async_trait::async_trait;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

/// Validade absoluta da sessão; não há renovação.
pub const SESSION_LIFETIME_SECONDS: i64 = 30 * 24 * 60 * 60;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ConsumerApplicationError {
    #[error("consumer input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("credentials are invalid")]
    InvalidCredentials,
    #[error("resource was not found")]
    NotFound,
    #[error("the e-mail is already registered in this store")]
    EmailAlreadyRegistered,
    #[error("address limit was reached")]
    AddressLimitReached,
    #[error("consumer storage is unavailable")]
    Storage,
    #[error("consumer notification delivery is unavailable")]
    Unavailable,
    #[error("consumer operation failed")]
    Internal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ConsumerRepositoryError {
    #[error("the e-mail is already registered in this store")]
    EmailAlreadyRegistered,
    #[error("consumer repository operation failed")]
    Storage,
}

/// Conta a criar junto com o cliente do CRM; só carrega o hash da senha.
#[derive(Clone)]
pub struct NewConsumerAccount {
    pub tenant_id: TenantId,
    pub account_id: ConsumerAccountId,
    pub customer_id: CustomerId,
    pub name: RegistrationName,
    pub email: ConsumerEmail,
    pub password_hash: String,
}

#[derive(Clone)]
pub struct NewSession {
    pub id: ConsumerSessionId,
    pub token_hash: Vec<u8>,
    pub expires_at_unix: i64,
}

#[derive(Clone)]
pub struct StoredCredentials {
    pub account_id: ConsumerAccountId,
    pub password_hash: String,
}

#[derive(Clone)]
pub struct StoredSession {
    pub id: ConsumerSessionId,
    pub account_id: ConsumerAccountId,
    pub customer_id: CustomerId,
    pub expires_at_unix: i64,
    pub revoked: bool,
}

/// Consumidor autenticado numa loja.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConsumerPrincipal {
    pub tenant_id: TenantId,
    pub account_id: ConsumerAccountId,
    pub customer_id: CustomerId,
    pub session_id: ConsumerSessionId,
    pub expires_at_unix: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IssuedSession {
    pub token: SessionToken,
    pub expires_at_unix: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccountView {
    pub id: ConsumerAccountId,
    pub email: String,
    pub name: String,
    pub phone: Option<String>,
    pub height_cm: Option<u16>,
    pub session_expires_at_unix: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Registration {
    pub account: AccountView,
    pub session: IssuedSession,
}

#[async_trait]
pub trait StoreResolver: Send + Sync {
    /// Só vitrine aberta resolve.
    async fn resolve_store(&self, slug: &str) -> Result<Option<TenantId>, ConsumerRepositoryError>;
}

#[async_trait]
pub trait ConsumerAccountRepository: Send + Sync {
    /// Cria atomicamente o cliente no CRM, a conta e a primeira sessão.
    async fn register(
        &self,
        account: NewConsumerAccount,
        session: NewSession,
    ) -> Result<(), ConsumerRepositoryError>;

    async fn credentials_by_email(
        &self,
        tenant_id: TenantId,
        email: &ConsumerEmail,
    ) -> Result<Option<StoredCredentials>, ConsumerRepositoryError>;

    /// Cria a sessão somente se o hash verificado ainda é o da conta; `false` quando a conta
    /// foi removida ou a senha trocada depois da verificação.
    async fn create_session(
        &self,
        tenant_id: TenantId,
        account_id: ConsumerAccountId,
        verified_password_hash: &str,
        session: NewSession,
    ) -> Result<bool, ConsumerRepositoryError>;

    async fn session_by_token_hash(
        &self,
        tenant_id: TenantId,
        token_hash: &[u8],
    ) -> Result<Option<StoredSession>, ConsumerRepositoryError>;

    async fn revoke_session(
        &self,
        tenant_id: TenantId,
        session_id: ConsumerSessionId,
    ) -> Result<(), ConsumerRepositoryError>;

    async fn account_email(
        &self,
        tenant_id: TenantId,
        account_id: ConsumerAccountId,
    ) -> Result<Option<String>, ConsumerRepositoryError>;
}

/// Perfil do cliente no CRM, pelos casos de uso do Customers.
#[async_trait]
pub trait CustomerProfilePort: Send + Sync {
    async fn profile(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
    ) -> Result<ConsumerProfile, ConsumerProfileError>;

    async fn update_profile(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        name: &str,
        phone: Option<&str>,
        height_cm: Option<Option<i64>>,
    ) -> Result<ConsumerProfile, ConsumerProfileError>;

    async fn add_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        input: DeliveryAddress,
    ) -> Result<CustomerAddress, ConsumerProfileError>;

    async fn update_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        address_id: CustomerAddressId,
        input: DeliveryAddress,
    ) -> Result<CustomerAddress, ConsumerProfileError>;

    async fn set_default_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        address_id: CustomerAddressId,
    ) -> Result<CustomerAddress, ConsumerProfileError>;

    async fn remove_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        address_id: CustomerAddressId,
    ) -> Result<(), ConsumerProfileError>;
}

#[derive(Clone)]
pub struct ConsumerAccountService {
    stores: Arc<dyn StoreResolver>,
    repository: Arc<dyn ConsumerAccountRepository>,
    profiles: Arc<dyn CustomerProfilePort>,
    clock: Arc<dyn Clock>,
    /// Campo para os testes observarem contra qual hash o login verifica a senha.
    verify_password: fn(&str, &str) -> bool,
}

impl ConsumerAccountService {
    pub fn new(
        stores: Arc<dyn StoreResolver>,
        repository: Arc<dyn ConsumerAccountRepository>,
        profiles: Arc<dyn CustomerProfilePort>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            stores,
            repository,
            profiles,
            clock,
            verify_password: credentials::verify_password,
        }
    }

    /// Loja ausente, fechada ou pendente é `NotFound`.
    pub async fn store(&self, slug: &str) -> Result<TenantId, ConsumerApplicationError> {
        self.stores
            .resolve_store(slug)
            .await
            .map_err(map_repository_error)?
            .ok_or(ConsumerApplicationError::NotFound)
    }

    pub async fn register(
        &self,
        store_slug: &str,
        name: &str,
        email: &str,
        password: &str,
    ) -> Result<Registration, ConsumerApplicationError> {
        let tenant_id = self.store(store_slug).await?;
        let name = RegistrationName::parse(name).map_err(|_| validation())?;
        let email = ConsumerEmail::parse(email).map_err(|_| validation())?;
        credentials::validate_password(password).map_err(|_| validation())?;
        // Argon2 fica fora da transação do registro.
        let password_hash = credentials::hash_password(password).map_err(|_| internal())?;
        let account_id = ConsumerAccountId(Uuid::new_v4());
        let (session, issued) = self.new_session()?;
        self.repository
            .register(
                NewConsumerAccount {
                    tenant_id,
                    account_id,
                    customer_id: CustomerId(Uuid::new_v4()),
                    name: name.clone(),
                    email: email.clone(),
                    password_hash,
                },
                session,
            )
            .await
            .map_err(map_repository_error)?;
        Ok(Registration {
            account: AccountView {
                id: account_id,
                email: email.as_str().to_owned(),
                name: name.as_str().to_owned(),
                phone: None,
                height_cm: None,
                session_expires_at_unix: issued.expires_at_unix,
            },
            session: issued,
        })
    }

    /// E-mail desconhecido e senha errada devolvem o mesmo erro e custam uma verificação
    /// Argon2id.
    pub async fn login(
        &self,
        store_slug: &str,
        email: &str,
        password: &str,
    ) -> Result<IssuedSession, ConsumerApplicationError> {
        let tenant_id = self.store(store_slug).await?;
        let email = ConsumerEmail::parse(email).map_err(|_| validation())?;
        if password.is_empty() || password.len() > credentials::MAX_PASSWORD_BYTES {
            return Err(ConsumerApplicationError::InvalidCredentials);
        }
        let account = self
            .repository
            .credentials_by_email(tenant_id, &email)
            .await
            .map_err(map_repository_error)?;
        let Some(account) = account else {
            let dummy = credentials::dummy_password_hash().map_err(|_| internal())?;
            let _ = (self.verify_password)(password, dummy);
            return Err(ConsumerApplicationError::InvalidCredentials);
        };
        if !(self.verify_password)(password, &account.password_hash) {
            return Err(ConsumerApplicationError::InvalidCredentials);
        }
        let (session, issued) = self.new_session()?;
        let created = self
            .repository
            .create_session(
                tenant_id,
                account.account_id,
                &account.password_hash,
                session,
            )
            .await
            .map_err(map_repository_error)?;
        if !created {
            return Err(ConsumerApplicationError::InvalidCredentials);
        }
        Ok(issued)
    }

    /// A loja é resolvida antes da sessão: loja fechada responde `NotFound` mesmo com token
    /// válido, e a sessão só vale na loja em que foi emitida.
    pub async fn authenticate(
        &self,
        store_slug: &str,
        token: Option<&str>,
    ) -> Result<ConsumerPrincipal, ConsumerApplicationError> {
        let tenant_id = self.store(store_slug).await?;
        let token = token
            .filter(|token| is_token(token))
            .ok_or(ConsumerApplicationError::Unauthenticated)?;
        let session = self
            .repository
            .session_by_token_hash(
                tenant_id,
                &credentials::token_hash(&token.to_ascii_lowercase()),
            )
            .await
            .map_err(map_repository_error)?
            .filter(|session| !session.revoked && session.expires_at_unix > self.clock.now_unix())
            .ok_or(ConsumerApplicationError::Unauthenticated)?;
        Ok(ConsumerPrincipal {
            tenant_id,
            account_id: session.account_id,
            customer_id: session.customer_id,
            session_id: session.id,
            expires_at_unix: session.expires_at_unix,
        })
    }

    pub async fn logout(
        &self,
        principal: &ConsumerPrincipal,
    ) -> Result<(), ConsumerApplicationError> {
        self.repository
            .revoke_session(principal.tenant_id, principal.session_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn account(
        &self,
        principal: &ConsumerPrincipal,
    ) -> Result<AccountView, ConsumerApplicationError> {
        let profile = self
            .profiles
            .profile(principal.tenant_id, principal.customer_id)
            .await
            .map_err(map_profile_error)?;
        self.account_view(principal, profile).await
    }

    pub async fn update_profile(
        &self,
        principal: &ConsumerPrincipal,
        name: &str,
        phone: Option<&str>,
        height_cm: Option<Option<i64>>,
    ) -> Result<AccountView, ConsumerApplicationError> {
        let profile = self
            .profiles
            .update_profile(
                principal.tenant_id,
                principal.customer_id,
                name,
                phone,
                height_cm,
            )
            .await
            .map_err(map_profile_error)?;
        self.account_view(principal, profile).await
    }

    pub async fn addresses(
        &self,
        principal: &ConsumerPrincipal,
    ) -> Result<Vec<CustomerAddress>, ConsumerApplicationError> {
        self.profiles
            .profile(principal.tenant_id, principal.customer_id)
            .await
            .map(|profile| profile.addresses)
            .map_err(map_profile_error)
    }

    /// Endereço de outra conta ou loja é indistinguível de um inexistente.
    pub async fn address(
        &self,
        principal: &ConsumerPrincipal,
        address_id: CustomerAddressId,
    ) -> Result<CustomerAddress, ConsumerApplicationError> {
        self.addresses(principal)
            .await?
            .into_iter()
            .find(|address| address.id == address_id)
            .ok_or(ConsumerApplicationError::NotFound)
    }

    pub async fn add_address(
        &self,
        principal: &ConsumerPrincipal,
        input: DeliveryAddress,
    ) -> Result<CustomerAddress, ConsumerApplicationError> {
        self.profiles
            .add_address(principal.tenant_id, principal.customer_id, input)
            .await
            .map_err(map_profile_error)
    }

    pub async fn update_address(
        &self,
        principal: &ConsumerPrincipal,
        address_id: CustomerAddressId,
        input: DeliveryAddress,
    ) -> Result<CustomerAddress, ConsumerApplicationError> {
        self.profiles
            .update_address(
                principal.tenant_id,
                principal.customer_id,
                address_id,
                input,
            )
            .await
            .map_err(map_profile_error)
    }

    pub async fn set_default_address(
        &self,
        principal: &ConsumerPrincipal,
        address_id: CustomerAddressId,
    ) -> Result<CustomerAddress, ConsumerApplicationError> {
        self.profiles
            .set_default_address(principal.tenant_id, principal.customer_id, address_id)
            .await
            .map_err(map_profile_error)
    }

    pub async fn remove_address(
        &self,
        principal: &ConsumerPrincipal,
        address_id: CustomerAddressId,
    ) -> Result<(), ConsumerApplicationError> {
        self.profiles
            .remove_address(principal.tenant_id, principal.customer_id, address_id)
            .await
            .map_err(map_profile_error)
    }

    async fn account_view(
        &self,
        principal: &ConsumerPrincipal,
        profile: ConsumerProfile,
    ) -> Result<AccountView, ConsumerApplicationError> {
        let email = self
            .repository
            .account_email(principal.tenant_id, principal.account_id)
            .await
            .map_err(map_repository_error)?
            .ok_or(ConsumerApplicationError::Unauthenticated)?;
        Ok(AccountView {
            id: principal.account_id,
            email,
            name: profile.name,
            phone: profile.phone,
            height_cm: profile.height_cm,
            session_expires_at_unix: principal.expires_at_unix,
        })
    }

    fn new_session(&self) -> Result<(NewSession, IssuedSession), ConsumerApplicationError> {
        let token = credentials::random_token_hex().map_err(|_| internal())?;
        let expires_at_unix = self
            .clock
            .now_unix()
            .checked_add(SESSION_LIFETIME_SECONDS)
            .ok_or_else(internal)?;
        Ok((
            NewSession {
                id: ConsumerSessionId(Uuid::new_v4()),
                token_hash: credentials::token_hash(&token),
                expires_at_unix,
            },
            IssuedSession {
                token: SessionToken::new(token),
                expires_at_unix,
            },
        ))
    }
}

/// 64 caracteres hexadecimais, o formato dos tokens emitidos.
fn is_token(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

const fn validation() -> ConsumerApplicationError {
    ConsumerApplicationError::Validation
}

const fn internal() -> ConsumerApplicationError {
    ConsumerApplicationError::Internal
}

fn map_repository_error(error: ConsumerRepositoryError) -> ConsumerApplicationError {
    match error {
        ConsumerRepositoryError::EmailAlreadyRegistered => {
            ConsumerApplicationError::EmailAlreadyRegistered
        }
        ConsumerRepositoryError::Storage => ConsumerApplicationError::Storage,
    }
}

fn map_profile_error(error: ConsumerProfileError) -> ConsumerApplicationError {
    match error {
        ConsumerProfileError::Validation => ConsumerApplicationError::Validation,
        ConsumerProfileError::NotFound => ConsumerApplicationError::NotFound,
        ConsumerProfileError::AddressLimitReached => ConsumerApplicationError::AddressLimitReached,
        ConsumerProfileError::Storage => ConsumerApplicationError::Storage,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/consumers/application.rs"]
mod tests;
