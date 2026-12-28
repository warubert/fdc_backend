use super::*;
use crate::sales::{CartLine, CouponState, LineOption, PurchasableVariant, Quantity, price_cart};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

const CREATED: i64 = 1_800_000_000;

fn decimal(value: &str) -> Decimal {
    value
        .parse()
        .unwrap_or_else(|error| panic!("valid decimal {value}: {error}"))
}

fn awaiting() -> OrderState {
    OrderState::placed(CREATED)
}

fn state(status: OrderStatus) -> OrderState {
    OrderState {
        status,
        ..awaiting()
    }
}

#[test]
fn an_order_waits_seventy_two_hours_for_payment() {
    let order = awaiting();
    assert_eq!(ORDER_TTL_HOURS, 72);
    assert_eq!(order.expires_at_unix, CREATED + 72 * 3600);
    assert_eq!(order.status, OrderStatus::AwaitingPayment);
    let last = order.expires_at_unix - 1;
    assert_eq!(order.effective_status(last), OrderStatus::AwaitingPayment);
    assert_eq!(order.payment_status(last), PaymentStatus::Pending);
    assert_eq!(
        order.effective_status(order.expires_at_unix),
        OrderStatus::Expired
    );
    assert_eq!(
        order.payment_status(order.expires_at_unix),
        PaymentStatus::Cancelled
    );
}

#[test]
fn only_an_awaiting_order_within_the_deadline_is_cancelled() {
    let deadline = awaiting().expires_at_unix;
    assert_eq!(awaiting().cancel(deadline - 1), Ok(Cancellation::Apply));
    assert_eq!(awaiting().cancel(deadline), Err(OrderError::NotCancellable));
    assert_eq!(
        state(OrderStatus::Cancelled).cancel(deadline + 1),
        Ok(Cancellation::AlreadyCancelled)
    );
    assert_eq!(
        state(OrderStatus::Expired).cancel(CREATED),
        Err(OrderError::NotCancellable)
    );
}

#[test]
fn every_other_transition_is_refused() {
    use OrderStatus::{AwaitingPayment, Cancelled, Expired};
    let deadline = awaiting().expires_at_unix;
    for now in [CREATED, deadline] {
        for from in [AwaitingPayment, Cancelled, Expired] {
            for to in [AwaitingPayment, Cancelled, Expired] {
                let allowed = from == AwaitingPayment
                    && ((to == Cancelled && now < deadline) || (to == Expired && now >= deadline));
                assert_eq!(
                    state(from).allows(to, now),
                    allowed,
                    "{from:?} -> {to:?} at {now}"
                );
            }
        }
    }
}

#[test]
fn height_is_an_integer_between_50_and_250() {
    for valid in [50, 172, 250] {
        assert_eq!(
            HeightCm::new(valid).map(HeightCm::get),
            Ok(u16::try_from(valid).unwrap_or_default())
        );
    }
    for invalid in [-1, 0, 49, 251, 100_000] {
        assert_eq!(HeightCm::new(invalid), Err(OrderError::Validation));
    }
}

#[test]
fn contact_requires_name_and_email() {
    let contact = OrderContact::new("  Ana  ", " Ana@Example.COM ", Some(" +55 11 9 "))
        .unwrap_or_else(|error| panic!("valid contact: {error}"));
    assert_eq!(contact.name(), "Ana");
    assert_eq!(contact.email(), "ana@example.com");
    assert_eq!(contact.phone(), Some("+55 11 9"));
    let long = "a".repeat(201);
    let phone = "1".repeat(41);
    for (name, email, telephone) in [
        ("", "a@b.co", None),
        (long.as_str(), "a@b.co", None),
        ("Ana", "ana.example.com", None),
        ("Ana", "@b.co", None),
        ("Ana", "a@b.co", Some(phone.as_str())),
        ("An\na", "a@b.co", None),
    ] {
        assert_eq!(
            OrderContact::new(name, email, telephone),
            Err(OrderError::Validation),
            "{name} {email}"
        );
    }
}

fn address_input() -> ShippingAddressInput {
    ShippingAddressInput {
        recipient_name: "Ana".to_owned(),
        postal_code: "01310-100".to_owned(),
        street: "Av. Paulista".to_owned(),
        number: "1000".to_owned(),
        complement: None,
        district: "Bela Vista".to_owned(),
        city: "São Paulo".to_owned(),
        state: "sp".to_owned(),
        country: "BR".to_owned(),
    }
}

#[test]
fn shipping_address_follows_the_consumer_rules() {
    let address = ShippingAddress::new(address_input())
        .unwrap_or_else(|error| panic!("valid address: {error}"));
    assert_eq!(address.postal_code, "01310100");
    assert_eq!(address.state, "SP");
    assert_eq!(address.country, "BR");
    let broken: [fn(&mut ShippingAddressInput); 8] = [
        |input| input.postal_code = "0131010".to_owned(),
        |input| input.state = "XX".to_owned(),
        |input| input.country = "AR".to_owned(),
        |input| input.recipient_name = " ".to_owned(),
        |input| input.street = String::new(),
        |input| input.number = String::new(),
        |input| input.district = String::new(),
        |input| input.city = String::new(),
    ];
    for change in broken {
        let mut input = address_input();
        change(&mut input);
        assert_eq!(
            ShippingAddress::new(input.clone()),
            Err(OrderError::Validation),
            "{input:?}"
        );
    }
}

fn variant(product: Uuid, price: &str, requires_height: bool) -> PurchasableVariant {
    PurchasableVariant {
        product_id: product,
        product_name: "Camiseta".to_owned(),
        product_slug: "camiseta".to_owned(),
        variant_name: "P".to_owned(),
        sku: "SKU".to_owned(),
        options: vec![LineOption {
            name: "Cor".to_owned(),
            value: "Azul".to_owned(),
        }],
        unit_price: decimal(price),
        requires_height,
    }
}

/// Carrinho pronto com três linhas; a última não exige altura.
fn cart(discount: Option<&str>) -> (crate::sales::CartSummary, [Uuid; 3]) {
    let ids = [Uuid::from_u128(3), Uuid::from_u128(1), Uuid::from_u128(2)];
    let mut variants = HashMap::new();
    let mut lines = Vec::new();
    for (index, id) in ids.iter().enumerate() {
        let product = Uuid::new_v4();
        variants.insert(*id, variant(product, "10", index < 2));
        lines.push(CartLine {
            product_id: product,
            variant_id: *id,
            quantity: Quantity::new(u32::from(index == 0) + 1)
                .unwrap_or_else(|error| panic!("quantity: {error}")),
        });
    }
    let sufficient: HashSet<Uuid> = ids.into_iter().collect();
    let mut summary = price_cart(&lines, &variants, Some(&sufficient));
    if let Some(discount) = discount {
        summary.apply_coupon(CouponState::Applied {
            code: "OFF".to_owned(),
            discount: decimal(discount),
        });
    }
    (summary, ids)
}

fn height(value: i64) -> HeightCm {
    HeightCm::new(value).unwrap_or_else(|error| panic!("height: {error}"))
}

#[test]
fn lines_snapshot_the_cart_in_order_with_the_discount_split() {
    let (summary, ids) = cart(Some("10.00"));
    let heights = [(ids[1], height(160)), (ids[0], height(180))];
    let lines =
        build_order_lines(&summary, &heights).unwrap_or_else(|error| panic!("lines: {error}"));
    assert_eq!(
        lines.iter().map(|line| line.variant_id).collect::<Vec<_>>(),
        ids
    );
    assert_eq!(lines[0].unit_price.to_string(), "10.00");
    assert_eq!(lines[0].quantity, 2);
    assert_eq!(lines[0].line_subtotal.to_string(), "20.00");
    assert_eq!(lines[0].sku, "SKU");
    assert_eq!(lines[0].options.len(), 1);
    assert_eq!(lines[0].height, Some(height(180)));
    assert_eq!(lines[1].height, Some(height(160)));
    assert_eq!(lines[2].height, None);
    assert!(!lines[2].requires_height);
    let discount: Decimal = lines.iter().map(|line| line.discount).sum();
    assert_eq!(discount.to_string(), "10.00");
    for line in &lines {
        assert_eq!(line.line_total, line.line_subtotal - line.discount);
    }

    let totals = OrderTotals::new(&lines, decimal("19.9"));
    assert_eq!(totals.subtotal.to_string(), "40.00");
    assert_eq!(totals.discount.to_string(), "10.00");
    assert_eq!(totals.delivery_fee.to_string(), "19.90");
    assert_eq!(totals.total.to_string(), "49.90");
    let (summary, _) = cart(None);
    let lines =
        build_order_lines(&summary, &heights).unwrap_or_else(|error| panic!("lines: {error}"));
    let totals = OrderTotals::new(&lines, Decimal::ZERO);
    assert_eq!(totals.discount.to_string(), "0.00");
    assert_eq!(totals.total.to_string(), "40.00");
}

#[test]
fn heights_must_match_the_lines_that_need_them() {
    let (summary, ids) = cart(None);
    for heights in [
        vec![],
        vec![(ids[0], height(170))],
        vec![
            (ids[0], height(170)),
            (ids[1], height(170)),
            (Uuid::new_v4(), height(170)),
        ],
        vec![
            (ids[0], height(170)),
            (ids[1], height(170)),
            (ids[0], height(171)),
        ],
    ] {
        assert_eq!(
            build_order_lines(&summary, &heights),
            Err(OrderError::Validation),
            "{heights:?}"
        );
    }
    // Altura enviada para item que não exige é ignorada.
    let heights = [
        (ids[0], height(170)),
        (ids[1], height(170)),
        (ids[2], height(170)),
    ];
    let lines =
        build_order_lines(&summary, &heights).unwrap_or_else(|error| panic!("lines: {error}"));
    assert_eq!(lines[2].height, None);
}

#[test]
fn a_cart_that_is_not_ready_has_no_order() {
    let empty = price_cart(&[], &HashMap::new(), Some(&HashSet::new()));
    assert_eq!(build_order_lines(&empty, &[]), Err(OrderError::EmptyCart));
    let (mut summary, _) = cart(None);
    summary.ready_for_checkout = false;
    assert_eq!(build_order_lines(&summary, &[]), Err(OrderError::EmptyCart));
}

#[test]
fn request_fingerprint_is_stable_and_covers_every_field() {
    let address = ShippingAddress::new(address_input())
        .unwrap_or_else(|error| panic!("valid address: {error}"));
    let (first, second) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let heights = [(first, height(170)), (second, height(180))];
    let reversed = [(second, height(180)), (first, height(170))];
    let base = FingerprintInput {
        owner: "guest:abc",
        contact_name: Some("Ana"),
        contact_email: Some("ana@example.com"),
        contact_phone: None,
        destination: FingerprintDestination::Inline(&address),
        quote_id: first,
        method_code: "1",
        heights: &heights,
        expected_total: Some(decimal("10.0")),
    };
    let text = checkout_fingerprint_input(&base);
    assert_eq!(
        text,
        checkout_fingerprint_input(&FingerprintInput {
            heights: &reversed,
            expected_total: Some(decimal("10.00")),
            ..base
        })
    );
    let other = ShippingAddress {
        number: "1001".to_owned(),
        ..address.clone()
    };
    let changed_heights = [(first, height(171)), (second, height(180))];
    for changed in [
        FingerprintInput {
            owner: "account:abc",
            ..base
        },
        FingerprintInput {
            contact_name: None,
            ..base
        },
        FingerprintInput {
            contact_email: Some("bia@example.com"),
            ..base
        },
        FingerprintInput {
            contact_phone: Some(""),
            ..base
        },
        FingerprintInput {
            destination: FingerprintDestination::Inline(&other),
            ..base
        },
        FingerprintInput {
            destination: FingerprintDestination::Saved(first),
            ..base
        },
        FingerprintInput {
            quote_id: second,
            ..base
        },
        FingerprintInput {
            method_code: "2",
            ..base
        },
        FingerprintInput {
            heights: &changed_heights,
            ..base
        },
        FingerprintInput {
            expected_total: None,
            ..base
        },
    ] {
        assert_ne!(text, checkout_fingerprint_input(&changed), "{changed:?}");
    }
}
