use super::{
    Coupon, CouponDiscount, CouponError, CouponStatus, NotApplicableReason, RedemptionKey,
    normalize_code,
};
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

fn money(cents: i64) -> Decimal {
    Decimal::new(cents, 2)
}

fn coupon(
    status: CouponStatus,
    starts_at: Option<i64>,
    expires_at: Option<i64>,
    usage_limit: Option<u32>,
    per_customer_limit: Option<u32>,
) -> Coupon {
    Coupon::new(
        Uuid::new_v4(),
        TenantId(Uuid::new_v4()),
        "OFF",
        CouponDiscount::Percentage(Decimal::TEN),
        starts_at,
        expires_at,
        usage_limit,
        per_customer_limit,
        0,
        status,
    )
    .unwrap_or_else(|error| panic!("coupon should be valid: {error}"))
}

#[test]
fn codes_are_normalized_like_the_registration() {
    assert_eq!(normalize_code("  verao-15_ "), Some("VERAO-15_".to_owned()));
    assert_eq!(normalize_code(&"a".repeat(64)), Some("A".repeat(64)));
    for invalid in ["", "   ", "bad code", "ção", "A%", &"a".repeat(65)] {
        assert_eq!(normalize_code(invalid), None, "{invalid:?}");
    }
}

#[test]
fn discount_amount_rounds_half_up_and_never_exceeds_the_subtotal() {
    let percentage = |cents| CouponDiscount::Percentage(money(cents));
    for (discount, subtotal, expected) in [
        (percentage(1000), money(11980), money(1198)),
        (percentage(1500), money(10), money(2)),
        (percentage(3333), money(10000), money(3333)),
        (percentage(10000), money(11980), money(11980)),
        (
            CouponDiscount::FixedBrl(money(5000)),
            money(3000),
            money(3000),
        ),
        (
            CouponDiscount::FixedBrl(money(500)),
            money(3000),
            money(500),
        ),
        (percentage(1000), money(0), money(0)),
    ] {
        let amount = discount.amount_for(subtotal);
        assert_eq!(amount, expected, "{discount:?} over {subtotal}");
        assert_eq!(amount.scale(), 2, "{discount:?} over {subtotal}");
    }
    assert_eq!(
        CouponDiscount::FixedBrl(Decimal::ONE)
            .amount_for(Decimal::new(500, 0))
            .to_string(),
        "1.00"
    );
}

#[test]
fn applicability_checks_status_validity_window_and_limits() {
    use CouponStatus::{Active, Archived, Draft, Inactive};
    use NotApplicableReason as Reason;

    for status in [Draft, Inactive, Archived] {
        assert_eq!(
            coupon(status, None, None, None, None).applicability(100, 0, None),
            Err(Reason::Status)
        );
    }
    let windowed = coupon(Active, Some(100), Some(200), None, None);
    assert_eq!(windowed.applicability(99, 0, None), Err(Reason::NotStarted));
    assert_eq!(windowed.applicability(100, 0, None), Ok(()));
    assert_eq!(windowed.applicability(199, 0, None), Ok(()));
    assert_eq!(windowed.applicability(200, 0, None), Err(Reason::Expired));

    let limited = coupon(Active, None, None, Some(2), None);
    assert_eq!(limited.applicability(0, 1, None), Ok(()));
    assert_eq!(
        limited.applicability(0, 2, None),
        Err(Reason::UsageLimitReached)
    );

    let personal = coupon(Active, None, None, None, Some(2));
    assert_eq!(
        personal.applicability(0, 0, None),
        Err(Reason::RequiresCustomer)
    );
    assert_eq!(personal.applicability(0, 5, Some(1)), Ok(()));
    assert_eq!(
        personal.applicability(0, 5, Some(2)),
        Err(Reason::CustomerLimitReached)
    );
}

#[test]
fn redemption_keys_are_bounded_url_safe_tokens() {
    for valid in ["a", "order-1_X", &"k".repeat(128)] {
        assert!(RedemptionKey::parse(valid).is_some(), "{valid}");
    }
    for invalid in ["", " a", "a b", "á", "a/b", &"k".repeat(129)] {
        assert!(RedemptionKey::parse(invalid).is_none(), "{invalid:?}");
    }
}
