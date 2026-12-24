use super::{
    InventoryApplicationError, InventoryRepository, InventoryRepositoryError, InventoryService,
    ItemValuation, ItemValuationSummary, LowStockMaterialSummary, LowStockVariantSummary,
    MaterialAvailabilityRepository, MaterialAvailabilityView, MaterialStockRepository,
    MaterialStockRepositoryError, OpeningValuationInput, RecordMaterialMovement,
    RecordedMaterialStockMovement, RecordedStockMovement, RecordedValuationEntry,
    ReferencedItemValuation, RevaluationInput, StockValuationRepository,
    StockValuationRepositoryError, ValuationEntryKind, ValuationEntrySummary, ValuationItem,
    ValuationItemReference, ValuationListFilter, ValuationPage, ValuationTotals,
};
use crate::{
    catalog::{ProductId, VariantId, VariantReference},
    identity::{
        Membership, Role, SessionId, Tenant, TenantId, User, UserId,
        application::{
            AuditEventFilter, AuditEventSummary, AuthenticatedSession, IdentityRepository,
            IdentityService, IdentitySnapshot, RepositoryError, TenantMembership, UserRecord,
        },
    },
    inventory::{
        StockBalanceSummary, StockLocationId, StockMovement, StockMovementId, StockMovementReason,
        StockMovementSummary, StockMovementType, StockThreshold,
        material_stock::{
            MaterialStockBalanceSummary, MaterialStockMovement, MaterialStockMovementId,
            MaterialStockMovementReason, MaterialStockMovementSummary, MaterialStockMovementType,
        },
        valuation::{EntryCost, ValuationError},
    },
    materials::{
        Material, MaterialCategory, MaterialCategoryId, MaterialId, MaterialReference,
        MaterialStatus, UnitConversion, UnitOfMeasure,
        application::{
            MaterialCategorySummary, MaterialSummary, MaterialsRepository,
            MaterialsRepositoryError, MaterialsService,
        },
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const JWT_SECRET: &[u8] = b"test-jwt-signing-secret-that-is-long-enough";

struct FakeIdentityRepository {
    snapshot: IdentitySnapshot,
}

#[async_trait]
impl IdentityRepository for FakeIdentityRepository {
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
        _user_id: UserId,
    ) -> Result<Option<IdentitySnapshot>, RepositoryError> {
        Ok(Some(self.snapshot.clone()))
    }

    async fn select_tenant(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
        _tenant_id: TenantId,
    ) -> Result<bool, RepositoryError> {
        Ok(false)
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

/// Repositório de Inventory que guarda os comandos recebidos.
#[derive(Default)]
struct FakeInventory {
    variant_movement: Mutex<Option<StockMovement>>,
    material_movement: Mutex<Option<MaterialStockMovement>>,
    opening: Mutex<Option<(ValuationItem, OpeningValuationInput)>>,
    revaluation: Mutex<Option<(ValuationItem, RevaluationInput)>>,
    valuation_error: Mutex<Option<StockValuationRepositoryError>>,
    listed_material_id: Mutex<Option<MaterialId>>,
    /// Material, unidade-base e limite recebidos na consulta de disponibilidade.
    availability_request: Mutex<Option<(MaterialId, UnitOfMeasure, usize)>>,
}

#[async_trait]
impl MaterialAvailabilityRepository for FakeInventory {
    async fn material_availability(
        &self,
        _tenant_id: TenantId,
        material_id: MaterialId,
        base_unit: UnitOfMeasure,
        limit: usize,
    ) -> Result<MaterialAvailabilityView, MaterialStockRepositoryError> {
        *self
            .availability_request
            .lock()
            .unwrap_or_else(|error| panic!("fake lock must succeed: {error}")) =
            Some((material_id, base_unit, limit));
        Ok(MaterialAvailabilityView {
            material_id,
            base_unit,
            on_hand: Decimal::new(100, 0),
            reserved: Decimal::new(120, 0),
            available: Decimal::new(-20, 0),
            reservations: Vec::new(),
            reservations_truncated: false,
        })
    }
}

impl FakeInventory {
    fn variant_movement(&self) -> Option<StockMovement> {
        self.variant_movement
            .lock()
            .unwrap_or_else(|error| panic!("fake lock must succeed: {error}"))
            .clone()
    }

    fn material_movement(&self) -> Option<MaterialStockMovement> {
        self.material_movement
            .lock()
            .unwrap_or_else(|error| panic!("fake lock must succeed: {error}"))
            .clone()
    }

    fn opening(&self) -> Option<(ValuationItem, OpeningValuationInput)> {
        self.opening
            .lock()
            .unwrap_or_else(|error| panic!("fake lock must succeed: {error}"))
            .clone()
    }

    fn revaluation(&self) -> Option<(ValuationItem, RevaluationInput)> {
        self.revaluation
            .lock()
            .unwrap_or_else(|error| panic!("fake lock must succeed: {error}"))
            .clone()
    }

    fn material_id(&self) -> MaterialId {
        self.listed_material_id
            .lock()
            .unwrap_or_else(|error| panic!("fake lock must succeed: {error}"))
            .unwrap_or(MaterialId(Uuid::nil()))
    }

    /// Identificação que o adapter real lê do Catalog/Materials; só o material do fixture e
    /// variantes existem no tenant do fake.
    fn reference_of(&self, item: ValuationItem) -> Option<ValuationItemReference> {
        match item {
            ValuationItem::Variant(variant_id) => {
                Some(ValuationItemReference::Variant(VariantReference {
                    variant_id,
                    sku: "CAM-M".to_owned(),
                    product_id: ProductId(Uuid::nil()),
                    product_name: "Camiseta".to_owned(),
                }))
            }
            ValuationItem::Material(material_id) if material_id == self.material_id() => {
                Some(ValuationItemReference::Material(MaterialReference {
                    material_id,
                    name: "Linho".to_owned(),
                    base_unit: UnitOfMeasure::Meter,
                }))
            }
            ValuationItem::Material(_) => None,
        }
    }

    fn referenced(
        &self,
        summary: ItemValuationSummary,
    ) -> Result<ReferencedItemValuation, StockValuationRepositoryError> {
        let reference = self
            .reference_of(summary.item)
            .ok_or(StockValuationRepositoryError::NotFound)?;
        Ok(ReferencedItemValuation { summary, reference })
    }

    fn fail_valuation_with(&self, error: StockValuationRepositoryError) {
        *self
            .valuation_error
            .lock()
            .unwrap_or_else(|error| panic!("fake lock must succeed: {error}")) = Some(error);
    }

    fn valuation_result(
        &self,
        item: ValuationItem,
        actor_user_id: UserId,
        kind: ValuationEntryKind,
    ) -> Result<RecordedValuationEntry, StockValuationRepositoryError> {
        if let Some(error) = *self
            .valuation_error
            .lock()
            .map_err(|_| StockValuationRepositoryError::Storage)?
        {
            return Err(error);
        }
        Ok(RecordedValuationEntry {
            entry: ValuationEntrySummary {
                id: Uuid::new_v4(),
                kind,
                source: None,
                origin_movement_id: None,
                movement_reason: None,
                reason: None,
                item,
                quantity_delta: Decimal::ZERO,
                value_delta: Some(Decimal::ONE),
                unit_cost: None,
                stock_value_after: Some(Decimal::ONE),
                average_unit_cost_after: Some(Decimal::ONE),
                actor_user_id,
                occurred_at: "2026-12-15T00:00:00.000000Z".to_owned(),
            },
            replayed: false,
        })
    }
}

#[async_trait]
impl StockValuationRepository for FakeInventory {
    async fn value_existing_stock(
        &self,
        _tenant_id: TenantId,
        item: ValuationItem,
        actor_user_id: UserId,
        _idempotency_key: Uuid,
        input: OpeningValuationInput,
    ) -> Result<RecordedValuationEntry, StockValuationRepositoryError> {
        *self
            .opening
            .lock()
            .map_err(|_| StockValuationRepositoryError::Storage)? = Some((item, input));
        self.valuation_result(item, actor_user_id, ValuationEntryKind::OpeningValuation)
    }

    async fn list_valuations(
        &self,
        _tenant_id: TenantId,
        _filter: ValuationListFilter,
        _limit: u32,
        _offset: u32,
    ) -> Result<ValuationPage, StockValuationRepositoryError> {
        Ok(ValuationPage {
            items: vec![
                self.referenced(ItemValuationSummary {
                    item: ValuationItem::Variant(VariantId(Uuid::new_v4())),
                    quantity: Decimal::from(3),
                    stock_value: None,
                    average_unit_cost: None,
                })?,
                self.referenced(ItemValuationSummary {
                    item: ValuationItem::Material(self.material_id()),
                    quantity: Decimal::from(2),
                    stock_value: Some(Decimal::from(10)),
                    average_unit_cost: Some(Decimal::from(5)),
                })?,
            ],
            totals: ValuationTotals {
                stock_value: Decimal::from(10),
                valued_items: 1,
                uncosted_items: 1,
            },
        })
    }

    async fn get_valuation(
        &self,
        _tenant_id: TenantId,
        item: ValuationItem,
    ) -> Result<ReferencedItemValuation, StockValuationRepositoryError> {
        self.referenced(ItemValuationSummary {
            item,
            quantity: Decimal::ZERO,
            stock_value: None,
            average_unit_cost: None,
        })
    }

    async fn list_valuation_entries(
        &self,
        _tenant_id: TenantId,
        _item: ValuationItem,
        _limit: u32,
        _offset: u32,
    ) -> Result<Vec<ValuationEntrySummary>, StockValuationRepositoryError> {
        Ok(Vec::new())
    }

    async fn revalue_stock(
        &self,
        _tenant_id: TenantId,
        item: ValuationItem,
        actor_user_id: UserId,
        _idempotency_key: Uuid,
        input: RevaluationInput,
    ) -> Result<RecordedValuationEntry, StockValuationRepositoryError> {
        *self
            .revaluation
            .lock()
            .map_err(|_| StockValuationRepositoryError::Storage)? = Some((item, input));
        self.valuation_result(item, actor_user_id, ValuationEntryKind::Revaluation)
    }
}

#[async_trait]
impl InventoryRepository for FakeInventory {
    async fn list_low_stock_variants(
        &self,
        _tenant_id: TenantId,
        _limit: u32,
        _offset: u32,
    ) -> Result<Vec<LowStockVariantSummary>, InventoryRepositoryError> {
        Err(InventoryRepositoryError::Storage)
    }

    async fn get_variant_threshold(
        &self,
        _tenant_id: TenantId,
        _variant_id: VariantId,
    ) -> Result<Option<StockThreshold>, InventoryRepositoryError> {
        Err(InventoryRepositoryError::Storage)
    }

    async fn set_variant_threshold(
        &self,
        _tenant_id: TenantId,
        _variant_id: VariantId,
        _actor_user_id: UserId,
        _threshold: StockThreshold,
    ) -> Result<(), InventoryRepositoryError> {
        Err(InventoryRepositoryError::Storage)
    }

    async fn delete_variant_threshold(
        &self,
        _tenant_id: TenantId,
        _variant_id: VariantId,
        _actor_user_id: UserId,
    ) -> Result<(), InventoryRepositoryError> {
        Err(InventoryRepositoryError::Storage)
    }

    async fn get_balance(
        &self,
        _tenant_id: TenantId,
        _variant_id: VariantId,
    ) -> Result<StockBalanceSummary, InventoryRepositoryError> {
        Err(InventoryRepositoryError::Storage)
    }

    async fn list_movements(
        &self,
        _tenant_id: TenantId,
        _variant_id: VariantId,
        _limit: u32,
        _offset: u32,
    ) -> Result<Vec<StockMovementSummary>, InventoryRepositoryError> {
        Err(InventoryRepositoryError::Storage)
    }

    async fn record_movement(
        &self,
        _tenant_id: TenantId,
        variant_id: VariantId,
        actor_user_id: UserId,
        _idempotency_key: Uuid,
        movement: StockMovement,
    ) -> Result<RecordedStockMovement, InventoryRepositoryError> {
        let summary = StockMovementSummary {
            id: StockMovementId(Uuid::new_v4()),
            variant_id,
            location_id: StockLocationId(Uuid::new_v4()),
            movement_type: movement.movement_type(),
            quantity_delta: movement.quantity_delta(),
            reason: movement.reason(),
            note: None,
            balance_after: movement.quantity_delta().max(0),
            actor_user_id,
            occurred_at: "2026-12-15T00:00:00.000000Z".to_owned(),
        };
        *self
            .variant_movement
            .lock()
            .map_err(|_| InventoryRepositoryError::Storage)? = Some(movement);
        Ok(RecordedStockMovement {
            movement: summary,
            replayed: false,
        })
    }
}

#[async_trait]
impl MaterialStockRepository for FakeInventory {
    async fn list_low_stock_materials(
        &self,
        _tenant_id: TenantId,
        _limit: u32,
        _offset: u32,
    ) -> Result<Vec<LowStockMaterialSummary>, MaterialStockRepositoryError> {
        Err(MaterialStockRepositoryError::Storage)
    }

    async fn get_material_threshold(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
    ) -> Result<Option<StockThreshold>, MaterialStockRepositoryError> {
        Err(MaterialStockRepositoryError::Storage)
    }

    async fn set_material_threshold(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
        _actor_user_id: UserId,
        _threshold: StockThreshold,
    ) -> Result<(), MaterialStockRepositoryError> {
        Err(MaterialStockRepositoryError::Storage)
    }

    async fn delete_material_threshold(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
        _actor_user_id: UserId,
    ) -> Result<(), MaterialStockRepositoryError> {
        Err(MaterialStockRepositoryError::Storage)
    }

    async fn get_material_balance(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
        _base_unit: UnitOfMeasure,
    ) -> Result<MaterialStockBalanceSummary, MaterialStockRepositoryError> {
        Err(MaterialStockRepositoryError::Storage)
    }

    async fn list_material_movements(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
        _base_unit: UnitOfMeasure,
        _limit: u32,
        _offset: u32,
    ) -> Result<Vec<MaterialStockMovementSummary>, MaterialStockRepositoryError> {
        Err(MaterialStockRepositoryError::Storage)
    }

    async fn record_material_movement(
        &self,
        _tenant_id: TenantId,
        material_id: MaterialId,
        actor_user_id: UserId,
        _idempotency_key: Uuid,
        movement: MaterialStockMovement,
    ) -> Result<RecordedMaterialStockMovement, MaterialStockRepositoryError> {
        let summary = MaterialStockMovementSummary {
            id: MaterialStockMovementId(Uuid::new_v4()),
            material_id,
            location_id: StockLocationId(Uuid::new_v4()),
            movement_type: movement.movement_type(),
            quantity_delta: movement.quantity_delta(),
            input_quantity: movement.input_quantity(),
            input_unit: movement.input_unit(),
            base_unit: movement.base_unit(),
            reason: movement.reason(),
            note: None,
            balance_after: movement.quantity_delta().max(Decimal::ZERO),
            actor_user_id,
            occurred_at: "2026-12-15T00:00:00.000000Z".to_owned(),
        };
        *self
            .material_movement
            .lock()
            .map_err(|_| MaterialStockRepositoryError::Storage)? = Some(movement);
        Ok(RecordedMaterialStockMovement {
            movement: summary,
            replayed: false,
        })
    }
}

/// Materials com um único material ativo de base `m`, com `cm` habilitado.
struct FakeMaterials {
    material: Material,
}

#[async_trait]
impl MaterialsRepository for FakeMaterials {
    async fn list_categories(
        &self,
        _tenant_id: TenantId,
        _limit: u32,
        _offset: u32,
    ) -> Result<Vec<MaterialCategorySummary>, MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn get_category(
        &self,
        _tenant_id: TenantId,
        _category_id: MaterialCategoryId,
    ) -> Result<MaterialCategory, MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn create_category(
        &self,
        _category: MaterialCategory,
    ) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn update_category(
        &self,
        _tenant_id: TenantId,
        _category_id: MaterialCategoryId,
        _name: &str,
    ) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn delete_category(
        &self,
        _tenant_id: TenantId,
        _category_id: MaterialCategoryId,
    ) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn list_materials(
        &self,
        _tenant_id: TenantId,
        _status: Option<MaterialStatus>,
        _limit: u32,
        _offset: u32,
    ) -> Result<Vec<MaterialSummary>, MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn get_material(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
    ) -> Result<Material, MaterialsRepositoryError> {
        if tenant_id != self.material.tenant_id() || material_id != self.material.id() {
            return Err(MaterialsRepositoryError::NotFound);
        }
        Ok(self.material.clone())
    }

    async fn create_material(&self, _material: Material) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn update_material(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
        _name: &str,
        _category_id: MaterialCategoryId,
    ) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn set_material_status(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
        _status: MaterialStatus,
    ) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn create_conversion(
        &self,
        _tenant_id: TenantId,
        _conversion: &UnitConversion,
    ) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn delete_conversion(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
        _unit: UnitOfMeasure,
    ) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }
}

struct Context {
    service: InventoryService,
    actor: AuthenticatedSession,
    inventory: Arc<FakeInventory>,
    material_id: MaterialId,
}

fn context(role: Role) -> Context {
    let user_id = UserId(Uuid::new_v4());
    let tenant_id = TenantId(Uuid::new_v4());
    let identity = IdentityService::new(
        Arc::new(FakeIdentityRepository {
            snapshot: IdentitySnapshot {
                user: User {
                    id: user_id,
                    email: "inventory@example.test".to_owned(),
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
                        is_owner: role == Role::Owner,
                        role,
                    },
                }],
                active_tenant_id: Some(tenant_id),
            },
        }),
        JWT_SECRET,
    )
    .unwrap_or_else(|error| panic!("test identity must be valid: {error}"));
    let category = MaterialCategory::new(MaterialCategoryId(Uuid::new_v4()), tenant_id, "Tecidos")
        .unwrap_or_else(|error| panic!("valid category: {error}"));
    let mut material = Material::new(
        MaterialId(Uuid::new_v4()),
        tenant_id,
        "Linho".to_owned(),
        &category,
        UnitOfMeasure::Meter,
    )
    .unwrap_or_else(|error| panic!("valid material: {error}"));
    material
        .allow_conversion(UnitOfMeasure::Centimeter)
        .unwrap_or_else(|error| panic!("compatible unit: {error}"));
    let material_id = material.id();
    let materials = MaterialsService::new(identity.clone(), Arc::new(FakeMaterials { material }));
    let inventory = Arc::new(FakeInventory::default());
    *inventory
        .listed_material_id
        .lock()
        .unwrap_or_else(|error| panic!("fake lock must succeed: {error}")) = Some(material_id);
    Context {
        service: InventoryService::new(
            identity,
            inventory.clone(),
            inventory.clone(),
            inventory.clone(),
            inventory.clone(),
            materials,
        ),
        actor: AuthenticatedSession {
            user_id,
            session_id: SessionId(Uuid::new_v4()),
        },
        inventory,
        material_id,
    }
}

fn movement(movement_type: StockMovementType, quantity: i64) -> StockMovement {
    StockMovement::new(movement_type, quantity, StockMovementReason::Return, None)
        .unwrap_or_else(|error| panic!("valid movement: {error}"))
}

fn material_command(
    context: &Context,
    movement_type: MaterialStockMovementType,
    quantity: i64,
    unit_cost: Option<Decimal>,
) -> RecordMaterialMovement {
    RecordMaterialMovement {
        material_id: context.material_id,
        idempotency_key: Uuid::new_v4(),
        movement_type,
        quantity: Decimal::from(quantity),
        unit: UnitOfMeasure::Centimeter,
        reason: MaterialStockMovementReason::InventoryCount,
        note: None,
        unit_cost,
    }
}

#[tokio::test]
async fn variant_unit_cost_is_passed_to_inventory_as_entry_cost() {
    let context = context(Role::InventoryManager);
    let cost = Decimal::new(1999, 2);

    context
        .service
        .record_movement(
            &context.actor,
            VariantId(Uuid::new_v4()),
            Uuid::new_v4(),
            movement(StockMovementType::Inbound, 3),
            Some(cost),
        )
        .await
        .unwrap_or_else(|error| panic!("valued inbound must be recorded: {error}"));

    let recorded = context
        .inventory
        .variant_movement()
        .unwrap_or_else(|| panic!("movement must reach the repository"));
    assert_eq!(recorded.entry_cost(), Some(EntryCost::UnitCost(cost)));
}

#[tokio::test]
async fn movement_without_unit_cost_keeps_current_contract() {
    // Sem custo informado, o Inventory valoriza pelo custo médio vigente (FR-007).
    let context = context(Role::InventoryManager);

    context
        .service
        .record_movement(
            &context.actor,
            VariantId(Uuid::new_v4()),
            Uuid::new_v4(),
            movement(StockMovementType::Adjustment, 2),
            None,
        )
        .await
        .unwrap_or_else(|error| panic!("inbound without cost must be recorded: {error}"));
    let recorded = context
        .inventory
        .variant_movement()
        .unwrap_or_else(|| panic!("movement must reach the repository"));
    assert_eq!(recorded.entry_cost(), None);

    let command = material_command(&context, MaterialStockMovementType::Inbound, 150, None);
    context
        .service
        .record_material_movement(&context.actor, command)
        .await
        .unwrap_or_else(|error| panic!("material inbound without cost must be recorded: {error}"));
    let recorded = context
        .inventory
        .material_movement()
        .unwrap_or_else(|| panic!("material movement must reach the repository"));
    assert_eq!(recorded.entry_cost(), None);
}

#[tokio::test]
async fn material_unit_cost_is_kept_in_the_informed_unit() {
    let context = context(Role::ProcurementManager);
    let cost = Decimal::new(25, 2);
    let command = material_command(
        &context,
        MaterialStockMovementType::Inbound,
        200,
        Some(cost),
    );

    context
        .service
        .record_material_movement(&context.actor, command)
        .await
        .unwrap_or_else(|error| panic!("valued material inbound must be recorded: {error}"));

    let recorded = context
        .inventory
        .material_movement()
        .unwrap_or_else(|| panic!("material movement must reach the repository"));
    assert_eq!(recorded.entry_cost(), Some(EntryCost::UnitCost(cost)));
    assert_eq!(recorded.input_quantity(), Decimal::from(200));
    assert_eq!(recorded.quantity_delta(), Decimal::from(2));
}

#[tokio::test]
async fn unit_cost_requires_stock_adjustment_and_cost_permissions() {
    for role in [Role::Auditor, Role::CatalogManager, Role::MaterialsManager] {
        let context = context(role);
        let result = context
            .service
            .record_movement(
                &context.actor,
                VariantId(Uuid::new_v4()),
                Uuid::new_v4(),
                movement(StockMovementType::Inbound, 1),
                Some(Decimal::ONE),
            )
            .await;
        assert_eq!(
            result.err(),
            Some(InventoryApplicationError::Forbidden),
            "{role:?}"
        );
        let command = material_command(
            &context,
            MaterialStockMovementType::Inbound,
            1,
            Some(Decimal::ONE),
        );
        let result = context
            .service
            .record_material_movement(&context.actor, command)
            .await;
        assert_eq!(
            result.err(),
            Some(InventoryApplicationError::Forbidden),
            "{role:?}"
        );
        assert!(context.inventory.variant_movement().is_none());
        assert!(context.inventory.material_movement().is_none());
    }
}

#[tokio::test]
async fn unit_cost_on_outbound_negative_adjustment_or_invalid_value_is_rejected() {
    let context = context(Role::Owner);
    for (movement_type, quantity, cost) in [
        (StockMovementType::Outbound, 1, Decimal::ONE),
        (StockMovementType::Adjustment, -1, Decimal::ONE),
        (StockMovementType::Inbound, 1, Decimal::new(-1, 0)),
        (StockMovementType::Inbound, 1, Decimal::new(1, 7)),
    ] {
        let result = context
            .service
            .record_movement(
                &context.actor,
                VariantId(Uuid::new_v4()),
                Uuid::new_v4(),
                movement(movement_type, quantity),
                Some(cost),
            )
            .await;
        assert_eq!(
            result.err(),
            Some(InventoryApplicationError::Validation),
            "{movement_type:?} {quantity} {cost}"
        );
    }
    for (movement_type, quantity) in [
        (MaterialStockMovementType::Outbound, 1),
        (MaterialStockMovementType::Adjustment, -1),
    ] {
        let command = material_command(&context, movement_type, quantity, Some(Decimal::ONE));
        let result = context
            .service
            .record_material_movement(&context.actor, command)
            .await;
        assert_eq!(result.err(), Some(InventoryApplicationError::Validation));
    }
    assert!(context.inventory.variant_movement().is_none());
    assert!(context.inventory.material_movement().is_none());
}

#[tokio::test]
async fn opening_valuation_and_revaluation_require_adjustment_and_cost_permissions() {
    // Auditor tem custo mas não ajuste; catalog_manager não tem nenhum dos dois.
    for role in [Role::Auditor, Role::CatalogManager] {
        let context = context(role);
        let variant = VariantId(Uuid::new_v4());
        let results = [
            context
                .service
                .value_variant_stock(&context.actor, variant, Uuid::new_v4(), Decimal::ONE)
                .await
                .err(),
            context
                .service
                .value_material_stock(
                    &context.actor,
                    context.material_id,
                    Uuid::new_v4(),
                    Decimal::ONE,
                    None,
                )
                .await
                .err(),
            context
                .service
                .revalue_stock(
                    &context.actor,
                    ValuationItem::Variant(variant),
                    Uuid::new_v4(),
                    Decimal::ONE,
                    "Ajuste",
                )
                .await
                .err(),
        ];
        assert_eq!(
            results,
            [Some(InventoryApplicationError::Forbidden); 3],
            "{role:?}"
        );
        assert!(context.inventory.opening().is_none());
        assert!(context.inventory.revaluation().is_none());
    }
}

#[tokio::test]
async fn opening_valuation_passes_the_cost_unit_and_its_base_factor() {
    let context = context(Role::ProcurementManager);
    let variant = VariantId(Uuid::new_v4());
    context
        .service
        .value_variant_stock(
            &context.actor,
            variant,
            Uuid::new_v4(),
            Decimal::new(1250, 2),
        )
        .await
        .unwrap_or_else(|error| panic!("variant opening valuation must succeed: {error}"));
    assert_eq!(
        context.inventory.opening(),
        Some((
            ValuationItem::Variant(variant),
            OpeningValuationInput {
                unit_cost: Decimal::new(1250, 2),
                cost_unit: None,
                base_units_per_cost_unit: Decimal::ONE,
            }
        ))
    );

    for (unit, factor) in [
        (None, Decimal::ONE),
        (Some(UnitOfMeasure::Meter), Decimal::ONE),
        (Some(UnitOfMeasure::Centimeter), Decimal::new(1, 2)),
    ] {
        context
            .service
            .value_material_stock(
                &context.actor,
                context.material_id,
                Uuid::new_v4(),
                Decimal::new(25, 2),
                unit,
            )
            .await
            .unwrap_or_else(|error| panic!("material opening valuation must succeed: {error}"));
        let (item, input) = context
            .inventory
            .opening()
            .unwrap_or_else(|| panic!("opening must reach the repository"));
        assert_eq!(item, ValuationItem::Material(context.material_id));
        assert_eq!(input.unit_cost, Decimal::new(25, 2));
        assert_eq!(input.cost_unit, Some(unit.unwrap_or(UnitOfMeasure::Meter)));
        assert_eq!(input.base_units_per_cost_unit.normalize(), factor);
    }
}

#[tokio::test]
async fn opening_valuation_rejects_disabled_units_unknown_materials_and_invalid_costs() {
    let context = context(Role::Owner);
    let disabled = context
        .service
        .value_material_stock(
            &context.actor,
            context.material_id,
            Uuid::new_v4(),
            Decimal::ONE,
            Some(UnitOfMeasure::Kilogram),
        )
        .await;
    assert_eq!(disabled.err(), Some(InventoryApplicationError::Validation));
    let unknown = context
        .service
        .value_material_stock(
            &context.actor,
            MaterialId(Uuid::new_v4()),
            Uuid::new_v4(),
            Decimal::ONE,
            None,
        )
        .await;
    assert_eq!(unknown.err(), Some(InventoryApplicationError::NotFound));
    for cost in [Decimal::new(-1, 0), Decimal::new(1, 7)] {
        let result = context
            .service
            .value_variant_stock(
                &context.actor,
                VariantId(Uuid::new_v4()),
                Uuid::new_v4(),
                cost,
            )
            .await;
        assert_eq!(
            result.err(),
            Some(InventoryApplicationError::Validation),
            "{cost}"
        );
    }
    assert!(context.inventory.opening().is_none());
}

#[tokio::test]
async fn revaluation_requires_a_valid_value_and_a_reason() {
    let context = context(Role::InventoryManager);
    let item = ValuationItem::Material(context.material_id);
    let long_reason = "x".repeat(501);
    for (value, reason) in [
        (Decimal::new(-1, 0), "Ajuste"),
        (Decimal::new(1001, 3), "Ajuste"),
        (Decimal::ONE, ""),
        (Decimal::ONE, "   "),
        (Decimal::ONE, long_reason.as_str()),
    ] {
        let result = context
            .service
            .revalue_stock(&context.actor, item, Uuid::new_v4(), value, reason)
            .await;
        assert_eq!(
            result.err(),
            Some(InventoryApplicationError::Validation),
            "{value} {reason:?}"
        );
    }
    assert!(context.inventory.revaluation().is_none());

    context
        .service
        .revalue_stock(
            &context.actor,
            item,
            Uuid::new_v4(),
            Decimal::new(80, 0),
            "  Obsoleto ",
        )
        .await
        .unwrap_or_else(|error| panic!("valid revaluation must succeed: {error}"));
    assert_eq!(
        context.inventory.revaluation(),
        Some((
            item,
            RevaluationInput {
                stock_value: Decimal::new(80, 0),
                reason: "Obsoleto".to_owned(),
            }
        ))
    );
}

#[tokio::test]
async fn valuation_state_errors_map_to_conflict_and_invalid_values_to_validation() {
    for (error, expected) in [
        (
            StockValuationRepositoryError::Valuation(ValuationError::AlreadyValued),
            InventoryApplicationError::Conflict,
        ),
        (
            StockValuationRepositoryError::Valuation(ValuationError::NoCost),
            InventoryApplicationError::Conflict,
        ),
        (
            StockValuationRepositoryError::Valuation(ValuationError::EmptyStock),
            InventoryApplicationError::Conflict,
        ),
        (
            StockValuationRepositoryError::IdempotencyConflict,
            InventoryApplicationError::Conflict,
        ),
        (
            StockValuationRepositoryError::Valuation(ValuationError::Validation),
            InventoryApplicationError::Validation,
        ),
        (
            StockValuationRepositoryError::Valuation(ValuationError::Precision),
            InventoryApplicationError::Validation,
        ),
        (
            StockValuationRepositoryError::NotFound,
            InventoryApplicationError::NotFound,
        ),
        (
            StockValuationRepositoryError::Storage,
            InventoryApplicationError::Storage,
        ),
    ] {
        let context = context(Role::Owner);
        context.inventory.fail_valuation_with(error);
        let opening = context
            .service
            .value_variant_stock(
                &context.actor,
                VariantId(Uuid::new_v4()),
                Uuid::new_v4(),
                Decimal::ONE,
            )
            .await;
        assert_eq!(opening.err(), Some(expected), "{error:?}");
        let revaluation = context
            .service
            .revalue_stock(
                &context.actor,
                ValuationItem::Material(context.material_id),
                Uuid::new_v4(),
                Decimal::ONE,
                "Ajuste",
            )
            .await;
        assert_eq!(revaluation.err(), Some(expected), "{error:?}");
    }
}

#[tokio::test]
async fn valuation_reads_require_cost_and_stock_read_permissions() {
    // procurement_manager vê custo mas não lê estoque; catalog_manager não tem nenhum.
    for role in [Role::ProcurementManager, Role::CatalogManager] {
        let context = context(role);
        let item = ValuationItem::Material(context.material_id);
        assert_eq!(
            context
                .service
                .list_valuations(&context.actor, ValuationListFilter::default(), 25, 0)
                .await
                .err(),
            Some(InventoryApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(
            context
                .service
                .get_valuation(&context.actor, item)
                .await
                .err(),
            Some(InventoryApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(
            context
                .service
                .list_valuation_entries(&context.actor, item, 25, 0)
                .await
                .err(),
            Some(InventoryApplicationError::Forbidden),
            "{role:?}"
        );
    }
}

#[tokio::test]
async fn valuation_reads_resolve_units_and_validate_pages() {
    let context = context(Role::Auditor);
    let list = context
        .service
        .list_valuations(&context.actor, ValuationListFilter::default(), 25, 0)
        .await
        .unwrap_or_else(|error| panic!("auditor must read valuations: {error}"));
    let units: Vec<&str> = list.items.iter().map(|item| item.unit).collect();
    assert_eq!(units, ["unit", "m"]);
    // A identificação vem do repositório na mesma página, sem consulta por item (ADR-025).
    assert!(matches!(
        &list.items[..],
        [
            ItemValuation {
                reference: ValuationItemReference::Variant(variant),
                ..
            },
            ItemValuation {
                reference: ValuationItemReference::Material(material),
                ..
            },
        ] if variant.sku == "CAM-M" && material.name == "Linho"
    ));
    assert_eq!(list.totals.valued_items, 1);
    assert_eq!(list.totals.uncosted_items, 1);

    let material = context
        .service
        .get_valuation(&context.actor, ValuationItem::Material(context.material_id))
        .await
        .unwrap_or_else(|error| panic!("material valuation must be read: {error}"));
    assert_eq!(material.unit, "m");
    let unknown = context
        .service
        .get_valuation(
            &context.actor,
            ValuationItem::Material(MaterialId(Uuid::new_v4())),
        )
        .await;
    assert_eq!(unknown.err(), Some(InventoryApplicationError::NotFound));

    let item = ValuationItem::Variant(VariantId(Uuid::new_v4()));
    for (limit, offset) in [(0, 0), (101, 0), (25, 10_001)] {
        assert_eq!(
            context
                .service
                .list_valuations(
                    &context.actor,
                    ValuationListFilter::default(),
                    limit,
                    offset
                )
                .await
                .err(),
            Some(InventoryApplicationError::Validation),
            "{limit} {offset}"
        );
        assert_eq!(
            context
                .service
                .list_valuation_entries(&context.actor, item, limit, offset)
                .await
                .err(),
            Some(InventoryApplicationError::Validation),
            "{limit} {offset}"
        );
    }
}

// --- Disponibilidade por material (Ciclo 20, T043) ---

#[tokio::test]
async fn material_availability_requires_stock_read() {
    for (role, allowed) in [
        (Role::InventoryManager, true),
        (Role::Auditor, true),
        (Role::Owner, true),
        (Role::ProductionManager, true),
        (Role::CatalogManager, false),
    ] {
        let context = context(role);
        let result = context
            .service
            .get_material_availability(&context.actor, context.material_id)
            .await;
        if allowed {
            let view = result.unwrap_or_else(|error| panic!("{role:?} must read: {error}"));
            assert_eq!(view.available, Decimal::new(-20, 0));
            let request = context
                .inventory
                .availability_request
                .lock()
                .unwrap_or_else(|error| panic!("fake lock must succeed: {error}"))
                .take();
            assert_eq!(
                request,
                Some((context.material_id, UnitOfMeasure::Meter, 100)),
                "{role:?}"
            );
        } else {
            assert_eq!(
                result.map(|_| ()),
                Err(InventoryApplicationError::Forbidden),
                "{role:?}"
            );
        }
    }
}

#[tokio::test]
async fn material_availability_of_an_unknown_material_is_not_found() {
    let context = context(Role::InventoryManager);
    assert_eq!(
        context
            .service
            .get_material_availability(&context.actor, MaterialId(Uuid::new_v4()))
            .await
            .map(|_| ()),
        Err(InventoryApplicationError::NotFound)
    );
}

#[tokio::test]
async fn malformed_material_availability_is_authorized_before_validation() {
    for (role, expected) in [
        (
            Role::InventoryManager,
            InventoryApplicationError::Validation,
        ),
        (Role::Auditor, InventoryApplicationError::Validation),
        (
            Role::ProductionManager,
            InventoryApplicationError::Validation,
        ),
        (Role::CatalogManager, InventoryApplicationError::Forbidden),
    ] {
        let context = context(role);
        assert_eq!(
            context
                .service
                .reject_malformed_material_availability(&context.actor)
                .await,
            expected,
            "{role:?}"
        );
    }
}
