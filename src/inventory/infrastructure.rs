use super::{
    InventoryError, StockBalance, StockBalanceSummary, StockItemKind, StockLocationId,
    StockMovement, StockMovementId, StockMovementReason, StockMovementSummary, StockMovementType,
    StockThreshold,
    application::{
        InventoryRepository, InventoryRepositoryError, MaterialStockRepository,
        MaterialStockRepositoryError, RecordedMaterialStockMovement, RecordedStockMovement,
    },
    material_stock::{
        MaterialStockBalance, MaterialStockBalanceSummary, MaterialStockError,
        MaterialStockMovement, MaterialStockMovementId, MaterialStockMovementReason,
        MaterialStockMovementSummary, MaterialStockMovementType,
    },
    valuation::{EntryCost, Valuation, ValuationError},
    valuation_infrastructure::{
        ValuedItem, insert_automatic_opening, lock_valuation, store_valuation,
    },
};
use crate::{
    catalog::{VariantId, infrastructure::variant_exists_on_connection},
    identity::{TenantId, UserId, infrastructure::record_audit_event_on_connection},
    materials::{MaterialId, UnitOfMeasure, infrastructure::lock_material_active_on_connection},
    notifications::{
        NotificationEventType, NotificationResource,
        infrastructure::{NotificationEventWriteError, record_event_on_connection},
    },
};
use async_trait::async_trait;
use rust_decimal::{Decimal, prelude::ToPrimitive};
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use uuid::Uuid;

#[derive(Clone)]
pub struct PgInventoryRepository {
    pub(super) pool: PgPool,
}

impl PgInventoryRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl InventoryRepository for PgInventoryRepository {
    async fn list_low_stock_variants(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<super::application::LowStockVariantSummary>, InventoryRepositoryError> {
        let rows = sqlx::query(
            "SELECT t.variant_id, t.threshold_quantity, \
             COALESCE(SUM(b.quantity), 0)::bigint AS quantity \
             FROM inventory_variant_low_stock_thresholds t \
             LEFT JOIN inventory_stock_balances b \
               ON b.tenant_id = t.tenant_id AND b.variant_id = t.variant_id \
             WHERE t.tenant_id = $1 AND t.is_low_stock \
             GROUP BY t.variant_id, t.threshold_quantity \
             ORDER BY t.variant_id LIMIT $2 OFFSET $3",
        )
        .bind(tenant_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(|_| InventoryRepositoryError::Storage)?;
        Ok(rows
            .into_iter()
            .map(|row| super::application::LowStockVariantSummary {
                variant_id: VariantId(row.get("variant_id")),
                threshold: row.get("threshold_quantity"),
                quantity: row.get("quantity"),
            })
            .collect())
    }

    async fn get_variant_threshold(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<Option<StockThreshold>, InventoryRepositoryError> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?;
        let exists = variant_exists_on_connection(&mut connection, tenant_id, variant_id)
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?;
        if !exists {
            return Err(InventoryRepositoryError::NotFound);
        }
        let quantity = sqlx::query_scalar::<_, i64>(
            "SELECT threshold_quantity FROM inventory_variant_low_stock_thresholds \
             WHERE tenant_id = $1 AND variant_id = $2",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .fetch_optional(&mut *connection)
        .await
        .map_err(|_| InventoryRepositoryError::Storage)?;
        quantity
            .map(|quantity| {
                StockThreshold::new(Decimal::from(quantity), StockItemKind::Variant)
                    .map_err(|_| InventoryRepositoryError::Storage)
            })
            .transpose()
    }

    async fn set_variant_threshold(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        actor_user_id: UserId,
        threshold: StockThreshold,
    ) -> Result<(), InventoryRepositoryError> {
        let quantity = threshold
            .quantity()
            .to_i64()
            .ok_or(InventoryRepositoryError::Storage)?;
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?;
        let exists = variant_exists_on_connection(&mut transaction, tenant_id, variant_id)
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?;
        if !exists {
            return Err(InventoryRepositoryError::NotFound);
        }

        let inserted = sqlx::query(
            "INSERT INTO inventory_variant_low_stock_thresholds \
             (tenant_id, variant_id, threshold_quantity) VALUES ($1, $2, $3) \
             ON CONFLICT (tenant_id, variant_id) DO NOTHING",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .bind(quantity)
        .execute(&mut *transaction)
        .await
        .map_err(|_| InventoryRepositoryError::Storage)?;
        let created = inserted.rows_affected() == 1;
        let current = sqlx::query(
            "SELECT threshold_quantity, is_low_stock \
             FROM inventory_variant_low_stock_thresholds \
             WHERE tenant_id = $1 AND variant_id = $2 FOR UPDATE",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .fetch_one(&mut *transaction)
        .await
        .map_err(|_| InventoryRepositoryError::Storage)?;
        let old_quantity: i64 = current.get("threshold_quantity");
        let was_low: bool = current.get("is_low_stock");
        let total: Decimal = sqlx::query_scalar(
            "SELECT COALESCE(SUM(quantity), 0)::numeric FROM inventory_stock_balances \
             WHERE tenant_id = $1 AND variant_id = $2",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .fetch_one(&mut *transaction)
        .await
        .map_err(|_| InventoryRepositoryError::Storage)?;
        let is_low = total <= Decimal::from(quantity);
        if created || old_quantity != quantity || was_low != is_low {
            sqlx::query(
                "UPDATE inventory_variant_low_stock_thresholds \
                 SET threshold_quantity = $3, is_low_stock = $4, updated_at = now() \
                 WHERE tenant_id = $1 AND variant_id = $2",
            )
            .bind(tenant_id.0)
            .bind(variant_id.0)
            .bind(quantity)
            .bind(is_low)
            .execute(&mut *transaction)
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?;
            if created || old_quantity != quantity {
                insert_inventory_audit_on_connection(
                    &mut transaction,
                    tenant_id,
                    actor_user_id,
                    "inventory.variant_threshold.updated",
                    "variant_stock_threshold",
                    variant_id.0,
                )
                .await
                .map_err(|_| InventoryRepositoryError::Storage)?;
            }
        }
        if is_low && !was_low {
            let event_id = Uuid::new_v4();
            emit_low_stock_event(
                &mut transaction,
                tenant_id,
                NotificationResource::Variant(variant_id.0),
                &format!(
                    "inventory.low_stock:variant:{}:threshold:{event_id}",
                    variant_id.0
                ),
                total,
                Decimal::from(quantity),
            )
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?;
        }
        transaction
            .commit()
            .await
            .map_err(|_| InventoryRepositoryError::Storage)
    }

    async fn delete_variant_threshold(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        actor_user_id: UserId,
    ) -> Result<(), InventoryRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?;
        let deleted = sqlx::query(
            "DELETE FROM inventory_variant_low_stock_thresholds \
             WHERE tenant_id = $1 AND variant_id = $2",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(|_| InventoryRepositoryError::Storage)?;
        if deleted.rows_affected() != 1 {
            return Err(InventoryRepositoryError::NotFound);
        }
        insert_inventory_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            "inventory.variant_threshold.deleted",
            "variant_stock_threshold",
            variant_id.0,
        )
        .await
        .map_err(|_| InventoryRepositoryError::Storage)?;
        transaction
            .commit()
            .await
            .map_err(|_| InventoryRepositoryError::Storage)
    }

    async fn get_balance(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<StockBalanceSummary, InventoryRepositoryError> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?;
        let exists = variant_exists_on_connection(&mut connection, tenant_id, variant_id)
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?;
        if !exists {
            return Err(InventoryRepositoryError::NotFound);
        }
        let row = sqlx::query(
            "SELECT l.id AS location_id, l.name AS location_name, \
             COALESCE(b.quantity, 0)::bigint AS quantity \
             FROM inventory_locations l \
             LEFT JOIN inventory_stock_balances b \
               ON b.tenant_id = l.tenant_id AND b.location_id = l.id AND b.variant_id = $2 \
             WHERE l.tenant_id = $1",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .fetch_optional(&mut *connection)
        .await
        .map_err(|_| InventoryRepositoryError::Storage)?
        .ok_or(InventoryRepositoryError::Storage)?;

        Ok(StockBalanceSummary {
            variant_id,
            location_id: StockLocationId(row.get("location_id")),
            location_name: row.get("location_name"),
            quantity: row.get("quantity"),
        })
    }

    async fn list_movements(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<StockMovementSummary>, InventoryRepositoryError> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?;
        let exists = variant_exists_on_connection(&mut connection, tenant_id, variant_id)
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?;
        if !exists {
            return Err(InventoryRepositoryError::NotFound);
        }

        let rows = sqlx::query(
            "SELECT id, variant_id, location_id, movement_type, quantity_delta, reason_key, \
             note, balance_after, actor_user_id, \
             to_char(occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
                 AS occurred_at \
             FROM inventory_stock_movements \
             WHERE tenant_id = $1 AND variant_id = $2 \
             ORDER BY movement_sequence DESC LIMIT $3 OFFSET $4",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&mut *connection)
        .await
        .map_err(|_| InventoryRepositoryError::Storage)?;
        rows.into_iter().map(parse_movement_row).collect()
    }

    async fn record_movement(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        actor_user_id: UserId,
        idempotency_key: Uuid,
        movement: StockMovement,
    ) -> Result<RecordedStockMovement, InventoryRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?;
        let recorded = record_variant_movement_on_connection(
            &mut transaction,
            tenant_id,
            variant_id,
            actor_user_id,
            idempotency_key,
            &movement,
        )
        .await?;
        transaction
            .commit()
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?;
        Ok(recorded)
    }
}

/// Movimento de variante dentro da transação do chamador (rota manual e porta de produção):
/// lock da chave → repetição → saldo e valorização → movimento. A repetição com os mesmos dados
/// devolve o movimento original (`replayed`); dados diferentes → `IdempotencyConflict`.
pub(crate) async fn record_variant_movement_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
    actor_user_id: UserId,
    idempotency_key: Uuid,
    movement: &StockMovement,
) -> Result<RecordedStockMovement, InventoryRepositoryError> {
    let idempotency_scope = format!("{}:{idempotency_key}", tenant_id.0);
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(idempotency_scope)
        .execute(&mut *connection)
        .await
        .map_err(|_| InventoryRepositoryError::Storage)?;

    let existing = sqlx::query(
        "SELECT id, variant_id, location_id, movement_type, quantity_delta, reason_key, \
         note, balance_after, actor_user_id, input_unit_cost, value_delta, \
         to_char(occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
             AS occurred_at \
         FROM inventory_stock_movements \
         WHERE tenant_id = $1 AND idempotency_key = $2",
    )
    .bind(tenant_id.0)
    .bind(idempotency_key)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;
    if let Some(row) = existing {
        let cost_matches = EntryCost::matches_recorded(
            movement.entry_cost(),
            row.get("input_unit_cost"),
            row.get("value_delta"),
        );
        let existing = parse_movement_row(row)?;
        if !cost_matches
            || existing.variant_id != variant_id
            || existing.movement_type != movement.movement_type()
            || existing.quantity_delta != movement.quantity_delta()
            || existing.reason != movement.reason()
            || existing.note.as_deref() != movement.note()
        {
            return Err(InventoryRepositoryError::IdempotencyConflict);
        }
        return Ok(RecordedStockMovement {
            movement: existing,
            replayed: true,
        });
    }

    let location_id =
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM inventory_locations WHERE tenant_id = $1")
            .bind(tenant_id.0)
            .fetch_optional(&mut *connection)
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?
            .ok_or(InventoryRepositoryError::Storage)?;

    let variant_exists = variant_exists_on_connection(&mut *connection, tenant_id, variant_id)
        .await
        .map_err(|_| InventoryRepositoryError::Storage)?;
    if !variant_exists {
        return Err(InventoryRepositoryError::NotFound);
    }

    sqlx::query(
        "INSERT INTO inventory_stock_balances \
         (tenant_id, location_id, variant_id, quantity) VALUES ($1, $2, $3, 0) \
         ON CONFLICT (tenant_id, location_id, variant_id) DO NOTHING",
    )
    .bind(tenant_id.0)
    .bind(location_id)
    .bind(variant_id.0)
    .execute(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;

    let item = ValuedItem::Variant(variant_id.0);
    let stored = lock_valuation(&mut *connection, tenant_id, location_id, item)
        .await
        .map_err(|_| InventoryRepositoryError::Storage)?
        .ok_or(InventoryRepositoryError::Storage)?;
    let current_quantity = stored
        .quantity
        .to_i64()
        .ok_or(InventoryRepositoryError::Storage)?;

    let current_balance =
        StockBalance::new(current_quantity).map_err(|_| InventoryRepositoryError::Storage)?;
    let updated_balance = current_balance
        .apply(movement)
        .map_err(|error| match error {
            InventoryError::InsufficientStock => InventoryRepositoryError::InsufficientStock,
            InventoryError::QuantityOverflow => InventoryRepositoryError::QuantityOverflow,
            InventoryError::Validation => InventoryRepositoryError::Storage,
        })?;
    let quantity_delta = Decimal::from(movement.quantity_delta());
    let change = Valuation::new(stored.quantity, stored.cost)
        .and_then(|valuation| {
            valuation.movement(quantity_delta, quantity_delta, movement.entry_cost())
        })
        .map_err(|error| match error {
            ValuationError::Validation | ValuationError::Precision => {
                InventoryRepositoryError::InvalidCost
            }
            ValuationError::NoCost | ValuationError::AlreadyValued | ValuationError::EmptyStock => {
                InventoryRepositoryError::Storage
            }
        })?;
    store_valuation(
        &mut *connection,
        tenant_id,
        location_id,
        item,
        &change.valuation,
    )
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;

    let movement_id = Uuid::new_v4();
    let row = sqlx::query(
        "INSERT INTO inventory_stock_movements \
         (id, tenant_id, location_id, variant_id, movement_type, quantity_delta, \
          reason_key, idempotency_key, note, balance_after, actor_user_id, unit_cost, \
          value_delta, stock_value_after, average_unit_cost_after, input_unit_cost) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16) \
         RETURNING to_char(occurred_at AT TIME ZONE 'UTC', \
             'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS occurred_at",
    )
    .bind(movement_id)
    .bind(tenant_id.0)
    .bind(location_id)
    .bind(variant_id.0)
    .bind(movement.movement_type().key())
    .bind(movement.quantity_delta())
    .bind(movement.reason().key())
    .bind(idempotency_key)
    .bind(movement.note())
    .bind(updated_balance.quantity())
    .bind(actor_user_id.0)
    .bind(change.delta.unit_cost)
    .bind(change.delta.value_delta)
    .bind(change.valuation.stock_value())
    .bind(change.valuation.average_unit_cost())
    .bind(EntryCost::informed_unit_cost(movement.entry_cost()))
    .fetch_one(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;
    if let Some(opening) = change.opening {
        insert_automatic_opening(
            &mut *connection,
            tenant_id,
            location_id,
            item,
            &opening,
            movement_id,
            actor_user_id,
        )
        .await
        .map_err(|_| InventoryRepositoryError::Storage)?;
    }

    update_variant_low_stock_state(&mut *connection, tenant_id, variant_id, movement_id).await?;
    Ok(RecordedStockMovement {
        movement: StockMovementSummary {
            id: StockMovementId(movement_id),
            variant_id,
            location_id: StockLocationId(location_id),
            movement_type: movement.movement_type(),
            quantity_delta: movement.quantity_delta(),
            reason: movement.reason(),
            note: movement.note().map(ToOwned::to_owned),
            balance_after: updated_balance.quantity(),
            actor_user_id,
            occurred_at: row.get("occurred_at"),
        },
        replayed: false,
    })
}

#[async_trait]
impl MaterialStockRepository for PgInventoryRepository {
    async fn list_low_stock_materials(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<super::application::LowStockMaterialSummary>, MaterialStockRepositoryError>
    {
        let rows = sqlx::query(
            "SELECT t.material_id, t.threshold_quantity, \
             COALESCE(SUM(b.quantity), 0)::numeric AS quantity \
             FROM inventory_material_low_stock_thresholds t \
             LEFT JOIN inventory_material_stock_balances b \
               ON b.tenant_id = t.tenant_id AND b.material_id = t.material_id \
             WHERE t.tenant_id = $1 AND t.is_low_stock \
             GROUP BY t.material_id, t.threshold_quantity \
             ORDER BY t.material_id LIMIT $2 OFFSET $3",
        )
        .bind(tenant_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_material_stock_database_error)?;
        Ok(rows
            .into_iter()
            .map(|row| super::application::LowStockMaterialSummary {
                material_id: MaterialId(row.get("material_id")),
                threshold: row.get("threshold_quantity"),
                quantity: row.get("quantity"),
            })
            .collect())
    }

    async fn get_material_threshold(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
    ) -> Result<Option<StockThreshold>, MaterialStockRepositoryError> {
        let quantity = sqlx::query_scalar::<_, Decimal>(
            "SELECT threshold_quantity FROM inventory_material_low_stock_thresholds \
             WHERE tenant_id = $1 AND material_id = $2",
        )
        .bind(tenant_id.0)
        .bind(material_id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_material_stock_database_error)?;
        quantity
            .map(|quantity| {
                StockThreshold::new(quantity, StockItemKind::Material)
                    .map_err(|_| MaterialStockRepositoryError::Storage)
            })
            .transpose()
    }

    async fn set_material_threshold(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        actor_user_id: UserId,
        threshold: StockThreshold,
    ) -> Result<(), MaterialStockRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(map_material_stock_database_error)?;
        let material_is_active =
            lock_material_active_on_connection(&mut transaction, tenant_id, material_id)
                .await
                .map_err(map_material_stock_database_error)?;
        match material_is_active {
            None => return Err(MaterialStockRepositoryError::NotFound),
            Some(false) => return Err(MaterialStockRepositoryError::InactiveMaterial),
            Some(true) => {}
        }

        let inserted = sqlx::query(
            "INSERT INTO inventory_material_low_stock_thresholds \
             (tenant_id, material_id, threshold_quantity) VALUES ($1, $2, $3) \
             ON CONFLICT (tenant_id, material_id) DO NOTHING",
        )
        .bind(tenant_id.0)
        .bind(material_id.0)
        .bind(threshold.quantity())
        .execute(&mut *transaction)
        .await
        .map_err(map_material_stock_database_error)?;
        let created = inserted.rows_affected() == 1;
        let current = sqlx::query(
            "SELECT threshold_quantity, is_low_stock \
             FROM inventory_material_low_stock_thresholds \
             WHERE tenant_id = $1 AND material_id = $2 FOR UPDATE",
        )
        .bind(tenant_id.0)
        .bind(material_id.0)
        .fetch_one(&mut *transaction)
        .await
        .map_err(map_material_stock_database_error)?;
        let old_quantity: Decimal = current.get("threshold_quantity");
        let was_low: bool = current.get("is_low_stock");
        let total: Decimal = sqlx::query_scalar(
            "SELECT COALESCE(SUM(quantity), 0)::numeric \
             FROM inventory_material_stock_balances \
             WHERE tenant_id = $1 AND material_id = $2",
        )
        .bind(tenant_id.0)
        .bind(material_id.0)
        .fetch_one(&mut *transaction)
        .await
        .map_err(map_material_stock_database_error)?;
        let is_low = total <= threshold.quantity();
        if created || old_quantity != threshold.quantity() || was_low != is_low {
            sqlx::query(
                "UPDATE inventory_material_low_stock_thresholds \
                 SET threshold_quantity = $3, is_low_stock = $4, updated_at = now() \
                 WHERE tenant_id = $1 AND material_id = $2",
            )
            .bind(tenant_id.0)
            .bind(material_id.0)
            .bind(threshold.quantity())
            .bind(is_low)
            .execute(&mut *transaction)
            .await
            .map_err(map_material_stock_database_error)?;
            if created || old_quantity != threshold.quantity() {
                insert_inventory_audit_on_connection(
                    &mut transaction,
                    tenant_id,
                    actor_user_id,
                    "inventory.material_threshold.updated",
                    "material_stock_threshold",
                    material_id.0,
                )
                .await
                .map_err(|_| MaterialStockRepositoryError::Storage)?;
            }
        }
        if is_low && !was_low {
            let event_id = Uuid::new_v4();
            emit_low_stock_event(
                &mut transaction,
                tenant_id,
                NotificationResource::Material(material_id.0),
                &format!(
                    "inventory.low_stock:material:{}:threshold:{event_id}",
                    material_id.0
                ),
                total,
                threshold.quantity(),
            )
            .await
            .map_err(|_| MaterialStockRepositoryError::Storage)?;
        }
        transaction
            .commit()
            .await
            .map_err(map_material_stock_database_error)
    }

    async fn delete_material_threshold(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        actor_user_id: UserId,
    ) -> Result<(), MaterialStockRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(map_material_stock_database_error)?;
        let deleted = sqlx::query(
            "DELETE FROM inventory_material_low_stock_thresholds \
             WHERE tenant_id = $1 AND material_id = $2",
        )
        .bind(tenant_id.0)
        .bind(material_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_material_stock_database_error)?;
        if deleted.rows_affected() != 1 {
            return Err(MaterialStockRepositoryError::NotFound);
        }
        insert_inventory_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            "inventory.material_threshold.deleted",
            "material_stock_threshold",
            material_id.0,
        )
        .await
        .map_err(map_material_stock_database_error)?;
        transaction
            .commit()
            .await
            .map_err(map_material_stock_database_error)
    }

    async fn get_material_balance(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        base_unit: UnitOfMeasure,
    ) -> Result<MaterialStockBalanceSummary, MaterialStockRepositoryError> {
        let row = sqlx::query(
            "SELECT l.id AS location_id, l.name AS location_name, \
             COALESCE(b.quantity, 0) AS quantity \
             FROM inventory_locations l \
             LEFT JOIN inventory_material_stock_balances b \
               ON b.tenant_id = l.tenant_id AND b.location_id = l.id AND b.material_id = $2 \
             WHERE l.tenant_id = $1",
        )
        .bind(tenant_id.0)
        .bind(material_id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_material_stock_database_error)?
        .ok_or(MaterialStockRepositoryError::Storage)?;
        Ok(MaterialStockBalanceSummary {
            material_id,
            location_id: StockLocationId(row.get("location_id")),
            location_name: row.get("location_name"),
            quantity: row.get("quantity"),
            unit: base_unit,
        })
    }

    async fn list_material_movements(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        base_unit: UnitOfMeasure,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MaterialStockMovementSummary>, MaterialStockRepositoryError> {
        let rows = sqlx::query(
            "SELECT id, material_id, location_id, movement_type, quantity_delta, input_quantity, unit_code, \
             reason_key, note, balance_after, actor_user_id, \
             to_char(occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
                 AS occurred_at \
             FROM inventory_material_stock_movements \
             WHERE tenant_id = $1 AND material_id = $2 \
             ORDER BY movement_sequence DESC LIMIT $3 OFFSET $4",
        )
        .bind(tenant_id.0)
        .bind(material_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_material_stock_database_error)?;
        rows.into_iter()
            .map(|row| parse_material_movement_row(row, base_unit))
            .collect()
    }

    async fn record_material_movement(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        actor_user_id: UserId,
        idempotency_key: Uuid,
        movement: MaterialStockMovement,
    ) -> Result<RecordedMaterialStockMovement, MaterialStockRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(map_material_stock_database_error)?;
        let recorded = record_material_movement_on_connection(
            &mut transaction,
            tenant_id,
            material_id,
            actor_user_id,
            idempotency_key,
            &movement,
        )
        .await?;
        transaction
            .commit()
            .await
            .map_err(map_material_stock_database_error)?;
        Ok(recorded)
    }
}

pub(super) async fn insert_inventory_audit_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor_user_id: UserId,
    action: &str,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), sqlx::Error> {
    record_audit_event_on_connection(
        connection,
        tenant_id,
        actor_user_id,
        action,
        entity_type,
        entity_id,
    )
    .await
}

async fn emit_low_stock_event(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    resource: NotificationResource,
    event_key: &str,
    quantity: Decimal,
    threshold: Decimal,
) -> Result<(), NotificationEventWriteError> {
    record_event_on_connection(
        connection,
        tenant_id,
        event_key,
        NotificationEventType::LowStock,
        resource,
        "Low stock",
        &format!("Current stock is {quantity}; the configured threshold is {threshold}."),
    )
    .await
}

async fn update_variant_low_stock_state(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
    movement_id: Uuid,
) -> Result<(), InventoryRepositoryError> {
    let threshold = sqlx::query(
        "SELECT threshold_quantity, is_low_stock \
         FROM inventory_variant_low_stock_thresholds \
         WHERE tenant_id = $1 AND variant_id = $2 FOR UPDATE",
    )
    .bind(tenant_id.0)
    .bind(variant_id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;
    let Some(threshold) = threshold else {
        return Ok(());
    };
    let threshold_quantity: i64 = threshold.get("threshold_quantity");
    let was_low: bool = threshold.get("is_low_stock");
    let total: Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(quantity), 0)::numeric FROM inventory_stock_balances \
         WHERE tenant_id = $1 AND variant_id = $2",
    )
    .bind(tenant_id.0)
    .bind(variant_id.0)
    .fetch_one(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;
    let threshold_quantity_decimal = Decimal::from(threshold_quantity);
    let is_low = total <= threshold_quantity_decimal;
    if is_low == was_low {
        return Ok(());
    }

    sqlx::query(
        "UPDATE inventory_variant_low_stock_thresholds SET is_low_stock = $3, updated_at = now() \
         WHERE tenant_id = $1 AND variant_id = $2",
    )
    .bind(tenant_id.0)
    .bind(variant_id.0)
    .bind(is_low)
    .execute(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;
    if is_low {
        emit_low_stock_event(
            connection,
            tenant_id,
            NotificationResource::Variant(variant_id.0),
            &format!(
                "inventory.low_stock:variant:{}:movement:{movement_id}",
                variant_id.0
            ),
            total,
            threshold_quantity_decimal,
        )
        .await
        .map_err(|_| InventoryRepositoryError::Storage)?;
    }
    Ok(())
}

async fn update_material_low_stock_state(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    material_id: MaterialId,
    movement_id: Uuid,
) -> Result<(), MaterialStockRepositoryError> {
    let threshold = sqlx::query(
        "SELECT threshold_quantity, is_low_stock \
         FROM inventory_material_low_stock_thresholds \
         WHERE tenant_id = $1 AND material_id = $2 FOR UPDATE",
    )
    .bind(tenant_id.0)
    .bind(material_id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_material_stock_database_error)?;
    let Some(threshold) = threshold else {
        return Ok(());
    };
    let threshold_quantity: Decimal = threshold.get("threshold_quantity");
    let was_low: bool = threshold.get("is_low_stock");
    let total: Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(quantity), 0)::numeric \
         FROM inventory_material_stock_balances \
         WHERE tenant_id = $1 AND material_id = $2",
    )
    .bind(tenant_id.0)
    .bind(material_id.0)
    .fetch_one(&mut *connection)
    .await
    .map_err(map_material_stock_database_error)?;
    let is_low = total <= threshold_quantity;
    if is_low == was_low {
        return Ok(());
    }

    sqlx::query(
        "UPDATE inventory_material_low_stock_thresholds \
         SET is_low_stock = $3, updated_at = now() \
         WHERE tenant_id = $1 AND material_id = $2",
    )
    .bind(tenant_id.0)
    .bind(material_id.0)
    .bind(is_low)
    .execute(&mut *connection)
    .await
    .map_err(map_material_stock_database_error)?;
    if is_low {
        emit_low_stock_event(
            connection,
            tenant_id,
            NotificationResource::Material(material_id.0),
            &format!(
                "inventory.low_stock:material:{}:movement:{movement_id}",
                material_id.0
            ),
            total,
            threshold_quantity,
        )
        .await
        .map_err(|_| MaterialStockRepositoryError::Storage)?;
    }
    Ok(())
}

/// Recusas das portas de acabado por produção (Ciclo 22, research R6).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProductionOutputStockError {
    /// A variante não existe na loja.
    NotFound,
    /// O saldo de acabado não cobre a saída do estorno.
    Insufficient,
    /// Quantidade, valor ou chave inválidos, ou falha de armazenamento.
    Storage,
}

fn production_output_error(error: InventoryRepositoryError) -> ProductionOutputStockError {
    match error {
        InventoryRepositoryError::NotFound => ProductionOutputStockError::NotFound,
        InventoryRepositoryError::InsufficientStock => ProductionOutputStockError::Insufficient,
        _ => ProductionOutputStockError::Storage,
    }
}

/// Entrada de acabado de uma entrega de produção (`production_output`), valorizada por
/// `round2(quantidade × custo padrão unitário)` metade-para-o-par (ADR-018). A variante só
/// precisa existir: arquivada é aceita, porque a ordem foi liberada com ela ativa. Devolve o id
/// do movimento.
pub(crate) async fn record_production_output_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
    actor_user_id: UserId,
    idempotency_key: Uuid,
    quantity: u32,
    unit_cost: Decimal,
) -> Result<Uuid, ProductionOutputStockError> {
    let value = Decimal::from(quantity)
        .checked_mul(unit_cost)
        .ok_or(ProductionOutputStockError::Storage)?
        .round_dp_with_strategy(2, rust_decimal::RoundingStrategy::MidpointNearestEven);
    let movement = StockMovement::new(
        StockMovementType::Inbound,
        i64::from(quantity),
        StockMovementReason::ProductionOutput,
        None,
    )
    .and_then(|movement| movement.with_entry_cost(EntryCost::Value(value)))
    .map_err(|_| ProductionOutputStockError::Storage)?;
    record_variant_movement_on_connection(
        connection,
        tenant_id,
        variant_id,
        actor_user_id,
        idempotency_key,
        &movement,
    )
    .await
    .map(|recorded| recorded.movement.id.0)
    .map_err(production_output_error)
}

/// Saída de acabado do estorno de uma entrega (`production_output_reversal`), valorizada pelo
/// custo médio vigente (regra de saída do ADR-018, decisão D2). Saldo insuficiente →
/// `Insufficient`. Devolve o id do movimento.
pub(crate) async fn reverse_production_output_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
    actor_user_id: UserId,
    idempotency_key: Uuid,
    quantity: u32,
) -> Result<Uuid, ProductionOutputStockError> {
    let movement = StockMovement::new(
        StockMovementType::Outbound,
        i64::from(quantity),
        StockMovementReason::ProductionOutputReversal,
        None,
    )
    .map_err(|_| ProductionOutputStockError::Storage)?;
    record_variant_movement_on_connection(
        connection,
        tenant_id,
        variant_id,
        actor_user_id,
        idempotency_key,
        &movement,
    )
    .await
    .map(|recorded| recorded.movement.id.0)
    .map_err(production_output_error)
}

pub(crate) async fn record_material_movement_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    material_id: MaterialId,
    actor_user_id: UserId,
    idempotency_key: Uuid,
    movement: &MaterialStockMovement,
) -> Result<RecordedMaterialStockMovement, MaterialStockRepositoryError> {
    let idempotency_scope = format!("{}:material:{idempotency_key}", tenant_id.0);
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(idempotency_scope)
        .execute(&mut *connection)
        .await
        .map_err(map_material_stock_database_error)?;

    let existing = sqlx::query(
        "SELECT id, material_id, location_id, movement_type, quantity_delta, input_quantity, unit_code, \
         reason_key, note, balance_after, actor_user_id, input_unit_cost, value_delta, \
         to_char(occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
             AS occurred_at \
         FROM inventory_material_stock_movements \
         WHERE tenant_id = $1 AND idempotency_key = $2",
    )
    .bind(tenant_id.0)
    .bind(idempotency_key)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_material_stock_database_error)?;
    if let Some(row) = existing {
        let cost_matches = EntryCost::matches_recorded(
            movement.entry_cost(),
            row.get("input_unit_cost"),
            row.get("value_delta"),
        );
        let existing = parse_material_movement_row(row, movement.base_unit())?;
        if !cost_matches
            || existing.material_id != material_id
            || existing.movement_type != movement.movement_type()
            || existing.quantity_delta != movement.quantity_delta()
            || existing.input_quantity != movement.input_quantity()
            || existing.input_unit != movement.input_unit()
            || existing.reason != movement.reason()
            || existing.note.as_deref() != movement.note()
        {
            return Err(MaterialStockRepositoryError::IdempotencyConflict);
        }
        return Ok(RecordedMaterialStockMovement {
            movement: existing,
            replayed: true,
        });
    }

    match lock_material_active_on_connection(connection, tenant_id, material_id)
        .await
        .map_err(map_material_stock_database_error)?
    {
        None => return Err(MaterialStockRepositoryError::NotFound),
        Some(false) => return Err(MaterialStockRepositoryError::InactiveMaterial),
        Some(true) => {}
    }

    let location_id =
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM inventory_locations WHERE tenant_id = $1")
            .bind(tenant_id.0)
            .fetch_optional(&mut *connection)
            .await
            .map_err(map_material_stock_database_error)?
            .ok_or(MaterialStockRepositoryError::Storage)?;

    sqlx::query(
        "INSERT INTO inventory_material_stock_balances \
         (tenant_id, location_id, material_id, quantity) VALUES ($1, $2, $3, 0) \
         ON CONFLICT (tenant_id, location_id, material_id) DO NOTHING",
    )
    .bind(tenant_id.0)
    .bind(location_id)
    .bind(material_id.0)
    .execute(&mut *connection)
    .await
    .map_err(map_material_stock_database_error)?;

    let item = ValuedItem::Material(material_id.0);
    let stored = lock_valuation(connection, tenant_id, location_id, item)
        .await
        .map_err(map_material_stock_database_error)?
        .ok_or(MaterialStockRepositoryError::Storage)?;
    let updated_balance = MaterialStockBalance::new(stored.quantity)
        .and_then(|balance| balance.apply(movement))
        .map_err(map_material_stock_error)?;
    let change = Valuation::new(stored.quantity, stored.cost)
        .and_then(|valuation| {
            valuation.movement(
                movement.quantity_delta(),
                movement.input_quantity(),
                movement.entry_cost(),
            )
        })
        .map_err(|error| match error {
            ValuationError::Validation | ValuationError::Precision => {
                MaterialStockRepositoryError::InvalidCost
            }
            ValuationError::NoCost | ValuationError::AlreadyValued | ValuationError::EmptyStock => {
                MaterialStockRepositoryError::Storage
            }
        })?;
    store_valuation(connection, tenant_id, location_id, item, &change.valuation)
        .await
        .map_err(map_material_stock_database_error)?;

    let movement_id = Uuid::new_v4();
    let row = sqlx::query(
        "INSERT INTO inventory_material_stock_movements \
         (id, tenant_id, location_id, material_id, movement_type, quantity_delta, \
          input_quantity, unit_code, reason_key, idempotency_key, note, balance_after, \
          actor_user_id, unit_cost, value_delta, stock_value_after, average_unit_cost_after, \
          input_unit_cost) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
                 $18) \
         RETURNING to_char(occurred_at AT TIME ZONE 'UTC', \
             'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS occurred_at",
    )
    .bind(movement_id)
    .bind(tenant_id.0)
    .bind(location_id)
    .bind(material_id.0)
    .bind(movement.movement_type().key())
    .bind(movement.quantity_delta())
    .bind(movement.input_quantity())
    .bind(movement.input_unit().code())
    .bind(movement.reason().key())
    .bind(idempotency_key)
    .bind(movement.note())
    .bind(updated_balance.quantity())
    .bind(actor_user_id.0)
    .bind(change.delta.unit_cost)
    .bind(change.delta.value_delta)
    .bind(change.valuation.stock_value())
    .bind(change.valuation.average_unit_cost())
    .bind(EntryCost::informed_unit_cost(movement.entry_cost()))
    .fetch_one(&mut *connection)
    .await
    .map_err(map_material_stock_database_error)?;
    if let Some(opening) = change.opening {
        insert_automatic_opening(
            connection,
            tenant_id,
            location_id,
            item,
            &opening,
            movement_id,
            actor_user_id,
        )
        .await
        .map_err(map_material_stock_database_error)?;
    }

    update_material_low_stock_state(connection, tenant_id, material_id, movement_id).await?;
    Ok(RecordedMaterialStockMovement {
        movement: MaterialStockMovementSummary {
            id: MaterialStockMovementId(movement_id),
            material_id,
            location_id: StockLocationId(location_id),
            movement_type: movement.movement_type(),
            quantity_delta: movement.quantity_delta(),
            input_quantity: movement.input_quantity(),
            input_unit: movement.input_unit(),
            base_unit: movement.base_unit(),
            reason: movement.reason(),
            note: movement.note().map(ToOwned::to_owned),
            balance_after: updated_balance.quantity(),
            actor_user_id,
            occurred_at: row.get("occurred_at"),
        },
        replayed: false,
    })
}

fn parse_movement_row(
    row: sqlx::postgres::PgRow,
) -> Result<StockMovementSummary, InventoryRepositoryError> {
    let movement_type = match row.get::<String, _>("movement_type").as_str() {
        "inbound" => StockMovementType::Inbound,
        "outbound" => StockMovementType::Outbound,
        "adjustment" => StockMovementType::Adjustment,
        _ => return Err(InventoryRepositoryError::Storage),
    };
    let reason = match row.get::<String, _>("reason_key").as_str() {
        "opening_stock" => StockMovementReason::OpeningStock,
        "inventory_count" => StockMovementReason::InventoryCount,
        "damage" => StockMovementReason::Damage,
        "loss" => StockMovementReason::Loss,
        "internal_use" => StockMovementReason::InternalUse,
        "return" => StockMovementReason::Return,
        "other" => StockMovementReason::Other,
        "production_output" => StockMovementReason::ProductionOutput,
        "production_output_reversal" => StockMovementReason::ProductionOutputReversal,
        _ => return Err(InventoryRepositoryError::Storage),
    };

    Ok(StockMovementSummary {
        id: StockMovementId(row.get("id")),
        variant_id: VariantId(row.get("variant_id")),
        location_id: StockLocationId(row.get("location_id")),
        movement_type,
        quantity_delta: row.get("quantity_delta"),
        reason,
        note: row.get("note"),
        balance_after: row.get("balance_after"),
        actor_user_id: UserId(row.get("actor_user_id")),
        occurred_at: row.get("occurred_at"),
    })
}

fn parse_material_movement_row(
    row: PgRow,
    base_unit: UnitOfMeasure,
) -> Result<MaterialStockMovementSummary, MaterialStockRepositoryError> {
    let movement_type = match row.get::<String, _>("movement_type").as_str() {
        "inbound" => MaterialStockMovementType::Inbound,
        "outbound" => MaterialStockMovementType::Outbound,
        "adjustment" => MaterialStockMovementType::Adjustment,
        _ => return Err(MaterialStockRepositoryError::Storage),
    };
    let reason = match row.get::<String, _>("reason_key").as_str() {
        "opening_stock" => MaterialStockMovementReason::OpeningStock,
        "inventory_count" => MaterialStockMovementReason::InventoryCount,
        "damage" => MaterialStockMovementReason::Damage,
        "loss" => MaterialStockMovementReason::Loss,
        "internal_use" => MaterialStockMovementReason::InternalUse,
        "return" => MaterialStockMovementReason::Return,
        "other" => MaterialStockMovementReason::Other,
        "purchase_receipt" => MaterialStockMovementReason::PurchaseReceipt,
        "production_consumption" => MaterialStockMovementReason::ProductionConsumption,
        "production_loss" => MaterialStockMovementReason::ProductionLoss,
        "production_return" => MaterialStockMovementReason::ProductionReturn,
        _ => return Err(MaterialStockRepositoryError::Storage),
    };
    let input_unit = UnitOfMeasure::from_code(&row.get::<String, _>("unit_code"))
        .ok_or(MaterialStockRepositoryError::Storage)?;
    Ok(MaterialStockMovementSummary {
        id: MaterialStockMovementId(row.get("id")),
        material_id: MaterialId(row.get("material_id")),
        location_id: StockLocationId(row.get("location_id")),
        movement_type,
        quantity_delta: row.get("quantity_delta"),
        input_quantity: row.get("input_quantity"),
        input_unit,
        base_unit,
        reason,
        note: row.get("note"),
        balance_after: row.get("balance_after"),
        actor_user_id: UserId(row.get("actor_user_id")),
        occurred_at: row.get("occurred_at"),
    })
}

fn map_material_stock_error(error: MaterialStockError) -> MaterialStockRepositoryError {
    match error {
        MaterialStockError::InsufficientStock => MaterialStockRepositoryError::InsufficientStock,
        MaterialStockError::QuantityOverflow => MaterialStockRepositoryError::QuantityOverflow,
        MaterialStockError::Validation | MaterialStockError::Precision => {
            MaterialStockRepositoryError::Storage
        }
    }
}

fn map_material_stock_database_error(error: sqlx::Error) -> MaterialStockRepositoryError {
    match error
        .as_database_error()
        .and_then(|database_error| database_error.code())
        .as_deref()
    {
        Some("23503") => MaterialStockRepositoryError::NotFound,
        Some("23505") => MaterialStockRepositoryError::IdempotencyConflict,
        _ => MaterialStockRepositoryError::Storage,
    }
}
