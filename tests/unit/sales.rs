use super::{
    CartLine, CartSummary, CartToken, CouponState, LineState, MAX_CART_LINES, MAX_LINE_QUANTITY,
    PurchasableVariant, Quantity, SalesError, allocate_discount, cart_fingerprint_input,
    merge_lines, price_cart, quantity_after_add,
};
use rust_decimal::Decimal;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

fn money(cents: i64) -> Decimal {
    Decimal::new(cents, 2)
}

fn quantity(value: u32) -> Quantity {
    Quantity::new(value).unwrap_or_else(|error| panic!("quantity should be valid: {error}"))
}

fn line(number: u128, units: u32) -> CartLine {
    CartLine {
        product_id: Uuid::from_u128(number + 1_000),
        variant_id: Uuid::from_u128(number),
        quantity: quantity(units),
    }
}

fn variant(line: &CartLine, price: Decimal) -> (Uuid, PurchasableVariant) {
    (
        line.variant_id,
        PurchasableVariant {
            product_id: line.product_id,
            product_name: "Camiseta".to_owned(),
            product_slug: "camiseta".to_owned(),
            variant_name: "P".to_owned(),
            sku: "CAM-P".to_owned(),
            options: Vec::new(),
            unit_price: price,
            requires_height: true,
        },
    )
}

#[test]
fn tokens_are_64_hex_characters_and_never_printed() {
    let lower = "ab".repeat(32);
    let token = CartToken::parse(&lower.to_ascii_uppercase())
        .unwrap_or_else(|| panic!("token should parse"));
    assert_eq!(token.expose(), lower);
    assert!(!format!("{token:?}").contains(&lower));
    for invalid in [
        "a".repeat(63),
        "a".repeat(65),
        "g".repeat(64),
        String::new(),
    ] {
        assert!(CartToken::parse(&invalid).is_none(), "{invalid}");
    }
}

#[test]
fn quantities_and_lines_are_bounded() {
    assert_eq!(MAX_LINE_QUANTITY, 99);
    assert_eq!(MAX_CART_LINES, 50);
    assert_eq!(Quantity::new(0), Err(SalesError::Validation));
    assert_eq!(Quantity::new(100), Err(SalesError::Validation));
    assert_eq!(quantity(1).get(), 1);
    assert_eq!(quantity(99).get(), 99);

    assert_eq!(quantity_after_add(None, quantity(3), 0), Ok(quantity(3)));
    assert_eq!(
        quantity_after_add(Some(quantity(90)), quantity(9), 50),
        Ok(quantity(99))
    );
    assert_eq!(
        quantity_after_add(Some(quantity(90)), quantity(10), 1),
        Err(SalesError::Validation)
    );
    assert_eq!(quantity_after_add(None, quantity(1), 49), Ok(quantity(1)));
    assert_eq!(
        quantity_after_add(None, quantity(1), 50),
        Err(SalesError::LineLimit)
    );
}

#[test]
fn discount_shares_always_add_up_to_the_discount() {
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move |limit: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % limit
    };
    for _ in 0..500 {
        let totals: Vec<Decimal> = (0..=next(8)).map(|_| money(next(100_000) as i64)).collect();
        let subtotal: Decimal = totals.iter().copied().sum();
        let subtotal_cents = (subtotal * Decimal::ONE_HUNDRED).trunc().mantissa() as u64;
        let discount = money(next(subtotal_cents + 1) as i64);
        let shares = allocate_discount(discount, &totals);
        assert_eq!(shares.len(), totals.len());
        assert_eq!(shares.iter().copied().sum::<Decimal>(), discount);
        for (share, total) in shares.iter().zip(&totals) {
            assert!(
                *share >= Decimal::ZERO && share <= total,
                "{share} of {total}"
            );
            assert_eq!(share.scale(), 2);
        }
    }
}

#[test]
fn the_spare_cent_goes_to_the_largest_remainder_then_to_the_oldest_line() {
    // 0,01 entre 1,00 e 2,00: o resto maior é o da linha de 2,00.
    assert_eq!(
        allocate_discount(money(1), &[money(100), money(200)]),
        [money(0), money(1)]
    );
    assert_eq!(
        allocate_discount(money(100), &[money(100), money(100), money(100)]),
        [money(34), money(33), money(33)]
    );
    assert_eq!(
        allocate_discount(money(0), &[money(100), money(200)]),
        [money(0), money(0)]
    );
    assert_eq!(
        allocate_discount(money(500), &[money(0), money(0)]),
        [money(0), money(0)]
    );
}

fn priced() -> (Vec<CartLine>, HashMap<Uuid, PurchasableVariant>) {
    let lines = vec![line(1, 2), line(2, 1), line(3, 1)];
    let variants = HashMap::from([
        variant(&lines[0], Decimal::new(599, 1)),
        variant(&lines[1], money(1000)),
    ]);
    (lines, variants)
}

fn check_totals(summary: &CartSummary) {
    assert_eq!(summary.total, summary.subtotal - summary.discount);
    assert!(summary.total >= Decimal::ZERO);
}

#[test]
fn only_purchasable_lines_count_towards_the_subtotal() {
    let (lines, variants) = priced();
    let sufficient = HashSet::from([lines[0].variant_id]);
    let summary = price_cart(&lines, &variants, Some(&sufficient));

    let states: Vec<LineState> = summary.lines.iter().map(|line| line.state).collect();
    assert_eq!(
        states,
        [
            LineState::Purchasable,
            LineState::Unavailable,
            LineState::NotPurchasable
        ]
    );
    assert_eq!(summary.subtotal.to_string(), "119.80");
    assert_eq!(summary.discount.to_string(), "0.00");
    check_totals(&summary);
    assert_eq!(
        summary.lines[1].line_total.map(|total| total.to_string()),
        Some("10.00".to_owned())
    );
    assert!(summary.lines[2].variant.is_none());
    assert_eq!(summary.lines[2].line_total, None);
    assert!(!summary.ready_for_checkout);
    assert!(!summary.availability_degraded);
}

#[test]
fn readiness_needs_lines_that_are_all_purchasable_with_confirmed_availability() {
    let (lines, variants) = priced();
    let lines = &lines[..2];
    let all: HashSet<Uuid> = lines.iter().map(|line| line.variant_id).collect();
    assert!(price_cart(lines, &variants, Some(&all)).ready_for_checkout);

    let empty = price_cart(&[], &variants, Some(&all));
    assert!(!empty.ready_for_checkout);
    assert_eq!(empty.total.to_string(), "0.00");

    let degraded = price_cart(lines, &variants, None);
    assert!(degraded.availability_degraded && !degraded.ready_for_checkout);
    assert!(
        degraded
            .lines
            .iter()
            .all(|line| line.state == LineState::Unavailable)
    );
    assert_eq!(degraded.subtotal.to_string(), "0.00");
}

#[test]
fn coupon_discount_is_spread_over_purchasable_lines() {
    let (lines, variants) = priced();
    let sufficient = HashSet::from([lines[0].variant_id]);
    let mut summary = price_cart(&lines, &variants, Some(&sufficient));
    summary.apply_coupon(CouponState::Applied {
        code: "OFF".to_owned(),
        discount: money(1198),
    });
    assert_eq!(summary.discount.to_string(), "11.98");
    assert_eq!(summary.total.to_string(), "107.82");
    assert_eq!(summary.lines[0].discount, money(1198));
    assert_eq!(summary.lines[0].total, Some(money(10782)));
    assert_eq!(summary.lines[1].discount, money(0));
    check_totals(&summary);

    summary.apply_coupon(CouponState::NotApplicable {
        code: "OFF".to_owned(),
    });
    assert_eq!(summary.discount.to_string(), "0.00");
    assert_eq!(summary.total, summary.subtotal);
    assert_eq!(summary.lines[0].discount, money(0));
}

#[test]
fn merging_adds_quantities_caps_lines_and_drops_the_overflow_in_order() {
    let account = [line(1, 98), line(2, 1)];
    let guest = [line(1, 5), line(2, 2), line(3, 4)];
    let merged = merge_lines(&account, &guest);
    assert_eq!(merged.lines, [line(1, 99), line(2, 3), line(3, 4)]);
    assert_eq!(merged.capped, [Uuid::from_u128(1)]);
    assert!(merged.dropped.is_empty());

    let account: Vec<CartLine> = (1..=49).map(|number| line(number, 1)).collect();
    let guest = [line(100, 1), line(101, 1), line(102, 1), line(1, 1)];
    let merged = merge_lines(&account, &guest);
    assert_eq!(merged.lines.len(), 50);
    assert_eq!(merged.lines[0], line(1, 2));
    assert_eq!(merged.lines[49], line(100, 1));
    assert_eq!(merged.dropped, [Uuid::from_u128(101), Uuid::from_u128(102)]);
    assert!(merged.capped.is_empty());
}

/// Ciclo 6 (ADR-033): o conteúdo que torna uma cotação de frete desatualizada.
#[test]
fn the_cart_fingerprint_depends_on_content_and_not_on_line_order() {
    let base = cart_fingerprint_input(&[line(1, 1), line(2, 2)], None);
    assert_eq!(
        base,
        cart_fingerprint_input(&[line(2, 2), line(1, 1)], None)
    );
    for other in [
        cart_fingerprint_input(&[line(1, 1), line(2, 3)], None),
        cart_fingerprint_input(&[line(1, 1), line(3, 2)], None),
        cart_fingerprint_input(&[line(1, 1)], None),
        cart_fingerprint_input(&[line(1, 1), line(2, 2)], Some("FRETE10")),
    ] {
        assert_ne!(base, other);
    }
    assert_ne!(
        cart_fingerprint_input(&[], Some("A")),
        cart_fingerprint_input(&[], Some("B"))
    );
}
