use super::{
    Permission, Role, TenantId, UserId,
    application::{
        AuthenticatedSession, IdentityError, IdentityService, hash_password, normalize_email,
        unix_timestamp, validate_password,
    },
};
use async_trait::async_trait;
use rand::{TryRng, rngs::SysRng};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

const INVITATION_LIFETIME_SECONDS: i64 = 24 * 60 * 60;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TeamMember {
    pub user_id: UserId,
    pub email: String,
    pub role: Role,
    pub is_owner: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvitationReceipt {
    pub id: Uuid,
    pub expires_at_unix: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewTeamInvitation {
    pub id: Uuid,
    pub tenant_id: TenantId,
    pub email: String,
    pub role: Role,
    pub token_hash: Vec<u8>,
    pub expires_at_unix: i64,
}

#[derive(Debug, Error)]
pub enum TeamRepositoryError {
    #[error("team repository operation failed")]
    Storage,
    #[error("team operation conflicts with current state")]
    Conflict,
    #[error("team operation is not authorized")]
    Forbidden,
    #[error("invitation is invalid or expired")]
    InvalidInvitation,
}

#[derive(Debug, Error)]
pub enum TeamInvitationEmailError {
    #[error("team invitation email is unavailable")]
    Unavailable,
    #[error("team invitation email delivery failed")]
    Failed,
}

#[async_trait]
pub trait TeamRepository: Send + Sync {
    async fn list_members(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<TeamMember>, TeamRepositoryError>;

    async fn create_invitation(
        &self,
        actor: &AuthenticatedSession,
        invitation: NewTeamInvitation,
    ) -> Result<(), TeamRepositoryError>;

    async fn mark_invitation_delivery_failed(
        &self,
        actor: &AuthenticatedSession,
        tenant_id: TenantId,
        invitation_id: Uuid,
    ) -> Result<(), TeamRepositoryError>;

    async fn accept_invitation(
        &self,
        token_hash: &[u8],
        actor: Option<&AuthenticatedSession>,
        password_hash: Option<&str>,
    ) -> Result<(), TeamRepositoryError>;

    async fn change_member_role(
        &self,
        actor: &AuthenticatedSession,
        tenant_id: TenantId,
        target_user_id: UserId,
        role: Role,
    ) -> Result<(), TeamRepositoryError>;

    /// Desativa a membership do alvo, retira a loja ativa das sessões dele e audita, na mesma
    /// transação; o ator precisa ser o proprietário e o alvo não pode sê-lo (ADR-015).
    async fn remove_member(
        &self,
        actor: &AuthenticatedSession,
        tenant_id: TenantId,
        target_user_id: UserId,
    ) -> Result<(), TeamRepositoryError>;
}

#[async_trait]
pub trait TeamInvitationEmailSender: Send + Sync {
    fn is_available(&self) -> bool;
    async fn send_invitation(
        &self,
        email: &str,
        token: &str,
    ) -> Result<(), TeamInvitationEmailError>;
}

#[derive(Clone)]
pub struct TeamService {
    identity: IdentityService,
    repository: Arc<dyn TeamRepository>,
}

impl TeamService {
    pub fn new(identity: IdentityService, repository: Arc<dyn TeamRepository>) -> Self {
        Self {
            identity,
            repository,
        }
    }

    pub async fn list_members(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<Vec<TeamMember>, IdentityError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::TeamRead)
            .await?;
        self.repository
            .list_members(tenant_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn invite_member(
        &self,
        actor: &AuthenticatedSession,
        email: &str,
        role: Role,
        sender: &dyn TeamInvitationEmailSender,
    ) -> Result<InvitationReceipt, IdentityError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::TeamManage)
            .await?;
        if role == Role::Owner {
            return Err(IdentityError::Forbidden);
        }
        if !sender.is_available() {
            return Err(IdentityError::Unavailable);
        }

        let email = normalize_email(email)?;
        let mut token_bytes = [0_u8; 32];
        SysRng
            .try_fill_bytes(&mut token_bytes)
            .map_err(|_| IdentityError::Internal)?;
        let token = hex::encode(token_bytes);
        let token_hash = Sha256::digest(token.as_bytes()).to_vec();
        let now = unix_timestamp()?;
        let expires_at_unix = now
            .checked_add(INVITATION_LIFETIME_SECONDS)
            .ok_or(IdentityError::Internal)?;
        let invitation_id = Uuid::new_v4();

        self.repository
            .create_invitation(
                actor,
                NewTeamInvitation {
                    id: invitation_id,
                    tenant_id,
                    email: email.clone(),
                    role,
                    token_hash,
                    expires_at_unix,
                },
            )
            .await
            .map_err(map_repository_error)?;

        if sender.send_invitation(&email, &token).await.is_err() {
            self.repository
                .mark_invitation_delivery_failed(actor, tenant_id, invitation_id)
                .await
                .map_err(map_repository_error)?;
            return Err(IdentityError::Unavailable);
        }

        Ok(InvitationReceipt {
            id: invitation_id,
            expires_at_unix,
        })
    }

    pub async fn accept_invitation(
        &self,
        token: &str,
        actor: Option<&AuthenticatedSession>,
        new_password: Option<&str>,
    ) -> Result<(), IdentityError> {
        if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(IdentityError::Validation);
        }
        let password_hash = match (actor, new_password) {
            (Some(_), Some(_)) => return Err(IdentityError::Validation),
            (Some(_), None) => None,
            (None, Some(password)) => {
                validate_password(password)?;
                Some(hash_password(password)?)
            }
            (None, None) => return Err(IdentityError::Validation),
        };
        let token_hash = Sha256::digest(token.to_ascii_lowercase().as_bytes());
        self.repository
            .accept_invitation(&token_hash, actor, password_hash.as_deref())
            .await
            .map_err(map_repository_error)
    }

    pub async fn change_member_role(
        &self,
        actor: &AuthenticatedSession,
        target_user_id: UserId,
        role: Role,
    ) -> Result<(), IdentityError> {
        if role == Role::Owner {
            return Err(IdentityError::Forbidden);
        }
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::TeamManage)
            .await?;
        self.repository
            .change_member_role(actor, tenant_id, target_user_id, role)
            .await
            .map_err(map_repository_error)
    }
}

impl TeamService {
    pub async fn remove_member(
        &self,
        actor: &AuthenticatedSession,
        target_user_id: UserId,
    ) -> Result<(), IdentityError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::TeamManage)
            .await?;
        self.repository
            .remove_member(actor, tenant_id, target_user_id)
            .await
            .map_err(map_repository_error)
    }
}

fn map_repository_error(error: TeamRepositoryError) -> IdentityError {
    match error {
        TeamRepositoryError::Storage => IdentityError::Internal,
        TeamRepositoryError::Conflict => IdentityError::Conflict,
        TeamRepositoryError::Forbidden => IdentityError::Forbidden,
        TeamRepositoryError::InvalidInvitation => IdentityError::Unauthenticated,
    }
}
