//! Casos de uso, autorização e porta de persistência do contexto Production (ADR-023).
//!
//! Entradas chegam como valores primitivos para que a validação aconteça depois da
//! autorização (`401` → `403` → `422` → chave → `404` → `409`). As regras de transição são do
//! domínio e rodam dentro da transação do adapter, que lê os outros contextos pelos adapters
//! dos donos (research R2).

use super::{
    CancellationReason, CivilDate, OrderNote, OrderQuantity, OrderTerms, ProductionError,
    ProductionOperationId, ProductionOrder, ProductionOrderId, ProductionOrderStatus,
};
use crate::{
    catalog::VariantId,
    engineering::SpecificationVersionId,
    identity::{
        Permission, TenantId, UserId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
    inventory::reservation::MaterialReservationRecord,
    materials::MaterialId,
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

/// Motivo de um conflito, refinado no contrato HTTP (ADR-016, research R12).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConflictKind {
    InvalidTransition,
    StaleRevision,
    NoCurrentSpecification,
    SpecificationNotCurrent,
    ArchivedVariant,
    InactiveReference,
    NoStandardCost,
    InsufficientAvailability,
    NotPlanned,
    IdempotencyKeyReused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ProductionApplicationError {
    #[error("production input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("production permission is required")]
    Forbidden,
    #[error("resource was not found")]
    NotFound,
    #[error("production operation conflicts with current state")]
    Conflict(ConflictKind),
    #[error("production storage is unavailable")]
    Storage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ProductionRepositoryError {
    #[error("resource was not found")]
    NotFound,
    #[error("production operation conflicts with current state")]
    Conflict(ConflictKind),
    #[error("production domain rule failed")]
    Domain(ProductionError),
    #[error("production repository operation failed")]
    Storage,
}

/// Operações do contexto, usadas para decidir as permissões exigidas (research R11).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProductionOperation {
    /// Consultar ordens e disponibilidade.
    Read,
    /// Criar, editar, atualizar a especificação, planejar, liberar e cancelar.
    Manage,
}

/// Permissões exigidas por operação; todas precisam estar presentes.
pub const fn required_permissions(operation: ProductionOperation) -> &'static [Permission] {
    match operation {
        ProductionOperation::Read => &[Permission::ProductionRead],
        ProductionOperation::Manage => &[Permission::ProductionRead, Permission::ProductionManage],
    }
}

/// Autor e instante (UTC, ISO 8601) de uma etapa da ordem.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActorStamp {
    pub user_id: UserId,
    pub at: String,
}

/// Ordem gravada: agregado, identificadores das operações (na mesma ordem de
/// `order.operations`), reservas da ordem e autoria de cada etapa.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductionOrderRecord {
    pub order: ProductionOrder,
    pub operation_ids: Vec<ProductionOperationId>,
    pub reservations: Vec<MaterialReservationRecord>,
    pub created: ActorStamp,
    pub planned: Option<ActorStamp>,
    pub released: Option<ActorStamp>,
    pub cancelled: Option<ActorStamp>,
}

/// Linha da lista de ordens.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductionOrderSummaryRecord {
    pub id: ProductionOrderId,
    pub number: u32,
    pub variant_id: VariantId,
    pub quantity: u32,
    pub due_date: Option<CivilDate>,
    pub status: ProductionOrderStatus,
    pub specification_version_id: SpecificationVersionId,
    pub specification_version_number: u32,
    pub created_at: String,
}

impl ProductionOrderSummaryRecord {
    pub fn from_record(record: &ProductionOrderRecord) -> Self {
        let order = &record.order;
        Self {
            id: order.id,
            number: order.number.value(),
            variant_id: order.variant_id,
            quantity: order.quantity.value(),
            due_date: order.due_date,
            status: order.status,
            specification_version_id: order.specification_version_id,
            specification_version_number: order.specification_version_number,
            created_at: record.created.at.clone(),
        }
    }
}

/// Pedido de criação já validado; `id` só é usado se a chave for nova.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewProductionOrder {
    pub id: ProductionOrderId,
    pub idempotency_key: Uuid,
    pub variant_id: VariantId,
    pub terms: OrderTerms,
}

impl NewProductionOrder {
    /// A repetição da chave só devolve a ordem original quando o pedido é o mesmo (variante,
    /// quantidade, prazo e observação; research R8).
    pub fn matches(&self, existing: &ProductionOrder) -> bool {
        existing.variant_id == self.variant_id
            && existing.quantity == self.terms.quantity
            && existing.due_date == self.terms.due_date
            && existing.note == self.terms.note
    }
}

/// Filtro validado da lista de ordens.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderFilter {
    pub status: Option<ProductionOrderStatus>,
    pub variant_id: Option<VariantId>,
    pub due_from: Option<CivilDate>,
    pub due_to: Option<CivilDate>,
    pub limit: u32,
    pub offset: u32,
}

/// Leitura bruta de disponibilidade de um material da ordem.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AvailabilitySourceLine {
    pub material_id: MaterialId,
    pub required_quantity: Decimal,
    pub on_hand: Decimal,
    /// Reservas ativas de todas as origens, inclusive a desta ordem.
    pub reserved_total: Decimal,
    /// Reservas ativas desta ordem.
    pub reserved_for_order: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderAvailabilitySource {
    pub order_id: ProductionOrderId,
    pub status: ProductionOrderStatus,
    pub materials: Vec<AvailabilitySourceLine>,
}

/// Disponibilidade de um material para a ordem.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialAvailabilityLine {
    pub material_id: MaterialId,
    pub required_quantity: Decimal,
    pub on_hand: Decimal,
    pub reserved_by_others: Decimal,
    pub reserved_for_order: Decimal,
    /// `on_hand − reserved_by_others`; pode ser negativo.
    pub available_for_order: Decimal,
    /// `max(0, required_quantity − available_for_order)`.
    pub shortage: Decimal,
}

impl MaterialAvailabilityLine {
    fn from_source(source: &AvailabilitySourceLine) -> Result<Self, ProductionApplicationError> {
        let reserved_by_others = source
            .reserved_total
            .checked_sub(source.reserved_for_order)
            .ok_or(ProductionApplicationError::Storage)?;
        let available_for_order = source
            .on_hand
            .checked_sub(reserved_by_others)
            .ok_or(ProductionApplicationError::Storage)?;
        let shortage = source
            .required_quantity
            .checked_sub(available_for_order)
            .ok_or(ProductionApplicationError::Storage)?
            .max(Decimal::ZERO);
        Ok(Self {
            material_id: source.material_id,
            required_quantity: source.required_quantity,
            on_hand: source.on_hand,
            reserved_by_others,
            reserved_for_order: source.reserved_for_order,
            available_for_order,
            shortage,
        })
    }
}

/// Disponibilidade dos materiais de uma ordem planejada ou liberada (FR-015).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderAvailability {
    pub order_id: ProductionOrderId,
    pub status: ProductionOrderStatus,
    pub releasable: bool,
    pub materials: Vec<MaterialAvailabilityLine>,
}

/// Persistência do contexto. Todo método recebe o tenant autorizado; toda mutação efetiva grava
/// a auditoria na mesma transação; repetições idempotentes não gravam nada.
#[async_trait]
pub trait ProductionRepository: Send + Sync {
    /// Cria em `draft` (research R7/R8): advisory lock da chave e verificação de idempotência
    /// antes das regras; variante ativa com versão vigente; número sequencial da loja.
    async fn create_order(
        &self,
        tenant_id: TenantId,
        request: &NewProductionOrder,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError>;
    /// Substitui os campos editáveis do rascunho sob lock, conferindo a revisão.
    async fn update_draft(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        expected_revision: u32,
        terms: &OrderTerms,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError>;
    /// Reaponta o rascunho para a versão vigente da variante.
    async fn refresh_specification(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        expected_revision: u32,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError>;
    /// Planeja: congela materiais e operações da versão vigente.
    async fn plan_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        expected_revision: u32,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError>;
    /// Libera reservando tudo ou nada e congelando o custo padrão vigente (research R10).
    async fn release_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError>;
    /// Cancela e libera as reservas ativas na mesma transação.
    async fn cancel_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        reason: &CancellationReason,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError>;
    async fn get_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError>;
    /// Ordens do tenant por número decrescente.
    async fn list_orders(
        &self,
        tenant_id: TenantId,
        filter: &OrderFilter,
    ) -> Result<Vec<ProductionOrderSummaryRecord>, ProductionRepositoryError>;
    /// Necessidade, saldo e reservas de cada material da ordem, sem lock.
    async fn order_availability(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
    ) -> Result<OrderAvailabilitySource, ProductionRepositoryError>;
}

/// Dados da criação como chegam do contrato.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreateOrderInput {
    pub variant_id: VariantId,
    pub quantity: i64,
    pub due_date: Option<String>,
    pub note: Option<String>,
}

/// Substituição completa dos campos editáveis; prazo ou observação ausentes são apagados.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdateOrderInput {
    pub revision: i64,
    pub quantity: i64,
    pub due_date: Option<String>,
    pub note: Option<String>,
}

/// Filtros da lista como chegam do contrato.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderListQuery {
    pub status: Option<String>,
    pub variant_id: Option<VariantId>,
    pub due_from: Option<String>,
    pub due_to: Option<String>,
    pub limit: u32,
    pub offset: u32,
}

#[derive(Clone)]
pub struct ProductionService {
    identity: IdentityService,
    repository: Arc<dyn ProductionRepository>,
}

impl ProductionService {
    pub fn new(identity: IdentityService, repository: Arc<dyn ProductionRepository>) -> Self {
        Self {
            identity,
            repository,
        }
    }

    /// Exige todas as permissões da operação no tenant ativo da sessão e devolve esse tenant.
    pub async fn authorize(
        &self,
        actor: &AuthenticatedSession,
        operation: ProductionOperation,
    ) -> Result<TenantId, ProductionApplicationError> {
        let mut tenant_id = None;
        for permission in required_permissions(operation) {
            let authorized = self
                .identity
                .require_permission(actor, *permission)
                .await
                .map_err(map_identity_error)?;
            tenant_id = Some(authorized);
        }
        tenant_id.ok_or(ProductionApplicationError::Forbidden)
    }

    fn repository(&self) -> &dyn ProductionRepository {
        self.repository.as_ref()
    }
}

/// Criação, edição, atualização da especificação e planejamento (US2).
impl ProductionService {
    pub async fn create_order(
        &self,
        actor: &AuthenticatedSession,
        idempotency_key: Option<Uuid>,
        input: CreateOrderInput,
    ) -> Result<ProductionOrderRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Manage).await?;
        let terms = parse_terms(input.quantity, input.due_date, input.note)?;
        let idempotency_key = idempotency_key.ok_or(ProductionApplicationError::Validation)?;
        let request = NewProductionOrder {
            id: ProductionOrderId(Uuid::new_v4()),
            idempotency_key,
            variant_id: input.variant_id,
            terms,
        };
        self.repository()
            .create_order(tenant_id, &request, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn update_draft(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        input: UpdateOrderInput,
    ) -> Result<ProductionOrderRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Manage).await?;
        let revision = parse_revision(input.revision)?;
        let terms = parse_terms(input.quantity, input.due_date, input.note)?;
        self.repository()
            .update_draft(tenant_id, order_id, revision, &terms, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn refresh_specification(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        revision: i64,
    ) -> Result<ProductionOrderRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Manage).await?;
        let revision = parse_revision(revision)?;
        self.repository()
            .refresh_specification(tenant_id, order_id, revision, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn plan_order(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        revision: i64,
    ) -> Result<ProductionOrderRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Manage).await?;
        let revision = parse_revision(revision)?;
        self.repository()
            .plan_order(tenant_id, order_id, revision, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_order(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
    ) -> Result<ProductionOrderRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Read).await?;
        self.repository()
            .get_order(tenant_id, order_id)
            .await
            .map_err(map_repository_error)
    }
}

/// Liberação com reserva e disponibilidade (US3).
impl ProductionService {
    pub async fn release_order(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
    ) -> Result<ProductionOrderRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Manage).await?;
        self.repository()
            .release_order(tenant_id, order_id, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn order_availability(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
    ) -> Result<OrderAvailability, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Read).await?;
        let source = self
            .repository()
            .order_availability(tenant_id, order_id)
            .await
            .map_err(map_repository_error)?;
        if matches!(
            source.status,
            ProductionOrderStatus::Draft | ProductionOrderStatus::Cancelled
        ) {
            return Err(ProductionApplicationError::Conflict(
                ConflictKind::NotPlanned,
            ));
        }
        let materials = source
            .materials
            .iter()
            .map(MaterialAvailabilityLine::from_source)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(OrderAvailability {
            order_id: source.order_id,
            status: source.status,
            releasable: materials.iter().all(|line| line.shortage.is_zero()),
            materials,
        })
    }
}

/// Cancelamento (US4).
impl ProductionService {
    pub async fn cancel_order(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        reason: &str,
    ) -> Result<ProductionOrderRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Manage).await?;
        let reason = CancellationReason::new(reason).map_err(map_domain_error)?;
        self.repository()
            .cancel_order(tenant_id, order_id, &reason, actor.user_id)
            .await
            .map_err(map_repository_error)
    }
}

/// Lista (US5).
impl ProductionService {
    pub async fn list_orders(
        &self,
        actor: &AuthenticatedSession,
        query: OrderListQuery,
    ) -> Result<Vec<ProductionOrderSummaryRecord>, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Read).await?;
        if !crate::application::is_valid_page(query.limit, query.offset) {
            return Err(ProductionApplicationError::Validation);
        }
        let status = query
            .status
            .as_deref()
            .map(|key| {
                ProductionOrderStatus::from_key(key).ok_or(ProductionApplicationError::Validation)
            })
            .transpose()?;
        let due_from = query.due_from.as_deref().map(parse_date).transpose()?;
        let due_to = query.due_to.as_deref().map(parse_date).transpose()?;
        if let (Some(from), Some(to)) = (due_from, due_to)
            && from > to
        {
            return Err(ProductionApplicationError::Validation);
        }
        let filter = OrderFilter {
            status,
            variant_id: query.variant_id,
            due_from,
            due_to,
            limit: query.limit,
            offset: query.offset,
        };
        self.repository()
            .list_orders(tenant_id, &filter)
            .await
            .map_err(map_repository_error)
    }
}

fn parse_terms(
    quantity: i64,
    due_date: Option<String>,
    note: Option<String>,
) -> Result<OrderTerms, ProductionApplicationError> {
    let quantity = u32::try_from(quantity).map_err(|_| ProductionApplicationError::Validation)?;
    let quantity = OrderQuantity::new(quantity).map_err(map_domain_error)?;
    let due_date = due_date.as_deref().map(parse_date).transpose()?;
    let note = note
        .as_deref()
        .map(OrderNote::new)
        .transpose()
        .map_err(map_domain_error)?;
    Ok(OrderTerms {
        quantity,
        due_date,
        note,
    })
}

fn parse_revision(revision: i64) -> Result<u32, ProductionApplicationError> {
    match u32::try_from(revision) {
        Ok(revision) if revision >= 1 => Ok(revision),
        _ => Err(ProductionApplicationError::Validation),
    }
}

/// Data civil `AAAA-MM-DD` entre 2000-01-01 e 9999-12-31.
fn parse_date(text: &str) -> Result<CivilDate, ProductionApplicationError> {
    CivilDate::parse(text).map_err(|_| ProductionApplicationError::Validation)
}

fn map_domain_error(error: ProductionError) -> ProductionApplicationError {
    match error {
        ProductionError::Validation => ProductionApplicationError::Validation,
        ProductionError::InvalidTransition => {
            ProductionApplicationError::Conflict(ConflictKind::InvalidTransition)
        }
        ProductionError::StaleRevision => {
            ProductionApplicationError::Conflict(ConflictKind::StaleRevision)
        }
        ProductionError::SpecificationNotCurrent => {
            ProductionApplicationError::Conflict(ConflictKind::SpecificationNotCurrent)
        }
        ProductionError::NoCurrentSpecification => {
            ProductionApplicationError::Conflict(ConflictKind::NoCurrentSpecification)
        }
        ProductionError::ArchivedVariant => {
            ProductionApplicationError::Conflict(ConflictKind::ArchivedVariant)
        }
        ProductionError::Overflow => ProductionApplicationError::Storage,
    }
}

fn map_repository_error(error: ProductionRepositoryError) -> ProductionApplicationError {
    match error {
        ProductionRepositoryError::NotFound => ProductionApplicationError::NotFound,
        ProductionRepositoryError::Conflict(kind) => ProductionApplicationError::Conflict(kind),
        ProductionRepositoryError::Domain(error) => map_domain_error(error),
        ProductionRepositoryError::Storage => ProductionApplicationError::Storage,
    }
}

fn map_identity_error(error: IdentityError) -> ProductionApplicationError {
    match error {
        IdentityError::Unauthenticated => ProductionApplicationError::Unauthenticated,
        IdentityError::Forbidden | IdentityError::Conflict => ProductionApplicationError::Forbidden,
        IdentityError::Validation => ProductionApplicationError::Validation,
        IdentityError::Unavailable | IdentityError::Internal => ProductionApplicationError::Storage,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/production/application.rs"]
mod tests;
