//! Casos de uso, autorização e porta de persistência do contexto Production (ADR-023).
//!
//! Entradas chegam como valores primitivos para que a validação aconteça depois da
//! autorização (`401` → `403` → `422` → chave → `404` → `409`). As regras de transição são do
//! domínio e rodam dentro da transação do adapter, que lê os outros contextos pelos adapters
//! dos donos (research R2).

use super::{
    CancellationReason, CivilDate, CompletionReason, ExecutionReason, OperationTransition,
    OrderNote, OrderQuantity, OrderTerms, OutputQuantity, PlannedOperation, ProductionError,
    ProductionOperationId, ProductionOrder, ProductionOrderId, ProductionOrderStatus,
    ScrapQuantity, WorkHours,
};
use crate::{
    catalog::{VariantId, VariantReference},
    engineering::SpecificationVersionId,
    identity::{
        Permission, TenantId, UserId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
    inventory::reservation::{MaterialReservationRecord, MaterialReservationStatus},
    materials::{MaterialId, UnitOfMeasure},
    resources::{EmployeeId, MachineId, ReportPeriod, WorkCenterId},
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{collections::HashMap, sync::Arc};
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
    OrderNotInProgress,
    OperationNotStarted,
    ReasonRequired,
    AlreadyReversed,
    MachineNotInWorkCenter,
    OutputExceedsPlanned,
    OperationsNotCompleted,
    InsufficientStock,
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
    /// Iniciar, pausar e retomar a ordem e as operações, apontar e estornar (Ciclo 21,
    /// clarify Q2: mesmas permissões de `Manage`, sem papel novo).
    Execute,
}

/// Permissões exigidas por operação; todas precisam estar presentes.
pub const fn required_permissions(operation: ProductionOperation) -> &'static [Permission] {
    match operation {
        ProductionOperation::Read => &[Permission::ProductionRead],
        ProductionOperation::Manage | ProductionOperation::Execute => {
            &[Permission::ProductionRead, Permission::ProductionManage]
        }
    }
}

/// Autor e instante (UTC, ISO 8601) de uma etapa da ordem.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActorStamp {
    pub user_id: UserId,
    pub at: String,
}

/// Pausa da ordem: autor, instante e motivo; a retomada é preenchida uma única vez.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderPauseRecord {
    pub paused: ActorStamp,
    pub reason: ExecutionReason,
    pub resumed: Option<ActorStamp>,
}

/// Autoria da execução de uma operação: primeiro início, conclusão e última mudança.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OperationExecution {
    pub started: Option<ActorStamp>,
    pub completed: Option<ActorStamp>,
    pub status_changed: Option<ActorStamp>,
}

/// Ordem gravada: agregado, identificadores e execução das operações (na mesma ordem de
/// `order.operations`), reservas da ordem, pausas e autoria de cada etapa.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductionOrderRecord {
    pub order: ProductionOrder,
    pub operation_ids: Vec<ProductionOperationId>,
    pub reservations: Vec<MaterialReservationRecord>,
    pub created: ActorStamp,
    pub planned: Option<ActorStamp>,
    pub released: Option<ActorStamp>,
    pub cancelled: Option<ActorStamp>,
    pub started: Option<ActorStamp>,
    pub pauses: Vec<OrderPauseRecord>,
    pub operation_execution: Vec<OperationExecution>,
    /// Conclusão (Ciclo 22): autor, instante, peças boas congeladas e motivo abaixo do plano.
    pub completion: Option<CompletionRecord>,
    /// Encerramento (Ciclo 22): autor, instante e nota opcional.
    pub closing: Option<ClosingRecord>,
    /// Soma das entregas não estornadas (congelada na conclusão).
    pub good_quantity: u32,
    /// Soma dos refugos não estornados.
    pub scrap_quantity: u32,
}

/// Conclusão da ordem, gravada uma única vez em `in_progress → completed`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompletionRecord {
    pub completed: ActorStamp,
    pub good_quantity: u32,
    pub reason: Option<CompletionReason>,
}

/// Encerramento da ordem, gravado uma única vez em `completed → closed`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClosingRecord {
    pub closed: ActorStamp,
    pub note: Option<super::ClosingNote>,
}

/// Operação da ordem com sua execução, resposta das transições de operação.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderOperationRecord {
    pub id: ProductionOperationId,
    pub operation: PlannedOperation,
    pub execution: OperationExecution,
}

impl ProductionOrderRecord {
    /// Operação pelo identificador; `None` quando não pertence à ordem.
    pub fn operation(&self, id: ProductionOperationId) -> Option<OrderOperationRecord> {
        let index = self.operation_ids.iter().position(|item| *item == id)?;
        Some(OrderOperationRecord {
            id,
            operation: self.order.operations.get(index)?.clone(),
            execution: self
                .operation_execution
                .get(index)
                .cloned()
                .unwrap_or_default(),
        })
    }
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

/// Totais líquidos de estornos dos apontamentos de material de um material da ordem.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialEntryTotals {
    pub material_id: MaterialId,
    pub over_planned: Decimal,
    pub lost: Decimal,
}

/// Leitura bruta do uso de materiais: ordem (snapshot e reservas), totais dos apontamentos e
/// unidade-base dos materiais apontados fora da ficha (pelo dono, Materials).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialUsageSource {
    pub record: ProductionOrderRecord,
    pub totals: Vec<MaterialEntryTotals>,
    pub outside_units: HashMap<MaterialId, UnitOfMeasure>,
}

/// Uso de um material pela ordem, em unidade-base e sem custo (FR-034).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialUsageLine {
    pub material_id: MaterialId,
    pub in_snapshot: bool,
    pub base_unit: UnitOfMeasure,
    pub required_quantity: Decimal,
    pub reserved_quantity: Decimal,
    pub consumed_from_reservation: Decimal,
    pub remaining_reserved: Decimal,
    pub over_planned_consumed: Decimal,
    pub lost_quantity: Decimal,
}

/// Uso de materiais da ordem: linhas da ficha na posição do snapshot e, depois, materiais
/// apontados fora dela por identificador.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialUsage {
    pub order_id: ProductionOrderId,
    pub materials: Vec<MaterialUsageLine>,
}

impl MaterialUsage {
    pub fn from_source(source: &MaterialUsageSource) -> Result<Self, ProductionApplicationError> {
        let record = &source.record;
        let mut materials: Vec<MaterialUsageLine> = record
            .order
            .materials
            .iter()
            .map(|planned| MaterialUsageLine::empty(planned.material_id, true, planned.base_unit))
            .collect();
        for (line, planned) in materials.iter_mut().zip(&record.order.materials) {
            line.required_quantity = planned.required_quantity;
        }
        let mut outside: Vec<&MaterialEntryTotals> = source
            .totals
            .iter()
            .filter(|totals| {
                !materials
                    .iter()
                    .any(|line| line.material_id == totals.material_id)
            })
            .collect();
        outside.sort_by_key(|totals| totals.material_id.0);
        for totals in outside {
            let unit = source
                .outside_units
                .get(&totals.material_id)
                .copied()
                .ok_or(ProductionApplicationError::Storage)?;
            materials.push(MaterialUsageLine::empty(totals.material_id, false, unit));
        }
        for line in &mut materials {
            line.accumulate(record, &source.totals)?;
        }
        Ok(Self {
            order_id: record.order.id,
            materials,
        })
    }
}

impl MaterialUsageLine {
    fn empty(material_id: MaterialId, in_snapshot: bool, base_unit: UnitOfMeasure) -> Self {
        Self {
            material_id,
            in_snapshot,
            base_unit,
            required_quantity: Decimal::ZERO,
            reserved_quantity: Decimal::ZERO,
            consumed_from_reservation: Decimal::ZERO,
            remaining_reserved: Decimal::ZERO,
            over_planned_consumed: Decimal::ZERO,
            lost_quantity: Decimal::ZERO,
        }
    }

    fn accumulate(
        &mut self,
        record: &ProductionOrderRecord,
        totals: &[MaterialEntryTotals],
    ) -> Result<(), ProductionApplicationError> {
        let add = |left: Decimal, right: Decimal| {
            left.checked_add(right)
                .ok_or(ProductionApplicationError::Storage)
        };
        for reservation in record
            .reservations
            .iter()
            .filter(|reservation| reservation.material_id == self.material_id)
        {
            self.reserved_quantity = add(self.reserved_quantity, reservation.quantity)?;
            self.consumed_from_reservation = add(
                self.consumed_from_reservation,
                reservation.consumed_quantity,
            )?;
            if reservation.status == MaterialReservationStatus::Active {
                let remaining = reservation
                    .quantity
                    .checked_sub(reservation.consumed_quantity)
                    .ok_or(ProductionApplicationError::Storage)?;
                self.remaining_reserved = add(self.remaining_reserved, remaining)?;
            }
        }
        for item in totals
            .iter()
            .filter(|item| item.material_id == self.material_id)
        {
            self.over_planned_consumed = add(self.over_planned_consumed, item.over_planned)?;
            self.lost_quantity = add(self.lost_quantity, item.lost)?;
        }
        Ok(())
    }
}

/// Tipos de apontamento da ordem (Ciclo 21); cada um tem sua tabela, sua chave de idempotência
/// e sua chave de estorno.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EntryKind {
    MaterialConsumption,
    MaterialLoss,
    Labor,
    Machine,
    Scrap,
}

impl EntryKind {
    /// Nome usado no escopo do advisory lock e nas ações de auditoria.
    pub const fn key(self) -> &'static str {
        match self {
            Self::MaterialConsumption => "material_consumption",
            Self::MaterialLoss => "material_loss",
            Self::Labor => "labor_entry",
            Self::Machine => "machine_entry",
            Self::Scrap => "scrap_entry",
        }
    }
}

/// Página validada de uma lista de apontamentos (`recorded_at, id` crescente).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EntryPage {
    pub limit: u32,
    pub offset: u32,
}

/// Estorno total de um apontamento: autor, instante, motivo e a chave usada.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EntryReversal {
    pub reversed: ActorStamp,
    pub reason: ExecutionReason,
    pub idempotency_key: Uuid,
}

/// Campos comuns a todos os apontamentos.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EntryHeader {
    pub id: Uuid,
    pub order_id: ProductionOrderId,
    pub recorded: ActorStamp,
    pub reversal: Option<EntryReversal>,
}

/// Consumo real de material gravado. Quantidades na unidade informada e na base; a divisão
/// entre reserva e excedente foi decidida pelo Inventory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialConsumptionRecord {
    pub header: EntryHeader,
    pub material_id: MaterialId,
    pub input_quantity: Decimal,
    pub unit: UnitOfMeasure,
    pub base_quantity: Decimal,
    pub from_reservation: Decimal,
    pub over_planned: Decimal,
    pub reason: Option<ExecutionReason>,
    pub is_rework: bool,
    pub movement_id: Uuid,
    pub return_movement_id: Option<Uuid>,
}

/// Perda de material além do planejado: saída valorizada que não baixa a reserva (D3).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialLossRecord {
    pub header: EntryHeader,
    pub material_id: MaterialId,
    pub input_quantity: Decimal,
    pub unit: UnitOfMeasure,
    pub base_quantity: Decimal,
    pub reason: ExecutionReason,
    pub movement_id: Uuid,
    pub return_movement_id: Option<Uuid>,
}

/// Refugo de peças, sem efeito em estoque (FR-018).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScrapEntryRecord {
    pub header: EntryHeader,
    pub operation_id: Option<ProductionOperationId>,
    pub quantity: ScrapQuantity,
    pub reason: ExecutionReason,
}

/// Recurso de um apontamento de tempo: colaborador (mão de obra) ou máquina.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimeResource {
    Employee(EmployeeId),
    Machine(MachineId),
}

impl TimeResource {
    pub const fn kind(self) -> EntryKind {
        match self {
            Self::Employee(_) => EntryKind::Labor,
            Self::Machine(_) => EntryKind::Machine,
        }
    }
}

/// Apontamento de horas de colaborador ou de máquina numa operação iniciada. A taxa vigente na
/// data de trabalho fica no snapshot gravado; aqui só se sabe se havia taxa (FR-029).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TimeEntryRecord {
    pub header: EntryHeader,
    pub operation_id: ProductionOperationId,
    pub resource: TimeResource,
    pub work_center_id: WorkCenterId,
    pub hours: WorkHours,
    pub work_date: CivilDate,
    pub is_rework: bool,
    pub has_rate: bool,
}

/// Qualquer apontamento, como devolvido por estorno e listas.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProductionEntryRecord {
    MaterialConsumption(MaterialConsumptionRecord),
    MaterialLoss(MaterialLossRecord),
    Labor(TimeEntryRecord),
    Machine(TimeEntryRecord),
    Scrap(ScrapEntryRecord),
}

impl ProductionEntryRecord {
    pub const fn kind(&self) -> EntryKind {
        match self {
            Self::MaterialConsumption(_) => EntryKind::MaterialConsumption,
            Self::MaterialLoss(_) => EntryKind::MaterialLoss,
            Self::Labor(_) => EntryKind::Labor,
            Self::Machine(_) => EntryKind::Machine,
            Self::Scrap(_) => EntryKind::Scrap,
        }
    }

    pub const fn header(&self) -> &EntryHeader {
        match self {
            Self::MaterialConsumption(record) => &record.header,
            Self::MaterialLoss(record) => &record.header,
            Self::Labor(record) | Self::Machine(record) => &record.header,
            Self::Scrap(record) => &record.header,
        }
    }
}

/// Pedido de perda já validado.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewMaterialLoss {
    pub id: Uuid,
    pub idempotency_key: Uuid,
    pub order_id: ProductionOrderId,
    pub material_id: MaterialId,
    pub quantity: Decimal,
    pub unit: UnitOfMeasure,
    pub reason: ExecutionReason,
}

impl NewMaterialLoss {
    pub fn matches(&self, existing: &MaterialLossRecord) -> bool {
        existing.header.order_id == self.order_id
            && existing.material_id == self.material_id
            && existing.input_quantity.normalize() == self.quantity.normalize()
            && existing.unit == self.unit
            && existing.reason == self.reason
    }
}

/// Pedido de refugo já validado.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewScrapEntry {
    pub id: Uuid,
    pub idempotency_key: Uuid,
    pub order_id: ProductionOrderId,
    pub operation_id: Option<ProductionOperationId>,
    pub quantity: ScrapQuantity,
    pub reason: ExecutionReason,
}

impl NewScrapEntry {
    pub fn matches(&self, existing: &ScrapEntryRecord) -> bool {
        existing.header.order_id == self.order_id
            && existing.operation_id == self.operation_id
            && existing.quantity == self.quantity
            && existing.reason == self.reason
    }
}

/// Perda como chega do contrato.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialLossInput {
    pub material_id: MaterialId,
    pub quantity: String,
    pub unit_code: String,
    pub reason: String,
}

/// Refugo como chega do contrato.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScrapEntryInput {
    pub operation_id: Option<ProductionOperationId>,
    pub quantity: i64,
    pub reason: String,
}

/// Pedido de apontamento de tempo já validado (a data contra o início da ordem e o dia de hoje
/// é conferida na transação, research R11).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewTimeEntry {
    pub id: Uuid,
    pub idempotency_key: Uuid,
    pub order_id: ProductionOrderId,
    pub operation_id: ProductionOperationId,
    pub resource: TimeResource,
    pub hours: WorkHours,
    pub work_date: CivilDate,
    pub is_rework: bool,
}

impl NewTimeEntry {
    pub fn matches(&self, existing: &TimeEntryRecord) -> bool {
        existing.header.order_id == self.order_id
            && existing.operation_id == self.operation_id
            && existing.resource == self.resource
            && existing.hours == self.hours
            && existing.work_date == self.work_date
            && existing.is_rework == self.is_rework
    }
}

/// Apontamento de tempo como chega do contrato (`employee_id` ou `machine_id` em
/// `resource_id`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TimeEntryInput {
    pub operation_id: ProductionOperationId,
    pub resource_id: Uuid,
    pub hours: String,
    pub work_date: String,
    pub is_rework: bool,
}

/// Pedido de consumo já validado; `id` só é usado se a chave for nova.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewMaterialConsumption {
    pub id: Uuid,
    pub idempotency_key: Uuid,
    pub order_id: ProductionOrderId,
    pub material_id: MaterialId,
    pub quantity: Decimal,
    pub unit: UnitOfMeasure,
    pub reason: Option<ExecutionReason>,
    pub is_rework: bool,
}

impl NewMaterialConsumption {
    /// A repetição da chave devolve o original só com os mesmos dados (research R6).
    pub fn matches(&self, existing: &MaterialConsumptionRecord) -> bool {
        existing.header.order_id == self.order_id
            && existing.material_id == self.material_id
            && existing.input_quantity.normalize() == self.quantity.normalize()
            && existing.unit == self.unit
            && existing.reason == self.reason
            && existing.is_rework == self.is_rework
    }
}

/// Pedido de estorno já validado; `return_movement_key` é a chave do movimento de devolução
/// (gerada no servidor, research R5) e só é usada se o estorno for novo.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewEntryReversal {
    pub kind: EntryKind,
    pub order_id: ProductionOrderId,
    pub entry_id: Uuid,
    pub idempotency_key: Uuid,
    pub reason: ExecutionReason,
    pub return_movement_key: Uuid,
}

impl NewEntryReversal {
    /// Mesma chave só devolve o estorno original para o mesmo apontamento e motivo (R7).
    pub fn matches(&self, existing: &EntryHeader) -> bool {
        existing.id == self.entry_id
            && existing.order_id == self.order_id
            && existing.reversal.as_ref().is_some_and(|reversal| {
                reversal.idempotency_key == self.idempotency_key && reversal.reason == self.reason
            })
    }
}

/// Entrega de peças boas gravada, com o movimento de entrada de acabado e, depois do estorno,
/// o de saída.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductionOutputRecord {
    pub header: EntryHeader,
    pub variant_id: VariantId,
    pub quantity: OutputQuantity,
    pub movement_id: Uuid,
    pub return_movement_id: Option<Uuid>,
}

/// Pedido de entrega já validado; a chave do movimento é gerada pelo servidor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewProductionOutput {
    pub id: Uuid,
    pub idempotency_key: Uuid,
    pub order_id: ProductionOrderId,
    pub quantity: OutputQuantity,
    pub movement_key: Uuid,
}

impl NewProductionOutput {
    /// Mesma chave só devolve a entrega original para a mesma ordem e quantidade.
    pub fn matches(&self, existing: &ProductionOutputRecord) -> bool {
        existing.header.order_id == self.order_id && existing.quantity == self.quantity
    }
}

/// Entrega como chega do contrato.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OutputInput {
    pub quantity: i64,
}

/// Estorno de entrega já validado; a chave do movimento de saída é gerada pelo servidor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewOutputReversal {
    pub order_id: ProductionOrderId,
    pub entry_id: Uuid,
    pub idempotency_key: Uuid,
    pub reason: ExecutionReason,
    pub return_movement_key: Uuid,
}

impl NewOutputReversal {
    /// Mesma chave só devolve o estorno original para a mesma entrega e motivo.
    pub fn matches(&self, existing: &EntryHeader) -> bool {
        existing.id == self.entry_id
            && existing.order_id == self.order_id
            && existing.reversal.as_ref().is_some_and(|reversal| {
                reversal.idempotency_key == self.idempotency_key && reversal.reason == self.reason
            })
    }
}

/// Página de entregas com o total da ordem.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputPage {
    pub items: Vec<ProductionOutputRecord>,
    pub total: u64,
}

/// Filtros do relatório de produção por período (datas UTC obrigatórias), como chegam.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OutputReportQuery {
    pub from: Option<String>,
    pub to: Option<String>,
    pub variant_id: Option<VariantId>,
    pub limit: u32,
    pub offset: u32,
}

/// Peças boas e refugadas (líquidas de estornos) de uma variante num dia UTC.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputReportRow {
    pub day: CivilDate,
    /// Variante com SKU e produto atuais do catálogo (ADR-025).
    pub variant: VariantReference,
    pub good_quantity: u64,
    pub scrap_quantity: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputReportPage {
    pub items: Vec<OutputReportRow>,
    pub total: u64,
}

/// Consumo como chega do contrato.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialConsumptionInput {
    pub material_id: MaterialId,
    pub quantity: String,
    pub unit_code: String,
    pub reason: Option<String>,
    pub is_rework: bool,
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
    /// Consumo (research R6): advisory lock da chave e replay antes das regras; ordem
    /// `in_progress` sob lock; material e unidade pelo dono; saída e baixa da reserva pela porta
    /// do Inventory; apontamento e auditoria na mesma transação.
    async fn record_material_consumption(
        &self,
        tenant_id: TenantId,
        request: &NewMaterialConsumption,
        actor_user_id: UserId,
    ) -> Result<MaterialConsumptionRecord, ProductionRepositoryError>;
    /// Perda (decisão D3): só disponibilidade livre e saldo físico; não toca a reserva.
    async fn record_material_loss(
        &self,
        tenant_id: TenantId,
        request: &NewMaterialLoss,
        actor_user_id: UserId,
    ) -> Result<MaterialLossRecord, ProductionRepositoryError>;
    /// Refugo de peças com operação opcional da ordem; sem efeito em estoque.
    async fn record_scrap_entry(
        &self,
        tenant_id: TenantId,
        request: &NewScrapEntry,
        actor_user_id: UserId,
    ) -> Result<ScrapEntryRecord, ProductionRepositoryError>;
    /// Mão de obra ou máquina (research R6/R8/R9): operação da ordem já iniciada, recurso
    /// ativo (máquina do centro da operação) e snapshot da taxa vigente na data de trabalho.
    async fn record_time_entry(
        &self,
        tenant_id: TenantId,
        request: &NewTimeEntry,
        actor_user_id: UserId,
    ) -> Result<TimeEntryRecord, ProductionRepositoryError>;
    /// Estorno total, uma única vez (research R7), com o efeito inverso no Inventory.
    async fn reverse_entry(
        &self,
        tenant_id: TenantId,
        request: &NewEntryReversal,
        actor_user_id: UserId,
    ) -> Result<ProductionEntryRecord, ProductionRepositoryError>;
    /// Ordem, totais líquidos de consumo excedente e perda por material e unidade-base dos
    /// materiais fora da ficha, sem lock; ordem de outra loja → 404.
    async fn material_usage(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
    ) -> Result<MaterialUsageSource, ProductionRepositoryError>;
    /// Apontamentos de um tipo da ordem por `recorded_at, id`; ordem de outra loja → 404.
    async fn list_entries(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        kind: EntryKind,
        page: EntryPage,
    ) -> Result<Vec<ProductionEntryRecord>, ProductionRepositoryError>;
    /// Entrega de peças boas (research R7): advisory lock da chave e replay antes das regras;
    /// ordem `in_progress` sob lock; teto do planejado; operações concluídas quando atinge o
    /// total; entrada de acabado pela porta do Inventory; conclusão automática e auditoria.
    async fn record_output(
        &self,
        tenant_id: TenantId,
        request: &NewProductionOutput,
        actor_user_id: UserId,
    ) -> Result<ProductionOutputRecord, ProductionRepositoryError>;
    /// Estorno total e único da entrega, com a saída de acabado pelo custo médio (D2).
    async fn reverse_output(
        &self,
        tenant_id: TenantId,
        request: &NewOutputReversal,
        actor_user_id: UserId,
    ) -> Result<ProductionOutputRecord, ProductionRepositoryError>;
    /// Entregas da ordem por `recorded_at, id`, com o total; ordem de outra loja → 404.
    async fn list_outputs(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        page: EntryPage,
    ) -> Result<OutputPage, ProductionRepositoryError>;
    /// Relatório de produção por dia UTC e variante, por dia desc e `variant_id`.
    async fn output_report(
        &self,
        tenant_id: TenantId,
        period: ReportPeriod,
        variant_id: Option<VariantId>,
        limit: u32,
        offset: u32,
    ) -> Result<OutputReportPage, ProductionRepositoryError>;
    /// Conclusão declarada com as peças boas atuais (D3/D4), sob lock da ordem.
    async fn complete_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        reason: &CompletionReason,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError>;
    /// `completed → closed` numa transação (research R8): libera as reservas remanescentes,
    /// congela o custo real e audita; ordem já encerrada é devolvida sem gravação.
    async fn close_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        note: Option<&super::ClosingNote>,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError>;
    /// `released → in_progress` sob lock da ordem, gravando o início uma única vez.
    async fn start_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError>;
    /// `in_progress → paused`, abrindo uma pausa com o motivo.
    async fn pause_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        reason: &ExecutionReason,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError>;
    /// `paused → in_progress`, fechando a pausa aberta.
    async fn resume_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError>;
    /// Transição de uma operação da ordem sob lock da ordem; operação de outra ordem → 404.
    async fn change_operation_status(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        operation_id: ProductionOperationId,
        transition: OperationTransition,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError>;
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

/// Início, pausa e retomada da ordem e transições das operações (Ciclo 21, US1).
impl ProductionService {
    pub async fn start_order(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
    ) -> Result<ProductionOrderRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Execute).await?;
        self.repository()
            .start_order(tenant_id, order_id, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn pause_order(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        reason: &str,
    ) -> Result<ProductionOrderRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Execute).await?;
        let reason = ExecutionReason::new(reason).map_err(map_domain_error)?;
        self.repository()
            .pause_order(tenant_id, order_id, &reason, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn resume_order(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
    ) -> Result<ProductionOrderRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Execute).await?;
        self.repository()
            .resume_order(tenant_id, order_id, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn change_operation_status(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        operation_id: ProductionOperationId,
        transition: OperationTransition,
    ) -> Result<OrderOperationRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Execute).await?;
        self.repository()
            .change_operation_status(tenant_id, order_id, operation_id, transition, actor.user_id)
            .await
            .map_err(map_repository_error)?
            .operation(operation_id)
            .ok_or(ProductionApplicationError::Storage)
    }
}

/// Apontamentos e estornos (Ciclo 21, US2 a US4).
impl ProductionService {
    pub async fn record_material_consumption(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        idempotency_key: Option<Uuid>,
        input: MaterialConsumptionInput,
    ) -> Result<MaterialConsumptionRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Execute).await?;
        let quantity = parse_material_quantity(&input.quantity)?;
        let unit = parse_unit(&input.unit_code)?;
        let reason = parse_optional_reason(input.reason.as_deref())?;
        let idempotency_key = idempotency_key.ok_or(ProductionApplicationError::Validation)?;
        let request = NewMaterialConsumption {
            id: Uuid::new_v4(),
            idempotency_key,
            order_id,
            material_id: input.material_id,
            quantity,
            unit,
            reason,
            is_rework: input.is_rework,
        };
        self.repository()
            .record_material_consumption(tenant_id, &request, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn record_material_loss(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        idempotency_key: Option<Uuid>,
        input: MaterialLossInput,
    ) -> Result<MaterialLossRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Execute).await?;
        let quantity = parse_material_quantity(&input.quantity)?;
        let unit = parse_unit(&input.unit_code)?;
        let reason = ExecutionReason::new(&input.reason).map_err(map_domain_error)?;
        let idempotency_key = idempotency_key.ok_or(ProductionApplicationError::Validation)?;
        let request = NewMaterialLoss {
            id: Uuid::new_v4(),
            idempotency_key,
            order_id,
            material_id: input.material_id,
            quantity,
            unit,
            reason,
        };
        self.repository()
            .record_material_loss(tenant_id, &request, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn record_scrap_entry(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        idempotency_key: Option<Uuid>,
        input: ScrapEntryInput,
    ) -> Result<ScrapEntryRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Execute).await?;
        let quantity = u32::try_from(input.quantity)
            .map_err(|_| ProductionApplicationError::Validation)
            .and_then(|quantity| ScrapQuantity::new(quantity).map_err(map_domain_error))?;
        let reason = ExecutionReason::new(&input.reason).map_err(map_domain_error)?;
        let idempotency_key = idempotency_key.ok_or(ProductionApplicationError::Validation)?;
        let request = NewScrapEntry {
            id: Uuid::new_v4(),
            idempotency_key,
            order_id,
            operation_id: input.operation_id,
            quantity,
            reason,
        };
        self.repository()
            .record_scrap_entry(tenant_id, &request, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn record_labor_entry(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        idempotency_key: Option<Uuid>,
        input: TimeEntryInput,
    ) -> Result<TimeEntryRecord, ProductionApplicationError> {
        let resource = TimeResource::Employee(EmployeeId(input.resource_id));
        self.record_time_entry(actor, order_id, idempotency_key, input, resource)
            .await
    }

    pub async fn record_machine_entry(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        idempotency_key: Option<Uuid>,
        input: TimeEntryInput,
    ) -> Result<TimeEntryRecord, ProductionApplicationError> {
        let resource = TimeResource::Machine(MachineId(input.resource_id));
        self.record_time_entry(actor, order_id, idempotency_key, input, resource)
            .await
    }

    async fn record_time_entry(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        idempotency_key: Option<Uuid>,
        input: TimeEntryInput,
        resource: TimeResource,
    ) -> Result<TimeEntryRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Execute).await?;
        let hours = WorkHours::new(parse_decimal_text(&input.hours)?).map_err(map_domain_error)?;
        let work_date = parse_date(&input.work_date)?;
        let idempotency_key = idempotency_key.ok_or(ProductionApplicationError::Validation)?;
        let request = NewTimeEntry {
            id: Uuid::new_v4(),
            idempotency_key,
            order_id,
            operation_id: input.operation_id,
            resource,
            hours,
            work_date,
            is_rework: input.is_rework,
        };
        self.repository()
            .record_time_entry(tenant_id, &request, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn reverse_entry(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        kind: EntryKind,
        entry_id: Uuid,
        idempotency_key: Option<Uuid>,
        reason: &str,
    ) -> Result<ProductionEntryRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Execute).await?;
        let reason = ExecutionReason::new(reason).map_err(map_domain_error)?;
        let idempotency_key = idempotency_key.ok_or(ProductionApplicationError::Validation)?;
        let request = NewEntryReversal {
            kind,
            order_id,
            entry_id,
            idempotency_key,
            reason,
            return_movement_key: Uuid::new_v4(),
        };
        self.repository()
            .reverse_entry(tenant_id, &request, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn material_usage(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
    ) -> Result<MaterialUsage, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Read).await?;
        let source = self
            .repository()
            .material_usage(tenant_id, order_id)
            .await
            .map_err(map_repository_error)?;
        MaterialUsage::from_source(&source)
    }

    pub async fn list_entries(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        kind: EntryKind,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<ProductionEntryRecord>, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Read).await?;
        if !crate::application::is_valid_page(limit, offset) {
            return Err(ProductionApplicationError::Validation);
        }
        self.repository()
            .list_entries(tenant_id, order_id, kind, EntryPage { limit, offset })
            .await
            .map_err(map_repository_error)
    }
}

/// Entregas, conclusão e estorno de entrega (Ciclo 22, US1).
impl ProductionService {
    pub async fn record_output(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        idempotency_key: Option<Uuid>,
        input: OutputInput,
    ) -> Result<ProductionOutputRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Execute).await?;
        let quantity = u32::try_from(input.quantity)
            .map_err(|_| ProductionApplicationError::Validation)
            .and_then(|quantity| OutputQuantity::new(quantity).map_err(map_domain_error))?;
        let idempotency_key = idempotency_key.ok_or(ProductionApplicationError::Validation)?;
        let request = NewProductionOutput {
            id: Uuid::new_v4(),
            idempotency_key,
            order_id,
            quantity,
            movement_key: Uuid::new_v4(),
        };
        self.repository()
            .record_output(tenant_id, &request, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn reverse_output(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        entry_id: Uuid,
        idempotency_key: Option<Uuid>,
        reason: &str,
    ) -> Result<ProductionOutputRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Execute).await?;
        let reason = ExecutionReason::new(reason).map_err(map_domain_error)?;
        let idempotency_key = idempotency_key.ok_or(ProductionApplicationError::Validation)?;
        let request = NewOutputReversal {
            order_id,
            entry_id,
            idempotency_key,
            reason,
            return_movement_key: Uuid::new_v4(),
        };
        self.repository()
            .reverse_output(tenant_id, &request, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_outputs(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        limit: u32,
        offset: u32,
    ) -> Result<OutputPage, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Read).await?;
        if !crate::application::is_valid_page(limit, offset) {
            return Err(ProductionApplicationError::Validation);
        }
        self.repository()
            .list_outputs(tenant_id, order_id, EntryPage { limit, offset })
            .await
            .map_err(map_repository_error)
    }

    pub async fn complete_order(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        reason: &str,
    ) -> Result<ProductionOrderRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Execute).await?;
        let reason = CompletionReason::new(reason).map_err(map_domain_error)?;
        self.repository()
            .complete_order(tenant_id, order_id, &reason, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    /// Encerra a ordem concluída; a nota é opcional (1 a 500 caracteres).
    pub async fn close_order(
        &self,
        actor: &AuthenticatedSession,
        order_id: ProductionOrderId,
        note: Option<&str>,
    ) -> Result<ProductionOrderRecord, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Execute).await?;
        let note = note
            .map(super::ClosingNote::new)
            .transpose()
            .map_err(map_domain_error)?;
        self.repository()
            .close_order(tenant_id, order_id, note.as_ref(), actor.user_id)
            .await
            .map_err(map_repository_error)
    }
}

/// Relatório de produção por período (Ciclo 22, US5): só quantidades, `production.read`.
impl ProductionService {
    pub async fn output_report(
        &self,
        actor: &AuthenticatedSession,
        query: OutputReportQuery,
    ) -> Result<OutputReportPage, ProductionApplicationError> {
        let tenant_id = self.authorize(actor, ProductionOperation::Read).await?;
        let from = parse_date(
            query
                .from
                .as_deref()
                .ok_or(ProductionApplicationError::Validation)?,
        )?;
        let to = parse_date(
            query
                .to
                .as_deref()
                .ok_or(ProductionApplicationError::Validation)?,
        )?;
        let period =
            ReportPeriod::new(from, to).map_err(|_| ProductionApplicationError::Validation)?;
        if !crate::application::is_valid_page(query.limit, query.offset) {
            return Err(ProductionApplicationError::Validation);
        }
        self.repository()
            .output_report(
                tenant_id,
                period,
                query.variant_id,
                query.limit,
                query.offset,
            )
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

/// Decimal estrito `^[0-9]+(\.[0-9]+)?$` (sem sinal, expoente ou espaços).
fn parse_decimal_text(text: &str) -> Result<Decimal, ProductionApplicationError> {
    let (integer, fraction) = match text.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (text, None),
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(integer) || integer.len() > 18 || fraction.is_some_and(|part| !digits(part)) {
        return Err(ProductionApplicationError::Validation);
    }
    Decimal::from_str_exact(text).map_err(|_| ProductionApplicationError::Validation)
}

/// Quantidade de material: maior que zero e com até 6 casas (research R11).
fn parse_material_quantity(text: &str) -> Result<Decimal, ProductionApplicationError> {
    let value = parse_decimal_text(text)?.normalize();
    if value <= Decimal::ZERO || value.scale() > super::MATERIAL_QUANTITY_SCALE {
        return Err(ProductionApplicationError::Validation);
    }
    Ok(value)
}

fn parse_unit(code: &str) -> Result<UnitOfMeasure, ProductionApplicationError> {
    UnitOfMeasure::from_code(code).ok_or(ProductionApplicationError::Validation)
}

fn parse_optional_reason(
    reason: Option<&str>,
) -> Result<Option<ExecutionReason>, ProductionApplicationError> {
    reason
        .map(ExecutionReason::new)
        .transpose()
        .map_err(map_domain_error)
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
        ProductionError::OrderNotInProgress => {
            ProductionApplicationError::Conflict(ConflictKind::OrderNotInProgress)
        }
        ProductionError::OperationNotStarted => {
            ProductionApplicationError::Conflict(ConflictKind::OperationNotStarted)
        }
        ProductionError::AlreadyReversed => {
            ProductionApplicationError::Conflict(ConflictKind::AlreadyReversed)
        }
        ProductionError::ReasonRequired => {
            ProductionApplicationError::Conflict(ConflictKind::ReasonRequired)
        }
        ProductionError::OutputExceedsPlanned => {
            ProductionApplicationError::Conflict(ConflictKind::OutputExceedsPlanned)
        }
        ProductionError::OperationsNotCompleted => {
            ProductionApplicationError::Conflict(ConflictKind::OperationsNotCompleted)
        }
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
