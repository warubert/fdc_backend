use super::*;
use crate::identity::TenantId;
use rust_decimal::Decimal;
use uuid::Uuid;

fn category(tenant_id: TenantId) -> MaterialCategory {
    MaterialCategory::new(MaterialCategoryId(Uuid::new_v4()), tenant_id, "Tecidos")
        .unwrap_or_else(|error| panic!("valid category should be created: {error}"))
}

#[test]
fn categories_are_trimmed_and_reject_empty_names() {
    let category = category(TenantId(Uuid::new_v4()));

    assert_eq!(category.name(), "Tecidos");
    assert!(
        MaterialCategory::new(
            MaterialCategoryId(Uuid::new_v4()),
            TenantId(Uuid::new_v4()),
            "  ",
        )
        .is_err()
    );
}

#[test]
fn material_requires_a_category_from_the_same_tenant_and_a_named_base_unit() {
    let tenant_id = TenantId(Uuid::new_v4());
    let category = category(tenant_id);
    let material = Material::new(
        MaterialId(Uuid::new_v4()),
        tenant_id,
        "  Linho  ".to_owned(),
        &category,
        UnitOfMeasure::Meter,
    )
    .unwrap_or_else(|error| panic!("valid material should be created: {error}"));

    assert_eq!(material.name(), "Linho");
    assert_eq!(material.base_unit(), UnitOfMeasure::Meter);
    assert_eq!(
        Material::new(
            MaterialId(Uuid::new_v4()),
            TenantId(Uuid::new_v4()),
            "Linho".to_owned(),
            &category,
            UnitOfMeasure::Meter,
        ),
        Err(MaterialsError::CrossTenantReference)
    );
}

#[test]
fn conversion_is_allowed_only_for_units_with_the_same_dimension() {
    let tenant_id = TenantId(Uuid::new_v4());
    let category = category(tenant_id);
    let mut material = Material::new(
        MaterialId(Uuid::new_v4()),
        tenant_id,
        "Linho".to_owned(),
        &category,
        UnitOfMeasure::Meter,
    )
    .unwrap_or_else(|error| panic!("valid material should be created: {error}"));

    let conversion = material
        .allow_conversion(UnitOfMeasure::Centimeter)
        .unwrap_or_else(|error| panic!("compatible unit should be allowed: {error}"));

    assert_eq!(
        conversion.convert(Decimal::from(125)),
        Ok(Decimal::new(125, 2))
    );
    assert_eq!(
        material.allow_conversion(UnitOfMeasure::Kilogram),
        Err(MaterialsError::IncompatibleUnits)
    );
    assert_eq!(
        material.convert_to_base(Decimal::ONE, UnitOfMeasure::Kilogram),
        Err(MaterialsError::ConversionNotAllowed)
    );
}

#[test]
fn conversion_rejects_more_than_six_decimal_places_instead_of_rounding() {
    let tenant_id = TenantId(Uuid::new_v4());
    let category = category(tenant_id);
    let mut material = Material::new(
        MaterialId(Uuid::new_v4()),
        tenant_id,
        "Linho".to_owned(),
        &category,
        UnitOfMeasure::Meter,
    )
    .unwrap_or_else(|error| panic!("valid material should be created: {error}"));
    material
        .allow_conversion(UnitOfMeasure::Centimeter)
        .unwrap_or_else(|error| panic!("compatible unit should be allowed: {error}"));

    assert_eq!(
        material.convert_to_base(Decimal::new(1, 6), UnitOfMeasure::Centimeter),
        Err(MaterialsError::Precision)
    );
    assert_eq!(
        material.convert_to_base(Decimal::new(1, 7), UnitOfMeasure::Meter),
        Err(MaterialsError::Precision)
    );
    assert_eq!(
        material.convert_to_base(Decimal::new(10_000_000, 7), UnitOfMeasure::Meter),
        Err(MaterialsError::Precision)
    );
}

#[test]
fn conversion_ignores_trailing_zero_scale_without_rounding_value() {
    let tenant_id = TenantId(Uuid::new_v4());
    let category = category(tenant_id);
    let mut material = Material::new(
        MaterialId(Uuid::new_v4()),
        tenant_id,
        "Linho".to_owned(),
        &category,
        UnitOfMeasure::Meter,
    )
    .unwrap_or_else(|error| panic!("valid material should be created: {error}"));
    material
        .allow_conversion(UnitOfMeasure::Centimeter)
        .unwrap_or_else(|error| panic!("compatible unit should be allowed: {error}"));

    assert_eq!(
        material.convert_to_base(Decimal::new(1_000_000, 6), UnitOfMeasure::Centimeter),
        Ok(Decimal::new(1, 2))
    );
}

#[test]
fn material_can_be_deactivated_and_reactivated() {
    let tenant_id = TenantId(Uuid::new_v4());
    let category = category(tenant_id);
    let mut material = Material::new(
        MaterialId(Uuid::new_v4()),
        tenant_id,
        "Linho".to_owned(),
        &category,
        UnitOfMeasure::Meter,
    )
    .unwrap_or_else(|error| panic!("valid material should be created: {error}"));

    material.deactivate();
    assert_eq!(material.status(), MaterialStatus::Inactive);
    material.activate();
    assert_eq!(material.status(), MaterialStatus::Active);
}

// --- Custo unitário do material (ADR-027) ---

#[test]
fn unit_cost_accepts_non_negative_values_with_up_to_six_places() {
    for value in ["0", "12.5", "12.345678"] {
        let cost = MaterialUnitCost::new(dec(value))
            .unwrap_or_else(|error| panic!("{value} must be valid: {error}"));
        assert_eq!(cost.amount(), dec(value).normalize());
    }
    for value in ["-0.01", "1.1234567"] {
        assert_eq!(
            MaterialUnitCost::new(dec(value)),
            Err(MaterialsError::Validation),
            "{value}"
        );
    }
}

#[test]
fn unit_cost_from_a_receipt_divides_the_acquisition_value_by_the_base_quantity() {
    let cost = MaterialUnitCost::from_acquisition(dec("27.00"), dec("3"))
        .unwrap_or_else(|error| panic!("valid acquisition: {error}"));
    assert_eq!(cost.amount(), dec("9"));
    // 10,00 por 3 unidades: 3,333333 com 6 casas, metade para o par.
    let rounded = MaterialUnitCost::from_acquisition(dec("10.00"), dec("3"))
        .unwrap_or_else(|error| panic!("valid acquisition: {error}"));
    assert_eq!(rounded.amount(), dec("3.333333"));
    let half = MaterialUnitCost::from_acquisition(dec("0.0000025"), dec("1"))
        .unwrap_or_else(|error| panic!("valid acquisition: {error}"));
    assert_eq!(half.amount(), dec("0.000002"));
    for (value, quantity) in [("10", "0"), ("10", "-1"), ("-1", "1")] {
        assert_eq!(
            MaterialUnitCost::from_acquisition(dec(value), dec(quantity)),
            Err(MaterialsError::Validation),
            "{value} / {quantity}"
        );
    }
}

fn dec(value: &str) -> Decimal {
    Decimal::from_str_exact(value).unwrap_or_else(|error| panic!("valid decimal {value}: {error}"))
}
