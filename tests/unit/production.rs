use super::{
    CancellationReason, CivilDate, OperationStatus, OperationTransition, OrderNote, OrderNumber,
    OrderQuantity, OrderTerms, PlannedMaterial, PlannedOperation, ProductionError, ProductionOrder,
    ProductionOrderId, ProductionOrderStatus, SourceItem, SourceOperation, SpecificationRef,
    SpecificationSource, StandardCostRef, TransitionOutcome,
};
use crate::{
    catalog::{VariantId, VariantStatus},
    engineering::{ItemKind, SpecificationVersionId},
    materials::{MaterialId, UnitOfMeasure},
    resources::{MachineId, WorkCenterId},
};
use rust_decimal::Decimal;
use std::str::FromStr;
use uuid::Uuid;

// --- Value objects (T008) ---

#[test]
fn order_quantity_accepts_one_to_one_million_units() {
    assert_eq!(OrderQuantity::new(0), Err(ProductionError::Validation));
    assert_eq!(
        OrderQuantity::new(1_000_001),
        Err(ProductionError::Validation)
    );
    assert_eq!(OrderQuantity::new(1).map(OrderQuantity::value), Ok(1));
    assert_eq!(
        OrderQuantity::new(1_000_000).map(OrderQuantity::value),
        Ok(1_000_000)
    );
}

#[test]
fn order_number_starts_at_one() {
    assert_eq!(OrderNumber::new(0), Err(ProductionError::Validation));
    assert_eq!(OrderNumber::new(1).map(OrderNumber::value), Ok(1));
    assert_eq!(OrderNumber::new(42).map(OrderNumber::value), Ok(42));
}

#[test]
fn order_note_has_one_to_one_thousand_clean_characters() {
    assert_eq!(
        OrderNote::new("Lote para a vitrine").map(|note| note.as_str().to_owned()),
        Ok("Lote para a vitrine".to_owned())
    );
    assert!(OrderNote::new(&"á".repeat(1_000)).is_ok());
    for invalid in [
        String::new(),
        "   ".to_owned(),
        " pontas".to_owned(),
        "pontas ".to_owned(),
        "linha\nquebrada".to_owned(),
        "tab\tinterno".to_owned(),
        "a".repeat(1_001),
    ] {
        assert_eq!(
            OrderNote::new(&invalid),
            Err(ProductionError::Validation),
            "{invalid:?}"
        );
    }
}

#[test]
fn cancellation_reason_has_one_to_five_hundred_clean_characters() {
    assert_eq!(
        CancellationReason::new("Pedido do cliente cancelado").map(|r| r.as_str().to_owned()),
        Ok("Pedido do cliente cancelado".to_owned())
    );
    assert!(CancellationReason::new(&"x".repeat(500)).is_ok());
    for invalid in [
        String::new(),
        "  ".to_owned(),
        " motivo".to_owned(),
        "motivo ".to_owned(),
        "motivo\u{0007}".to_owned(),
        "x".repeat(501),
    ] {
        assert_eq!(
            CancellationReason::new(&invalid),
            Err(ProductionError::Validation),
            "{invalid:?}"
        );
    }
}

// --- Estados e transições (T008, research R3) ---

const ORDER_STATUSES: [(ProductionOrderStatus, &str); 8] = [
    (ProductionOrderStatus::Draft, "draft"),
    (ProductionOrderStatus::Planned, "planned"),
    (ProductionOrderStatus::Released, "released"),
    (ProductionOrderStatus::InProgress, "in_progress"),
    (ProductionOrderStatus::Paused, "paused"),
    (ProductionOrderStatus::Completed, "completed"),
    (ProductionOrderStatus::Closed, "closed"),
    (ProductionOrderStatus::Cancelled, "cancelled"),
];

#[test]
fn order_status_keys_follow_the_contract() {
    for (status, key) in ORDER_STATUSES {
        assert_eq!(status.key(), key);
        assert_eq!(ProductionOrderStatus::from_key(key), Some(status));
    }
    assert_eq!(ProductionOrderStatus::from_key("open"), None);
}

#[test]
fn order_transitions_follow_the_adr_023_table() {
    use ProductionOrderStatus::{
        Cancelled, Closed, Completed, Draft, InProgress, Paused, Planned, Released,
    };
    let allowed = [
        (Draft, Planned),
        (Draft, Cancelled),
        (Planned, Released),
        (Planned, Cancelled),
        (Released, InProgress),
        (Released, Cancelled),
        (InProgress, Paused),
        (InProgress, Completed),
        (Paused, InProgress),
        (Completed, Closed),
    ];
    for (from, _) in ORDER_STATUSES {
        for (to, _) in ORDER_STATUSES {
            assert_eq!(
                from.can_transition_to(to),
                allowed.contains(&(from, to)),
                "{from:?} -> {to:?}"
            );
        }
    }
}

const OPERATION_STATUSES: [(OperationStatus, &str); 4] = [
    (OperationStatus::Pending, "pending"),
    (OperationStatus::InProgress, "in_progress"),
    (OperationStatus::Paused, "paused"),
    (OperationStatus::Completed, "completed"),
];

#[test]
fn operation_status_keys_follow_the_contract() {
    for (status, key) in OPERATION_STATUSES {
        assert_eq!(status.key(), key);
        assert_eq!(OperationStatus::from_key(key), Some(status));
    }
    assert_eq!(OperationStatus::from_key("done"), None);
}

#[test]
fn operation_transitions_follow_the_adr_023_table() {
    use OperationStatus::{Completed, InProgress, Paused, Pending};
    let allowed = [
        (Pending, InProgress),
        (InProgress, Paused),
        (Paused, InProgress),
        (InProgress, Completed),
    ];
    for (from, _) in OPERATION_STATUSES {
        for (to, _) in OPERATION_STATUSES {
            assert_eq!(
                from.can_transition_to(to),
                allowed.contains(&(from, to)),
                "{from:?} -> {to:?}"
            );
        }
    }
}

// --- Ordem: rascunho, edição, especificação e planejamento (T015) ---

fn dec(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap_or_else(|error| panic!("valid decimal {text}: {error}"))
}

fn quantity(value: u32) -> OrderQuantity {
    OrderQuantity::new(value).unwrap_or_else(|error| panic!("valid quantity: {error}"))
}

fn terms(value: u32) -> OrderTerms {
    OrderTerms {
        quantity: quantity(value),
        due_date: None,
        note: None,
    }
}

fn version(number: u32) -> SpecificationRef {
    SpecificationRef {
        version_id: SpecificationVersionId(Uuid::new_v4()),
        version_number: number,
    }
}

fn draft(value: u32, specification: SpecificationRef) -> ProductionOrder {
    ProductionOrder::draft(
        ProductionOrderId(Uuid::new_v4()),
        OrderNumber::new(1).unwrap_or_else(|error| panic!("valid number: {error}")),
        VariantId(Uuid::new_v4()),
        terms(value),
        specification,
    )
}

struct Source {
    source: SpecificationSource,
    fabric: MaterialId,
    bag: MaterialId,
    center: WorkCenterId,
    machine: MachineId,
}

fn source(specification: SpecificationRef) -> Source {
    let fabric = MaterialId(Uuid::new_v4());
    let bag = MaterialId(Uuid::new_v4());
    let center = WorkCenterId(Uuid::new_v4());
    let machine = MachineId(Uuid::new_v4());
    Source {
        source: SpecificationSource {
            version_id: specification.version_id,
            version_number: specification.version_number,
            items: vec![
                SourceItem {
                    position: 2,
                    material_id: bag,
                    kind: ItemKind::Packaging,
                    base_quantity: dec("0.333333"),
                    base_unit: UnitOfMeasure::Unit,
                    planned_loss_percent: dec("2.5"),
                },
                SourceItem {
                    position: 1,
                    material_id: fabric,
                    kind: ItemKind::DirectMaterial,
                    base_quantity: dec("1.25"),
                    base_unit: UnitOfMeasure::Meter,
                    planned_loss_percent: dec("5"),
                },
            ],
            operations: vec![
                SourceOperation {
                    sequence: 20,
                    name: "Costura".to_owned(),
                    work_center_id: center,
                    machine_id: Some(machine),
                    setup_minutes: dec("20"),
                    per_unit_minutes: dec("12"),
                },
                SourceOperation {
                    sequence: 10,
                    name: "Preparação".to_owned(),
                    work_center_id: center,
                    machine_id: None,
                    setup_minutes: dec("10"),
                    per_unit_minutes: dec("0"),
                },
            ],
        },
        fabric,
        bag,
        center,
        machine,
    }
}

#[test]
fn draft_starts_with_revision_one_pointing_to_the_current_version() {
    let current = version(3);
    let order = draft(50, current);
    assert_eq!(order.status, ProductionOrderStatus::Draft);
    assert_eq!(order.revision, 1);
    assert_eq!(order.specification_version_id, current.version_id);
    assert_eq!(order.specification_version_number, 3);
    assert!(order.materials.is_empty());
    assert!(order.operations.is_empty());
    assert_eq!(order.standard_cost_id, None);
}

#[test]
fn edit_checks_and_increments_the_revision() {
    let mut order = draft(50, version(1));
    let note = OrderNote::new("Vitrine").unwrap_or_else(|error| panic!("valid note: {error}"));
    let due = CivilDate::parse("2027-01-31").unwrap_or_else(|error| panic!("{error}"));
    let edited = OrderTerms {
        quantity: quantity(60),
        due_date: Some(due),
        note: Some(note.clone()),
    };
    assert_eq!(order.edit(1, edited.clone()), Ok(()));
    assert_eq!(order.revision, 2);
    assert_eq!(order.quantity, quantity(60));
    assert_eq!(order.due_date, Some(due));
    assert_eq!(order.note, Some(note));
    assert_eq!(
        order.edit(1, terms(70)),
        Err(ProductionError::StaleRevision)
    );
    assert_eq!(order.quantity, quantity(60));
}

#[test]
fn refresh_points_the_draft_to_the_current_version() {
    let mut order = draft(50, version(1));
    let current = version(2);
    assert_eq!(
        order.refresh_specification(1, VariantStatus::Archived, Some(current)),
        Err(ProductionError::ArchivedVariant)
    );
    assert_eq!(
        order.refresh_specification(1, VariantStatus::Active, None),
        Err(ProductionError::NoCurrentSpecification)
    );
    assert_eq!(
        order.refresh_specification(5, VariantStatus::Active, Some(current)),
        Err(ProductionError::StaleRevision)
    );
    assert_eq!(order.revision, 1);
    assert_eq!(
        order.refresh_specification(1, VariantStatus::Active, Some(current)),
        Ok(())
    );
    assert_eq!(order.specification_version_id, current.version_id);
    assert_eq!(order.specification_version_number, 2);
    assert_eq!(order.revision, 2);
}

#[test]
fn plan_freezes_materials_with_ceiling_requirement_and_operations() {
    let current = version(1);
    let mut order = draft(50, current);
    let fixture = source(current);
    assert_eq!(
        order.plan(1, VariantStatus::Active, Some(&fixture.source)),
        Ok(())
    );
    assert_eq!(order.status, ProductionOrderStatus::Planned);
    assert_eq!(order.revision, 2);
    assert_eq!(
        order.materials,
        vec![
            PlannedMaterial {
                position: 1,
                material_id: fixture.fabric,
                kind: ItemKind::DirectMaterial,
                base_quantity: dec("1.25"),
                base_unit: UnitOfMeasure::Meter,
                planned_loss_percent: dec("5"),
                required_quantity: dec("65.625"),
            },
            PlannedMaterial {
                position: 2,
                material_id: fixture.bag,
                kind: ItemKind::Packaging,
                base_quantity: dec("0.333333"),
                base_unit: UnitOfMeasure::Unit,
                planned_loss_percent: dec("2.5"),
                // 0,333333 × 1,025 × 50 = 17,08331625 → para cima a 6 casas.
                required_quantity: dec("17.083317"),
            },
        ]
    );
    assert_eq!(
        order.operations,
        vec![
            PlannedOperation {
                sequence: 10,
                name: "Preparação".to_owned(),
                work_center_id: fixture.center,
                machine_id: None,
                setup_minutes: dec("10"),
                per_unit_minutes: dec("0"),
                planned_minutes: dec("10"),
                status: OperationStatus::Pending,
            },
            PlannedOperation {
                sequence: 20,
                name: "Costura".to_owned(),
                work_center_id: fixture.center,
                machine_id: Some(fixture.machine),
                setup_minutes: dec("20"),
                per_unit_minutes: dec("12"),
                planned_minutes: dec("620"),
                status: OperationStatus::Pending,
            },
        ]
    );
}

#[test]
fn requirement_is_rounded_up_to_six_places() {
    let current = version(1);
    let mut order = draft(7, current);
    let fixture = source(current);
    assert_eq!(
        order.plan(1, VariantStatus::Active, Some(&fixture.source)),
        Ok(())
    );
    // 0,333333 × (100 + 2,5) × 7 / 100 = 2,391664275 → 2,391665.
    let bag = order
        .materials
        .iter()
        .find(|material| material.material_id == fixture.bag)
        .unwrap_or_else(|| panic!("bag must be planned"));
    assert_eq!(bag.required_quantity, dec("2.391665"));
    assert_eq!(bag.required_quantity.scale(), 6);
}

#[test]
fn plan_requires_draft_revision_active_variant_and_current_version() {
    let current = version(1);
    let fixture = source(current);

    let mut order = draft(50, current);
    assert_eq!(
        order.plan(2, VariantStatus::Active, Some(&fixture.source)),
        Err(ProductionError::StaleRevision)
    );
    assert_eq!(
        order.plan(1, VariantStatus::Archived, Some(&fixture.source)),
        Err(ProductionError::ArchivedVariant)
    );
    assert_eq!(
        order.plan(1, VariantStatus::Active, None),
        Err(ProductionError::SpecificationNotCurrent)
    );
    let newer = source(version(2));
    assert_eq!(
        order.plan(1, VariantStatus::Active, Some(&newer.source)),
        Err(ProductionError::SpecificationNotCurrent)
    );
    assert_eq!(order.status, ProductionOrderStatus::Draft);
    assert!(order.materials.is_empty());

    let mut empty = fixture.source.clone();
    empty.items.clear();
    assert_eq!(
        order.plan(1, VariantStatus::Active, Some(&empty)),
        Err(ProductionError::Validation)
    );
    let mut without_operations = fixture.source.clone();
    without_operations.operations.clear();
    assert_eq!(
        order.plan(1, VariantStatus::Active, Some(&without_operations)),
        Err(ProductionError::Validation)
    );

    assert_eq!(
        order.plan(1, VariantStatus::Active, Some(&fixture.source)),
        Ok(())
    );
    // Fora de `draft`, o estado é verificado antes do `revision`.
    assert_eq!(
        order.plan(1, VariantStatus::Active, Some(&fixture.source)),
        Err(ProductionError::InvalidTransition)
    );
    assert_eq!(
        order.edit(2, terms(10)),
        Err(ProductionError::InvalidTransition)
    );
    assert_eq!(
        order.refresh_specification(2, VariantStatus::Active, Some(current)),
        Err(ProductionError::InvalidTransition)
    );
    assert_eq!(order.quantity, quantity(50));
}

// --- Liberação (T024) e cancelamento (T035) ---

fn planned(value: u32) -> ProductionOrder {
    let current = version(1);
    let mut order = draft(value, current);
    let fixture = source(current);
    if let Err(error) = order.plan(1, VariantStatus::Active, Some(&fixture.source)) {
        panic!("plan must succeed: {error}");
    }
    order
}

fn with_status(status: ProductionOrderStatus) -> ProductionOrder {
    let mut order = planned(5);
    order.status = status;
    order
}

fn reason(text: &str) -> CancellationReason {
    CancellationReason::new(text).unwrap_or_else(|error| panic!("valid reason: {error}"))
}

#[test]
fn release_applies_once_from_planned_and_freezes_the_standard_cost() {
    let mut order = planned(5);
    let revision = order.revision;
    let first = StandardCostRef(Uuid::new_v4());
    assert_eq!(order.release(first), Ok(TransitionOutcome::Applied));
    assert_eq!(order.status, ProductionOrderStatus::Released);
    assert_eq!(order.standard_cost_id, Some(first));
    assert_eq!(order.revision, revision + 1);

    let snapshot = order.clone();
    let second = StandardCostRef(Uuid::new_v4());
    assert_eq!(order.release(second), Ok(TransitionOutcome::AlreadyInState));
    assert_eq!(order, snapshot);
}

#[test]
fn release_from_other_states_is_an_invalid_transition() {
    for status in [
        ProductionOrderStatus::Draft,
        ProductionOrderStatus::InProgress,
        ProductionOrderStatus::Paused,
        ProductionOrderStatus::Completed,
        ProductionOrderStatus::Closed,
        ProductionOrderStatus::Cancelled,
    ] {
        let mut order = with_status(status);
        let snapshot = order.clone();
        assert_eq!(
            order.release(StandardCostRef(Uuid::new_v4())),
            Err(ProductionError::InvalidTransition),
            "{status:?}"
        );
        assert_eq!(order, snapshot);
    }
}

#[test]
fn cancel_applies_from_draft_planned_and_released() {
    for status in [
        ProductionOrderStatus::Draft,
        ProductionOrderStatus::Planned,
        ProductionOrderStatus::Released,
    ] {
        let mut order = with_status(status);
        let revision = order.revision;
        assert_eq!(
            order.cancel(reason("Pedido desistido")),
            Ok(TransitionOutcome::Applied),
            "{status:?}"
        );
        assert_eq!(order.status, ProductionOrderStatus::Cancelled);
        assert_eq!(order.cancellation_reason, Some(reason("Pedido desistido")));
        assert_eq!(order.revision, revision + 1);
    }
}

#[test]
fn cancel_repeated_keeps_the_original_reason() {
    let mut order = planned(5);
    assert_eq!(
        order.cancel(reason("Primeiro")),
        Ok(TransitionOutcome::Applied)
    );
    let snapshot = order.clone();
    assert_eq!(
        order.cancel(reason("Segundo")),
        Ok(TransitionOutcome::AlreadyInState)
    );
    assert_eq!(order, snapshot);
}

#[test]
fn cancel_after_execution_started_is_an_invalid_transition() {
    for status in [
        ProductionOrderStatus::InProgress,
        ProductionOrderStatus::Paused,
        ProductionOrderStatus::Completed,
        ProductionOrderStatus::Closed,
    ] {
        let mut order = with_status(status);
        let snapshot = order.clone();
        assert_eq!(
            order.cancel(reason("Tarde demais")),
            Err(ProductionError::InvalidTransition),
            "{status:?}"
        );
        assert_eq!(order, snapshot);
    }
}

// --- Execução: value objects (Ciclo 21, T004) ---

use super::{ExecutionReason, MaterialQuantity, ReversalState, ScrapQuantity, WorkDate, WorkHours};

fn date(text: &str) -> CivilDate {
    CivilDate::parse(text).unwrap_or_else(|error| panic!("valid date {text}: {error:?}"))
}

#[test]
fn work_hours_are_positive_up_to_24_with_four_places() {
    for invalid in ["0", "-1", "24.0001", "1.12345", "25"] {
        assert_eq!(
            WorkHours::new(dec(invalid)),
            Err(ProductionError::Validation),
            "{invalid}"
        );
    }
    for valid in ["24", "0.0001", "2.5", "1.7500"] {
        assert_eq!(
            WorkHours::new(dec(valid)).map(WorkHours::value),
            Ok(dec(valid).normalize()),
            "{valid}"
        );
    }
}

#[test]
fn work_date_is_between_the_order_start_and_today_in_utc() {
    let started = date("2026-12-10");
    let today = date("2026-12-17");
    assert_eq!(
        WorkDate::validate(date("2026-12-18"), started, today),
        Err(ProductionError::Validation)
    );
    assert_eq!(
        WorkDate::validate(date("2026-12-09"), started, today),
        Err(ProductionError::Validation)
    );
    for valid in ["2026-12-10", "2026-12-13", "2026-12-17"] {
        assert_eq!(
            WorkDate::validate(date(valid), started, today).map(WorkDate::value),
            Ok(date(valid))
        );
    }
}

#[test]
fn execution_reason_has_one_to_five_hundred_clean_characters() {
    for invalid in [
        String::new(),
        "   ".to_owned(),
        " pontas".to_owned(),
        "a".repeat(501),
        "linha\nquebrada".to_owned(),
    ] {
        assert_eq!(
            ExecutionReason::new(&invalid),
            Err(ProductionError::Validation),
            "{invalid:?}"
        );
    }
    assert_eq!(
        ExecutionReason::new("Malha danificada no corte").map(|reason| reason.as_str().to_owned()),
        Ok("Malha danificada no corte".to_owned())
    );
    assert!(ExecutionReason::new(&"a".repeat(500)).is_ok());
}

#[test]
fn scrap_quantity_is_one_to_one_million_pieces() {
    assert_eq!(ScrapQuantity::new(0), Err(ProductionError::Validation));
    assert_eq!(
        ScrapQuantity::new(1_000_001),
        Err(ProductionError::Validation)
    );
    assert_eq!(ScrapQuantity::new(3).map(ScrapQuantity::value), Ok(3));
    assert_eq!(
        ScrapQuantity::new(1_000_000).map(ScrapQuantity::value),
        Ok(1_000_000)
    );
}

#[test]
fn an_entry_is_reversed_only_once() {
    let reversed = ReversalState::NotReversed.reverse();
    assert_eq!(reversed, Ok(ReversalState::Reversed));
    assert_eq!(
        ReversalState::Reversed.reverse(),
        Err(ProductionError::AlreadyReversed)
    );
}

#[test]
fn material_quantity_is_converted_exactly_to_the_base_unit() {
    let quantity =
        MaterialQuantity::new(dec("150"), UnitOfMeasure::Centimeter, UnitOfMeasure::Meter);
    assert_eq!(quantity.map(|value| value.base_quantity()), Ok(dec("1.5")));
    let same = MaterialQuantity::new(dec("60.000"), UnitOfMeasure::Meter, UnitOfMeasure::Meter);
    assert_eq!(same.map(|value| value.base_quantity()), Ok(dec("60")));
    for (value, unit, base) in [
        ("0", UnitOfMeasure::Meter, UnitOfMeasure::Meter),
        ("-1", UnitOfMeasure::Meter, UnitOfMeasure::Meter),
        ("1.0000001", UnitOfMeasure::Meter, UnitOfMeasure::Meter),
        // 0,000001 cm = 0,00000001 m: mais de 6 casas na unidade-base.
        ("0.000001", UnitOfMeasure::Centimeter, UnitOfMeasure::Meter),
        ("1", UnitOfMeasure::Kilogram, UnitOfMeasure::Meter),
    ] {
        assert_eq!(
            MaterialQuantity::new(dec(value), unit, base),
            Err(ProductionError::Validation),
            "{value} {unit:?} -> {base:?}"
        );
    }
}

// --- Transições de execução (Ciclo 21, T011) ---

fn released(value: u32) -> ProductionOrder {
    let mut order = planned(value);
    assert_eq!(
        order.release(StandardCostRef(Uuid::new_v4())),
        Ok(TransitionOutcome::Applied)
    );
    order
}

fn in_progress(value: u32) -> ProductionOrder {
    let mut order = released(value);
    assert_eq!(order.start(), Ok(TransitionOutcome::Applied));
    order
}

#[test]
fn order_starts_only_from_released_and_repeating_changes_nothing() {
    let mut order = released(10);
    let revision = order.revision;
    assert_eq!(order.start(), Ok(TransitionOutcome::Applied));
    assert_eq!(order.status, ProductionOrderStatus::InProgress);
    assert_eq!(order.revision, revision + 1);
    assert_eq!(order.start(), Ok(TransitionOutcome::AlreadyInState));
    assert_eq!(order.revision, revision + 1);

    let mut draft_order = draft(10, version(1));
    assert_eq!(draft_order.start(), Err(ProductionError::InvalidTransition));
    let mut planned_order = planned(10);
    assert_eq!(
        planned_order.start(),
        Err(ProductionError::InvalidTransition)
    );
    let mut cancelled = released(10);
    assert_eq!(
        cancelled
            .cancel(CancellationReason::new("Cancelada").unwrap_or_else(|error| panic!("{error}"))),
        Ok(TransitionOutcome::Applied)
    );
    assert_eq!(cancelled.start(), Err(ProductionError::InvalidTransition));
    let mut paused = in_progress(10);
    assert_eq!(paused.pause(), Ok(TransitionOutcome::Applied));
    assert_eq!(paused.start(), Err(ProductionError::InvalidTransition));
}

#[test]
fn order_pauses_and_resumes_repeatedly() {
    let mut order = in_progress(10);
    let revision = order.revision;
    assert_eq!(order.pause(), Ok(TransitionOutcome::Applied));
    assert_eq!(order.status, ProductionOrderStatus::Paused);
    assert_eq!(order.pause(), Ok(TransitionOutcome::AlreadyInState));
    assert_eq!(order.resume(), Ok(TransitionOutcome::Applied));
    assert_eq!(order.status, ProductionOrderStatus::InProgress);
    assert_eq!(order.resume(), Ok(TransitionOutcome::AlreadyInState));
    assert_eq!(order.pause(), Ok(TransitionOutcome::Applied));
    assert_eq!(order.resume(), Ok(TransitionOutcome::Applied));
    assert_eq!(order.revision, revision + 4);

    let mut released_order = released(10);
    assert_eq!(
        released_order.pause(),
        Err(ProductionError::InvalidTransition)
    );
    assert_eq!(
        released_order.resume(),
        Err(ProductionError::InvalidTransition)
    );
    let mut planned_order = planned(10);
    assert_eq!(
        planned_order.pause(),
        Err(ProductionError::InvalidTransition)
    );
}

#[test]
fn operation_transitions_follow_pending_progress_pause_and_completion() {
    let mut order = in_progress(10);
    let revision = order.revision;
    assert_eq!(
        order.transition_operation(1, OperationTransition::Start),
        Ok(TransitionOutcome::Applied)
    );
    assert_eq!(order.operations[1].status, OperationStatus::InProgress);
    assert_eq!(
        order.transition_operation(1, OperationTransition::Start),
        Ok(TransitionOutcome::AlreadyInState)
    );
    assert_eq!(
        order.transition_operation(1, OperationTransition::Pause),
        Ok(TransitionOutcome::Applied)
    );
    assert_eq!(
        order.transition_operation(1, OperationTransition::Pause),
        Ok(TransitionOutcome::AlreadyInState)
    );
    assert_eq!(
        order.transition_operation(1, OperationTransition::Complete),
        Err(ProductionError::InvalidTransition)
    );
    assert_eq!(
        order.transition_operation(1, OperationTransition::Start),
        Err(ProductionError::InvalidTransition)
    );
    assert_eq!(
        order.transition_operation(1, OperationTransition::Resume),
        Ok(TransitionOutcome::Applied)
    );
    assert_eq!(
        order.transition_operation(1, OperationTransition::Resume),
        Ok(TransitionOutcome::AlreadyInState)
    );
    assert_eq!(
        order.transition_operation(1, OperationTransition::Complete),
        Ok(TransitionOutcome::Applied)
    );
    assert_eq!(order.operations[1].status, OperationStatus::Completed);
    assert_eq!(
        order.transition_operation(1, OperationTransition::Complete),
        Ok(TransitionOutcome::AlreadyInState)
    );
    for transition in [
        OperationTransition::Start,
        OperationTransition::Pause,
        OperationTransition::Resume,
    ] {
        assert_eq!(
            order.transition_operation(1, transition),
            Err(ProductionError::InvalidTransition),
            "{transition:?}"
        );
    }
    // Pendente não pausa, não retoma e não conclui.
    for transition in [
        OperationTransition::Pause,
        OperationTransition::Resume,
        OperationTransition::Complete,
    ] {
        assert_eq!(
            order.transition_operation(0, transition),
            Err(ProductionError::InvalidTransition),
            "{transition:?}"
        );
    }
    // Operações da ordem não mudam a revisão da ordem.
    assert_eq!(order.revision, revision);
}

#[test]
fn operations_do_not_depend_on_their_sequence() {
    let mut order = in_progress(10);
    let last = order.operations.len() - 1;
    assert_eq!(
        order.transition_operation(last, OperationTransition::Start),
        Ok(TransitionOutcome::Applied)
    );
    assert_eq!(
        order.transition_operation(last, OperationTransition::Complete),
        Ok(TransitionOutcome::Applied)
    );
    assert_eq!(order.operations[0].status, OperationStatus::Pending);
}

#[test]
fn operations_change_only_while_the_order_is_in_progress() {
    let mut order = released(10);
    assert_eq!(
        order.transition_operation(0, OperationTransition::Start),
        Err(ProductionError::OrderNotInProgress)
    );
    let mut paused = in_progress(10);
    assert_eq!(
        paused.transition_operation(0, OperationTransition::Start),
        Ok(TransitionOutcome::Applied)
    );
    assert_eq!(paused.pause(), Ok(TransitionOutcome::Applied));
    for transition in [
        OperationTransition::Start,
        OperationTransition::Pause,
        OperationTransition::Complete,
    ] {
        assert_eq!(
            paused.transition_operation(0, transition),
            Err(ProductionError::OrderNotInProgress),
            "{transition:?}"
        );
    }
    assert_eq!(
        paused.ensure_in_progress(),
        Err(ProductionError::OrderNotInProgress)
    );
    assert_eq!(paused.resume(), Ok(TransitionOutcome::Applied));
    assert_eq!(paused.ensure_in_progress(), Ok(()));
    assert_eq!(
        paused.transition_operation(99, OperationTransition::Start),
        Err(ProductionError::Validation)
    );
}

#[test]
fn operation_transition_keys_follow_the_contract() {
    assert_eq!(
        OperationTransition::Start.target(),
        OperationStatus::InProgress
    );
    assert_eq!(OperationTransition::Pause.target(), OperationStatus::Paused);
    assert_eq!(
        OperationTransition::Resume.target(),
        OperationStatus::InProgress
    );
    assert_eq!(
        OperationTransition::Complete.target(),
        OperationStatus::Completed
    );
    assert_eq!(OperationTransition::Start.action_key(), "started");
    assert_eq!(OperationTransition::Pause.action_key(), "paused");
    assert_eq!(OperationTransition::Resume.action_key(), "resumed");
    assert_eq!(OperationTransition::Complete.action_key(), "completed");
}

// --- Apontamentos de tempo (Ciclo 21, US3, T024) ---

#[test]
fn time_entries_need_an_order_in_progress_and_a_started_operation() {
    let released_order = released(10);
    assert_eq!(
        released_order.ensure_time_entry_allowed(0),
        Err(ProductionError::OrderNotInProgress)
    );
    let mut order = in_progress(10);
    assert_eq!(
        order.ensure_time_entry_allowed(0),
        Err(ProductionError::OperationNotStarted)
    );
    assert_eq!(
        order.transition_operation(0, OperationTransition::Start),
        Ok(TransitionOutcome::Applied)
    );
    assert_eq!(order.ensure_time_entry_allowed(0), Ok(()));
    assert_eq!(
        order.transition_operation(0, OperationTransition::Pause),
        Ok(TransitionOutcome::Applied)
    );
    assert_eq!(order.ensure_time_entry_allowed(0), Ok(()));
    assert_eq!(
        order.transition_operation(0, OperationTransition::Resume),
        Ok(TransitionOutcome::Applied)
    );
    assert_eq!(
        order.transition_operation(0, OperationTransition::Complete),
        Ok(TransitionOutcome::Applied)
    );
    assert_eq!(order.ensure_time_entry_allowed(0), Ok(()));
    assert_eq!(
        order.ensure_time_entry_allowed(99),
        Err(ProductionError::Validation)
    );
    assert_eq!(order.pause(), Ok(TransitionOutcome::Applied));
    assert_eq!(
        order.ensure_time_entry_allowed(0),
        Err(ProductionError::OrderNotInProgress)
    );
}

// --- Conclusão e encerramento (Ciclo 22, T003) ---

use super::{ClosingNote, CompletionReason, OutputPlan, OutputProgress, OutputQuantity};

fn output(value: u32) -> OutputQuantity {
    OutputQuantity::new(value).unwrap_or_else(|error| panic!("valid output {value}: {error}"))
}

fn complete_all_operations(order: &mut ProductionOrder) {
    for index in 0..order.operations.len() {
        for transition in [OperationTransition::Start, OperationTransition::Complete] {
            if let Err(error) = order.transition_operation(index, transition) {
                panic!("operation {index} must accept {transition:?}: {error}");
            }
        }
    }
}

#[test]
fn output_quantity_is_one_to_one_million_pieces() {
    assert_eq!(OutputQuantity::new(0), Err(ProductionError::Validation));
    assert_eq!(
        OutputQuantity::new(1_000_001),
        Err(ProductionError::Validation)
    );
    assert_eq!(OutputQuantity::new(1).map(OutputQuantity::value), Ok(1));
    assert_eq!(
        OutputQuantity::new(1_000_000).map(OutputQuantity::value),
        Ok(1_000_000)
    );
}

#[test]
fn output_plan_caps_good_pieces_at_the_planned_quantity() {
    assert_eq!(
        OutputPlan::evaluate(100, 60, output(40)),
        Ok(OutputProgress::ReachesPlanned)
    );
    assert_eq!(
        OutputPlan::evaluate(100, 60, output(41)),
        Err(ProductionError::OutputExceedsPlanned)
    );
    assert_eq!(
        OutputPlan::evaluate(100, 0, output(30)),
        Ok(OutputProgress::Partial)
    );
    assert_eq!(
        OutputPlan::evaluate(100, 100, output(1)),
        Err(ProductionError::OutputExceedsPlanned)
    );
}

#[test]
fn an_output_that_reaches_the_plan_needs_every_operation_completed() {
    let mut order = in_progress(100);
    assert_eq!(
        order.record_output(60, output(40)),
        Err(ProductionError::OperationsNotCompleted)
    );
    assert_eq!(
        order.record_output(0, output(30)),
        Ok(OutputProgress::Partial)
    );
    complete_all_operations(&mut order);
    assert_eq!(
        order.record_output(60, output(40)),
        Ok(OutputProgress::ReachesPlanned)
    );
    assert_eq!(order.status, ProductionOrderStatus::Completed);
}

#[test]
fn outputs_need_an_order_in_progress() {
    let mut paused = in_progress(10);
    assert_eq!(paused.pause(), Ok(TransitionOutcome::Applied));
    assert_eq!(
        paused.record_output(0, output(1)),
        Err(ProductionError::OrderNotInProgress)
    );
    let mut released = released(10);
    assert_eq!(
        released.record_output(0, output(1)),
        Err(ProductionError::OrderNotInProgress)
    );
}

#[test]
fn declared_completion_needs_completed_operations_and_a_reason_below_the_plan() {
    let mut order = in_progress(100);
    let reason = CompletionReason::new("Faltou malha").ok();
    assert_eq!(
        order.declare_completion(90, reason.as_ref()),
        Err(ProductionError::OperationsNotCompleted)
    );
    complete_all_operations(&mut order);
    assert_eq!(
        order.declare_completion(90, None),
        Err(ProductionError::Validation)
    );
    assert_eq!(
        order.declare_completion(90, reason.as_ref()),
        Ok(TransitionOutcome::Applied)
    );
    assert_eq!(order.status, ProductionOrderStatus::Completed);
    assert_eq!(
        order.declare_completion(90, reason.as_ref()),
        Ok(TransitionOutcome::AlreadyInState)
    );

    let mut zero = in_progress(100);
    complete_all_operations(&mut zero);
    assert_eq!(
        zero.declare_completion(0, reason.as_ref()),
        Ok(TransitionOutcome::Applied)
    );

    let mut paused = in_progress(100);
    complete_all_operations(&mut paused);
    assert_eq!(paused.pause(), Ok(TransitionOutcome::Applied));
    assert_eq!(
        paused.declare_completion(90, reason.as_ref()),
        Err(ProductionError::OrderNotInProgress)
    );
}

#[test]
fn closing_applies_once_from_completed() {
    let mut order = in_progress(10);
    assert_eq!(order.close(), Err(ProductionError::InvalidTransition));
    complete_all_operations(&mut order);
    assert_eq!(
        order.record_output(0, output(10)),
        Ok(OutputProgress::ReachesPlanned)
    );
    assert_eq!(order.close(), Ok(TransitionOutcome::Applied));
    assert_eq!(order.status, ProductionOrderStatus::Closed);
    assert_eq!(order.close(), Ok(TransitionOutcome::AlreadyInState));
    assert_eq!(
        order.declare_completion(10, None),
        Ok(TransitionOutcome::AlreadyInState)
    );
    let mut cancelled = with_status(ProductionOrderStatus::Cancelled);
    assert_eq!(cancelled.close(), Err(ProductionError::InvalidTransition));
}

#[test]
fn completion_reason_and_closing_note_have_one_to_five_hundred_clean_characters() {
    for invalid in [
        String::new(),
        "   ".to_owned(),
        " x".to_owned(),
        "a".repeat(501),
    ] {
        assert_eq!(
            CompletionReason::new(&invalid),
            Err(ProductionError::Validation),
            "{invalid:?}"
        );
        assert_eq!(
            ClosingNote::new(&invalid),
            Err(ProductionError::Validation),
            "{invalid:?}"
        );
    }
    assert_eq!(
        CompletionReason::new("Faltou malha").map(|reason| reason.as_str().to_owned()),
        Ok("Faltou malha".to_owned())
    );
    assert!(ClosingNote::new(&"a".repeat(500)).is_ok());
}
