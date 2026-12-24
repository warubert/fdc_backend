//! Persistência da valorização do estoque (ADR-018) sob o lock da linha de saldo.
//!
//! As duas famílias de item (variante e material) têm tabelas paralelas com as mesmas colunas
//! de valorização; [`ValuedItem`] escolhe as tabelas por nomes estáticos, nunca por entrada do
//! cliente.

use super::{
    application::{
        ItemValuationSummary, OpeningValuationInput, OpeningValuationSource,
        RecordedValuationEntry, ReferencedItemValuation, RevaluationInput,
        StockValuationRepository, StockValuationRepositoryError, ValuationEntryKind,
        ValuationEntrySummary, ValuationItem, ValuationItemKind, ValuationItemReference,
        ValuationListFilter, ValuationPage, ValuationTotals,
    },
    infrastructure::{PgInventoryRepository, insert_inventory_audit_on_connection},
    valuation::{OpeningValuation, Valuation, ValuationError},
};
use crate::{
    catalog::{
        VariantId, VariantReference,
        infrastructure::{variant_exists_on_connection, variant_references_on_connection},
    },
    identity::{TenantId, UserId},
    materials::{MaterialId, MaterialReference, infrastructure::material_references_on_connection},
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use sqlx::{AssertSqlSafe, PgConnection, Row, postgres::PgRow};
use std::collections::HashMap;
use uuid::Uuid;

/// Custo médio atual dos materiais do tenant no local único (ADR-006/ADR-018), porta de
/// leitura para Costing (ADR-022). Material sem saldo valorizado (sem linha ou custo `NULL`)
/// não aparece no mapa: não tem custo.
pub(crate) async fn material_average_costs_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    material_ids: &[MaterialId],
) -> Result<std::collections::HashMap<MaterialId, Decimal>, sqlx::Error> {
    let ids: Vec<Uuid> = material_ids.iter().map(|id| id.0).collect();
    let rows = sqlx::query(
        "SELECT material_id, average_unit_cost FROM inventory_material_stock_balances \
         WHERE tenant_id = $1 AND material_id = ANY($2) AND average_unit_cost IS NOT NULL",
    )
    .bind(tenant_id.0)
    .bind(&ids)
    .fetch_all(&mut *connection)
    .await?;
    rows.iter()
        .map(|row| {
            Ok((
                MaterialId(row.try_get("material_id")?),
                row.try_get("average_unit_cost")?,
            ))
        })
        .collect()
}

/// `|value_delta|` de movimentos de material do tenant (2 casas, ADR-018), porta de leitura
/// para o custo real do Costing (research R3). Uma consulta `id = ANY($2)`; movimento sem
/// valor fica `None` (sem custo); movimento inexistente na loja não aparece no mapa.
pub(crate) async fn material_movement_values_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    movement_ids: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, Option<Decimal>>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, abs(value_delta) AS value FROM inventory_material_stock_movements \
         WHERE tenant_id = $1 AND id = ANY($2)",
    )
    .bind(tenant_id.0)
    .bind(movement_ids)
    .fetch_all(&mut *connection)
    .await?;
    rows.iter()
        .map(|row| Ok((row.try_get("id")?, row.try_get("value")?)))
        .collect()
}

const OCCURRED_AT: &str = "to_char(occurred_at AT TIME ZONE 'UTC', \
    'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS occurred_at";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ValuedItem {
    Variant(Uuid),
    Material(Uuid),
}

impl ValuedItem {
    pub(super) const fn id(self) -> Uuid {
        match self {
            Self::Variant(id) | Self::Material(id) => id,
        }
    }

    pub(super) const fn balances(self) -> &'static str {
        match self {
            Self::Variant(_) => "inventory_stock_balances",
            Self::Material(_) => "inventory_material_stock_balances",
        }
    }

    pub(super) const fn movements(self) -> &'static str {
        match self {
            Self::Variant(_) => "inventory_stock_movements",
            Self::Material(_) => "inventory_material_stock_movements",
        }
    }

    pub(super) const fn openings(self) -> &'static str {
        match self {
            Self::Variant(_) => "inventory_stock_opening_valuations",
            Self::Material(_) => "inventory_material_stock_opening_valuations",
        }
    }

    pub(super) const fn revaluations(self) -> &'static str {
        match self {
            Self::Variant(_) => "inventory_stock_revaluations",
            Self::Material(_) => "inventory_material_stock_revaluations",
        }
    }

    pub(super) const fn column(self) -> &'static str {
        match self {
            Self::Variant(_) => "variant_id",
            Self::Material(_) => "material_id",
        }
    }

    const fn audit(self, operation: Operation) -> (&'static str, &'static str) {
        match (self, operation) {
            (Self::Variant(_), Operation::Opening) => {
                ("inventory.variant_stock.valued", "variant_stock_valuation")
            }
            (Self::Variant(_), Operation::Revaluation) => (
                "inventory.variant_stock.revalued",
                "variant_stock_revaluation",
            ),
            (Self::Material(_), Operation::Opening) => (
                "inventory.material_stock.valued",
                "material_stock_valuation",
            ),
            (Self::Material(_), Operation::Revaluation) => (
                "inventory.material_stock.revalued",
                "material_stock_revaluation",
            ),
        }
    }

    fn application_item(self) -> ValuationItem {
        match self {
            Self::Variant(id) => ValuationItem::Variant(VariantId(id)),
            Self::Material(id) => ValuationItem::Material(MaterialId(id)),
        }
    }
}

impl From<ValuationItem> for ValuedItem {
    fn from(item: ValuationItem) -> Self {
        match item {
            ValuationItem::Variant(id) => Self::Variant(id.0),
            ValuationItem::Material(id) => Self::Material(id.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Operation {
    Opening,
    Revaluation,
}

/// Estado gravado na linha de saldo: quantidade e, se houver, `(valor, custo médio)`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct StoredValuation {
    pub quantity: Decimal,
    pub cost: Option<(Decimal, Decimal)>,
}

/// Lê e trava (`FOR UPDATE`) a linha de saldo do item no local.
pub(super) async fn lock_valuation(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    location_id: Uuid,
    item: ValuedItem,
) -> Result<Option<StoredValuation>, sqlx::Error> {
    let row = sqlx::query(AssertSqlSafe(format!(
        "SELECT quantity::numeric AS quantity, stock_value, average_unit_cost FROM {} \
         WHERE tenant_id = $1 AND location_id = $2 AND {} = $3 FOR UPDATE",
        item.balances(),
        item.column()
    )))
    .bind(tenant_id.0)
    .bind(location_id)
    .bind(item.id())
    .fetch_optional(&mut *connection)
    .await?;
    Ok(row.map(|row| {
        let value: Option<Decimal> = row.get("stock_value");
        let average: Option<Decimal> = row.get("average_unit_cost");
        StoredValuation {
            quantity: row.get("quantity"),
            cost: value.zip(average),
        }
    }))
}

/// Grava quantidade, valor e custo médio vigentes na linha de saldo já travada.
pub(super) async fn store_valuation(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    location_id: Uuid,
    item: ValuedItem,
    valuation: &super::valuation::Valuation,
) -> Result<(), sqlx::Error> {
    sqlx::query(AssertSqlSafe(format!(
        "UPDATE {} SET quantity = $4, stock_value = $5, average_unit_cost = $6, \
         updated_at = now() WHERE tenant_id = $1 AND location_id = $2 AND {} = $3",
        item.balances(),
        item.column()
    )))
    .bind(tenant_id.0)
    .bind(location_id)
    .bind(item.id())
    .bind(valuation.quantity())
    .bind(valuation.stock_value())
    .bind(valuation.average_unit_cost())
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// Registra a valorização automática do saldo antigo sem custo, com o mesmo instante do
/// movimento de origem (o histórico a ordena antes dele).
pub(super) async fn insert_automatic_opening(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    location_id: Uuid,
    item: ValuedItem,
    opening: &OpeningValuation,
    origin_movement_id: Uuid,
    actor_user_id: UserId,
) -> Result<(), sqlx::Error> {
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO {openings} \
         (tenant_id, location_id, {column}, source, quantity, unit_cost, value, \
          origin_movement_id, actor_user_id, occurred_at) \
         SELECT $1, $2, $3, 'automatic', $4, $5, $6, $7, $8, m.occurred_at \
         FROM {movements} m WHERE m.tenant_id = $1 AND m.id = $7",
        openings = item.openings(),
        column = item.column(),
        movements = item.movements(),
    )))
    .bind(tenant_id.0)
    .bind(location_id)
    .bind(item.id())
    .bind(opening.quantity)
    .bind(opening.unit_cost)
    .bind(opening.value)
    .bind(origin_movement_id)
    .bind(actor_user_id.0)
    .execute(&mut *connection)
    .await?;
    Ok(())
}

#[async_trait]
impl StockValuationRepository for PgInventoryRepository {
    async fn value_existing_stock(
        &self,
        tenant_id: TenantId,
        item: ValuationItem,
        actor_user_id: UserId,
        idempotency_key: Uuid,
        input: OpeningValuationInput,
    ) -> Result<RecordedValuationEntry, StockValuationRepositoryError> {
        let item = ValuedItem::from(item);
        let input_unit_code = input.cost_unit.map(|unit| unit.code());
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        lock_idempotency_key(&mut transaction, tenant_id, idempotency_key).await?;
        let existing = sqlx::query(AssertSqlSafe(format!(
            "SELECT id, {column} AS item_id, source, origin_movement_id, unit_cost, value, \
             input_unit_cost, {input_code} AS input_unit_code, actor_user_id, {OCCURRED_AT} \
             FROM {openings} WHERE tenant_id = $1 AND idempotency_key = $2",
            column = item.column(),
            openings = item.openings(),
            input_code = match item {
                ValuedItem::Variant(_) => "NULL::text",
                ValuedItem::Material(_) => "input_unit_code",
            },
        )))
        .bind(tenant_id.0)
        .bind(idempotency_key)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(storage)?;
        if let Some(row) = existing {
            let same = row.get::<Uuid, _>("item_id") == item.id()
                && row.get::<Option<Decimal>, _>("input_unit_cost") == Some(input.unit_cost)
                && row.get::<Option<String>, _>("input_unit_code").as_deref() == input_unit_code;
            if !same {
                return Err(StockValuationRepositoryError::IdempotencyConflict);
            }
            transaction.commit().await.map_err(storage)?;
            return Ok(RecordedValuationEntry {
                entry: opening_entry(item, &row),
                replayed: true,
            });
        }
        reject_key_of_other_operation(
            &mut transaction,
            tenant_id,
            idempotency_key,
            item.openings(),
        )
        .await?;

        let location_id = prepare_item(&mut transaction, tenant_id, item).await?;
        let stored = lock_valuation(&mut transaction, tenant_id, location_id, item)
            .await
            .map_err(storage)?
            .ok_or(StockValuationRepositoryError::Valuation(
                ValuationError::EmptyStock,
            ))?;
        let quantity_in_cost_unit = stored
            .quantity
            .checked_div(input.base_units_per_cost_unit)
            .ok_or(StockValuationRepositoryError::Valuation(
                ValuationError::Precision,
            ))?;
        let opened = Valuation::new(stored.quantity, stored.cost)
            .and_then(|valuation| valuation.open(input.unit_cost, quantity_in_cost_unit))
            .map_err(StockValuationRepositoryError::Valuation)?;
        store_valuation(
            &mut transaction,
            tenant_id,
            location_id,
            item,
            &opened.valuation,
        )
        .await
        .map_err(storage)?;
        let row = sqlx::query(AssertSqlSafe(format!(
            "INSERT INTO {openings} \
             (tenant_id, location_id, {column}, source, quantity, unit_cost, value, \
              idempotency_key, input_unit_cost, {input_code_column} actor_user_id) \
             VALUES ($1, $2, $3, 'manual', $4, $5, $6, $7, $8, {input_code_value} $9) \
             RETURNING id, {column} AS item_id, source, origin_movement_id, unit_cost, value, \
                 actor_user_id, {OCCURRED_AT}",
            openings = item.openings(),
            column = item.column(),
            input_code_column = match item {
                ValuedItem::Variant(_) => "",
                ValuedItem::Material(_) => "input_unit_code,",
            },
            input_code_value = match item {
                ValuedItem::Variant(_) => "",
                ValuedItem::Material(_) => "$10,",
            },
        )))
        .bind(tenant_id.0)
        .bind(location_id)
        .bind(item.id())
        .bind(opened.opening.quantity)
        .bind(opened.opening.unit_cost)
        .bind(opened.opening.value)
        .bind(idempotency_key)
        .bind(input.unit_cost)
        .bind(actor_user_id.0)
        .bind(input_unit_code)
        .fetch_one(&mut *transaction)
        .await
        .map_err(storage)?;
        let entry = opening_entry(item, &row);
        let (action, entity_type) = item.audit(Operation::Opening);
        insert_inventory_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            action,
            entity_type,
            entry.id,
        )
        .await
        .map_err(storage)?;
        transaction.commit().await.map_err(storage)?;
        Ok(RecordedValuationEntry {
            entry,
            replayed: false,
        })
    }

    async fn revalue_stock(
        &self,
        tenant_id: TenantId,
        item: ValuationItem,
        actor_user_id: UserId,
        idempotency_key: Uuid,
        input: RevaluationInput,
    ) -> Result<RecordedValuationEntry, StockValuationRepositoryError> {
        let item = ValuedItem::from(item);
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        lock_idempotency_key(&mut transaction, tenant_id, idempotency_key).await?;
        let existing = sqlx::query(AssertSqlSafe(format!(
            "SELECT id, {column} AS item_id, value_after, value_delta, \
             average_unit_cost_after, reason, actor_user_id, {OCCURRED_AT} \
             FROM {revaluations} WHERE tenant_id = $1 AND idempotency_key = $2",
            column = item.column(),
            revaluations = item.revaluations(),
        )))
        .bind(tenant_id.0)
        .bind(idempotency_key)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(storage)?;
        if let Some(row) = existing {
            let same = row.get::<Uuid, _>("item_id") == item.id()
                && row.get::<Decimal, _>("value_after") == input.stock_value
                && row.get::<String, _>("reason") == input.reason;
            if !same {
                return Err(StockValuationRepositoryError::IdempotencyConflict);
            }
            transaction.commit().await.map_err(storage)?;
            return Ok(RecordedValuationEntry {
                entry: revaluation_entry(item, &row),
                replayed: true,
            });
        }
        reject_key_of_other_operation(
            &mut transaction,
            tenant_id,
            idempotency_key,
            item.revaluations(),
        )
        .await?;

        let location_id = prepare_item(&mut transaction, tenant_id, item).await?;
        let stored = lock_valuation(&mut transaction, tenant_id, location_id, item)
            .await
            .map_err(storage)?
            .ok_or(StockValuationRepositoryError::Valuation(
                ValuationError::NoCost,
            ))?;
        let revalued = Valuation::new(stored.quantity, stored.cost)
            .and_then(|valuation| valuation.revalue(input.stock_value))
            .map_err(StockValuationRepositoryError::Valuation)?;
        store_valuation(
            &mut transaction,
            tenant_id,
            location_id,
            item,
            &revalued.valuation,
        )
        .await
        .map_err(storage)?;
        let revaluation = revalued.revaluation;
        let row = sqlx::query(AssertSqlSafe(format!(
            "INSERT INTO {revaluations} \
             (tenant_id, location_id, {column}, quantity, value_before, value_after, \
              value_delta, average_unit_cost_after, reason, idempotency_key, actor_user_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
             RETURNING id, {column} AS item_id, value_after, value_delta, \
                 average_unit_cost_after, reason, actor_user_id, {OCCURRED_AT}",
            revaluations = item.revaluations(),
            column = item.column(),
        )))
        .bind(tenant_id.0)
        .bind(location_id)
        .bind(item.id())
        .bind(revalued.valuation.quantity())
        .bind(revaluation.value_before)
        .bind(revaluation.value_after)
        .bind(revaluation.value_delta)
        .bind(revaluation.average_unit_cost_after)
        .bind(&input.reason)
        .bind(idempotency_key)
        .bind(actor_user_id.0)
        .fetch_one(&mut *transaction)
        .await
        .map_err(storage)?;
        let entry = revaluation_entry(item, &row);
        let (action, entity_type) = item.audit(Operation::Revaluation);
        insert_inventory_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            action,
            entity_type,
            entry.id,
        )
        .await
        .map_err(storage)?;
        transaction.commit().await.map_err(storage)?;
        Ok(RecordedValuationEntry {
            entry,
            replayed: false,
        })
    }

    async fn list_valuations(
        &self,
        tenant_id: TenantId,
        filter: ValuationListFilter,
        limit: u32,
        offset: u32,
    ) -> Result<ValuationPage, StockValuationRepositoryError> {
        self.list_valuations_on_pool(tenant_id, filter, limit, offset)
            .await
    }

    async fn get_valuation(
        &self,
        tenant_id: TenantId,
        item: ValuationItem,
    ) -> Result<ReferencedItemValuation, StockValuationRepositoryError> {
        self.get_valuation_on_pool(tenant_id, item).await
    }

    async fn list_valuation_entries(
        &self,
        tenant_id: TenantId,
        item: ValuationItem,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<ValuationEntrySummary>, StockValuationRepositoryError> {
        self.list_valuation_entries_on_pool(tenant_id, item, limit, offset)
            .await
    }
}

/// Itens com linha de saldo dos dois tipos, já filtrados (`$1` tenant, `$2` tipo, `$3` custo).
const FILTERED_ITEMS: &str = "WITH items AS ( \
       SELECT 'material' AS item_kind, material_id AS item_id, quantity::numeric AS quantity, \
              stock_value, average_unit_cost \
       FROM inventory_material_stock_balances WHERE tenant_id = $1 \
       UNION ALL \
       SELECT 'variant', variant_id, quantity::numeric, stock_value, average_unit_cost \
       FROM inventory_stock_balances WHERE tenant_id = $1 \
     ), filtered AS ( \
       SELECT * FROM items \
       WHERE ($2::text IS NULL OR item_kind = $2) \
         AND ($3::boolean IS NULL OR (stock_value IS NOT NULL) = $3) \
     )";

impl PgInventoryRepository {
    async fn list_valuations_on_pool(
        &self,
        tenant_id: TenantId,
        filter: ValuationListFilter,
        limit: u32,
        offset: u32,
    ) -> Result<ValuationPage, StockValuationRepositoryError> {
        let item_kind = filter.item_kind.map(|kind| match kind {
            ValuationItemKind::Variant => "variant",
            ValuationItemKind::Material => "material",
        });
        // Página, totais e identificação na mesma foto de leitura.
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(storage)?;
        let rows = sqlx::query(AssertSqlSafe(format!(
            "{FILTERED_ITEMS} SELECT item_kind, item_id, quantity, stock_value, \
             average_unit_cost FROM filtered ORDER BY item_kind, item_id LIMIT $4 OFFSET $5"
        )))
        .bind(tenant_id.0)
        .bind(item_kind)
        .bind(filter.has_cost)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&mut *transaction)
        .await
        .map_err(storage)?;
        let totals = sqlx::query(AssertSqlSafe(format!(
            "{FILTERED_ITEMS} SELECT COALESCE(SUM(stock_value), 0)::numeric AS stock_value, \
             COUNT(stock_value) AS valued_items, \
             COUNT(*) FILTER (WHERE stock_value IS NULL) AS uncosted_items FROM filtered"
        )))
        .bind(tenant_id.0)
        .bind(item_kind)
        .bind(filter.has_cost)
        .fetch_one(&mut *transaction)
        .await
        .map_err(storage)?;
        let items: Vec<ItemValuationSummary> = rows
            .iter()
            .map(|row| {
                let id: Uuid = row.get("item_id");
                let item = match row.get::<String, _>("item_kind").as_str() {
                    "variant" => ValuationItem::Variant(VariantId(id)),
                    _ => ValuationItem::Material(MaterialId(id)),
                };
                ItemValuationSummary {
                    item,
                    quantity: row.get("quantity"),
                    stock_value: row.get("stock_value"),
                    average_unit_cost: row.get("average_unit_cost"),
                }
            })
            .collect();
        let references = ItemReferences::load(
            &mut transaction,
            tenant_id,
            items.iter().map(|item| item.item),
        )
        .await?;
        transaction.commit().await.map_err(storage)?;
        // A linha de saldo tem FK composta para a variante/material do tenant: sem
        // identificação, o estado é inconsistente.
        let items = items
            .into_iter()
            .map(|summary| {
                let reference = references
                    .get(summary.item)
                    .ok_or(StockValuationRepositoryError::Storage)?;
                Ok(ReferencedItemValuation { summary, reference })
            })
            .collect::<Result<Vec<_>, StockValuationRepositoryError>>()?;
        let count = |column: &str| {
            u64::try_from(totals.get::<i64, _>(column))
                .map_err(|_| StockValuationRepositoryError::Storage)
        };
        Ok(ValuationPage {
            items,
            totals: ValuationTotals {
                stock_value: totals.get("stock_value"),
                valued_items: count("valued_items")?,
                uncosted_items: count("uncosted_items")?,
            },
        })
    }

    async fn get_valuation_on_pool(
        &self,
        tenant_id: TenantId,
        item: ValuationItem,
    ) -> Result<ReferencedItemValuation, StockValuationRepositoryError> {
        let valued = ValuedItem::from(item);
        let mut connection = self.pool.acquire().await.map_err(storage)?;
        // A identificação confirma o item no tenant: outro tenant ou inexistente é NotFound.
        let reference = ItemReferences::load(&mut connection, tenant_id, [item])
            .await?
            .get(item)
            .ok_or(StockValuationRepositoryError::NotFound)?;
        let row = sqlx::query(AssertSqlSafe(format!(
            "SELECT COALESCE(SUM(quantity), 0)::numeric AS quantity, \
             SUM(stock_value) AS stock_value, MAX(average_unit_cost) AS average_unit_cost \
             FROM {} WHERE tenant_id = $1 AND {} = $2",
            valued.balances(),
            valued.column()
        )))
        .bind(tenant_id.0)
        .bind(valued.id())
        .fetch_one(&mut *connection)
        .await
        .map_err(storage)?;
        Ok(ReferencedItemValuation {
            summary: ItemValuationSummary {
                item,
                quantity: row.get("quantity"),
                stock_value: row.get("stock_value"),
                average_unit_cost: row.get("average_unit_cost"),
            },
            reference,
        })
    }

    async fn list_valuation_entries_on_pool(
        &self,
        tenant_id: TenantId,
        item: ValuationItem,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<ValuationEntrySummary>, StockValuationRepositoryError> {
        let valued = ValuedItem::from(item);
        let mut connection = self.pool.acquire().await.map_err(storage)?;
        ensure_variant_exists(&mut connection, tenant_id, valued).await?;
        // A valorização automática tem o mesmo instante do movimento de origem e vem antes
        // dele na ordem do histórico (rank menor).
        let rows = sqlx::query(AssertSqlSafe(format!(
            "SELECT id, entry_type, source, origin_movement_id, movement_reason, reason, \
                    quantity_delta, value_delta, unit_cost, stock_value_after, \
                    average_unit_cost_after, actor_user_id, {OCCURRED_AT} \
             FROM ( \
               SELECT id, 'movement' AS entry_type, 1 AS rank, NULL::text AS source, \
                      NULL::uuid AS origin_movement_id, reason_key AS movement_reason, \
                      NULL::text AS reason, quantity_delta::numeric AS quantity_delta, \
                      value_delta, unit_cost, stock_value_after, average_unit_cost_after, \
                      actor_user_id, occurred_at \
               FROM {movements} WHERE tenant_id = $1 AND {column} = $2 \
               UNION ALL \
               SELECT id, 'opening_valuation', 0, source, origin_movement_id, NULL, NULL, \
                      0::numeric, value, unit_cost, value, unit_cost, actor_user_id, occurred_at \
               FROM {openings} WHERE tenant_id = $1 AND {column} = $2 \
               UNION ALL \
               SELECT id, 'revaluation', 1, NULL, NULL, NULL, reason, 0::numeric, \
                      value_delta, NULL::numeric, value_after, average_unit_cost_after, \
                      actor_user_id, occurred_at \
               FROM {revaluations} WHERE tenant_id = $1 AND {column} = $2 \
             ) entries \
             ORDER BY entries.occurred_at DESC, rank DESC, id DESC LIMIT $3 OFFSET $4",
            movements = valued.movements(),
            openings = valued.openings(),
            revaluations = valued.revaluations(),
            column = valued.column(),
        )))
        .bind(tenant_id.0)
        .bind(valued.id())
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&mut *connection)
        .await
        .map_err(storage)?;
        Ok(rows
            .iter()
            .map(|row| {
                let kind = match row.get::<String, _>("entry_type").as_str() {
                    "opening_valuation" => ValuationEntryKind::OpeningValuation,
                    "revaluation" => ValuationEntryKind::Revaluation,
                    _ => ValuationEntryKind::Movement,
                };
                let source =
                    row.get::<Option<String>, _>("source")
                        .map(|source| match source.as_str() {
                            "automatic" => OpeningValuationSource::Automatic,
                            _ => OpeningValuationSource::Manual,
                        });
                ValuationEntrySummary {
                    id: row.get("id"),
                    kind,
                    source,
                    origin_movement_id: row.get("origin_movement_id"),
                    movement_reason: row.get("movement_reason"),
                    reason: row.get("reason"),
                    item,
                    quantity_delta: row.get("quantity_delta"),
                    value_delta: row.get("value_delta"),
                    unit_cost: row.get("unit_cost"),
                    stock_value_after: row.get("stock_value_after"),
                    average_unit_cost_after: row.get("average_unit_cost_after"),
                    actor_user_id: UserId(row.get("actor_user_id")),
                    occurred_at: row.get("occurred_at"),
                }
            })
            .collect())
    }
}

/// Identificação atual dos itens pelas portas do Catalog e de Materials (ADR-025): uma
/// consulta por tipo de item presente, nunca uma por linha.
struct ItemReferences {
    variants: HashMap<VariantId, VariantReference>,
    materials: HashMap<MaterialId, MaterialReference>,
}

impl ItemReferences {
    async fn load(
        connection: &mut PgConnection,
        tenant_id: TenantId,
        items: impl IntoIterator<Item = ValuationItem>,
    ) -> Result<Self, StockValuationRepositoryError> {
        let (mut variant_ids, mut material_ids) = (Vec::new(), Vec::new());
        for item in items {
            match item {
                ValuationItem::Variant(id) => variant_ids.push(id),
                ValuationItem::Material(id) => material_ids.push(id),
            }
        }
        Ok(Self {
            variants: variant_references_on_connection(connection, tenant_id, &variant_ids)
                .await
                .map_err(storage)?,
            materials: material_references_on_connection(connection, tenant_id, &material_ids)
                .await
                .map_err(storage)?,
        })
    }

    fn get(&self, item: ValuationItem) -> Option<ValuationItemReference> {
        match item {
            ValuationItem::Variant(id) => self
                .variants
                .get(&id)
                .cloned()
                .map(ValuationItemReference::Variant),
            ValuationItem::Material(id) => self
                .materials
                .get(&id)
                .cloned()
                .map(ValuationItemReference::Material),
        }
    }
}

async fn ensure_variant_exists(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    item: ValuedItem,
) -> Result<(), StockValuationRepositoryError> {
    if let ValuedItem::Variant(id) = item {
        let exists = variant_exists_on_connection(connection, tenant_id, VariantId(id))
            .await
            .map_err(storage)?;
        if !exists {
            return Err(StockValuationRepositoryError::NotFound);
        }
    }
    Ok(())
}

fn storage(_: sqlx::Error) -> StockValuationRepositoryError {
    StockValuationRepositoryError::Storage
}

/// Serializa as operações com a mesma chave de idempotência no tenant.
async fn lock_idempotency_key(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    idempotency_key: Uuid,
) -> Result<(), StockValuationRepositoryError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!(
            "inventory-valuation:{}:{idempotency_key}",
            tenant_id.0
        ))
        .execute(&mut *connection)
        .await
        .map_err(storage)?;
    Ok(())
}

/// Tabelas das operações manuais de valorização; a chave de idempotência é única entre
/// todas elas no tenant (FR-014).
const MANUAL_VALUATION_TABLES: [&str; 4] = [
    "inventory_stock_opening_valuations",
    "inventory_material_stock_opening_valuations",
    "inventory_stock_revaluations",
    "inventory_material_stock_revaluations",
];

/// A mesma chave já usada por qualquer outra operação manual de valorização do tenant, de
/// qualquer tipo de item, é um conflito. `own_table` já foi consultada para a repetição.
async fn reject_key_of_other_operation(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    idempotency_key: Uuid,
    own_table: &'static str,
) -> Result<(), StockValuationRepositoryError> {
    for table in MANUAL_VALUATION_TABLES
        .into_iter()
        .filter(|table| *table != own_table)
    {
        let used: bool = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT EXISTS (SELECT 1 FROM {table} WHERE tenant_id = $1 AND idempotency_key = $2)"
        )))
        .bind(tenant_id.0)
        .bind(idempotency_key)
        .fetch_one(&mut *connection)
        .await
        .map_err(storage)?;
        if used {
            return Err(StockValuationRepositoryError::IdempotencyConflict);
        }
    }
    Ok(())
}

/// Confirma que a variante existe no tenant (o material já foi conferido pelo caso de uso)
/// e devolve o local de estoque do tenant.
async fn prepare_item(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    item: ValuedItem,
) -> Result<Uuid, StockValuationRepositoryError> {
    ensure_variant_exists(connection, tenant_id, item).await?;
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM inventory_locations WHERE tenant_id = $1")
        .bind(tenant_id.0)
        .fetch_optional(&mut *connection)
        .await
        .map_err(storage)?
        .ok_or(StockValuationRepositoryError::Storage)
}

fn opening_entry(item: ValuedItem, row: &PgRow) -> ValuationEntrySummary {
    let value: Decimal = row.get("value");
    let unit_cost: Decimal = row.get("unit_cost");
    let source = match row.get::<String, _>("source").as_str() {
        "automatic" => OpeningValuationSource::Automatic,
        _ => OpeningValuationSource::Manual,
    };
    ValuationEntrySummary {
        id: row.get("id"),
        kind: ValuationEntryKind::OpeningValuation,
        source: Some(source),
        origin_movement_id: row.get("origin_movement_id"),
        movement_reason: None,
        reason: None,
        item: item.application_item(),
        quantity_delta: Decimal::ZERO,
        value_delta: Some(value),
        unit_cost: Some(unit_cost),
        stock_value_after: Some(value),
        average_unit_cost_after: Some(unit_cost),
        actor_user_id: UserId(row.get("actor_user_id")),
        occurred_at: row.get("occurred_at"),
    }
}

fn revaluation_entry(item: ValuedItem, row: &PgRow) -> ValuationEntrySummary {
    ValuationEntrySummary {
        id: row.get("id"),
        kind: ValuationEntryKind::Revaluation,
        source: None,
        origin_movement_id: None,
        movement_reason: None,
        reason: row.get("reason"),
        item: item.application_item(),
        quantity_delta: Decimal::ZERO,
        value_delta: row.get("value_delta"),
        unit_cost: None,
        stock_value_after: row.get("value_after"),
        average_unit_cost_after: row.get("average_unit_cost_after"),
        actor_user_id: UserId(row.get("actor_user_id")),
        occurred_at: row.get("occurred_at"),
    }
}
