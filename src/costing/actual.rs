//! Custo real e variação da ordem de produção (Ciclo 22, ADR-022, research R4/R5). Domínio
//! puro: sem SQLx, Axum nem I/O.
//!
//! Os fatos (`OrderCostFacts`) são preenchidos por Production com os apontamentos não
//! estornados; os valores das saídas de material vêm do Inventory e as taxas de overhead do
//! próprio Costing. Cada linha é arredondada uma vez a 6 casas, metade-para-o-par; totais são
//! somas de linhas; um componente com pendência fica indisponível (`None`) e torna o total
//! indisponível, sem nunca somar a pendência como zero.

use super::{
    COST_SCALE, CivilDate, CostingError, ItemKind, MARGIN_SCALE, OverheadRateId, StandardCostId,
};
use super::{add, divide, multiply, round_to};
use crate::{
    catalog::VariantId,
    materials::MaterialId,
    resources::{EmployeeId, MachineId, WorkCenterId},
};
use rust_decimal::Decimal;
use std::collections::HashMap;
use uuid::Uuid;

/// Estado da ordem visto pelo Costing (cópia do estado de Production).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OrderStage {
    Draft,
    Planned,
    Released,
    InProgress,
    Paused,
    Completed,
    Closed,
    Cancelled,
}

impl OrderStage {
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
        [
            Self::Draft,
            Self::Planned,
            Self::Released,
            Self::InProgress,
            Self::Paused,
            Self::Completed,
            Self::Closed,
            Self::Cancelled,
        ]
        .into_iter()
        .find(|stage| stage.key() == key)
    }

    /// Ordem com execução a custear (decisão D7): em produção, pausada, concluída ou encerrada.
    pub const fn has_execution(self) -> bool {
        matches!(
            self,
            Self::InProgress | Self::Paused | Self::Completed | Self::Closed
        )
    }
}

/// Taxa (mão de obra, máquina ou overhead) usada numa linha: id e valor por hora.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RateSnapshot {
    pub id: Uuid,
    pub hourly_rate: Decimal,
}

/// Consumo real de material não estornado.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConsumptionFact {
    pub id: Uuid,
    pub material_id: MaterialId,
    pub base_quantity: Decimal,
    pub over_planned_quantity: Decimal,
    pub is_rework: bool,
    pub movement_id: Uuid,
}

/// Perda de material não estornada.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LossFact {
    pub id: Uuid,
    pub material_id: MaterialId,
    pub base_quantity: Decimal,
    pub movement_id: Uuid,
}

/// Apontamento de mão de obra não estornado, com o snapshot da taxa (ou sem taxa).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaborFact {
    pub id: Uuid,
    pub employee_id: EmployeeId,
    pub work_center_id: WorkCenterId,
    pub hours: Decimal,
    pub work_date: CivilDate,
    pub is_rework: bool,
    pub rate: Option<RateSnapshot>,
}

/// Apontamento de máquina não estornado, com o snapshot da taxa (ou sem taxa).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MachineFact {
    pub id: Uuid,
    pub machine_id: MachineId,
    pub hours: Decimal,
    pub work_date: CivilDate,
    pub is_rework: bool,
    pub rate: Option<RateSnapshot>,
}

/// Fatos de custo de uma ordem, entregues por Production (research R2, decisão D6).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderCostFacts {
    pub order_id: Uuid,
    pub order_number: u32,
    pub variant_id: VariantId,
    pub status: OrderStage,
    pub planned_quantity: u32,
    pub standard_cost_id: Option<StandardCostId>,
    pub completed_at: Option<String>,
    pub closed_at: Option<String>,
    /// Soma das entregas não estornadas.
    pub good_quantity: u32,
    /// Soma dos refugos não estornados.
    pub scrap_quantity: u32,
    /// Soma dos tempos de preparação planejados das operações (minutos).
    pub planned_setup_minutes: Decimal,
    /// Tipo de cada material do snapshot da ordem.
    pub material_kinds: Vec<(MaterialId, ItemKind)>,
    pub consumptions: Vec<ConsumptionFact>,
    pub losses: Vec<LossFact>,
    pub labor: Vec<LaborFact>,
    pub machine: Vec<MachineFact>,
}

impl OrderCostFacts {
    /// Movimentos de material cujos valores o Inventory precisa informar.
    pub fn movement_ids(&self) -> Vec<Uuid> {
        self.consumptions
            .iter()
            .map(|fact| fact.movement_id)
            .chain(self.losses.iter().map(|fact| fact.movement_id))
            .collect()
    }

    /// Datas de trabalho dos apontamentos de mão de obra (para as taxas de overhead).
    pub fn labor_dates(&self) -> Vec<CivilDate> {
        let mut dates: Vec<CivilDate> = self.labor.iter().map(|fact| fact.work_date).collect();
        dates.sort_unstable();
        dates.dedup();
        dates
    }
}

/// Taxa de overhead vigente numa data de trabalho.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverheadRateOnDate {
    pub id: OverheadRateId,
    pub hourly_rate: Decimal,
}

/// Componentes do custo real (arquitetura §5.12 mais perdas de material).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActualCostComponent {
    DirectMaterial,
    Packaging,
    MaterialLoss,
    Labor,
    Machine,
    Overhead,
}

impl ActualCostComponent {
    pub const fn key(self) -> &'static str {
        match self {
            Self::DirectMaterial => "direct_material",
            Self::Packaging => "packaging",
            Self::MaterialLoss => "material_loss",
            Self::Labor => "labor",
            Self::Machine => "machine",
            Self::Overhead => "overhead",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [
            Self::DirectMaterial,
            Self::Packaging,
            Self::MaterialLoss,
            Self::Labor,
            Self::Machine,
            Self::Overhead,
        ]
        .into_iter()
        .find(|component| component.key() == key)
    }
}

/// Origem de uma linha: o tipo de apontamento.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActualCostSource {
    MaterialConsumption,
    MaterialLoss,
    LaborEntry,
    MachineEntry,
}

impl ActualCostSource {
    pub const fn key(self) -> &'static str {
        match self {
            Self::MaterialConsumption => "material_consumption",
            Self::MaterialLoss => "material_loss",
            Self::LaborEntry => "labor_entry",
            Self::MachineEntry => "machine_entry",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [
            Self::MaterialConsumption,
            Self::MaterialLoss,
            Self::LaborEntry,
            Self::MachineEntry,
        ]
        .into_iter()
        .find(|source| source.key() == key)
    }
}

/// Linha do custo real: um apontamento (ou o overhead de um apontamento de mão de obra).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActualCostLine {
    pub component: ActualCostComponent,
    pub source_kind: ActualCostSource,
    pub source_id: Uuid,
    pub material_id: Option<MaterialId>,
    pub movement_id: Option<Uuid>,
    pub base_quantity: Option<Decimal>,
    pub over_planned_quantity: Option<Decimal>,
    pub employee_id: Option<EmployeeId>,
    pub machine_id: Option<MachineId>,
    pub hours: Option<Decimal>,
    pub work_date: Option<CivilDate>,
    pub rate_id: Option<Uuid>,
    pub rate: Option<Decimal>,
    pub is_rework: bool,
    /// `None` = indisponível (pendência).
    pub value: Option<Decimal>,
}

impl ActualCostLine {
    fn new(component: ActualCostComponent, source_kind: ActualCostSource, source_id: Uuid) -> Self {
        Self {
            component,
            source_kind,
            source_id,
            material_id: None,
            movement_id: None,
            base_quantity: None,
            over_planned_quantity: None,
            employee_id: None,
            machine_id: None,
            hours: None,
            work_date: None,
            rate_id: None,
            rate: None,
            is_rework: false,
            value: None,
        }
    }
}

/// Código da pendência que torna o custo real incompleto.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActualCostIssueCode {
    MaterialWithoutCost,
    LaborRateMissing,
    MachineRateMissing,
    OverheadRateMissing,
}

impl ActualCostIssueCode {
    pub const fn key(self) -> &'static str {
        match self {
            Self::MaterialWithoutCost => "material_without_cost",
            Self::LaborRateMissing => "labor_rate_missing",
            Self::MachineRateMissing => "machine_rate_missing",
            Self::OverheadRateMissing => "overhead_rate_missing",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [
            Self::MaterialWithoutCost,
            Self::LaborRateMissing,
            Self::MachineRateMissing,
            Self::OverheadRateMissing,
        ]
        .into_iter()
        .find(|code| code.key() == key)
    }
}

/// Pendência: apontamento de origem, referência (material, centro ou máquina) e data da taxa.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActualCostIssue {
    pub code: ActualCostIssueCode,
    pub source_id: Uuid,
    pub reference_id: Option<Uuid>,
    pub work_date: Option<CivilDate>,
}

/// Valores por componente e total; `None` = indisponível.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActualComponents {
    pub direct_material: Option<Decimal>,
    pub packaging: Option<Decimal>,
    pub material_loss: Option<Decimal>,
    pub labor: Option<Decimal>,
    pub machine: Option<Decimal>,
    pub overhead: Option<Decimal>,
    pub total: Option<Decimal>,
}

impl ActualComponents {
    /// Componentes informados e o total como soma deles (`None` se algum é `None`).
    pub fn with_total(
        direct_material: Option<Decimal>,
        packaging: Option<Decimal>,
        material_loss: Option<Decimal>,
        labor: Option<Decimal>,
        machine: Option<Decimal>,
        overhead: Option<Decimal>,
    ) -> Result<Self, CostingError> {
        let mut total = Sum::new();
        for value in [
            direct_material,
            packaging,
            material_loss,
            labor,
            machine,
            overhead,
        ] {
            total.push(value)?;
        }
        Ok(Self {
            direct_material,
            packaging,
            material_loss,
            labor,
            machine,
            overhead,
            total: total.value(),
        })
    }

    /// Valor de um componente.
    pub const fn get(&self, component: ActualCostComponent) -> Option<Decimal> {
        match component {
            ActualCostComponent::DirectMaterial => self.direct_material,
            ActualCostComponent::Packaging => self.packaging,
            ActualCostComponent::MaterialLoss => self.material_loss,
            ActualCostComponent::Labor => self.labor,
            ActualCostComponent::Machine => self.machine,
            ActualCostComponent::Overhead => self.overhead,
        }
    }
}

/// Soma de valores; `None` assim que um valor indisponível entra.
#[derive(Clone, Copy)]
struct Sum(Option<Decimal>);

impl Sum {
    const fn new() -> Self {
        Self(Some(Decimal::ZERO))
    }

    fn push(&mut self, value: Option<Decimal>) -> Result<(), CostingError> {
        self.0 = match (self.0, value) {
            (Some(sum), Some(value)) => Some(add(sum, value)?),
            _ => None,
        };
        Ok(())
    }

    fn value(self) -> Option<Decimal> {
        self.0.map(|sum| round_to(sum, COST_SCALE))
    }
}

/// Resultado do custo real: componentes, custo por peça, retrabalho, linhas e pendências.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActualCostResult {
    pub components: ActualComponents,
    pub unit_cost: Option<Decimal>,
    pub rework_cost: Option<Decimal>,
    pub lines: Vec<ActualCostLine>,
    pub issues: Vec<ActualCostIssue>,
}

/// `round6(horas × taxa)`.
fn hours_cost(hours: Decimal, hourly_rate: Decimal) -> Result<Decimal, CostingError> {
    Ok(round_to(multiply(hours, hourly_rate)?, COST_SCALE))
}

/// `round6(total / peças boas)`; `None` com zero peças ou total indisponível.
pub fn unit_cost(
    total: Option<Decimal>,
    good_quantity: u32,
) -> Result<Option<Decimal>, CostingError> {
    match total {
        Some(total) if good_quantity > 0 => Ok(Some(round_to(
            divide(total, Decimal::from(good_quantity))?,
            COST_SCALE,
        ))),
        _ => Ok(None),
    }
}

/// Média ponderada `round6(Σ total / Σ peças)`; `None` sem peças ou sem total.
pub fn average_unit_cost(
    total: Option<Decimal>,
    pieces: u64,
) -> Result<Option<Decimal>, CostingError> {
    match total {
        Some(total) if pieces > 0 => Ok(Some(round_to(
            divide(total, Decimal::from(pieces))?,
            COST_SCALE,
        ))),
        _ => Ok(None),
    }
}

impl ActualCostResult {
    /// Calcula o custo real (research R4). `movement_values` traz `|value_delta|` de cada
    /// movimento de material (`None` ou ausente = sem custo); `overhead_by_date` traz a taxa de
    /// overhead vigente em cada data de trabalho (ausente = sem taxa).
    pub fn compute(
        facts: &OrderCostFacts,
        movement_values: &HashMap<Uuid, Option<Decimal>>,
        overhead_by_date: &HashMap<CivilDate, OverheadRateOnDate>,
    ) -> Result<Self, CostingError> {
        let mut lines = Vec::new();
        let mut issues = Vec::new();
        let value_of = |movement: Uuid| movement_values.get(&movement).copied().flatten();
        for fact in &facts.consumptions {
            let kind = facts
                .material_kinds
                .iter()
                .find(|(material, _)| *material == fact.material_id)
                .map_or(ItemKind::DirectMaterial, |(_, kind)| *kind);
            let component = match kind {
                ItemKind::DirectMaterial => ActualCostComponent::DirectMaterial,
                ItemKind::Packaging => ActualCostComponent::Packaging,
            };
            let value = value_of(fact.movement_id);
            if value.is_none() {
                issues.push(ActualCostIssue {
                    code: ActualCostIssueCode::MaterialWithoutCost,
                    source_id: fact.id,
                    reference_id: Some(fact.material_id.0),
                    work_date: None,
                });
            }
            let mut line =
                ActualCostLine::new(component, ActualCostSource::MaterialConsumption, fact.id);
            line.material_id = Some(fact.material_id);
            line.movement_id = Some(fact.movement_id);
            line.base_quantity = Some(fact.base_quantity);
            line.over_planned_quantity = Some(fact.over_planned_quantity);
            line.is_rework = fact.is_rework;
            line.value = value.map(|value| round_to(value, COST_SCALE));
            lines.push(line);
        }
        for fact in &facts.losses {
            let value = value_of(fact.movement_id);
            if value.is_none() {
                issues.push(ActualCostIssue {
                    code: ActualCostIssueCode::MaterialWithoutCost,
                    source_id: fact.id,
                    reference_id: Some(fact.material_id.0),
                    work_date: None,
                });
            }
            let mut line = ActualCostLine::new(
                ActualCostComponent::MaterialLoss,
                ActualCostSource::MaterialLoss,
                fact.id,
            );
            line.material_id = Some(fact.material_id);
            line.movement_id = Some(fact.movement_id);
            line.base_quantity = Some(fact.base_quantity);
            line.value = value.map(|value| round_to(value, COST_SCALE));
            lines.push(line);
        }
        for fact in &facts.labor {
            if fact.rate.is_none() {
                issues.push(ActualCostIssue {
                    code: ActualCostIssueCode::LaborRateMissing,
                    source_id: fact.id,
                    reference_id: Some(fact.work_center_id.0),
                    work_date: Some(fact.work_date),
                });
            }
            let mut line = ActualCostLine::new(
                ActualCostComponent::Labor,
                ActualCostSource::LaborEntry,
                fact.id,
            );
            line.employee_id = Some(fact.employee_id);
            line.hours = Some(fact.hours);
            line.work_date = Some(fact.work_date);
            line.rate_id = fact.rate.map(|rate| rate.id);
            line.rate = fact.rate.map(|rate| rate.hourly_rate);
            line.is_rework = fact.is_rework;
            line.value = fact
                .rate
                .map(|rate| hours_cost(fact.hours, rate.hourly_rate))
                .transpose()?;
            lines.push(line);
        }
        for fact in &facts.machine {
            if fact.rate.is_none() {
                issues.push(ActualCostIssue {
                    code: ActualCostIssueCode::MachineRateMissing,
                    source_id: fact.id,
                    reference_id: Some(fact.machine_id.0),
                    work_date: Some(fact.work_date),
                });
            }
            let mut line = ActualCostLine::new(
                ActualCostComponent::Machine,
                ActualCostSource::MachineEntry,
                fact.id,
            );
            line.machine_id = Some(fact.machine_id);
            line.hours = Some(fact.hours);
            line.work_date = Some(fact.work_date);
            line.rate_id = fact.rate.map(|rate| rate.id);
            line.rate = fact.rate.map(|rate| rate.hourly_rate);
            line.is_rework = fact.is_rework;
            line.value = fact
                .rate
                .map(|rate| hours_cost(fact.hours, rate.hourly_rate))
                .transpose()?;
            lines.push(line);
        }
        for fact in &facts.labor {
            let rate = overhead_by_date.get(&fact.work_date).copied();
            if rate.is_none() {
                issues.push(ActualCostIssue {
                    code: ActualCostIssueCode::OverheadRateMissing,
                    source_id: fact.id,
                    reference_id: None,
                    work_date: Some(fact.work_date),
                });
            }
            let mut line = ActualCostLine::new(
                ActualCostComponent::Overhead,
                ActualCostSource::LaborEntry,
                fact.id,
            );
            line.employee_id = Some(fact.employee_id);
            line.hours = Some(fact.hours);
            line.work_date = Some(fact.work_date);
            line.rate_id = rate.map(|rate| rate.id.0);
            line.rate = rate.map(|rate| rate.hourly_rate);
            line.is_rework = fact.is_rework;
            line.value = rate
                .map(|rate| hours_cost(fact.hours, rate.hourly_rate))
                .transpose()?;
            lines.push(line);
        }

        let component = |component: ActualCostComponent| -> Result<Option<Decimal>, CostingError> {
            let mut sum = Sum::new();
            for line in lines.iter().filter(|line| line.component == component) {
                sum.push(line.value)?;
            }
            Ok(sum.value())
        };
        let components = ActualComponents::with_total(
            component(ActualCostComponent::DirectMaterial)?,
            component(ActualCostComponent::Packaging)?,
            component(ActualCostComponent::MaterialLoss)?,
            component(ActualCostComponent::Labor)?,
            component(ActualCostComponent::Machine)?,
            component(ActualCostComponent::Overhead)?,
        )?;
        let mut rework = Sum::new();
        for line in lines.iter().filter(|line| line.is_rework) {
            rework.push(line.value)?;
        }
        Ok(Self {
            unit_cost: unit_cost(components.total, facts.good_quantity)?,
            components,
            rework_cost: rework.value(),
            lines,
            issues,
        })
    }
}

/// Componentes unitários do custo padrão congelado na liberação da ordem (sem perdas).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StandardUnitCost {
    pub direct_material: Decimal,
    pub packaging: Decimal,
    pub labor: Decimal,
    pub machine: Decimal,
    pub overhead: Decimal,
}

impl StandardUnitCost {
    /// Componentes por unidade; perdas de material têm padrão 0.
    pub fn components(&self) -> Result<ActualComponents, CostingError> {
        ActualComponents::with_total(
            Some(self.direct_material),
            Some(self.packaging),
            Some(Decimal::ZERO),
            Some(self.labor),
            Some(self.machine),
            Some(self.overhead),
        )
    }
}

const COMPONENTS: [ActualCostComponent; 6] = [
    ActualCostComponent::DirectMaterial,
    ActualCostComponent::Packaging,
    ActualCostComponent::MaterialLoss,
    ActualCostComponent::Labor,
    ActualCostComponent::Machine,
    ActualCostComponent::Overhead,
];

/// Variação padrão × real por componente e total (research R5). Não é gravada: é derivada
/// do snapshot (ou do cálculo provisório) pela mesma função (D9).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Variance {
    pub standard_unit: ActualComponents,
    pub standard: ActualComponents,
    pub actual: ActualComponents,
    pub variance: ActualComponents,
    pub variance_percent: ActualComponents,
}

impl Variance {
    /// Padrão = unitário × peças boas (exato); variação = real − padrão; percentual =
    /// `round2(variação / padrão × 100)` metade-para-o-par. `None` quando o real está
    /// indisponível, com zero peças boas ou (só o percentual) com padrão 0.
    pub fn compute(
        standard_unit: &StandardUnitCost,
        actual: &ActualComponents,
        good_quantity: u32,
    ) -> Result<Self, CostingError> {
        let unit = standard_unit.components()?;
        let pieces = Decimal::from(good_quantity);
        let mut standard_values = [Decimal::ZERO; 6];
        for (slot, component) in standard_values.iter_mut().zip(COMPONENTS) {
            *slot = round_to(
                multiply(unit.get(component).unwrap_or(Decimal::ZERO), pieces)?,
                COST_SCALE,
            );
        }
        let [direct, packaging, loss, labor, machine, overhead] = standard_values.map(Some);
        let standard =
            ActualComponents::with_total(direct, packaging, loss, labor, machine, overhead)?;
        let difference =
            |actual: Option<Decimal>, standard: Option<Decimal>| match (actual, standard) {
                (Some(actual), Some(standard)) if good_quantity > 0 => Ok(Some(round_to(
                    actual.checked_sub(standard).ok_or(CostingError::Overflow)?,
                    COST_SCALE,
                ))),
                _ => Ok::<_, CostingError>(None),
            };
        let percent =
            |variance: Option<Decimal>, standard: Option<Decimal>| match (variance, standard) {
                (Some(variance), Some(standard)) if !standard.is_zero() => Ok(Some(round_to(
                    multiply(divide(variance, standard)?, Decimal::ONE_HUNDRED)?,
                    MARGIN_SCALE,
                ))),
                _ => Ok::<_, CostingError>(None),
            };
        let variance = ActualComponents {
            direct_material: difference(actual.direct_material, standard.direct_material)?,
            packaging: difference(actual.packaging, standard.packaging)?,
            material_loss: difference(actual.material_loss, standard.material_loss)?,
            labor: difference(actual.labor, standard.labor)?,
            machine: difference(actual.machine, standard.machine)?,
            overhead: difference(actual.overhead, standard.overhead)?,
            total: difference(actual.total, standard.total)?,
        };
        let variance_percent = ActualComponents {
            direct_material: percent(variance.direct_material, standard.direct_material)?,
            packaging: percent(variance.packaging, standard.packaging)?,
            material_loss: percent(variance.material_loss, standard.material_loss)?,
            labor: percent(variance.labor, standard.labor)?,
            machine: percent(variance.machine, standard.machine)?,
            overhead: percent(variance.overhead, standard.overhead)?,
            total: percent(variance.total, standard.total)?,
        };
        Ok(Self {
            standard_unit: unit,
            standard,
            actual: *actual,
            variance,
            variance_percent,
        })
    }
}

#[cfg(test)]
#[path = "../../tests/unit/costing/actual.rs"]
mod tests;
