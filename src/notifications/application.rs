use super::Notification;
use crate::identity::{
    Permission, TenantId, UserId,
    application::{AuthenticatedSession, IdentityError, IdentityService},
};
use async_trait::async_trait;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum NotificationsApplicationError {
    #[error("notification input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("notification permission is required")]
    Forbidden,
    #[error("notification was not found")]
    NotFound,
    #[error("notification storage is unavailable")]
    Storage,
}

#[async_trait]
pub trait NotificationRepository: Send + Sync {
    async fn list(
        &self,
        tenant_id: TenantId,
        recipient_user_id: UserId,
        unread: Option<bool>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Notification>, NotificationRepositoryError>;

    async fn mark_read(
        &self,
        tenant_id: TenantId,
        recipient_user_id: UserId,
        notification_id: Uuid,
    ) -> Result<Notification, NotificationRepositoryError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum NotificationRepositoryError {
    #[error("notification repository operation failed")]
    Storage,
    #[error("notification was not found")]
    NotFound,
}

#[derive(Clone)]
pub struct NotificationsService {
    identity: IdentityService,
    repository: Arc<dyn NotificationRepository>,
}

impl NotificationsService {
    pub fn new(identity: IdentityService, repository: Arc<dyn NotificationRepository>) -> Self {
        Self {
            identity,
            repository,
        }
    }

    pub async fn list(
        &self,
        actor: &AuthenticatedSession,
        unread: Option<bool>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Notification>, NotificationsApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        if !crate::application::is_valid_page(limit, offset) {
            return Err(NotificationsApplicationError::Validation);
        }
        self.repository
            .list(tenant_id, actor.user_id, unread, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn mark_read(
        &self,
        actor: &AuthenticatedSession,
        notification_id: Uuid,
    ) -> Result<Notification, NotificationsApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        self.repository
            .mark_read(tenant_id, actor.user_id, notification_id)
            .await
            .map_err(map_repository_error)
    }

    async fn require_read(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, NotificationsApplicationError> {
        self.identity
            .require_permission(actor, Permission::NotificationsRead)
            .await
            .map_err(map_identity_error)
    }
}

fn map_identity_error(error: IdentityError) -> NotificationsApplicationError {
    match error {
        IdentityError::Unauthenticated => NotificationsApplicationError::Unauthenticated,
        IdentityError::Forbidden => NotificationsApplicationError::Forbidden,
        IdentityError::Validation => NotificationsApplicationError::Validation,
        IdentityError::Conflict => NotificationsApplicationError::Storage,
        IdentityError::Unavailable | IdentityError::Internal => {
            NotificationsApplicationError::Storage
        }
    }
}

fn map_repository_error(error: NotificationRepositoryError) -> NotificationsApplicationError {
    match error {
        NotificationRepositoryError::Storage => NotificationsApplicationError::Storage,
        NotificationRepositoryError::NotFound => NotificationsApplicationError::NotFound,
    }
}
