//! Casos de uso, autorização e porta do contexto Product Engineering (ADR-021).

use super::{
    ContentDraft, DraftRevision, EngineeringError, ItemDraft, ItemKind, ItemQuantity,
    OperationMinutes, OperationName, OperationSequence, PlannedLossPercent, RoutingOperation,
    SpecificationVersion, SpecificationVersionId, VersionHeader, VersionNotes,
};
use crate::{
    catalog::VariantId,
    identity::{
        Permission, TenantId, UserId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
    materials::{MaterialId, UnitOfMeasure},
    resources::{MachineId, WorkCenterId},
};
use async_trait::async_trait;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

/// Refinamento de uma entrada inválida (`422`) no contrato HTTP (ADR-016).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ValidationKind {
    General,
    DuplicateMaterial,
    DuplicateSequence,
    QuantityPrecision,
    TooManyEntries,
}

/// Motivo de um conflito (`409`), refinado no contrato HTTP (ADR-016).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConflictKind {
    DraftAlreadyExists,
    InvalidTransition,
    StaleRevision,
    InactiveReference,
    ArchivedVariant,
    UnitNotAllowed,
    MachineWorkCenterMismatch,
    IncompleteSpecification,
    IdempotencyKeyReused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum EngineeringApplicationError {
    #[error("engineering input is invalid")]
    Validation(ValidationKind),
    #[error("authentication is required")]
    Unauthenticated,
    #[error("engineering permission is required")]
    Forbidden,
    #[error("engineering resource was not found")]
    NotFound,
    #[error("engineering operation conflicts with current state")]
    Conflict(ConflictKind),
    #[error("engineering storage is unavailable")]
    Storage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum EngineeringRepositoryError {
    #[error("engineering resource was not found")]
    NotFound,
    #[error("engineering operation conflicts with current state")]
    Conflict(ConflictKind),
    #[error("engineering domain rule failed")]
    Domain(EngineeringError),
    #[error("engineering repository operation failed")]
    Storage,
}

/// Operações do contexto, usadas para decidir a permissão exigida (research R15).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EngineeringOperation {
    /// Listar versões, obter a vigente e obter uma versão.
    Read,
    /// Criar (vazio, revisão, cópia), editar, excluir rascunho, aprovar e tornar obsoleta.
    Manage,
}

/// Permissão exigida por operação: leituras `engineering.read`, escritas `engineering.manage`.
pub const fn required_permission(operation: EngineeringOperation) -> Permission {
    match operation {
        EngineeringOperation::Read => Permission::EngineeringRead,
        EngineeringOperation::Manage => Permission::EngineeringManage,
    }
}

/// Instantes de criação, aprovação e obsolescência (UTC, ISO 8601), gravados pelo banco.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VersionTimestamps {
    pub created_at: String,
    pub approved_at: Option<String>,
    pub obsoleted_at: Option<String>,
}

/// Versão completa (itens e operações) com os instantes das transições.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VersionRecord {
    pub version: SpecificationVersion,
    pub timestamps: VersionTimestamps,
}

/// Versão sem itens nem operações, para a listagem.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VersionSummaryRecord {
    pub header: VersionHeader,
    pub notes: Option<VersionNotes>,
    pub timestamps: VersionTimestamps,
}

impl From<VersionRecord> for VersionSummaryRecord {
    fn from(record: VersionRecord) -> Self {
        Self {
            header: record.version.header().clone(),
            notes: record.version.content().notes().cloned(),
            timestamps: record.timestamps,
        }
    }
}

/// Pedido de criação de rascunho (vazio, revisão ou cópia), já validado; `id` só é usado se a
/// chave de idempotência for nova (research R6).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewVersionRequest {
    pub id: SpecificationVersionId,
    pub idempotency_key: Uuid,
    pub variant_id: VariantId,
    pub source_version_id: Option<SpecificationVersionId>,
    pub notes: Option<VersionNotes>,
}

impl NewVersionRequest {
    /// A repetição da chave só devolve a versão original quando variante, origem e observação
    /// são as mesmas do pedido original.
    pub fn matches(
        &self,
        variant_id: VariantId,
        source_version_id: Option<SpecificationVersionId>,
        notes: Option<&str>,
    ) -> bool {
        self.variant_id == variant_id
            && self.source_version_id == source_version_id
            && self.notes.as_ref().map(VersionNotes::as_str) == notes
    }
}

/// Item como recebido pelo contrato HTTP; validado pelo caso de uso depois da autorização.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ItemInput {
    pub material_id: Uuid,
    pub kind: String,
    pub quantity: String,
    pub unit: String,
    pub planned_loss_percent: String,
}

/// Operação como recebida pelo contrato HTTP.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperationInput {
    pub sequence: i64,
    pub name: String,
    pub work_center_id: Uuid,
    pub machine_id: Option<Uuid>,
    pub setup_minutes: String,
    pub run_minutes_per_unit: String,
}

/// Conteúdo completo de um `PUT` de rascunho, com o número de edição lido.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContentInput {
    pub revision: i64,
    pub notes: Option<String>,
    pub items: Vec<ItemInput>,
    pub operations: Vec<OperationInput>,
}

/// Persistência do contexto. Todo método recebe o tenant autorizado; as transições rodam numa
/// transação curta sob o lock do cabeçalho da variante, leem as referências pelos adapters dos
/// contextos donos, chamam as regras puras do domínio e gravam a auditoria na mesma transação
/// (research R4, R18).
#[async_trait]
pub trait EngineeringRepository: Send + Sync {
    /// Versões da variante por número, sem itens nem operações; `NotFound` quando a variante
    /// não existe no tenant.
    async fn list_versions(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<VersionSummaryRecord>, EngineeringRepositoryError>;
    /// Versão aprovada da variante; `NotFound` quando a variante não existe no tenant.
    async fn current_version(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<Option<VersionRecord>, EngineeringRepositoryError>;
    async fn get_version(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
    ) -> Result<VersionRecord, EngineeringRepositoryError>;
    /// Resolve a chave de idempotência antes de tudo; depois exige variante e origem no tenant,
    /// trava o cabeçalho da variante e aplica `ensure_can_open_draft`.
    async fn create_version(
        &self,
        tenant_id: TenantId,
        request: &NewVersionRequest,
        actor_user_id: UserId,
    ) -> Result<VersionRecord, EngineeringRepositoryError>;
    /// Trava a versão, lê as referências do conteúdo novo e aplica
    /// `SpecificationVersion::replace_content`.
    async fn replace_content(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
        expected: DraftRevision,
        draft: ContentDraft,
        actor_user_id: UserId,
    ) -> Result<VersionRecord, EngineeringRepositoryError>;
    /// Sob o lock do cabeçalho: devolve a versão já aprovada sem gravar; senão aplica
    /// `SpecificationVersion::approve` com o relatório completo e torna obsoleta a vigente
    /// anterior antes de aprovar.
    async fn approve(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
        expected: DraftRevision,
        actor_user_id: UserId,
    ) -> Result<VersionRecord, EngineeringRepositoryError>;
    /// Sob o lock do cabeçalho: devolve a versão já obsoleta sem gravar; senão aplica
    /// `SpecificationVersion::make_obsolete`.
    async fn make_obsolete(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
        actor_user_id: UserId,
    ) -> Result<VersionRecord, EngineeringRepositoryError>;
    /// Sob o lock do cabeçalho: exclui a versão só se `is_deletable`; o número não volta.
    async fn delete_draft(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
        actor_user_id: UserId,
    ) -> Result<(), EngineeringRepositoryError>;
}

#[derive(Clone)]
pub struct EngineeringService {
    identity: IdentityService,
    repository: Arc<dyn EngineeringRepository>,
}

impl EngineeringService {
    pub fn new(identity: IdentityService, repository: Arc<dyn EngineeringRepository>) -> Self {
        Self {
            identity,
            repository,
        }
    }

    /// Versões da variante ordenadas pelo número, paginadas (`limit` 1–100, `offset` ≤ 10.000).
    pub async fn list_versions(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<VersionSummaryRecord>, EngineeringApplicationError> {
        let tenant_id = self.authorize(actor, EngineeringOperation::Read).await?;
        if !crate::application::is_valid_page(limit, offset) {
            return Err(EngineeringApplicationError::Validation(
                ValidationKind::General,
            ));
        }
        self.repository
            .list_versions(tenant_id, variant_id, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn current_version(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
    ) -> Result<Option<VersionRecord>, EngineeringApplicationError> {
        let tenant_id = self.authorize(actor, EngineeringOperation::Read).await?;
        self.repository
            .current_version(tenant_id, variant_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_version(
        &self,
        actor: &AuthenticatedSession,
        id: SpecificationVersionId,
    ) -> Result<VersionRecord, EngineeringApplicationError> {
        let tenant_id = self.authorize(actor, EngineeringOperation::Read).await?;
        self.repository
            .get_version(tenant_id, id)
            .await
            .map_err(map_repository_error)
    }

    /// Cria um rascunho vazio, ou uma revisão/cópia quando há versão de origem. Ordem:
    /// 401 → 403 → 422 → chave de idempotência → 404 → 409 (research R7).
    pub async fn create_version(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
        idempotency_key: Option<Uuid>,
        source_version_id: Option<Uuid>,
        notes: Option<&str>,
    ) -> Result<VersionRecord, EngineeringApplicationError> {
        let tenant_id = self.authorize(actor, EngineeringOperation::Manage).await?;
        let idempotency_key = idempotency_key.ok_or(EngineeringApplicationError::Validation(
            ValidationKind::General,
        ))?;
        let request = NewVersionRequest {
            id: SpecificationVersionId(Uuid::new_v4()),
            idempotency_key,
            variant_id,
            source_version_id: source_version_id.map(SpecificationVersionId),
            notes: VersionNotes::parse(notes).map_err(map_domain_error)?,
        };
        self.repository
            .create_version(tenant_id, &request, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    /// Substitui observação, itens e operações do rascunho (research R5).
    pub async fn replace_content(
        &self,
        actor: &AuthenticatedSession,
        id: SpecificationVersionId,
        input: ContentInput,
    ) -> Result<VersionRecord, EngineeringApplicationError> {
        let tenant_id = self.authorize(actor, EngineeringOperation::Manage).await?;
        let expected = parse_revision(input.revision)?;
        let draft = parse_content(input)?;
        self.repository
            .replace_content(tenant_id, id, expected, draft, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    /// Aprova o rascunho no número de edição lido; repetir sobre a versão já aprovada devolve
    /// a versão sem nova auditoria (FR-028).
    pub async fn approve(
        &self,
        actor: &AuthenticatedSession,
        id: SpecificationVersionId,
        revision: i64,
    ) -> Result<VersionRecord, EngineeringApplicationError> {
        let tenant_id = self.authorize(actor, EngineeringOperation::Manage).await?;
        let expected = parse_revision(revision)?;
        self.repository
            .approve(tenant_id, id, expected, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    /// Torna obsoleta a versão aprovada; repetir sobre a versão já obsoleta devolve a versão
    /// sem nova auditoria (FR-028).
    pub async fn make_obsolete(
        &self,
        actor: &AuthenticatedSession,
        id: SpecificationVersionId,
    ) -> Result<VersionRecord, EngineeringApplicationError> {
        let tenant_id = self.authorize(actor, EngineeringOperation::Manage).await?;
        self.repository
            .make_obsolete(tenant_id, id, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    /// Exclui um rascunho; versões aprovadas e obsoletas são `InvalidTransition`.
    pub async fn delete_draft(
        &self,
        actor: &AuthenticatedSession,
        id: SpecificationVersionId,
    ) -> Result<(), EngineeringApplicationError> {
        let tenant_id = self.authorize(actor, EngineeringOperation::Manage).await?;
        self.repository
            .delete_draft(tenant_id, id, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    /// Exige a permissão da operação no tenant ativo da sessão e devolve esse tenant.
    pub async fn authorize(
        &self,
        actor: &AuthenticatedSession,
        operation: EngineeringOperation,
    ) -> Result<TenantId, EngineeringApplicationError> {
        self.identity
            .require_permission(actor, required_permission(operation))
            .await
            .map_err(map_identity_error)
    }
}

fn parse_revision(value: i64) -> Result<DraftRevision, EngineeringApplicationError> {
    u32::try_from(value)
        .ok()
        .and_then(|value| DraftRevision::new(value).ok())
        .ok_or(EngineeringApplicationError::Validation(
            ValidationKind::General,
        ))
}

fn parse_item(input: ItemInput) -> Result<ItemDraft, EngineeringError> {
    Ok(ItemDraft {
        material_id: MaterialId(input.material_id),
        kind: ItemKind::from_key(&input.kind).ok_or(EngineeringError::InvalidQuantity)?,
        quantity: ItemQuantity::parse(&input.quantity)?,
        unit: UnitOfMeasure::from_code(&input.unit).ok_or(EngineeringError::InvalidQuantity)?,
        planned_loss: PlannedLossPercent::parse(&input.planned_loss_percent)?,
    })
}

fn parse_operation(input: OperationInput) -> Result<RoutingOperation, EngineeringError> {
    RoutingOperation::new(
        OperationSequence::new(input.sequence)?,
        OperationName::parse(&input.name)?,
        WorkCenterId(input.work_center_id),
        input.machine_id.map(MachineId),
        OperationMinutes::parse(&input.setup_minutes)?,
        OperationMinutes::parse(&input.run_minutes_per_unit)?,
    )
}

/// Limites primeiro (sem interpretar listas enormes), depois o formato de cada entrada e por
/// fim as unicidades.
fn parse_content(input: ContentInput) -> Result<ContentDraft, EngineeringApplicationError> {
    if input.items.len() > super::MAX_ITEMS || input.operations.len() > super::MAX_OPERATIONS {
        return Err(map_domain_error(EngineeringError::TooManyEntries));
    }
    let notes = VersionNotes::parse(input.notes.as_deref()).map_err(map_domain_error)?;
    let items = input
        .items
        .into_iter()
        .map(parse_item)
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_domain_error)?;
    let operations = input
        .operations
        .into_iter()
        .map(parse_operation)
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_domain_error)?;
    ContentDraft::new(notes, items, operations).map_err(map_domain_error)
}

fn map_domain_error(error: EngineeringError) -> EngineeringApplicationError {
    use EngineeringApplicationError::{Conflict, NotFound, Validation};
    match error {
        EngineeringError::InvalidQuantity
        | EngineeringError::InvalidLoss
        | EngineeringError::InvalidMinutes
        | EngineeringError::InvalidSequence
        | EngineeringError::InvalidName
        | EngineeringError::InvalidNotes
        | EngineeringError::InvalidRevision => Validation(ValidationKind::General),
        EngineeringError::QuantityPrecision => Validation(ValidationKind::QuantityPrecision),
        EngineeringError::DuplicateMaterial => Validation(ValidationKind::DuplicateMaterial),
        EngineeringError::DuplicateSequence => Validation(ValidationKind::DuplicateSequence),
        EngineeringError::TooManyEntries => Validation(ValidationKind::TooManyEntries),
        EngineeringError::UnitNotAllowed => Conflict(ConflictKind::UnitNotAllowed),
        EngineeringError::InvalidTransition => Conflict(ConflictKind::InvalidTransition),
        EngineeringError::StaleRevision => Conflict(ConflictKind::StaleRevision),
        EngineeringError::IncompleteSpecification => {
            Conflict(ConflictKind::IncompleteSpecification)
        }
        EngineeringError::InactiveReference => Conflict(ConflictKind::InactiveReference),
        EngineeringError::MachineWorkCenterMismatch => {
            Conflict(ConflictKind::MachineWorkCenterMismatch)
        }
        EngineeringError::ArchivedVariant => Conflict(ConflictKind::ArchivedVariant),
        EngineeringError::DraftAlreadyExists => Conflict(ConflictKind::DraftAlreadyExists),
        EngineeringError::ReferenceNotFound => NotFound,
    }
}

fn map_repository_error(error: EngineeringRepositoryError) -> EngineeringApplicationError {
    match error {
        EngineeringRepositoryError::NotFound => EngineeringApplicationError::NotFound,
        EngineeringRepositoryError::Conflict(kind) => EngineeringApplicationError::Conflict(kind),
        EngineeringRepositoryError::Domain(error) => map_domain_error(error),
        EngineeringRepositoryError::Storage => EngineeringApplicationError::Storage,
    }
}

fn map_identity_error(error: IdentityError) -> EngineeringApplicationError {
    match error {
        IdentityError::Unauthenticated => EngineeringApplicationError::Unauthenticated,
        IdentityError::Forbidden | IdentityError::Conflict => {
            EngineeringApplicationError::Forbidden
        }
        IdentityError::Validation => {
            EngineeringApplicationError::Validation(ValidationKind::General)
        }
        IdentityError::Unavailable | IdentityError::Internal => {
            EngineeringApplicationError::Storage
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/engineering/application.rs"]
mod tests;
