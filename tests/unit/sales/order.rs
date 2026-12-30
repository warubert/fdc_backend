use super::*;
use crate::sales::{CartLine, CouponState, LineOption, PurchasableVariant, price_cart};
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
    use OrderStatus::{AwaitingPayment, Cancelled, Confirmed, Expired};
    let deadline = awaiting().expires_at_unix;
    for now in [CREATED, deadline] {
        for from in [AwaitingPayment, Confirmed, Cancelled, Expired] {
            for to in [AwaitingPayment, Confirmed, Cancelled, Expired] {
                let allowed = match (from, to) {
                    (AwaitingPayment, Confirmed | Cancelled) => now < deadline,
                    (AwaitingPayment, Expired) => now >= deadline,
                    // Um pedido confirmado não tem prazo.
                    (Confirmed, Cancelled) => true,
                    _ => false,
                };
                assert_eq!(
                    state(from).allows(to, now),
                    allowed,
                    "{from:?} -> {to:?} at {now}"
                );
            }
        }
    }
}

fn fulfilled(fulfillment: FulfillmentStatus) -> OrderState {
    OrderState {
        fulfillment,
        ..state(OrderStatus::Confirmed)
    }
}

const SHIPPED_STATES: [FulfillmentStatus; 3] = [
    FulfillmentStatus::Shipped,
    FulfillmentStatus::Delivered,
    FulfillmentStatus::Returned,
];

#[test]
fn a_confirmed_order_keeps_payment_pending_and_never_expires() {
    let order = state(OrderStatus::Confirmed);
    let later = order.expires_at_unix + 1;
    assert_eq!(order.effective_status(later), OrderStatus::Confirmed);
    assert_eq!(order.payment_status(later), PaymentStatus::Pending);
    assert_eq!(OrderStatus::Confirmed.key(), "confirmed");
    assert_eq!(
        OrderStatus::from_key("confirmed"),
        Some(OrderStatus::Confirmed)
    );
}

#[test]
fn only_an_awaiting_order_within_the_deadline_is_confirmed() {
    let deadline = awaiting().expires_at_unix;
    assert_eq!(awaiting().confirm(deadline - 1), Ok(Confirmation::Apply));
    assert_eq!(
        awaiting().confirm(deadline),
        Err(OrderError::TransitionNotAllowed)
    );
    for fulfillment in SHIPPED_STATES
        .into_iter()
        .chain([FulfillmentStatus::Unfulfilled])
    {
        assert_eq!(
            fulfilled(fulfillment).confirm(deadline),
            Ok(Confirmation::AlreadyConfirmed)
        );
    }
    for status in [OrderStatus::Cancelled, OrderStatus::Expired] {
        assert_eq!(
            state(status).confirm(CREATED),
            Err(OrderError::TransitionNotAllowed)
        );
    }
}

#[test]
fn the_consumer_cannot_cancel_a_confirmed_order() {
    assert_eq!(
        state(OrderStatus::Confirmed).cancel(CREATED),
        Err(OrderError::NotCancellable)
    );
}

#[test]
fn the_store_cancels_until_the_order_is_shipped() {
    let deadline = awaiting().expires_at_unix;
    assert_eq!(
        awaiting().cancel_by_store(deadline - 1),
        Ok(Cancellation::Apply)
    );
    assert_eq!(
        awaiting().cancel_by_store(deadline),
        Err(OrderError::TransitionNotAllowed)
    );
    assert_eq!(
        state(OrderStatus::Confirmed).cancel_by_store(deadline + 1),
        Ok(Cancellation::Apply)
    );
    assert_eq!(
        state(OrderStatus::Cancelled).cancel_by_store(CREATED),
        Ok(Cancellation::AlreadyCancelled)
    );
    assert_eq!(
        state(OrderStatus::Expired).cancel_by_store(CREATED),
        Err(OrderError::TransitionNotAllowed)
    );
    for fulfillment in SHIPPED_STATES {
        assert_eq!(
            fulfilled(fulfillment).cancel_by_store(CREATED),
            Err(OrderError::TransitionNotAllowed)
        );
        assert!(!fulfilled(fulfillment).allows(OrderStatus::Cancelled, CREATED));
    }
}

#[test]
fn only_a_confirmed_and_unfulfilled_order_is_shipped() {
    assert_eq!(state(OrderStatus::Confirmed).dispatch(), Ok(()));
    for status in [
        OrderStatus::AwaitingPayment,
        OrderStatus::Cancelled,
        OrderStatus::Expired,
    ] {
        assert_eq!(
            state(status).dispatch(),
            Err(OrderError::TransitionNotAllowed)
        );
    }
    for fulfillment in SHIPPED_STATES {
        assert_eq!(
            fulfilled(fulfillment).dispatch(),
            Err(OrderError::TransitionNotAllowed)
        );
    }
    for (status, key) in [
        (FulfillmentStatus::Unfulfilled, "unfulfilled"),
        (FulfillmentStatus::Shipped, "shipped"),
        (FulfillmentStatus::Delivered, "delivered"),
        (FulfillmentStatus::Returned, "returned"),
    ] {
        assert_eq!(status.key(), key);
        assert_eq!(FulfillmentStatus::from_key(key), Some(status));
    }
}

#[test]
fn store_reasons_are_closed_and_other_requires_a_note() {
    for (key, reason) in [
        ("customer_request", CancelReason::CustomerRequest),
        ("out_of_stock", CancelReason::OutOfStock),
        ("payment_not_received", CancelReason::PaymentNotReceived),
        ("suspected_fraud", CancelReason::SuspectedFraud),
    ] {
        let cancellation = StoreCancellation::new(key, None)
            .unwrap_or_else(|error| panic!("{key} is a store reason: {error}"));
        assert_eq!(cancellation.reason(), reason);
        assert_eq!(cancellation.note(), None);
        assert_eq!(reason.key(), key);
        assert_eq!(CancelReason::from_key(key), Some(reason));
        assert_eq!(reason.consumer_key(), "store_cancelled");
    }
    let other = StoreCancellation::new("other", Some("  cliente sumiu  "))
        .unwrap_or_else(|error| panic!("other with note: {error}"));
    assert_eq!(other.note(), Some("cliente sumiu"));
    assert_eq!(other.reason().consumer_key(), "store_cancelled");
    let long = "a".repeat(501);
    for (reason, note) in [
        ("other", None),
        ("other", Some("   ")),
        ("out_of_stock", Some(long.as_str())),
        ("out_of_stock", Some("a\0b")),
        ("consumer_requested", None),
        ("expired", None),
        ("store_cancelled", None),
        ("", None),
    ] {
        assert_eq!(
            StoreCancellation::new(reason, note).map(|_| ()),
            Err(OrderError::Validation),
            "{reason} {note:?}"
        );
    }
    let limit = "á".repeat(500);
    assert!(StoreCancellation::new("out_of_stock", Some(&limit)).is_ok());
    assert_eq!(
        CancelReason::ConsumerRequested.consumer_key(),
        "consumer_requested"
    );
    assert_eq!(CancelReason::Expired.consumer_key(), "expired");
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

/// Altura válida para a linha inteira.
fn whole(variant_id: Uuid, value: i64) -> ItemHeight {
    ItemHeight {
        variant_id,
        height: height(value),
        quantity: None,
    }
}

fn part(variant_id: Uuid, value: i64, quantity: u32) -> ItemHeight {
    ItemHeight {
        quantity: Some(quantity),
        ..whole(variant_id, value)
    }
}

#[test]
fn lines_snapshot_the_cart_in_order_with_the_discount_split() {
    let (summary, ids) = cart(Some("10.00"));
    let heights = [whole(ids[1], 160), whole(ids[0], 180)];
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
        vec![whole(ids[0], 170)],
        vec![
            whole(ids[0], 170),
            whole(ids[1], 170),
            whole(Uuid::new_v4(), 170),
        ],
        // A linha tem duas peças: menos, mais ou a linha inteira duas vezes não servem.
        vec![part(ids[0], 170, 1), whole(ids[1], 170)],
        vec![
            part(ids[0], 170, 1),
            part(ids[0], 171, 2),
            whole(ids[1], 170),
        ],
        vec![whole(ids[0], 170), whole(ids[1], 170), whole(ids[0], 171)],
    ] {
        assert_eq!(
            build_order_lines(&summary, &heights),
            Err(OrderError::Validation),
            "{heights:?}"
        );
    }
    // Altura enviada para item que não exige é ignorada.
    let heights = [whole(ids[0], 170), whole(ids[1], 170), whole(ids[2], 170)];
    let lines =
        build_order_lines(&summary, &heights).unwrap_or_else(|error| panic!("lines: {error}"));
    assert_eq!(lines[2].height, None);
}

#[test]
fn equal_pieces_split_by_height_keep_the_line_totals() {
    let (summary, ids) = cart(Some("10.01"));
    let heights = [
        part(ids[0], 160, 1),
        whole(ids[1], 170),
        part(ids[0], 175, 1),
    ];
    let lines =
        build_order_lines(&summary, &heights).unwrap_or_else(|error| panic!("lines: {error}"));
    let split: Vec<_> = lines
        .iter()
        .map(|line| (line.variant_id, line.quantity, line.height))
        .collect();
    assert_eq!(
        split,
        [
            (ids[0], 1, Some(height(160))),
            (ids[0], 1, Some(height(175))),
            (ids[1], 1, Some(height(170))),
            (ids[2], 1, None),
        ]
    );
    // O desconto da linha é dividido entre as alturas sem perder centavo.
    assert_eq!(
        lines[0].discount + lines[1].discount,
        summary.lines[0].discount
    );
    let totals = OrderTotals::new(&lines, Decimal::ZERO);
    assert_eq!(totals.subtotal, summary.subtotal);
    assert_eq!(totals.discount, summary.discount);
    assert_eq!(totals.total, summary.total);
    // O estoque não distingue alturas.
    assert_eq!(
        units_by_variant(&lines),
        [(ids[0], 2), (ids[1], 1), (ids[2], 1)]
    );
}

#[test]
fn an_order_has_at_most_fifty_lines_after_the_split() {
    let id = Uuid::from_u128(1);
    let product = Uuid::from_u128(2);
    for (pieces, accepted) in [(50, true), (51, false)] {
        let line = CartLine {
            product_id: product,
            variant_id: id,
            quantity: Quantity::new(pieces).unwrap_or_else(|error| panic!("quantity: {error}")),
        };
        let variants = HashMap::from([(id, variant(product, "10", true))]);
        let summary = price_cart(&[line], &variants, Some(&HashSet::from([id])));
        let heights: Vec<ItemHeight> = (0..i64::from(pieces))
            .map(|index| part(id, 100 + index, 1))
            .collect();
        assert_eq!(
            build_order_lines(&summary, &heights).is_ok(),
            accepted,
            "{pieces}"
        );
    }
}

#[test]
fn informed_heights_are_validated_and_summed() {
    let (first, second) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let input = |variant_id, height_cm, quantity| ItemHeightInput {
        variant_id,
        height_cm,
        quantity,
    };
    // Uma entrada por peça: as de mesma altura viram uma linha só.
    assert_eq!(
        ItemHeight::parse_all(&[
            input(first, 160, Some(1)),
            input(second, 180, None),
            input(first, 175, Some(1)),
            input(first, 160, Some(1)),
        ]),
        Ok(vec![
            part(first, 160, 2),
            whole(second, 180),
            part(first, 175, 1)
        ])
    );
    for invalid in [
        vec![input(first, 49, None)],
        vec![input(first, 160, Some(0))],
        vec![input(first, 160, Some(-1))],
        vec![input(first, 160, Some(100))],
        vec![input(first, 160, Some(60)), input(first, 160, Some(40))],
        vec![input(first, 160, None), input(first, 160, None)],
        vec![input(first, 160, Some(1)), input(first, 175, None)],
        vec![input(first, 160, None), input(first, 175, Some(1))],
    ] {
        assert_eq!(
            ItemHeight::parse_all(&invalid),
            Err(OrderError::Validation),
            "{invalid:?}"
        );
    }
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
    let heights = [whole(first, 170), whole(second, 180)];
    let reversed = [whole(second, 180), whole(first, 170)];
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
    // O formato sem quantidade não muda: repetições de pedidos já gravados seguem valendo.
    assert!(text.contains(&format!("|40:{first}=170|40:{second}=180|")));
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
    let changed_heights = [whole(first, 171), whole(second, 180)];
    let split_heights = [part(first, 170, 1), whole(second, 180)];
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
            heights: &split_heights,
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

#[test]
fn a_buyer_keeps_at_most_five_orders_awaiting_payment() {
    assert_eq!(MAX_OPEN_ORDERS_PER_BUYER, 5);
    for open in 0..5 {
        assert!(may_open_order(open), "{open} open orders");
    }
    assert!(!may_open_order(5));
    assert!(!may_open_order(6));
}
