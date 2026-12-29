use super::{
    InventoryApplicationError, InventoryRepository, InventoryRepositoryError, InventoryService,
    LowStockMaterialSummary, LowStockVariantSummary, MaterialStockRepository,
    MaterialStockRepositoryError, RecordMaterialMovement, RecordedMaterialStockMovement,
    RecordedStockMovement, RecordedStockSet, SetVariantStock,
};
use crate::{
    catalog::VariantId,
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
    },
    materials::{
        Material, MaterialCategory, MaterialCategoryId, MaterialId, MaterialStatus,
        MaterialUnitCost, UnitConversion, UnitOfMeasure,
        application::{
            MaterialCategorySummary, MaterialPhotoRepository, MaterialSummary, MaterialsRepository,
            MaterialsRepositoryError, MaterialsService,
        },
    },
    media::{NewPhoto, PhotoMetadata, PhotoStorage, PhotoStorageError, StoredPhoto},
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
    stock_set: Mutex<Option<(TenantId, UserId, SetVariantStock)>>,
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
            sales_order_id: None,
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

    async fn set_variant_stock(
        &self,
        tenant_id: TenantId,
        actor_user_id: UserId,
        command: SetVariantStock,
    ) -> Result<RecordedStockSet, InventoryRepositoryError> {
        let result = RecordedStockSet {
            variant_id: command.variant_id,
            previous_quantity: 0,
            quantity: command.quantity,
            movement: None,
            replayed: false,
        };
        *self
            .stock_set
            .lock()
            .map_err(|_| InventoryRepositoryError::Storage)? =
            Some((tenant_id, actor_user_id, command));
        Ok(result)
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

/// O Inventory não usa a foto do material; as portas da foto só falham.
#[async_trait]
impl MaterialPhotoRepository for FakeMaterials {
    async fn replace_material_photo(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
        _photo: NewPhoto,
    ) -> Result<(PhotoMetadata, Option<String>), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn get_material_photo(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
    ) -> Result<Option<StoredPhoto>, MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn clear_material_photo(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
    ) -> Result<Option<String>, MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }
}

#[async_trait]
impl PhotoStorage for FakeMaterials {
    async fn put_photo(
        &self,
        _key: &str,
        _content_type: &'static str,
        _bytes: Vec<u8>,
    ) -> Result<(), PhotoStorageError> {
        Err(PhotoStorageError::Unavailable)
    }

    async fn get_photo(&self, _key: &str) -> Result<Vec<u8>, PhotoStorageError> {
        Err(PhotoStorageError::Unavailable)
    }

    async fn delete_photo(&self, _key: &str) -> Result<(), PhotoStorageError> {
        Err(PhotoStorageError::Unavailable)
    }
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

    async fn get_material_summary(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
    ) -> Result<MaterialSummary, MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn set_material_unit_cost(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
        _unit_cost: Option<MaterialUnitCost>,
    ) -> Result<(), MaterialsRepositoryError> {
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
    let fake_materials = Arc::new(FakeMaterials { material });
    let materials = MaterialsService::new(
        identity.clone(),
        fake_materials.clone(),
        fake_materials.clone(),
        fake_materials,
    );
    let inventory = Arc::new(FakeInventory::default());
    Context {
        service: InventoryService::new(identity, inventory.clone(), inventory.clone(), materials),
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
) -> RecordMaterialMovement {
    RecordMaterialMovement {
        material_id: context.material_id,
        idempotency_key: Uuid::new_v4(),
        movement_type,
        quantity: Decimal::from(quantity),
        unit: UnitOfMeasure::Centimeter,
        reason: MaterialStockMovementReason::InventoryCount,
        note: None,
    }
}

#[tokio::test]
async fn movements_reach_the_repository_with_base_unit_conversion() {
    let context = context(Role::InventoryManager);
    context
        .service
        .record_movement(
            &context.actor,
            VariantId(Uuid::new_v4()),
            Uuid::new_v4(),
            movement(StockMovementType::Adjustment, 2),
        )
        .await
        .unwrap_or_else(|error| panic!("variant movement must be recorded: {error}"));
    let recorded = context
        .inventory
        .variant_movement()
        .unwrap_or_else(|| panic!("movement must reach the repository"));
    assert_eq!(recorded.quantity_delta(), 2);

    let command = material_command(&context, MaterialStockMovementType::Inbound, 150);
    context
        .service
        .record_material_movement(&context.actor, command)
        .await
        .unwrap_or_else(|error| panic!("material movement must be recorded: {error}"));
    let recorded = context
        .inventory
        .material_movement()
        .unwrap_or_else(|| panic!("material movement must reach the repository"));
    assert_eq!(recorded.quantity_delta(), Decimal::new(15, 1));
    assert_eq!(recorded.input_quantity(), Decimal::from(150));
}

#[tokio::test]
async fn movements_require_stock_adjustment_permission() {
    for (role, allowed) in [
        (Role::InventoryManager, true),
        (Role::Owner, true),
        (Role::Auditor, false),
        (Role::CatalogManager, false),
    ] {
        let context = context(role);
        let variant = context
            .service
            .record_movement(
                &context.actor,
                VariantId(Uuid::new_v4()),
                Uuid::new_v4(),
                movement(StockMovementType::Inbound, 1),
            )
            .await
            .map(|_| ());
        let material = context
            .service
            .record_material_movement(
                &context.actor,
                material_command(&context, MaterialStockMovementType::Inbound, 10),
            )
            .await
            .map(|_| ());
        if allowed {
            assert_eq!((variant, material), (Ok(()), Ok(())), "{role:?}");
        } else {
            assert_eq!(
                (variant, material),
                (
                    Err(InventoryApplicationError::Forbidden),
                    Err(InventoryApplicationError::Forbidden)
                ),
                "{role:?}"
            );
        }
    }
}

fn stock_command(quantity: i64, note: Option<&str>) -> SetVariantStock {
    SetVariantStock {
        variant_id: VariantId(Uuid::new_v4()),
        idempotency_key: Uuid::new_v4(),
        quantity,
        note: note.map(ToOwned::to_owned),
    }
}

#[tokio::test]
async fn setting_the_variant_stock_requires_adjustment_permission() {
    for (role, allowed) in [
        (Role::InventoryManager, true),
        (Role::Administrator, true),
        (Role::Auditor, false),
        (Role::CatalogManager, false),
    ] {
        let context = context(role);
        let command = stock_command(7, Some("contagem"));
        let result = context
            .service
            .set_variant_stock(&context.actor, command.clone())
            .await;
        let received = context
            .inventory
            .stock_set
            .lock()
            .unwrap_or_else(|error| panic!("fake lock must succeed: {error}"))
            .clone();
        if allowed {
            assert_eq!(result.map(|set| set.quantity), Ok(7), "{role:?}");
            let (_, actor_user_id, received) =
                received.unwrap_or_else(|| panic!("command must reach the repository"));
            assert_eq!(actor_user_id, context.actor.user_id);
            assert_eq!(received, command);
        } else {
            assert_eq!(
                result.map(|_| ()),
                Err(InventoryApplicationError::Forbidden),
                "{role:?}"
            );
            assert!(received.is_none());
        }
    }
}

#[tokio::test]
async fn setting_the_variant_stock_validates_quantity_and_note() {
    let context = context(Role::InventoryManager);
    for command in [
        stock_command(-1, None),
        stock_command(3, Some(&"x".repeat(501))),
    ] {
        assert_eq!(
            context
                .service
                .set_variant_stock(&context.actor, command)
                .await
                .map(|_| ()),
            Err(InventoryApplicationError::Validation)
        );
    }
    assert!(
        context
            .inventory
            .stock_set
            .lock()
            .unwrap_or_else(|error| panic!("fake lock must succeed: {error}"))
            .is_none()
    );
}

/// Ciclo 8 (ADR-035, FR-016): a saída por venda só nasce da expedição.
#[tokio::test]
async fn the_sale_reason_is_refused_as_a_manual_movement() {
    let context = context(Role::Owner);
    let sale = StockMovement::new(
        StockMovementType::Outbound,
        1,
        StockMovementReason::Sale,
        None,
    )
    .unwrap_or_else(|error| panic!("a sale is an outbound movement: {error}"));
    let result = context
        .service
        .record_movement(
            &context.actor,
            VariantId(Uuid::new_v4()),
            Uuid::new_v4(),
            sale,
        )
        .await;
    assert_eq!(
        result.map(|_| ()),
        Err(InventoryApplicationError::Validation)
    );
    assert!(context.inventory.variant_movement().is_none());
}
