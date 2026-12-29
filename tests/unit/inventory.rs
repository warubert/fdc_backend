use super::{InventoryError, StockBalance, StockMovement, StockMovementReason, StockMovementType};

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
fn setting_the_stock_to_a_desired_quantity_yields_an_inventory_count_adjustment() {
    let balance = StockBalance::new(20).unwrap_or_else(|error| panic!("valid balance: {error}"));

    let up = balance
        .adjustment_to(25, Some("  contagem  "))
        .unwrap_or_else(|error| panic!("valid target: {error}"))
        .unwrap_or_else(|| panic!("a different target needs a movement"));
    assert_eq!(up.movement_type(), StockMovementType::Adjustment);
    assert_eq!(up.reason(), StockMovementReason::InventoryCount);
    assert_eq!(up.quantity_delta(), 5);
    assert_eq!(up.note(), Some("contagem"));

    let down = balance
        .adjustment_to(0, None)
        .unwrap_or_else(|error| panic!("zero is a valid target: {error}"))
        .unwrap_or_else(|| panic!("a different target needs a movement"));
    assert_eq!(down.quantity_delta(), -20);
    assert_eq!(balance.apply(&down).map(StockBalance::quantity), Ok(0));

    assert_eq!(balance.adjustment_to(20, None), Ok(None));
    assert_eq!(
        balance.adjustment_to(-1, None),
        Err(InventoryError::Validation)
    );
    assert_eq!(
        balance.adjustment_to(21, Some(&"x".repeat(501))),
        Err(InventoryError::Validation)
    );
}

/// Ciclo 8 (ADR-035): venda é só saída.
#[test]
fn a_sale_is_only_outbound() {
    let sale = StockMovement::new(
        StockMovementType::Outbound,
        2,
        StockMovementReason::Sale,
        None,
    )
    .unwrap_or_else(|error| panic!("outbound sale: {error}"));
    assert_eq!(sale.quantity_delta(), -2);
    assert_eq!(StockMovementReason::Sale.key(), "sale");
    for movement_type in [StockMovementType::Inbound, StockMovementType::Adjustment] {
        assert_eq!(
            StockMovement::new(movement_type, 1, StockMovementReason::Sale, None),
            Err(InventoryError::Validation)
        );
    }
}
