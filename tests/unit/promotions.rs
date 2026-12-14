use super::{Coupon, CouponDiscount, CouponError, CouponStatus};
use crate::identity::TenantId;
use rust_decimal::Decimal;
use uuid::Uuid;

#[test]
fn coupon_normalizes_code_and_accepts_explicit_discount_and_limits() {
    let coupon = Coupon::new(
        Uuid::new_v4(),
        TenantId(Uuid::new_v4()),
        "  verao-15 ",
        CouponDiscount::percentage(Decimal::new(15, 0))
            .unwrap_or_else(|error| panic!("percentage should be valid: {error}")),
        Some(1_767_225_600),
        Some(1_769_904_000),
        Some(100),
        Some(1),
        10,
        CouponStatus::Active,
    )
    .unwrap_or_else(|error| panic!("coupon should be valid: {error}"));

    assert_eq!(coupon.code(), "VERAO-15");
    assert_eq!(coupon.usage_limit(), Some(100));
    assert_eq!(coupon.per_customer_limit(), Some(1));
    assert_eq!(coupon.priority(), 10);
    assert_eq!(coupon.status(), CouponStatus::Active);
}

#[test]
fn coupon_rejects_ambiguous_codes_invalid_dates_and_nonpositive_limits() {
    let coupon = Coupon::new(
        Uuid::new_v4(),
        TenantId(Uuid::new_v4()),
        "bad code",
        CouponDiscount::percentage(Decimal::new(10, 0))
            .unwrap_or_else(|error| panic!("percentage should be valid: {error}")),
        Some(1_769_904_000),
        Some(1_767_225_600),
        Some(0),
        None,
        0,
        CouponStatus::Draft,
    );

    assert_eq!(coupon, Err(CouponError::Validation));
}

#[test]
fn coupon_discounts_require_positive_values_and_percentage_at_most_one_hundred() {
    assert_eq!(
        CouponDiscount::percentage(Decimal::ZERO),
        Err(CouponError::Validation)
    );
    assert_eq!(
        CouponDiscount::percentage(Decimal::new(101, 0)),
        Err(CouponError::Validation)
    );
    assert_eq!(
        CouponDiscount::fixed_brl(Decimal::new(-1, 0)),
        Err(CouponError::Validation)
    );
    assert!(CouponDiscount::fixed_brl(Decimal::new(1234, 2)).is_ok());
}

#[test]
fn coupon_rejects_limits_beyond_database_range_and_unsupported_timestamps() {
    let coupon = Coupon::new(
        Uuid::new_v4(),
        TenantId(Uuid::new_v4()),
        "LIMIT",
        CouponDiscount::percentage(Decimal::new(10, 0))
            .unwrap_or_else(|error| panic!("percentage should be valid: {error}")),
        Some(i64::MAX),
        None,
        Some(u32::MAX),
        None,
        0,
        CouponStatus::Draft,
    );

    assert_eq!(coupon, Err(CouponError::Validation));
}
