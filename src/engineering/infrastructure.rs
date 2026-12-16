//! Persistência PostgreSQL do contexto Product Engineering (ADR-021). Variantes, materiais,
//! conversões, centros e máquinas são lidos só pelos adapters dos contextos donos
//! (`variant_status_on_connection`, `material_unit_profile_on_connection`,
//! `work_center_status_on_connection`, `machine_profile_on_connection`), na mesma transação e
//! com `FOR SHARE`; a auditoria usa `record_audit_event_on_connection` do Identity.

use super::{
    ContentDraft, DraftRevision, ItemDraft, ItemKind, ItemQuantity, MachineReference,
    MaterialReference, OperationMinutes, OperationName, OperationSequence, PlannedLossPercent,
    ReferenceReport, RoutingOperation, SpecificationContent, SpecificationItem,
    SpecificationStatus, SpecificationVersion, SpecificationVersionId, VersionHeader, VersionNotes,
    VersionNumber, VersionOrigin,
    application::{
        ConflictKind, EngineeringRepository, EngineeringRepositoryError, NewVersionRequest,
        VersionRecord, VersionSummaryRecord, VersionTimestamps,
    },
    ensure_can_open_draft,
};
use crate::{
    catalog::{
        VariantId, VariantStatus,
        infrastructure::{variant_exists_on_connection, variant_status_on_connection},
    },
    identity::{TenantId, UserId, infrastructure::record_audit_event_on_connection},
    materials::{MaterialId, UnitOfMeasure, infrastructure::material_unit_profile_on_connection},
    resources::{
        MachineId, ResourceStatus, WorkCenterId,
        infrastructure::{machine_profile_on_connection, work_center_status_on_connection},
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use uuid::Uuid;

#[derive(Clone)]
pub struct PgEngineeringRepository {
    pool: PgPool,
}

impl PgEngineeringRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const ENTITY_TYPE: &str = "specification_version";

/// Registra um evento de auditoria da versão na transação corrente.
async fn insert_engineering_audit_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor_user_id: UserId,
    action: &str,
    version_id: Uuid,
) -> Result<(), EngineeringRepositoryError> {
    record_audit_event_on_connection(
        connection,
        tenant_id,
        actor_user_id,
        action,
        ENTITY_TYPE,
        version_id,
    )
    .await
    .map_err(map_database_error)
}

/// Traduz violações de constraint para os erros do contrato; qualquer outra falha vira
/// `Storage`, sem expor SQL nem valores.
fn map_database_error(error: sqlx::Error) -> EngineeringRepositoryError {
    let Some(database_error) = error.as_database_error() else {
        return EngineeringRepositoryError::Storage;
    };
    match (
        database_error.code().as_deref(),
        database_error.constraint(),
    ) {
        (Some("23505"), Some("engineering_versions_one_draft_per_variant")) => {
            EngineeringRepositoryError::Conflict(ConflictKind::DraftAlreadyExists)
        }
        (Some("23505"), Some("engineering_versions_one_approved_per_variant")) => {
            EngineeringRepositoryError::Conflict(ConflictKind::InvalidTransition)
        }
        (
            Some("23505"),
            Some(
                "engineering_creation_requests_pkey"
                | "engineering_versions_tenant_idempotency_unique",
            ),
        ) => EngineeringRepositoryError::Conflict(ConflictKind::IdempotencyKeyReused),
        (Some("23503"), _) => EngineeringRepositoryError::NotFound,
        _ => EngineeringRepositoryError::Storage,
    }
}

const ACTION_CREATED: &str = "engineering.specification_version.created";
const ACTION_REVISED: &str = "engineering.specification_version.revised";
const ACTION_COPIED: &str = "engineering.specification_version.copied";
const ACTION_UPDATED: &str = "engineering.specification_version.updated";
const ACTION_APPROVED: &str = "engineering.specification_version.approved";
const ACTION_OBSOLETED: &str = "engineering.specification_version.obsoleted";
const ACTION_DELETED: &str = "engineering.specification_version.deleted";

/// Colunas do cabeçalho da versão com os instantes em UTC (ISO 8601).
const VERSION_COLUMNS: &str = "id, tenant_id, variant_id, version_number, status, revision, \
    origin, source_version_id, notes, created_by, approved_by, obsoleted_by, \
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, \
    to_char(approved_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS approved_at, \
    to_char(obsoleted_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS obsoleted_at";

/// Dado persistido que não reconstitui o domínio: falha de armazenamento, sem detalhes.
fn corrupt<T>(_: T) -> EngineeringRepositoryError {
    EngineeringRepositoryError::Storage
}

fn positive_u32(value: i32) -> Result<u32, EngineeringRepositoryError> {
    u32::try_from(value).map_err(corrupt)
}

fn header_from_row(
    row: &PgRow,
) -> Result<(VersionHeader, Option<VersionNotes>, VersionTimestamps), EngineeringRepositoryError> {
    let get_err = map_database_error;
    let status: String = row.try_get("status").map_err(get_err)?;
    let origin: String = row.try_get("origin").map_err(get_err)?;
    let notes: Option<String> = row.try_get("notes").map_err(get_err)?;
    let header = VersionHeader {
        id: SpecificationVersionId(row.try_get("id").map_err(get_err)?),
        tenant_id: TenantId(row.try_get("tenant_id").map_err(get_err)?),
        variant_id: VariantId(row.try_get("variant_id").map_err(get_err)?),
        number: VersionNumber::new(positive_u32(
            row.try_get("version_number").map_err(get_err)?,
        )?)
        .map_err(corrupt)?,
        status: SpecificationStatus::from_key(&status)
            .ok_or(EngineeringRepositoryError::Storage)?,
        revision: DraftRevision::new(positive_u32(row.try_get("revision").map_err(get_err)?)?)
            .map_err(corrupt)?,
        origin: VersionOrigin::from_key(&origin).ok_or(EngineeringRepositoryError::Storage)?,
        source_version_id: row
            .try_get::<Option<Uuid>, _>("source_version_id")
            .map_err(get_err)?
            .map(SpecificationVersionId),
        created_by: UserId(row.try_get("created_by").map_err(get_err)?),
        approved_by: row
            .try_get::<Option<Uuid>, _>("approved_by")
            .map_err(get_err)?
            .map(UserId),
        obsoleted_by: row
            .try_get::<Option<Uuid>, _>("obsoleted_by")
            .map_err(get_err)?
            .map(UserId),
    };
    let notes = VersionNotes::parse(notes.as_deref()).map_err(corrupt)?;
    let timestamps = VersionTimestamps {
        created_at: row.try_get("created_at").map_err(get_err)?,
        approved_at: row.try_get("approved_at").map_err(get_err)?,
        obsoleted_at: row.try_get("obsoleted_at").map_err(get_err)?,
    };
    Ok((header, notes, timestamps))
}

fn unit_from_row(row: &PgRow, column: &str) -> Result<UnitOfMeasure, EngineeringRepositoryError> {
    let code: String = row.try_get(column).map_err(map_database_error)?;
    UnitOfMeasure::from_code(&code).ok_or(EngineeringRepositoryError::Storage)
}

fn decimal_from_row(row: &PgRow, column: &str) -> Result<Decimal, EngineeringRepositoryError> {
    row.try_get::<Decimal, _>(column)
        .map(|value| value.normalize())
        .map_err(map_database_error)
}

fn item_from_row(row: &PgRow) -> Result<SpecificationItem, EngineeringRepositoryError> {
    let kind: String = row.try_get("kind").map_err(map_database_error)?;
    let draft = ItemDraft {
        material_id: MaterialId(row.try_get("material_id").map_err(map_database_error)?),
        kind: ItemKind::from_key(&kind).ok_or(EngineeringRepositoryError::Storage)?,
        quantity: ItemQuantity::new(decimal_from_row(row, "quantity")?).map_err(corrupt)?,
        unit: unit_from_row(row, "unit_code")?,
        planned_loss: PlannedLossPercent::new(decimal_from_row(row, "planned_loss_percent")?)
            .map_err(corrupt)?,
    };
    SpecificationItem::restore(
        draft,
        unit_from_row(row, "base_unit_code")?,
        decimal_from_row(row, "base_quantity")?,
    )
    .map_err(corrupt)
}

fn operation_from_row(row: &PgRow) -> Result<RoutingOperation, EngineeringRepositoryError> {
    let sequence: i16 = row.try_get("sequence").map_err(map_database_error)?;
    let name: String = row.try_get("name").map_err(map_database_error)?;
    RoutingOperation::new(
        OperationSequence::new(i64::from(sequence)).map_err(corrupt)?,
        OperationName::parse(&name).map_err(corrupt)?,
        WorkCenterId(row.try_get("work_center_id").map_err(map_database_error)?),
        row.try_get::<Option<Uuid>, _>("machine_id")
            .map_err(map_database_error)?
            .map(MachineId),
        OperationMinutes::new(decimal_from_row(row, "setup_minutes")?).map_err(corrupt)?,
        OperationMinutes::new(decimal_from_row(row, "run_minutes_per_unit")?).map_err(corrupt)?,
    )
    .map_err(corrupt)
}

/// Lê a versão com itens (por posição) e operações (por sequência). Com `lock`, a linha da
/// versão fica travada com `FOR UPDATE` até o fim da transação.
async fn load_version(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    id: SpecificationVersionId,
    lock: bool,
) -> Result<VersionRecord, EngineeringRepositoryError> {
    let lock_clause = if lock { " FOR UPDATE" } else { "" };
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {VERSION_COLUMNS} FROM engineering_specification_versions \
         WHERE tenant_id = $1 AND id = $2{lock_clause}"
    )))
    .bind(tenant_id.0)
    .bind(id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    .ok_or(EngineeringRepositoryError::NotFound)?;
    let (header, notes, timestamps) = header_from_row(&row)?;
    let items = sqlx::query(
        "SELECT material_id, kind, quantity, unit_code, base_unit_code, base_quantity, \
         planned_loss_percent FROM engineering_specification_items \
         WHERE tenant_id = $1 AND version_id = $2 ORDER BY position",
    )
    .bind(tenant_id.0)
    .bind(id.0)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?
    .iter()
    .map(item_from_row)
    .collect::<Result<Vec<_>, _>>()?;
    let operations = sqlx::query(
        "SELECT sequence, name, work_center_id, machine_id, setup_minutes, run_minutes_per_unit \
         FROM engineering_specification_operations \
         WHERE tenant_id = $1 AND version_id = $2 ORDER BY sequence",
    )
    .bind(tenant_id.0)
    .bind(id.0)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_database_error)?
    .iter()
    .map(operation_from_row)
    .collect::<Result<Vec<_>, _>>()?;
    let content = SpecificationContent::new(notes, items, operations).map_err(corrupt)?;
    Ok(VersionRecord {
        version: SpecificationVersion::restore(header, content),
        timestamps,
    })
}

/// Grava itens e operações do conteúdo (a versão precisa estar em rascunho).
async fn insert_content(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    id: SpecificationVersionId,
    content: &SpecificationContent,
) -> Result<(), EngineeringRepositoryError> {
    for (index, item) in content.items().iter().enumerate() {
        let position = i16::try_from(index + 1).map_err(corrupt)?;
        sqlx::query(
            "INSERT INTO engineering_specification_items \
             (tenant_id, version_id, material_id, position, kind, quantity, unit_code, \
              base_unit_code, base_quantity, planned_loss_percent) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(tenant_id.0)
        .bind(id.0)
        .bind(item.material_id().0)
        .bind(position)
        .bind(item.kind().key())
        .bind(item.quantity().value())
        .bind(item.unit().code())
        .bind(item.base_unit().code())
        .bind(item.base_quantity())
        .bind(item.planned_loss().value())
        .execute(&mut *connection)
        .await
        .map_err(map_database_error)?;
    }
    for operation in content.operations() {
        sqlx::query(
            "INSERT INTO engineering_specification_operations \
             (tenant_id, version_id, sequence, name, work_center_id, machine_id, setup_minutes, \
              run_minutes_per_unit) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(tenant_id.0)
        .bind(id.0)
        .bind(i16::try_from(operation.sequence().value()).map_err(corrupt)?)
        .bind(operation.name().as_str())
        .bind(operation.work_center_id().0)
        .bind(operation.machine_id().map(|machine| machine.0))
        .bind(operation.setup_minutes().value())
        .bind(operation.run_minutes_per_unit().value())
        .execute(&mut *connection)
        .await
        .map_err(map_database_error)?;
    }
    Ok(())
}

/// Relatório das referências pelos adapters dos contextos donos (`FOR SHARE`). Referência
/// ausente do tenant fica fora do relatório; o domínio a trata como inexistente.
async fn reference_report(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_archived: bool,
    materials: impl Iterator<Item = (MaterialId, UnitOfMeasure)>,
    operations: &[RoutingOperation],
) -> Result<ReferenceReport, EngineeringRepositoryError> {
    let mut report = ReferenceReport::new(variant_archived);
    for (material_id, unit) in materials {
        if let Some(profile) =
            material_unit_profile_on_connection(connection, tenant_id, material_id, unit)
                .await
                .map_err(map_database_error)?
        {
            report.add_material(
                material_id,
                unit,
                MaterialReference {
                    active: profile.active,
                    base_unit: profile.base_unit,
                    unit_allowed: profile.unit_allowed,
                },
            );
        }
    }
    for operation in operations {
        let work_center_id = operation.work_center_id();
        if let Some(status) =
            work_center_status_on_connection(connection, tenant_id, work_center_id)
                .await
                .map_err(map_database_error)?
        {
            report.add_work_center(work_center_id, status == ResourceStatus::Active);
        }
        if let Some(machine_id) = operation.machine_id()
            && let Some(profile) = machine_profile_on_connection(connection, tenant_id, machine_id)
                .await
                .map_err(map_database_error)?
        {
            report.add_machine(
                machine_id,
                MachineReference {
                    active: profile.status == ResourceStatus::Active,
                    work_center_id: profile.work_center_id,
                },
            );
        }
    }
    Ok(report)
}

/// Pedido de criação já registrado para a chave: devolve a versão original quando o pedido é o
/// mesmo e ela ainda existe; senão `IdempotencyKeyReused` (research R6).
async fn replay_creation(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    request: &NewVersionRequest,
) -> Result<Option<VersionRecord>, EngineeringRepositoryError> {
    let row = sqlx::query(
        "SELECT variant_id, source_version_id, notes, version_id \
         FROM engineering_creation_requests WHERE tenant_id = $1 AND idempotency_key = $2",
    )
    .bind(tenant_id.0)
    .bind(request.idempotency_key)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let variant_id = VariantId(row.try_get("variant_id").map_err(map_database_error)?);
    let source_version_id: Option<Uuid> = row
        .try_get("source_version_id")
        .map_err(map_database_error)?;
    let notes: Option<String> = row.try_get("notes").map_err(map_database_error)?;
    let version_id: Option<Uuid> = row.try_get("version_id").map_err(map_database_error)?;
    let same = request.matches(
        variant_id,
        source_version_id.map(SpecificationVersionId),
        notes.as_deref(),
    );
    match (same, version_id) {
        (true, Some(version_id)) => load_version(
            connection,
            tenant_id,
            SpecificationVersionId(version_id),
            false,
        )
        .await
        .map(Some),
        _ => Err(EngineeringRepositoryError::Conflict(
            ConflictKind::IdempotencyKeyReused,
        )),
    }
}

/// Trava o cabeçalho da variante (criado se preciso) e devolve o próximo número de versão.
async fn lock_variant_header(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
) -> Result<i32, EngineeringRepositoryError> {
    sqlx::query(
        "INSERT INTO engineering_variant_specifications (tenant_id, variant_id) \
         VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(tenant_id.0)
    .bind(variant_id.0)
    .execute(&mut *connection)
    .await
    .map_err(map_database_error)?;
    sqlx::query_scalar(
        "SELECT next_version_number FROM engineering_variant_specifications \
         WHERE tenant_id = $1 AND variant_id = $2 FOR UPDATE",
    )
    .bind(tenant_id.0)
    .bind(variant_id.0)
    .fetch_one(&mut *connection)
    .await
    .map_err(map_database_error)
}

async fn variant_archived(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
) -> Result<bool, EngineeringRepositoryError> {
    let status = variant_status_on_connection(connection, tenant_id, variant_id)
        .await
        .map_err(map_database_error)?
        .ok_or(EngineeringRepositoryError::NotFound)?;
    Ok(status == VariantStatus::Archived)
}

/// Trava o cabeçalho da variante da versão e depois a própria versão (`FOR UPDATE`), na ordem
/// usada por todas as transições da variante.
async fn lock_version_for_transition(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    id: SpecificationVersionId,
) -> Result<VersionRecord, EngineeringRepositoryError> {
    let variant_id: Uuid = sqlx::query_scalar(
        "SELECT variant_id FROM engineering_specification_versions \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.0)
    .bind(id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    .ok_or(EngineeringRepositoryError::NotFound)?;
    lock_variant_header(connection, tenant_id, VariantId(variant_id)).await?;
    load_version(connection, tenant_id, id, true).await
}

fn domain(error: super::EngineeringError) -> EngineeringRepositoryError {
    EngineeringRepositoryError::Domain(error)
}

/// Item da versão vigente, com a quantidade já na unidade-base (porta de leitura para Costing).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CurrentSpecificationItem {
    pub position: u16,
    pub material_id: MaterialId,
    pub kind: ItemKind,
    pub base_quantity: Decimal,
    pub planned_loss_percent: Decimal,
}

/// Operação do roteiro da versão vigente (porta de leitura para Costing).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CurrentSpecificationOperation {
    pub sequence: u16,
    pub name: String,
    pub work_center_id: WorkCenterId,
    pub machine_id: Option<MachineId>,
    pub setup_minutes: Decimal,
    pub run_minutes_per_unit: Decimal,
}

/// Versão aprovada (vigente) da ficha de uma variante, com itens por posição e operações por
/// sequência (porta de leitura para Costing, ADR-022).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CurrentSpecification {
    pub version_id: SpecificationVersionId,
    pub version_number: u32,
    pub items: Vec<CurrentSpecificationItem>,
    pub operations: Vec<CurrentSpecificationOperation>,
}

fn adapter_error(message: &str) -> sqlx::Error {
    sqlx::Error::Protocol(message.to_owned())
}

/// Versão vigente da ficha da variante do tenant, sem lock (leitura para cálculo); `None`
/// quando a variante não tem versão aprovada.
pub(crate) async fn current_specification_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
) -> Result<Option<CurrentSpecification>, sqlx::Error> {
    Ok(
        current_specifications_on_connection(connection, tenant_id, &[variant_id])
            .await?
            .remove(&variant_id),
    )
}

/// Versões vigentes das fichas das variantes do tenant, em lote (três consultas), sem lock;
/// variante sem versão aprovada não aparece no mapa.
pub(crate) async fn current_specifications_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_ids: &[VariantId],
) -> Result<std::collections::HashMap<VariantId, CurrentSpecification>, sqlx::Error> {
    let ids: Vec<Uuid> = variant_ids.iter().map(|id| id.0).collect();
    let versions = sqlx::query(
        "SELECT id, variant_id, version_number FROM engineering_specification_versions \
         WHERE tenant_id = $1 AND variant_id = ANY($2) AND status = 'approved'",
    )
    .bind(tenant_id.0)
    .bind(&ids)
    .fetch_all(&mut *connection)
    .await?;
    let mut by_version = std::collections::HashMap::new();
    for row in &versions {
        let version_id: Uuid = row.try_get("id")?;
        let variant_id = VariantId(row.try_get("variant_id")?);
        let version_number: i32 = row.try_get("version_number")?;
        by_version.insert(
            version_id,
            (
                variant_id,
                CurrentSpecification {
                    version_id: SpecificationVersionId(version_id),
                    version_number: u32::try_from(version_number)
                        .map_err(|_| adapter_error("invalid version number"))?,
                    items: Vec::new(),
                    operations: Vec::new(),
                },
            ),
        );
    }
    let version_ids: Vec<Uuid> = by_version.keys().copied().collect();
    let items = sqlx::query(
        "SELECT version_id, position, material_id, kind, base_quantity, planned_loss_percent \
         FROM engineering_specification_items \
         WHERE tenant_id = $1 AND version_id = ANY($2) ORDER BY version_id, position",
    )
    .bind(tenant_id.0)
    .bind(&version_ids)
    .fetch_all(&mut *connection)
    .await?;
    for row in &items {
        let version_id: Uuid = row.try_get("version_id")?;
        let position: i16 = row.try_get("position")?;
        let kind: String = row.try_get("kind")?;
        let item = CurrentSpecificationItem {
            position: u16::try_from(position).map_err(|_| adapter_error("invalid position"))?,
            material_id: MaterialId(row.try_get("material_id")?),
            kind: ItemKind::from_key(&kind).ok_or_else(|| adapter_error("unknown item kind"))?,
            base_quantity: row.try_get("base_quantity")?,
            planned_loss_percent: row.try_get("planned_loss_percent")?,
        };
        if let Some((_, specification)) = by_version.get_mut(&version_id) {
            specification.items.push(item);
        }
    }
    let operations = sqlx::query(
        "SELECT version_id, sequence, name, work_center_id, machine_id, setup_minutes, \
         run_minutes_per_unit FROM engineering_specification_operations \
         WHERE tenant_id = $1 AND version_id = ANY($2) ORDER BY version_id, sequence",
    )
    .bind(tenant_id.0)
    .bind(&version_ids)
    .fetch_all(&mut *connection)
    .await?;
    for row in &operations {
        let version_id: Uuid = row.try_get("version_id")?;
        let sequence: i16 = row.try_get("sequence")?;
        let machine_id: Option<Uuid> = row.try_get("machine_id")?;
        let operation = CurrentSpecificationOperation {
            sequence: u16::try_from(sequence).map_err(|_| adapter_error("invalid sequence"))?,
            name: row.try_get("name")?,
            work_center_id: WorkCenterId(row.try_get("work_center_id")?),
            machine_id: machine_id.map(MachineId),
            setup_minutes: row.try_get("setup_minutes")?,
            run_minutes_per_unit: row.try_get("run_minutes_per_unit")?,
        };
        if let Some((_, specification)) = by_version.get_mut(&version_id) {
            specification.operations.push(operation);
        }
    }
    Ok(by_version.into_values().collect())
}

#[async_trait]
impl EngineeringRepository for PgEngineeringRepository {
    async fn list_versions(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<VersionSummaryRecord>, EngineeringRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        if !variant_exists_on_connection(&mut connection, tenant_id, variant_id)
            .await
            .map_err(map_database_error)?
        {
            return Err(EngineeringRepositoryError::NotFound);
        }
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {VERSION_COLUMNS} FROM engineering_specification_versions \
             WHERE tenant_id = $1 AND variant_id = $2 \
             ORDER BY version_number LIMIT $3 OFFSET $4"
        )))
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&mut *connection)
        .await
        .map_err(map_database_error)?;
        rows.iter()
            .map(|row| {
                let (header, notes, timestamps) = header_from_row(row)?;
                Ok(VersionSummaryRecord {
                    header,
                    notes,
                    timestamps,
                })
            })
            .collect()
    }

    async fn current_version(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<Option<VersionRecord>, EngineeringRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        if !variant_exists_on_connection(&mut connection, tenant_id, variant_id)
            .await
            .map_err(map_database_error)?
        {
            return Err(EngineeringRepositoryError::NotFound);
        }
        let current: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM engineering_specification_versions \
             WHERE tenant_id = $1 AND variant_id = $2 AND status = 'approved'",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .fetch_optional(&mut *connection)
        .await
        .map_err(map_database_error)?;
        match current {
            Some(id) => load_version(
                &mut connection,
                tenant_id,
                SpecificationVersionId(id),
                false,
            )
            .await
            .map(Some),
            None => Ok(None),
        }
    }

    async fn get_version(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
    ) -> Result<VersionRecord, EngineeringRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        load_version(&mut connection, tenant_id, id, false).await
    }

    async fn create_version(
        &self,
        tenant_id: TenantId,
        request: &NewVersionRequest,
        actor_user_id: UserId,
    ) -> Result<VersionRecord, EngineeringRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        if let Some(original) = replay_creation(&mut transaction, tenant_id, request).await? {
            return Ok(original);
        }
        let archived = variant_archived(&mut transaction, tenant_id, request.variant_id).await?;
        let source = match request.source_version_id {
            Some(source_id) => {
                Some(load_version(&mut transaction, tenant_id, source_id, false).await?)
            }
            None => None,
        };
        let next_number =
            lock_variant_header(&mut transaction, tenant_id, request.variant_id).await?;
        // Pedido concorrente com a mesma chave pode ter terminado enquanto esperávamos o lock.
        if let Some(original) = replay_creation(&mut transaction, tenant_id, request).await? {
            return Ok(original);
        }
        let has_draft: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engineering_specification_versions \
             WHERE tenant_id = $1 AND variant_id = $2 AND status = 'draft')",
        )
        .bind(tenant_id.0)
        .bind(request.variant_id.0)
        .fetch_one(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        ensure_can_open_draft(archived, has_draft).map_err(domain)?;
        let number = VersionNumber::new(positive_u32(next_number)?).map_err(domain)?;
        let version = match &source {
            Some(source) => SpecificationVersion::derive_from(
                &source.version,
                request.id,
                request.variant_id,
                number,
                request.notes.clone(),
                actor_user_id,
            ),
            None => SpecificationVersion::new_draft(
                request.id,
                tenant_id,
                request.variant_id,
                number,
                request.notes.clone(),
                actor_user_id,
            ),
        };
        let header = version.header();
        sqlx::query(
            "UPDATE engineering_variant_specifications \
             SET next_version_number = next_version_number + 1 \
             WHERE tenant_id = $1 AND variant_id = $2",
        )
        .bind(tenant_id.0)
        .bind(request.variant_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        sqlx::query(
            "INSERT INTO engineering_specification_versions \
             (id, tenant_id, variant_id, version_number, status, revision, origin, \
              source_version_id, notes, creation_idempotency_key, created_by) \
             VALUES ($1, $2, $3, $4, 'draft', $5, $6, $7, $8, $9, $10)",
        )
        .bind(header.id.0)
        .bind(tenant_id.0)
        .bind(header.variant_id.0)
        .bind(next_number)
        .bind(i32::try_from(header.revision.value()).map_err(corrupt)?)
        .bind(header.origin.key())
        .bind(header.source_version_id.map(|source| source.0))
        .bind(version.content().notes().map(VersionNotes::as_str))
        .bind(request.idempotency_key)
        .bind(actor_user_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_content(&mut transaction, tenant_id, header.id, version.content()).await?;
        sqlx::query(
            "INSERT INTO engineering_creation_requests \
             (tenant_id, idempotency_key, variant_id, source_version_id, notes, version_id) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(tenant_id.0)
        .bind(request.idempotency_key)
        .bind(request.variant_id.0)
        .bind(request.source_version_id.map(|source| source.0))
        .bind(request.notes.as_ref().map(VersionNotes::as_str))
        .bind(header.id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        let action = match header.origin {
            VersionOrigin::Empty => ACTION_CREATED,
            VersionOrigin::Revision => ACTION_REVISED,
            VersionOrigin::Copy => ACTION_COPIED,
        };
        insert_engineering_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            action,
            header.id.0,
        )
        .await?;
        let record = load_version(&mut transaction, tenant_id, header.id, false).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn replace_content(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
        expected: DraftRevision,
        draft: ContentDraft,
        actor_user_id: UserId,
    ) -> Result<VersionRecord, EngineeringRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let mut version = load_version(&mut transaction, tenant_id, id, true)
            .await?
            .version;
        let report = reference_report(
            &mut transaction,
            tenant_id,
            false,
            draft
                .items()
                .iter()
                .map(|item| (item.material_id, item.unit)),
            draft.operations(),
        )
        .await?;
        version
            .replace_content(expected, draft, &report)
            .map_err(domain)?;
        sqlx::query(
            "UPDATE engineering_specification_versions SET notes = $3, revision = $4 \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(id.0)
        .bind(version.content().notes().map(VersionNotes::as_str))
        .bind(i32::try_from(version.header().revision.value()).map_err(corrupt)?)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        for statement in [
            "DELETE FROM engineering_specification_items WHERE tenant_id = $1 AND version_id = $2",
            "DELETE FROM engineering_specification_operations \
             WHERE tenant_id = $1 AND version_id = $2",
        ] {
            sqlx::query(statement)
                .bind(tenant_id.0)
                .bind(id.0)
                .execute(&mut *transaction)
                .await
                .map_err(map_database_error)?;
        }
        insert_content(&mut transaction, tenant_id, id, version.content()).await?;
        insert_engineering_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            ACTION_UPDATED,
            id.0,
        )
        .await?;
        let record = load_version(&mut transaction, tenant_id, id, false).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn approve(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
        expected: DraftRevision,
        actor_user_id: UserId,
    ) -> Result<VersionRecord, EngineeringRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let record = lock_version_for_transition(&mut transaction, tenant_id, id).await?;
        if record.version.header().status == SpecificationStatus::Approved {
            return Ok(record);
        }
        let mut version = record.version;
        let variant_id = version.header().variant_id;
        let archived = variant_archived(&mut transaction, tenant_id, variant_id).await?;
        let report = reference_report(
            &mut transaction,
            tenant_id,
            archived,
            version
                .content()
                .items()
                .iter()
                .map(|item| (item.material_id(), item.unit())),
            version.content().operations(),
        )
        .await?;
        version
            .approve(expected, actor_user_id, &report)
            .map_err(domain)?;
        let previous: Option<Uuid> = sqlx::query_scalar(
            "UPDATE engineering_specification_versions \
             SET status = 'obsolete', obsoleted_by = $3, obsoleted_at = now() \
             WHERE tenant_id = $1 AND variant_id = $2 AND status = 'approved' RETURNING id",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .bind(actor_user_id.0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        if let Some(previous) = previous {
            insert_engineering_audit_on_connection(
                &mut transaction,
                tenant_id,
                actor_user_id,
                ACTION_OBSOLETED,
                previous,
            )
            .await?;
        }
        sqlx::query(
            "UPDATE engineering_specification_versions \
             SET status = 'approved', approved_by = $3, approved_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(id.0)
        .bind(actor_user_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_engineering_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            ACTION_APPROVED,
            id.0,
        )
        .await?;
        let record = load_version(&mut transaction, tenant_id, id, false).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn make_obsolete(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
        actor_user_id: UserId,
    ) -> Result<VersionRecord, EngineeringRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let record = lock_version_for_transition(&mut transaction, tenant_id, id).await?;
        if record.version.header().status == SpecificationStatus::Obsolete {
            return Ok(record);
        }
        let mut version = record.version;
        version.make_obsolete(actor_user_id).map_err(domain)?;
        sqlx::query(
            "UPDATE engineering_specification_versions \
             SET status = 'obsolete', obsoleted_by = $3, obsoleted_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(id.0)
        .bind(actor_user_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_engineering_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            ACTION_OBSOLETED,
            id.0,
        )
        .await?;
        let record = load_version(&mut transaction, tenant_id, id, false).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn delete_draft(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
        actor_user_id: UserId,
    ) -> Result<(), EngineeringRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let record = lock_version_for_transition(&mut transaction, tenant_id, id).await?;
        if !record.version.is_deletable() {
            return Err(domain(super::EngineeringError::InvalidTransition));
        }
        // Itens e operações saem em cascata; a origem de cópias/revisões e o pedido de criação
        // ficam nulos (ON DELETE SET NULL).
        sqlx::query(
            "DELETE FROM engineering_specification_versions WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_engineering_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            ACTION_DELETED,
            id.0,
        )
        .await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(())
    }
}
