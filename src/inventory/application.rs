use super::{InventoryError, StockBalanceSummary, StockMovement, StockMovementSummary};
use crate::{
    catalog::VariantId,
    identity::{
        Permission, TenantId, UserId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
};
use async_trait::async_trait;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum InventoryApplicationError {
    #[error("inventory input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("inventory permission is required")]
    Forbidden,
    #[error("inventory resource was not found")]
    NotFound,
    #[error("inventory operation conflicts with current stock")]
    Conflict,
    #[error("inventory storage is unavailable")]
    Storage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum InventoryRepositoryError {
    #[error("inventory repository operation failed")]
    Storage,
    #[error("inventory resource was not found")]
    NotFound,
    #[error("stock cannot become negative")]
    InsufficientStock,
    #[error("stock quantity is outside the supported range")]
    QuantityOverflow,
    #[error("idempotency key was already used for a different movement")]
    IdempotencyConflict,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordedStockMovement {
    pub movement: StockMovementSummary,
    pub replayed: bool,
}

#[async_trait]
pub trait InventoryRepository: Send + Sync {
    async fn get_balance(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<StockBalanceSummary, InventoryRepositoryError>;

    async fn list_movements(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<StockMovementSummary>, InventoryRepositoryError>;

    async fn record_movement(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        actor_user_id: UserId,
        idempotency_key: Uuid,
        movement: StockMovement,
    ) -> Result<RecordedStockMovement, InventoryRepositoryError>;
}

#[derive(Clone)]
pub struct InventoryService {
    identity: IdentityService,
    repository: Arc<dyn InventoryRepository>,
}

impl InventoryService {
    pub fn new(identity: IdentityService, repository: Arc<dyn InventoryRepository>) -> Self {
        Self {
            identity,
            repository,
        }
    }

    pub async fn get_balance(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
    ) -> Result<StockBalanceSummary, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryRead)
            .await
            .map_err(map_identity_error)?;
        self.repository
            .get_balance(tenant_id, variant_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_movements(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<StockMovementSummary>, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryRead)
            .await
            .map_err(map_identity_error)?;
        if !(1..=100).contains(&limit) {
            return Err(InventoryApplicationError::Validation);
        }
        self.repository
            .list_movements(tenant_id, variant_id, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn record_movement(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
        idempotency_key: Uuid,
        movement: StockMovement,
    ) -> Result<RecordedStockMovement, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryAdjust)
            .await
            .map_err(map_identity_error)?;
        self.repository
            .record_movement(
                tenant_id,
                variant_id,
                actor.user_id,
                idempotency_key,
                movement,
            )
            .await
            .map_err(map_repository_error)
    }
}

fn map_identity_error(error: IdentityError) -> InventoryApplicationError {
    match error {
        IdentityError::Unauthenticated => InventoryApplicationError::Unauthenticated,
        IdentityError::Forbidden => InventoryApplicationError::Forbidden,
        IdentityError::Validation => InventoryApplicationError::Validation,
        IdentityError::Conflict => InventoryApplicationError::Conflict,
        IdentityError::Unavailable | IdentityError::Internal => InventoryApplicationError::Storage,
    }
}

fn map_repository_error(error: InventoryRepositoryError) -> InventoryApplicationError {
    match error {
        InventoryRepositoryError::Storage => InventoryApplicationError::Storage,
        InventoryRepositoryError::NotFound => InventoryApplicationError::NotFound,
        InventoryRepositoryError::InsufficientStock
        | InventoryRepositoryError::QuantityOverflow
        | InventoryRepositoryError::IdempotencyConflict => InventoryApplicationError::Conflict,
    }
}

impl From<InventoryError> for InventoryApplicationError {
    fn from(_: InventoryError) -> Self {
        Self::Validation
    }
}
