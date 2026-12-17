use super::{StockBalance, StockMovement, StockMovementReason, StockMovementType};

#[test]
fn inbound_and_outbound_movements_use_positive_quantities_and_signed_deltas() {
    let inbound = StockMovement::new(
        StockMovementType::Inbound,
        5,
        StockMovementReason::OpeningStock,
        None,
    )
    .unwrap_or_else(|error| panic!("valid inbound movement should be created: {error}"));
    let outbound = StockMovement::new(
        StockMovementType::Outbound,
        3,
        StockMovementReason::InternalUse,
        None,
    )
    .unwrap_or_else(|error| panic!("valid outbound movement should be created: {error}"));

    assert_eq!(inbound.quantity_delta(), 5);
    assert_eq!(outbound.quantity_delta(), -3);
}

#[test]
fn adjustment_accepts_a_nonzero_signed_delta() {
    let adjustment = StockMovement::new(
        StockMovementType::Adjustment,
        -2,
        StockMovementReason::InventoryCount,
        None,
    )
    .unwrap_or_else(|error| panic!("valid adjustment should be created: {error}"));

    assert_eq!(adjustment.quantity_delta(), -2);
}

#[test]
fn movement_rejects_zero_or_wrong_sign_quantity() {
    for (movement_type, quantity) in [
        (StockMovementType::Inbound, 0),
        (StockMovementType::Inbound, -1),
        (StockMovementType::Outbound, 0),
        (StockMovementType::Outbound, -1),
        (StockMovementType::Adjustment, 0),
    ] {
        assert!(
            StockMovement::new(
                movement_type,
                quantity,
                StockMovementReason::InventoryCount,
                None,
            )
            .is_err()
        );
    }
}

#[test]
fn other_reason_requires_a_note_and_notes_are_normalized() {
    assert!(
        StockMovement::new(
            StockMovementType::Inbound,
            1,
            StockMovementReason::Other,
            Some("  "),
        )
        .is_err()
    );

    let movement = StockMovement::new(
        StockMovementType::Inbound,
        1,
        StockMovementReason::Other,
        Some("  Conferência complementar  "),
    )
    .unwrap_or_else(|error| panic!("other reason with note should be valid: {error}"));

    assert_eq!(movement.note(), Some("Conferência complementar"));
}

#[test]
fn balance_rejects_a_movement_that_would_make_stock_negative() {
    let balance = StockBalance::new(2)
        .unwrap_or_else(|error| panic!("nonnegative balance should be valid: {error}"));
    let outbound = StockMovement::new(
        StockMovementType::Outbound,
        3,
        StockMovementReason::Loss,
        None,
    )
    .unwrap_or_else(|error| panic!("valid outbound movement should be created: {error}"));

    assert!(balance.apply(&outbound).is_err());
    assert_eq!(balance.quantity(), 2);
}

#[test]
fn balance_applies_adjustments_without_mutating_the_original() {
    let balance = StockBalance::new(4)
        .unwrap_or_else(|error| panic!("nonnegative balance should be valid: {error}"));
    let adjustment = StockMovement::new(
        StockMovementType::Adjustment,
        3,
        StockMovementReason::InventoryCount,
        None,
    )
    .unwrap_or_else(|error| panic!("valid adjustment should be created: {error}"));

    let updated = balance
        .apply(&adjustment)
        .unwrap_or_else(|error| panic!("valid adjustment should update balance: {error}"));

    assert_eq!(balance.quantity(), 4);
    assert_eq!(updated.quantity(), 7);
}

#[test]
fn stock_movement_carries_optional_entry_cost_only_on_entries() {
    use crate::inventory::valuation::EntryCost;

    let movement = |movement_type, quantity| {
        StockMovement::new(movement_type, quantity, StockMovementReason::Return, None)
            .unwrap_or_else(|error| panic!("valid movement should be created: {error}"))
    };
    let cost = EntryCost::UnitCost(rust_decimal::Decimal::new(1500, 2));

    let inbound = movement(StockMovementType::Inbound, 2);
    assert_eq!(inbound.entry_cost(), None);
    let inbound = inbound
        .with_entry_cost(cost)
        .unwrap_or_else(|error| panic!("entry cost should be accepted: {error}"));
    assert_eq!(inbound.entry_cost(), Some(cost));
    assert!(
        movement(StockMovementType::Adjustment, 1)
            .with_entry_cost(cost)
            .is_ok()
    );
    assert_eq!(
        movement(StockMovementType::Outbound, 1)
            .with_entry_cost(cost)
            .err(),
        Some(super::InventoryError::Validation)
    );
    assert_eq!(
        movement(StockMovementType::Adjustment, -1)
            .with_entry_cost(cost)
            .err(),
        Some(super::InventoryError::Validation)
    );
}

#[test]
fn production_output_reasons_have_contract_keys() {
    assert_eq!(
        StockMovementReason::ProductionOutput.key(),
        "production_output"
    );
    assert_eq!(
        StockMovementReason::ProductionOutputReversal.key(),
        "production_output_reversal"
    );
    assert!(
        StockMovement::new(
            StockMovementType::Inbound,
            5,
            StockMovementReason::ProductionOutput,
            None
        )
        .is_ok()
    );
}
