use super::*;
use crate::{
    identity::TenantId,
    materials::{Material, MaterialCategory, MaterialCategoryId, MaterialId, UnitOfMeasure},
};
use rust_decimal::Decimal;
use uuid::Uuid;

fn material(base_unit: UnitOfMeasure) -> Material {
    let tenant_id = TenantId(Uuid::new_v4());
    let category = MaterialCategory::new(MaterialCategoryId(Uuid::new_v4()), tenant_id, "Insumos")
        .unwrap_or_else(|error| panic!("valid category should be created: {error}"));
    Material::new(
        MaterialId(Uuid::new_v4()),
        tenant_id,
        "Tecido".to_owned(),
        &category,
        base_unit,
    )
    .unwrap_or_else(|error| panic!("valid material should be created: {error}"))
}

#[test]
fn material_stock_movement_converts_allowed_input_to_base_unit() {
    let mut material = material(UnitOfMeasure::Gram);
    material
        .allow_conversion(UnitOfMeasure::Kilogram)
        .unwrap_or_else(|error| panic!("compatible unit should be allowed: {error}"));
    let movement = MaterialStockMovement::new(
        MaterialStockMovementType::Inbound,
        Decimal::from(2),
        UnitOfMeasure::Kilogram,
        &material,
        MaterialStockMovementReason::OpeningStock,
        None,
    )
    .unwrap_or_else(|error| panic!("valid movement should be created: {error}"));

    assert_eq!(movement.quantity_delta(), Decimal::from(2000));
    assert_eq!(movement.input_unit(), UnitOfMeasure::Kilogram);
    assert_eq!(movement.base_unit(), UnitOfMeasure::Gram);
}

#[test]
fn material_stock_rejects_unconfigured_or_incompatible_units() {
    let material = material(UnitOfMeasure::Gram);

    assert!(
        MaterialStockMovement::new(
            MaterialStockMovementType::Inbound,
            Decimal::ONE,
            UnitOfMeasure::Kilogram,
            &material,
            MaterialStockMovementReason::OpeningStock,
            None,
        )
        .is_err()
    );
    assert!(
        MaterialStockMovement::new(
            MaterialStockMovementType::Inbound,
            Decimal::ONE,
            UnitOfMeasure::Meter,
            &material,
            MaterialStockMovementReason::OpeningStock,
            None,
        )
        .is_err()
    );
}

#[test]
fn material_stock_rejects_negative_balance_without_mutating_previous_balance() {
    let material = material(UnitOfMeasure::Gram);
    let balance = MaterialStockBalance::new(Decimal::ONE)
        .unwrap_or_else(|error| panic!("nonnegative balance should be valid: {error}"));
    let movement = MaterialStockMovement::new(
        MaterialStockMovementType::Outbound,
        Decimal::from(2),
        UnitOfMeasure::Gram,
        &material,
        MaterialStockMovementReason::Loss,
        None,
    )
    .unwrap_or_else(|error| panic!("valid movement should be created: {error}"));

    assert_eq!(
        balance.apply(&movement),
        Err(MaterialStockError::InsufficientStock)
    );
    assert_eq!(balance.quantity(), Decimal::ONE);
}

#[test]
fn material_stock_movement_rejects_invalid_signs_and_excess_precision() {
    let material = material(UnitOfMeasure::Gram);
    for (movement_type, quantity) in [
        (MaterialStockMovementType::Inbound, Decimal::ZERO),
        (MaterialStockMovementType::Inbound, Decimal::NEGATIVE_ONE),
        (MaterialStockMovementType::Outbound, Decimal::ZERO),
        (MaterialStockMovementType::Adjustment, Decimal::ZERO),
        (MaterialStockMovementType::Inbound, Decimal::new(1, 7)),
    ] {
        assert!(
            MaterialStockMovement::new(
                movement_type,
                quantity,
                UnitOfMeasure::Gram,
                &material,
                MaterialStockMovementReason::InventoryCount,
                None,
            )
            .is_err()
        );
    }
}

#[test]
fn material_stock_other_reason_requires_a_note() {
    let material = material(UnitOfMeasure::Gram);

    assert_eq!(
        MaterialStockMovement::new(
            MaterialStockMovementType::Inbound,
            Decimal::ONE,
            UnitOfMeasure::Gram,
            &material,
            MaterialStockMovementReason::Other,
            Some("  "),
        ),
        Err(MaterialStockError::Validation)
    );
    let movement = MaterialStockMovement::new(
        MaterialStockMovementType::Inbound,
        Decimal::ONE,
        UnitOfMeasure::Gram,
        &material,
        MaterialStockMovementReason::Other,
        Some("  Ajuste especial  "),
    )
    .unwrap_or_else(|error| panic!("other reason with note should be valid: {error}"));

    assert_eq!(movement.note(), Some("Ajuste especial"));
}

#[test]
fn purchase_receipt_has_a_distinct_auditable_reason() {
    let material = material(UnitOfMeasure::Unit);
    let movement = MaterialStockMovement::new(
        MaterialStockMovementType::Inbound,
        Decimal::ONE,
        UnitOfMeasure::Unit,
        &material,
        MaterialStockMovementReason::PurchaseReceipt,
        Some("Purchase order receipt"),
    )
    .unwrap_or_else(|error| panic!("purchase receipt should be valid: {error}"));

    assert_eq!(movement.reason().key(), "purchase_receipt");
    assert_eq!(movement.note(), Some("Purchase order receipt"));
}

#[test]
fn material_stock_movement_carries_optional_entry_cost_only_on_entries() {
    use crate::inventory::valuation::EntryCost;

    let material = material(UnitOfMeasure::Meter);
    let movement = |movement_type, quantity: i64| {
        MaterialStockMovement::new(
            movement_type,
            Decimal::from(quantity),
            UnitOfMeasure::Meter,
            &material,
            MaterialStockMovementReason::InventoryCount,
            None,
        )
        .unwrap_or_else(|error| panic!("valid movement should be created: {error}"))
    };
    let cost = EntryCost::UnitCost(Decimal::new(2000, 2));

    let inbound = movement(MaterialStockMovementType::Inbound, 3);
    assert_eq!(inbound.entry_cost(), None);
    let inbound = inbound
        .with_entry_cost(cost)
        .unwrap_or_else(|error| panic!("entry cost should be accepted: {error}"));
    assert_eq!(inbound.entry_cost(), Some(cost));
    assert!(
        movement(MaterialStockMovementType::Adjustment, 2)
            .with_entry_cost(cost)
            .is_ok()
    );
    assert_eq!(
        movement(MaterialStockMovementType::Outbound, 3)
            .with_entry_cost(cost)
            .err(),
        Some(MaterialStockError::Validation)
    );
    assert_eq!(
        movement(MaterialStockMovementType::Adjustment, -2)
            .with_entry_cost(cost)
            .err(),
        Some(MaterialStockError::Validation)
    );
}

// --- Motivos e movimentos de produção (Ciclo 21, research R4) ---

#[test]
fn production_reasons_have_their_own_keys() {
    assert_eq!(
        MaterialStockMovementReason::ProductionConsumption.key(),
        "production_consumption"
    );
    assert_eq!(
        MaterialStockMovementReason::ProductionLoss.key(),
        "production_loss"
    );
    assert_eq!(
        MaterialStockMovementReason::ProductionReturn.key(),
        "production_return"
    );
}

#[test]
fn production_movement_keeps_the_informed_unit_and_the_base_quantity() {
    let outbound = MaterialStockMovement::production(
        MaterialStockMovementType::Outbound,
        Decimal::new(15, 1),
        Decimal::from(150),
        UnitOfMeasure::Centimeter,
        UnitOfMeasure::Meter,
        MaterialStockMovementReason::ProductionConsumption,
    )
    .unwrap_or_else(|error| panic!("valid production movement: {error}"));
    assert_eq!(outbound.quantity_delta(), Decimal::new(-15, 1));
    assert_eq!(outbound.input_quantity(), Decimal::from(-150));
    assert_eq!(outbound.input_unit(), UnitOfMeasure::Centimeter);
    assert_eq!(outbound.base_unit(), UnitOfMeasure::Meter);
    assert_eq!(outbound.note(), None);

    let inbound = MaterialStockMovement::production(
        MaterialStockMovementType::Inbound,
        Decimal::from(2),
        Decimal::from(2),
        UnitOfMeasure::Meter,
        UnitOfMeasure::Meter,
        MaterialStockMovementReason::ProductionReturn,
    )
    .unwrap_or_else(|error| panic!("valid production return: {error}"));
    assert_eq!(inbound.quantity_delta(), Decimal::from(2));
}

#[test]
fn production_movement_accepts_only_production_reasons_and_positive_quantities() {
    let movement = |movement_type, base: i64, reason| {
        MaterialStockMovement::production(
            movement_type,
            Decimal::from(base),
            Decimal::from(base),
            UnitOfMeasure::Meter,
            UnitOfMeasure::Meter,
            reason,
        )
    };
    for (movement_type, base, reason) in [
        (
            MaterialStockMovementType::Outbound,
            1,
            MaterialStockMovementReason::Loss,
        ),
        (
            MaterialStockMovementType::Outbound,
            0,
            MaterialStockMovementReason::ProductionLoss,
        ),
        (
            MaterialStockMovementType::Adjustment,
            1,
            MaterialStockMovementReason::ProductionConsumption,
        ),
        (
            MaterialStockMovementType::Inbound,
            1,
            MaterialStockMovementReason::ProductionConsumption,
        ),
        (
            MaterialStockMovementType::Outbound,
            1,
            MaterialStockMovementReason::ProductionReturn,
        ),
    ] {
        assert_eq!(
            movement(movement_type, base, reason),
            Err(MaterialStockError::Validation),
            "{movement_type:?} {base} {reason:?}"
        );
    }
}
