use super::{Membership, Permission, SessionId, Tenant, TenantId, User, UserId, can_select_tenant};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use async_trait::async_trait;
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use std::{
    sync::{Arc, OnceLock},
    time::SystemTime,
};
use thiserror::Error;
use uuid::Uuid;

/// Validade do JWT de acesso; a sessão é renovada pelo refresh token (ADR-014).
pub const ACCESS_TOKEN_LIFETIME_SECONDS: i64 = 15 * 60;
/// Validade absoluta da sessão, contada a partir do login; a renovação não a estende.
pub const SESSION_LIFETIME_SECONDS: i64 = 30 * 24 * 60 * 60;
const JWT_ISSUER: &str = "fdc-backend";
const JWT_AUDIENCE: &str = "fdc-admin-api";

#[derive(Clone, Debug)]
pub struct UserRecord {
    pub user: User,
    pub password_hash: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TenantMembership {
    pub tenant: Tenant,
    pub membership: Membership,
}

#[derive(Clone, Debug)]
pub struct IdentitySnapshot {
    pub user: User,
    pub memberships: Vec<TenantMembership>,
    pub active_tenant_id: Option<TenantId>,
}

#[derive(Debug, Error)]
pub enum RepositoryError {
    #[error("identity repository operation failed")]
    Storage,
    #[error("an administrative user or tenant already exists")]
    AlreadyInitialized,
}

#[async_trait]
pub trait IdentityRepository: Send + Sync {
    async fn user_by_email(&self, email: &str) -> Result<Option<UserRecord>, RepositoryError>;
    async fn create_session(
        &self,
        session_id: SessionId,
        user_id: UserId,
        expires_at_unix: i64,
    ) -> Result<(), RepositoryError>;
    async fn session_is_active(
        &self,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<bool, RepositoryError>;
    async fn revoke_session(
        &self,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<(), RepositoryError>;
    async fn identity_snapshot(
        &self,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<Option<IdentitySnapshot>, RepositoryError>;
    async fn select_tenant(
        &self,
        session_id: SessionId,
        user_id: UserId,
        tenant_id: TenantId,
    ) -> Result<bool, RepositoryError>;
    async fn bootstrap_owner(
        &self,
        user: &User,
        password_hash: &str,
        tenant: &Tenant,
    ) -> Result<(), RepositoryError>;
    async fn list_audit_events(
        &self,
        tenant_id: TenantId,
        filter: AuditEventFilter,
    ) -> Result<Vec<AuditEventSummary>, RepositoryError>;
}

#[derive(Clone, Debug)]
pub struct AuthenticatedSession {
    pub user_id: UserId,
    pub session_id: SessionId,
}

#[derive(Clone, Debug)]
pub struct LoginResponse {
    pub access_token: String,
    pub expires_at_unix: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuditEventSummary {
    pub id: Uuid,
    pub actor_user_id: UserId,
    pub action: String,
    pub entity_type: String,
    pub entity_id: Uuid,
    pub occurred_at: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AuditEventFilter {
    pub action: Option<String>,
    pub entity_type: Option<String>,
    pub limit: u32,
    pub offset: u32,
}

#[derive(Debug, Error)]
pub enum IdentityError {
    #[error("invalid input")]
    Validation,
    #[error("authentication required")]
    Unauthenticated,
    #[error("tenant membership required")]
    Forbidden,
    #[error("resource already initialized")]
    Conflict,
    #[error("service unavailable")]
    Unavailable,
    #[error("identity operation failed")]
    Internal,
}

#[derive(Clone)]
pub struct IdentityService {
    repository: Arc<dyn IdentityRepository>,
    encoding_key: Arc<EncodingKey>,
    decoding_key: Arc<DecodingKey>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    sub: String,
    jti: String,
    iss: String,
    aud: String,
    iat: u64,
    exp: u64,
}

impl IdentityService {
    pub fn new(
        repository: Arc<dyn IdentityRepository>,
        jwt_secret: &[u8],
    ) -> Result<Self, IdentityError> {
        let encoding_key =
            EncodingKey::from_secret(jwt_secret).map_err(|_| IdentityError::Internal)?;
        let decoding_key =
            DecodingKey::from_secret(jwt_secret).map_err(|_| IdentityError::Internal)?;
        Ok(Self {
            repository,
            encoding_key: Arc::new(encoding_key),
            decoding_key: Arc::new(decoding_key),
        })
    }

    pub async fn login(&self, email: &str, password: &str) -> Result<LoginResponse, IdentityError> {
        let user_id = self.verify_credentials(email, password).await?;
        let now = unix_timestamp()?;
        let session_expires_at_unix = now
            .checked_add(SESSION_LIFETIME_SECONDS)
            .ok_or(IdentityError::Internal)?;
        let session_id = SessionId(Uuid::new_v4());
        let (access_token, expires_at_unix) =
            self.issue_access_token(session_id, user_id, session_expires_at_unix)?;

        self.repository
            .create_session(session_id, user_id, session_expires_at_unix)
            .await
            .map_err(|_| IdentityError::Internal)?;

        Ok(LoginResponse {
            access_token,
            expires_at_unix,
        })
    }

    /// Confere e-mail e senha com tempo constante para usuários inexistentes, sem criar sessão.
    pub(crate) async fn verify_credentials(
        &self,
        email: &str,
        password: &str,
    ) -> Result<UserId, IdentityError> {
        let email = normalize_email(email)?;
        if password.is_empty() || password.len() > 1024 {
            return Err(IdentityError::Unauthenticated);
        }

        let user_record = self
            .repository
            .user_by_email(&email)
            .await
            .map_err(|_| IdentityError::Internal)?;
        let Some(user_record) = user_record else {
            let _ = verify_password(password, dummy_password_hash()?);
            return Err(IdentityError::Unauthenticated);
        };

        if !verify_password(password, &user_record.password_hash) {
            return Err(IdentityError::Unauthenticated);
        }
        Ok(user_record.user.id)
    }

    /// Emite um JWT de acesso curto para uma sessão existente, sem ultrapassar a validade
    /// absoluta da sessão. Devolve o token e sua expiração (Unix, em segundos).
    pub(crate) fn issue_access_token(
        &self,
        session_id: SessionId,
        user_id: UserId,
        session_expires_at_unix: i64,
    ) -> Result<(String, i64), IdentityError> {
        let now = unix_timestamp()?;
        let expires_at_unix = now
            .checked_add(ACCESS_TOKEN_LIFETIME_SECONDS)
            .ok_or(IdentityError::Internal)?
            .min(session_expires_at_unix);
        if expires_at_unix <= now {
            return Err(IdentityError::Unauthenticated);
        }
        let claims = Claims {
            sub: user_id.0.to_string(),
            jti: session_id.0.to_string(),
            iss: JWT_ISSUER.to_owned(),
            aud: JWT_AUDIENCE.to_owned(),
            iat: u64::try_from(now).map_err(|_| IdentityError::Internal)?,
            exp: u64::try_from(expires_at_unix).map_err(|_| IdentityError::Internal)?,
        };
        let access_token = encode(&Header::new(Algorithm::HS256), &claims, &self.encoding_key)
            .map_err(|_| IdentityError::Internal)?;
        Ok((access_token, expires_at_unix))
    }

    pub async fn authenticate(&self, token: &str) -> Result<AuthenticatedSession, IdentityError> {
        let mut validation = Validation::new(Algorithm::HS256);
        validation.leeway = 0;
        validation.set_issuer(&[JWT_ISSUER]);
        validation.set_audience(&[JWT_AUDIENCE]);
        let token_data = decode::<Claims>(token, &self.decoding_key, &validation)
            .map_err(|_| IdentityError::Unauthenticated)?;
        let user_id = Uuid::parse_str(&token_data.claims.sub)
            .map(UserId)
            .map_err(|_| IdentityError::Unauthenticated)?;
        let session_id = Uuid::parse_str(&token_data.claims.jti)
            .map(SessionId)
            .map_err(|_| IdentityError::Unauthenticated)?;

        let active = self
            .repository
            .session_is_active(session_id, user_id)
            .await
            .map_err(|_| IdentityError::Internal)?;
        if !active {
            return Err(IdentityError::Unauthenticated);
        }

        Ok(AuthenticatedSession {
            user_id,
            session_id,
        })
    }

    pub async fn logout(&self, session: &AuthenticatedSession) -> Result<(), IdentityError> {
        self.repository
            .revoke_session(session.session_id, session.user_id)
            .await
            .map_err(|_| IdentityError::Internal)
    }

    pub async fn current_identity(
        &self,
        session: &AuthenticatedSession,
    ) -> Result<IdentitySnapshot, IdentityError> {
        self.repository
            .identity_snapshot(session.session_id, session.user_id)
            .await
            .map_err(|_| IdentityError::Internal)?
            .ok_or(IdentityError::Unauthenticated)
    }

    pub async fn require_permission(
        &self,
        session: &AuthenticatedSession,
        permission: Permission,
    ) -> Result<TenantId, IdentityError> {
        let identity = self.current_identity(session).await?;
        let tenant_id = identity.active_tenant_id.ok_or(IdentityError::Forbidden)?;
        let membership = identity
            .memberships
            .iter()
            .find(|membership| membership.tenant.id == tenant_id)
            .ok_or(IdentityError::Forbidden)?;
        if !membership.membership.role.allows(permission) {
            return Err(IdentityError::Forbidden);
        }
        Ok(tenant_id)
    }

    pub async fn list_audit_events(
        &self,
        session: &AuthenticatedSession,
        filter: AuditEventFilter,
    ) -> Result<Vec<AuditEventSummary>, IdentityError> {
        let tenant_id = self
            .require_permission(session, Permission::AuditRead)
            .await?;
        if !crate::application::is_valid_page(filter.limit, filter.offset)
            || filter
                .action
                .as_deref()
                .is_some_and(|action| !AUDIT_ACTIONS.contains(&action))
            || filter
                .entity_type
                .as_deref()
                .is_some_and(|entity_type| !AUDIT_ENTITY_TYPES.contains(&entity_type))
        {
            return Err(IdentityError::Validation);
        }
        self.repository
            .list_audit_events(tenant_id, filter)
            .await
            .map_err(|_| IdentityError::Internal)
    }

    pub async fn select_tenant(
        &self,
        session: &AuthenticatedSession,
        tenant_id: TenantId,
    ) -> Result<(), IdentityError> {
        let snapshot = self.current_identity(session).await?;
        let memberships: Vec<_> = snapshot
            .memberships
            .iter()
            .map(|membership| membership.membership)
            .collect();
        if !can_select_tenant(session.user_id, tenant_id, &memberships) {
            return Err(IdentityError::Forbidden);
        }

        let updated = self
            .repository
            .select_tenant(session.session_id, session.user_id, tenant_id)
            .await
            .map_err(|_| IdentityError::Internal)?;
        if !updated {
            return Err(IdentityError::Unauthenticated);
        }
        Ok(())
    }

    pub async fn bootstrap_owner(
        &self,
        email: &str,
        password: &str,
        tenant_name: &str,
        tenant_slug: &str,
    ) -> Result<(), IdentityError> {
        let email = normalize_email(email)?;
        let tenant_name = tenant_name.trim();
        let tenant_slug = tenant_slug.trim().to_ascii_lowercase();
        validate_password(password)?;
        if tenant_name.is_empty()
            || tenant_name.len() > 120
            || tenant_slug.is_empty()
            || tenant_slug.len() > 80
            || !tenant_slug
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(IdentityError::Validation);
        }

        let user = User {
            id: UserId(Uuid::new_v4()),
            email,
        };
        let tenant = Tenant {
            id: TenantId(Uuid::new_v4()),
            name: tenant_name.to_owned(),
            slug: tenant_slug,
        };
        let password_hash = hash_password(password)?;
        self.repository
            .bootstrap_owner(&user, &password_hash, &tenant)
            .await
            .map_err(|error| match error {
                RepositoryError::AlreadyInitialized => IdentityError::Conflict,
                RepositoryError::Storage => IdentityError::Internal,
            })
    }
}

const AUDIT_ACTIONS: &[&str] = &[
    "team.invitation.created",
    "team.invitation.accepted",
    "team.invitation.delivery_failed",
    "team.member.role_changed",
    "team.member.removed",
    "promotions.coupon.created",
    "promotions.coupon.updated",
    "promotions.coupon.archived",
    "inventory.variant_threshold.updated",
    "inventory.variant_threshold.deleted",
    "inventory.material_threshold.updated",
    "inventory.material_threshold.deleted",
    "content.store_information.published",
    "content.page.published",
    "content.page.scheduled",
    "content.page.unpublished",
    "content.banner.published",
    "content.banner.scheduled",
    "content.banner.unpublished",
    "storefront.collection.published",
    "storefront.collection.unpublished",
    "storefront.homepage.published",
    "storefront.homepage.unpublished",
    "storefront.settings.updated",
    "storefront.domain.registered",
    "storefront.domain.removed",
    "storefront.product.published",
    "storefront.product.unpublished",
];

const AUDIT_ENTITY_TYPES: &[&str] = &[
    "invitation",
    "membership",
    "coupon",
    "variant_stock_threshold",
    "material_stock_threshold",
    "store_information",
    "content_page",
    "banner",
    "collection",
    "homepage",
    "storefront_settings",
    "store_domain",
    "product",
];

pub(super) fn normalize_email(email: &str) -> Result<String, IdentityError> {
    let email = email.trim().to_ascii_lowercase();
    if email.len() > 254 || !email.contains('@') || email.starts_with('@') || email.ends_with('@') {
        return Err(IdentityError::Validation);
    }
    Ok(email)
}

pub(super) fn validate_password(password: &str) -> Result<(), IdentityError> {
    if password.len() < 12 || password.len() > 1024 {
        return Err(IdentityError::Validation);
    }
    Ok(())
}

pub(super) fn hash_password(password: &str) -> Result<String, IdentityError> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|_| IdentityError::Internal)
}

fn verify_password(password: &str, password_hash: &str) -> bool {
    PasswordHash::new(password_hash).is_ok_and(|hash| {
        Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok()
    })
}

fn dummy_password_hash() -> Result<&'static str, IdentityError> {
    static DUMMY_HASH: OnceLock<Option<String>> = OnceLock::new();
    DUMMY_HASH
        .get_or_init(|| hash_password("not-a-real-password").ok())
        .as_deref()
        .ok_or(IdentityError::Internal)
}

pub(super) fn unix_timestamp() -> Result<i64, IdentityError> {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_secs()).ok())
        .ok_or(IdentityError::Internal)
}

#[cfg(test)]
#[path = "../../tests/unit/identity/application.rs"]
mod tests;
