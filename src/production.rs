//! Contexto Production (ADR-023): ordens de produção, planejamento com snapshot da ficha
//! técnica e do roteiro, liberação com reserva de materiais no Inventory e cancelamento.
//! Domínio puro, sem SQLx, Axum nem I/O.
//!
//! Quantidades em `Decimal`, nunca ponto flutuante. A necessidade total de cada material é
//! arredondada para cima a 6 casas (nunca reservar menos do que a ficha exige, D9); o tempo
//! total planejado das operações é exato.

use rust_decimal::{Decimal, RoundingStrategy};
use thiserror::Error;
use uuid::Uuid;

use crate::{
    catalog::{VariantId, VariantStatus},
    engineering::{ItemKind, SpecificationVersionId},
    materials::{MaterialId, UnitOfMeasure},
    resources::{MachineId, WorkCenterId},
};

pub use crate::resources::CivilDate;

pub mod application;
pub mod infrastructure;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ProductionOrderId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ProductionOperationId(pub Uuid);

/// Referência ao custo padrão vigente congelada na liberação (ADR-022/ADR-023). Só o
/// identificador: os valores pertencem ao Costing.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct StandardCostRef(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ProductionError {
    #[error("production input is invalid")]
    Validation,
    #[error("production order transition is not allowed")]
    InvalidTransition,
    #[error("production order revision is stale")]
    StaleRevision,
    #[error("the referenced specification version is no longer current")]
    SpecificationNotCurrent,
    #[error("the variant has no current specification version")]
    NoCurrentSpecification,
    #[error("the variant is archived")]
    ArchivedVariant,
    #[error("production quantity calculation overflowed")]
    Overflow,
    #[error("the production order is not in progress")]
    OrderNotInProgress,
    #[error("the production operation was not started")]
    OperationNotStarted,
    #[error("the production entry was already reversed")]
    AlreadyReversed,
    #[error("a reason is required for consumption above the plan")]
    ReasonRequired,
    #[error("the output exceeds the planned quantity")]
    OutputExceedsPlanned,
    #[error("every operation must be completed before completing the order")]
    OperationsNotCompleted,
}

/// Resultado de uma transição idempotente (`release`, `cancel`): `AlreadyInState` é a
/// repetição no estado de destino, sem gravação.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransitionOutcome {
    Applied,
    AlreadyInState,
}

/// Número sequencial da ordem na loja, a partir de 1.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct OrderNumber(u32);

impl OrderNumber {
    pub fn new(value: u32) -> Result<Self, ProductionError> {
        if value == 0 {
            return Err(ProductionError::Validation);
        }
        Ok(Self(value))
    }

    pub const fn value(self) -> u32 {
        self.0
    }
}

/// Maior quantidade de uma ordem.
pub const MAX_ORDER_QUANTITY: u32 = 1_000_000;

/// Quantidade de unidades da ordem: inteira (estoque de acabados em unidades, ADR-006), de 1 a
/// 1.000.000.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OrderQuantity(u32);

impl OrderQuantity {
    pub fn new(value: u32) -> Result<Self, ProductionError> {
        if value == 0 || value > MAX_ORDER_QUANTITY {
            return Err(ProductionError::Validation);
        }
        Ok(Self(value))
    }

    pub const fn value(self) -> u32 {
        self.0
    }
}

/// Texto livre: entre 1 e `max` caracteres, sem espaços nas pontas nem caracteres de controle.
fn clean_text(value: &str, max: usize) -> Result<String, ProductionError> {
    let length = value.chars().count();
    if length == 0 || length > max || value.trim() != value || value.chars().any(char::is_control) {
        return Err(ProductionError::Validation);
    }
    Ok(value.to_owned())
}

/// Observação da ordem (até 1.000 caracteres).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderNote(String);

impl OrderNote {
    pub fn new(value: &str) -> Result<Self, ProductionError> {
        clean_text(value, 1_000).map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Motivo do cancelamento (até 500 caracteres).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CancellationReason(String);

impl CancellationReason {
    pub fn new(value: &str) -> Result<Self, ProductionError> {
        clean_text(value, 500).map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Motivo de pausa, estorno, perda, refugo ou consumo acima do planejado (até 500 caracteres).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecutionReason(String);

impl ExecutionReason {
    pub fn new(value: &str) -> Result<Self, ProductionError> {
        clean_text(value, 500).map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Maior número de horas de um apontamento de tempo.
pub const MAX_WORK_HOURS: Decimal = Decimal::from_parts(24, 0, 0, false, 0);

/// Casas decimais das horas apontadas.
pub const WORK_HOURS_SCALE: u32 = 4;

/// Horas de um apontamento de mão de obra ou máquina: `0 < h ≤ 24`, até 4 casas.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkHours(Decimal);

impl WorkHours {
    pub fn new(value: Decimal) -> Result<Self, ProductionError> {
        let value = value.normalize();
        if value <= Decimal::ZERO || value > MAX_WORK_HOURS || value.scale() > WORK_HOURS_SCALE {
            return Err(ProductionError::Validation);
        }
        Ok(Self(value))
    }

    pub const fn value(self) -> Decimal {
        self.0
    }
}

/// Data civil (UTC) do trabalho apontado: não anterior ao início da ordem nem futura.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkDate(CivilDate);

impl WorkDate {
    pub fn validate(
        date: CivilDate,
        order_started_on: CivilDate,
        today: CivilDate,
    ) -> Result<Self, ProductionError> {
        if date < order_started_on || date > today {
            return Err(ProductionError::Validation);
        }
        Ok(Self(date))
    }

    pub const fn value(self) -> CivilDate {
        self.0
    }
}

/// Maior quantidade de peças refugadas num apontamento.
pub const MAX_SCRAP_QUANTITY: u32 = 1_000_000;

/// Peças refugadas: inteiro de 1 a 1.000.000.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScrapQuantity(u32);

impl ScrapQuantity {
    pub fn new(value: u32) -> Result<Self, ProductionError> {
        if value == 0 || value > MAX_SCRAP_QUANTITY {
            return Err(ProductionError::Validation);
        }
        Ok(Self(value))
    }

    pub const fn value(self) -> u32 {
        self.0
    }
}

/// Maior quantidade de peças boas numa entrega.
pub const MAX_OUTPUT_QUANTITY: u32 = 1_000_000;

/// Peças boas entregues num apontamento: inteiro de 1 a 1.000.000.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OutputQuantity(u32);

impl OutputQuantity {
    pub fn new(value: u32) -> Result<Self, ProductionError> {
        if value == 0 || value > MAX_OUTPUT_QUANTITY {
            return Err(ProductionError::Validation);
        }
        Ok(Self(value))
    }

    pub const fn value(self) -> u32 {
        self.0
    }
}

/// Efeito de uma entrega sobre o planejado.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutputProgress {
    /// A soma das peças boas continua abaixo do planejado.
    Partial,
    /// A soma das peças boas atinge exatamente o planejado: a ordem é concluída.
    ReachesPlanned,
}

/// Teto das entregas (ADR-023): só as peças boas são limitadas pelo planejado; o refugo não.
pub struct OutputPlan;

impl OutputPlan {
    /// `delivered` é a soma das entregas não estornadas da ordem.
    pub fn evaluate(
        planned: u32,
        delivered: u32,
        output: OutputQuantity,
    ) -> Result<OutputProgress, ProductionError> {
        let total = delivered
            .checked_add(output.value())
            .ok_or(ProductionError::OutputExceedsPlanned)?;
        match total.cmp(&planned) {
            std::cmp::Ordering::Less => Ok(OutputProgress::Partial),
            std::cmp::Ordering::Equal => Ok(OutputProgress::ReachesPlanned),
            std::cmp::Ordering::Greater => Err(ProductionError::OutputExceedsPlanned),
        }
    }
}

/// Motivo da conclusão declarada abaixo do planejado (até 500 caracteres).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompletionReason(String);

impl CompletionReason {
    pub fn new(value: &str) -> Result<Self, ProductionError> {
        clean_text(value, 500).map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Nota opcional do encerramento (até 500 caracteres).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClosingNote(String);

impl ClosingNote {
    pub fn new(value: &str) -> Result<Self, ProductionError> {
        clean_text(value, 500).map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Estorno de um apontamento: total e uma única vez (clarify Q1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReversalState {
    NotReversed,
    Reversed,
}

impl ReversalState {
    pub fn reverse(self) -> Result<Self, ProductionError> {
        match self {
            Self::NotReversed => Ok(Self::Reversed),
            Self::Reversed => Err(ProductionError::AlreadyReversed),
        }
    }
}

/// Casas decimais das quantidades de material (ADR-007/ADR-018).
pub const MATERIAL_QUANTITY_SCALE: u32 = 6;

/// Quantidade de material informada numa unidade e convertida exatamente para a unidade-base
/// (fatores fixos entre unidades da mesma dimensão, ADR-007), com até 6 casas nas duas.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MaterialQuantity {
    input_quantity: Decimal,
    input_unit: UnitOfMeasure,
    base_quantity: Decimal,
    base_unit: UnitOfMeasure,
}

impl MaterialQuantity {
    pub fn new(
        input_quantity: Decimal,
        input_unit: UnitOfMeasure,
        base_unit: UnitOfMeasure,
    ) -> Result<Self, ProductionError> {
        let input_quantity = input_quantity.normalize();
        if input_quantity <= Decimal::ZERO
            || input_quantity.scale() > MATERIAL_QUANTITY_SCALE
            || input_unit.dimension() != base_unit.dimension()
        {
            return Err(ProductionError::Validation);
        }
        let base_quantity = input_quantity
            .checked_mul(input_unit.factor_to_reference())
            .and_then(|value| value.checked_div(base_unit.factor_to_reference()))
            .ok_or(ProductionError::Validation)?
            .normalize();
        if base_quantity <= Decimal::ZERO || base_quantity.scale() > MATERIAL_QUANTITY_SCALE {
            return Err(ProductionError::Validation);
        }
        Ok(Self {
            input_quantity,
            input_unit,
            base_quantity,
            base_unit,
        })
    }

    pub const fn input_quantity(self) -> Decimal {
        self.input_quantity
    }

    pub const fn input_unit(self) -> UnitOfMeasure {
        self.input_unit
    }

    pub const fn base_quantity(self) -> Decimal {
        self.base_quantity
    }

    pub const fn base_unit(self) -> UnitOfMeasure {
        self.base_unit
    }
}

/// Estado da ordem (ADR-023). Só as transições do Ciclo 20 têm caso de uso; as demais estão
/// definidas para os Ciclos 21 e 22.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ProductionOrderStatus {
    Draft,
    Planned,
    Released,
    InProgress,
    Paused,
    Completed,
    Closed,
    Cancelled,
}

impl ProductionOrderStatus {
    pub const ALL: [Self; 8] = [
        Self::Draft,
        Self::Planned,
        Self::Released,
        Self::InProgress,
        Self::Paused,
        Self::Completed,
        Self::Closed,
        Self::Cancelled,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Planned => "planned",
            Self::Released => "released",
            Self::InProgress => "in_progress",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Closed => "closed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.key() == key)
    }

    /// Tabela completa de transições da ordem (ADR-023).
    pub const fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Draft, Self::Planned | Self::Cancelled)
                | (Self::Planned, Self::Released | Self::Cancelled)
                | (Self::Released, Self::InProgress | Self::Cancelled)
                | (Self::InProgress, Self::Paused | Self::Completed)
                | (Self::Paused, Self::InProgress)
                | (Self::Completed, Self::Closed)
        )
    }
}

/// Estado de uma operação da ordem, independente do estado da ordem e do estoque.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OperationStatus {
    Pending,
    InProgress,
    Paused,
    Completed,
}

impl OperationStatus {
    pub const ALL: [Self; 4] = [
        Self::Pending,
        Self::InProgress,
        Self::Paused,
        Self::Completed,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Paused => "paused",
            Self::Completed => "completed",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.key() == key)
    }

    /// Transições das operações (todas aplicadas no Ciclo 21).
    pub const fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Pending, Self::InProgress)
                | (Self::InProgress, Self::Paused | Self::Completed)
                | (Self::Paused, Self::InProgress)
        )
    }
}

/// Transição pedida para uma operação da ordem (Ciclo 21, research R10).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OperationTransition {
    Start,
    Pause,
    Resume,
    Complete,
}

impl OperationTransition {
    /// Estado de destino da transição.
    pub const fn target(self) -> OperationStatus {
        match self {
            Self::Start | Self::Resume => OperationStatus::InProgress,
            Self::Pause => OperationStatus::Paused,
            Self::Complete => OperationStatus::Completed,
        }
    }

    /// Único estado de origem aceito.
    const fn source(self) -> OperationStatus {
        match self {
            Self::Start => OperationStatus::Pending,
            Self::Pause | Self::Complete => OperationStatus::InProgress,
            Self::Resume => OperationStatus::Paused,
        }
    }

    /// Sufixo da ação de auditoria `production.operation.*`.
    pub const fn action_key(self) -> &'static str {
        match self {
            Self::Start => "started",
            Self::Pause => "paused",
            Self::Resume => "resumed",
            Self::Complete => "completed",
        }
    }
}

/// Casas decimais da necessidade total de material (arredondada para cima, D9).
pub const REQUIRED_QUANTITY_SCALE: u32 = 6;

/// Termos editáveis da ordem em rascunho.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderTerms {
    pub quantity: OrderQuantity,
    pub due_date: Option<CivilDate>,
    pub note: Option<OrderNote>,
}

/// Versão de ficha técnica apontada pela ordem.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpecificationRef {
    pub version_id: SpecificationVersionId,
    pub version_number: u32,
}

/// Item da versão vigente usado como fonte do snapshot de planejamento.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceItem {
    pub position: u16,
    pub material_id: MaterialId,
    pub kind: ItemKind,
    pub base_quantity: Decimal,
    pub base_unit: UnitOfMeasure,
    pub planned_loss_percent: Decimal,
}

/// Operação do roteiro vigente usada como fonte do snapshot de planejamento.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceOperation {
    pub sequence: u32,
    pub name: String,
    pub work_center_id: WorkCenterId,
    pub machine_id: Option<MachineId>,
    pub setup_minutes: Decimal,
    pub per_unit_minutes: Decimal,
}

/// Versão vigente completa (ficha + roteiro) lida do Engineering no planejamento.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SpecificationSource {
    pub version_id: SpecificationVersionId,
    pub version_number: u32,
    pub items: Vec<SourceItem>,
    pub operations: Vec<SourceOperation>,
}

/// Material congelado no planejamento, com a necessidade total da ordem.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlannedMaterial {
    pub position: u16,
    pub material_id: MaterialId,
    pub kind: ItemKind,
    pub base_quantity: Decimal,
    pub base_unit: UnitOfMeasure,
    pub planned_loss_percent: Decimal,
    pub required_quantity: Decimal,
}

/// Operação congelada no planejamento, com o tempo total planejado.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlannedOperation {
    pub sequence: u32,
    pub name: String,
    pub work_center_id: WorkCenterId,
    pub machine_id: Option<MachineId>,
    pub setup_minutes: Decimal,
    pub per_unit_minutes: Decimal,
    pub planned_minutes: Decimal,
    pub status: OperationStatus,
}

/// Necessidade total: `base × (100 + perda) × quantidade / 100`, para cima a 6 casas.
pub fn required_quantity(
    base_quantity: Decimal,
    planned_loss_percent: Decimal,
    quantity: OrderQuantity,
) -> Result<Decimal, ProductionError> {
    let factor = Decimal::ONE_HUNDRED
        .checked_add(planned_loss_percent)
        .ok_or(ProductionError::Overflow)?;
    let total = base_quantity
        .checked_mul(factor)
        .and_then(|value| value.checked_mul(Decimal::from(quantity.value())))
        .and_then(|value| value.checked_div(Decimal::ONE_HUNDRED))
        .ok_or(ProductionError::Overflow)?;
    Ok(total.round_dp_with_strategy(
        REQUIRED_QUANTITY_SCALE,
        RoundingStrategy::ToPositiveInfinity,
    ))
}

/// Tempo total planejado: `preparação + minutos por unidade × quantidade` (exato).
pub fn planned_minutes(
    setup_minutes: Decimal,
    per_unit_minutes: Decimal,
    quantity: OrderQuantity,
) -> Result<Decimal, ProductionError> {
    per_unit_minutes
        .checked_mul(Decimal::from(quantity.value()))
        .and_then(|value| value.checked_add(setup_minutes))
        .ok_or(ProductionError::Overflow)
}

/// Agregado ordem de produção (ADR-023). O snapshot de materiais e operações é congelado no
/// planejamento; dados atuais da ficha não reescrevem uma ordem planejada.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductionOrder {
    pub id: ProductionOrderId,
    pub number: OrderNumber,
    pub variant_id: VariantId,
    pub quantity: OrderQuantity,
    pub due_date: Option<CivilDate>,
    pub note: Option<OrderNote>,
    pub specification_version_id: SpecificationVersionId,
    pub specification_version_number: u32,
    pub revision: u32,
    pub status: ProductionOrderStatus,
    pub materials: Vec<PlannedMaterial>,
    pub operations: Vec<PlannedOperation>,
    pub standard_cost_id: Option<StandardCostRef>,
    pub cancellation_reason: Option<CancellationReason>,
}

impl ProductionOrder {
    /// Nova ordem em `draft`, revisão 1, apontando para a versão vigente.
    pub fn draft(
        id: ProductionOrderId,
        number: OrderNumber,
        variant_id: VariantId,
        terms: OrderTerms,
        specification: SpecificationRef,
    ) -> Self {
        Self {
            id,
            number,
            variant_id,
            quantity: terms.quantity,
            due_date: terms.due_date,
            note: terms.note,
            specification_version_id: specification.version_id,
            specification_version_number: specification.version_number,
            revision: 1,
            status: ProductionOrderStatus::Draft,
            materials: Vec::new(),
            operations: Vec::new(),
            standard_cost_id: None,
            cancellation_reason: None,
        }
    }

    /// Estado antes da revisão: fora de `draft` a edição é transição inválida.
    fn ensure_draft_revision(&self, expected_revision: u32) -> Result<(), ProductionError> {
        if self.status != ProductionOrderStatus::Draft {
            return Err(ProductionError::InvalidTransition);
        }
        if self.revision != expected_revision {
            return Err(ProductionError::StaleRevision);
        }
        Ok(())
    }

    fn bump_revision(&mut self) -> Result<(), ProductionError> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(ProductionError::Overflow)?;
        Ok(())
    }

    pub fn edit(
        &mut self,
        expected_revision: u32,
        terms: OrderTerms,
    ) -> Result<(), ProductionError> {
        self.ensure_draft_revision(expected_revision)?;
        self.bump_revision()?;
        self.quantity = terms.quantity;
        self.due_date = terms.due_date;
        self.note = terms.note;
        Ok(())
    }

    /// Reaponta o rascunho para a versão vigente da variante.
    pub fn refresh_specification(
        &mut self,
        expected_revision: u32,
        variant_status: VariantStatus,
        current: Option<SpecificationRef>,
    ) -> Result<(), ProductionError> {
        self.ensure_draft_revision(expected_revision)?;
        if variant_status == VariantStatus::Archived {
            return Err(ProductionError::ArchivedVariant);
        }
        let current = current.ok_or(ProductionError::NoCurrentSpecification)?;
        self.bump_revision()?;
        self.specification_version_id = current.version_id;
        self.specification_version_number = current.version_number;
        Ok(())
    }

    /// Congela materiais e operações da versão apontada, que precisa continuar vigente.
    pub fn plan(
        &mut self,
        expected_revision: u32,
        variant_status: VariantStatus,
        current: Option<&SpecificationSource>,
    ) -> Result<(), ProductionError> {
        if !self
            .status
            .can_transition_to(ProductionOrderStatus::Planned)
        {
            return Err(ProductionError::InvalidTransition);
        }
        if self.revision != expected_revision {
            return Err(ProductionError::StaleRevision);
        }
        if variant_status == VariantStatus::Archived {
            return Err(ProductionError::ArchivedVariant);
        }
        let source = current
            .filter(|source| source.version_id == self.specification_version_id)
            .ok_or(ProductionError::SpecificationNotCurrent)?;
        if source.items.is_empty() || source.operations.is_empty() {
            return Err(ProductionError::Validation);
        }
        let mut materials = source
            .items
            .iter()
            .map(|item| {
                Ok(PlannedMaterial {
                    position: item.position,
                    material_id: item.material_id,
                    kind: item.kind,
                    base_quantity: item.base_quantity,
                    base_unit: item.base_unit,
                    planned_loss_percent: item.planned_loss_percent,
                    required_quantity: required_quantity(
                        item.base_quantity,
                        item.planned_loss_percent,
                        self.quantity,
                    )?,
                })
            })
            .collect::<Result<Vec<_>, ProductionError>>()?;
        materials.sort_by_key(|material| material.position);
        let mut operations = source
            .operations
            .iter()
            .map(|operation| {
                Ok(PlannedOperation {
                    sequence: operation.sequence,
                    name: operation.name.clone(),
                    work_center_id: operation.work_center_id,
                    machine_id: operation.machine_id,
                    setup_minutes: operation.setup_minutes,
                    per_unit_minutes: operation.per_unit_minutes,
                    planned_minutes: planned_minutes(
                        operation.setup_minutes,
                        operation.per_unit_minutes,
                        self.quantity,
                    )?,
                    status: OperationStatus::Pending,
                })
            })
            .collect::<Result<Vec<_>, ProductionError>>()?;
        operations.sort_by_key(|operation| operation.sequence);
        self.bump_revision()?;
        self.specification_version_number = source.version_number;
        self.materials = materials;
        self.operations = operations;
        self.status = ProductionOrderStatus::Planned;
        Ok(())
    }

    /// `planned → released`, congelando o custo padrão vigente uma única vez. Repetir em
    /// `released` não altera nada.
    pub fn release(
        &mut self,
        standard_cost_id: StandardCostRef,
    ) -> Result<TransitionOutcome, ProductionError> {
        if self.status == ProductionOrderStatus::Released {
            return Ok(TransitionOutcome::AlreadyInState);
        }
        if !self
            .status
            .can_transition_to(ProductionOrderStatus::Released)
        {
            return Err(ProductionError::InvalidTransition);
        }
        self.bump_revision()?;
        self.standard_cost_id = Some(standard_cost_id);
        self.status = ProductionOrderStatus::Released;
        Ok(TransitionOutcome::Applied)
    }

    /// `draft`/`planned`/`released → cancelled`. Repetir em `cancelled` preserva o motivo
    /// original.
    pub fn cancel(
        &mut self,
        reason: CancellationReason,
    ) -> Result<TransitionOutcome, ProductionError> {
        if self.status == ProductionOrderStatus::Cancelled {
            return Ok(TransitionOutcome::AlreadyInState);
        }
        if !self
            .status
            .can_transition_to(ProductionOrderStatus::Cancelled)
        {
            return Err(ProductionError::InvalidTransition);
        }
        self.bump_revision()?;
        self.cancellation_reason = Some(reason);
        self.status = ProductionOrderStatus::Cancelled;
        Ok(TransitionOutcome::Applied)
    }
}

/// Execução da ordem e das operações (Ciclo 21). Repetir a transição para o estado atual não
/// altera nada (`AlreadyInState`).
impl ProductionOrder {
    fn transition_order(
        &mut self,
        from: ProductionOrderStatus,
        to: ProductionOrderStatus,
    ) -> Result<TransitionOutcome, ProductionError> {
        if self.status == to {
            return Ok(TransitionOutcome::AlreadyInState);
        }
        if self.status != from || !from.can_transition_to(to) {
            return Err(ProductionError::InvalidTransition);
        }
        self.bump_revision()?;
        self.status = to;
        Ok(TransitionOutcome::Applied)
    }

    /// `released → in_progress`; estoque e reservas não mudam.
    pub fn start(&mut self) -> Result<TransitionOutcome, ProductionError> {
        self.transition_order(
            ProductionOrderStatus::Released,
            ProductionOrderStatus::InProgress,
        )
    }

    /// `in_progress → paused`; o motivo é registrado pela persistência.
    pub fn pause(&mut self) -> Result<TransitionOutcome, ProductionError> {
        self.transition_order(
            ProductionOrderStatus::InProgress,
            ProductionOrderStatus::Paused,
        )
    }

    /// `paused → in_progress`.
    pub fn resume(&mut self) -> Result<TransitionOutcome, ProductionError> {
        self.transition_order(
            ProductionOrderStatus::Paused,
            ProductionOrderStatus::InProgress,
        )
    }

    /// Apontamentos e transições de operação exigem a ordem `in_progress`.
    pub fn ensure_in_progress(&self) -> Result<(), ProductionError> {
        if self.status == ProductionOrderStatus::InProgress {
            Ok(())
        } else {
            Err(ProductionError::OrderNotInProgress)
        }
    }

    /// Apontamento de tempo (clarify Q4): ordem `in_progress` e operação já iniciada
    /// (`in_progress`, `paused` ou `completed`); pendente → `OperationNotStarted`.
    pub fn ensure_time_entry_allowed(&self, index: usize) -> Result<(), ProductionError> {
        self.ensure_in_progress()?;
        match self.operations.get(index).map(|operation| operation.status) {
            None => Err(ProductionError::Validation),
            Some(OperationStatus::Pending) => Err(ProductionError::OperationNotStarted),
            Some(_) => Ok(()),
        }
    }

    /// Transição da operação na posição `index` (ordem de `operations`), sem dependência de
    /// sequência (clarify Q3). Não muda a revisão da ordem.
    pub fn transition_operation(
        &mut self,
        index: usize,
        transition: OperationTransition,
    ) -> Result<TransitionOutcome, ProductionError> {
        self.ensure_in_progress()?;
        let operation = self
            .operations
            .get_mut(index)
            .ok_or(ProductionError::Validation)?;
        let target = transition.target();
        if operation.status == target {
            return Ok(TransitionOutcome::AlreadyInState);
        }
        if operation.status != transition.source() || !operation.status.can_transition_to(target) {
            return Err(ProductionError::InvalidTransition);
        }
        operation.status = target;
        Ok(TransitionOutcome::Applied)
    }
}

/// Conclusão e encerramento (Ciclo 22). As quantidades entregues são somadas pela persistência
/// sob o lock da ordem e passadas aqui.
impl ProductionOrder {
    fn ensure_operations_completed(&self) -> Result<(), ProductionError> {
        if self
            .operations
            .iter()
            .all(|operation| operation.status == OperationStatus::Completed)
        {
            Ok(())
        } else {
            Err(ProductionError::OperationsNotCompleted)
        }
    }

    /// Entrega de peças boas: ordem `in_progress`, soma das entregas ≤ planejado; a entrega que
    /// atinge o total exige todas as operações concluídas e conclui a ordem.
    pub fn record_output(
        &mut self,
        delivered: u32,
        output: OutputQuantity,
    ) -> Result<OutputProgress, ProductionError> {
        self.ensure_in_progress()?;
        let progress = OutputPlan::evaluate(self.quantity.value(), delivered, output)?;
        if progress == OutputProgress::ReachesPlanned {
            self.ensure_operations_completed()?;
            self.transition_order(
                ProductionOrderStatus::InProgress,
                ProductionOrderStatus::Completed,
            )?;
        }
        Ok(progress)
    }

    /// Conclusão declarada com as peças boas atuais (D3/D4): repetir em `completed`/`closed`
    /// não altera nada; exige `in_progress`, operações concluídas e motivo abaixo do planejado.
    pub fn declare_completion(
        &mut self,
        delivered: u32,
        reason: Option<&CompletionReason>,
    ) -> Result<TransitionOutcome, ProductionError> {
        if matches!(
            self.status,
            ProductionOrderStatus::Completed | ProductionOrderStatus::Closed
        ) {
            return Ok(TransitionOutcome::AlreadyInState);
        }
        self.ensure_in_progress()?;
        self.ensure_operations_completed()?;
        if delivered > self.quantity.value() {
            return Err(ProductionError::OutputExceedsPlanned);
        }
        if delivered < self.quantity.value() && reason.is_none() {
            return Err(ProductionError::Validation);
        }
        self.transition_order(
            ProductionOrderStatus::InProgress,
            ProductionOrderStatus::Completed,
        )
    }

    /// `completed → closed`; repetir em `closed` não altera nada.
    pub fn close(&mut self) -> Result<TransitionOutcome, ProductionError> {
        self.transition_order(
            ProductionOrderStatus::Completed,
            ProductionOrderStatus::Closed,
        )
    }
}

#[cfg(test)]
#[path = "../tests/unit/production.rs"]
mod tests;
