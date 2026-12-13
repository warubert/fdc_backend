use super::*;
use crate::catalog::VariantId;
use rust_decimal::Decimal;
use uuid::Uuid;

#[test]
fn brl_price_rejects_more_than_two_decimal_places_without_rounding() {
    let price = ProductPrice::new(
        VariantId(Uuid::new_v4()),
        Decimal::new(12345, 3),
        Currency::Brl,
    );

    assert_eq!(price, Err(PriceError::UnsupportedScale));
}

#[test]
fn brl_price_accepts_exact_nonnegative_amounts() {
    let price = ProductPrice::new(
        VariantId(Uuid::new_v4()),
        Decimal::new(1234, 2),
        Currency::Brl,
    )
    .unwrap_or_else(|error| panic!("valid BRL price should be created: {error}"));
    let zero_price = ProductPrice::new(VariantId(Uuid::new_v4()), Decimal::ZERO, Currency::Brl);

    assert_eq!(price.amount(), Decimal::new(1234, 2));
    assert_eq!(price.currency(), Currency::Brl);
    assert!(matches!(zero_price, Ok(value) if value.amount().is_zero()));
}

#[test]
fn brl_price_rejects_negative_amount() {
    let price = ProductPrice::new(
        VariantId(Uuid::new_v4()),
        Decimal::new(-1, 0),
        Currency::Brl,
    );

    assert_eq!(price, Err(PriceError::NegativeAmount));
}
