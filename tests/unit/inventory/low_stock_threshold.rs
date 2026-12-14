use super::{InventoryError, StockItemKind, StockThreshold};
use rust_decimal::Decimal;

#[test]
fn low_stock_threshold_accepts_zero_and_exact_quantities_for_each_stock_kind() {
    assert_eq!(
        StockThreshold::new(Decimal::ZERO, StockItemKind::Variant),
        Ok(StockThreshold::new(Decimal::ZERO, StockItemKind::Variant)
            .unwrap_or_else(|error| panic!("zero threshold should be valid: {error}")))
    );
    assert!(StockThreshold::new(Decimal::new(125, 2), StockItemKind::Material).is_ok());
}

#[test]
fn low_stock_threshold_rejects_negative_or_fractional_finished_goods() {
    assert_eq!(
        StockThreshold::new(Decimal::new(-1, 0), StockItemKind::Variant),
        Err(InventoryError::Validation)
    );
    assert_eq!(
        StockThreshold::new(Decimal::new(15, 1), StockItemKind::Variant),
        Err(InventoryError::Validation)
    );
}

#[test]
fn low_stock_threshold_rejects_material_precision_above_six_places() {
    assert_eq!(
        StockThreshold::new(Decimal::new(1, 7), StockItemKind::Material),
        Err(InventoryError::Validation)
    );
}

#[test]
fn low_stock_threshold_rejects_finished_goods_values_outside_storage_range() {
    assert_eq!(
        StockThreshold::new(
            Decimal::from(i64::MAX) + Decimal::ONE,
            StockItemKind::Variant
        ),
        Err(InventoryError::Validation)
    );
}
