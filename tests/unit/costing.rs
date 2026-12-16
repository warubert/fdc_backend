use super::*;
use std::str::FromStr;

fn dec(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap_or_else(|error| panic!("{text} must be a decimal: {error}"))
}

fn date(text: &str) -> CivilDate {
    CivilDate::parse(text).unwrap_or_else(|error| panic!("{text} must be a date: {error}"))
}

// --- Value objects (T008) ---

#[test]
fn overhead_rate_accepts_zero_and_six_decimal_places() {
    assert_eq!(
        OverheadHourlyRate::parse("0").map(OverheadHourlyRate::value),
        Ok(Decimal::ZERO)
    );
    assert_eq!(
        OverheadHourlyRate::parse("12.000001").map(OverheadHourlyRate::value),
        Ok(dec("12.000001"))
    );
    assert_eq!(
        OverheadHourlyRate::parse("999999999.999999").map(OverheadHourlyRate::value),
        Ok(dec("999999999.999999"))
    );
    assert_eq!(
        OverheadHourlyRate::new(dec("12.5")).map(OverheadHourlyRate::value),
        Ok(dec("12.5"))
    );
}

#[test]
fn overhead_rate_rejects_extra_places_negative_and_out_of_range_values() {
    for text in [
        "12.0000001",
        "-1",
        "1000000000",
        "1000000000.000000",
        "",
        "abc",
        "1.",
        ".5",
        "1e3",
        " 12",
        "+12",
    ] {
        assert_eq!(
            OverheadHourlyRate::parse(text),
            Err(CostingError::Validation),
            "{text:?}"
        );
    }
    assert_eq!(
        OverheadHourlyRate::new(dec("12.0000001")),
        Err(CostingError::Validation)
    );
    assert_eq!(
        OverheadHourlyRate::new(dec("-0.000001")),
        Err(CostingError::Validation)
    );
    assert_eq!(
        OverheadHourlyRate::new(dec("1000000000")),
        Err(CostingError::Validation)
    );
}

#[test]
fn overhead_rate_parse_keeps_the_exact_text_value() {
    let rate = OverheadHourlyRate::parse("12.50").map(OverheadHourlyRate::value);
    assert_eq!(rate.map(|value| value.to_string()), Ok("12.50".to_owned()));
}

#[test]
fn cost_component_keys_follow_the_contract() {
    let keys: Vec<&str> = CostComponent::ALL.iter().map(|c| c.key()).collect();
    assert_eq!(
        keys,
        [
            "direct_material",
            "packaging",
            "labor",
            "machine",
            "overhead"
        ]
    );
}

#[test]
fn item_kind_keys_follow_the_contract() {
    assert_eq!(ItemKind::DirectMaterial.key(), "direct_material");
    assert_eq!(ItemKind::Packaging.key(), "packaging");
    assert_eq!(
        ItemKind::from_key("direct_material"),
        Some(ItemKind::DirectMaterial)
    );
    assert_eq!(ItemKind::from_key("packaging"), Some(ItemKind::Packaging));
    assert_eq!(ItemKind::from_key("shipping"), None);
    assert_eq!(
        ItemKind::DirectMaterial.component(),
        CostComponent::DirectMaterial
    );
    assert_eq!(ItemKind::Packaging.component(), CostComponent::Packaging);
}

#[test]
fn pendency_kinds_follow_the_contract() {
    let material = MaterialId(Uuid::new_v4());
    let center = WorkCenterId(Uuid::new_v4());
    let machine = MachineId(Uuid::new_v4());
    assert_eq!(
        Pendency::MaterialWithoutCost(material).kind(),
        "material_without_cost"
    );
    assert_eq!(
        Pendency::LaborRateMissing(center).kind(),
        "labor_rate_missing"
    );
    assert_eq!(
        Pendency::MachineRateMissing(machine).kind(),
        "machine_rate_missing"
    );
    assert_eq!(
        Pendency::OverheadRateMissing.kind(),
        "overhead_rate_missing"
    );
}

#[test]
fn estimate_status_keys_follow_the_contract() {
    assert_eq!(EstimateStatus::Complete.key(), "complete");
    assert_eq!(EstimateStatus::Incomplete.key(), "incomplete");
    assert_eq!(
        EstimateStatus::NoCurrentSpecification.key(),
        "no_current_specification"
    );
}

#[test]
fn identifiers_wrap_uuids() {
    let id = Uuid::new_v4();
    assert_eq!(OverheadRateId(id).0, id);
    assert_eq!(StandardCostId(id).0, id);
    assert_eq!(date("2026-12-16").to_string(), "2026-12-16");
}

// --- Taxa de overhead (T013) ---

fn entry(effective_from: &str, cancelled: bool) -> OverheadRateEntry {
    OverheadRateEntry {
        id: OverheadRateId(Uuid::new_v4()),
        effective_from: date(effective_from),
        cancelled,
    }
}

#[test]
fn first_overhead_rate_may_start_on_any_valid_date() {
    let today = date("2026-12-16");
    for start in ["2000-01-01", "2026-12-15", "2026-12-16", "2030-01-01"] {
        assert_eq!(
            OverheadSchedule::validate_new_rate(&[], date(start), today),
            Ok(()),
            "{start}"
        );
    }
}

#[test]
fn new_overhead_rate_must_start_after_the_latest_active_rate() {
    let today = date("2026-12-16");
    let starts = [date("2026-01-01"), date("2027-01-01")];
    assert_eq!(
        OverheadSchedule::validate_new_rate(&starts, date("2027-01-01"), today),
        Err(CostingError::RateNotAfterLatest)
    );
    assert_eq!(
        OverheadSchedule::validate_new_rate(&starts, date("2026-12-20"), today),
        Err(CostingError::RateNotAfterLatest)
    );
    assert_eq!(
        OverheadSchedule::validate_new_rate(&starts, date("2027-01-02"), today),
        Ok(())
    );
}

#[test]
fn overhead_adjustment_cannot_start_before_today_when_a_rate_exists() {
    let today = date("2026-12-16");
    let starts = [date("2026-01-01")];
    assert_eq!(
        OverheadSchedule::validate_new_rate(&starts, date("2026-12-15"), today),
        Err(CostingError::RateBeforeToday)
    );
    assert_eq!(
        OverheadSchedule::validate_new_rate(&starts, today, today),
        Ok(())
    );
}

#[test]
fn effective_overhead_rate_is_the_latest_active_start_up_to_the_date() {
    let old = entry("2026-01-01", false);
    let current = entry("2026-12-01", false);
    let cancelled = entry("2026-12-10", true);
    let future = entry("2027-01-01", false);
    let entries = [future, old, cancelled, current];
    assert_eq!(
        OverheadSchedule::effective_on(&entries, date("2026-12-16")),
        Some(current.id)
    );
    assert_eq!(
        OverheadSchedule::effective_on(&entries, date("2026-12-01")),
        Some(current.id)
    );
    assert_eq!(
        OverheadSchedule::effective_on(&entries, date("2026-11-30")),
        Some(old.id)
    );
    assert_eq!(
        OverheadSchedule::effective_on(&entries, date("2027-01-01")),
        Some(future.id)
    );
    assert_eq!(
        OverheadSchedule::effective_on(&entries, date("2025-12-31")),
        None
    );
    assert_eq!(
        OverheadSchedule::effective_on(&[], date("2026-12-16")),
        None
    );
    assert_eq!(
        OverheadSchedule::effective_on(&[entry("2026-01-01", true)], date("2026-12-16")),
        None
    );
}

#[test]
fn only_a_rate_that_has_not_started_can_be_cancelled() {
    let today = date("2026-12-16");
    assert_eq!(
        OverheadSchedule::ensure_cancellable(date("2026-12-17"), today),
        Ok(())
    );
    for start in ["2026-12-16", "2026-01-01"] {
        assert_eq!(
            OverheadSchedule::ensure_cancellable(date(start), today),
            Err(CostingError::RateAlreadyEffective),
            "{start}"
        );
    }
}

// --- Estimativa (T020) ---

use crate::{
    engineering::SpecificationVersionId,
    materials::UnitOfMeasure,
    resources::{LaborRateId, MachineRateId},
};

fn labor(rate: &str) -> Option<RateInput<LaborRateId>> {
    Some(RateInput {
        rate_id: LaborRateId(Uuid::from_u128(7)),
        hourly_rate: dec(rate),
        effective_from: date("2020-01-01"),
    })
}

fn machine(parts: [&str; 3]) -> Option<MachineRateInput> {
    let [depreciation, energy, maintenance] = parts.map(dec);
    Some(MachineRateInput {
        rate: RateInput {
            rate_id: MachineRateId(Uuid::from_u128(8)),
            hourly_rate: depreciation + energy + maintenance,
            effective_from: date("2020-01-01"),
        },
        depreciation_per_hour: depreciation,
        energy_per_hour: energy,
        maintenance_per_hour: maintenance,
    })
}

fn overhead(rate: &str) -> Option<RateInput<OverheadRateId>> {
    Some(RateInput {
        rate_id: OverheadRateId(Uuid::from_u128(9)),
        hourly_rate: dec(rate),
        effective_from: date("2020-01-01"),
    })
}

fn material(index: u128) -> MaterialId {
    MaterialId(Uuid::from_u128(1000 + index))
}

fn center(index: u128) -> WorkCenterId {
    WorkCenterId(Uuid::from_u128(2000 + index))
}

fn machine_id(index: u128) -> MachineId {
    MachineId(Uuid::from_u128(3000 + index))
}

fn item_input(
    position: u16,
    kind: ItemKind,
    quantity: &str,
    loss: &str,
    average: Option<&str>,
) -> ItemInput {
    ItemInput {
        position,
        material_id: material(u128::from(position)),
        kind,
        base_quantity: dec(quantity),
        base_unit: UnitOfMeasure::Meter,
        planned_loss_percent: dec(loss),
        average_unit_cost: average.map(dec),
    }
}

fn operation_input(
    sequence: u16,
    machine: Option<MachineId>,
    setup: &str,
    per_unit: &str,
    labor_rate: Option<RateInput<LaborRateId>>,
    machine_rate: Option<MachineRateInput>,
) -> OperationInput {
    OperationInput {
        sequence,
        name: format!("Operação {sequence}"),
        work_center_id: center(u128::from(sequence)),
        machine_id: machine,
        setup_minutes: dec(setup),
        per_unit_minutes: dec(per_unit),
        labor_rate,
        machine_rate,
    }
}

fn inputs(
    items: Vec<ItemInput>,
    operations: Vec<OperationInput>,
    overhead_rate: Option<RateInput<OverheadRateId>>,
) -> EstimateInputs {
    EstimateInputs {
        reference_date: date("2026-12-16"),
        specification: Some(SpecificationInput {
            version_id: SpecificationVersionId(Uuid::from_u128(5)),
            version_number: 3,
            items,
            operations,
        }),
        overhead_rate,
    }
}

fn estimate(inputs: EstimateInputs) -> CostEstimate {
    CostEstimate::calculate(inputs).unwrap_or_else(|error| panic!("estimate must compute: {error}"))
}

fn composition(estimate: &CostEstimate) -> &EstimateComposition {
    estimate
        .composition
        .as_ref()
        .unwrap_or_else(|| panic!("estimate must have a composition"))
}

/// Quickstart §1: malha 1,25 m com 5% de perda a 20/m; costura 12 min a 30/h com máquina a
/// 6/h; acabamento 7 min a 10/h; preparação de 20 min fora; overhead 12/h.
fn quickstart_inputs() -> EstimateInputs {
    inputs(
        vec![item_input(
            1,
            ItemKind::DirectMaterial,
            "1.25",
            "5",
            Some("20"),
        )],
        vec![
            operation_input(
                10,
                Some(machine_id(1)),
                "20",
                "12",
                labor("30"),
                machine(["4", "1.5", "0.5"]),
            ),
            operation_input(20, None, "0", "7", labor("10"), None),
        ],
        overhead("12"),
    )
}

#[test]
fn item_cost_uses_gross_quantity_with_planned_loss() {
    let estimate = estimate(quickstart_inputs());
    let line = &composition(&estimate).items[0];
    assert_eq!(line.gross_quantity, dec("1.3125"));
    assert_eq!(line.cost, Some(dec("26.250000")));
    assert_eq!(line.cost.map(|cost| cost.scale()), Some(6));
}

#[test]
fn line_costs_round_half_to_even_at_six_places() {
    let estimate = estimate(inputs(
        vec![
            item_input(1, ItemKind::DirectMaterial, "0.000001", "0", Some("0.5")),
            item_input(2, ItemKind::DirectMaterial, "0.000001", "0", Some("1.5")),
            item_input(3, ItemKind::Packaging, "0.05", "7.5", Some("12.99")),
        ],
        Vec::new(),
        overhead("0"),
    ));
    let costs: Vec<Option<Decimal>> = composition(&estimate)
        .items
        .iter()
        .map(|line| line.cost)
        .collect();
    assert_eq!(
        costs,
        [
            Some(dec("0.000000")),
            Some(dec("0.000002")),
            Some(dec("0.698212"))
        ]
    );
}

#[test]
fn labor_and_machine_use_run_minutes_and_never_setup() {
    let estimate = estimate(quickstart_inputs());
    let composition = composition(&estimate);
    let sewing = &composition.operations[0];
    assert_eq!(sewing.labor_cost, Some(dec("6.000000")));
    assert_eq!(sewing.machine_cost, Some(dec("1.200000")));
    assert_eq!(sewing.operation.setup_minutes, dec("20"));
    let finishing = &composition.operations[1];
    assert_eq!(finishing.labor_cost, Some(dec("1.166667")));
    assert_eq!(finishing.machine_cost, None);
    assert_eq!(composition.overhead.direct_labor_minutes, dec("19"));
    assert_eq!(composition.overhead.direct_labor_hours, dec("0.316667"));
    assert_eq!(composition.overhead.cost, Some(dec("3.800000")));
}

#[test]
fn overhead_uses_total_direct_labor_minutes() {
    let estimate = estimate(inputs(
        Vec::new(),
        vec![
            operation_input(10, None, "5", "18", labor("30"), None),
            operation_input(20, None, "40", "12", labor("30"), None),
        ],
        overhead("12"),
    ));
    let overhead = &composition(&estimate).overhead;
    assert_eq!(overhead.direct_labor_minutes, dec("30"));
    assert_eq!(overhead.cost, Some(dec("6.000000")));
    assert_eq!(overhead.rate.map(|rate| rate.hourly_rate), Some(dec("12")));
}

#[test]
fn totals_are_sums_of_rounded_lines_and_components() {
    let estimate = estimate(quickstart_inputs());
    assert_eq!(estimate.status, EstimateStatus::Complete);
    assert!(estimate.pendencies.is_empty());
    let totals = &composition(&estimate).totals;
    assert_eq!(totals.direct_material, Some(dec("26.250000")));
    assert_eq!(totals.packaging, Some(dec("0.000000")));
    assert_eq!(totals.labor, Some(dec("7.166667")));
    assert_eq!(totals.machine, Some(dec("1.200000")));
    assert_eq!(totals.overhead, Some(dec("3.800000")));
    assert_eq!(totals.total, Some(dec("38.416667")));
    assert_eq!(totals.total.map(|total| total.scale()), Some(6));
}

/// SC-001: ficha com 10 itens e 5 operações confere com o cálculo manual linha a linha.
#[test]
fn ten_items_and_five_operations_match_the_manual_calculation() {
    let specs = [
        ("1.25", "5", "20", ItemKind::DirectMaterial, "26.250000"),
        ("0.15", "3", "18.5", ItemKind::DirectMaterial, "2.858250"),
        ("35", "10", "0.0125", ItemKind::DirectMaterial, "0.481250"),
        ("0.8", "2.5", "1.37", ItemKind::DirectMaterial, "1.123400"),
        ("4", "0", "0.25", ItemKind::DirectMaterial, "1.000000"),
        ("1", "1", "0.3333", ItemKind::DirectMaterial, "0.336633"),
        ("0.05", "7.5", "12.99", ItemKind::DirectMaterial, "0.698212"),
        ("1", "0", "0.45", ItemKind::Packaging, "0.450000"),
        ("1", "2", "0.18", ItemKind::Packaging, "0.183600"),
        ("2", "0.5", "0.0275", ItemKind::Packaging, "0.055275"),
    ];
    let items = specs
        .iter()
        .zip(1_u16..)
        .map(|((quantity, loss, average, kind, _), position)| {
            item_input(position, *kind, quantity, loss, Some(average))
        })
        .collect();
    let operations = vec![
        operation_input(10, None, "15", "0.75", labor("25"), None),
        operation_input(
            20,
            Some(machine_id(1)),
            "20",
            "12",
            labor("30"),
            machine(["4", "1.5", "0.5"]),
        ),
        operation_input(30, None, "0", "7", labor("10"), None),
        operation_input(40, None, "0", "2.5", labor("10"), None),
        operation_input(50, None, "5", "0.75", labor("10"), None),
    ];
    let estimate = estimate(inputs(items, operations, overhead("12")));
    let composition = composition(&estimate);
    for (line, (_, _, _, _, expected)) in composition.items.iter().zip(&specs) {
        assert_eq!(
            line.cost,
            Some(dec(expected)),
            "item {}",
            line.item.position
        );
    }
    let labor_costs: Vec<Option<Decimal>> = composition
        .operations
        .iter()
        .map(|line| line.labor_cost)
        .collect();
    assert_eq!(
        labor_costs,
        ["0.312500", "6.000000", "1.166667", "0.416667", "0.125000"].map(|value| Some(dec(value)))
    );
    let totals = &composition.totals;
    assert_eq!(totals.direct_material, Some(dec("32.747745")));
    assert_eq!(totals.packaging, Some(dec("0.688875")));
    assert_eq!(totals.labor, Some(dec("8.020834")));
    assert_eq!(totals.machine, Some(dec("1.200000")));
    assert_eq!(composition.overhead.direct_labor_minutes, dec("23"));
    assert_eq!(composition.overhead.direct_labor_hours, dec("0.383333"));
    assert_eq!(totals.overhead, Some(dec("4.600000")));
    assert_eq!(totals.total, Some(dec("47.257454")));
}

/// SC-002: cada custo ou taxa ausente vira pendência, deixa a linha e os totais afetados sem
/// valor e mantém os demais.
#[test]
fn missing_costs_and_rates_mark_the_estimate_incomplete() {
    let estimate = estimate(inputs(
        vec![
            item_input(1, ItemKind::DirectMaterial, "1", "0", Some("10")),
            item_input(2, ItemKind::DirectMaterial, "1", "0", None),
            item_input(3, ItemKind::Packaging, "1", "0", Some("0.5")),
        ],
        vec![
            operation_input(10, None, "0", "5", None, None),
            operation_input(20, Some(machine_id(2)), "0", "3", labor("25"), None),
        ],
        None,
    ));
    assert_eq!(estimate.status, EstimateStatus::Incomplete);
    assert_eq!(
        estimate.pendencies,
        [
            Pendency::MaterialWithoutCost(material(2)),
            Pendency::LaborRateMissing(center(10)),
            Pendency::MachineRateMissing(machine_id(2)),
            Pendency::OverheadRateMissing,
        ]
    );
    let composition = composition(&estimate);
    assert_eq!(composition.items[0].cost, Some(dec("10.000000")));
    assert_eq!(composition.items[1].cost, None);
    assert_eq!(composition.items[1].gross_quantity, dec("1"));
    assert_eq!(composition.operations[0].labor_cost, None);
    assert_eq!(composition.operations[1].labor_cost, Some(dec("1.250000")));
    assert_eq!(composition.operations[1].machine_cost, None);
    assert_eq!(composition.overhead.direct_labor_minutes, dec("8"));
    assert_eq!(composition.overhead.cost, None);
    let totals = &composition.totals;
    assert_eq!(totals.direct_material, None);
    assert_eq!(totals.packaging, Some(dec("0.500000")));
    assert_eq!(totals.labor, None);
    assert_eq!(totals.machine, None);
    assert_eq!(totals.overhead, None);
    assert_eq!(totals.total, None);
}

#[test]
fn pendencies_follow_item_position_and_operation_sequence_without_repeats() {
    let estimate = estimate(inputs(
        vec![
            item_input(2, ItemKind::DirectMaterial, "1", "0", None),
            item_input(1, ItemKind::DirectMaterial, "1", "0", None),
        ],
        vec![
            operation_input(20, None, "0", "1", None, None),
            OperationInput {
                work_center_id: center(20),
                ..operation_input(10, None, "0", "1", None, None)
            },
        ],
        overhead("1"),
    ));
    assert_eq!(
        estimate.pendencies,
        [
            Pendency::MaterialWithoutCost(material(1)),
            Pendency::MaterialWithoutCost(material(2)),
            Pendency::LaborRateMissing(center(20)),
        ]
    );
    let composition = composition(&estimate);
    assert_eq!(composition.items[0].item.position, 1);
    assert_eq!(composition.operations[0].operation.sequence, 10);
}

#[test]
fn zero_costs_and_rates_are_explicit_values_not_pendencies() {
    let estimate = estimate(inputs(
        vec![item_input(1, ItemKind::DirectMaterial, "2", "0", Some("0"))],
        vec![operation_input(
            10,
            Some(machine_id(1)),
            "0",
            "10",
            labor("0"),
            machine(["0", "0", "0"]),
        )],
        overhead("0"),
    ));
    assert_eq!(estimate.status, EstimateStatus::Complete);
    let totals = &composition(&estimate).totals;
    assert_eq!(totals.total, Some(dec("0.000000")));
}

/// D5: operação só com preparação não exige taxa; custo zero sem pendência.
#[test]
fn operation_without_run_minutes_needs_no_rate() {
    let estimate = estimate(inputs(
        Vec::new(),
        vec![operation_input(
            10,
            Some(machine_id(1)),
            "30",
            "0",
            None,
            None,
        )],
        overhead("12"),
    ));
    assert_eq!(estimate.status, EstimateStatus::Complete);
    let composition = composition(&estimate);
    let line = &composition.operations[0];
    assert_eq!(line.labor_cost, Some(dec("0.000000")));
    assert_eq!(line.machine_cost, Some(dec("0.000000")));
    assert_eq!(composition.overhead.cost, Some(dec("0.000000")));
    assert_eq!(composition.totals.total, Some(dec("0.000000")));
}

/// D16: a taxa de overhead é exigida mesmo sem minutos de mão de obra direta.
#[test]
fn overhead_rate_is_required_even_without_labor_minutes() {
    let estimate = estimate(inputs(
        vec![item_input(1, ItemKind::DirectMaterial, "1", "0", Some("1"))],
        Vec::new(),
        None,
    ));
    assert_eq!(estimate.status, EstimateStatus::Incomplete);
    assert_eq!(estimate.pendencies, [Pendency::OverheadRateMissing]);
}

#[test]
fn variant_without_current_version_has_no_composition() {
    let estimate = estimate(EstimateInputs {
        reference_date: date("2026-12-16"),
        specification: None,
        overhead_rate: overhead("12"),
    });
    assert_eq!(estimate.status, EstimateStatus::NoCurrentSpecification);
    assert_eq!(estimate.reference_date, date("2026-12-16"));
    assert!(estimate.composition.is_none());
    assert!(estimate.pendencies.is_empty());
}

#[test]
fn estimate_reports_the_version_used() {
    let estimate = estimate(quickstart_inputs());
    let composition = composition(&estimate);
    assert_eq!(
        composition.version_id,
        SpecificationVersionId(Uuid::from_u128(5))
    );
    assert_eq!(composition.version_number, 3);
}

#[test]
fn huge_values_overflow_without_panicking() {
    let result = CostEstimate::calculate(inputs(
        vec![item_input(
            1,
            ItemKind::DirectMaterial,
            "79228162514264337593543950335",
            "0",
            Some("79228162514264337593543950335"),
        )],
        Vec::new(),
        overhead("1"),
    ));
    assert_eq!(result.err(), Some(CostingError::Overflow));
}

// --- Margem (T021) ---

#[test]
fn margin_is_price_minus_cost_rounded_to_two_places() {
    let margin = Margin::calculate(Some(dec("79.90")), Some(dec("39.950000")));
    assert_eq!(margin.amount, Some(dec("39.95")));
    assert_eq!(margin.percent, Some(dec("50.00")));
    assert_eq!(margin.amount.map(|amount| amount.scale()), Some(2));
    assert_eq!(margin.percent.map(|percent| percent.scale()), Some(2));
    let margin = Margin::calculate(Some(dec("79.90")), Some(dec("47.257454")));
    assert_eq!(margin.amount, Some(dec("32.64")));
    assert_eq!(margin.percent, Some(dec("40.85")));
}

#[test]
fn margin_is_negative_when_cost_exceeds_price() {
    let margin = Margin::calculate(Some(dec("50.00")), Some(dec("60.000000")));
    assert_eq!(margin.amount, Some(dec("-10.00")));
    assert_eq!(margin.percent, Some(dec("-20.00")));
}

#[test]
fn margin_percent_is_absent_with_zero_price() {
    let margin = Margin::calculate(Some(dec("0.00")), Some(dec("10.000000")));
    assert_eq!(margin.amount, Some(dec("-10.00")));
    assert_eq!(margin.percent, None);
}

#[test]
fn margin_is_absent_without_price_or_cost() {
    for (price, cost) in [(None, Some(dec("1"))), (Some(dec("1")), None), (None, None)] {
        let margin = Margin::calculate(price, cost);
        assert_eq!(margin.amount, None);
        assert_eq!(margin.percent, None);
    }
}

#[test]
fn margin_rounds_half_to_even_at_two_places() {
    // 10.00 - 9.995000 = 0.005 → 0.00; 10.00 - 9.985000 = 0.015 → 0.02.
    assert_eq!(
        Margin::calculate(Some(dec("10.00")), Some(dec("9.995000"))).amount,
        Some(dec("0.00"))
    );
    assert_eq!(
        Margin::calculate(Some(dec("10.00")), Some(dec("9.985000"))).amount,
        Some(dec("0.02"))
    );
    // (3 - 2.99985) / 3 × 100 = 0.005 → 0.00 (metade para o par).
    assert_eq!(
        Margin::calculate(Some(dec("3")), Some(dec("2.99985"))).percent,
        Some(dec("0.00"))
    );
}

// --- Custo padrão (T026) ---

#[test]
fn a_complete_estimate_is_fixed_with_all_lines_sources_and_totals() {
    let estimate = estimate(quickstart_inputs());
    let standard = StandardCost::fix_from(estimate.clone())
        .unwrap_or_else(|error| panic!("complete estimate must be fixed: {error}"));
    assert_eq!(standard.reference_date, date("2026-12-16"));
    assert_eq!(&standard.composition, composition(&estimate));
    assert_eq!(
        standard.overhead_rate.rate_id,
        OverheadRateId(Uuid::from_u128(9))
    );
    assert_eq!(standard.overhead_rate.hourly_rate, dec("12"));
    assert_eq!(
        standard.totals,
        StandardTotals {
            direct_material: dec("26.250000"),
            packaging: dec("0.000000"),
            labor: dec("7.166667"),
            machine: dec("1.200000"),
            overhead: dec("3.800000"),
            total: dec("38.416667"),
        }
    );
    let sewing = &standard.composition.operations[0];
    assert_eq!(
        sewing
            .operation
            .machine_rate
            .map(|rate| rate.energy_per_hour),
        Some(dec("1.5"))
    );
    assert_eq!(
        sewing.operation.labor_rate.map(|rate| rate.effective_from),
        Some(date("2020-01-01"))
    );
}

#[test]
fn an_incomplete_estimate_cannot_be_fixed() {
    let mut inputs = quickstart_inputs();
    inputs.overhead_rate = None;
    assert_eq!(
        StandardCost::fix_from(estimate(inputs)).err(),
        Some(CostingError::IncompleteEstimate)
    );
}

#[test]
fn an_estimate_without_current_version_cannot_be_fixed() {
    let estimate = estimate(EstimateInputs {
        reference_date: date("2026-12-16"),
        specification: None,
        overhead_rate: overhead("12"),
    });
    assert_eq!(
        StandardCost::fix_from(estimate).err(),
        Some(CostingError::NoCurrentSpecification)
    );
}

// --- Resumo por produto (T034) ---

fn summary_entry(
    status: EstimateStatus,
    estimated: Option<&str>,
    standard: Option<&str>,
) -> SummaryEntry {
    SummaryEntry {
        estimate_status: status,
        estimated_cost: estimated.map(dec),
        standard_cost: standard.map(dec),
    }
}

#[test]
fn summary_takes_min_and_max_estimate_only_from_complete_estimates() {
    let summary = ProductCostSummary::aggregate(&[
        summary_entry(
            EstimateStatus::Complete,
            Some("47.257454"),
            Some("39.950000"),
        ),
        summary_entry(EstimateStatus::Incomplete, None, None),
        summary_entry(EstimateStatus::NoCurrentSpecification, None, None),
        summary_entry(EstimateStatus::Complete, Some("52.100000"), None),
    ]);
    assert_eq!(summary.min_estimated_cost, Some(dec("47.257454")));
    assert_eq!(summary.max_estimated_cost, Some(dec("52.100000")));
    assert_eq!(summary.min_standard_cost, Some(dec("39.950000")));
    assert_eq!(summary.max_standard_cost, Some(dec("39.950000")));
    assert_eq!(summary.incomplete_count, 1);
    assert_eq!(summary.without_specification_count, 1);
    assert_eq!(summary.without_standard_count, 3);
}

#[test]
fn summary_takes_min_and_max_standard_from_variants_with_a_current_standard() {
    let summary = ProductCostSummary::aggregate(&[
        summary_entry(EstimateStatus::Incomplete, None, Some("30.000000")),
        summary_entry(
            EstimateStatus::NoCurrentSpecification,
            None,
            Some("45.500000"),
        ),
        summary_entry(
            EstimateStatus::Complete,
            Some("40.000000"),
            Some("41.000000"),
        ),
    ]);
    assert_eq!(summary.min_standard_cost, Some(dec("30.000000")));
    assert_eq!(summary.max_standard_cost, Some(dec("45.500000")));
    assert_eq!(summary.min_estimated_cost, Some(dec("40.000000")));
    assert_eq!(summary.max_estimated_cost, Some(dec("40.000000")));
    assert_eq!(summary.without_standard_count, 0);
}

#[test]
fn summary_of_a_product_without_variants_is_empty() {
    let summary = ProductCostSummary::aggregate(&[]);
    assert_eq!(
        summary,
        ProductCostSummary {
            min_estimated_cost: None,
            max_estimated_cost: None,
            min_standard_cost: None,
            max_standard_cost: None,
            incomplete_count: 0,
            without_specification_count: 0,
            without_standard_count: 0,
        }
    );
}
