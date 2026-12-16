use super::*;
use rust_decimal::Decimal;
use std::str::FromStr;

fn decimal(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap_or_else(|error| panic!("{text} must be a decimal: {error}"))
}

#[test]
fn item_quantity_is_positive_with_at_most_six_places() {
    assert_eq!(
        ItemQuantity::parse("1.25").map(ItemQuantity::value),
        Ok(decimal("1.25"))
    );
    assert_eq!(
        ItemQuantity::parse("0.000001").map(ItemQuantity::value),
        Ok(decimal("0.000001"))
    );
    assert!(ItemQuantity::parse("999999999999.999999").is_ok());
    assert_eq!(
        ItemQuantity::parse("0"),
        Err(EngineeringError::InvalidQuantity)
    );
    assert_eq!(
        ItemQuantity::parse("-1"),
        Err(EngineeringError::InvalidQuantity)
    );
    assert_eq!(
        ItemQuantity::parse("abc"),
        Err(EngineeringError::InvalidQuantity)
    );
    assert_eq!(
        ItemQuantity::parse("1000000000000"),
        Err(EngineeringError::InvalidQuantity)
    );
    assert_eq!(
        ItemQuantity::parse("0.0000001"),
        Err(EngineeringError::QuantityPrecision)
    );
    assert_eq!(
        ItemQuantity::new(decimal("-0.5")),
        Err(EngineeringError::InvalidQuantity)
    );
}

#[test]
fn planned_loss_is_a_percentage_below_one_hundred_with_four_places() {
    assert_eq!(
        PlannedLossPercent::parse("0").map(PlannedLossPercent::value),
        Ok(Decimal::ZERO)
    );
    assert!(PlannedLossPercent::parse("99.9999").is_ok());
    assert!(PlannedLossPercent::parse("5").is_ok());
    for invalid in ["100", "-1", "5.00001", "150", "x"] {
        assert_eq!(
            PlannedLossPercent::parse(invalid),
            Err(EngineeringError::InvalidLoss),
            "{invalid}"
        );
    }
}

#[test]
fn operation_sequence_is_between_one_and_9999() {
    assert_eq!(
        OperationSequence::new(1).map(OperationSequence::value),
        Ok(1)
    );
    assert_eq!(
        OperationSequence::new(9_999).map(OperationSequence::value),
        Ok(9_999)
    );
    assert_eq!(
        OperationSequence::new(0),
        Err(EngineeringError::InvalidSequence)
    );
    assert_eq!(
        OperationSequence::new(10_000),
        Err(EngineeringError::InvalidSequence)
    );
    assert_eq!(
        OperationSequence::new(-5),
        Err(EngineeringError::InvalidSequence)
    );
}

#[test]
fn operation_name_is_trimmed_with_one_to_one_hundred_characters() {
    assert_eq!(
        OperationName::parse("  Costura  ").map(|name| name.as_str().to_owned()),
        Ok("Costura".to_owned())
    );
    assert!(OperationName::parse(&"n".repeat(100)).is_ok());
    assert_eq!(
        OperationName::parse("   "),
        Err(EngineeringError::InvalidName)
    );
    assert_eq!(
        OperationName::parse(&"n".repeat(101)),
        Err(EngineeringError::InvalidName)
    );
    assert_eq!(
        OperationName::parse("Cos\u{7}tura"),
        Err(EngineeringError::InvalidName)
    );
}

#[test]
fn operation_minutes_are_non_negative_with_at_most_six_places() {
    assert_eq!(
        OperationMinutes::parse("0").map(OperationMinutes::value),
        Ok(Decimal::ZERO)
    );
    assert!(OperationMinutes::parse("4.250001").is_ok());
    assert!(OperationMinutes::parse("999999.999999").is_ok());
    for invalid in ["-1", "0.0000001", "1000000", "1,5"] {
        assert_eq!(
            OperationMinutes::parse(invalid),
            Err(EngineeringError::InvalidMinutes),
            "{invalid}"
        );
    }
}

#[test]
fn version_notes_are_optional_with_at_most_one_thousand_characters() {
    assert_eq!(VersionNotes::parse(None), Ok(None));
    assert_eq!(VersionNotes::parse(Some("   ")), Ok(None));
    assert_eq!(
        VersionNotes::parse(Some(" Camiseta M ")).map(|notes| notes.map(|n| n.as_str().to_owned())),
        Ok(Some("Camiseta M".to_owned()))
    );
    assert!(VersionNotes::parse(Some(&"n".repeat(1_000))).is_ok());
    assert_eq!(
        VersionNotes::parse(Some(&"n".repeat(1_001))),
        Err(EngineeringError::InvalidNotes)
    );
}

#[test]
fn item_kind_and_status_keys_follow_the_contract() {
    assert_eq!(ItemKind::DirectMaterial.key(), "direct_material");
    assert_eq!(ItemKind::Packaging.key(), "packaging");
    assert_eq!(ItemKind::from_key("packaging"), Some(ItemKind::Packaging));
    assert_eq!(ItemKind::from_key("shipping"), None);
    assert_eq!(SpecificationStatus::Draft.key(), "draft");
    assert_eq!(SpecificationStatus::Approved.key(), "approved");
    assert_eq!(SpecificationStatus::Obsolete.key(), "obsolete");
    assert_eq!(
        SpecificationStatus::from_key("obsolete"),
        Some(SpecificationStatus::Obsolete)
    );
    assert_eq!(SpecificationStatus::from_key("archived"), None);
    assert_eq!(VersionOrigin::Copy.key(), "copy");
    assert_eq!(
        VersionOrigin::from_key("revision"),
        Some(VersionOrigin::Revision)
    );
}

#[test]
fn specification_status_allows_only_draft_to_approved_and_approved_to_obsolete() {
    use SpecificationStatus::{Approved, Draft, Obsolete};
    let allowed = [(Draft, Approved), (Approved, Obsolete)];
    for from in [Draft, Approved, Obsolete] {
        for to in [Draft, Approved, Obsolete] {
            assert_eq!(
                from.can_transition_to(to),
                allowed.contains(&(from, to)),
                "{from:?} -> {to:?}"
            );
        }
    }
}

#[test]
fn version_number_and_draft_revision_start_at_one() {
    assert_eq!(VersionNumber::new(1).map(VersionNumber::value), Ok(1));
    assert_eq!(
        VersionNumber::new(0),
        Err(EngineeringError::InvalidRevision)
    );
    assert_eq!(DraftRevision::INITIAL.value(), 1);
    assert_eq!(DraftRevision::new(3).map(DraftRevision::value), Ok(3));
    assert_eq!(
        DraftRevision::new(0),
        Err(EngineeringError::InvalidRevision)
    );
    assert_eq!(
        DraftRevision::INITIAL.next().map(DraftRevision::value),
        Ok(2)
    );
}

use crate::{
    catalog::VariantId,
    identity::{TenantId, UserId},
    materials::{MaterialId, UnitOfMeasure},
    resources::{MachineId, WorkCenterId},
};
use uuid::Uuid;

fn item_draft(
    material_id: MaterialId,
    quantity: &str,
    unit: UnitOfMeasure,
    loss: &str,
) -> ItemDraft {
    ItemDraft {
        material_id,
        kind: ItemKind::DirectMaterial,
        quantity: ItemQuantity::parse(quantity).unwrap_or_else(|error| panic!("{error}")),
        unit,
        planned_loss: PlannedLossPercent::parse(loss).unwrap_or_else(|error| panic!("{error}")),
    }
}

fn routing(
    sequence: i64,
    work_center_id: WorkCenterId,
    machine_id: Option<MachineId>,
) -> RoutingOperation {
    RoutingOperation::new(
        OperationSequence::new(sequence).unwrap_or_else(|error| panic!("{error}")),
        OperationName::parse("Operação").unwrap_or_else(|error| panic!("{error}")),
        work_center_id,
        machine_id,
        OperationMinutes::parse("10").unwrap_or_else(|error| panic!("{error}")),
        OperationMinutes::parse("1.5").unwrap_or_else(|error| panic!("{error}")),
    )
    .unwrap_or_else(|error| panic!("{error}"))
}

fn material() -> MaterialId {
    MaterialId(Uuid::new_v4())
}

fn center() -> WorkCenterId {
    WorkCenterId(Uuid::new_v4())
}

fn machine() -> MachineId {
    MachineId(Uuid::new_v4())
}

fn active_material(base_unit: UnitOfMeasure) -> MaterialReference {
    MaterialReference {
        active: true,
        base_unit,
        unit_allowed: true,
    }
}

fn draft_version() -> SpecificationVersion {
    SpecificationVersion::new_draft(
        SpecificationVersionId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        VariantId(Uuid::new_v4()),
        VersionNumber::new(1).unwrap_or_else(|error| panic!("{error}")),
        None,
        UserId(Uuid::new_v4()),
    )
}

/// Rascunho com um item de malha (base `m`) e uma operação no centro informado, com o
/// relatório de referências correspondente (tudo ativo).
fn filled_draft() -> (
    SpecificationVersion,
    ReferenceReport,
    MaterialId,
    WorkCenterId,
) {
    let mut version = draft_version();
    let malha = material();
    let costura = center();
    let mut references = ReferenceReport::new(false);
    references.add_material(
        malha,
        UnitOfMeasure::Meter,
        active_material(UnitOfMeasure::Meter),
    );
    references.add_work_center(costura, true);
    let draft = ContentDraft::new(
        None,
        vec![item_draft(malha, "1.25", UnitOfMeasure::Meter, "5")],
        vec![routing(10, costura, None)],
    )
    .unwrap_or_else(|error| panic!("{error}"));
    version
        .replace_content(DraftRevision::INITIAL, draft, &references)
        .unwrap_or_else(|error| panic!("{error}"));
    (version, references, malha, costura)
}

#[test]
fn item_converts_quantity_to_the_base_unit_without_rounding() {
    let malha = material();
    let item = SpecificationItem::new(
        item_draft(malha, "150", UnitOfMeasure::Centimeter, "0"),
        &active_material(UnitOfMeasure::Meter),
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(item.quantity().value(), decimal("150"));
    assert_eq!(item.unit(), UnitOfMeasure::Centimeter);
    assert_eq!(item.base_unit(), UnitOfMeasure::Meter);
    assert_eq!(item.base_quantity(), decimal("1.5"));
    assert_eq!(item.kind(), ItemKind::DirectMaterial);
    assert_eq!(item.material_id(), malha);
}

#[test]
fn item_derives_gross_requirement_from_planned_loss() {
    let item = SpecificationItem::new(
        item_draft(material(), "1.25", UnitOfMeasure::Meter, "5"),
        &active_material(UnitOfMeasure::Meter),
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(item.gross_base_quantity(), decimal("1.3125"));
    assert_eq!(item.planned_loss().value(), decimal("5"));
}

#[test]
fn item_rejects_units_not_allowed_and_conversions_beyond_six_places() {
    let not_allowed = MaterialReference {
        active: true,
        base_unit: UnitOfMeasure::Meter,
        unit_allowed: false,
    };
    assert_eq!(
        SpecificationItem::new(
            item_draft(material(), "10", UnitOfMeasure::Centimeter, "0"),
            &not_allowed
        ),
        Err(EngineeringError::UnitNotAllowed)
    );
    assert_eq!(
        SpecificationItem::new(
            item_draft(material(), "10", UnitOfMeasure::Gram, "0"),
            &active_material(UnitOfMeasure::Meter)
        ),
        Err(EngineeringError::UnitNotAllowed)
    );
    assert_eq!(
        SpecificationItem::new(
            item_draft(material(), "0.000001", UnitOfMeasure::Centimeter, "0"),
            &active_material(UnitOfMeasure::Meter)
        ),
        Err(EngineeringError::QuantityPrecision)
    );
    assert_eq!(
        SpecificationItem::new(
            item_draft(material(), "999999999999", UnitOfMeasure::Kilogram, "0"),
            &active_material(UnitOfMeasure::Gram)
        ),
        Err(EngineeringError::InvalidQuantity)
    );
}

#[test]
fn operation_rejects_both_times_zero() {
    let zero = OperationMinutes::parse("0").unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        RoutingOperation::new(
            OperationSequence::new(10).unwrap_or_else(|error| panic!("{error}")),
            OperationName::parse("Corte").unwrap_or_else(|error| panic!("{error}")),
            center(),
            None,
            zero,
            zero,
        ),
        Err(EngineeringError::InvalidMinutes)
    );
    let costura = center();
    let reta = machine();
    let operation = routing(20, costura, Some(reta));
    assert_eq!(operation.sequence().value(), 20);
    assert_eq!(operation.name().as_str(), "Operação");
    assert_eq!(operation.work_center_id(), costura);
    assert_eq!(operation.machine_id(), Some(reta));
    assert_eq!(operation.setup_minutes().value(), decimal("10"));
    assert_eq!(operation.run_minutes_per_unit().value(), decimal("1.5"));
}

#[test]
fn content_rejects_duplicates_and_too_many_entries_and_orders_operations() {
    let malha = material();
    let costura = center();
    assert_eq!(
        ContentDraft::new(
            None,
            vec![
                item_draft(malha, "1", UnitOfMeasure::Meter, "0"),
                item_draft(malha, "2", UnitOfMeasure::Meter, "0"),
            ],
            vec![],
        ),
        Err(EngineeringError::DuplicateMaterial)
    );
    assert_eq!(
        ContentDraft::new(
            None,
            vec![],
            vec![routing(10, costura, None), routing(10, center(), None)],
        ),
        Err(EngineeringError::DuplicateSequence)
    );
    let too_many_items = (0..201)
        .map(|_| item_draft(material(), "1", UnitOfMeasure::Unit, "0"))
        .collect();
    assert_eq!(
        ContentDraft::new(None, too_many_items, vec![]),
        Err(EngineeringError::TooManyEntries)
    );
    let too_many_operations = (1..=101)
        .map(|sequence| routing(sequence, costura, None))
        .collect();
    assert_eq!(
        ContentDraft::new(None, vec![], too_many_operations),
        Err(EngineeringError::TooManyEntries)
    );
    let draft = ContentDraft::new(
        None,
        vec![],
        vec![
            routing(30, costura, None),
            routing(10, costura, None),
            routing(20, costura, None),
        ],
    )
    .unwrap_or_else(|error| panic!("{error}"));
    let sequences: Vec<u16> = draft
        .operations()
        .iter()
        .map(|operation| operation.sequence().value())
        .collect();
    assert_eq!(sequences, [10, 20, 30]);
}

#[test]
fn replacing_content_keeps_item_order_and_increments_the_revision() {
    let (version, _, malha, costura) = filled_draft();
    assert_eq!(
        version.header().revision,
        DraftRevision::new(2).unwrap_or_else(|e| panic!("{e}"))
    );
    assert_eq!(version.content().items()[0].material_id(), malha);
    assert_eq!(version.content().operations()[0].work_center_id(), costura);
    assert_eq!(version.header().status, SpecificationStatus::Draft);
}

#[test]
fn replacing_content_requires_a_draft_with_the_current_revision() {
    let (mut version, references, malha, costura) = filled_draft();
    let draft = || {
        ContentDraft::new(
            None,
            vec![item_draft(malha, "2", UnitOfMeasure::Meter, "0")],
            vec![routing(10, costura, None)],
        )
        .unwrap_or_else(|error| panic!("{error}"))
    };
    assert_eq!(
        version.replace_content(DraftRevision::INITIAL, draft(), &references),
        Err(EngineeringError::StaleRevision)
    );
    let current = version.header().revision;
    version
        .approve(current, UserId(Uuid::new_v4()), &references)
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        version.replace_content(current, draft(), &references),
        Err(EngineeringError::InvalidTransition)
    );
}

#[test]
fn replacing_content_rejects_only_new_inactive_references() {
    let (mut version, mut references, malha, costura) = filled_draft();
    // Material e centro já presentes ficam inativos: continuam aceitos sem troca.
    references.add_material(
        malha,
        UnitOfMeasure::Meter,
        MaterialReference {
            active: false,
            base_unit: UnitOfMeasure::Meter,
            unit_allowed: true,
        },
    );
    references.add_work_center(costura, false);
    let revision = version.header().revision;
    let same_references = ContentDraft::new(
        None,
        vec![item_draft(malha, "3", UnitOfMeasure::Meter, "1")],
        vec![routing(20, costura, None)],
    )
    .unwrap_or_else(|error| panic!("{error}"));
    version
        .replace_content(revision, same_references, &references)
        .unwrap_or_else(|error| panic!("{error}"));

    let inactive_material = material();
    references.add_material(
        inactive_material,
        UnitOfMeasure::Unit,
        MaterialReference {
            active: false,
            base_unit: UnitOfMeasure::Unit,
            unit_allowed: true,
        },
    );
    let revision = version.header().revision;
    let new_inactive_material = ContentDraft::new(
        None,
        vec![item_draft(inactive_material, "1", UnitOfMeasure::Unit, "0")],
        vec![routing(20, costura, None)],
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        version.replace_content(revision, new_inactive_material, &references),
        Err(EngineeringError::InactiveReference)
    );

    let inactive_center = center();
    references.add_work_center(inactive_center, false);
    let new_inactive_center = ContentDraft::new(
        None,
        vec![item_draft(malha, "3", UnitOfMeasure::Meter, "1")],
        vec![routing(20, inactive_center, None)],
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        version.replace_content(revision, new_inactive_center, &references),
        Err(EngineeringError::InactiveReference)
    );

    let unknown = ContentDraft::new(
        None,
        vec![item_draft(material(), "1", UnitOfMeasure::Unit, "0")],
        vec![],
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        version.replace_content(revision, unknown, &references),
        Err(EngineeringError::ReferenceNotFound)
    );
}

#[test]
fn replacing_content_checks_machine_work_center_and_activity() {
    let (mut version, mut references, malha, costura) = filled_draft();
    let corte = center();
    references.add_work_center(corte, true);
    let overlock = machine();
    references.add_machine(
        overlock,
        MachineReference {
            active: true,
            work_center_id: corte,
        },
    );
    let revision = version.header().revision;
    let mismatch = ContentDraft::new(
        None,
        vec![item_draft(malha, "1", UnitOfMeasure::Meter, "0")],
        vec![routing(10, costura, Some(overlock))],
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        version.replace_content(revision, mismatch, &references),
        Err(EngineeringError::MachineWorkCenterMismatch)
    );
    let stopped = machine();
    references.add_machine(
        stopped,
        MachineReference {
            active: false,
            work_center_id: costura,
        },
    );
    let inactive_machine = ContentDraft::new(
        None,
        vec![item_draft(malha, "1", UnitOfMeasure::Meter, "0")],
        vec![routing(10, costura, Some(stopped))],
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        version.replace_content(revision, inactive_machine, &references),
        Err(EngineeringError::InactiveReference)
    );
}

#[test]
fn approval_requires_draft_current_revision_and_complete_content() {
    let mut empty = draft_version();
    let references = ReferenceReport::new(false);
    assert_eq!(
        empty.approve(DraftRevision::INITIAL, UserId(Uuid::new_v4()), &references),
        Err(EngineeringError::IncompleteSpecification)
    );
    let (mut version, references, _, _) = filled_draft();
    assert_eq!(
        version.approve(DraftRevision::INITIAL, UserId(Uuid::new_v4()), &references),
        Err(EngineeringError::StaleRevision)
    );
    let approver = UserId(Uuid::new_v4());
    let revision = version.header().revision;
    version
        .approve(revision, approver, &references)
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(version.header().status, SpecificationStatus::Approved);
    assert_eq!(version.header().approved_by, Some(approver));
    assert_eq!(
        version.approve(revision, approver, &references),
        Err(EngineeringError::InvalidTransition)
    );
}

#[test]
fn approval_readiness_reports_the_reference_problem() {
    let (version, references, malha, costura) = filled_draft();
    let content = version.content();
    assert_eq!(ApprovalReadiness::check(content, &references), Ok(()));

    let mut archived = references.clone();
    archived.variant_archived = true;
    assert_eq!(
        ApprovalReadiness::check(content, &archived),
        Err(EngineeringError::ArchivedVariant)
    );

    let mut inactive = references.clone();
    inactive.add_work_center(costura, false);
    assert_eq!(
        ApprovalReadiness::check(content, &inactive),
        Err(EngineeringError::InactiveReference)
    );

    let mut unit_removed = references.clone();
    unit_removed.add_material(
        malha,
        UnitOfMeasure::Meter,
        MaterialReference {
            active: true,
            base_unit: UnitOfMeasure::Meter,
            unit_allowed: false,
        },
    );
    assert_eq!(
        ApprovalReadiness::check(content, &unit_removed),
        Err(EngineeringError::UnitNotAllowed)
    );

    let mut machine_moved = references;
    let reta = machine();
    machine_moved.add_machine(
        reta,
        MachineReference {
            active: true,
            work_center_id: center(),
        },
    );
    let mut with_machine = draft_version();
    machine_moved.add_machine(
        reta,
        MachineReference {
            active: true,
            work_center_id: costura,
        },
    );
    let draft = ContentDraft::new(
        None,
        vec![item_draft(malha, "1", UnitOfMeasure::Meter, "0")],
        vec![routing(10, costura, Some(reta))],
    )
    .unwrap_or_else(|error| panic!("{error}"));
    with_machine
        .replace_content(DraftRevision::INITIAL, draft, &machine_moved)
        .unwrap_or_else(|error| panic!("{error}"));
    machine_moved.add_machine(
        reta,
        MachineReference {
            active: true,
            work_center_id: center(),
        },
    );
    assert_eq!(
        ApprovalReadiness::check(with_machine.content(), &machine_moved),
        Err(EngineeringError::MachineWorkCenterMismatch)
    );
}

#[test]
fn opening_a_draft_requires_an_active_variant_without_open_draft() {
    assert_eq!(ensure_can_open_draft(false, false), Ok(()));
    assert_eq!(
        ensure_can_open_draft(true, false),
        Err(EngineeringError::ArchivedVariant)
    );
    assert_eq!(
        ensure_can_open_draft(false, true),
        Err(EngineeringError::DraftAlreadyExists)
    );
}

fn approved_version() -> (SpecificationVersion, ReferenceReport) {
    let (mut version, references, _, _) = filled_draft();
    let revision = version.header().revision;
    version
        .approve(revision, UserId(Uuid::new_v4()), &references)
        .unwrap_or_else(|error| panic!("{error}"));
    (version, references)
}

#[test]
fn only_an_approved_version_becomes_obsolete() {
    let mut draft = draft_version();
    assert_eq!(
        draft.make_obsolete(UserId(Uuid::new_v4())),
        Err(EngineeringError::InvalidTransition)
    );
    let (mut version, _) = approved_version();
    let approved_content = version.content().clone();
    let actor = UserId(Uuid::new_v4());
    version
        .make_obsolete(actor)
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(version.header().status, SpecificationStatus::Obsolete);
    assert_eq!(version.header().obsoleted_by, Some(actor));
    assert_eq!(version.content(), &approved_content);
    assert_eq!(
        version.make_obsolete(actor),
        Err(EngineeringError::InvalidTransition)
    );
}

#[test]
fn only_drafts_are_deletable() {
    assert!(draft_version().is_deletable());
    let (mut version, _) = approved_version();
    assert!(!version.is_deletable());
    version
        .make_obsolete(UserId(Uuid::new_v4()))
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(!version.is_deletable());
}

#[test]
fn deriving_a_version_copies_items_and_operations_as_revision_or_copy() {
    let (source, _) = approved_version();
    let author = UserId(Uuid::new_v4());
    let number = VersionNumber::new(2).unwrap_or_else(|error| panic!("{error}"));
    let revision = SpecificationVersion::derive_from(
        &source,
        SpecificationVersionId(Uuid::new_v4()),
        source.header().variant_id,
        number,
        None,
        author,
    );
    assert_eq!(revision.header().origin, VersionOrigin::Revision);
    assert_eq!(revision.header().source_version_id, Some(source.id()));
    assert_eq!(revision.header().status, SpecificationStatus::Draft);
    assert_eq!(revision.header().revision, DraftRevision::INITIAL);
    assert_eq!(revision.header().number, number);
    assert_eq!(revision.header().created_by, author);
    assert_eq!(revision.header().approved_by, None);
    assert_eq!(revision.content().items(), source.content().items());
    assert_eq!(
        revision.content().operations(),
        source.content().operations()
    );

    let other_variant = VariantId(Uuid::new_v4());
    let notes = VersionNotes::parse(Some("Cópia para G")).unwrap_or_else(|error| panic!("{error}"));
    let copy = SpecificationVersion::derive_from(
        &source,
        SpecificationVersionId(Uuid::new_v4()),
        other_variant,
        VersionNumber::new(1).unwrap_or_else(|error| panic!("{error}")),
        notes.clone(),
        author,
    );
    assert_eq!(copy.header().origin, VersionOrigin::Copy);
    assert_eq!(copy.header().variant_id, other_variant);
    assert_eq!(copy.header().tenant_id, source.header().tenant_id);
    assert_eq!(copy.content().notes(), notes.as_ref());
    assert_eq!(copy.content().items(), source.content().items());
}
