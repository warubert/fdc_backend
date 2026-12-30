//! PostgreSQL da integração com a transportadora (ADR-039). O token da loja só é gravado
//! cifrado, com a loja como dado autenticado.

use super::{postal_code, storage};
use crate::{
    identity::{TenantId, UserId, infrastructure::record_audit_event_on_connection},
    shipping::{
        application::ShippingStorageError,
        carrier::CarrierSettings,
        carrier_service::{
            ActiveConnection, AuthorizationRequest, CarrierConnection, CarrierRepository,
            CarrierToken,
        },
    },
};
use async_trait::async_trait;
use rand::{TryRng, rngs::SysRng};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use sqlx::{PgConnection, PgPool, Row};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
#[error("carrier token could not be encrypted")]
pub struct SealError;

pub struct SealedToken {
    pub nonce: [u8; NONCE_LEN],
    /// Com a tag de autenticação no fim.
    pub ciphertext: Vec<u8>,
}

/// AES-256-GCM com a chave da plataforma.
#[derive(Clone)]
pub struct TokenCipher(LessSafeKey);

impl TokenCipher {
    /// `None` se a chave não tem 32 bytes em hexadecimal.
    pub fn from_hex(key: &str) -> Option<Self> {
        let key = hex::decode(key).ok()?;
        UnboundKey::new(&AES_256_GCM, &key)
            .ok()
            .map(|key| Self(LessSafeKey::new(key)))
    }

    pub fn seal(
        &self,
        tenant_id: TenantId,
        token: &CarrierToken,
    ) -> Result<SealedToken, SealError> {
        let mut nonce = [0_u8; NONCE_LEN];
        SysRng.try_fill_bytes(&mut nonce).map_err(|_| SealError)?;
        let mut ciphertext = token.expose().as_bytes().to_vec();
        self.0
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(tenant_id.0.as_bytes()),
                &mut ciphertext,
            )
            .map_err(|_| SealError)?;
        Ok(SealedToken { nonce, ciphertext })
    }

    /// `None` com outra chave, outra loja ou conteúdo alterado.
    pub fn open(&self, tenant_id: TenantId, sealed: &SealedToken) -> Option<CarrierToken> {
        let mut buffer = sealed.ciphertext.clone();
        let token = self
            .0
            .open_in_place(
                Nonce::assume_unique_for_key(sealed.nonce),
                Aad::from(tenant_id.0.as_bytes()),
                &mut buffer,
            )
            .ok()?;
        String::from_utf8(token.to_vec())
            .ok()
            .map(CarrierToken::new)
    }
}

#[derive(Clone)]
pub struct PgCarrierRepository {
    pool: PgPool,
    /// `None` sem a integração configurada: nenhuma conexão é gravada nem usada.
    cipher: Option<TokenCipher>,
}

impl PgCarrierRepository {
    pub fn new(pool: PgPool, cipher: Option<TokenCipher>) -> Self {
        Self { pool, cipher }
    }
}

const SETTINGS: &str = "SELECT carrier_enabled, carrier_origin_postal_code, \
     carrier_free_shipping_min_subtotal FROM shipping_settings WHERE tenant_id = $1";
const SETTINGS_FOR_UPDATE: &str = "SELECT carrier_enabled, carrier_origin_postal_code, \
     carrier_free_shipping_min_subtotal FROM shipping_settings WHERE tenant_id = $1 FOR UPDATE";

async fn load(
    connection: &mut PgConnection,
    query: &'static str,
    tenant_id: TenantId,
) -> Result<CarrierSettings, ShippingStorageError> {
    let Some(row) = sqlx::query(query)
        .bind(tenant_id.0)
        .fetch_optional(connection)
        .await
        .map_err(storage)?
    else {
        return Ok(CarrierSettings::default());
    };
    let has_origin = row
        .try_get::<Option<String>, _>("carrier_origin_postal_code")
        .map_err(storage)?
        .is_some();
    Ok(CarrierSettings {
        enabled: row.try_get("carrier_enabled").map_err(storage)?,
        origin_postal_code: has_origin
            .then(|| postal_code(&row, "carrier_origin_postal_code"))
            .transpose()?,
        free_shipping_min_subtotal: row
            .try_get("carrier_free_shipping_min_subtotal")
            .map_err(storage)?,
    })
}

#[async_trait]
impl CarrierRepository for PgCarrierRepository {
    async fn settings(&self, tenant_id: TenantId) -> Result<CarrierSettings, ShippingStorageError> {
        let mut connection = self.pool.acquire().await.map_err(storage)?;
        load(&mut connection, SETTINGS, tenant_id).await
    }

    async fn replace_settings(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        now_unix: i64,
        settings: &CarrierSettings,
    ) -> Result<(), ShippingStorageError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        // Loja sem regras: a linha nasce na versão 0 da leitura e sobe para 1 abaixo. Sem
        // mudança, o rollback a descarta.
        let created = sqlx::query(
            "INSERT INTO shipping_settings \
             (tenant_id, version, preparation_days, updated_at, updated_by_user_id) \
             VALUES ($1, 1, 0, TIMESTAMPTZ 'epoch' + $2::bigint * INTERVAL '1 second', $3) \
             ON CONFLICT (tenant_id) DO NOTHING",
        )
        .bind(tenant_id.0)
        .bind(now_unix)
        .bind(actor.0)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?
        .rows_affected()
            == 1;
        if load(&mut transaction, SETTINGS_FOR_UPDATE, tenant_id).await? == *settings {
            return transaction.rollback().await.map_err(storage);
        }
        sqlx::query(
            "UPDATE shipping_settings SET version = version + $2, carrier_enabled = $3, \
              carrier_origin_postal_code = $4, carrier_free_shipping_min_subtotal = $5, \
              updated_at = TIMESTAMPTZ 'epoch' + $6::bigint * INTERVAL '1 second', \
              updated_by_user_id = $7 WHERE tenant_id = $1",
        )
        .bind(tenant_id.0)
        .bind(i64::from(!created))
        .bind(settings.enabled)
        .bind(
            settings
                .origin_postal_code
                .as_ref()
                .map(|origin| origin.as_str()),
        )
        .bind(settings.free_shipping_min_subtotal)
        .bind(now_unix)
        .bind(actor.0)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;
        audit(
            &mut transaction,
            tenant_id,
            actor,
            "shipping.carrier_settings.updated",
        )
        .await?;
        transaction.commit().await.map_err(storage)
    }

    async fn connection(
        &self,
        tenant_id: TenantId,
    ) -> Result<Option<CarrierConnection>, ShippingStorageError> {
        sqlx::query(
            "SELECT extract(epoch FROM connected_at)::bigint AS connected_at, \
              rejected_at IS NOT NULL AS rejected \
             FROM shipping_carrier_connections WHERE tenant_id = $1",
        )
        .bind(tenant_id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?
        .map(|row| {
            Ok(CarrierConnection {
                connected_at: row.try_get("connected_at").map_err(storage)?,
                rejected: row.try_get("rejected").map_err(storage)?,
            })
        })
        .transpose()
    }

    async fn active_connection(
        &self,
        tenant_id: TenantId,
    ) -> Result<Option<ActiveConnection>, ShippingStorageError> {
        let Some(cipher) = &self.cipher else {
            return Ok(None);
        };
        let Some(row) = sqlx::query(
            "SELECT id, token_nonce, token_ciphertext FROM shipping_carrier_connections \
             WHERE tenant_id = $1 AND rejected_at IS NULL",
        )
        .bind(tenant_id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?
        else {
            return Ok(None);
        };
        let nonce: Vec<u8> = row.try_get("token_nonce").map_err(storage)?;
        let sealed = SealedToken {
            nonce: nonce.try_into().map_err(|_| ShippingStorageError)?,
            ciphertext: row.try_get("token_ciphertext").map_err(storage)?,
        };
        let token = cipher.open(tenant_id, &sealed);
        if token.is_none() {
            // Chave trocada: a loja precisa reconectar (ADR-039).
            tracing::error!(tenant_id = %tenant_id.0, "carrier token cannot be decrypted");
        }
        let id = row.try_get("id").map_err(storage)?;
        Ok(token.map(|token| ActiveConnection { id, token }))
    }

    async fn save_authorization(
        &self,
        request: &AuthorizationRequest,
    ) -> Result<(), ShippingStorageError> {
        sqlx::query(
            "INSERT INTO shipping_carrier_authorizations \
             (tenant_id, user_id, state_hash, expires_at) \
             VALUES ($1, $2, $3, TIMESTAMPTZ 'epoch' + $4::bigint * INTERVAL '1 second') \
             ON CONFLICT (tenant_id, user_id) DO UPDATE \
             SET state_hash = EXCLUDED.state_hash, expires_at = EXCLUDED.expires_at",
        )
        .bind(request.tenant_id.0)
        .bind(request.user_id.0)
        .bind(&request.state_hash)
        .bind(request.expires_at)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    async fn consume_authorization(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        state_hash: &[u8],
        now_unix: i64,
    ) -> Result<bool, ShippingStorageError> {
        // Uma só instrução: de duas chamadas concorrentes, uma apaga a linha.
        let consumed = sqlx::query(
            "DELETE FROM shipping_carrier_authorizations \
             WHERE tenant_id = $1 AND user_id = $2 AND state_hash = $3 \
             AND expires_at > TIMESTAMPTZ 'epoch' + $4::bigint * INTERVAL '1 second'",
        )
        .bind(tenant_id.0)
        .bind(user_id.0)
        .bind(state_hash)
        .bind(now_unix)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(consumed.rows_affected() == 1)
    }

    async fn connect(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        now_unix: i64,
        token: &CarrierToken,
    ) -> Result<(), ShippingStorageError> {
        let cipher = self.cipher.as_ref().ok_or(ShippingStorageError)?;
        let sealed = cipher.seal(tenant_id, token).map_err(|error| {
            tracing::error!(error = %error, "carrier connection could not be stored");
            ShippingStorageError
        })?;
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        sqlx::query(
            "INSERT INTO shipping_carrier_connections (tenant_id, id, token_nonce, \
              token_ciphertext, connected_at, connected_by_user_id) \
             VALUES ($1, $2, $3, $4, \
              TIMESTAMPTZ 'epoch' + $5::bigint * INTERVAL '1 second', $6) \
             ON CONFLICT (tenant_id) DO UPDATE SET id = EXCLUDED.id, \
              token_nonce = EXCLUDED.token_nonce, token_ciphertext = EXCLUDED.token_ciphertext, \
              connected_at = EXCLUDED.connected_at, \
              connected_by_user_id = EXCLUDED.connected_by_user_id, rejected_at = NULL",
        )
        .bind(tenant_id.0)
        .bind(Uuid::new_v4())
        .bind(sealed.nonce.as_slice())
        .bind(&sealed.ciphertext)
        .bind(now_unix)
        .bind(actor.0)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;
        audit(
            &mut transaction,
            tenant_id,
            actor,
            "shipping.carrier.connected",
        )
        .await?;
        transaction.commit().await.map_err(storage)
    }

    async fn disconnect(
        &self,
        tenant_id: TenantId,
        actor: UserId,
    ) -> Result<(), ShippingStorageError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        let removed = sqlx::query("DELETE FROM shipping_carrier_connections WHERE tenant_id = $1")
            .bind(tenant_id.0)
            .execute(&mut *transaction)
            .await
            .map_err(storage)?
            .rows_affected();
        if removed == 1 {
            audit(
                &mut transaction,
                tenant_id,
                actor,
                "shipping.carrier.disconnected",
            )
            .await?;
        }
        transaction.commit().await.map_err(storage)
    }

    async fn mark_rejected(
        &self,
        tenant_id: TenantId,
        connection_id: Uuid,
        now_unix: i64,
    ) -> Result<(), ShippingStorageError> {
        sqlx::query(
            "UPDATE shipping_carrier_connections \
             SET rejected_at = TIMESTAMPTZ 'epoch' + $3::bigint * INTERVAL '1 second' \
             WHERE tenant_id = $1 AND id = $2 AND rejected_at IS NULL",
        )
        .bind(tenant_id.0)
        .bind(connection_id)
        .bind(now_unix)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }
}

async fn audit(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor: UserId,
    action: &str,
) -> Result<(), ShippingStorageError> {
    record_audit_event_on_connection(
        connection,
        tenant_id,
        actor,
        action,
        "shipping_settings",
        tenant_id.0,
    )
    .await
    .map_err(storage)
}

#[cfg(test)]
#[path = "../../../tests/unit/shipping/infrastructure/carrier.rs"]
mod tests;
