//! Contexto Costing (ADR-022): custo estimado sob demanda, custo padrão (snapshot imutável)
//! e taxa de overhead da loja. Domínio puro, sem SQLx, Axum nem I/O.
//!
//! Dinheiro em `Decimal` (BRL), nunca ponto flutuante. Cada linha de custo é arredondada uma
//! vez para 6 casas, metade-para-o-par; totais são somas de linhas arredondadas; margens têm
//! 2 casas.

pub use crate::resources::CivilDate;
use crate::{
    engineering::SpecificationVersionId,
    materials::{MaterialId, UnitOfMeasure},
    resources::{LaborRateId, MachineId, MachineRateId, WorkCenterId},
};
use rust_decimal::{Decimal, RoundingStrategy};
use thiserror::Error;
use uuid::Uuid;

pub mod actual;
pub mod application;
pub mod infrastructure;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct OverheadRateId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct StandardCostId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum CostingError {
    #[error("costing input is invalid")]
    Validation,
    #[error("rate must start after the latest non-cancelled rate")]
    RateNotAfterLatest,
    #[error("rate adjustment cannot start before today")]
    RateBeforeToday,
    #[error("rate is already in effect")]
    RateAlreadyEffective,
    #[error("estimate is incomplete")]
    IncompleteEstimate,
    #[error("variant has no current specification version")]
    NoCurrentSpecification,
    #[error("cost calculation overflowed")]
    Overflow,
}

/// Casas decimais de custos, taxas e minutos.
pub const COST_SCALE: u32 = 6;
/// Casas decimais das margens.
pub const MARGIN_SCALE: u32 = 2;

/// Maior valor representável em `NUMERIC(15, 6)`: 9 dígitos inteiros e 6 decimais.
const MAX_RATE: Decimal = Decimal::from_parts(2_764_472_319, 232_830, 0, false, COST_SCALE);

/// Taxa de overhead em BRL por hora de mão de obra direta: não negativa, no máximo 6 casas e
/// 999.999.999,999999, nunca arredondada.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverheadHourlyRate(Decimal);

impl OverheadHourlyRate {
    pub fn new(value: Decimal) -> Result<Self, CostingError> {
        if value.scale() > COST_SCALE
            || (value.is_sign_negative() && !value.is_zero())
            || value > MAX_RATE
        {
            return Err(CostingError::Validation);
        }
        Ok(Self(value))
    }

    /// Aceita somente `^[0-9]{1,9}(\.[0-9]{1,6})?$`; casas a mais são recusadas.
    pub fn parse(text: &str) -> Result<Self, CostingError> {
        let (integer, fraction) = match text.split_once('.') {
            Some((integer, fraction)) => (integer, Some(fraction)),
            None => (text, None),
        };
        let digits =
            |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        if !digits(integer)
            || integer.len() > 9
            || fraction.is_some_and(|part| !digits(part) || part.len() > COST_SCALE as usize)
        {
            return Err(CostingError::Validation);
        }
        let value: Decimal = text.parse().map_err(|_| CostingError::Validation)?;
        Self::new(value)
    }

    pub const fn value(self) -> Decimal {
        self.0
    }
}

/// Componentes do custo de uma unidade (arquitetura §5.12).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CostComponent {
    DirectMaterial,
    Packaging,
    Labor,
    Machine,
    Overhead,
}

impl CostComponent {
    pub const ALL: [Self; 5] = [
        Self::DirectMaterial,
        Self::Packaging,
        Self::Labor,
        Self::Machine,
        Self::Overhead,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::DirectMaterial => "direct_material",
            Self::Packaging => "packaging",
            Self::Labor => "labor",
            Self::Machine => "machine",
            Self::Overhead => "overhead",
        }
    }
}

/// Tipo de um item da ficha: material direto ou embalagem de fabricação.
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

    pub const fn component(self) -> CostComponent {
        match self {
            Self::DirectMaterial => CostComponent::DirectMaterial,
            Self::Packaging => CostComponent::Packaging,
        }
    }
}

/// Custo ou taxa ausente que torna a estimativa incompleta (nunca somado como zero).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pendency {
    MaterialWithoutCost(MaterialId),
    LaborRateMissing(WorkCenterId),
    MachineRateMissing(MachineId),
    OverheadRateMissing,
}

impl Pendency {
    pub const fn kind(self) -> &'static str {
        match self {
            Self::MaterialWithoutCost(_) => "material_without_cost",
            Self::LaborRateMissing(_) => "labor_rate_missing",
            Self::MachineRateMissing(_) => "machine_rate_missing",
            Self::OverheadRateMissing => "overhead_rate_missing",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EstimateStatus {
    Complete,
    Incomplete,
    NoCurrentSpecification,
}

impl EstimateStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Incomplete => "incomplete",
            Self::NoCurrentSpecification => "no_current_specification",
        }
    }
}

/// Uma taxa de overhead do histórico, vista apenas pela vigência.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverheadRateEntry {
    pub id: OverheadRateId,
    pub effective_from: CivilDate,
    pub cancelled: bool,
}

/// Regras de vigência da taxa de overhead da loja, espelhando as taxas do ADR-019 com erros
/// próprios do Costing (research R8).
pub struct OverheadSchedule;

impl OverheadSchedule {
    /// A nova taxa começa depois do início mais recente não cancelado e, se a loja já tem taxa
    /// não cancelada, não antes de hoje (UTC). A primeira taxa pode começar em qualquer data.
    pub fn validate_new_rate(
        active_starts: &[CivilDate],
        effective_from: CivilDate,
        today: CivilDate,
    ) -> Result<(), CostingError> {
        let Some(latest) = active_starts.iter().max() else {
            return Ok(());
        };
        if effective_from <= *latest {
            return Err(CostingError::RateNotAfterLatest);
        }
        if effective_from < today {
            return Err(CostingError::RateBeforeToday);
        }
        Ok(())
    }

    /// A taxa vigente na data: a de maior início não cancelado até a data, inclusive.
    pub fn effective_on(entries: &[OverheadRateEntry], date: CivilDate) -> Option<OverheadRateId> {
        entries
            .iter()
            .filter(|entry| !entry.cancelled && entry.effective_from <= date)
            .max_by_key(|entry| entry.effective_from)
            .map(|entry| entry.id)
    }

    /// Somente uma taxa que começa depois de hoje (UTC) pode ser cancelada.
    pub fn ensure_cancellable(
        effective_from: CivilDate,
        today: CivilDate,
    ) -> Result<(), CostingError> {
        if effective_from > today {
            Ok(())
        } else {
            Err(CostingError::RateAlreadyEffective)
        }
    }
}

/// Taxa aplicada: id da taxa de origem, valor por hora e início de vigência.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RateInput<Id> {
    pub rate_id: Id,
    pub hourly_rate: Decimal,
    pub effective_from: CivilDate,
}

/// Taxa de máquina aplicada, com a composição guardada no snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MachineRateInput {
    pub rate: RateInput<MachineRateId>,
    pub depreciation_per_hour: Decimal,
    pub energy_per_hour: Decimal,
    pub maintenance_per_hour: Decimal,
}

/// Item da versão vigente com o custo médio atual do material (`None` = sem custo).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ItemInput {
    pub position: u16,
    pub material_id: MaterialId,
    pub kind: ItemKind,
    pub base_quantity: Decimal,
    pub base_unit: UnitOfMeasure,
    pub planned_loss_percent: Decimal,
    pub average_unit_cost: Option<Decimal>,
}

/// Operação da versão vigente com as taxas vigentes na data de referência.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperationInput {
    pub sequence: u16,
    pub name: String,
    pub work_center_id: WorkCenterId,
    pub machine_id: Option<MachineId>,
    /// Informativo: nunca entra no cálculo (ADR-022).
    pub setup_minutes: Decimal,
    pub per_unit_minutes: Decimal,
    pub labor_rate: Option<RateInput<LaborRateId>>,
    pub machine_rate: Option<MachineRateInput>,
}

/// Versão vigente (aprovada) da ficha técnica da variante.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SpecificationInput {
    pub version_id: SpecificationVersionId,
    pub version_number: u32,
    pub items: Vec<ItemInput>,
    pub operations: Vec<OperationInput>,
}

/// Entradas do cálculo, montadas pela infraestrutura a partir dos adapters dos contextos
/// donos (research R2).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EstimateInputs {
    pub reference_date: CivilDate,
    pub specification: Option<SpecificationInput>,
    pub overhead_rate: Option<RateInput<OverheadRateId>>,
}

/// Linha de item: dados de origem, necessidade bruta exata e custo (`None` = pendente).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ItemCostLine {
    pub item: ItemInput,
    pub gross_quantity: Decimal,
    pub cost: Option<Decimal>,
}

/// Linha de operação: dados de origem, taxas e custos. `machine_cost` é `None` sem máquina
/// ou com a taxa de máquina pendente.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperationCostLine {
    pub operation: OperationInput,
    pub labor_cost: Option<Decimal>,
    pub machine_cost: Option<Decimal>,
}

/// Overhead sobre os minutos de mão de obra direta; as horas são informativas.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverheadLine {
    pub direct_labor_minutes: Decimal,
    pub direct_labor_hours: Decimal,
    pub rate: Option<RateInput<OverheadRateId>>,
    pub cost: Option<Decimal>,
}

/// Totais por componente (6 casas); `None` quando alguma linha do componente está pendente
/// e, no total, quando algum componente está pendente.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ComponentTotals {
    pub direct_material: Option<Decimal>,
    pub packaging: Option<Decimal>,
    pub labor: Option<Decimal>,
    pub machine: Option<Decimal>,
    pub overhead: Option<Decimal>,
    pub total: Option<Decimal>,
}

/// Composição de uma estimativa com versão vigente.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EstimateComposition {
    pub version_id: SpecificationVersionId,
    pub version_number: u32,
    pub items: Vec<ItemCostLine>,
    pub operations: Vec<OperationCostLine>,
    pub overhead: OverheadLine,
    pub totals: ComponentTotals,
}

/// Estimativa sob demanda (não persistida). Sem versão vigente não há composição.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CostEstimate {
    pub status: EstimateStatus,
    pub reference_date: CivilDate,
    pub composition: Option<EstimateComposition>,
    /// Itens por posição, operações por sequência, overhead; sem repetir tipo e referência.
    pub pendencies: Vec<Pendency>,
}

fn round_to(value: Decimal, places: u32) -> Decimal {
    let mut rounded = value.round_dp_with_strategy(places, RoundingStrategy::MidpointNearestEven);
    rounded.rescale(places);
    rounded
}

fn add(left: Decimal, right: Decimal) -> Result<Decimal, CostingError> {
    left.checked_add(right).ok_or(CostingError::Overflow)
}

fn multiply(left: Decimal, right: Decimal) -> Result<Decimal, CostingError> {
    left.checked_mul(right).ok_or(CostingError::Overflow)
}

fn divide(left: Decimal, right: Decimal) -> Result<Decimal, CostingError> {
    left.checked_div(right).ok_or(CostingError::Overflow)
}

/// `round6(minutos × taxa / 60)`: multiplica antes de dividir e arredonda uma vez.
fn minutes_cost(minutes: Decimal, hourly_rate: Decimal) -> Result<Decimal, CostingError> {
    Ok(round_to(
        divide(multiply(minutes, hourly_rate)?, Decimal::from(60))?,
        COST_SCALE,
    ))
}

/// Horas de mão de obra direta exibidas (informativas): `round6(minutos / 60)`.
pub fn direct_labor_hours(minutes: Decimal) -> Result<Decimal, CostingError> {
    Ok(round_to(divide(minutes, Decimal::from(60))?, COST_SCALE))
}

/// Soma de linhas de um componente; `None` se alguma linha estiver pendente.
#[derive(Clone, Copy)]
struct ComponentSum(Option<Decimal>);

impl ComponentSum {
    const fn new() -> Self {
        Self(Some(Decimal::ZERO))
    }

    fn push(&mut self, line: Option<Decimal>) -> Result<(), CostingError> {
        self.0 = match (self.0, line) {
            (Some(sum), Some(line)) => Some(add(sum, line)?),
            _ => None,
        };
        Ok(())
    }

    fn value(self) -> Option<Decimal> {
        self.0.map(|sum| round_to(sum, COST_SCALE))
    }
}

impl CostEstimate {
    /// Calcula a estimativa (research R4/R5). Só falha por overflow, nunca por pânico.
    pub fn calculate(inputs: EstimateInputs) -> Result<Self, CostingError> {
        let EstimateInputs {
            reference_date,
            specification,
            overhead_rate,
        } = inputs;
        let Some(specification) = specification else {
            return Ok(Self {
                status: EstimateStatus::NoCurrentSpecification,
                reference_date,
                composition: None,
                pendencies: Vec::new(),
            });
        };
        let SpecificationInput {
            version_id,
            version_number,
            mut items,
            mut operations,
        } = specification;
        items.sort_by_key(|item| item.position);
        operations.sort_by_key(|operation| operation.sequence);

        let mut pendencies = Vec::new();
        let mut note = |pendency: Pendency| {
            if !pendencies.contains(&pendency) {
                pendencies.push(pendency);
            }
        };
        let mut direct_material = ComponentSum::new();
        let mut packaging = ComponentSum::new();
        let mut item_lines = Vec::with_capacity(items.len());
        for item in items {
            let loss_factor = add(
                Decimal::ONE,
                divide(item.planned_loss_percent, Decimal::from(100))?,
            )?;
            let gross_quantity = multiply(item.base_quantity, loss_factor)?.normalize();
            let cost = match item.average_unit_cost {
                Some(average) => Some(round_to(multiply(gross_quantity, average)?, COST_SCALE)),
                None => {
                    note(Pendency::MaterialWithoutCost(item.material_id));
                    None
                }
            };
            match item.kind {
                ItemKind::DirectMaterial => direct_material.push(cost)?,
                ItemKind::Packaging => packaging.push(cost)?,
            }
            item_lines.push(ItemCostLine {
                item,
                gross_quantity,
                cost,
            });
        }

        let mut labor = ComponentSum::new();
        let mut machine = ComponentSum::new();
        let mut direct_labor_minutes = Decimal::ZERO;
        let mut operation_lines = Vec::with_capacity(operations.len());
        for operation in operations {
            direct_labor_minutes = add(direct_labor_minutes, operation.per_unit_minutes)?;
            let without_run = operation.per_unit_minutes.is_zero();
            let labor_cost = match (&operation.labor_rate, without_run) {
                (Some(rate), _) => {
                    Some(minutes_cost(operation.per_unit_minutes, rate.hourly_rate)?)
                }
                (None, true) => Some(round_to(Decimal::ZERO, COST_SCALE)),
                (None, false) => {
                    note(Pendency::LaborRateMissing(operation.work_center_id));
                    None
                }
            };
            labor.push(labor_cost)?;
            let machine_cost = match (operation.machine_id, &operation.machine_rate) {
                (None, _) => None,
                (Some(_), Some(rate)) => Some(minutes_cost(
                    operation.per_unit_minutes,
                    rate.rate.hourly_rate,
                )?),
                (Some(_), None) if without_run => Some(round_to(Decimal::ZERO, COST_SCALE)),
                (Some(machine_id), None) => {
                    note(Pendency::MachineRateMissing(machine_id));
                    machine.push(None)?;
                    None
                }
            };
            if machine_cost.is_some() {
                machine.push(machine_cost)?;
            }
            operation_lines.push(OperationCostLine {
                operation,
                labor_cost,
                machine_cost,
            });
        }

        let overhead_cost = match overhead_rate {
            Some(rate) => Some(minutes_cost(direct_labor_minutes, rate.hourly_rate)?),
            None => {
                note(Pendency::OverheadRateMissing);
                None
            }
        };
        let overhead = OverheadLine {
            direct_labor_minutes: direct_labor_minutes.normalize(),
            direct_labor_hours: direct_labor_hours(direct_labor_minutes)?,
            rate: overhead_rate,
            cost: overhead_cost,
        };

        let mut total = ComponentSum::new();
        let components = [
            direct_material.value(),
            packaging.value(),
            labor.value(),
            machine.value(),
            overhead_cost,
        ];
        for component in components {
            total.push(component)?;
        }
        let totals = ComponentTotals {
            direct_material: components[0],
            packaging: components[1],
            labor: components[2],
            machine: components[3],
            overhead: components[4],
            total: total.value(),
        };
        let status = if pendencies.is_empty() {
            EstimateStatus::Complete
        } else {
            EstimateStatus::Incomplete
        };
        Ok(Self {
            status,
            reference_date,
            composition: Some(EstimateComposition {
                version_id,
                version_number,
                items: item_lines,
                operations: operation_lines,
                overhead,
                totals,
            }),
            pendencies,
        })
    }

    /// Total geral, presente só na estimativa completa.
    pub fn total(&self) -> Option<Decimal> {
        self.composition
            .as_ref()
            .and_then(|composition| composition.totals.total)
    }
}

/// Totais de um custo padrão: sempre presentes, porque só uma estimativa completa é fixada.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StandardTotals {
    pub direct_material: Decimal,
    pub packaging: Decimal,
    pub labor: Decimal,
    pub machine: Decimal,
    pub overhead: Decimal,
    pub total: Decimal,
}

/// Custo padrão: snapshot imutável de uma estimativa completa, com todas as linhas, origens
/// (versão, custos médios, taxas e vigências) e totais (ADR-022).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StandardCost {
    pub reference_date: CivilDate,
    pub composition: EstimateComposition,
    pub overhead_rate: RateInput<OverheadRateId>,
    pub totals: StandardTotals,
}

impl StandardCost {
    /// Só uma estimativa `Complete` vira padrão.
    pub fn fix_from(estimate: CostEstimate) -> Result<Self, CostingError> {
        match estimate.status {
            EstimateStatus::Complete => {}
            EstimateStatus::Incomplete => return Err(CostingError::IncompleteEstimate),
            EstimateStatus::NoCurrentSpecification => {
                return Err(CostingError::NoCurrentSpecification);
            }
        }
        let composition = estimate
            .composition
            .ok_or(CostingError::NoCurrentSpecification)?;
        let overhead_rate = composition
            .overhead
            .rate
            .ok_or(CostingError::IncompleteEstimate)?;
        let totals = composition.totals;
        let value = |total: Option<Decimal>| total.ok_or(CostingError::IncompleteEstimate);
        let totals = StandardTotals {
            direct_material: value(totals.direct_material)?,
            packaging: value(totals.packaging)?,
            labor: value(totals.labor)?,
            machine: value(totals.machine)?,
            overhead: value(totals.overhead)?,
            total: value(totals.total)?,
        };
        Ok(Self {
            reference_date: estimate.reference_date,
            composition,
            overhead_rate,
            totals,
        })
    }
}

/// Situação de uma variante no resumo por produto.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SummaryEntry {
    pub estimate_status: EstimateStatus,
    pub estimated_cost: Option<Decimal>,
    pub standard_cost: Option<Decimal>,
}

/// Agregados do resumo por produto (research R12): menor/maior estimado só entre estimativas
/// completas; menor/maior padrão só entre variantes com padrão vigente.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProductCostSummary {
    pub min_estimated_cost: Option<Decimal>,
    pub max_estimated_cost: Option<Decimal>,
    pub min_standard_cost: Option<Decimal>,
    pub max_standard_cost: Option<Decimal>,
    pub incomplete_count: usize,
    pub without_specification_count: usize,
    pub without_standard_count: usize,
}

impl ProductCostSummary {
    pub fn aggregate(entries: &[SummaryEntry]) -> Self {
        let estimated = || {
            entries
                .iter()
                .filter(|entry| entry.estimate_status == EstimateStatus::Complete)
                .filter_map(|entry| entry.estimated_cost)
        };
        let standard = || entries.iter().filter_map(|entry| entry.standard_cost);
        let count = |status: EstimateStatus| {
            entries
                .iter()
                .filter(|entry| entry.estimate_status == status)
                .count()
        };
        Self {
            min_estimated_cost: estimated().min(),
            max_estimated_cost: estimated().max(),
            min_standard_cost: standard().min(),
            max_standard_cost: standard().max(),
            incomplete_count: count(EstimateStatus::Incomplete),
            without_specification_count: count(EstimateStatus::NoCurrentSpecification),
            without_standard_count: entries
                .iter()
                .filter(|entry| entry.standard_cost.is_none())
                .count(),
        }
    }
}

/// Margem em valor e percentual (2 casas, metade-para-o-par).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Margin {
    pub amount: Option<Decimal>,
    pub percent: Option<Decimal>,
}

impl Margin {
    /// Ambos ausentes sem preço ou sem custo; percentual ausente com preço zero.
    pub fn calculate(price: Option<Decimal>, cost: Option<Decimal>) -> Self {
        let (Some(price), Some(cost)) = (price, cost) else {
            return Self {
                amount: None,
                percent: None,
            };
        };
        let difference = price.checked_sub(cost);
        let percent = if price.is_zero() {
            None
        } else {
            difference
                .and_then(|difference| difference.checked_mul(Decimal::from(100)))
                .and_then(|scaled| scaled.checked_div(price))
                .map(|percent| round_to(percent, MARGIN_SCALE))
        };
        Self {
            amount: difference.map(|difference| round_to(difference, MARGIN_SCALE)),
            percent,
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/costing.rs"]
mod tests;
