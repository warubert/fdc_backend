use super::{
    InventoryError, StockBalance, StockBalanceSummary, StockItemKind, StockLocationId,
    StockMovement, StockMovementId, StockMovementReason, StockMovementSummary, StockMovementType,
    StockThreshold,
    application::{
        FulfillmentError, InventoryRepository, InventoryRepositoryError, MaterialStockRepository,
        MaterialStockRepositoryError, RecordedMaterialStockMovement, RecordedStockMovement,
        RecordedStockSet, ReleaseReason, ReservationError, SetVariantStock,
    },
    material_stock::{
        MaterialStockBalance, MaterialStockBalanceSummary, MaterialStockError,
        MaterialStockMovement, MaterialStockMovementId, MaterialStockMovementReason,
        MaterialStockMovementSummary, MaterialStockMovementType,
    },
};
use crate::{
    catalog::{
        VariantId,
        application::{CatalogRepositoryError, VariantStockReader},
        infrastructure::variant_exists_on_connection,
    },
    identity::{TenantId, UserId, infrastructure::record_audit_event_on_connection},
    materials::{MaterialId, UnitOfMeasure, infrastructure::lock_material_active_on_connection},
    notifications::{
        NotificationEventType, NotificationResource,
        infrastructure::{NotificationEventWriteError, record_event_on_connection},
    },
    sales::application::{StockSufficiencyReader, StockUnavailable},
    storefront::application::{AvailabilityUnavailable, VariantAvailabilityReader},
};
use async_trait::async_trait;
use rust_decimal::{Decimal, prelude::ToPrimitive};
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use std::collections::{HashMap, HashSet};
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

/// Porta do Catalog para o saldo das variantes listadas (ADR-027, ciclo R4): o SQL de saldo
/// fica no Inventory.
#[async_trait]
impl VariantStockReader for PgInventoryRepository {
    async fn stock_quantities(
        &self,
        tenant_id: TenantId,
        variant_ids: &[VariantId],
    ) -> Result<HashMap<VariantId, i64>, CatalogRepositoryError> {
        if variant_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let ids = variant_ids.iter().map(|id| id.0).collect::<Vec<_>>();
        let rows = sqlx::query(
            "SELECT variant_id, SUM(quantity)::bigint AS quantity FROM inventory_stock_balances \
             WHERE tenant_id = $1 AND variant_id = ANY($2) GROUP BY variant_id",
        )
        .bind(tenant_id.0)
        .bind(ids)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| CatalogRepositoryError::Storage)?;
        Ok(rows
            .into_iter()
            .map(|row| (VariantId(row.get("variant_id")), row.get("quantity")))
            .collect())
    }
}

/// Porta da vitrine (ADR-030): só as variantes com saldo, sem expor quantidades.
#[async_trait]
impl VariantAvailabilityReader for PgInventoryRepository {
    async fn purchasable_variants(
        &self,
        tenant_id: TenantId,
        variant_ids: &[Uuid],
        now_unix: i64,
    ) -> Result<HashSet<Uuid>, AvailabilityUnavailable> {
        // O mesmo predicado de reserva ativa do carrinho e do checkout (ADR-036).
        sqlx::query_scalar(
            "SELECT b.variant_id FROM inventory_stock_balances b \
             WHERE b.tenant_id = $1 AND b.variant_id = ANY($2) \
             GROUP BY b.variant_id HAVING SUM(b.quantity) - COALESCE(( \
               SELECT SUM(s.quantity) FROM inventory_stock_reservations s \
               WHERE s.tenant_id = $1 AND s.variant_id = b.variant_id \
               AND s.released_at IS NULL \
               AND (s.expires_at IS NULL OR s.expires_at > to_timestamp($3))), 0) > 0",
        )
        .bind(tenant_id.0)
        .bind(variant_ids)
        .bind(now_unix)
        .fetch_all(&self.pool)
        .await
        .map(|ids| ids.into_iter().collect())
        .map_err(|_| AvailabilityUnavailable)
    }
}

/// Porta do carrinho (ADR-032): uma consulta, só sim ou não por variante.
#[async_trait]
impl StockSufficiencyReader for PgInventoryRepository {
    async fn sufficient_variants(
        &self,
        tenant_id: TenantId,
        lines: &[(Uuid, u32)],
        now_unix: i64,
    ) -> Result<HashSet<Uuid>, StockUnavailable> {
        let (variant_ids, quantities): (Vec<Uuid>, Vec<i64>) = lines
            .iter()
            .map(|(variant, quantity)| (*variant, i64::from(*quantity)))
            .unzip();
        sqlx::query_scalar(
            "SELECT r.variant_id FROM unnest($2::uuid[], $3::bigint[]) \
             AS r (variant_id, quantity) \
             JOIN inventory_stock_balances b \
               ON b.tenant_id = $1 AND b.variant_id = r.variant_id \
             GROUP BY r.variant_id, r.quantity HAVING SUM(b.quantity) - COALESCE(( \
               SELECT SUM(s.quantity) FROM inventory_stock_reservations s \
               WHERE s.tenant_id = $1 AND s.variant_id = r.variant_id \
               AND s.released_at IS NULL \
               AND (s.expires_at IS NULL OR s.expires_at > to_timestamp($4))), 0) \
             >= r.quantity",
        )
        .bind(tenant_id.0)
        .bind(variant_ids)
        .bind(quantities)
        .bind(now_unix)
        .fetch_all(&self.pool)
        .await
        .map(|ids| ids.into_iter().collect())
        .map_err(|_| StockUnavailable)
    }
}

/// Reserva cada item na transação do chamador (o checkout), ou nenhum (ADR-034). Trava os
/// saldos em ordem de variante e local, o mesmo ponto de serialização dos ajustes; o
/// disponível é o saldo menos as reservas ativas em `now_unix`. Exige `READ COMMITTED`.
pub async fn reserve_variants_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    reference_id: Uuid,
    items: &[(Uuid, u32)],
    expires_at_unix: i64,
    now_unix: i64,
) -> Result<(), ReservationError> {
    let storage = |_| ReservationError::Storage;
    let variant_ids: Vec<Uuid> = items.iter().map(|(variant, _)| *variant).collect();
    let quantities = items
        .iter()
        .map(|(_, quantity)| i32::try_from(*quantity))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| ReservationError::Storage)?;
    let balances: Vec<(Uuid, Decimal)> = sqlx::query_as(
        "SELECT variant_id, quantity::numeric FROM inventory_stock_balances \
         WHERE tenant_id = $1 AND variant_id = ANY($2) \
         ORDER BY variant_id, location_id FOR UPDATE",
    )
    .bind(tenant_id.0)
    .bind(&variant_ids)
    .fetch_all(&mut *connection)
    .await
    .map_err(storage)?;
    // Lida depois do lock: enxerga as reservas de quem o segurava.
    let reserved: HashMap<Uuid, Decimal> = sqlx::query_as::<_, (Uuid, Decimal)>(
        "SELECT variant_id, SUM(quantity)::numeric FROM inventory_stock_reservations \
         WHERE tenant_id = $1 AND variant_id = ANY($2) AND released_at IS NULL \
         AND (expires_at IS NULL OR expires_at > to_timestamp($3)) GROUP BY variant_id",
    )
    .bind(tenant_id.0)
    .bind(&variant_ids)
    .bind(now_unix)
    .fetch_all(&mut *connection)
    .await
    .map_err(storage)?
    .into_iter()
    .collect();
    let mut available: HashMap<Uuid, Decimal> = HashMap::new();
    for (variant, quantity) in balances {
        *available.entry(variant).or_default() += quantity;
    }
    let missing: Vec<Uuid> = items
        .iter()
        .filter(|(variant, quantity)| {
            let free = available.get(variant).copied().unwrap_or_default()
                - reserved.get(variant).copied().unwrap_or_default();
            free < Decimal::from(*quantity)
        })
        .map(|(variant, _)| *variant)
        .collect();
    if !missing.is_empty() {
        return Err(ReservationError::Unavailable(missing));
    }
    let ids: Vec<Uuid> = items.iter().map(|_| Uuid::new_v4()).collect();
    sqlx::query(
        "INSERT INTO inventory_stock_reservations \
         (id, tenant_id, variant_id, reference_type, reference_id, quantity, created_at, \
          expires_at) \
         SELECT r.id, $1, r.variant_id, 'sales_order', $2, r.quantity, to_timestamp($6), \
                to_timestamp($7) \
         FROM unnest($3::uuid[], $4::uuid[], $5::integer[]) AS r (id, variant_id, quantity)",
    )
    .bind(tenant_id.0)
    .bind(reference_id)
    .bind(ids)
    .bind(variant_ids)
    .bind(quantities)
    .bind(now_unix)
    .bind(expires_at_unix)
    .execute(connection)
    .await
    .map_err(storage)?;
    Ok(())
}

/// Libera as reservas ainda não liberadas do pedido; repetir não muda nada.
pub async fn release_reservations_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    reference_id: Uuid,
    reason: ReleaseReason,
    now_unix: i64,
) -> Result<u64, ReservationError> {
    sqlx::query(
        "UPDATE inventory_stock_reservations \
         SET released_at = to_timestamp($4), release_reason = $3 \
         WHERE tenant_id = $1 AND reference_type = 'sales_order' AND reference_id = $2 \
         AND released_at IS NULL",
    )
    .bind(tenant_id.0)
    .bind(reference_id)
    .bind(reason.key())
    .bind(now_unix)
    .execute(connection)
    .await
    .map(|result| result.rows_affected())
    .map_err(|_| ReservationError::Storage)
}

/// Reserva do pedido confirmado deixa de ter prazo (ADR-035).
pub async fn hold_reservations_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    reference_id: Uuid,
) -> Result<(), ReservationError> {
    sqlx::query(
        "UPDATE inventory_stock_reservations SET expires_at = NULL \
         WHERE tenant_id = $1 AND reference_type = 'sales_order' AND reference_id = $2 \
         AND released_at IS NULL",
    )
    .bind(tenant_id.0)
    .bind(reference_id)
    .execute(connection)
    .await
    .map(|_| ())
    .map_err(|_| ReservationError::Storage)
}

/// Baixa física do pedido na transação do chamador: trava e confere todos os saldos antes de
/// gravar um movimento de venda por item, e encerra as reservas. Falta de qualquer item recusa
/// tudo. Itens de variante apagada não chegam aqui: não há saldo a baixar.
pub async fn fulfill_order_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
    actor_user_id: UserId,
    items: &[(Uuid, u32)],
    now_unix: i64,
) -> Result<(), FulfillmentError> {
    let storage = |_| FulfillmentError::Storage;
    let mut items = items.to_vec();
    // Mesma ordem de travas do checkout.
    items.sort_unstable();
    let variant_ids: Vec<Uuid> = items.iter().map(|(variant, _)| *variant).collect();
    let balances: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT variant_id, quantity FROM inventory_stock_balances \
         WHERE tenant_id = $1 AND variant_id = ANY($2) \
         ORDER BY variant_id, location_id FOR UPDATE",
    )
    .bind(tenant_id.0)
    .bind(&variant_ids)
    .fetch_all(&mut *connection)
    .await
    .map_err(storage)?;
    let balances: HashMap<Uuid, i64> = balances.into_iter().collect();
    if items.iter().any(|(variant, quantity)| {
        balances.get(variant).copied().unwrap_or_default() < i64::from(*quantity)
    }) {
        return Err(FulfillmentError::InsufficientStock);
    }
    for (variant, quantity) in items {
        let movement = StockMovement::new(
            StockMovementType::Outbound,
            i64::from(quantity),
            StockMovementReason::Sale,
            None,
        )
        .map_err(|_| FulfillmentError::Storage)?;
        insert_variant_movement_on_connection(
            &mut *connection,
            tenant_id,
            VariantId(variant),
            actor_user_id,
            Uuid::new_v4(),
            &movement,
            Some(order_id),
        )
        .await
        .map_err(|error| match error {
            InventoryRepositoryError::InsufficientStock => FulfillmentError::InsufficientStock,
            _ => FulfillmentError::Storage,
        })?;
    }
    release_reservations_on_connection(
        connection,
        tenant_id,
        order_id,
        ReleaseReason::Fulfilled,
        now_unix,
    )
    .await
    .map_err(|_| FulfillmentError::Storage)?;
    Ok(())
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
             note, balance_after, actor_user_id, reference_id, \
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

    async fn set_variant_stock(
        &self,
        tenant_id: TenantId,
        actor_user_id: UserId,
        command: SetVariantStock,
    ) -> Result<RecordedStockSet, InventoryRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?;
        let recorded =
            set_variant_stock_on_connection(&mut transaction, tenant_id, actor_user_id, &command)
                .await?;
        transaction
            .commit()
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?;
        Ok(recorded)
    }
}

const VARIANT_MOVEMENT_COLUMNS: &str = "id, variant_id, location_id, movement_type, \
     quantity_delta, reason_key, note, balance_after, actor_user_id, reference_id, \
     to_char(occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS occurred_at";

async fn lock_variant_idempotency_key(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    idempotency_key: Uuid,
) -> Result<(), InventoryRepositoryError> {
    let idempotency_scope = format!("{}:{idempotency_key}", tenant_id.0);
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(idempotency_scope)
        .execute(&mut *connection)
        .await
        .map_err(|_| InventoryRepositoryError::Storage)?;
    Ok(())
}

async fn stock_set_request_exists(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    idempotency_key: Uuid,
) -> Result<bool, InventoryRepositoryError> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM inventory_stock_set_requests \
         WHERE tenant_id = $1 AND idempotency_key = $2)",
    )
    .bind(tenant_id.0)
    .bind(idempotency_key)
    .fetch_one(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)
}

/// Definição do estoque da variante (ADR-027, ciclo R4) na transação do chamador: lock da chave →
/// repetição pelo registro do pedido → saldo bloqueado → ajuste com a diferença → registro.
/// A chave é compartilhada com os movimentos manuais: usada por um movimento, gera conflito.
async fn set_variant_stock_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor_user_id: UserId,
    command: &SetVariantStock,
) -> Result<RecordedStockSet, InventoryRepositoryError> {
    lock_variant_idempotency_key(&mut *connection, tenant_id, command.idempotency_key).await?;
    let note = command
        .note
        .as_deref()
        .map(str::trim)
        .filter(|note| !note.is_empty());

    let existing = sqlx::query(
        "SELECT variant_id, target_quantity, previous_quantity, note, movement_id \
         FROM inventory_stock_set_requests WHERE tenant_id = $1 AND idempotency_key = $2",
    )
    .bind(tenant_id.0)
    .bind(command.idempotency_key)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;
    if let Some(row) = existing {
        if VariantId(row.get("variant_id")) != command.variant_id
            || row.get::<i64, _>("target_quantity") != command.quantity
            || row.get::<Option<String>, _>("note").as_deref() != note
        {
            return Err(InventoryRepositoryError::IdempotencyConflict);
        }
        let movement = match row.get::<Option<Uuid>, _>("movement_id") {
            Some(movement_id) => {
                let row = sqlx::query(sqlx::AssertSqlSafe(format!(
                    "SELECT {VARIANT_MOVEMENT_COLUMNS} FROM inventory_stock_movements \
                     WHERE tenant_id = $1 AND id = $2"
                )))
                .bind(tenant_id.0)
                .bind(movement_id)
                .fetch_one(&mut *connection)
                .await
                .map_err(|_| InventoryRepositoryError::Storage)?;
                Some(parse_movement_row(row)?)
            }
            None => None,
        };
        return Ok(RecordedStockSet {
            variant_id: command.variant_id,
            previous_quantity: row.get("previous_quantity"),
            quantity: command.quantity,
            movement,
            replayed: true,
        });
    }
    let key_used_by_movement: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM inventory_stock_movements \
         WHERE tenant_id = $1 AND idempotency_key = $2)",
    )
    .bind(tenant_id.0)
    .bind(command.idempotency_key)
    .fetch_one(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;
    if key_used_by_movement {
        return Err(InventoryRepositoryError::IdempotencyConflict);
    }

    let location_id =
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM inventory_locations WHERE tenant_id = $1")
            .bind(tenant_id.0)
            .fetch_optional(&mut *connection)
            .await
            .map_err(|_| InventoryRepositoryError::Storage)?
            .ok_or(InventoryRepositoryError::Storage)?;
    let variant_exists =
        variant_exists_on_connection(&mut *connection, tenant_id, command.variant_id)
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
    .bind(command.variant_id.0)
    .execute(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;
    // O saldo fica bloqueado até o commit: a diferença calculada aqui é a que será aplicada.
    let previous_quantity: i64 = sqlx::query_scalar(
        "SELECT quantity FROM inventory_stock_balances \
         WHERE tenant_id = $1 AND location_id = $2 AND variant_id = $3 FOR UPDATE",
    )
    .bind(tenant_id.0)
    .bind(location_id)
    .bind(command.variant_id.0)
    .fetch_one(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;
    let adjustment = StockBalance::new(previous_quantity)
        .map_err(|_| InventoryRepositoryError::Storage)?
        .adjustment_to(command.quantity, note)
        .map_err(|error| match error {
            InventoryError::QuantityOverflow => InventoryRepositoryError::QuantityOverflow,
            InventoryError::InsufficientStock | InventoryError::Validation => {
                InventoryRepositoryError::Storage
            }
        })?;
    let movement = match adjustment {
        Some(adjustment) => Some(
            insert_variant_movement_on_connection(
                &mut *connection,
                tenant_id,
                command.variant_id,
                actor_user_id,
                command.idempotency_key,
                &adjustment,
                None,
            )
            .await?,
        ),
        None => None,
    };
    sqlx::query(
        "INSERT INTO inventory_stock_set_requests \
         (tenant_id, idempotency_key, variant_id, target_quantity, previous_quantity, note, \
          movement_id, actor_user_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(tenant_id.0)
    .bind(command.idempotency_key)
    .bind(command.variant_id.0)
    .bind(command.quantity)
    .bind(previous_quantity)
    .bind(note)
    .bind(movement.as_ref().map(|movement| movement.id.0))
    .bind(actor_user_id.0)
    .execute(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;
    Ok(RecordedStockSet {
        variant_id: command.variant_id,
        previous_quantity,
        quantity: command.quantity,
        movement,
        replayed: false,
    })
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
    lock_variant_idempotency_key(&mut *connection, tenant_id, idempotency_key).await?;
    // Chave já usada para definir o estoque (R4): é outra operação.
    if stock_set_request_exists(&mut *connection, tenant_id, idempotency_key).await? {
        return Err(InventoryRepositoryError::IdempotencyConflict);
    }

    let existing = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {VARIANT_MOVEMENT_COLUMNS} FROM inventory_stock_movements \
         WHERE tenant_id = $1 AND idempotency_key = $2"
    )))
    .bind(tenant_id.0)
    .bind(idempotency_key)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;
    if let Some(row) = existing {
        let existing = parse_movement_row(row)?;
        if existing.variant_id != variant_id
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
    let movement = insert_variant_movement_on_connection(
        connection,
        tenant_id,
        variant_id,
        actor_user_id,
        idempotency_key,
        movement,
        None,
    )
    .await?;
    Ok(RecordedStockMovement {
        movement,
        replayed: false,
    })
}

/// Aplica o movimento ao saldo bloqueado e grava o registro; a chave já foi verificada.
async fn insert_variant_movement_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
    actor_user_id: UserId,
    idempotency_key: Uuid,
    movement: &StockMovement,
    sales_order_id: Option<Uuid>,
) -> Result<StockMovementSummary, InventoryRepositoryError> {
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

    let current_quantity: i64 = sqlx::query_scalar(
        "SELECT quantity FROM inventory_stock_balances \
         WHERE tenant_id = $1 AND location_id = $2 AND variant_id = $3 FOR UPDATE",
    )
    .bind(tenant_id.0)
    .bind(location_id)
    .bind(variant_id.0)
    .fetch_one(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;

    let current_balance =
        StockBalance::new(current_quantity).map_err(|_| InventoryRepositoryError::Storage)?;
    let updated_balance = current_balance
        .apply(movement)
        .map_err(|error| match error {
            InventoryError::InsufficientStock => InventoryRepositoryError::InsufficientStock,
            InventoryError::QuantityOverflow => InventoryRepositoryError::QuantityOverflow,
            InventoryError::Validation => InventoryRepositoryError::Storage,
        })?;
    sqlx::query(
        "UPDATE inventory_stock_balances SET quantity = $4, updated_at = now() \
         WHERE tenant_id = $1 AND location_id = $2 AND variant_id = $3",
    )
    .bind(tenant_id.0)
    .bind(location_id)
    .bind(variant_id.0)
    .bind(updated_balance.quantity())
    .execute(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;

    let movement_id = Uuid::new_v4();
    let row = sqlx::query(
        "INSERT INTO inventory_stock_movements \
         (id, tenant_id, location_id, variant_id, movement_type, quantity_delta, \
          reason_key, idempotency_key, note, balance_after, actor_user_id, reference_type, \
          reference_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, \
          CASE WHEN $12::uuid IS NULL THEN NULL ELSE 'sales_order' END, $12) \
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
    .bind(sales_order_id)
    .fetch_one(&mut *connection)
    .await
    .map_err(|_| InventoryRepositoryError::Storage)?;

    update_variant_low_stock_state(&mut *connection, tenant_id, variant_id, movement_id).await?;
    Ok(StockMovementSummary {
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
        sales_order_id,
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
         reason_key, note, balance_after, actor_user_id, \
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
        let existing = parse_material_movement_row(row, movement.base_unit())?;
        if existing.material_id != material_id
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

    let current_quantity: Decimal = sqlx::query_scalar(
        "SELECT quantity FROM inventory_material_stock_balances \
         WHERE tenant_id = $1 AND location_id = $2 AND material_id = $3 FOR UPDATE",
    )
    .bind(tenant_id.0)
    .bind(location_id)
    .bind(material_id.0)
    .fetch_one(&mut *connection)
    .await
    .map_err(map_material_stock_database_error)?;
    let updated_balance = MaterialStockBalance::new(current_quantity)
        .and_then(|balance| balance.apply(movement))
        .map_err(map_material_stock_error)?;
    sqlx::query(
        "UPDATE inventory_material_stock_balances SET quantity = $4, updated_at = now() \
         WHERE tenant_id = $1 AND location_id = $2 AND material_id = $3",
    )
    .bind(tenant_id.0)
    .bind(location_id)
    .bind(material_id.0)
    .bind(updated_balance.quantity())
    .execute(&mut *connection)
    .await
    .map_err(map_material_stock_database_error)?;

    let movement_id = Uuid::new_v4();
    let row = sqlx::query(
        "INSERT INTO inventory_material_stock_movements \
         (id, tenant_id, location_id, material_id, movement_type, quantity_delta, \
          input_quantity, unit_code, reason_key, idempotency_key, note, balance_after, \
          actor_user_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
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
    .fetch_one(&mut *connection)
    .await
    .map_err(map_material_stock_database_error)?;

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
        "sale" => StockMovementReason::Sale,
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
        sales_order_id: row.get("reference_id"),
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
