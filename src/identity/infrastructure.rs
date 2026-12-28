use super::recovery::PasswordRecoveryRepository;
use super::session_refresh::{RefreshRotation, SessionRefreshRepository};
use super::{
    Membership, Role, SessionId, Tenant, TenantId, User, UserId,
    application::{
        AuditEventFilter, AuditEventSummary, IdentityRepository, IdentitySnapshot, RepositoryError,
        TenantMembership, UserRecord,
    },
    team::{NewTeamInvitation, TeamMember, TeamRepository, TeamRepositoryError},
};
use async_trait::async_trait;
use sqlx::{PgConnection, PgPool, Row};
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

fn map_team_database_error(error: sqlx::Error) -> TeamRepositoryError {
    if error
        .as_database_error()
        .and_then(|database_error| database_error.code())
        .as_deref()
        == Some("23505")
    {
        TeamRepositoryError::Conflict
    } else {
        TeamRepositoryError::Storage
    }
}

pub(crate) async fn record_audit_event_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor_user_id: UserId,
    action: &str,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(tenant_id.0)
    .bind(actor_user_id.0)
    .bind(action)
    .bind(entity_type)
    .bind(entity_id)
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// Slug público da loja: o próprio slug do tenant (ADR-028).
pub(crate) async fn tenant_slug_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT slug FROM tenants WHERE id = $1")
        .bind(tenant_id.0)
        .fetch_optional(&mut *connection)
        .await
}

pub(crate) async fn tenant_id_by_slug_on_connection(
    connection: &mut PgConnection,
    slug: &str,
) -> Result<Option<TenantId>, sqlx::Error> {
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM tenants WHERE slug = $1")
        .bind(slug)
        .fetch_optional(&mut *connection)
        .await
        .map(|tenant_id| tenant_id.map(TenantId))
}

pub(crate) async fn tenant_member_ids_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
) -> Result<Vec<UserId>, sqlx::Error> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT user_id FROM memberships WHERE tenant_id = $1 AND removed_at IS NULL ORDER BY user_id",
    )
    .bind(tenant_id.0)
    .fetch_all(&mut *connection)
    .await
    .map(|user_ids| user_ids.into_iter().map(UserId).collect())
}

async fn insert_audit_event(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: TenantId,
    actor_user_id: UserId,
    action: &str,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), TeamRepositoryError> {
    record_audit_event_on_connection(
        transaction,
        tenant_id,
        actor_user_id,
        action,
        entity_type,
        entity_id,
    )
    .await
    .map_err(map_team_database_error)?;
    Ok(())
}

#[async_trait]
impl SessionRefreshRepository for PgIdentityRepository {
    async fn create_session_with_refresh_token(
        &self,
        session_id: SessionId,
        user_id: UserId,
        session_expires_at_unix: i64,
        token_hash: &[u8],
    ) -> Result<(), RepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(RepositoryError::from)?;
        sqlx::query(
            "INSERT INTO auth_sessions (id, user_id, expires_at) VALUES ($1, $2, to_timestamp($3))",
        )
        .bind(session_id.0)
        .bind(user_id.0)
        .bind(session_expires_at_unix as f64)
        .execute(&mut *transaction)
        .await
        .map_err(RepositoryError::from)?;
        sqlx::query("INSERT INTO auth_refresh_tokens (session_id, token_hash) VALUES ($1, $2)")
            .bind(session_id.0)
            .bind(token_hash)
            .execute(&mut *transaction)
            .await
            .map_err(RepositoryError::from)?;
        transaction.commit().await.map_err(RepositoryError::from)?;
        Ok(())
    }

    async fn rotate_refresh_token(
        &self,
        presented_hash: &[u8],
        replacement_hash: &[u8],
    ) -> Result<RefreshRotation, RepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(RepositoryError::from)?;
        // Trava o token e a sessão: renovações concorrentes do mesmo token são serializadas
        // e a segunda enxerga o token já usado (reuso).
        let row = sqlx::query(
            "SELECT t.id, t.used_at IS NOT NULL AS used, s.id AS session_id, s.user_id, \
             floor(extract(epoch FROM s.expires_at))::bigint AS session_expires_at, \
             (s.revoked_at IS NULL AND s.expires_at > now()) AS active \
             FROM auth_refresh_tokens t JOIN auth_sessions s ON s.id = t.session_id \
             WHERE t.token_hash = $1 \
             FOR UPDATE OF t, s",
        )
        .bind(presented_hash)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(RepositoryError::from)?;
        let Some(row) = row else {
            return Ok(RefreshRotation::Rejected);
        };
        let session_id: Uuid = row.get("session_id");
        if row.get::<bool, _>("used") {
            sqlx::query(
                "UPDATE auth_sessions SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL",
            )
            .bind(session_id)
            .execute(&mut *transaction)
            .await
            .map_err(RepositoryError::from)?;
            transaction.commit().await.map_err(RepositoryError::from)?;
            return Ok(RefreshRotation::Reused);
        }
        if !row.get::<bool, _>("active") {
            return Ok(RefreshRotation::Rejected);
        }
        let token_id: Uuid = row.get("id");
        sqlx::query("UPDATE auth_refresh_tokens SET used_at = now() WHERE id = $1")
            .bind(token_id)
            .execute(&mut *transaction)
            .await
            .map_err(RepositoryError::from)?;
        sqlx::query("INSERT INTO auth_refresh_tokens (session_id, token_hash) VALUES ($1, $2)")
            .bind(session_id)
            .bind(replacement_hash)
            .execute(&mut *transaction)
            .await
            .map_err(RepositoryError::from)?;
        transaction.commit().await.map_err(RepositoryError::from)?;
        Ok(RefreshRotation::Rotated {
            session_id: SessionId(session_id),
            user_id: UserId(row.get("user_id")),
            session_expires_at_unix: row.get("session_expires_at"),
        })
    }

    async fn revoke_session_by_refresh_token(
        &self,
        token_hash: &[u8],
    ) -> Result<bool, RepositoryError> {
        let result = sqlx::query(
            "UPDATE auth_sessions s SET revoked_at = now() \
             FROM auth_refresh_tokens t \
             WHERE t.token_hash = $1 AND t.session_id = s.id AND s.revoked_at IS NULL",
        )
        .bind(token_hash)
        .execute(&self.pool)
        .await
        .map_err(RepositoryError::from)?;
        Ok(result.rows_affected() > 0)
    }
}

#[async_trait]
impl IdentityRepository for PgIdentityRepository {
    async fn list_audit_events(
        &self,
        tenant_id: TenantId,
        filter: AuditEventFilter,
    ) -> Result<Vec<AuditEventSummary>, RepositoryError> {
        let rows = sqlx::query(
            "SELECT id, actor_user_id, action, entity_type, entity_id, \
             to_char(occurred_at AT TIME ZONE 'UTC', \
                 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS occurred_at \
             FROM audit_events \
             WHERE tenant_id = $1 \
               AND ($2::text IS NULL OR action = $2) \
               AND ($3::text IS NULL OR entity_type = $3) \
             ORDER BY audit_events.occurred_at DESC, audit_events.id \
             LIMIT $4 OFFSET $5",
        )
        .bind(tenant_id.0)
        .bind(filter.action)
        .bind(filter.entity_type)
        .bind(i64::from(filter.limit))
        .bind(i64::from(filter.offset))
        .fetch_all(&self.pool)
        .await
        .map_err(RepositoryError::from)?;
        Ok(rows
            .into_iter()
            .map(|row| AuditEventSummary {
                id: row.get("id"),
                actor_user_id: UserId(row.get("actor_user_id")),
                action: row.get("action"),
                entity_type: row.get("entity_type"),
                entity_id: row.get("entity_id"),
                occurred_at: row.get("occurred_at"),
            })
            .collect())
    }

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
            "SELECT u.id, u.email, s.active_tenant_id, m.tenant_id, m.is_owner, m.role_key, t.name, t.slug \
             FROM auth_sessions s \
             JOIN users u ON u.id = s.user_id \
             LEFT JOIN memberships m ON m.user_id = u.id AND m.removed_at IS NULL \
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
            let role_key: String = row.get("role_key");
            let role = Role::from_key(&role_key).ok_or(RepositoryError::Storage)?;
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
                    role,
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
             AND EXISTS (SELECT 1 FROM memberships m WHERE m.user_id = $2 AND m.tenant_id = $3 \
             AND m.removed_at IS NULL)",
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
        sqlx::query(
            "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) VALUES ($1, $2, TRUE, 'owner')",
        )
            .bind(user.id.0)
            .bind(tenant.id.0)
            .execute(&mut *transaction)
            .await
            .map_err(RepositoryError::from)?;
        transaction.commit().await.map_err(RepositoryError::from)
    }
}

#[async_trait]
impl TeamRepository for PgIdentityRepository {
    async fn list_members(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<TeamMember>, TeamRepositoryError> {
        let rows = sqlx::query(
            "SELECT u.id, u.email, m.is_owner, m.role_key \
             FROM memberships m JOIN users u ON u.id = m.user_id \
             WHERE m.tenant_id = $1 AND m.removed_at IS NULL \
             ORDER BY m.is_owner DESC, lower(u.email)",
        )
        .bind(tenant_id.0)
        .fetch_all(&self.pool)
        .await
        .map_err(map_team_database_error)?;

        rows.into_iter()
            .map(|row| {
                let role_key: String = row.get("role_key");
                let role = Role::from_key(&role_key).ok_or(TeamRepositoryError::Storage)?;
                Ok(TeamMember {
                    user_id: UserId(row.get("id")),
                    email: row.get("email"),
                    role,
                    is_owner: row.get("is_owner"),
                })
            })
            .collect()
    }

    async fn create_invitation(
        &self,
        actor: &super::application::AuthenticatedSession,
        invitation: NewTeamInvitation,
    ) -> Result<(), TeamRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_team_database_error)?;
        let actor_is_owner: bool = sqlx::query_scalar(
            "SELECT EXISTS ( \
                SELECT 1 FROM auth_sessions s \
                JOIN memberships m ON m.user_id = s.user_id AND m.tenant_id = s.active_tenant_id \
                WHERE s.id = $1 AND s.user_id = $2 AND s.active_tenant_id = $3 \
                AND s.expires_at > now() AND s.revoked_at IS NULL \
                AND m.is_owner AND m.role_key = 'owner' AND m.removed_at IS NULL \
             )",
        )
        .bind(actor.session_id.0)
        .bind(actor.user_id.0)
        .bind(invitation.tenant_id.0)
        .fetch_one(&mut *transaction)
        .await
        .map_err(map_team_database_error)?;
        if !actor_is_owner || invitation.role == Role::Owner {
            return Err(TeamRepositoryError::Forbidden);
        }

        sqlx::query(
            "UPDATE team_invitations SET revoked_at = now() \
             WHERE tenant_id = $1 AND lower(email) = $2 \
             AND accepted_at IS NULL AND revoked_at IS NULL AND expires_at <= now()",
        )
        .bind(invitation.tenant_id.0)
        .bind(&invitation.email)
        .execute(&mut *transaction)
        .await
        .map_err(map_team_database_error)?;
        let already_member: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM memberships m JOIN users u ON u.id = m.user_id \
             WHERE m.tenant_id = $1 AND lower(u.email) = $2 AND m.removed_at IS NULL)",
        )
        .bind(invitation.tenant_id.0)
        .bind(&invitation.email)
        .fetch_one(&mut *transaction)
        .await
        .map_err(map_team_database_error)?;
        if already_member {
            return Err(TeamRepositoryError::Conflict);
        }

        sqlx::query(
            "INSERT INTO team_invitations \
             (id, tenant_id, email, role_key, token_hash, created_by_user_id, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, to_timestamp($7))",
        )
        .bind(invitation.id)
        .bind(invitation.tenant_id.0)
        .bind(&invitation.email)
        .bind(invitation.role.key())
        .bind(&invitation.token_hash)
        .bind(actor.user_id.0)
        .bind(invitation.expires_at_unix as f64)
        .execute(&mut *transaction)
        .await
        .map_err(map_team_database_error)?;
        insert_audit_event(
            &mut transaction,
            invitation.tenant_id,
            actor.user_id,
            "team.invitation.created",
            "invitation",
            invitation.id,
        )
        .await?;
        transaction.commit().await.map_err(map_team_database_error)
    }

    async fn mark_invitation_delivery_failed(
        &self,
        actor: &super::application::AuthenticatedSession,
        tenant_id: TenantId,
        invitation_id: Uuid,
    ) -> Result<(), TeamRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_team_database_error)?;
        let revoked: Option<Uuid> = sqlx::query_scalar(
            "UPDATE team_invitations i SET revoked_at = now() \
             WHERE i.id = $1 AND i.tenant_id = $2 AND i.created_by_user_id = $3 \
             AND i.accepted_at IS NULL AND i.revoked_at IS NULL \
             AND EXISTS ( \
                SELECT 1 FROM auth_sessions s JOIN memberships m \
                    ON m.user_id = s.user_id AND m.tenant_id = s.active_tenant_id \
                WHERE s.id = $4 AND s.user_id = $3 AND s.active_tenant_id = $2 \
                AND s.expires_at > now() AND s.revoked_at IS NULL \
                AND m.is_owner AND m.role_key = 'owner' AND m.removed_at IS NULL \
             ) RETURNING i.id",
        )
        .bind(invitation_id)
        .bind(tenant_id.0)
        .bind(actor.user_id.0)
        .bind(actor.session_id.0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_team_database_error)?;
        if revoked.is_none() {
            return Err(TeamRepositoryError::Forbidden);
        }
        insert_audit_event(
            &mut transaction,
            tenant_id,
            actor.user_id,
            "team.invitation.delivery_failed",
            "invitation",
            invitation_id,
        )
        .await?;
        transaction.commit().await.map_err(map_team_database_error)
    }

    async fn accept_invitation(
        &self,
        token_hash: &[u8],
        actor: Option<&super::application::AuthenticatedSession>,
        password_hash: Option<&str>,
    ) -> Result<(), TeamRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_team_database_error)?;
        let invitation = sqlx::query(
            "SELECT id, tenant_id, email, role_key FROM team_invitations \
             WHERE token_hash = $1 AND expires_at > now() \
             AND accepted_at IS NULL AND revoked_at IS NULL FOR UPDATE",
        )
        .bind(token_hash)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_team_database_error)?
        .ok_or(TeamRepositoryError::InvalidInvitation)?;
        let invitation_id: Uuid = invitation.get("id");
        let tenant_id = TenantId(invitation.get("tenant_id"));
        let email: String = invitation.get("email");
        let role_key: String = invitation.get("role_key");
        let role = Role::from_key(&role_key).ok_or(TeamRepositoryError::Storage)?;
        let existing_user_id: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM users WHERE lower(email) = $1 FOR UPDATE")
                .bind(&email)
                .fetch_optional(&mut *transaction)
                .await
                .map_err(map_team_database_error)?;

        let accepted_user_id = if let Some(user_id) = existing_user_id {
            let Some(actor) = actor else {
                return Err(TeamRepositoryError::InvalidInvitation);
            };
            let actor_matches_email: bool = sqlx::query_scalar(
                "SELECT EXISTS ( \
                    SELECT 1 FROM auth_sessions s JOIN users u ON u.id = s.user_id \
                    WHERE s.id = $1 AND s.user_id = $2 AND s.expires_at > now() \
                    AND s.revoked_at IS NULL AND lower(u.email) = $3 \
                 )",
            )
            .bind(actor.session_id.0)
            .bind(actor.user_id.0)
            .bind(&email)
            .fetch_one(&mut *transaction)
            .await
            .map_err(map_team_database_error)?;
            if !actor_matches_email || actor.user_id.0 != user_id || password_hash.is_some() {
                return Err(TeamRepositoryError::InvalidInvitation);
            }
            user_id
        } else {
            if actor.is_some() {
                return Err(TeamRepositoryError::InvalidInvitation);
            }
            let password_hash = password_hash.ok_or(TeamRepositoryError::InvalidInvitation)?;
            let user_id = Uuid::new_v4();
            sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
                .bind(user_id)
                .bind(&email)
                .bind(password_hash)
                .execute(&mut *transaction)
                .await
                .map_err(map_team_database_error)?;
            user_id
        };

        let inserted = sqlx::query(
            "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
             VALUES ($1, $2, FALSE, $3) \
             ON CONFLICT (user_id, tenant_id) DO UPDATE \
             SET role_key = EXCLUDED.role_key, removed_at = NULL \
             WHERE memberships.removed_at IS NOT NULL",
        )
        .bind(accepted_user_id)
        .bind(tenant_id.0)
        .bind(role.key())
        .execute(&mut *transaction)
        .await
        .map_err(map_team_database_error)?;
        if inserted.rows_affected() != 1 {
            return Err(TeamRepositoryError::Conflict);
        }
        sqlx::query("UPDATE team_invitations SET accepted_at = now() WHERE id = $1")
            .bind(invitation_id)
            .execute(&mut *transaction)
            .await
            .map_err(map_team_database_error)?;
        insert_audit_event(
            &mut transaction,
            tenant_id,
            UserId(accepted_user_id),
            "team.invitation.accepted",
            "invitation",
            invitation_id,
        )
        .await?;
        transaction.commit().await.map_err(map_team_database_error)
    }

    async fn remove_member(
        &self,
        actor: &super::application::AuthenticatedSession,
        tenant_id: TenantId,
        target_user_id: UserId,
    ) -> Result<(), TeamRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_team_database_error)?;
        Self::remove_member_in_transaction(&mut transaction, actor, tenant_id, target_user_id)
            .await?;
        transaction.commit().await.map_err(map_team_database_error)
    }

    async fn change_member_role(
        &self,
        actor: &super::application::AuthenticatedSession,
        tenant_id: TenantId,
        target_user_id: UserId,
        role: Role,
    ) -> Result<(), TeamRepositoryError> {
        if role == Role::Owner {
            return Err(TeamRepositoryError::Forbidden);
        }
        let mut transaction = self.pool.begin().await.map_err(map_team_database_error)?;
        let actor_is_owner: bool = sqlx::query_scalar(
            "SELECT EXISTS ( \
                SELECT 1 FROM auth_sessions s \
                JOIN memberships m ON m.user_id = s.user_id AND m.tenant_id = s.active_tenant_id \
                WHERE s.id = $1 AND s.user_id = $2 AND s.active_tenant_id = $3 \
                AND s.expires_at > now() AND s.revoked_at IS NULL \
                AND m.is_owner AND m.role_key = 'owner' AND m.removed_at IS NULL \
             )",
        )
        .bind(actor.session_id.0)
        .bind(actor.user_id.0)
        .bind(tenant_id.0)
        .fetch_one(&mut *transaction)
        .await
        .map_err(map_team_database_error)?;
        if !actor_is_owner {
            return Err(TeamRepositoryError::Forbidden);
        }

        let target_is_owner: Option<bool> = sqlx::query_scalar(
            "SELECT is_owner FROM memberships \
             WHERE user_id = $1 AND tenant_id = $2 AND removed_at IS NULL FOR UPDATE",
        )
        .bind(target_user_id.0)
        .bind(tenant_id.0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_team_database_error)?;
        let Some(target_is_owner) = target_is_owner else {
            return Err(TeamRepositoryError::Forbidden);
        };
        if target_is_owner {
            return Err(TeamRepositoryError::Forbidden);
        }

        let updated = sqlx::query(
            "UPDATE memberships SET role_key = $3 \
             WHERE user_id = $1 AND tenant_id = $2 AND role_key <> $3 AND removed_at IS NULL",
        )
        .bind(target_user_id.0)
        .bind(tenant_id.0)
        .bind(role.key())
        .execute(&mut *transaction)
        .await
        .map_err(map_team_database_error)?;
        if updated.rows_affected() == 1 {
            insert_audit_event(
                &mut transaction,
                tenant_id,
                actor.user_id,
                "team.member.role_changed",
                "membership",
                target_user_id.0,
            )
            .await?;
        }
        transaction.commit().await.map_err(map_team_database_error)
    }
}

impl PgIdentityRepository {
    async fn remove_member_in_transaction(
        transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        actor: &super::application::AuthenticatedSession,
        tenant_id: TenantId,
        target_user_id: UserId,
    ) -> Result<(), TeamRepositoryError> {
        let actor_is_owner: bool = sqlx::query_scalar(
            "SELECT EXISTS ( \
                SELECT 1 FROM auth_sessions s \
                JOIN memberships m ON m.user_id = s.user_id AND m.tenant_id = s.active_tenant_id \
                WHERE s.id = $1 AND s.user_id = $2 AND s.active_tenant_id = $3 \
                AND s.expires_at > now() AND s.revoked_at IS NULL \
                AND m.is_owner AND m.role_key = 'owner' AND m.removed_at IS NULL \
             )",
        )
        .bind(actor.session_id.0)
        .bind(actor.user_id.0)
        .bind(tenant_id.0)
        .fetch_one(&mut **transaction)
        .await
        .map_err(map_team_database_error)?;
        if !actor_is_owner {
            return Err(TeamRepositoryError::Forbidden);
        }
        let removed = sqlx::query(
            "UPDATE memberships SET removed_at = now() \
             WHERE user_id = $1 AND tenant_id = $2 AND NOT is_owner AND removed_at IS NULL",
        )
        .bind(target_user_id.0)
        .bind(tenant_id.0)
        .execute(&mut **transaction)
        .await
        .map_err(map_team_database_error)?;
        if removed.rows_affected() != 1 {
            return Err(TeamRepositoryError::Forbidden);
        }
        sqlx::query(
            "UPDATE auth_sessions SET active_tenant_id = NULL \
             WHERE user_id = $1 AND active_tenant_id = $2",
        )
        .bind(target_user_id.0)
        .bind(tenant_id.0)
        .execute(&mut **transaction)
        .await
        .map_err(map_team_database_error)?;
        insert_audit_event(
            transaction,
            tenant_id,
            actor.user_id,
            "team.member.removed",
            "membership",
            target_user_id.0,
        )
        .await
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
