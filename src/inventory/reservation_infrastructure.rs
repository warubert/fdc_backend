//! Persistência das reservas de materiais (Inventory, ADR-023). Os adapters
//! `pub(crate) *_on_connection` rodam na transação de quem chama (Production) e são o único
//! caminho para ler ou gravar `inventory_material_reservations` fora do Inventory.

use super::application::{
    MaterialAvailabilityRepository, MaterialAvailabilityView, MaterialStockRepositoryError,
};
use super::reservation::{
    MaterialAvailability, MaterialReservationRecord, MaterialReservationStatus, ReservationOrigin,
    ReservationRequest, Shortage,
};
use crate::{
    identity::{TenantId, UserId},
    materials::{MaterialId, UnitOfMeasure},
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use std::collections::HashMap;
use uuid::Uuid;

const RESERVATION_COLUMNS: &str = "id, material_id, origin_kind, origin_id, quantity, status, \
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, \
    to_char(released_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS released_at";

fn adapter_error(message: &str) -> sqlx::Error {
    sqlx::Error::Protocol(message.to_owned())
}

fn parse_reservation(row: &PgRow) -> Result<MaterialReservationRecord, sqlx::Error> {
    let origin_kind: String = row.try_get("origin_kind")?;
    let origin_id: Uuid = row.try_get("origin_id")?;
    let status: String = row.try_get("status")?;
    let quantity: Decimal = row.try_get("quantity")?;
    Ok(MaterialReservationRecord {
        id: row.try_get("id")?,
        material_id: MaterialId(row.try_get("material_id")?),
        origin: ReservationOrigin::from_parts(&origin_kind, origin_id)
            .ok_or_else(|| adapter_error("unknown reservation origin"))?,
        quantity: quantity.normalize(),
        status: MaterialReservationStatus::from_key(&status)
            .ok_or_else(|| adapter_error("unknown reservation status"))?,
        created_at: row.try_get("created_at")?,
        released_at: row.try_get("released_at")?,
    })
}

/// Reservas (ativas e liberadas) de uma origem, por material.
pub(crate) async fn reservations_by_origin_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    origin: ReservationOrigin,
) -> Result<Vec<MaterialReservationRecord>, sqlx::Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RESERVATION_COLUMNS} FROM inventory_material_reservations \
         WHERE tenant_id = $1 AND origin_kind = $2 AND origin_id = $3 \
         ORDER BY created_at, material_id"
    )))
    .bind(tenant_id.0)
    .bind(origin.kind())
    .bind(origin.id())
    .fetch_all(&mut *connection)
    .await?;
    rows.iter().map(parse_reservation).collect()
}

/// Saldo físico e reservas ativas de um material: total de todas as origens e o da origem
/// consultada (zero sem origem).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct MaterialAvailabilitySnapshot {
    pub on_hand: Decimal,
    pub reserved_total: Decimal,
    pub reserved_for_origin: Decimal,
}

/// Saldo físico (0 sem linha de saldo) e reservas ativas de cada material, sem lock; todo
/// material pedido aparece no mapa.
pub(crate) async fn material_availability_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    material_ids: &[MaterialId],
    origin: Option<ReservationOrigin>,
) -> Result<HashMap<MaterialId, MaterialAvailabilitySnapshot>, sqlx::Error> {
    let ids: Vec<Uuid> = material_ids.iter().map(|id| id.0).collect();
    let mut snapshots: HashMap<MaterialId, MaterialAvailabilitySnapshot> = material_ids
        .iter()
        .map(|id| (*id, MaterialAvailabilitySnapshot::default()))
        .collect();
    let balances = sqlx::query(
        "SELECT material_id, COALESCE(SUM(quantity), 0)::numeric AS quantity \
         FROM inventory_material_stock_balances \
         WHERE tenant_id = $1 AND material_id = ANY($2) GROUP BY material_id",
    )
    .bind(tenant_id.0)
    .bind(&ids)
    .fetch_all(&mut *connection)
    .await?;
    for row in balances {
        let material = MaterialId(row.try_get("material_id")?);
        let quantity: Decimal = row.try_get("quantity")?;
        snapshots.entry(material).or_default().on_hand = quantity.normalize();
    }
    let reserved = sqlx::query(
        "SELECT material_id, SUM(quantity)::numeric AS total, \
         COALESCE(SUM(quantity) FILTER (WHERE origin_kind = $3 AND origin_id = $4), 0)::numeric \
             AS for_origin \
         FROM inventory_material_reservations \
         WHERE tenant_id = $1 AND material_id = ANY($2) AND status = 'active' \
         GROUP BY material_id",
    )
    .bind(tenant_id.0)
    .bind(&ids)
    .bind(origin.map(ReservationOrigin::kind))
    .bind(origin.map(ReservationOrigin::id))
    .fetch_all(&mut *connection)
    .await?;
    for row in reserved {
        let material = MaterialId(row.try_get("material_id")?);
        let total: Decimal = row.try_get("total")?;
        let for_origin: Decimal = row.try_get("for_origin")?;
        let snapshot = snapshots.entry(material).or_default();
        snapshot.reserved_total = total.normalize();
        snapshot.reserved_for_origin = for_origin.normalize();
    }
    Ok(snapshots)
}

/// Reserva tudo ou nada (research R5): garante e trava `FOR UPDATE`, em ordem de
/// `material_id`, as linhas de saldo de todos os materiais (o mesmo lock dos movimentos,
/// ADR-018), soma as reservas ativas e decide com `ReservationRequest::evaluate`. Com falta,
/// devolve a lista de faltas sem gravar nada; senão grava as reservas ativas da origem.
pub(crate) async fn reserve_materials_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    origin: ReservationOrigin,
    actor_user_id: UserId,
    requests: &[(MaterialId, Decimal)],
) -> Result<Result<(), Vec<Shortage>>, sqlx::Error> {
    let mut requests = requests.to_vec();
    requests.sort_by_key(|(material, _)| material.0);
    let ids: Vec<Uuid> = requests.iter().map(|(material, _)| material.0).collect();
    let location_id: Uuid =
        sqlx::query_scalar("SELECT id FROM inventory_locations WHERE tenant_id = $1")
            .bind(tenant_id.0)
            .fetch_optional(&mut *connection)
            .await?
            .ok_or_else(|| adapter_error("tenant has no inventory location"))?;
    sqlx::query(
        "INSERT INTO inventory_material_stock_balances \
         (tenant_id, location_id, material_id, quantity) \
         SELECT $1, $2, material_id, 0 FROM unnest($3::uuid[]) AS material_id \
         ORDER BY material_id \
         ON CONFLICT (tenant_id, location_id, material_id) DO NOTHING",
    )
    .bind(tenant_id.0)
    .bind(location_id)
    .bind(&ids)
    .execute(&mut *connection)
    .await?;
    let balances = sqlx::query(
        "SELECT material_id, quantity FROM inventory_material_stock_balances \
         WHERE tenant_id = $1 AND location_id = $2 AND material_id = ANY($3) \
         ORDER BY material_id FOR UPDATE",
    )
    .bind(tenant_id.0)
    .bind(location_id)
    .bind(&ids)
    .fetch_all(&mut *connection)
    .await?;
    let mut on_hand: HashMap<MaterialId, Decimal> = HashMap::new();
    for row in balances {
        on_hand.insert(
            MaterialId(row.try_get("material_id")?),
            row.try_get("quantity")?,
        );
    }
    let reserved = sqlx::query(
        "SELECT material_id, SUM(quantity)::numeric AS total \
         FROM inventory_material_reservations \
         WHERE tenant_id = $1 AND material_id = ANY($2) AND status = 'active' \
         GROUP BY material_id",
    )
    .bind(tenant_id.0)
    .bind(&ids)
    .fetch_all(&mut *connection)
    .await?;
    let mut reserved_total: HashMap<MaterialId, Decimal> = HashMap::new();
    for row in reserved {
        reserved_total.insert(
            MaterialId(row.try_get("material_id")?),
            row.try_get("total")?,
        );
    }
    let lines: Vec<(MaterialId, Decimal, MaterialAvailability)> = requests
        .iter()
        .map(|(material, required)| {
            (
                *material,
                *required,
                MaterialAvailability::new(
                    on_hand.get(material).copied().unwrap_or_default(),
                    reserved_total.get(material).copied().unwrap_or_default(),
                ),
            )
        })
        .collect();
    if let Err(shortages) = ReservationRequest::evaluate(&lines) {
        return Ok(Err(shortages));
    }
    for (material, quantity) in &requests {
        sqlx::query(
            "INSERT INTO inventory_material_reservations \
             (id, tenant_id, material_id, origin_kind, origin_id, quantity, status, \
              created_by_user_id) VALUES ($1, $2, $3, $4, $5, $6, 'active', $7)",
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id.0)
        .bind(material.0)
        .bind(origin.kind())
        .bind(origin.id())
        .bind(*quantity)
        .bind(actor_user_id.0)
        .execute(&mut *connection)
        .await?;
    }
    Ok(Ok(()))
}

/// Libera as reservas ativas da origem com autor, instante e motivo, na transação de quem chama
/// (research R5); devolve quantas liberou (zero = nada a liberar, idempotente). Não trava saldo:
/// liberar só aumenta a disponibilidade.
pub(crate) async fn release_reservations_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    origin: ReservationOrigin,
    actor_user_id: UserId,
    reason: &str,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE inventory_material_reservations SET status = 'released', \
         released_by_user_id = $4, released_at = clock_timestamp(), release_reason = $5 \
         WHERE tenant_id = $1 AND origin_kind = $2 AND origin_id = $3 AND status = 'active'",
    )
    .bind(tenant_id.0)
    .bind(origin.kind())
    .bind(origin.id())
    .bind(actor_user_id.0)
    .bind(reason)
    .execute(&mut *connection)
    .await?;
    Ok(result.rows_affected())
}

fn storage<T>(_: T) -> MaterialStockRepositoryError {
    MaterialStockRepositoryError::Storage
}

/// Leitura da disponibilidade por material do Inventory.
#[derive(Clone)]
pub struct PgMaterialAvailabilityRepository {
    pool: PgPool,
}

impl PgMaterialAvailabilityRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl MaterialAvailabilityRepository for PgMaterialAvailabilityRepository {
    async fn material_availability(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        base_unit: UnitOfMeasure,
        limit: usize,
    ) -> Result<MaterialAvailabilityView, MaterialStockRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(storage)?;
        let snapshot =
            material_availability_on_connection(&mut transaction, tenant_id, &[material_id], None)
                .await
                .map_err(storage)?
                .remove(&material_id)
                .unwrap_or_default();
        let fetch = i64::try_from(limit.saturating_add(1)).map_err(storage)?;
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {RESERVATION_COLUMNS} FROM inventory_material_reservations \
             WHERE tenant_id = $1 AND material_id = $2 AND status = 'active' \
             ORDER BY created_at, id LIMIT $3"
        )))
        .bind(tenant_id.0)
        .bind(material_id.0)
        .bind(fetch)
        .fetch_all(&mut *transaction)
        .await
        .map_err(storage)?;
        transaction.commit().await.map_err(storage)?;
        let mut reservations = rows
            .iter()
            .map(parse_reservation)
            .collect::<Result<Vec<_>, _>>()
            .map_err(storage)?;
        let reservations_truncated = reservations.len() > limit;
        reservations.truncate(limit);
        let available = snapshot
            .on_hand
            .checked_sub(snapshot.reserved_total)
            .ok_or(MaterialStockRepositoryError::Storage)?;
        Ok(MaterialAvailabilityView {
            material_id,
            base_unit,
            on_hand: snapshot.on_hand,
            reserved: snapshot.reserved_total,
            available,
            reservations,
            reservations_truncated,
        })
    }
}
