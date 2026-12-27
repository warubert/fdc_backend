use super::{
    ProcurementError, PurchaseOrder, PurchaseOrderAdjustments, PurchaseOrderId, PurchaseOrderItem,
    PurchaseOrderItemId, PurchaseOrderStatus, Supplier, SupplierId, SupplierStatus,
    application::{
        ProcurementRepository, ProcurementRepositoryError, PurchaseReceiptLineSummary,
        PurchaseReceiptMovement, PurchaseReceiptSummary, RecordedPurchaseReceipt,
    },
};
use crate::{
    identity::{TenantId, UserId},
    inventory::{
        infrastructure::record_material_movement_on_connection,
        material_stock::{MaterialStockMovementReason, MaterialStockMovementType},
    },
    materials::{
        MaterialId, MaterialUnitCost, UnitOfMeasure,
        infrastructure::{
            lock_material_active_on_connection, lock_materials_for_cost_update_on_connection,
            record_material_unit_cost_on_connection,
        },
    },
    notifications::{
        NotificationEventType, NotificationResource, infrastructure::record_event_on_connection,
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use uuid::Uuid;

#[derive(Clone)]
pub struct PgProcurementRepository {
    pool: PgPool,
}

impl PgProcurementRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ProcurementRepository for PgProcurementRepository {
    async fn list_suppliers(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Supplier>, ProcurementRepositoryError> {
        let rows = sqlx::query(
            "SELECT id, tenant_id, name, contact_name, email, phone, notes, status \
             FROM procurement_suppliers WHERE tenant_id = $1 \
             ORDER BY lower(name), id LIMIT $2 OFFSET $3",
        )
        .bind(tenant_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_database_error)?;
        rows.into_iter().map(parse_supplier).collect()
    }

    async fn get_supplier(
        &self,
        tenant_id: TenantId,
        supplier_id: SupplierId,
    ) -> Result<Supplier, ProcurementRepositoryError> {
        let row = sqlx::query(
            "SELECT id, tenant_id, name, contact_name, email, phone, notes, status \
             FROM procurement_suppliers WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(supplier_id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_database_error)?
        .ok_or(ProcurementRepositoryError::NotFound)?;
        parse_supplier(row)
    }

    async fn create_supplier(&self, supplier: Supplier) -> Result<(), ProcurementRepositoryError> {
        sqlx::query(
            "INSERT INTO procurement_suppliers \
             (id, tenant_id, name, contact_name, email, phone, notes, status) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(supplier.id().0)
        .bind(supplier.tenant_id().0)
        .bind(supplier.name())
        .bind(supplier.contact_name())
        .bind(supplier.email())
        .bind(supplier.phone())
        .bind(supplier.notes())
        .bind(supplier_status_key(supplier.status()))
        .execute(&self.pool)
        .await
        .map_err(map_database_error)?;
        Ok(())
    }

    async fn update_supplier(&self, supplier: &Supplier) -> Result<(), ProcurementRepositoryError> {
        let result = sqlx::query(
            "UPDATE procurement_suppliers \
             SET name = $3, contact_name = $4, email = $5, phone = $6, notes = $7, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(supplier.tenant_id().0)
        .bind(supplier.id().0)
        .bind(supplier.name())
        .bind(supplier.contact_name())
        .bind(supplier.email())
        .bind(supplier.phone())
        .bind(supplier.notes())
        .execute(&self.pool)
        .await
        .map_err(map_database_error)?;
        if result.rows_affected() == 0 {
            return Err(ProcurementRepositoryError::NotFound);
        }
        Ok(())
    }

    async fn set_supplier_status(
        &self,
        tenant_id: TenantId,
        supplier_id: SupplierId,
        status: SupplierStatus,
    ) -> Result<(), ProcurementRepositoryError> {
        let result = sqlx::query(
            "UPDATE procurement_suppliers SET status = $3, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(supplier_id.0)
        .bind(supplier_status_key(status))
        .execute(&self.pool)
        .await
        .map_err(map_database_error)?;
        if result.rows_affected() == 0 {
            return Err(ProcurementRepositoryError::NotFound);
        }
        Ok(())
    }

    async fn list_orders(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<PurchaseOrder>, ProcurementRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        let ids = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM procurement_purchase_orders WHERE tenant_id = $1 \
             ORDER BY created_at DESC, id LIMIT $2 OFFSET $3",
        )
        .bind(tenant_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&mut *connection)
        .await
        .map_err(map_database_error)?;
        let mut orders = Vec::with_capacity(ids.len());
        for id in ids {
            orders.push(load_order(&mut connection, tenant_id, PurchaseOrderId(id), false).await?);
        }
        Ok(orders)
    }

    async fn list_pending_orders(
        &self,
        tenant_id: TenantId,
        supplier_id: Option<SupplierId>,
        material_id: Option<MaterialId>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<PurchaseOrder>, ProcurementRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        let ids = sqlx::query_scalar::<_, Uuid>(
            "SELECT o.id FROM procurement_purchase_orders o \
             WHERE o.tenant_id = $1 AND o.status IN ('approved', 'partially_received') \
               AND ($2::uuid IS NULL OR o.supplier_id = $2) \
               AND ($3::uuid IS NULL OR EXISTS ( \
                   SELECT 1 FROM procurement_purchase_order_items i \
                   WHERE i.tenant_id = o.tenant_id AND i.purchase_order_id = o.id \
                     AND i.material_id = $3 \
               )) \
             ORDER BY o.created_at DESC, o.id LIMIT $4 OFFSET $5",
        )
        .bind(tenant_id.0)
        .bind(supplier_id.map(|supplier| supplier.0))
        .bind(material_id.map(|material| material.0))
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&mut *connection)
        .await
        .map_err(map_database_error)?;
        let mut orders = Vec::with_capacity(ids.len());
        for id in ids {
            orders.push(load_order(&mut connection, tenant_id, PurchaseOrderId(id), false).await?);
        }
        Ok(orders)
    }

    async fn get_order(
        &self,
        tenant_id: TenantId,
        order_id: PurchaseOrderId,
    ) -> Result<PurchaseOrder, ProcurementRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        load_order(&mut connection, tenant_id, order_id, false).await
    }

    async fn list_receipts(
        &self,
        tenant_id: TenantId,
        order_id: PurchaseOrderId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<PurchaseReceiptSummary>, ProcurementRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        let order_exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM procurement_purchase_orders \
             WHERE tenant_id = $1 AND id = $2)",
        )
        .bind(tenant_id.0)
        .bind(order_id.0)
        .fetch_one(&mut *connection)
        .await
        .map_err(map_database_error)?;
        if !order_exists {
            return Err(ProcurementRepositoryError::NotFound);
        }
        let receipts = sqlx::query(
            "SELECT id, order_status_after, actor_user_id, \
             to_char(received_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
                 AS received_at \
             FROM procurement_receipts \
             WHERE tenant_id = $1 AND purchase_order_id = $2 \
             ORDER BY received_at DESC, id LIMIT $3 OFFSET $4",
        )
        .bind(tenant_id.0)
        .bind(order_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&mut *connection)
        .await
        .map_err(map_database_error)?;
        let mut summaries = Vec::with_capacity(receipts.len());
        for receipt in receipts {
            let receipt_id: Uuid = receipt.get("id");
            let items = sqlx::query(
                "SELECT purchase_order_item_id, quantity, inventory_movement_id \
                 FROM procurement_receipt_items \
                 WHERE tenant_id = $1 AND receipt_id = $2 ORDER BY purchase_order_item_id",
            )
            .bind(tenant_id.0)
            .bind(receipt_id)
            .fetch_all(&mut *connection)
            .await
            .map_err(map_database_error)?
            .into_iter()
            .map(|item| PurchaseReceiptLineSummary {
                item_id: PurchaseOrderItemId(item.get("purchase_order_item_id")),
                quantity: item.get("quantity"),
                inventory_movement_id: item.get("inventory_movement_id"),
            })
            .collect();
            summaries.push(PurchaseReceiptSummary {
                id: receipt_id,
                order_id,
                order_status: parse_order_status(&receipt.get::<String, _>("order_status_after"))?,
                actor_user_id: UserId(receipt.get("actor_user_id")),
                received_at: receipt.get("received_at"),
                items,
            });
        }
        Ok(summaries)
    }

    async fn create_order(
        &self,
        order: PurchaseOrder,
        actor_user_id: UserId,
    ) -> Result<(), ProcurementRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let supplier_status = sqlx::query_scalar::<_, String>(
            "SELECT status FROM procurement_suppliers WHERE tenant_id = $1 AND id = $2 FOR SHARE",
        )
        .bind(order.tenant_id().0)
        .bind(order.supplier_id().0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_database_error)?
        .ok_or(ProcurementRepositoryError::NotFound)?;
        if supplier_status != "active" {
            return Err(ProcurementRepositoryError::Conflict);
        }

        for item in order.items() {
            let material_is_active = lock_material_active_on_connection(
                &mut transaction,
                order.tenant_id(),
                item.material_id(),
            )
            .await
            .map_err(map_database_error)?
            .ok_or(ProcurementRepositoryError::NotFound)?;
            if !material_is_active {
                return Err(ProcurementRepositoryError::Conflict);
            }
        }

        sqlx::query(
            "INSERT INTO procurement_purchase_orders \
             (id, tenant_id, supplier_id, status, currency, subtotal, freight, discount, \
              additional_costs, total, created_by) \
             VALUES ($1, $2, $3, 'draft', 'BRL', $4, $5, $6, $7, $8, $9)",
        )
        .bind(order.id().0)
        .bind(order.tenant_id().0)
        .bind(order.supplier_id().0)
        .bind(order.subtotal().map_err(map_domain_error)?)
        .bind(order.freight())
        .bind(order.discount())
        .bind(order.additional_costs())
        .bind(order.total().map_err(map_domain_error)?)
        .bind(actor_user_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;

        for item in order.items() {
            sqlx::query(
                "INSERT INTO procurement_purchase_order_items \
                 (id, tenant_id, purchase_order_id, material_id, unit_code, ordered_quantity, \
                  received_quantity, unit_cost) \
                 VALUES ($1, $2, $3, $4, $5, $6, 0, $7)",
            )
            .bind(item.id().0)
            .bind(order.tenant_id().0)
            .bind(order.id().0)
            .bind(item.material_id().0)
            .bind(item.unit().code())
            .bind(item.ordered_quantity())
            .bind(item.unit_cost())
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        }
        transaction.commit().await.map_err(map_database_error)?;
        Ok(())
    }

    async fn approve_order(
        &self,
        tenant_id: TenantId,
        order_id: PurchaseOrderId,
        actor_user_id: UserId,
    ) -> Result<PurchaseOrder, ProcurementRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let mut order = load_order(&mut transaction, tenant_id, order_id, true).await?;
        order.approve().map_err(map_domain_error)?;
        let supplier_is_active: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM procurement_suppliers \
             WHERE tenant_id = $1 AND id = $2 AND status = 'active')",
        )
        .bind(tenant_id.0)
        .bind(order.supplier_id().0)
        .fetch_one(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        let mut all_materials_active = true;
        for item in order.items() {
            let material_is_active =
                lock_material_active_on_connection(&mut transaction, tenant_id, item.material_id())
                    .await
                    .map_err(map_database_error)?;
            if material_is_active != Some(true) {
                all_materials_active = false;
                break;
            }
        }
        if !supplier_is_active || !all_materials_active {
            return Err(ProcurementRepositoryError::Conflict);
        }
        sqlx::query(
            "UPDATE procurement_purchase_orders \
             SET status = 'approved', approved_by = $3, approved_at = now(), updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(order_id.0)
        .bind(actor_user_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(order)
    }

    async fn find_receipt(
        &self,
        tenant_id: TenantId,
        order_id: PurchaseOrderId,
        idempotency_key: Uuid,
        lines: &[super::PurchaseOrderReceiptLine],
    ) -> Result<Option<RecordedPurchaseReceipt>, ProcurementRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let key_scope = format!("{}:procurement-receipt:{idempotency_key}", tenant_id.0);
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(key_scope)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        let receipt = find_idempotent_receipt(
            &mut transaction,
            tenant_id,
            order_id,
            idempotency_key,
            lines,
        )
        .await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(receipt)
    }

    async fn record_receipt(
        &self,
        tenant_id: TenantId,
        order_id: PurchaseOrderId,
        actor_user_id: UserId,
        idempotency_key: Uuid,
        receipt_id: Uuid,
        movements: &[PurchaseReceiptMovement],
    ) -> Result<RecordedPurchaseReceipt, ProcurementRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let key_scope = format!("{}:procurement-receipt:{idempotency_key}", tenant_id.0);
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(key_scope)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        let receipt_lines = movements
            .iter()
            .map(|movement| movement.item)
            .collect::<Vec<_>>();
        if let Some(recorded) = find_idempotent_receipt(
            &mut transaction,
            tenant_id,
            order_id,
            idempotency_key,
            &receipt_lines,
        )
        .await?
        {
            transaction.commit().await.map_err(map_database_error)?;
            return Ok(recorded);
        }

        let mut order = load_order(&mut transaction, tenant_id, order_id, true).await?;
        order.receive(&receipt_lines).map_err(map_domain_error)?;
        let mut ordered_movements = movements.iter().collect::<Vec<_>>();
        ordered_movements.sort_by_key(|movement| movement.item.item_id.0);
        for movement in &ordered_movements {
            let item = order
                .item(movement.item.item_id)
                .ok_or(ProcurementRepositoryError::Conflict)?;
            if movement.movement.movement_type() != MaterialStockMovementType::Inbound
                || movement.movement.input_quantity() != movement.item.quantity
                || movement.movement.input_unit() != item.unit()
            {
                return Err(ProcurementRepositoryError::Conflict);
            }
        }

        // Custo unitário do material (ADR-027): trava os materiais recebidos antes dos movimentos.
        let received_materials = ordered_movements
            .iter()
            .filter_map(|movement| order.item(movement.item.item_id))
            .map(|item| item.material_id())
            .collect::<Vec<_>>();
        lock_materials_for_cost_update_on_connection(
            &mut transaction,
            tenant_id,
            &received_materials,
        )
        .await
        .map_err(map_database_error)?;

        let order_status = order.status();
        let header = sqlx::query(
            "INSERT INTO procurement_receipts \
             (id, tenant_id, purchase_order_id, idempotency_key, order_status_after, actor_user_id) \
             VALUES ($1, $2, $3, $4, $5, $6) \
             RETURNING to_char(received_at AT TIME ZONE 'UTC', \
                 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS received_at",
        )
        .bind(receipt_id)
        .bind(tenant_id.0)
        .bind(order_id.0)
        .bind(idempotency_key)
        .bind(order_status.key())
        .bind(actor_user_id.0)
        .fetch_one(&mut *transaction)
        .await
        .map_err(map_database_error)?;

        for movement in ordered_movements {
            let item = order
                .item(movement.item.item_id)
                .ok_or(ProcurementRepositoryError::Conflict)?;
            let recorded = record_material_movement_on_connection(
                &mut transaction,
                tenant_id,
                item.material_id(),
                actor_user_id,
                movement.idempotency_key,
                &movement.movement,
            )
            .await
            .map_err(ProcurementRepositoryError::from)?;
            // Custo de aquisição com frete, outros custos e desconto rateados, calculado sobre o
            // pedido travado nesta transação, vira o custo unitário do material por unidade-base
            // (ADR-027). Com duas linhas do mesmo material, vale a última na ordem dos itens.
            let acquisition_value = order
                .receipt_line_value(movement.item.item_id, movement.item.quantity)
                .map_err(|_| ProcurementRepositoryError::Conflict)?;
            let unit_cost = MaterialUnitCost::from_acquisition(
                acquisition_value,
                movement.movement.quantity_delta(),
            )
            .map_err(|_| ProcurementRepositoryError::Conflict)?;
            if !record_material_unit_cost_on_connection(
                &mut transaction,
                tenant_id,
                item.material_id(),
                unit_cost,
            )
            .await
            .map_err(map_database_error)?
            {
                return Err(ProcurementRepositoryError::Conflict);
            }
            if movement.movement.reason() != MaterialStockMovementReason::PurchaseReceipt {
                return Err(ProcurementRepositoryError::Conflict);
            }
            let update = sqlx::query(
                "UPDATE procurement_purchase_order_items \
                 SET received_quantity = received_quantity + $4 \
                 WHERE tenant_id = $1 AND purchase_order_id = $2 AND id = $3 \
                   AND received_quantity + $4 <= ordered_quantity",
            )
            .bind(tenant_id.0)
            .bind(order_id.0)
            .bind(movement.item.item_id.0)
            .bind(movement.item.quantity)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
            if update.rows_affected() != 1 {
                return Err(ProcurementRepositoryError::Conflict);
            }
            sqlx::query(
                "INSERT INTO procurement_receipt_items \
                 (tenant_id, receipt_id, purchase_order_item_id, quantity, inventory_movement_id) \
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(tenant_id.0)
            .bind(receipt_id)
            .bind(movement.item.item_id.0)
            .bind(movement.item.quantity)
            .bind(recorded.movement.id.0)
            .execute(&mut *transaction)
            .await
            .map_err(map_database_error)?;
        }
        sqlx::query(
            "UPDATE procurement_purchase_orders SET status = $3, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(order_id.0)
        .bind(order_status.key())
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        record_event_on_connection(
            &mut transaction,
            tenant_id,
            &format!("procurement.receipt:{receipt_id}"),
            NotificationEventType::PurchaseReceiptRecorded,
            NotificationResource::PurchaseReceipt(receipt_id),
            "Purchase receipt recorded",
            &format!("Purchase order {} received stock.", order_id.0),
        )
        .await
        .map_err(|_| ProcurementRepositoryError::Storage)?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(RecordedPurchaseReceipt {
            id: receipt_id,
            order_id,
            order_status,
            received_at: header.get("received_at"),
            replayed: false,
        })
    }

    async fn cancel_order(
        &self,
        tenant_id: TenantId,
        order_id: PurchaseOrderId,
        actor_user_id: UserId,
        reason: &str,
    ) -> Result<PurchaseOrder, ProcurementRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let mut order = load_order(&mut transaction, tenant_id, order_id, true).await?;
        order.cancel().map_err(map_domain_error)?;
        sqlx::query(
            "UPDATE procurement_purchase_orders \
             SET status = 'cancelled', cancelled_by = $3, cancelled_at = now(), \
                 cancellation_reason = $4, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(order_id.0)
        .bind(actor_user_id.0)
        .bind(reason)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(order)
    }
}

async fn find_idempotent_receipt(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: PurchaseOrderId,
    idempotency_key: Uuid,
    lines: &[super::PurchaseOrderReceiptLine],
) -> Result<Option<RecordedPurchaseReceipt>, ProcurementRepositoryError> {
    let row = sqlx::query(
        "SELECT id, purchase_order_id, order_status_after, \
         to_char(received_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS received_at \
         FROM procurement_receipts WHERE tenant_id = $1 AND idempotency_key = $2",
    )
    .bind(tenant_id.0)
    .bind(idempotency_key)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    if row.get::<Uuid, _>("purchase_order_id") != order_id.0 {
        return Err(ProcurementRepositoryError::Conflict);
    }
    let receipt_id: Uuid = row.get("id");
    let existing_lines = sqlx::query(
        "SELECT purchase_order_item_id, quantity FROM procurement_receipt_items \
         WHERE tenant_id = $1 AND receipt_id = $2 ORDER BY purchase_order_item_id",
    )
    .bind(tenant_id.0)
    .bind(receipt_id)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?
    .into_iter()
    .map(|line| {
        (
            line.get::<Uuid, _>("purchase_order_item_id"),
            line.get::<Decimal, _>("quantity"),
        )
    })
    .collect::<Vec<_>>();
    let mut requested_lines = lines
        .iter()
        .map(|line| (line.item_id.0, line.quantity))
        .collect::<Vec<_>>();
    requested_lines.sort_by_key(|line| line.0);
    if existing_lines != requested_lines {
        return Err(ProcurementRepositoryError::Conflict);
    }

    Ok(Some(RecordedPurchaseReceipt {
        id: receipt_id,
        order_id,
        order_status: parse_order_status(&row.get::<String, _>("order_status_after"))?,
        received_at: row.get("received_at"),
        replayed: true,
    }))
}

async fn load_order(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: PurchaseOrderId,
    for_update: bool,
) -> Result<PurchaseOrder, ProcurementRepositoryError> {
    let query = if for_update {
        "SELECT id, supplier_id, status, subtotal, freight, discount, additional_costs, total \
         FROM procurement_purchase_orders WHERE tenant_id = $1 AND id = $2 FOR UPDATE"
    } else {
        "SELECT id, supplier_id, status, subtotal, freight, discount, additional_costs, total \
         FROM procurement_purchase_orders WHERE tenant_id = $1 AND id = $2"
    };
    let row = sqlx::query(query)
        .bind(tenant_id.0)
        .bind(order_id.0)
        .fetch_optional(&mut *connection)
        .await
        .map_err(map_database_error)?
        .ok_or(ProcurementRepositoryError::NotFound)?;
    let rows = sqlx::query(
        "SELECT id, material_id, ordered_quantity, received_quantity, unit_code, unit_cost \
         FROM procurement_purchase_order_items \
         WHERE tenant_id = $1 AND purchase_order_id = $2 ORDER BY id",
    )
    .bind(tenant_id.0)
    .bind(order_id.0)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?;
    let items = rows
        .into_iter()
        .map(parse_order_item)
        .collect::<Result<Vec<_>, _>>()?;
    let stored_subtotal: Decimal = row.get("subtotal");
    let stored_total: Decimal = row.get("total");
    let order = PurchaseOrder::restore(
        PurchaseOrderId(row.get("id")),
        tenant_id,
        SupplierId(row.get("supplier_id")),
        items,
        PurchaseOrderAdjustments {
            freight: row.get("freight"),
            discount: row.get("discount"),
            additional_costs: row.get("additional_costs"),
        },
        parse_order_status(&row.get::<String, _>("status"))?,
    )
    .map_err(map_persisted_domain_error)?;
    if order.subtotal().map_err(map_persisted_domain_error)? != stored_subtotal
        || order.total().map_err(map_persisted_domain_error)? != stored_total
    {
        return Err(ProcurementRepositoryError::Storage);
    }
    Ok(order)
}

fn parse_supplier(row: PgRow) -> Result<Supplier, ProcurementRepositoryError> {
    let mut supplier = Supplier::new(
        SupplierId(row.get("id")),
        TenantId(row.get("tenant_id")),
        &row.get::<String, _>("name"),
        row.get::<Option<String>, _>("contact_name").as_deref(),
        row.get::<Option<String>, _>("email").as_deref(),
        row.get::<Option<String>, _>("phone").as_deref(),
        row.get::<Option<String>, _>("notes").as_deref(),
    )
    .map_err(map_persisted_domain_error)?;
    supplier.set_status(parse_supplier_status(&row.get::<String, _>("status"))?);
    Ok(supplier)
}

fn parse_order_item(row: PgRow) -> Result<PurchaseOrderItem, ProcurementRepositoryError> {
    let unit_code: String = row.get("unit_code");
    let unit = UnitOfMeasure::from_code(&unit_code).ok_or(ProcurementRepositoryError::Storage)?;
    PurchaseOrderItem::restore(
        PurchaseOrderItemId(row.get("id")),
        MaterialId(row.get("material_id")),
        row.get("ordered_quantity"),
        row.get("received_quantity"),
        unit,
        row.get("unit_cost"),
    )
    .map_err(map_persisted_domain_error)
}

fn parse_order_status(value: &str) -> Result<PurchaseOrderStatus, ProcurementRepositoryError> {
    match value {
        "draft" => Ok(PurchaseOrderStatus::Draft),
        "approved" => Ok(PurchaseOrderStatus::Approved),
        "partially_received" => Ok(PurchaseOrderStatus::PartiallyReceived),
        "received" => Ok(PurchaseOrderStatus::Received),
        "cancelled" => Ok(PurchaseOrderStatus::Cancelled),
        _ => Err(ProcurementRepositoryError::Storage),
    }
}

fn parse_supplier_status(value: &str) -> Result<SupplierStatus, ProcurementRepositoryError> {
    match value {
        "active" => Ok(SupplierStatus::Active),
        "inactive" => Ok(SupplierStatus::Inactive),
        _ => Err(ProcurementRepositoryError::Storage),
    }
}

fn supplier_status_key(status: SupplierStatus) -> &'static str {
    match status {
        SupplierStatus::Active => "active",
        SupplierStatus::Inactive => "inactive",
    }
}

fn map_domain_error(_: ProcurementError) -> ProcurementRepositoryError {
    ProcurementRepositoryError::Conflict
}

fn map_persisted_domain_error(_: ProcurementError) -> ProcurementRepositoryError {
    ProcurementRepositoryError::Storage
}

fn map_database_error(error: sqlx::Error) -> ProcurementRepositoryError {
    let code = error
        .as_database_error()
        .and_then(|database_error| database_error.code());
    if matches!(code.as_deref(), Some("23503" | "23505" | "23514" | "22003")) {
        ProcurementRepositoryError::Conflict
    } else {
        ProcurementRepositoryError::Storage
    }
}
