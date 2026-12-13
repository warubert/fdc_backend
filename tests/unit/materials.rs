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
