//! Contexto Product Engineering (ADR-021): versões da ficha técnica e do roteiro por variante.
//! Cada versão guarda juntos os itens (materiais) e as operações. Domínio puro, sem SQLx, Axum
//! nem I/O.

use crate::{
    catalog::VariantId,
    identity::{TenantId, UserId},
    materials::{MaterialId, UnitOfMeasure},
    resources::{MachineId, WorkCenterId},
};
use rust_decimal::Decimal;
use std::collections::{HashMap, HashSet};
use thiserror::Error;
use uuid::Uuid;

pub mod application;
pub mod infrastructure;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SpecificationVersionId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum EngineeringError {
    #[error("item quantity is invalid")]
    InvalidQuantity,
    #[error("quantity exceeds the supported decimal precision")]
    QuantityPrecision,
    #[error("planned loss is invalid")]
    InvalidLoss,
    #[error("operation minutes are invalid")]
    InvalidMinutes,
    #[error("operation sequence is invalid")]
    InvalidSequence,
    #[error("operation name is invalid")]
    InvalidName,
    #[error("version notes are invalid")]
    InvalidNotes,
    #[error("version number or revision is invalid")]
    InvalidRevision,
    #[error("a material appears more than once in the version")]
    DuplicateMaterial,
    #[error("an operation sequence appears more than once in the version")]
    DuplicateSequence,
    #[error("the version has too many items or operations")]
    TooManyEntries,
    #[error("the unit is not allowed for the material")]
    UnitNotAllowed,
    #[error("the version state does not allow this transition")]
    InvalidTransition,
    #[error("the draft revision is stale")]
    StaleRevision,
    #[error("the version needs at least one item and one operation")]
    IncompleteSpecification,
    #[error("a referenced material or resource is inactive")]
    InactiveReference,
    #[error("the machine does not belong to the operation work center")]
    MachineWorkCenterMismatch,
    #[error("the variant is archived")]
    ArchivedVariant,
    #[error("the variant already has an open draft")]
    DraftAlreadyExists,
    #[error("a referenced variant, material or resource does not exist")]
    ReferenceNotFound,
}

/// Casas decimais aceitas em quantidades e minutos (ADR-007, ADR-021).
pub const QUANTITY_SCALE: u32 = 6;
/// Casas decimais aceitas na perda planejada percentual.
pub const LOSS_SCALE: u32 = 4;

/// Maior valor de `NUMERIC(18, 6)`: 12 dígitos inteiros e 6 decimais.
const MAX_QUANTITY: Decimal = Decimal::from_parts(2_808_348_671, 232_830_643, 0, false, 6);
/// Maior valor de `NUMERIC(12, 6)`: 6 dígitos inteiros e 6 decimais.
const MAX_MINUTES: Decimal = Decimal::from_parts(3_567_587_327, 232, 0, false, 6);
const ONE_HUNDRED: Decimal = Decimal::from_parts(100, 0, 0, false, 0);

/// Interpreta texto decimal estrito (`^[0-9]+(\.[0-9]+)?$`). Devolve o valor e a quantidade de
/// casas decimais escritas; nunca arredonda.
fn parse_decimal_text(text: &str) -> Option<(Decimal, u32)> {
    let (integer, fraction) = match text.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (text, None),
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(integer) || integer.len() > 18 || fraction.is_some_and(|part| !digits(part)) {
        return None;
    }
    let places = fraction.map_or(0, str::len);
    if places > 28 {
        return None;
    }
    let value = Decimal::from_str_exact(text).ok()?;
    Some((value, u32::try_from(places).ok()?))
}

fn is_negative(value: Decimal) -> bool {
    value.is_sign_negative() && !value.is_zero()
}

/// Quantidade por unidade da variante: maior que zero, no máximo 6 casas, sem arredondar.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ItemQuantity(Decimal);

impl ItemQuantity {
    pub fn new(value: Decimal) -> Result<Self, EngineeringError> {
        if value.scale() > QUANTITY_SCALE {
            return Err(EngineeringError::QuantityPrecision);
        }
        if value <= Decimal::ZERO || value > MAX_QUANTITY {
            return Err(EngineeringError::InvalidQuantity);
        }
        Ok(Self(value))
    }

    pub fn parse(text: &str) -> Result<Self, EngineeringError> {
        let (value, places) = parse_decimal_text(text).ok_or(EngineeringError::InvalidQuantity)?;
        if places > QUANTITY_SCALE {
            return Err(EngineeringError::QuantityPrecision);
        }
        Self::new(value)
    }

    pub const fn value(self) -> Decimal {
        self.0
    }
}

/// Perda planejada percentual sobre a quantidade líquida: `0 <= p < 100`, até 4 casas.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlannedLossPercent(Decimal);

impl PlannedLossPercent {
    pub fn new(value: Decimal) -> Result<Self, EngineeringError> {
        if value.scale() > LOSS_SCALE || is_negative(value) || value >= ONE_HUNDRED {
            return Err(EngineeringError::InvalidLoss);
        }
        Ok(Self(value))
    }

    pub fn parse(text: &str) -> Result<Self, EngineeringError> {
        let (value, places) = parse_decimal_text(text).ok_or(EngineeringError::InvalidLoss)?;
        if places > LOSS_SCALE {
            return Err(EngineeringError::InvalidLoss);
        }
        Self::new(value)
    }

    pub const fn value(self) -> Decimal {
        self.0
    }
}

/// Sequência da operação no roteiro: 1 a 9.999, única na versão.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct OperationSequence(u16);

impl OperationSequence {
    pub fn new(value: i64) -> Result<Self, EngineeringError> {
        if !(1..=9_999).contains(&value) {
            return Err(EngineeringError::InvalidSequence);
        }
        u16::try_from(value)
            .map(Self)
            .map_err(|_| EngineeringError::InvalidSequence)
    }

    pub const fn value(self) -> u16 {
        self.0
    }
}

const OPERATION_NAME_MAX_CHARS: usize = 100;

/// Nome da operação: sem espaços nas pontas, 1 a 100 caracteres, sem caracteres de controle.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperationName(String);

impl OperationName {
    pub fn parse(value: &str) -> Result<Self, EngineeringError> {
        let value = value.trim();
        let length = value.chars().count();
        if length == 0 || length > OPERATION_NAME_MAX_CHARS || value.chars().any(char::is_control) {
            return Err(EngineeringError::InvalidName);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Tempo em minutos: não negativo, até 6 casas, sem arredondar.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OperationMinutes(Decimal);

impl OperationMinutes {
    pub fn new(value: Decimal) -> Result<Self, EngineeringError> {
        if value.scale() > QUANTITY_SCALE || is_negative(value) || value > MAX_MINUTES {
            return Err(EngineeringError::InvalidMinutes);
        }
        Ok(Self(value))
    }

    pub fn parse(text: &str) -> Result<Self, EngineeringError> {
        let (value, places) = parse_decimal_text(text).ok_or(EngineeringError::InvalidMinutes)?;
        if places > QUANTITY_SCALE {
            return Err(EngineeringError::InvalidMinutes);
        }
        Self::new(value)
    }

    pub const fn value(self) -> Decimal {
        self.0
    }

    pub fn is_zero(self) -> bool {
        self.0.is_zero()
    }
}

const NOTES_MAX_CHARS: usize = 1_000;

/// Observação opcional da versão; vazia ou só com espaços significa ausente.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VersionNotes(String);

impl VersionNotes {
    pub fn parse(value: Option<&str>) -> Result<Option<Self>, EngineeringError> {
        match value.map(str::trim) {
            None | Some("") => Ok(None),
            Some(text) if text.chars().count() > NOTES_MAX_CHARS => {
                Err(EngineeringError::InvalidNotes)
            }
            Some(text) => Ok(Some(Self(text.to_owned()))),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Número sequencial da versão na variante, a partir de 1, nunca reaproveitado.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct VersionNumber(u32);

impl VersionNumber {
    pub fn new(value: u32) -> Result<Self, EngineeringError> {
        if value == 0 {
            return Err(EngineeringError::InvalidRevision);
        }
        Ok(Self(value))
    }

    pub const fn value(self) -> u32 {
        self.0
    }
}

/// Número de edição do rascunho (`revision`), começa em 1 e sobe a cada alteração. Não se
/// confunde com "revisão", que é uma nova versão criada a partir de outra.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DraftRevision(u32);

impl DraftRevision {
    pub const INITIAL: Self = Self(1);

    pub fn new(value: u32) -> Result<Self, EngineeringError> {
        if value == 0 {
            return Err(EngineeringError::InvalidRevision);
        }
        Ok(Self(value))
    }

    pub fn next(self) -> Result<Self, EngineeringError> {
        self.0
            .checked_add(1)
            .map(Self)
            .ok_or(EngineeringError::InvalidRevision)
    }

    pub const fn value(self) -> u32 {
        self.0
    }
}

/// Tipo do item: material direto ou embalagem de fabricação.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ItemKind {
    DirectMaterial,
    Packaging,
}

impl ItemKind {
    pub const fn key(self) -> &'static str {
        match self {
            Self::DirectMaterial => "direct_material",
            Self::Packaging => "packaging",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "direct_material" => Some(Self::DirectMaterial),
            "packaging" => Some(Self::Packaging),
            _ => None,
        }
    }
}

/// Estado da versão: `draft → approved → obsolete`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpecificationStatus {
    Draft,
    Approved,
    Obsolete,
}

impl SpecificationStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Approved => "approved",
            Self::Obsolete => "obsolete",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "draft" => Some(Self::Draft),
            "approved" => Some(Self::Approved),
            "obsolete" => Some(Self::Obsolete),
            _ => None,
        }
    }

    /// Só `draft → approved` e `approved → obsolete` são transições válidas.
    pub const fn can_transition_to(self, target: Self) -> bool {
        matches!(
            (self, target),
            (Self::Draft, Self::Approved) | (Self::Approved, Self::Obsolete)
        )
    }
}

/// Como o rascunho nasceu: vazio, revisão de versão da mesma variante ou cópia de outra.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VersionOrigin {
    Empty,
    Revision,
    Copy,
}

impl VersionOrigin {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Revision => "revision",
            Self::Copy => "copy",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "empty" => Some(Self::Empty),
            "revision" => Some(Self::Revision),
            "copy" => Some(Self::Copy),
            _ => None,
        }
    }
}

/// Máximo de itens por versão (FR-030).
pub const MAX_ITEMS: usize = 200;
/// Máximo de operações por versão (FR-030).
pub const MAX_OPERATIONS: usize = 100;

/// Situação de um material para a unidade de um item, lida sob lock pelo adapter do Materials.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MaterialReference {
    pub active: bool,
    pub base_unit: UnitOfMeasure,
    /// A unidade é a unidade-base ou uma conversão habilitada para o material.
    pub unit_allowed: bool,
}

/// Situação de uma máquina, lida sob lock pelo adapter do Resources.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MachineReference {
    pub active: bool,
    pub work_center_id: WorkCenterId,
}

/// Relatório das referências de um conteúdo, lido dentro da transação que grava. Uma
/// referência ausente do relatório não existe no tenant.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReferenceReport {
    pub variant_archived: bool,
    materials: HashMap<(MaterialId, UnitOfMeasure), MaterialReference>,
    work_centers: HashMap<WorkCenterId, bool>,
    machines: HashMap<MachineId, MachineReference>,
}

impl ReferenceReport {
    pub fn new(variant_archived: bool) -> Self {
        Self {
            variant_archived,
            ..Self::default()
        }
    }

    pub fn add_material(
        &mut self,
        material_id: MaterialId,
        unit: UnitOfMeasure,
        reference: MaterialReference,
    ) {
        self.materials.insert((material_id, unit), reference);
    }

    /// `active` indica se o centro de trabalho está ativo.
    pub fn add_work_center(&mut self, work_center_id: WorkCenterId, active: bool) {
        self.work_centers.insert(work_center_id, active);
    }

    pub fn add_machine(&mut self, machine_id: MachineId, reference: MachineReference) {
        self.machines.insert(machine_id, reference);
    }

    fn material(
        &self,
        material_id: MaterialId,
        unit: UnitOfMeasure,
    ) -> Result<&MaterialReference, EngineeringError> {
        self.materials
            .get(&(material_id, unit))
            .ok_or(EngineeringError::ReferenceNotFound)
    }

    fn work_center_active(&self, work_center_id: WorkCenterId) -> Result<bool, EngineeringError> {
        self.work_centers
            .get(&work_center_id)
            .copied()
            .ok_or(EngineeringError::ReferenceNotFound)
    }

    fn machine(&self, machine_id: MachineId) -> Result<&MachineReference, EngineeringError> {
        self.machines
            .get(&machine_id)
            .ok_or(EngineeringError::ReferenceNotFound)
    }

    /// Todas as referências do conteúdo precisam existir no tenant.
    fn ensure_known(
        &self,
        materials: impl Iterator<Item = (MaterialId, UnitOfMeasure)>,
        operations: &[RoutingOperation],
    ) -> Result<(), EngineeringError> {
        for (material_id, unit) in materials {
            self.material(material_id, unit)?;
        }
        for operation in operations {
            self.work_center_active(operation.work_center_id)?;
            if let Some(machine_id) = operation.machine_id {
                self.machine(machine_id)?;
            }
        }
        Ok(())
    }
}

/// Item informado pelo cliente, com formato já validado e ainda sem a conversão para a
/// unidade-base.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ItemDraft {
    pub material_id: MaterialId,
    pub kind: ItemKind,
    pub quantity: ItemQuantity,
    pub unit: UnitOfMeasure,
    pub planned_loss: PlannedLossPercent,
}

/// Item da ficha técnica: quantidade e unidade informadas, quantidade equivalente na
/// unidade-base (sem arredondar) e perda planejada.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpecificationItem {
    material_id: MaterialId,
    kind: ItemKind,
    quantity: ItemQuantity,
    unit: UnitOfMeasure,
    base_unit: UnitOfMeasure,
    base_quantity: Decimal,
    planned_loss: PlannedLossPercent,
}

impl SpecificationItem {
    /// Converte a quantidade para a unidade-base do material. A unidade precisa estar
    /// habilitada e ser da mesma dimensão; conversão com mais de 6 casas é recusada.
    pub fn new(draft: ItemDraft, material: &MaterialReference) -> Result<Self, EngineeringError> {
        if !material.unit_allowed || draft.unit.dimension() != material.base_unit.dimension() {
            return Err(EngineeringError::UnitNotAllowed);
        }
        let converted = draft
            .quantity
            .value()
            .checked_mul(draft.unit.factor_to_reference())
            .and_then(|value| value.checked_div(material.base_unit.factor_to_reference()))
            .ok_or(EngineeringError::InvalidQuantity)?
            .normalize();
        if converted.scale() > QUANTITY_SCALE {
            return Err(EngineeringError::QuantityPrecision);
        }
        if converted <= Decimal::ZERO || converted > MAX_QUANTITY {
            return Err(EngineeringError::InvalidQuantity);
        }
        Ok(Self {
            material_id: draft.material_id,
            kind: draft.kind,
            quantity: draft.quantity,
            unit: draft.unit,
            base_unit: material.base_unit,
            base_quantity: converted,
            planned_loss: draft.planned_loss,
        })
    }

    /// Reconstitui um item persistido.
    pub fn restore(
        draft: ItemDraft,
        base_unit: UnitOfMeasure,
        base_quantity: Decimal,
    ) -> Result<Self, EngineeringError> {
        if base_quantity <= Decimal::ZERO || base_quantity.scale() > QUANTITY_SCALE {
            return Err(EngineeringError::InvalidQuantity);
        }
        Ok(Self {
            material_id: draft.material_id,
            kind: draft.kind,
            quantity: draft.quantity,
            unit: draft.unit,
            base_unit,
            base_quantity,
            planned_loss: draft.planned_loss,
        })
    }

    pub fn material_id(&self) -> MaterialId {
        self.material_id
    }

    pub fn kind(&self) -> ItemKind {
        self.kind
    }

    pub fn quantity(&self) -> ItemQuantity {
        self.quantity
    }

    pub fn unit(&self) -> UnitOfMeasure {
        self.unit
    }

    pub fn base_unit(&self) -> UnitOfMeasure {
        self.base_unit
    }

    pub fn base_quantity(&self) -> Decimal {
        self.base_quantity
    }

    pub fn planned_loss(&self) -> PlannedLossPercent {
        self.planned_loss
    }

    /// Necessidade bruta na unidade-base: quantidade × (1 + perda/100), exata.
    pub fn gross_base_quantity(&self) -> Decimal {
        let loss = self.base_quantity * self.planned_loss.value() / ONE_HUNDRED;
        (self.base_quantity + loss).normalize()
    }
}

/// Operação do roteiro: sequência, nome, centro, máquina opcional e tempos em minutos.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoutingOperation {
    sequence: OperationSequence,
    name: OperationName,
    work_center_id: WorkCenterId,
    machine_id: Option<MachineId>,
    setup_minutes: OperationMinutes,
    run_minutes_per_unit: OperationMinutes,
}

impl RoutingOperation {
    /// Ao menos um dos tempos precisa ser maior que zero.
    pub fn new(
        sequence: OperationSequence,
        name: OperationName,
        work_center_id: WorkCenterId,
        machine_id: Option<MachineId>,
        setup_minutes: OperationMinutes,
        run_minutes_per_unit: OperationMinutes,
    ) -> Result<Self, EngineeringError> {
        if setup_minutes.is_zero() && run_minutes_per_unit.is_zero() {
            return Err(EngineeringError::InvalidMinutes);
        }
        Ok(Self {
            sequence,
            name,
            work_center_id,
            machine_id,
            setup_minutes,
            run_minutes_per_unit,
        })
    }

    pub fn sequence(&self) -> OperationSequence {
        self.sequence
    }

    pub fn name(&self) -> &OperationName {
        &self.name
    }

    pub fn work_center_id(&self) -> WorkCenterId {
        self.work_center_id
    }

    pub fn machine_id(&self) -> Option<MachineId> {
        self.machine_id
    }

    pub fn setup_minutes(&self) -> OperationMinutes {
        self.setup_minutes
    }

    pub fn run_minutes_per_unit(&self) -> OperationMinutes {
        self.run_minutes_per_unit
    }
}

/// Limites, material único e sequência única; devolve as operações ordenadas por sequência.
fn validate_entries(
    materials: impl Iterator<Item = MaterialId>,
    item_count: usize,
    mut operations: Vec<RoutingOperation>,
) -> Result<Vec<RoutingOperation>, EngineeringError> {
    if item_count > MAX_ITEMS || operations.len() > MAX_OPERATIONS {
        return Err(EngineeringError::TooManyEntries);
    }
    let mut seen = HashSet::new();
    for material_id in materials {
        if !seen.insert(material_id) {
            return Err(EngineeringError::DuplicateMaterial);
        }
    }
    operations.sort_by_key(RoutingOperation::sequence);
    if operations
        .windows(2)
        .any(|pair| pair[0].sequence == pair[1].sequence)
    {
        return Err(EngineeringError::DuplicateSequence);
    }
    Ok(operations)
}

/// Conteúdo informado num `PUT`, com formato e unicidades validados, antes de resolver as
/// referências.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContentDraft {
    notes: Option<VersionNotes>,
    items: Vec<ItemDraft>,
    operations: Vec<RoutingOperation>,
}

impl ContentDraft {
    pub fn new(
        notes: Option<VersionNotes>,
        items: Vec<ItemDraft>,
        operations: Vec<RoutingOperation>,
    ) -> Result<Self, EngineeringError> {
        let operations = validate_entries(
            items.iter().map(|item| item.material_id),
            items.len(),
            operations,
        )?;
        Ok(Self {
            notes,
            items,
            operations,
        })
    }

    pub fn notes(&self) -> Option<&VersionNotes> {
        self.notes.as_ref()
    }

    pub fn items(&self) -> &[ItemDraft] {
        &self.items
    }

    pub fn operations(&self) -> &[RoutingOperation] {
        &self.operations
    }
}

/// Conteúdo de uma versão: observação, itens na ordem informada e operações por sequência.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SpecificationContent {
    notes: Option<VersionNotes>,
    items: Vec<SpecificationItem>,
    operations: Vec<RoutingOperation>,
}

impl SpecificationContent {
    pub fn empty(notes: Option<VersionNotes>) -> Self {
        Self {
            notes,
            ..Self::default()
        }
    }

    pub fn new(
        notes: Option<VersionNotes>,
        items: Vec<SpecificationItem>,
        operations: Vec<RoutingOperation>,
    ) -> Result<Self, EngineeringError> {
        let operations = validate_entries(
            items.iter().map(SpecificationItem::material_id),
            items.len(),
            operations,
        )?;
        Ok(Self {
            notes,
            items,
            operations,
        })
    }

    pub fn notes(&self) -> Option<&VersionNotes> {
        self.notes.as_ref()
    }

    pub fn items(&self) -> &[SpecificationItem] {
        &self.items
    }

    pub fn operations(&self) -> &[RoutingOperation] {
        &self.operations
    }

    fn is_complete(&self) -> bool {
        !self.items.is_empty() && !self.operations.is_empty()
    }

    /// Resolve o rascunho com o relatório: todas as referências precisam existir; material,
    /// centro ou máquina que não aparece no conteúdo atual precisa estar ativo; o par centro e
    /// máquina que não aparece no conteúdo atual precisa ser coerente (decisões D4, D5, D12).
    fn resolve(
        &self,
        draft: ContentDraft,
        references: &ReferenceReport,
    ) -> Result<Self, EngineeringError> {
        references.ensure_known(
            draft.items.iter().map(|item| (item.material_id, item.unit)),
            &draft.operations,
        )?;
        let current_materials: HashSet<MaterialId> = self
            .items
            .iter()
            .map(SpecificationItem::material_id)
            .collect();
        let current_centers: HashSet<WorkCenterId> = self
            .operations
            .iter()
            .map(RoutingOperation::work_center_id)
            .collect();
        let current_machines: HashSet<MachineId> = self
            .operations
            .iter()
            .filter_map(RoutingOperation::machine_id)
            .collect();
        let current_pairs: HashSet<(WorkCenterId, MachineId)> = self
            .operations
            .iter()
            .filter_map(|operation| {
                operation
                    .machine_id
                    .map(|machine_id| (operation.work_center_id, machine_id))
            })
            .collect();
        let mut items = Vec::with_capacity(draft.items.len());
        for item in draft.items {
            let material = references.material(item.material_id, item.unit)?;
            if !material.active && !current_materials.contains(&item.material_id) {
                return Err(EngineeringError::InactiveReference);
            }
            items.push(SpecificationItem::new(item, material)?);
        }
        for operation in &draft.operations {
            let center_active = references.work_center_active(operation.work_center_id)?;
            if !center_active && !current_centers.contains(&operation.work_center_id) {
                return Err(EngineeringError::InactiveReference);
            }
            if let Some(machine_id) = operation.machine_id {
                let machine = references.machine(machine_id)?;
                if !machine.active && !current_machines.contains(&machine_id) {
                    return Err(EngineeringError::InactiveReference);
                }
                if machine.work_center_id != operation.work_center_id
                    && !current_pairs.contains(&(operation.work_center_id, machine_id))
                {
                    return Err(EngineeringError::MachineWorkCenterMismatch);
                }
            }
        }
        Ok(Self {
            notes: draft.notes,
            items,
            operations: draft.operations,
        })
    }
}

/// Verificação completa das referências no momento da aprovação (FR-009).
pub struct ApprovalReadiness;

impl ApprovalReadiness {
    /// Na ordem: referências existentes, variante não arquivada, referências ativas, unidades
    /// permitidas e cada máquina no centro da sua operação.
    pub fn check(
        content: &SpecificationContent,
        references: &ReferenceReport,
    ) -> Result<(), EngineeringError> {
        references.ensure_known(
            content
                .items
                .iter()
                .map(|item| (item.material_id, item.unit)),
            &content.operations,
        )?;
        if references.variant_archived {
            return Err(EngineeringError::ArchivedVariant);
        }
        for item in &content.items {
            if !references.material(item.material_id, item.unit)?.active {
                return Err(EngineeringError::InactiveReference);
            }
        }
        for operation in &content.operations {
            if !references.work_center_active(operation.work_center_id)? {
                return Err(EngineeringError::InactiveReference);
            }
            if let Some(machine_id) = operation.machine_id
                && !references.machine(machine_id)?.active
            {
                return Err(EngineeringError::InactiveReference);
            }
        }
        for item in &content.items {
            if !references
                .material(item.material_id, item.unit)?
                .unit_allowed
            {
                return Err(EngineeringError::UnitNotAllowed);
            }
        }
        for operation in &content.operations {
            if let Some(machine_id) = operation.machine_id
                && references.machine(machine_id)?.work_center_id != operation.work_center_id
            {
                return Err(EngineeringError::MachineWorkCenterMismatch);
            }
        }
        Ok(())
    }
}

/// Um rascunho novo (vazio, revisão ou cópia) exige variante não arquivada e sem rascunho
/// aberto (FR-004, FR-022).
pub fn ensure_can_open_draft(
    variant_archived: bool,
    has_open_draft: bool,
) -> Result<(), EngineeringError> {
    if variant_archived {
        return Err(EngineeringError::ArchivedVariant);
    }
    if has_open_draft {
        return Err(EngineeringError::DraftAlreadyExists);
    }
    Ok(())
}

/// Dados de identificação e estado de uma versão, sem o conteúdo.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VersionHeader {
    pub id: SpecificationVersionId,
    pub tenant_id: TenantId,
    pub variant_id: VariantId,
    pub number: VersionNumber,
    pub status: SpecificationStatus,
    pub revision: DraftRevision,
    pub origin: VersionOrigin,
    /// Nulo para rascunho vazio e quando o rascunho de origem foi excluído.
    pub source_version_id: Option<SpecificationVersionId>,
    pub created_by: UserId,
    /// Presente sse a versão não é rascunho.
    pub approved_by: Option<UserId>,
    /// Presente sse a versão é obsoleta.
    pub obsoleted_by: Option<UserId>,
}

/// Versão da especificação de fabricação: ficha técnica e roteiro juntos (ADR-021).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SpecificationVersion {
    header: VersionHeader,
    content: SpecificationContent,
}

impl SpecificationVersion {
    /// Rascunho vazio.
    pub fn new_draft(
        id: SpecificationVersionId,
        tenant_id: TenantId,
        variant_id: VariantId,
        number: VersionNumber,
        notes: Option<VersionNotes>,
        created_by: UserId,
    ) -> Self {
        Self {
            header: VersionHeader {
                id,
                tenant_id,
                variant_id,
                number,
                status: SpecificationStatus::Draft,
                revision: DraftRevision::INITIAL,
                origin: VersionOrigin::Empty,
                source_version_id: None,
                created_by,
                approved_by: None,
                obsoleted_by: None,
            },
            content: SpecificationContent::empty(notes),
        }
    }

    /// Rascunho com os mesmos itens e operações de `source`: revisão quando a variante é a
    /// mesma, cópia quando é outra. Sem observação informada, mantém a da origem.
    pub fn derive_from(
        source: &Self,
        id: SpecificationVersionId,
        variant_id: VariantId,
        number: VersionNumber,
        notes: Option<VersionNotes>,
        created_by: UserId,
    ) -> Self {
        let origin = if source.header.variant_id == variant_id {
            VersionOrigin::Revision
        } else {
            VersionOrigin::Copy
        };
        Self {
            header: VersionHeader {
                id,
                tenant_id: source.header.tenant_id,
                variant_id,
                number,
                status: SpecificationStatus::Draft,
                revision: DraftRevision::INITIAL,
                origin,
                source_version_id: Some(source.header.id),
                created_by,
                approved_by: None,
                obsoleted_by: None,
            },
            content: SpecificationContent {
                notes: notes.or_else(|| source.content.notes.clone()),
                items: source.content.items.clone(),
                operations: source.content.operations.clone(),
            },
        }
    }

    /// Reconstitui uma versão persistida.
    pub fn restore(header: VersionHeader, content: SpecificationContent) -> Self {
        Self { header, content }
    }

    pub fn header(&self) -> &VersionHeader {
        &self.header
    }

    pub fn content(&self) -> &SpecificationContent {
        &self.content
    }

    pub fn id(&self) -> SpecificationVersionId {
        self.header.id
    }

    fn ensure_editable(&self, expected: DraftRevision) -> Result<(), EngineeringError> {
        if self.header.status != SpecificationStatus::Draft {
            return Err(EngineeringError::InvalidTransition);
        }
        if self.header.revision != expected {
            return Err(EngineeringError::StaleRevision);
        }
        Ok(())
    }

    /// Substitui observação, itens e operações do rascunho e incrementa o número de edição.
    pub fn replace_content(
        &mut self,
        expected: DraftRevision,
        draft: ContentDraft,
        references: &ReferenceReport,
    ) -> Result<(), EngineeringError> {
        self.ensure_editable(expected)?;
        let content = self.content.resolve(draft, references)?;
        let revision = self.header.revision.next()?;
        self.content = content;
        self.header.revision = revision;
        Ok(())
    }

    /// Aprova o rascunho lido (`expected`): exige ao menos um item e uma operação e passa por
    /// `ApprovalReadiness`. Tornar obsoleta a vigente anterior é papel do repositório, na mesma
    /// transação.
    pub fn approve(
        &mut self,
        expected: DraftRevision,
        actor: UserId,
        references: &ReferenceReport,
    ) -> Result<(), EngineeringError> {
        self.ensure_editable(expected)?;
        if !self.content.is_complete() {
            return Err(EngineeringError::IncompleteSpecification);
        }
        ApprovalReadiness::check(&self.content, references)?;
        self.header.status = SpecificationStatus::Approved;
        self.header.approved_by = Some(actor);
        Ok(())
    }

    /// Só a versão aprovada pode ficar obsoleta.
    pub fn make_obsolete(&mut self, actor: UserId) -> Result<(), EngineeringError> {
        if !self
            .header
            .status
            .can_transition_to(SpecificationStatus::Obsolete)
        {
            return Err(EngineeringError::InvalidTransition);
        }
        self.header.status = SpecificationStatus::Obsolete;
        self.header.obsoleted_by = Some(actor);
        Ok(())
    }

    /// Só rascunhos podem ser excluídos.
    pub fn is_deletable(&self) -> bool {
        self.header.status == SpecificationStatus::Draft
    }
}

#[cfg(test)]
#[path = "../tests/unit/engineering.rs"]
mod tests;
