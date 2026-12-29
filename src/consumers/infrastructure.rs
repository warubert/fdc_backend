//! Persistência da identidade do consumidor e adapters para os contextos vizinhos (ADR-031).

use super::{
    ConsumerAccountId, ConsumerEmail, ConsumerSessionId,
    application::{
        ConsumerAccountRepository, ConsumerRepositoryError, CustomerProfilePort,
        NewConsumerAccount, NewSession, StoreResolver, StoredCredentials, StoredSession,
    },
    recovery::{ConsumerRecoveryRepository, NewResetToken},
};
use crate::{
    customers::{
        CustomerAddress, CustomerAddressId, CustomerId, DeliveryAddress,
        application::{ConsumerProfile, ConsumerProfileError, CustomersService},
        infrastructure::create_customer_for_consumer_on_connection,
    },
    identity::TenantId,
    sales::{
        application::ConsumerIdentity,
        checkout::{AddressBookError, CheckoutAddressBook, ContactDefaults},
        order::ShippingAddressInput,
    },
    storefront::application::{PublicStoreAddress, StorefrontResolver},
};
use async_trait::async_trait;
use sqlx::{PgConnection, PgPool, Row};
use std::sync::Arc;
use uuid::Uuid;

const EMAIL_UNIQUE_INDEX: &str = "consumer_accounts_tenant_email_unique";

#[derive(Clone)]
pub struct PgConsumerAccountRepository {
    pool: PgPool,
}

impl PgConsumerAccountRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ConsumerAccountRepository for PgConsumerAccountRepository {
    async fn register(
        &self,
        account: NewConsumerAccount,
        session: NewSession,
    ) -> Result<(), ConsumerRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        create_customer_for_consumer_on_connection(
            &mut transaction,
            account.tenant_id,
            account.customer_id,
            account.name.as_str(),
            account.email.as_str(),
        )
        .await
        .map_err(storage)?;
        sqlx::query(
            "INSERT INTO consumer_accounts (id, tenant_id, customer_id, email, password_hash) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(account.account_id.0)
        .bind(account.tenant_id.0)
        .bind(account.customer_id.0)
        .bind(account.email.as_str())
        .bind(&account.password_hash)
        .execute(&mut *transaction)
        .await
        .map_err(map_account_error)?;
        let created = insert_session(
            &mut transaction,
            account.tenant_id,
            account.account_id,
            &account.password_hash,
            &session,
        )
        .await?;
        if !created {
            return Err(ConsumerRepositoryError::Storage);
        }
        transaction.commit().await.map_err(storage)?;
        purge_expired_sessions(&self.pool, account.tenant_id).await;
        Ok(())
    }

    async fn credentials_by_email(
        &self,
        tenant_id: TenantId,
        email: &ConsumerEmail,
    ) -> Result<Option<StoredCredentials>, ConsumerRepositoryError> {
        let row = sqlx::query(
            "SELECT id, password_hash FROM consumer_accounts \
             WHERE tenant_id = $1 AND lower(email) = $2",
        )
        .bind(tenant_id.0)
        .bind(email.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?;
        Ok(row.map(|row| StoredCredentials {
            account_id: ConsumerAccountId(row.get("id")),
            password_hash: row.get("password_hash"),
        }))
    }

    async fn create_session(
        &self,
        tenant_id: TenantId,
        account_id: ConsumerAccountId,
        verified_password_hash: &str,
        session: NewSession,
    ) -> Result<bool, ConsumerRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(storage)?;
        let created = insert_session(
            &mut connection,
            tenant_id,
            account_id,
            verified_password_hash,
            &session,
        )
        .await?;
        drop(connection);
        if created {
            purge_expired_sessions(&self.pool, tenant_id).await;
        }
        Ok(created)
    }

    async fn session_by_token_hash(
        &self,
        tenant_id: TenantId,
        token_hash: &[u8],
    ) -> Result<Option<StoredSession>, ConsumerRepositoryError> {
        let row = sqlx::query(
            "SELECT s.id, s.account_id, a.customer_id, \
                    EXTRACT(EPOCH FROM s.expires_at)::bigint AS expires_at, \
                    s.revoked_at IS NOT NULL AS revoked \
             FROM consumer_sessions s \
             JOIN consumer_accounts a ON a.tenant_id = s.tenant_id AND a.id = s.account_id \
             WHERE s.token_hash = $2 AND s.tenant_id = $1",
        )
        .bind(tenant_id.0)
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?;
        Ok(row.map(|row| StoredSession {
            id: ConsumerSessionId(row.get("id")),
            account_id: ConsumerAccountId(row.get("account_id")),
            customer_id: CustomerId(row.get("customer_id")),
            expires_at_unix: row.get("expires_at"),
            revoked: row.get("revoked"),
        }))
    }

    async fn revoke_session(
        &self,
        tenant_id: TenantId,
        session_id: ConsumerSessionId,
    ) -> Result<(), ConsumerRepositoryError> {
        sqlx::query(
            "UPDATE consumer_sessions SET revoked_at = now() \
             WHERE tenant_id = $1 AND id = $2 AND revoked_at IS NULL",
        )
        .bind(tenant_id.0)
        .bind(session_id.0)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    async fn account_email(
        &self,
        tenant_id: TenantId,
        account_id: ConsumerAccountId,
    ) -> Result<Option<String>, ConsumerRepositoryError> {
        sqlx::query_scalar("SELECT email FROM consumer_accounts WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.0)
            .bind(account_id.0)
            .fetch_optional(&self.pool)
            .await
            .map_err(storage)
    }
}

#[async_trait]
impl ConsumerRecoveryRepository for PgConsumerAccountRepository {
    async fn create_reset_token(
        &self,
        tenant_id: TenantId,
        email: &ConsumerEmail,
        token: NewResetToken,
    ) -> Result<bool, ConsumerRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        // O lock na conta serializa pedidos concorrentes: só o último token fica pendente.
        let account_id: Option<uuid::Uuid> = sqlx::query_scalar(
            "SELECT id FROM consumer_accounts WHERE tenant_id = $1 AND lower(email) = $2 \
             FOR UPDATE",
        )
        .bind(tenant_id.0)
        .bind(email.as_str())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(storage)?;
        let Some(account_id) = account_id else {
            drop(transaction);
            // Também sem conta, para que o pedido não se distinga pelo trabalho feito.
            purge_expired_reset_tokens(&self.pool, tenant_id).await;
            return Ok(false);
        };
        consume_pending_tokens(&mut transaction, tenant_id, account_id).await?;
        sqlx::query(
            "INSERT INTO consumer_password_reset_tokens \
             (id, tenant_id, account_id, token_hash, expires_at) \
             VALUES ($1, $2, $3, $4, to_timestamp($5))",
        )
        .bind(token.id)
        .bind(tenant_id.0)
        .bind(account_id)
        .bind(&token.token_hash)
        .bind(token.expires_at_unix)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;
        transaction.commit().await.map_err(storage)?;
        purge_expired_reset_tokens(&self.pool, tenant_id).await;
        Ok(true)
    }

    async fn remove_reset_token(
        &self,
        tenant_id: TenantId,
        token_hash: &[u8],
    ) -> Result<(), ConsumerRepositoryError> {
        sqlx::query(
            "DELETE FROM consumer_password_reset_tokens \
             WHERE token_hash = $2 AND tenant_id = $1",
        )
        .bind(tenant_id.0)
        .bind(token_hash)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    async fn complete_password_reset(
        &self,
        tenant_id: TenantId,
        token_hash: &[u8],
        password_hash: &str,
    ) -> Result<bool, ConsumerRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        // Mesma ordem de locks do pedido (conta, depois token), para não haver deadlock.
        let account_id: Option<uuid::Uuid> = sqlx::query_scalar(
            "SELECT a.id FROM consumer_accounts a \
             JOIN consumer_password_reset_tokens t \
               ON t.tenant_id = a.tenant_id AND t.account_id = a.id \
             WHERE t.token_hash = $2 AND t.tenant_id = $1 FOR UPDATE OF a",
        )
        .bind(tenant_id.0)
        .bind(token_hash)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(storage)?;
        let Some(account_id) = account_id else {
            return Ok(false);
        };
        let valid: Option<uuid::Uuid> = sqlx::query_scalar(
            "SELECT id FROM consumer_password_reset_tokens \
             WHERE token_hash = $2 AND tenant_id = $1 AND used_at IS NULL \
               AND expires_at > now() FOR UPDATE",
        )
        .bind(tenant_id.0)
        .bind(token_hash)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(storage)?;
        if valid.is_none() {
            return Ok(false);
        }
        sqlx::query(
            "UPDATE consumer_accounts SET password_hash = $3, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(account_id)
        .bind(password_hash)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;
        consume_pending_tokens(&mut transaction, tenant_id, account_id).await?;
        sqlx::query(
            "UPDATE consumer_sessions SET revoked_at = now() \
             WHERE tenant_id = $1 AND account_id = $2 AND revoked_at IS NULL",
        )
        .bind(tenant_id.0)
        .bind(account_id)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;
        transaction.commit().await.map_err(storage)?;
        Ok(true)
    }
}

/// Apaga um lote de sessões da loja, revogadas ou não, vencidas há mais de um dia; a falha só
/// é registrada (ADR-036).
async fn purge_expired_sessions(pool: &PgPool, tenant_id: TenantId) {
    let purged = sqlx::query(
        "WITH expired AS MATERIALIZED ( \
             SELECT id FROM consumer_sessions \
             WHERE tenant_id = $1 AND expires_at < now() - interval '1 day' \
             ORDER BY expires_at LIMIT 20 FOR UPDATE SKIP LOCKED \
         ) \
         DELETE FROM consumer_sessions AS sessions USING expired \
         WHERE sessions.tenant_id = $1 AND sessions.id = expired.id",
    )
    .bind(tenant_id.0)
    .execute(pool)
    .await;
    if purged.is_err() {
        tracing::warn!("expired consumer session cleanup failed");
    }
}

/// O mesmo para os tokens de recuperação, usados ou não.
async fn purge_expired_reset_tokens(pool: &PgPool, tenant_id: TenantId) {
    let purged = sqlx::query(
        "WITH expired AS MATERIALIZED ( \
             SELECT id FROM consumer_password_reset_tokens \
             WHERE tenant_id = $1 AND expires_at < now() - interval '1 day' \
             ORDER BY expires_at LIMIT 20 FOR UPDATE SKIP LOCKED \
         ) \
         DELETE FROM consumer_password_reset_tokens AS tokens USING expired \
         WHERE tokens.tenant_id = $1 AND tokens.id = expired.id",
    )
    .bind(tenant_id.0)
    .execute(pool)
    .await;
    if purged.is_err() {
        tracing::warn!("expired consumer reset token cleanup failed");
    }
}

async fn consume_pending_tokens(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    account_id: uuid::Uuid,
) -> Result<(), ConsumerRepositoryError> {
    sqlx::query(
        "UPDATE consumer_password_reset_tokens SET used_at = now() \
         WHERE tenant_id = $1 AND account_id = $2 AND used_at IS NULL",
    )
    .bind(tenant_id.0)
    .bind(account_id)
    .execute(connection)
    .await
    .map_err(storage)?;
    Ok(())
}

/// Insere a sessão somente enquanto a conta tiver o hash verificado. O `FOR SHARE` espera uma
/// troca de senha em andamento, para que nenhuma sessão sobreviva à redefinição.
async fn insert_session(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    account_id: ConsumerAccountId,
    verified_password_hash: &str,
    session: &NewSession,
) -> Result<bool, ConsumerRepositoryError> {
    let inserted = sqlx::query(
        "INSERT INTO consumer_sessions (id, tenant_id, account_id, token_hash, expires_at) \
         SELECT $1, tenant_id, id, $4, to_timestamp($5) FROM consumer_accounts \
         WHERE tenant_id = $2 AND id = $3 AND password_hash = $6 FOR SHARE",
    )
    .bind(session.id.0)
    .bind(tenant_id.0)
    .bind(account_id.0)
    .bind(&session.token_hash)
    .bind(session.expires_at_unix)
    .bind(verified_password_hash)
    .execute(connection)
    .await
    .map_err(storage)?;
    Ok(inserted.rows_affected() == 1)
}

fn storage<E>(_: E) -> ConsumerRepositoryError {
    ConsumerRepositoryError::Storage
}

fn map_account_error(error: sqlx::Error) -> ConsumerRepositoryError {
    let duplicate_email = error
        .as_database_error()
        .and_then(|database_error| database_error.constraint())
        == Some(EMAIL_UNIQUE_INDEX);
    if duplicate_email {
        ConsumerRepositoryError::EmailAlreadyRegistered
    } else {
        ConsumerRepositoryError::Storage
    }
}

#[async_trait]
impl StoreResolver for StorefrontResolver {
    async fn resolve_store(&self, slug: &str) -> Result<Option<TenantId>, ConsumerRepositoryError> {
        self.resolve(PublicStoreAddress::Slug(slug.to_owned()))
            .await
            .map_err(storage)
    }
}

/// Entrega o perfil pelos casos de uso do Customers, dono dos dados.
#[derive(Clone)]
pub struct CustomersProfileAdapter {
    customers: CustomersService,
}

impl CustomersProfileAdapter {
    pub fn new(customers: CustomersService) -> Self {
        Self { customers }
    }
}

#[async_trait]
impl CustomerProfilePort for CustomersProfileAdapter {
    async fn profile(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
    ) -> Result<ConsumerProfile, ConsumerProfileError> {
        self.customers
            .consumer_profile(tenant_id, customer_id)
            .await
    }

    async fn update_profile(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        name: &str,
        phone: Option<&str>,
        height_cm: Option<Option<i64>>,
    ) -> Result<ConsumerProfile, ConsumerProfileError> {
        self.customers
            .update_consumer_profile(tenant_id, customer_id, name, phone, height_cm)
            .await
    }

    async fn add_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        input: DeliveryAddress,
    ) -> Result<CustomerAddress, ConsumerProfileError> {
        self.customers
            .add_consumer_address(tenant_id, customer_id, input)
            .await
    }

    async fn update_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        address_id: CustomerAddressId,
        input: DeliveryAddress,
    ) -> Result<CustomerAddress, ConsumerProfileError> {
        self.customers
            .update_consumer_address(tenant_id, customer_id, address_id, input)
            .await
    }

    async fn set_default_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        address_id: CustomerAddressId,
    ) -> Result<CustomerAddress, ConsumerProfileError> {
        self.customers
            .set_default_consumer_address(tenant_id, customer_id, address_id)
            .await
    }

    async fn remove_address(
        &self,
        tenant_id: TenantId,
        customer_id: CustomerId,
        address_id: CustomerAddressId,
    ) -> Result<(), ConsumerProfileError> {
        self.customers
            .remove_consumer_address(tenant_id, customer_id, address_id)
            .await
    }
}

/// Apaga a conta do cliente anonimizado, na transação do Customers; sessões e tokens caem por
/// cascata (ADR-031).
pub(crate) async fn delete_account_for_customer_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    customer_id: CustomerId,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM consumer_accounts WHERE tenant_id = $1 AND customer_id = $2")
        .bind(tenant_id.0)
        .bind(customer_id.0)
        .execute(connection)
        .await?;
    Ok(())
}

/// Perfil e endereços da própria conta para o checkout (ADR-034).
#[derive(Clone)]
pub struct ConsumerCheckoutAddressBook {
    accounts: Arc<dyn ConsumerAccountRepository>,
    profiles: Arc<dyn CustomerProfilePort>,
}

impl ConsumerCheckoutAddressBook {
    pub fn new(
        accounts: Arc<dyn ConsumerAccountRepository>,
        profiles: Arc<dyn CustomerProfilePort>,
    ) -> Self {
        Self { accounts, profiles }
    }

    async fn profile(
        &self,
        consumer: &ConsumerIdentity,
    ) -> Result<ConsumerProfile, AddressBookError> {
        self.profiles
            .profile(consumer.tenant_id, CustomerId(consumer.customer_id))
            .await
            .map_err(|error| match error {
                ConsumerProfileError::NotFound => AddressBookError::NotFound,
                _ => AddressBookError::Storage,
            })
    }
}

#[async_trait]
impl CheckoutAddressBook for ConsumerCheckoutAddressBook {
    async fn contact_defaults(
        &self,
        consumer: &ConsumerIdentity,
    ) -> Result<ContactDefaults, AddressBookError> {
        let profile = self.profile(consumer).await?;
        let email = self
            .accounts
            .account_email(consumer.tenant_id, ConsumerAccountId(consumer.account_id))
            .await
            .map_err(|_| AddressBookError::Storage)?
            .ok_or(AddressBookError::NotFound)?;
        Ok(ContactDefaults {
            name: profile.name,
            email,
            phone: profile.phone,
        })
    }

    async fn saved_address(
        &self,
        consumer: &ConsumerIdentity,
        address_id: Uuid,
    ) -> Result<ShippingAddressInput, AddressBookError> {
        let address = self
            .profile(consumer)
            .await?
            .addresses
            .into_iter()
            .find(|address| address.id.0 == address_id)
            .ok_or(AddressBookError::NotFound)?;
        // Um endereço antigo do CRM sem todos os campos é recusado pela validação do pedido.
        Ok(ShippingAddressInput {
            recipient_name: address.recipient_name.unwrap_or_default(),
            postal_code: address.postal_code,
            street: address.street,
            number: address.number.unwrap_or_default(),
            complement: address.complement,
            district: address.district.unwrap_or_default(),
            city: address.city,
            state: address.region,
            country: address.country_code,
        })
    }
}
