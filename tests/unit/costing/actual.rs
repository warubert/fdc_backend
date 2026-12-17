//! Custo real e variação (Ciclo 22, research R4/R5): fórmulas, arredondamento metade-para-o-par
//! a 6 casas por linha, pendências e zero peças.

use super::{
    ActualComponents, ActualCostComponent, ActualCostIssueCode, ActualCostResult, ActualCostSource,
    ConsumptionFact, LaborFact, LossFact, MachineFact, OrderCostFacts, OrderStage,
    OverheadRateOnDate, RateSnapshot, StandardUnitCost, Variance,
};
use crate::{
    catalog::VariantId,
    costing::{CivilDate, ItemKind, OverheadRateId, StandardCostId},
    materials::MaterialId,
    resources::{EmployeeId, MachineId, WorkCenterId},
};
use rust_decimal::Decimal;
use std::{collections::HashMap, str::FromStr};
use uuid::Uuid;

fn dec(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap_or_else(|error| panic!("valid decimal {text}: {error}"))
}

fn date(text: &str) -> CivilDate {
    CivilDate::parse(text).unwrap_or_else(|error| panic!("valid date {text}: {error:?}"))
}

fn facts() -> OrderCostFacts {
    OrderCostFacts {
        order_id: Uuid::new_v4(),
        order_number: 7,
        variant_id: VariantId(Uuid::new_v4()),
        status: OrderStage::Completed,
        planned_quantity: 100,
        standard_cost_id: Some(StandardCostId(Uuid::new_v4())),
        completed_at: Some("2026-12-17T10:00:00.000000Z".to_owned()),
        closed_at: None,
        good_quantity: 95,
        scrap_quantity: 3,
        planned_setup_minutes: dec("45"),
        material_kinds: Vec::new(),
        consumptions: Vec::new(),
        losses: Vec::new(),
        labor: Vec::new(),
        machine: Vec::new(),
    }
}

struct World {
    facts: OrderCostFacts,
    values: HashMap<Uuid, Option<Decimal>>,
    overhead: HashMap<CivilDate, OverheadRateOnDate>,
    malha: MaterialId,
    saco: MaterialId,
    avulso: MaterialId,
}

/// Malha (material direto) 2 consumos, saco (embalagem) 1 consumo, material fora da ficha,
/// uma perda, dois apontamentos de mão de obra em datas com taxas de overhead diferentes e um
/// de máquina.
fn world() -> World {
    let malha = MaterialId(Uuid::new_v4());
    let saco = MaterialId(Uuid::new_v4());
    let avulso = MaterialId(Uuid::new_v4());
    let mut facts = facts();
    facts.material_kinds = vec![
        (malha, ItemKind::DirectMaterial),
        (saco, ItemKind::Packaging),
    ];
    let mut values = HashMap::new();
    let mut consumption = |material: MaterialId, value: &str, rework: bool| {
        let movement = Uuid::new_v4();
        values.insert(movement, Some(dec(value)));
        ConsumptionFact {
            id: Uuid::new_v4(),
            material_id: material,
            base_quantity: dec("10"),
            over_planned_quantity: Decimal::ZERO,
            is_rework: rework,
            movement_id: movement,
        }
    };
    facts.consumptions = vec![
        consumption(malha, "200.00", false),
        consumption(malha, "25.50", true),
        consumption(saco, "9.18", false),
        consumption(avulso, "12.00", false),
    ];
    let loss_movement = Uuid::new_v4();
    values.insert(loss_movement, Some(dec("40.00")));
    facts.losses = vec![LossFact {
        id: Uuid::new_v4(),
        material_id: malha,
        base_quantity: dec("2"),
        movement_id: loss_movement,
    }];
    let center = WorkCenterId(Uuid::new_v4());
    facts.labor = vec![
        LaborFact {
            id: Uuid::new_v4(),
            employee_id: EmployeeId(Uuid::new_v4()),
            work_center_id: center,
            hours: dec("2.5"),
            work_date: date("2026-12-15"),
            is_rework: false,
            rate: Some(RateSnapshot {
                id: Uuid::new_v4(),
                hourly_rate: dec("30"),
            }),
        },
        LaborFact {
            id: Uuid::new_v4(),
            employee_id: EmployeeId(Uuid::new_v4()),
            work_center_id: center,
            hours: dec("1.3333"),
            work_date: date("2026-12-16"),
            is_rework: true,
            rate: Some(RateSnapshot {
                id: Uuid::new_v4(),
                hourly_rate: dec("25.123457"),
            }),
        },
    ];
    facts.machine = vec![MachineFact {
        id: Uuid::new_v4(),
        machine_id: MachineId(Uuid::new_v4()),
        hours: dec("1.75"),
        work_date: date("2026-12-15"),
        is_rework: false,
        rate: Some(RateSnapshot {
            id: Uuid::new_v4(),
            hourly_rate: dec("6"),
        }),
    }];
    let mut overhead = HashMap::new();
    overhead.insert(
        date("2026-12-15"),
        OverheadRateOnDate {
            id: OverheadRateId(Uuid::new_v4()),
            hourly_rate: dec("30"),
        },
    );
    overhead.insert(
        date("2026-12-16"),
        OverheadRateOnDate {
            id: OverheadRateId(Uuid::new_v4()),
            hourly_rate: dec("12.5"),
        },
    );
    World {
        facts,
        values,
        overhead,
        malha,
        saco,
        avulso,
    }
}

fn compute(world: &World) -> ActualCostResult {
    ActualCostResult::compute(&world.facts, &world.values, &world.overhead)
        .unwrap_or_else(|error| panic!("compute must succeed: {error}"))
}

#[test]
fn components_follow_the_snapshot_kind_and_round_each_line_half_to_even() {
    let world = world();
    let result = compute(&world);
    // Material direto: 200 + 25,50 + 12 (fora da ficha) = 237,50; embalagem: 9,18.
    assert_eq!(result.components.direct_material, Some(dec("237.5")));
    assert_eq!(result.components.packaging, Some(dec("9.18")));
    assert_eq!(result.components.material_loss, Some(dec("40")));
    // Mão de obra: 2,5 × 30 = 75; 1,3333 × 25,123457 = 33,497105...: 33,497105.
    let second_labor = dec("1.3333") * dec("25.123457");
    assert_eq!(second_labor, dec("33.4971052181"));
    assert_eq!(result.components.labor, Some(dec("108.497105")));
    // Máquina: 1,75 × 6 = 10,5.
    assert_eq!(result.components.machine, Some(dec("10.5")));
    // Overhead pela taxa da data de cada apontamento: 2,5 × 30 + 1,3333 × 12,5 = 75 + 16,66625.
    assert_eq!(result.components.overhead, Some(dec("91.66625")));
    let total =
        dec("237.5") + dec("9.18") + dec("40") + dec("108.497105") + dec("10.5") + dec("91.66625");
    assert_eq!(result.components.total, Some(total));
    // Custo por peça: total / 95 peças boas, 6 casas metade-para-o-par.
    assert_eq!(
        result.unit_cost,
        Some(
            (total / Decimal::from(95))
                .round_dp_with_strategy(6, rust_decimal::RoundingStrategy::MidpointNearestEven)
        )
    );
    // Retrabalho: consumo de 25,50 + mão de obra 33,497105 + overhead 16,66625.
    assert_eq!(result.rework_cost, Some(dec("75.663355")));
    assert!(result.issues.is_empty());
    // Uma linha por apontamento e uma de overhead por apontamento de mão de obra.
    assert_eq!(result.lines.len(), 4 + 1 + 2 + 1 + 2);
    let avulso = result
        .lines
        .iter()
        .find(|line| line.material_id == Some(world.avulso))
        .unwrap_or_else(|| panic!("outside material line"));
    assert_eq!(avulso.component, ActualCostComponent::DirectMaterial);
    assert_eq!(avulso.source_kind, ActualCostSource::MaterialConsumption);
    let saco = result
        .lines
        .iter()
        .find(|line| line.material_id == Some(world.saco))
        .unwrap_or_else(|| panic!("packaging line"));
    assert_eq!(saco.component, ActualCostComponent::Packaging);
    let loss = result
        .lines
        .iter()
        .find(|line| line.source_kind == ActualCostSource::MaterialLoss)
        .unwrap_or_else(|| panic!("loss line"));
    assert_eq!(
        (loss.component, loss.material_id, loss.value),
        (
            ActualCostComponent::MaterialLoss,
            Some(world.malha),
            Some(dec("40"))
        )
    );
    let overhead: Vec<_> = result
        .lines
        .iter()
        .filter(|line| line.component == ActualCostComponent::Overhead)
        .map(|line| (line.source_kind, line.rate, line.value))
        .collect();
    assert_eq!(
        overhead,
        vec![
            (
                ActualCostSource::LaborEntry,
                Some(dec("30")),
                Some(dec("75"))
            ),
            (
                ActualCostSource::LaborEntry,
                Some(dec("12.5")),
                Some(dec("16.66625"))
            ),
        ]
    );
}

#[test]
fn a_half_cent_of_the_sixth_place_rounds_to_even() {
    let mut world = world();
    world.facts.labor.truncate(1);
    world.facts.labor[0].hours = dec("0.5");
    world.facts.labor[0].rate = Some(RateSnapshot {
        id: Uuid::new_v4(),
        hourly_rate: dec("0.000005"),
    });
    world.facts.machine[0].hours = dec("0.5");
    world.facts.machine[0].rate = Some(RateSnapshot {
        id: Uuid::new_v4(),
        hourly_rate: dec("0.000015"),
    });
    let result = compute(&world);
    // 0,5 × 0,000005 = 0,0000025 → 0,000002; 0,5 × 0,000015 = 0,0000075 → 0,000008.
    assert_eq!(result.components.labor, Some(dec("0.000002")));
    assert_eq!(result.components.machine, Some(dec("0.000008")));
}

#[test]
fn missing_costs_and_rates_are_issues_and_null_only_their_component_and_the_total() {
    let mut world = world();
    let movement = world.facts.consumptions[2].movement_id;
    world.values.insert(movement, None);
    world.facts.machine[0].rate = None;
    world.facts.labor[1].rate = None;
    world.overhead.remove(&date("2026-12-16"));
    let result = compute(&world);
    assert_eq!(result.components.packaging, None);
    assert_eq!(result.components.machine, None);
    assert_eq!(result.components.labor, None);
    assert_eq!(result.components.overhead, None);
    assert_eq!(result.components.direct_material, Some(dec("237.5")));
    assert_eq!(result.components.material_loss, Some(dec("40")));
    assert_eq!(result.components.total, None);
    assert_eq!(result.unit_cost, None);
    assert_eq!(result.rework_cost, None);
    let codes: Vec<_> = result.issues.iter().map(|issue| issue.code).collect();
    assert_eq!(
        codes,
        vec![
            ActualCostIssueCode::MaterialWithoutCost,
            ActualCostIssueCode::LaborRateMissing,
            ActualCostIssueCode::MachineRateMissing,
            ActualCostIssueCode::OverheadRateMissing,
        ]
    );
    assert_eq!(result.issues[0].reference_id, Some(world.saco.0));
    assert_eq!(result.issues[0].source_id, world.facts.consumptions[2].id);
    assert_eq!(result.issues[3].work_date, Some(date("2026-12-16")));
    assert_eq!(result.issues[3].source_id, world.facts.labor[1].id);
    assert_eq!(
        result.issues[2].reference_id,
        Some(world.facts.machine[0].machine_id.0)
    );
    // Movimento sem valor conhecido conta como sem custo.
    let mut unknown = self::world();
    unknown.values.clear();
    let result = compute(&unknown);
    assert_eq!(result.components.direct_material, None);
    assert_eq!(result.components.material_loss, None);
}

#[test]
fn zero_good_pieces_have_no_unit_cost_and_an_empty_order_costs_zero() {
    let mut world = world();
    world.facts.good_quantity = 0;
    let result = compute(&world);
    assert!(result.components.total.is_some());
    assert_eq!(result.unit_cost, None);

    let empty = facts();
    let result = ActualCostResult::compute(&empty, &HashMap::new(), &HashMap::new())
        .unwrap_or_else(|error| panic!("empty order: {error}"));
    let zero = Some(Decimal::ZERO);
    assert_eq!(
        result.components,
        ActualComponents {
            direct_material: zero,
            packaging: zero,
            material_loss: zero,
            labor: zero,
            machine: zero,
            overhead: zero,
            total: zero,
        }
    );
    assert_eq!(result.unit_cost, zero);
    assert_eq!(result.rework_cost, zero);
    assert!(result.lines.is_empty() && result.issues.is_empty());
}

// --- Variação (US4, T029) ---

fn standard_unit() -> StandardUnitCost {
    StandardUnitCost {
        direct_material: dec("12.500000"),
        packaging: dec("0.183600"),
        labor: dec("6.250000"),
        machine: dec("1.200000"),
        overhead: dec("4.875000"),
    }
}

fn actual(values: [Option<&str>; 6]) -> ActualComponents {
    let [direct, packaging, loss, labor, machine, overhead] = values.map(|value| value.map(dec));
    ActualComponents::with_total(direct, packaging, loss, labor, machine, overhead)
        .unwrap_or_else(|error| panic!("components: {error:?}"))
}

#[test]
fn standard_is_the_frozen_unit_cost_times_good_pieces() {
    let actual = actual([
        Some("1200"),
        Some("18"),
        Some("20"),
        Some("600"),
        Some("110"),
        Some("470"),
    ]);
    let variance = Variance::compute(&standard_unit(), &actual, 95)
        .unwrap_or_else(|error| panic!("variance: {error:?}"));
    assert_eq!(variance.standard_unit.total, Some(dec("25.0086")));
    assert_eq!(variance.standard_unit.material_loss, Some(Decimal::ZERO));
    assert_eq!(variance.standard.direct_material, Some(dec("1187.5")));
    assert_eq!(variance.standard.packaging, Some(dec("17.442")));
    assert_eq!(variance.standard.material_loss, Some(Decimal::ZERO));
    assert_eq!(variance.standard.total, Some(dec("2375.817")));
    assert_eq!(variance.actual, actual);
    assert_eq!(variance.variance.direct_material, Some(dec("12.5")));
    assert_eq!(variance.variance.packaging, Some(dec("0.558")));
    assert_eq!(variance.variance.material_loss, Some(dec("20")));
    assert_eq!(variance.variance.labor, Some(dec("6.25")));
    assert_eq!(variance.variance.machine, Some(dec("-4")));
    assert_eq!(variance.variance.total, Some(dec("42.183")));
    // 12,5 / 1187,5 × 100 = 1,0526… → 1,05; 0,558 / 17,442 × 100 = 3,1991… → 3,20.
    assert_eq!(variance.variance_percent.direct_material, Some(dec("1.05")));
    assert_eq!(variance.variance_percent.packaging, Some(dec("3.20")));
    // Perdas têm padrão 0: percentual indisponível.
    assert_eq!(variance.variance_percent.material_loss, None);
    assert_eq!(variance.variance_percent.machine, Some(dec("-3.51")));
}

#[test]
fn percent_rounds_half_to_even_at_two_places() {
    // Padrão 8 × 1 = 8; real 8,0004 → variação 0,0004 → 0,005 % → 0,00 (metade para o par);
    // real 8,0012 → 0,015 % → 0,02 (par).
    let unit = StandardUnitCost {
        direct_material: dec("8"),
        packaging: Decimal::ZERO,
        labor: Decimal::ZERO,
        machine: Decimal::ZERO,
        overhead: Decimal::ZERO,
    };
    let compute = |direct: &str| {
        Variance::compute(
            &unit,
            &actual([
                Some(direct),
                Some("0"),
                Some("0"),
                Some("0"),
                Some("0"),
                Some("0"),
            ]),
            1,
        )
        .unwrap_or_else(|error| panic!("variance: {error:?}"))
    };
    assert_eq!(
        compute("8.0004").variance_percent.direct_material,
        Some(dec("0.00"))
    );
    assert_eq!(
        compute("8.0012").variance_percent.direct_material,
        Some(dec("0.02"))
    );
    assert_eq!(
        compute("8.0012").variance_percent.packaging,
        None,
        "standard 0 has no percent"
    );
}

#[test]
fn unavailable_actual_components_and_zero_pieces_have_no_variance() {
    let incomplete = actual([
        Some("1200"),
        Some("18"),
        Some("20"),
        None,
        Some("110"),
        Some("470"),
    ]);
    let variance = Variance::compute(&standard_unit(), &incomplete, 95)
        .unwrap_or_else(|error| panic!("variance: {error:?}"));
    assert_eq!(variance.variance.labor, None);
    assert_eq!(variance.variance_percent.labor, None);
    assert_eq!(variance.variance.total, None);
    assert_eq!(variance.variance.direct_material, Some(dec("12.5")));

    let complete = actual([
        Some("10"),
        Some("1"),
        Some("0"),
        Some("5"),
        Some("1"),
        Some("2"),
    ]);
    let zero = Variance::compute(&standard_unit(), &complete, 0)
        .unwrap_or_else(|error| panic!("variance: {error:?}"));
    assert_eq!(zero.standard.total, Some(Decimal::ZERO));
    for component in [
        ActualCostComponent::DirectMaterial,
        ActualCostComponent::Packaging,
        ActualCostComponent::MaterialLoss,
        ActualCostComponent::Labor,
        ActualCostComponent::Machine,
        ActualCostComponent::Overhead,
    ] {
        assert_eq!(zero.variance.get(component), None, "{component:?}");
        assert_eq!(zero.variance_percent.get(component), None, "{component:?}");
    }
    assert_eq!(zero.variance.total, None);
    assert_eq!(zero.variance_percent.total, None);
}
