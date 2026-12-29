use super::{
    InventoryError, StockBalanceSummary, StockItemKind, StockMovement, StockMovementReason,
    StockMovementSummary, StockThreshold,
    material_stock::{
        MaterialStockBalanceSummary, MaterialStockError, MaterialStockMovement,
        MaterialStockMovementReason, MaterialStockMovementSummary, MaterialStockMovementType,
    },
    validate_stock_target,
};
use crate::{
    catalog::VariantId,
    identity::{
        Permission, TenantId, UserId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
    materials::{
        MaterialId, MaterialStatus,
        application::{MaterialsApplicationError, MaterialsService},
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

/// Comando para levar o estoque da variante à quantidade desejada (ADR-027, ciclo R4).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetVariantStock {
    pub variant_id: VariantId,
    pub idempotency_key: Uuid,
    pub quantity: i64,
    pub note: Option<String>,
}

/// Resultado da definição do estoque: saldo anterior, saldo final e o ajuste gravado, se houve
/// diferença. Uma repetição com a mesma chave devolve o resultado original (`replayed`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordedStockSet {
    pub variant_id: VariantId,
    pub previous_quantity: i64,
    pub quantity: i64,
    pub movement: Option<StockMovementSummary>,
    pub replayed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum MaterialStockRepositoryError {
    #[error("material stock repository operation failed")]
    Storage,
    #[error("material stock resource was not found")]
    NotFound,
    #[error("material is inactive")]
    InactiveMaterial,
    #[error("material stock cannot become negative")]
    InsufficientStock,
    #[error("material stock quantity is outside the supported range")]
    QuantityOverflow,
    #[error("material stock idempotency key conflicts with a prior movement")]
    IdempotencyConflict,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordedMaterialStockMovement {
    pub movement: MaterialStockMovementSummary,
    pub replayed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LowStockVariantSummary {
    pub variant_id: VariantId,
    pub threshold: i64,
    pub quantity: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LowStockMaterialSummary {
    pub material_id: MaterialId,
    pub threshold: rust_decimal::Decimal,
    pub quantity: rust_decimal::Decimal,
}

#[derive(Clone, Debug)]
pub struct RecordMaterialMovement {
    pub material_id: MaterialId,
    pub idempotency_key: Uuid,
    pub movement_type: MaterialStockMovementType,
    pub quantity: rust_decimal::Decimal,
    pub unit: crate::materials::UnitOfMeasure,
    pub reason: MaterialStockMovementReason,
    pub note: Option<String>,
}

/// Por que uma reserva foi liberada (ADR-034).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseReason {
    Cancelled,
    Expired,
    /// A expedição baixou o estoque que a reserva segurava.
    Fulfilled,
}

impl ReleaseReason {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
            Self::Fulfilled => "fulfilled",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ReservationError {
    /// Variantes sem disponível para a quantidade pedida; nada foi reservado.
    #[error("stock is not available for every item")]
    Unavailable(Vec<Uuid>),
    #[error("reservation storage is unavailable")]
    Storage,
}

/// Falha da baixa de um pedido; nada é gravado.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum FulfillmentError {
    #[error("stock is not sufficient for every item")]
    InsufficientStock,
    #[error("fulfillment storage is unavailable")]
    Storage,
}

#[async_trait]
pub trait InventoryRepository: Send + Sync {
    async fn list_low_stock_variants(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<LowStockVariantSummary>, InventoryRepositoryError>;

    async fn get_variant_threshold(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<Option<StockThreshold>, InventoryRepositoryError>;

    async fn set_variant_threshold(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        actor_user_id: UserId,
        threshold: StockThreshold,
    ) -> Result<(), InventoryRepositoryError>;

    async fn delete_variant_threshold(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        actor_user_id: UserId,
    ) -> Result<(), InventoryRepositoryError>;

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

    /// Em uma transação: bloqueia o saldo, calcula a diferença até a quantidade desejada e grava
    /// o ajuste `inventory_count` quando há diferença. Mesma chave com o mesmo comando devolve o
    /// resultado original; com outro comando, `IdempotencyConflict`.
    async fn set_variant_stock(
        &self,
        tenant_id: TenantId,
        actor_user_id: UserId,
        command: SetVariantStock,
    ) -> Result<RecordedStockSet, InventoryRepositoryError>;
}

#[async_trait]
pub trait MaterialStockRepository: Send + Sync {
    async fn list_low_stock_materials(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<LowStockMaterialSummary>, MaterialStockRepositoryError>;

    async fn get_material_threshold(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
    ) -> Result<Option<StockThreshold>, MaterialStockRepositoryError>;

    async fn set_material_threshold(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        actor_user_id: UserId,
        threshold: StockThreshold,
    ) -> Result<(), MaterialStockRepositoryError>;

    async fn delete_material_threshold(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        actor_user_id: UserId,
    ) -> Result<(), MaterialStockRepositoryError>;

    async fn get_material_balance(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        base_unit: crate::materials::UnitOfMeasure,
    ) -> Result<MaterialStockBalanceSummary, MaterialStockRepositoryError>;

    async fn list_material_movements(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        base_unit: crate::materials::UnitOfMeasure,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MaterialStockMovementSummary>, MaterialStockRepositoryError>;

    async fn record_material_movement(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        actor_user_id: UserId,
        idempotency_key: Uuid,
        movement: MaterialStockMovement,
    ) -> Result<RecordedMaterialStockMovement, MaterialStockRepositoryError>;
}

#[derive(Clone)]
pub struct InventoryService {
    identity: IdentityService,
    repository: Arc<dyn InventoryRepository>,
    material_repository: Arc<dyn MaterialStockRepository>,
    materials: MaterialsService,
}

impl InventoryService {
    pub fn new(
        identity: IdentityService,
        repository: Arc<dyn InventoryRepository>,
        material_repository: Arc<dyn MaterialStockRepository>,
        materials: MaterialsService,
    ) -> Self {
        Self {
            identity,
            repository,
            material_repository,
            materials,
        }
    }

    pub async fn list_low_stock_variants(
        &self,
        actor: &AuthenticatedSession,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<LowStockVariantSummary>, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryRead)
            .await
            .map_err(map_identity_error)?;
        validate_page(limit, offset)?;
        self.repository
            .list_low_stock_variants(tenant_id, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_low_stock_materials(
        &self,
        actor: &AuthenticatedSession,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<LowStockMaterialSummary>, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryRead)
            .await
            .map_err(map_identity_error)?;
        validate_page(limit, offset)?;
        self.material_repository
            .list_low_stock_materials(tenant_id, limit, offset)
            .await
            .map_err(map_material_stock_repository_error)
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

    pub async fn get_variant_threshold(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
    ) -> Result<Option<StockThreshold>, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryRead)
            .await
            .map_err(map_identity_error)?;
        self.repository
            .get_variant_threshold(tenant_id, variant_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn set_variant_threshold(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
        quantity: rust_decimal::Decimal,
    ) -> Result<StockThreshold, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryAdjust)
            .await
            .map_err(map_identity_error)?;
        let threshold = StockThreshold::new(quantity, StockItemKind::Variant)
            .map_err(|_| InventoryApplicationError::Validation)?;
        self.repository
            .set_variant_threshold(tenant_id, variant_id, actor.user_id, threshold)
            .await
            .map_err(map_repository_error)?;
        Ok(threshold)
    }

    pub async fn delete_variant_threshold(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
    ) -> Result<(), InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryAdjust)
            .await
            .map_err(map_identity_error)?;
        self.repository
            .delete_variant_threshold(tenant_id, variant_id, actor.user_id)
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
        if !crate::application::is_valid_page(limit, offset) {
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
        if movement.reason() == StockMovementReason::Sale {
            return Err(InventoryApplicationError::Validation);
        }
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

    pub async fn set_variant_stock(
        &self,
        actor: &AuthenticatedSession,
        command: SetVariantStock,
    ) -> Result<RecordedStockSet, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryAdjust)
            .await
            .map_err(map_identity_error)?;
        validate_stock_target(command.quantity, command.note.as_deref())?;
        self.repository
            .set_variant_stock(tenant_id, actor.user_id, command)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_material_balance(
        &self,
        actor: &AuthenticatedSession,
        material_id: MaterialId,
    ) -> Result<MaterialStockBalanceSummary, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryRead)
            .await
            .map_err(map_identity_error)?;
        let material = self
            .materials
            .material_for_inventory(tenant_id, material_id)
            .await
            .map_err(map_materials_error)?;
        self.material_repository
            .get_material_balance(tenant_id, material.id(), material.base_unit())
            .await
            .map_err(map_material_stock_repository_error)
    }

    pub async fn get_material_threshold(
        &self,
        actor: &AuthenticatedSession,
        material_id: MaterialId,
    ) -> Result<Option<StockThreshold>, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryRead)
            .await
            .map_err(map_identity_error)?;
        self.materials
            .material_for_inventory(tenant_id, material_id)
            .await
            .map_err(map_materials_error)?;
        self.material_repository
            .get_material_threshold(tenant_id, material_id)
            .await
            .map_err(map_material_stock_repository_error)
    }

    pub async fn set_material_threshold(
        &self,
        actor: &AuthenticatedSession,
        material_id: MaterialId,
        quantity: rust_decimal::Decimal,
    ) -> Result<StockThreshold, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryAdjust)
            .await
            .map_err(map_identity_error)?;
        let material = self
            .materials
            .material_for_inventory(tenant_id, material_id)
            .await
            .map_err(map_materials_error)?;
        if material.status() != MaterialStatus::Active {
            return Err(InventoryApplicationError::Conflict);
        }
        let threshold = StockThreshold::new(quantity, StockItemKind::Material)
            .map_err(|_| InventoryApplicationError::Validation)?;
        self.material_repository
            .set_material_threshold(tenant_id, material_id, actor.user_id, threshold)
            .await
            .map_err(map_material_stock_repository_error)?;
        Ok(threshold)
    }

    pub async fn delete_material_threshold(
        &self,
        actor: &AuthenticatedSession,
        material_id: MaterialId,
    ) -> Result<(), InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryAdjust)
            .await
            .map_err(map_identity_error)?;
        self.materials
            .material_for_inventory(tenant_id, material_id)
            .await
            .map_err(map_materials_error)?;
        self.material_repository
            .delete_material_threshold(tenant_id, material_id, actor.user_id)
            .await
            .map_err(map_material_stock_repository_error)
    }

    pub async fn list_material_movements(
        &self,
        actor: &AuthenticatedSession,
        material_id: MaterialId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MaterialStockMovementSummary>, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryRead)
            .await
            .map_err(map_identity_error)?;
        if !crate::application::is_valid_page(limit, offset) {
            return Err(InventoryApplicationError::Validation);
        }
        let material = self
            .materials
            .material_for_inventory(tenant_id, material_id)
            .await
            .map_err(map_materials_error)?;
        self.material_repository
            .list_material_movements(
                tenant_id,
                material.id(),
                material.base_unit(),
                limit,
                offset,
            )
            .await
            .map_err(map_material_stock_repository_error)
    }

    pub async fn record_material_movement(
        &self,
        actor: &AuthenticatedSession,
        command: RecordMaterialMovement,
    ) -> Result<RecordedMaterialStockMovement, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryAdjust)
            .await
            .map_err(map_identity_error)?;
        let material = self
            .materials
            .material_for_inventory(tenant_id, command.material_id)
            .await
            .map_err(map_materials_error)?;
        if material.status() != MaterialStatus::Active {
            return Err(InventoryApplicationError::Conflict);
        }
        let movement = MaterialStockMovement::new(
            command.movement_type,
            command.quantity,
            command.unit,
            &material,
            command.reason,
            command.note.as_deref(),
        )
        .map_err(map_material_stock_error)?;
        self.material_repository
            .record_material_movement(
                tenant_id,
                command.material_id,
                actor.user_id,
                command.idempotency_key,
                movement,
            )
            .await
            .map_err(map_material_stock_repository_error)
    }
}

fn validate_page(limit: u32, offset: u32) -> Result<(), InventoryApplicationError> {
    if !crate::application::is_valid_page(limit, offset) {
        return Err(InventoryApplicationError::Validation);
    }
    Ok(())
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

fn map_materials_error(error: MaterialsApplicationError) -> InventoryApplicationError {
    match error {
        MaterialsApplicationError::NotFound => InventoryApplicationError::NotFound,
        MaterialsApplicationError::Storage => InventoryApplicationError::Storage,
        MaterialsApplicationError::Validation
        | MaterialsApplicationError::PhotoTooLarge
        | MaterialsApplicationError::UnsupportedPhotoType => InventoryApplicationError::Validation,
        MaterialsApplicationError::Unauthenticated => InventoryApplicationError::Unauthenticated,
        MaterialsApplicationError::Forbidden => InventoryApplicationError::Forbidden,
        MaterialsApplicationError::Conflict => InventoryApplicationError::Conflict,
    }
}

fn map_material_stock_error(error: MaterialStockError) -> InventoryApplicationError {
    match error {
        MaterialStockError::Validation | MaterialStockError::Precision => {
            InventoryApplicationError::Validation
        }
        MaterialStockError::InsufficientStock | MaterialStockError::QuantityOverflow => {
            InventoryApplicationError::Conflict
        }
    }
}

fn map_material_stock_repository_error(
    error: MaterialStockRepositoryError,
) -> InventoryApplicationError {
    match error {
        MaterialStockRepositoryError::Storage => InventoryApplicationError::Storage,
        MaterialStockRepositoryError::NotFound => InventoryApplicationError::NotFound,
        MaterialStockRepositoryError::InactiveMaterial
        | MaterialStockRepositoryError::InsufficientStock
        | MaterialStockRepositoryError::QuantityOverflow
        | MaterialStockRepositoryError::IdempotencyConflict => InventoryApplicationError::Conflict,
    }
}

impl From<InventoryError> for InventoryApplicationError {
    fn from(_: InventoryError) -> Self {
        Self::Validation
    }
}

#[cfg(test)]
#[path = "../../tests/unit/inventory/application.rs"]
mod tests;
