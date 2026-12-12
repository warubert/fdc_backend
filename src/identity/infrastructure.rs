use super::recovery::PasswordRecoveryRepository;
use super::{
    Membership, SessionId, Tenant, TenantId, User, UserId,
    application::{
        IdentityRepository, IdentitySnapshot, RepositoryError, TenantMembership, UserRecord,
    },
};
use async_trait::async_trait;
use sqlx::{PgPool, Row};
use uuid::Uuid;

const BOOTSTRAP_LOCK_ID: i64 = 8_812_023_041;

impl From<sqlx::Error> for RepositoryError {
    fn from(_: sqlx::Error) -> Self {
        Self::Storage
    }
}

#[derive(Clone)]
pub struct PgIdentityRepository {
    pool: PgPool,
}

impl PgIdentityRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl IdentityRepository for PgIdentityRepository {
    async fn user_by_email(&self, email: &str) -> Result<Option<UserRecord>, RepositoryError> {
        let row = sqlx::query("SELECT id, email, password_hash FROM users WHERE lower(email) = $1")
            .bind(email)
            .fetch_optional(&self.pool)
            .await
            .map_err(RepositoryError::from)?;

        Ok(row.map(|row| UserRecord {
            user: User {
                id: UserId(row.get("id")),
                email: row.get("email"),
            },
            password_hash: row.get("password_hash"),
        }))
    }

    async fn create_session(
        &self,
        session_id: SessionId,
        user_id: UserId,
        expires_at_unix: i64,
    ) -> Result<(), RepositoryError> {
        sqlx::query(
            "INSERT INTO auth_sessions (id, user_id, expires_at) VALUES ($1, $2, to_timestamp($3))",
        )
        .bind(session_id.0)
        .bind(user_id.0)
        .bind(expires_at_unix as f64)
        .execute(&self.pool)
        .await
        .map_err(RepositoryError::from)?;
        Ok(())
    }

    async fn session_is_active(
        &self,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<bool, RepositoryError> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM auth_sessions WHERE id = $1 AND user_id = $2 AND expires_at > now() AND revoked_at IS NULL)",
        )
        .bind(session_id.0)
        .bind(user_id.0)
        .fetch_one(&self.pool)
        .await
        .map_err(RepositoryError::from)
    }

    async fn revoke_session(
        &self,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<(), RepositoryError> {
        sqlx::query(
            "UPDATE auth_sessions SET revoked_at = now() WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL",
        )
        .bind(session_id.0)
        .bind(user_id.0)
        .execute(&self.pool)
        .await
        .map_err(RepositoryError::from)?;
        Ok(())
    }

    async fn identity_snapshot(
        &self,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<Option<IdentitySnapshot>, RepositoryError> {
        let rows = sqlx::query(
            "SELECT u.id, u.email, s.active_tenant_id, m.tenant_id, m.is_owner, t.name, t.slug \
             FROM auth_sessions s \
             JOIN users u ON u.id = s.user_id \
             LEFT JOIN memberships m ON m.user_id = u.id \
             LEFT JOIN tenants t ON t.id = m.tenant_id \
             WHERE s.id = $1 AND s.user_id = $2 AND s.expires_at > now() AND s.revoked_at IS NULL \
             ORDER BY t.name, t.id",
        )
        .bind(session_id.0)
        .bind(user_id.0)
        .fetch_all(&self.pool)
        .await
        .map_err(RepositoryError::from)?;

        let Some(first) = rows.first() else {
            return Ok(None);
        };
        let user_id = UserId(first.get("id"));
        let email = first.get("email");
        let active_tenant_id = first
            .get::<Option<Uuid>, _>("active_tenant_id")
            .map(TenantId);
        let mut memberships = Vec::new();
        for row in rows {
            let Some(tenant_uuid) = row.get::<Option<Uuid>, _>("tenant_id") else {
                continue;
            };
            let name: Option<String> = row.get("name");
            let slug: Option<String> = row.get("slug");
            let (Some(name), Some(slug)) = (name, slug) else {
                continue;
            };
            memberships.push(TenantMembership {
                tenant: Tenant {
                    id: TenantId(tenant_uuid),
                    name,
                    slug,
                },
                membership: Membership {
                    user_id,
                    tenant_id: TenantId(tenant_uuid),
                    is_owner: row.get("is_owner"),
                },
            });
        }

        Ok(Some(IdentitySnapshot {
            user: User { id: user_id, email },
            active_tenant_id,
            memberships,
        }))
    }

    async fn select_tenant(
        &self,
        session_id: SessionId,
        user_id: UserId,
        tenant_id: TenantId,
    ) -> Result<bool, RepositoryError> {
        let result = sqlx::query(
            "UPDATE auth_sessions s SET active_tenant_id = $3 \
             WHERE s.id = $1 AND s.user_id = $2 AND s.expires_at > now() AND s.revoked_at IS NULL \
             AND EXISTS (SELECT 1 FROM memberships m WHERE m.user_id = $2 AND m.tenant_id = $3)",
        )
        .bind(session_id.0)
        .bind(user_id.0)
        .bind(tenant_id.0)
        .execute(&self.pool)
        .await
        .map_err(RepositoryError::from)?;
        Ok(result.rows_affected() == 1)
    }

    async fn bootstrap_owner(
        &self,
        user: &User,
        password_hash: &str,
        tenant: &Tenant,
    ) -> Result<(), RepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(RepositoryError::from)?;
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(BOOTSTRAP_LOCK_ID)
            .execute(&mut *transaction)
            .await
            .map_err(RepositoryError::from)?;
        let initialized: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM users) OR EXISTS (SELECT 1 FROM tenants)",
        )
        .fetch_one(&mut *transaction)
        .await
        .map_err(RepositoryError::from)?;
        if initialized {
            return Err(RepositoryError::AlreadyInitialized);
        }

        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
            .bind(user.id.0)
            .bind(&user.email)
            .bind(password_hash)
            .execute(&mut *transaction)
            .await
            .map_err(RepositoryError::from)?;
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, $2, $3)")
            .bind(tenant.id.0)
            .bind(&tenant.name)
            .bind(&tenant.slug)
            .execute(&mut *transaction)
            .await
            .map_err(RepositoryError::from)?;
        sqlx::query("INSERT INTO memberships (user_id, tenant_id, is_owner) VALUES ($1, $2, TRUE)")
            .bind(user.id.0)
            .bind(tenant.id.0)
            .execute(&mut *transaction)
            .await
            .map_err(RepositoryError::from)?;
        transaction.commit().await.map_err(RepositoryError::from)
    }
}

#[async_trait]
impl PasswordRecoveryRepository for PgIdentityRepository {
    async fn create_reset_token(
        &self,
        email: &str,
        token_hash: &[u8],
        expires_at_unix: i64,
    ) -> Result<bool, RepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(RepositoryError::from)?;
        sqlx::query(
            "UPDATE password_reset_tokens SET used_at = now() \
             WHERE user_id = (SELECT id FROM users WHERE lower(email) = $1) \
             AND used_at IS NULL",
        )
        .bind(email)
        .execute(&mut *transaction)
        .await
        .map_err(RepositoryError::from)?;
        let inserted = sqlx::query(
            "INSERT INTO password_reset_tokens (user_id, token_hash, expires_at) \
             SELECT id, $2, to_timestamp($3) FROM users WHERE lower(email) = $1",
        )
        .bind(email)
        .bind(token_hash)
        .bind(expires_at_unix as f64)
        .execute(&mut *transaction)
        .await
        .map_err(RepositoryError::from)?;
        transaction.commit().await.map_err(RepositoryError::from)?;
        Ok(inserted.rows_affected() == 1)
    }

    async fn remove_reset_token(&self, token_hash: &[u8]) -> Result<(), RepositoryError> {
        sqlx::query("DELETE FROM password_reset_tokens WHERE token_hash = $1")
            .bind(token_hash)
            .execute(&self.pool)
            .await
            .map_err(RepositoryError::from)?;
        Ok(())
    }

    async fn complete_password_reset(
        &self,
        token_hash: &[u8],
        password_hash: &str,
    ) -> Result<bool, RepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(RepositoryError::from)?;
        let user_id = sqlx::query_scalar::<_, Uuid>(
            "SELECT user_id FROM password_reset_tokens \
             WHERE token_hash = $1 AND used_at IS NULL AND expires_at > now() \
             FOR UPDATE",
        )
        .bind(token_hash)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(RepositoryError::from)?;
        let Some(user_id) = user_id else {
            return Ok(false);
        };

        sqlx::query("UPDATE password_reset_tokens SET used_at = now() WHERE token_hash = $1")
            .bind(token_hash)
            .execute(&mut *transaction)
            .await
            .map_err(RepositoryError::from)?;
        sqlx::query("UPDATE users SET password_hash = $2, updated_at = now() WHERE id = $1")
            .bind(user_id)
            .bind(password_hash)
            .execute(&mut *transaction)
            .await
            .map_err(RepositoryError::from)?;
        sqlx::query(
            "UPDATE auth_sessions SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(user_id)
        .execute(&mut *transaction)
        .await
        .map_err(RepositoryError::from)?;
        transaction.commit().await.map_err(RepositoryError::from)?;
        Ok(true)
    }
}
