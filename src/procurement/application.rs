use super::{
    ProcurementError, PurchaseOrder, PurchaseOrderId, PurchaseOrderItem, PurchaseOrderItemId,
    PurchaseOrderReceiptLine, PurchaseOrderStatus, Supplier, SupplierId, SupplierStatus,
};
use crate::{
    identity::{
        Permission, TenantId, UserId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
    inventory::{
        application::MaterialStockRepositoryError,
        material_stock::{
            MaterialStockMovement, MaterialStockMovementReason, MaterialStockMovementType,
        },
    },
    materials::{MaterialId, MaterialStatus, UnitOfMeasure, application::MaterialsService},
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ProcurementApplicationError {
    #[error("procurement input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("procurement permission is required")]
    Forbidden,
    #[error("procurement resource was not found")]
    NotFound,
    #[error("procurement operation conflicts with the current state")]
    Conflict,
    #[error("procurement storage is unavailable")]
    Storage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ProcurementRepositoryError {
    #[error("procurement repository operation failed")]
    Storage,
    #[error("procurement resource was not found")]
    NotFound,
    #[error("procurement resource conflicts with current state")]
    Conflict,
    #[error("material stock resource was not found")]
    InventoryNotFound,
    #[error("material stock operation conflicts with current state")]
    InventoryConflict,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PurchaseReceiptMovement {
    pub item: PurchaseOrderReceiptLine,
    pub idempotency_key: Uuid,
    pub movement: MaterialStockMovement,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordedPurchaseReceipt {
    pub id: Uuid,
    pub order_id: PurchaseOrderId,
    pub order_status: PurchaseOrderStatus,
    pub received_at: String,
    pub replayed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PurchaseReceiptLineSummary {
    pub item_id: PurchaseOrderItemId,
    pub quantity: Decimal,
    pub inventory_movement_id: Uuid,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PurchaseReceiptSummary {
    pub id: Uuid,
    pub order_id: PurchaseOrderId,
    pub order_status: PurchaseOrderStatus,
    pub actor_user_id: UserId,
    pub received_at: String,
    pub items: Vec<PurchaseReceiptLineSummary>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SupplierDetails<'a> {
    pub name: &'a str,
    pub contact_name: Option<&'a str>,
    pub email: Option<&'a str>,
    pub phone: Option<&'a str>,
    pub notes: Option<&'a str>,
}

#[async_trait]
pub trait ProcurementRepository: Send + Sync {
    async fn list_suppliers(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Supplier>, ProcurementRepositoryError>;

    async fn get_supplier(
        &self,
        tenant_id: TenantId,
        supplier_id: SupplierId,
    ) -> Result<Supplier, ProcurementRepositoryError>;

    async fn create_supplier(&self, supplier: Supplier) -> Result<(), ProcurementRepositoryError>;

    async fn update_supplier(&self, supplier: &Supplier) -> Result<(), ProcurementRepositoryError>;

    async fn set_supplier_status(
        &self,
        tenant_id: TenantId,
        supplier_id: SupplierId,
        status: SupplierStatus,
    ) -> Result<(), ProcurementRepositoryError>;

    async fn list_orders(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<PurchaseOrder>, ProcurementRepositoryError>;

    async fn list_pending_orders(
        &self,
        tenant_id: TenantId,
        supplier_id: Option<SupplierId>,
        material_id: Option<MaterialId>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<PurchaseOrder>, ProcurementRepositoryError>;

    async fn get_order(
        &self,
        tenant_id: TenantId,
        order_id: PurchaseOrderId,
    ) -> Result<PurchaseOrder, ProcurementRepositoryError>;

    async fn list_receipts(
        &self,
        tenant_id: TenantId,
        order_id: PurchaseOrderId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<PurchaseReceiptSummary>, ProcurementRepositoryError>;

    async fn create_order(
        &self,
        order: PurchaseOrder,
        actor_user_id: UserId,
    ) -> Result<(), ProcurementRepositoryError>;

    async fn approve_order(
        &self,
        tenant_id: TenantId,
        order_id: PurchaseOrderId,
        actor_user_id: UserId,
    ) -> Result<PurchaseOrder, ProcurementRepositoryError>;

    async fn find_receipt(
        &self,
        tenant_id: TenantId,
        order_id: PurchaseOrderId,
        idempotency_key: Uuid,
        lines: &[PurchaseOrderReceiptLine],
    ) -> Result<Option<RecordedPurchaseReceipt>, ProcurementRepositoryError>;

    async fn record_receipt(
        &self,
        tenant_id: TenantId,
        order_id: PurchaseOrderId,
        actor_user_id: UserId,
        idempotency_key: Uuid,
        receipt_id: Uuid,
        movements: &[PurchaseReceiptMovement],
    ) -> Result<RecordedPurchaseReceipt, ProcurementRepositoryError>;

    async fn cancel_order(
        &self,
        tenant_id: TenantId,
        order_id: PurchaseOrderId,
        actor_user_id: UserId,
        reason: &str,
    ) -> Result<PurchaseOrder, ProcurementRepositoryError>;
}

#[derive(Clone)]
pub struct ProcurementService {
    identity: IdentityService,
    repository: Arc<dyn ProcurementRepository>,
    materials: MaterialsService,
}

impl ProcurementService {
    pub fn new(
        identity: IdentityService,
        repository: Arc<dyn ProcurementRepository>,
        materials: MaterialsService,
    ) -> Self {
        Self {
            identity,
            repository,
            materials,
        }
    }

    pub async fn list_suppliers(
        &self,
        actor: &AuthenticatedSession,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Supplier>, ProcurementApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        validate_page(limit, offset)?;
        self.repository
            .list_suppliers(tenant_id, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_supplier(
        &self,
        actor: &AuthenticatedSession,
        supplier_id: SupplierId,
    ) -> Result<Supplier, ProcurementApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        self.repository
            .get_supplier(tenant_id, supplier_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn create_supplier(
        &self,
        actor: &AuthenticatedSession,
        name: &str,
        contact_name: Option<&str>,
        email: Option<&str>,
        phone: Option<&str>,
        notes: Option<&str>,
    ) -> Result<Supplier, ProcurementApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let supplier = Supplier::new(
            SupplierId(Uuid::new_v4()),
            tenant_id,
            name,
            contact_name,
            email,
            phone,
            notes,
        )
        .map_err(map_domain_error)?;
        self.repository
            .create_supplier(supplier.clone())
            .await
            .map_err(map_repository_error)?;
        Ok(supplier)
    }

    pub async fn update_supplier(
        &self,
        actor: &AuthenticatedSession,
        supplier_id: SupplierId,
        details: SupplierDetails<'_>,
    ) -> Result<Supplier, ProcurementApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let mut supplier = self
            .repository
            .get_supplier(tenant_id, supplier_id)
            .await
            .map_err(map_repository_error)?;
        supplier
            .update(
                details.name,
                details.contact_name,
                details.email,
                details.phone,
                details.notes,
            )
            .map_err(map_domain_error)?;
        self.repository
            .update_supplier(&supplier)
            .await
            .map_err(map_repository_error)?;
        Ok(supplier)
    }

    pub async fn set_supplier_status(
        &self,
        actor: &AuthenticatedSession,
        supplier_id: SupplierId,
        status: SupplierStatus,
    ) -> Result<(), ProcurementApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        self.repository
            .set_supplier_status(tenant_id, supplier_id, status)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_orders(
        &self,
        actor: &AuthenticatedSession,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<PurchaseOrder>, ProcurementApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        validate_page(limit, offset)?;
        self.repository
            .list_orders(tenant_id, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_pending_orders(
        &self,
        actor: &AuthenticatedSession,
        supplier_id: Option<SupplierId>,
        material_id: Option<MaterialId>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<PurchaseOrder>, ProcurementApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        validate_page(limit, offset)?;
        self.repository
            .list_pending_orders(tenant_id, supplier_id, material_id, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_order(
        &self,
        actor: &AuthenticatedSession,
        order_id: PurchaseOrderId,
    ) -> Result<PurchaseOrder, ProcurementApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        self.repository
            .get_order(tenant_id, order_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_receipts(
        &self,
        actor: &AuthenticatedSession,
        order_id: PurchaseOrderId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<PurchaseReceiptSummary>, ProcurementApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        validate_page(limit, offset)?;
        self.repository
            .list_receipts(tenant_id, order_id, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn create_order(
        &self,
        actor: &AuthenticatedSession,
        supplier_id: SupplierId,
        items: Vec<NewPurchaseOrderItem>,
        freight: Decimal,
        discount: Decimal,
        additional_costs: Decimal,
    ) -> Result<PurchaseOrder, ProcurementApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        if items.is_empty() || items.len() > 100 {
            return Err(ProcurementApplicationError::Validation);
        }
        let mut order_items = Vec::with_capacity(items.len());
        for item in items {
            let material = self
                .materials
                .get_material(actor, item.material_id)
                .await
                .map_err(map_materials_error)?;
            if material.material.status != MaterialStatus::Active
                || material.material.base_unit.dimension() != item.unit.dimension()
            {
                return Err(ProcurementApplicationError::Validation);
            }
            let domain_material = self
                .materials
                .material_for_inventory(tenant_id, item.material_id)
                .await
                .map_err(map_materials_error)?;
            domain_material
                .convert_to_base(item.quantity, item.unit)
                .map_err(|_| ProcurementApplicationError::Validation)?;
            order_items.push(
                PurchaseOrderItem::new(
                    PurchaseOrderItemId(Uuid::new_v4()),
                    item.material_id,
                    item.quantity,
                    item.unit,
                    item.unit_cost,
                )
                .map_err(map_domain_error)?,
            );
        }
        let order = PurchaseOrder::new(
            PurchaseOrderId(Uuid::new_v4()),
            tenant_id,
            supplier_id,
            order_items,
            freight,
            discount,
            additional_costs,
        )
        .map_err(map_domain_error)?;
        self.repository
            .create_order(order.clone(), actor.user_id)
            .await
            .map_err(map_repository_error)?;
        Ok(order)
    }

    pub async fn approve_order(
        &self,
        actor: &AuthenticatedSession,
        order_id: PurchaseOrderId,
    ) -> Result<PurchaseOrder, ProcurementApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        self.repository
            .approve_order(tenant_id, order_id, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn receive_order(
        &self,
        actor: &AuthenticatedSession,
        order_id: PurchaseOrderId,
        idempotency_key: Uuid,
        receipt_lines: &[PurchaseOrderReceiptLine],
    ) -> Result<RecordedPurchaseReceipt, ProcurementApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        self.identity
            .require_permission(actor, Permission::InventoryAdjust)
            .await
            .map_err(map_identity_error)?;
        if let Some(receipt) = self
            .repository
            .find_receipt(tenant_id, order_id, idempotency_key, receipt_lines)
            .await
            .map_err(map_repository_error)?
        {
            return Ok(receipt);
        }
        let mut order = self
            .repository
            .get_order(tenant_id, order_id)
            .await
            .map_err(map_repository_error)?;
        order.receive(receipt_lines).map_err(map_domain_error)?;
        let receipt_id = Uuid::new_v4();
        let mut movements = Vec::with_capacity(receipt_lines.len());
        for line in receipt_lines {
            let item = order
                .item(line.item_id)
                .ok_or(ProcurementApplicationError::Validation)?;
            let material = self
                .materials
                .material_for_inventory(tenant_id, item.material_id())
                .await
                .map_err(map_materials_error)?;
            if material.status() != MaterialStatus::Active {
                return Err(ProcurementApplicationError::Conflict);
            }
            let movement = MaterialStockMovement::new(
                MaterialStockMovementType::Inbound,
                line.quantity,
                item.unit(),
                &material,
                MaterialStockMovementReason::PurchaseReceipt,
                Some(&format!(
                    "Purchase order {} receipt {receipt_id}",
                    order_id.0
                )),
            )
            .map_err(|_| ProcurementApplicationError::Validation)?;
            movements.push(PurchaseReceiptMovement {
                item: *line,
                idempotency_key: Uuid::new_v4(),
                movement,
            });
        }
        self.repository
            .record_receipt(
                tenant_id,
                order_id,
                actor.user_id,
                idempotency_key,
                receipt_id,
                &movements,
            )
            .await
            .map_err(map_repository_error)
    }

    pub async fn cancel_order(
        &self,
        actor: &AuthenticatedSession,
        order_id: PurchaseOrderId,
        reason: &str,
    ) -> Result<PurchaseOrder, ProcurementApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let reason = reason.trim();
        if reason.is_empty() || reason.chars().count() > 500 {
            return Err(ProcurementApplicationError::Validation);
        }
        self.repository
            .cancel_order(tenant_id, order_id, actor.user_id, reason)
            .await
            .map_err(map_repository_error)
    }

    async fn require_read(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, ProcurementApplicationError> {
        self.identity
            .require_permission(actor, Permission::ProcurementRead)
            .await
            .map_err(map_identity_error)
    }

    async fn require_manage(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, ProcurementApplicationError> {
        self.identity
            .require_permission(actor, Permission::ProcurementManage)
            .await
            .map_err(map_identity_error)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewPurchaseOrderItem {
    pub material_id: MaterialId,
    pub quantity: Decimal,
    pub unit: UnitOfMeasure,
    pub unit_cost: Decimal,
}

fn validate_page(limit: u32, offset: u32) -> Result<(), ProcurementApplicationError> {
    if !crate::application::is_valid_page(limit, offset) {
        return Err(ProcurementApplicationError::Validation);
    }
    Ok(())
}

fn map_identity_error(error: IdentityError) -> ProcurementApplicationError {
    match error {
        IdentityError::Unauthenticated => ProcurementApplicationError::Unauthenticated,
        IdentityError::Forbidden => ProcurementApplicationError::Forbidden,
        IdentityError::Validation => ProcurementApplicationError::Validation,
        IdentityError::Conflict => ProcurementApplicationError::Conflict,
        IdentityError::Unavailable | IdentityError::Internal => {
            ProcurementApplicationError::Storage
        }
    }
}

fn map_materials_error(
    error: crate::materials::application::MaterialsApplicationError,
) -> ProcurementApplicationError {
    use crate::materials::application::MaterialsApplicationError;

    match error {
        MaterialsApplicationError::Validation
        | MaterialsApplicationError::PhotoTooLarge
        | MaterialsApplicationError::UnsupportedPhotoType => {
            ProcurementApplicationError::Validation
        }
        MaterialsApplicationError::Unauthenticated => ProcurementApplicationError::Unauthenticated,
        MaterialsApplicationError::Forbidden => ProcurementApplicationError::Forbidden,
        MaterialsApplicationError::NotFound => ProcurementApplicationError::NotFound,
        MaterialsApplicationError::Conflict => ProcurementApplicationError::Conflict,
        MaterialsApplicationError::Storage => ProcurementApplicationError::Storage,
    }
}

fn map_repository_error(error: ProcurementRepositoryError) -> ProcurementApplicationError {
    match error {
        ProcurementRepositoryError::Storage => ProcurementApplicationError::Storage,
        ProcurementRepositoryError::InventoryNotFound => ProcurementApplicationError::NotFound,
        ProcurementRepositoryError::InventoryConflict => ProcurementApplicationError::Conflict,
        ProcurementRepositoryError::NotFound => ProcurementApplicationError::NotFound,
        ProcurementRepositoryError::Conflict => ProcurementApplicationError::Conflict,
    }
}

fn map_domain_error(error: ProcurementError) -> ProcurementApplicationError {
    match error {
        ProcurementError::Validation => ProcurementApplicationError::Validation,
        ProcurementError::InvalidTransition | ProcurementError::QuantityExceeded => {
            ProcurementApplicationError::Conflict
        }
    }
}

impl From<MaterialStockRepositoryError> for ProcurementRepositoryError {
    fn from(error: MaterialStockRepositoryError) -> Self {
        match error {
            MaterialStockRepositoryError::Storage => Self::Storage,
            MaterialStockRepositoryError::NotFound => Self::InventoryNotFound,
            MaterialStockRepositoryError::InactiveMaterial
            | MaterialStockRepositoryError::InsufficientStock
            | MaterialStockRepositoryError::QuantityOverflow
            | MaterialStockRepositoryError::IdempotencyConflict => Self::InventoryConflict,
        }
    }
}
