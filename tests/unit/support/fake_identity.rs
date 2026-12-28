use crate::identity::{
    Membership, Role, SessionId, Tenant, TenantId, User, UserId,
    application::{
        AuditEventFilter, AuditEventSummary, AuthenticatedSession, IdentityRepository,
        IdentityService, IdentitySnapshot, RepositoryError, TenantMembership, UserRecord,
    },
};
use async_trait::async_trait;
use std::sync::Arc;
use uuid::Uuid;

const JWT_SECRET: &[u8] = b"test-jwt-signing-secret-that-is-long-enough";

struct FakeIdentity {
    tenant_id: TenantId,
    role: Role,
}

#[async_trait]
impl IdentityRepository for FakeIdentity {
    async fn user_by_email(&self, _email: &str) -> Result<Option<UserRecord>, RepositoryError> {
        Ok(None)
    }

    async fn create_session(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
        _expires_at_unix: i64,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn session_is_active(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
    ) -> Result<bool, RepositoryError> {
        Ok(true)
    }

    async fn revoke_session(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn identity_snapshot(
        &self,
        _session_id: SessionId,
        user_id: UserId,
    ) -> Result<Option<IdentitySnapshot>, RepositoryError> {
        Ok(Some(IdentitySnapshot {
            user: User {
                id: user_id,
                email: "actor@example.test".to_owned(),
            },
            memberships: vec![TenantMembership {
                tenant: Tenant {
                    id: self.tenant_id,
                    name: "Loja".to_owned(),
                    slug: "loja".to_owned(),
                },
                membership: Membership {
                    user_id,
                    tenant_id: self.tenant_id,
                    is_owner: self.role == Role::Owner,
                    role: self.role,
                },
            }],
            active_tenant_id: Some(self.tenant_id),
        }))
    }

    async fn select_tenant(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
        _tenant_id: TenantId,
    ) -> Result<bool, RepositoryError> {
        Ok(true)
    }

    async fn bootstrap_owner(
        &self,
        _user: &User,
        _password_hash: &str,
        _tenant: &Tenant,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn list_audit_events(
        &self,
        _tenant_id: TenantId,
        _filter: AuditEventFilter,
    ) -> Result<Vec<AuditEventSummary>, RepositoryError> {
        Ok(Vec::new())
    }
}

/// Serviço de identidade cujo ator tem `role` no tenant informado.
pub(crate) fn identity(tenant_id: TenantId, role: Role) -> (IdentityService, AuthenticatedSession) {
    let service = IdentityService::new(Arc::new(FakeIdentity { tenant_id, role }), JWT_SECRET)
        .unwrap_or_else(|error| panic!("identity service must build: {error}"));
    let actor = AuthenticatedSession {
        user_id: UserId(Uuid::new_v4()),
        session_id: SessionId(Uuid::new_v4()),
    };
    (service, actor)
}
