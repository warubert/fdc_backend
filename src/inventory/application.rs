use super::{
    InventoryError, StockBalanceSummary, StockItemKind, StockMovement, StockMovementSummary,
    StockThreshold,
    material_stock::{
        MaterialStockBalanceSummary, MaterialStockError, MaterialStockMovement,
        MaterialStockMovementReason, MaterialStockMovementSummary, MaterialStockMovementType,
    },
    reservation::MaterialReservationRecord,
    valuation::{EntryCost, UNIT_COST_SCALE, VALUE_SCALE, ValuationError},
};
use crate::{
    catalog::VariantId,
    identity::{
        Permission, TenantId, UserId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
    materials::{
        MaterialId, MaterialStatus, UnitOfMeasure,
        application::{MaterialsApplicationError, MaterialsService},
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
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
    #[error("stock entry cost is invalid")]
    InvalidCost,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordedStockMovement {
    pub movement: StockMovementSummary,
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
    #[error("material stock entry cost is invalid")]
    InvalidCost,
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
    /// Custo unitário opcional da entrada, na unidade `unit` (ADR-018).
    pub unit_cost: Option<rust_decimal::Decimal>,
}

/// Item cujo estoque é valorizado (ADR-018).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ValuationItem {
    Variant(VariantId),
    Material(MaterialId),
}

/// Valorização manual do saldo existente. `unit_cost` vale por `cost_unit` (a unidade-base
/// do material quando informada; `None` para variante), e `base_units_per_cost_unit` converte
/// o saldo-base para essa unidade.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpeningValuationInput {
    pub unit_cost: Decimal,
    pub cost_unit: Option<UnitOfMeasure>,
    pub base_units_per_cost_unit: Decimal,
}

/// Reavaliação: novo valor total do estoque e motivo já normalizado.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RevaluationInput {
    pub stock_value: Decimal,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ValuationEntryKind {
    Movement,
    OpeningValuation,
    Revaluation,
}

impl ValuationEntryKind {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Movement => "movement",
            Self::OpeningValuation => "opening_valuation",
            Self::Revaluation => "revaluation",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpeningValuationSource {
    Manual,
    Automatic,
}

impl OpeningValuationSource {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Automatic => "automatic",
        }
    }
}

/// Lançamento do histórico valorizado: movimento, valorização do saldo existente ou
/// reavaliação. Quantidades e custos de material são por unidade-base.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValuationEntrySummary {
    pub id: Uuid,
    pub kind: ValuationEntryKind,
    pub source: Option<OpeningValuationSource>,
    pub origin_movement_id: Option<Uuid>,
    pub movement_reason: Option<String>,
    pub reason: Option<String>,
    pub item: ValuationItem,
    pub quantity_delta: Decimal,
    pub value_delta: Option<Decimal>,
    pub unit_cost: Option<Decimal>,
    pub stock_value_after: Option<Decimal>,
    pub average_unit_cost_after: Option<Decimal>,
    pub actor_user_id: UserId,
    pub occurred_at: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordedValuationEntry {
    pub entry: ValuationEntrySummary,
    pub replayed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum StockValuationRepositoryError {
    #[error("stock valuation repository operation failed")]
    Storage,
    #[error("stock valuation item was not found")]
    NotFound,
    #[error("idempotency key was already used for a different valuation")]
    IdempotencyConflict,
    #[error("stock valuation was rejected: {0}")]
    Valuation(ValuationError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ValuationItemKind {
    Variant,
    Material,
}

/// Filtros da lista de estoque valorizado; `None` não filtra.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ValuationListFilter {
    pub item_kind: Option<ValuationItemKind>,
    pub has_cost: Option<bool>,
}

/// Identificação atual do item valorizado, lida pelas portas do Catalog e de Materials
/// (ADR-025): SKU e produto da variante, ou nome e unidade-base do material.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ValuationItemReference {
    Variant(crate::catalog::VariantReference),
    Material(crate::materials::MaterialReference),
}

impl ValuationItemReference {
    /// Código da unidade da quantidade: `unit` para variante; a unidade-base do material.
    pub fn unit(&self) -> &'static str {
        match self {
            Self::Variant(_) => "unit",
            Self::Material(material) => material.base_unit.code(),
        }
    }
}

/// Estado valorizado gravado de um item (quantidade-base; custos `None` = sem custo).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ItemValuationSummary {
    pub item: ValuationItem,
    pub quantity: Decimal,
    pub stock_value: Option<Decimal>,
    pub average_unit_cost: Option<Decimal>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ValuationTotals {
    pub stock_value: Decimal,
    pub valued_items: u64,
    pub uncosted_items: u64,
}

/// Estado valorizado de um item com a sua identificação atual.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReferencedItemValuation {
    pub summary: ItemValuationSummary,
    pub reference: ValuationItemReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValuationPage {
    pub items: Vec<ReferencedItemValuation>,
    pub totals: ValuationTotals,
}

/// Item valorizado com o código da unidade da quantidade (`unit` ou a unidade-base) e a
/// identificação atual do item (ADR-025).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ItemValuation {
    pub summary: ItemValuationSummary,
    pub unit: &'static str,
    pub reference: ValuationItemReference,
}

impl From<ReferencedItemValuation> for ItemValuation {
    fn from(valuation: ReferencedItemValuation) -> Self {
        Self {
            unit: valuation.reference.unit(),
            summary: valuation.summary,
            reference: valuation.reference,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValuationList {
    pub items: Vec<ItemValuation>,
    pub totals: ValuationTotals,
}

/// Porta das operações manuais de valorização (ADR-018), executadas sob o lock do saldo.
#[async_trait]
pub trait StockValuationRepository: Send + Sync {
    async fn value_existing_stock(
        &self,
        tenant_id: TenantId,
        item: ValuationItem,
        actor_user_id: UserId,
        idempotency_key: Uuid,
        input: OpeningValuationInput,
    ) -> Result<RecordedValuationEntry, StockValuationRepositoryError>;

    async fn revalue_stock(
        &self,
        tenant_id: TenantId,
        item: ValuationItem,
        actor_user_id: UserId,
        idempotency_key: Uuid,
        input: RevaluationInput,
    ) -> Result<RecordedValuationEntry, StockValuationRepositoryError>;

    /// Itens com linha de saldo, por tipo e id, com a identificação atual lida em lote (uma
    /// consulta por página, ADR-025), e totais sobre todos os itens filtrados.
    async fn list_valuations(
        &self,
        tenant_id: TenantId,
        filter: ValuationListFilter,
        limit: u32,
        offset: u32,
    ) -> Result<ValuationPage, StockValuationRepositoryError>;

    /// Estado de um item com a sua identificação; sem linha de saldo, quantidade zero e sem
    /// custo; item inexistente no tenant é `NotFound`.
    async fn get_valuation(
        &self,
        tenant_id: TenantId,
        item: ValuationItem,
    ) -> Result<ReferencedItemValuation, StockValuationRepositoryError>;

    /// Movimentos, valorizações e reavaliações do item, mais recentes primeiro.
    async fn list_valuation_entries(
        &self,
        tenant_id: TenantId,
        item: ValuationItem,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<ValuationEntrySummary>, StockValuationRepositoryError>;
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

/// Máximo de reservas ativas listadas na disponibilidade por material.
pub const MAX_LISTED_RESERVATIONS: usize = 100;

/// Disponibilidade de um material (ADR-023): saldo físico, reservado ativo e disponível
/// (`on_hand − reserved`, pode ser negativo), com as reservas ativas mais antigas primeiro.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialAvailabilityView {
    pub material_id: MaterialId,
    pub base_unit: UnitOfMeasure,
    pub on_hand: Decimal,
    pub reserved: Decimal,
    pub available: Decimal,
    pub reservations: Vec<MaterialReservationRecord>,
    pub reservations_truncated: bool,
}

/// Leitura das reservas e da disponibilidade de um material, sem lock.
#[async_trait]
pub trait MaterialAvailabilityRepository: Send + Sync {
    async fn material_availability(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        base_unit: UnitOfMeasure,
        limit: usize,
    ) -> Result<MaterialAvailabilityView, MaterialStockRepositoryError>;
}

#[derive(Clone)]
pub struct InventoryService {
    identity: IdentityService,
    repository: Arc<dyn InventoryRepository>,
    material_repository: Arc<dyn MaterialStockRepository>,
    valuation_repository: Arc<dyn StockValuationRepository>,
    availability_repository: Arc<dyn MaterialAvailabilityRepository>,
    materials: MaterialsService,
}

impl InventoryService {
    pub fn new(
        identity: IdentityService,
        repository: Arc<dyn InventoryRepository>,
        material_repository: Arc<dyn MaterialStockRepository>,
        valuation_repository: Arc<dyn StockValuationRepository>,
        availability_repository: Arc<dyn MaterialAvailabilityRepository>,
        materials: MaterialsService,
    ) -> Self {
        Self {
            identity,
            repository,
            material_repository,
            valuation_repository,
            availability_repository,
            materials,
        }
    }

    /// Disponibilidade por material (FR-024/FR-026): exige `inventory.stock.read`; material de
    /// outro tenant responde como inexistente.
    /// Identificador de material malformado na consulta de disponibilidade: autoriza primeiro
    /// e só então recusa como validação (`401 → 403 → 422`, FR-027).
    pub async fn reject_malformed_material_availability(
        &self,
        actor: &AuthenticatedSession,
    ) -> InventoryApplicationError {
        match self
            .identity
            .require_permission(actor, Permission::InventoryRead)
            .await
        {
            Ok(_) => InventoryApplicationError::Validation,
            Err(error) => map_identity_error(error),
        }
    }

    pub async fn get_material_availability(
        &self,
        actor: &AuthenticatedSession,
        material_id: MaterialId,
    ) -> Result<MaterialAvailabilityView, InventoryApplicationError> {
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
        self.availability_repository
            .material_availability(
                tenant_id,
                material.id(),
                material.base_unit(),
                MAX_LISTED_RESERVATIONS,
            )
            .await
            .map_err(map_material_stock_repository_error)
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

    /// Registra um movimento de variante. `unit_cost` é opcional, só vale para entradas e
    /// exige também `inventory.costs.read` (ADR-018).
    pub async fn record_movement(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
        idempotency_key: Uuid,
        movement: StockMovement,
        unit_cost: Option<rust_decimal::Decimal>,
    ) -> Result<RecordedStockMovement, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryAdjust)
            .await
            .map_err(map_identity_error)?;
        let movement = match unit_cost {
            None => movement,
            Some(unit_cost) => {
                self.require_cost_permission(actor).await?;
                let entry_cost = EntryCost::informed(unit_cost)
                    .map_err(|_| InventoryApplicationError::Validation)?;
                movement
                    .with_entry_cost(entry_cost)
                    .map_err(|_| InventoryApplicationError::Validation)?
            }
        };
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
        let entry_cost = match command.unit_cost {
            None => None,
            Some(unit_cost) => {
                self.require_cost_permission(actor).await?;
                Some(
                    EntryCost::informed(unit_cost)
                        .map_err(|_| InventoryApplicationError::Validation)?,
                )
            }
        };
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
        let movement = match entry_cost {
            None => movement,
            Some(entry_cost) => movement
                .with_entry_cost(entry_cost)
                .map_err(map_material_stock_error)?,
        };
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

/// Valorização manual do saldo existente e reavaliação (ADR-018).
impl InventoryService {
    pub async fn value_variant_stock(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
        idempotency_key: Uuid,
        unit_cost: Decimal,
    ) -> Result<RecordedValuationEntry, InventoryApplicationError> {
        let tenant_id = self.require_cost_adjustment(actor).await?;
        validate_unit_cost(unit_cost)?;
        self.valuation_repository
            .value_existing_stock(
                tenant_id,
                ValuationItem::Variant(variant_id),
                actor.user_id,
                idempotency_key,
                OpeningValuationInput {
                    unit_cost,
                    cost_unit: None,
                    base_units_per_cost_unit: Decimal::ONE,
                },
            )
            .await
            .map_err(map_valuation_repository_error)
    }

    /// `unit` é uma unidade habilitada do material (a base, se omitida); `unit_cost` vale
    /// por essa unidade.
    pub async fn value_material_stock(
        &self,
        actor: &AuthenticatedSession,
        material_id: MaterialId,
        idempotency_key: Uuid,
        unit_cost: Decimal,
        unit: Option<UnitOfMeasure>,
    ) -> Result<RecordedValuationEntry, InventoryApplicationError> {
        let tenant_id = self.require_cost_adjustment(actor).await?;
        validate_unit_cost(unit_cost)?;
        let material = self
            .materials
            .material_for_inventory(tenant_id, material_id)
            .await
            .map_err(map_materials_error)?;
        let unit = unit.unwrap_or(material.base_unit());
        let base_units_per_cost_unit = if unit == material.base_unit() {
            Decimal::ONE
        } else {
            material
                .conversion(unit)
                .ok_or(InventoryApplicationError::Validation)?
                .factor()
        };
        self.valuation_repository
            .value_existing_stock(
                tenant_id,
                ValuationItem::Material(material.id()),
                actor.user_id,
                idempotency_key,
                OpeningValuationInput {
                    unit_cost,
                    cost_unit: Some(unit),
                    base_units_per_cost_unit,
                },
            )
            .await
            .map_err(map_valuation_repository_error)
    }

    pub async fn revalue_stock(
        &self,
        actor: &AuthenticatedSession,
        item: ValuationItem,
        idempotency_key: Uuid,
        stock_value: Decimal,
        reason: &str,
    ) -> Result<RecordedValuationEntry, InventoryApplicationError> {
        let tenant_id = self.require_cost_adjustment(actor).await?;
        if stock_value.is_sign_negative() || stock_value.scale() > VALUE_SCALE {
            return Err(InventoryApplicationError::Validation);
        }
        let reason = reason.trim();
        if reason.is_empty() || reason.chars().count() > MAX_REVALUATION_REASON_CHARS {
            return Err(InventoryApplicationError::Validation);
        }
        if let ValuationItem::Material(material_id) = item {
            self.materials
                .material_for_inventory(tenant_id, material_id)
                .await
                .map_err(map_materials_error)?;
        }
        self.valuation_repository
            .revalue_stock(
                tenant_id,
                item,
                actor.user_id,
                idempotency_key,
                RevaluationInput {
                    stock_value,
                    reason: reason.to_owned(),
                },
            )
            .await
            .map_err(map_valuation_repository_error)
    }
}

/// Consultas de valorização: exigem `inventory.costs.read` e `inventory.stock.read`.
impl InventoryService {
    pub async fn list_valuations(
        &self,
        actor: &AuthenticatedSession,
        filter: ValuationListFilter,
        limit: u32,
        offset: u32,
    ) -> Result<ValuationList, InventoryApplicationError> {
        let tenant_id = self.require_cost_read(actor).await?;
        validate_page(limit, offset)?;
        let page = self
            .valuation_repository
            .list_valuations(tenant_id, filter, limit, offset)
            .await
            .map_err(map_valuation_repository_error)?;
        Ok(ValuationList {
            items: page.items.into_iter().map(ItemValuation::from).collect(),
            totals: page.totals,
        })
    }

    pub async fn get_valuation(
        &self,
        actor: &AuthenticatedSession,
        item: ValuationItem,
    ) -> Result<ItemValuation, InventoryApplicationError> {
        let tenant_id = self.require_cost_read(actor).await?;
        self.valuation_repository
            .get_valuation(tenant_id, item)
            .await
            .map(ItemValuation::from)
            .map_err(map_valuation_repository_error)
    }

    pub async fn list_valuation_entries(
        &self,
        actor: &AuthenticatedSession,
        item: ValuationItem,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<ValuationEntrySummary>, InventoryApplicationError> {
        let tenant_id = self.require_cost_read(actor).await?;
        validate_page(limit, offset)?;
        self.unit_of(tenant_id, item).await?;
        self.valuation_repository
            .list_valuation_entries(tenant_id, item, limit, offset)
            .await
            .map_err(map_valuation_repository_error)
    }

    /// Unidade da quantidade do item; confirma o material no tenant (a variante é conferida
    /// pelo repositório).
    async fn unit_of(
        &self,
        tenant_id: TenantId,
        item: ValuationItem,
    ) -> Result<&'static str, InventoryApplicationError> {
        match item {
            ValuationItem::Variant(_) => Ok("unit"),
            ValuationItem::Material(material_id) => Ok(self
                .materials
                .material_for_inventory(tenant_id, material_id)
                .await
                .map_err(map_materials_error)?
                .base_unit()
                .code()),
        }
    }
}

impl InventoryService {
    async fn require_cost_read(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryRead)
            .await
            .map_err(map_identity_error)?;
        self.require_cost_permission(actor).await?;
        Ok(tenant_id)
    }

    /// Mutações de valorização exigem `inventory.stock.adjust` e `inventory.costs.read`.
    async fn require_cost_adjustment(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, InventoryApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::InventoryAdjust)
            .await
            .map_err(map_identity_error)?;
        self.require_cost_permission(actor).await?;
        Ok(tenant_id)
    }

    async fn require_cost_permission(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, InventoryApplicationError> {
        self.identity
            .require_permission(actor, Permission::InventoryCostsRead)
            .await
            .map_err(map_identity_error)
    }
}

const MAX_REVALUATION_REASON_CHARS: usize = 500;

fn validate_unit_cost(unit_cost: Decimal) -> Result<(), InventoryApplicationError> {
    if unit_cost.is_sign_negative() || unit_cost.scale() > UNIT_COST_SCALE {
        return Err(InventoryApplicationError::Validation);
    }
    Ok(())
}

fn map_valuation_repository_error(
    error: StockValuationRepositoryError,
) -> InventoryApplicationError {
    match error {
        StockValuationRepositoryError::Storage => InventoryApplicationError::Storage,
        StockValuationRepositoryError::NotFound => InventoryApplicationError::NotFound,
        StockValuationRepositoryError::IdempotencyConflict
        | StockValuationRepositoryError::Valuation(
            ValuationError::AlreadyValued | ValuationError::NoCost | ValuationError::EmptyStock,
        ) => InventoryApplicationError::Conflict,
        StockValuationRepositoryError::Valuation(
            ValuationError::Validation | ValuationError::Precision,
        ) => InventoryApplicationError::Validation,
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
        InventoryRepositoryError::InvalidCost => InventoryApplicationError::Validation,
        InventoryRepositoryError::InsufficientStock
        | InventoryRepositoryError::QuantityOverflow
        | InventoryRepositoryError::IdempotencyConflict => InventoryApplicationError::Conflict,
    }
}

fn map_materials_error(error: MaterialsApplicationError) -> InventoryApplicationError {
    match error {
        MaterialsApplicationError::NotFound => InventoryApplicationError::NotFound,
        MaterialsApplicationError::Storage => InventoryApplicationError::Storage,
        MaterialsApplicationError::Validation => InventoryApplicationError::Validation,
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
        MaterialStockRepositoryError::InvalidCost => InventoryApplicationError::Validation,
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
