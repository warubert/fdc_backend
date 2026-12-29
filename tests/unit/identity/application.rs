use super::{
    AuditEventFilter, AuditEventSummary, AuthenticatedSession, Claims, IdentityError,
    IdentityRepository, IdentityService, IdentitySnapshot, JWT_AUDIENCE, JWT_ISSUER, Permission,
    RepositoryError, SessionId, TenantId, TenantMembership, User, UserId, UserRecord,
    hash_password, unix_timestamp,
};
use crate::identity::{Membership, Role, Tenant, can_select_tenant};
use async_trait::async_trait;
use jsonwebtoken::{Algorithm, Header, encode};
use std::{collections::HashSet, sync::Mutex};
use uuid::Uuid;

const JWT_SECRET: &[u8] = b"test-jwt-signing-secret-that-is-long-enough";

#[derive(Default)]
struct FakeRepository {
    user: Mutex<Option<UserRecord>>,
    sessions: Mutex<HashSet<(SessionId, UserId)>>,
    identity: Mutex<Option<IdentitySnapshot>>,
}

#[async_trait]
impl IdentityRepository for FakeRepository {
    async fn user_by_email(&self, email: &str) -> Result<Option<UserRecord>, RepositoryError> {
        let user = self
            .user
            .lock()
            .map_err(|_| RepositoryError::AlreadyInitialized)?;
        Ok(user
            .as_ref()
            .filter(|record| record.user.email == email)
            .cloned())
    }

    async fn create_session(
        &self,
        session_id: SessionId,
        user_id: UserId,
        _expires_at_unix: i64,
    ) -> Result<(), RepositoryError> {
        self.sessions
            .lock()
            .map_err(|_| RepositoryError::AlreadyInitialized)?
            .insert((session_id, user_id));
        Ok(())
    }

    async fn session_is_active(
        &self,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<bool, RepositoryError> {
        Ok(self
            .sessions
            .lock()
            .map_err(|_| RepositoryError::AlreadyInitialized)?
            .contains(&(session_id, user_id)))
    }

    async fn revoke_session(
        &self,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<(), RepositoryError> {
        self.sessions
            .lock()
            .map_err(|_| RepositoryError::AlreadyInitialized)?
            .remove(&(session_id, user_id));
        Ok(())
    }

    async fn identity_snapshot(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
    ) -> Result<Option<IdentitySnapshot>, RepositoryError> {
        Ok(self
            .identity
            .lock()
            .map_err(|_| RepositoryError::AlreadyInitialized)?
            .clone())
    }

    async fn select_tenant(
        &self,
        session_id: SessionId,
        user_id: UserId,
        tenant_id: TenantId,
    ) -> Result<bool, RepositoryError> {
        let active = self
            .sessions
            .lock()
            .map_err(|_| RepositoryError::AlreadyInitialized)?
            .contains(&(session_id, user_id));
        let mut identity = self
            .identity
            .lock()
            .map_err(|_| RepositoryError::AlreadyInitialized)?;
        let Some(identity) = identity.as_mut() else {
            return Ok(false);
        };
        let memberships: Vec<_> = identity
            .memberships
            .iter()
            .map(|membership| membership.membership)
            .collect();
        if active && can_select_tenant(user_id, tenant_id, &memberships) {
            identity.active_tenant_id = Some(tenant_id);
            Ok(true)
        } else {
            Ok(false)
        }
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

fn identity_service(repository: FakeRepository) -> IdentityService {
    IdentityService::new(std::sync::Arc::new(repository), JWT_SECRET)
        .unwrap_or_else(|error| panic!("test JWT secret must be valid: {error}"))
}

#[tokio::test]
async fn login_issues_a_revocable_bearer_session() {
    let user = User {
        id: UserId(Uuid::new_v4()),
        email: "admin@example.com".to_owned(),
    };
    let repository = FakeRepository {
        user: Mutex::new(Some(UserRecord {
            user,
            password_hash: hash_password("correct-horse-battery-staple")
                .unwrap_or_else(|error| panic!("password hash must succeed: {error}")),
        })),
        ..FakeRepository::default()
    };
    let service = identity_service(repository);

    let login = service
        .login(" ADMIN@example.com ", "correct-horse-battery-staple")
        .await
        .unwrap_or_else(|error| panic!("valid credentials must log in: {error}"));
    let session = service
        .authenticate(&login.access_token)
        .await
        .unwrap_or_else(|error| panic!("issued token must authenticate: {error}"));
    service
        .logout(&session)
        .await
        .unwrap_or_else(|error| panic!("logout must revoke the session: {error}"));

    assert!(matches!(
        service.authenticate(&login.access_token).await,
        Err(IdentityError::Unauthenticated)
    ));
}

#[tokio::test]
async fn invalid_credentials_share_the_same_authentication_error() {
    let user = User {
        id: UserId(Uuid::new_v4()),
        email: "admin@example.com".to_owned(),
    };
    let repository = FakeRepository {
        user: Mutex::new(Some(UserRecord {
            user,
            password_hash: hash_password("correct-horse-battery-staple")
                .unwrap_or_else(|error| panic!("password hash must succeed: {error}")),
        })),
        ..FakeRepository::default()
    };
    let service = identity_service(repository);

    assert!(matches!(
        service.login("admin@example.com", "wrong-password").await,
        Err(IdentityError::Unauthenticated)
    ));
    assert!(matches!(
        service.login("missing@example.com", "wrong-password").await,
        Err(IdentityError::Unauthenticated)
    ));
}

#[tokio::test]
async fn tenant_selection_requires_membership() {
    let user_id = UserId(Uuid::new_v4());
    let tenant_id = TenantId(Uuid::new_v4());
    let other_tenant_id = TenantId(Uuid::new_v4());
    let session_id = SessionId(Uuid::new_v4());
    let memberships = vec![TenantMembership {
        tenant: Tenant {
            id: tenant_id,
            name: "Shop".to_owned(),
            slug: "shop".to_owned(),
        },
        membership: Membership {
            user_id,
            tenant_id,
            is_owner: true,
            role: Role::Owner,
        },
    }];
    let repository = FakeRepository {
        sessions: Mutex::new(HashSet::from([(session_id, user_id)])),
        identity: Mutex::new(Some(IdentitySnapshot {
            user: User {
                id: user_id,
                email: "admin@example.com".to_owned(),
            },
            memberships,
            active_tenant_id: None,
        })),
        ..FakeRepository::default()
    };
    let service = identity_service(repository);
    let session = AuthenticatedSession {
        user_id,
        session_id,
    };

    service
        .select_tenant(&session, tenant_id)
        .await
        .unwrap_or_else(|error| panic!("member tenant must be selectable: {error}"));
    assert!(matches!(
        service.select_tenant(&session, other_tenant_id).await,
        Err(IdentityError::Forbidden)
    ));
}

#[tokio::test]
async fn permission_requires_active_tenant_and_granted_role() {
    let user_id = UserId(Uuid::new_v4());
    let tenant_id = TenantId(Uuid::new_v4());
    let session_id = SessionId(Uuid::new_v4());
    let repository = FakeRepository {
        sessions: Mutex::new(HashSet::from([(session_id, user_id)])),
        identity: Mutex::new(Some(IdentitySnapshot {
            user: User {
                id: user_id,
                email: "admin@example.com".to_owned(),
            },
            memberships: vec![TenantMembership {
                tenant: Tenant {
                    id: tenant_id,
                    name: "Shop".to_owned(),
                    slug: "shop".to_owned(),
                },
                membership: Membership {
                    user_id,
                    tenant_id,
                    is_owner: false,
                    role: Role::Administrator,
                },
            }],
            active_tenant_id: Some(tenant_id),
        })),
        ..FakeRepository::default()
    };
    let service = identity_service(repository);
    let session = AuthenticatedSession {
        user_id,
        session_id,
    };

    assert!(matches!(
        service
            .require_permission(&session, Permission::CatalogWrite)
            .await,
        Ok(actual_tenant_id) if actual_tenant_id == tenant_id
    ));
    assert!(matches!(
        service
            .require_permission(&session, Permission::TeamManage)
            .await,
        Err(IdentityError::Forbidden)
    ));
}

#[tokio::test]
async fn permission_is_denied_without_an_active_tenant() {
    let user_id = UserId(Uuid::new_v4());
    let tenant_id = TenantId(Uuid::new_v4());
    let session_id = SessionId(Uuid::new_v4());
    let repository = FakeRepository {
        sessions: Mutex::new(HashSet::from([(session_id, user_id)])),
        identity: Mutex::new(Some(IdentitySnapshot {
            user: User {
                id: user_id,
                email: "admin@example.com".to_owned(),
            },
            memberships: vec![TenantMembership {
                tenant: Tenant {
                    id: tenant_id,
                    name: "Shop".to_owned(),
                    slug: "shop".to_owned(),
                },
                membership: Membership {
                    user_id,
                    tenant_id,
                    is_owner: true,
                    role: Role::Owner,
                },
            }],
            active_tenant_id: None,
        })),
        ..FakeRepository::default()
    };
    let service = identity_service(repository);
    let session = AuthenticatedSession {
        user_id,
        session_id,
    };

    assert!(matches!(
        service
            .require_permission(&session, Permission::TeamManage)
            .await,
        Err(IdentityError::Forbidden)
    ));
}

#[tokio::test]
async fn expired_jwt_is_rejected_even_for_an_active_session() {
    let user_id = UserId(Uuid::new_v4());
    let session_id = SessionId(Uuid::new_v4());
    let repository = FakeRepository {
        sessions: Mutex::new(HashSet::from([(session_id, user_id)])),
        ..FakeRepository::default()
    };
    let service = identity_service(repository);
    let now = unix_timestamp().unwrap_or_else(|error| panic!("system time must be valid: {error}"));
    let expired_token = encode(
        &Header::new(Algorithm::HS256),
        &Claims {
            sub: user_id.0.to_string(),
            jti: session_id.0.to_string(),
            iss: JWT_ISSUER.to_owned(),
            aud: JWT_AUDIENCE.to_owned(),
            iat: (now - 60) as u64,
            exp: (now - 1) as u64,
        },
        &jsonwebtoken::EncodingKey::from_secret(JWT_SECRET)
            .unwrap_or_else(|error| panic!("test JWT secret must be valid: {error}")),
    )
    .unwrap_or_else(|error| panic!("test JWT must encode: {error}"));

    assert!(matches!(
        service.authenticate(&expired_token).await,
        Err(IdentityError::Unauthenticated)
    ));
}

/// Todo valor que o banco aceita gravar na auditoria pode ser filtrado: a lista vale a da
/// migration mais recente que define a constraint.
#[test]
fn audit_filters_accept_exactly_what_the_database_records() {
    fn allowed(constraint: &str) -> Vec<String> {
        let marker = format!("ADD CONSTRAINT {constraint} CHECK");
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let mut paths: Vec<_> = std::fs::read_dir(directory)
            .unwrap_or_else(|error| panic!("migrations must be readable: {error}"))
            .map(|entry| {
                entry
                    .unwrap_or_else(|error| panic!("migration entry: {error}"))
                    .path()
            })
            .collect();
        paths.sort();
        let sql = paths
            .iter()
            .rev()
            .map(|path| {
                std::fs::read_to_string(path)
                    .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
            })
            .find(|sql| sql.contains(&marker))
            .unwrap_or_else(|| panic!("no migration defines {constraint}"));
        let list = sql
            .split_once(&marker)
            .and_then(|(_, rest)| rest.split_once("IN ("))
            .and_then(|(_, rest)| rest.split_once(')'))
            .map(|(list, _)| list)
            .unwrap_or_else(|| panic!("{constraint} must be a list of values"));
        let mut values: Vec<String> = list
            .split('\'')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect();
        values.sort();
        values
    }
    fn sorted(values: &[&str]) -> Vec<String> {
        let mut values: Vec<String> = values.iter().map(|value| (*value).to_owned()).collect();
        values.sort();
        values
    }
    assert_eq!(
        sorted(super::AUDIT_ACTIONS),
        allowed("audit_events_action_check")
    );
    assert_eq!(
        sorted(super::AUDIT_ENTITY_TYPES),
        allowed("audit_events_entity_type_check")
    );
}
