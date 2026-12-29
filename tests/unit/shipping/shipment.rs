use super::*;

const NOW: i64 = 1_800_000_000;

fn state(status: ShipmentStatus) -> ShipmentState {
    ShipmentState {
        status,
        carrier: Some("Correios".to_owned()),
        tracking_code: Some("AA1BR".to_owned()),
        last_occurred_at: NOW - 100,
        events: 1,
    }
}

fn input(kind: &str, occurred_at: i64) -> TrackingEventInput {
    TrackingEventInput::new(kind, Some(occurred_at), None, None, None)
        .unwrap_or_else(|error| panic!("valid {kind}: {error}"))
}

#[test]
fn every_kind_moves_the_shipment_to_its_status() {
    for (kind, status) in [
        ("in_transit", ShipmentStatus::InTransit),
        ("out_for_delivery", ShipmentStatus::OutForDelivery),
        ("delivery_failed", ShipmentStatus::DeliveryFailed),
        ("delivered", ShipmentStatus::Delivered),
        ("returned", ShipmentStatus::Returned),
    ] {
        // A sequência é livre até os estados finais.
        for from in [
            ShipmentStatus::Shipped,
            ShipmentStatus::OutForDelivery,
            ShipmentStatus::DeliveryFailed,
        ] {
            let (next, position) = state(from)
                .apply(&input(kind, NOW), NOW)
                .unwrap_or_else(|error| panic!("{kind}: {error}"));
            assert_eq!(next.status, status);
            assert_eq!(next.status.key(), kind);
            assert_eq!(ShipmentStatus::from_key(kind), Some(status));
            assert_eq!((position, next.events, next.last_occurred_at), (2, 2, NOW));
            assert_eq!(next.carrier.as_deref(), Some("Correios"));
        }
    }
    assert_eq!(ShipmentStatus::Shipped.key(), "shipped");
}

#[test]
fn delivered_and_returned_are_final() {
    for status in [ShipmentStatus::Delivered, ShipmentStatus::Returned] {
        assert!(status.is_final());
        let correction =
            TrackingEventInput::new("info_corrected", Some(NOW), None, Some("X"), None)
                .unwrap_or_else(|error| panic!("{error}"));
        for event in [input("in_transit", NOW), correction] {
            assert_eq!(
                state(status).apply(&event, NOW).map(|_| ()),
                Err(ShipmentRuleError::Closed)
            );
        }
    }
    assert!(!ShipmentStatus::DeliveryFailed.is_final());
}

#[test]
fn an_event_is_neither_in_the_future_nor_before_the_last_one() {
    let current = state(ShipmentStatus::InTransit);
    assert!(current.apply(&input("in_transit", NOW - 100), NOW).is_ok());
    for occurred_at in [NOW + 1, NOW - 101, -1] {
        assert_eq!(
            current
                .apply(&input("in_transit", occurred_at), NOW)
                .map(|_| ()),
            Err(ShipmentRuleError::Validation)
        );
    }
}

#[test]
fn a_correction_changes_only_what_was_informed() {
    let correction =
        TrackingEventInput::new("info_corrected", Some(NOW), None, None, Some("  BB2BR "))
            .unwrap_or_else(|error| panic!("{error}"));
    let (next, _) = state(ShipmentStatus::OutForDelivery)
        .apply(&correction, NOW)
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(next.status, ShipmentStatus::OutForDelivery);
    assert_eq!(next.carrier.as_deref(), Some("Correios"));
    assert_eq!(next.tracking_code.as_deref(), Some("BB2BR"));
}

#[test]
fn event_input_is_limited_and_closed() {
    let long_text = "a".repeat(501);
    let long_name = "a".repeat(101);
    let limit = "á".repeat(500);
    assert!(TrackingEventInput::new("in_transit", Some(NOW), Some(&limit), None, None).is_ok());
    for (kind, occurred_at, description, carrier, tracking) in [
        ("shipped", Some(NOW), None, None, None),
        ("lost", Some(NOW), None, None, None),
        ("in_transit", None, None, None, None),
        (
            "in_transit",
            Some(NOW),
            Some(long_text.as_str()),
            None,
            None,
        ),
        ("in_transit", Some(NOW), Some("   "), None, None),
        ("in_transit", Some(NOW), Some("a\0"), None, None),
        ("in_transit", Some(NOW), None, Some("X"), None),
        ("delivered", Some(NOW), None, None, Some("X")),
        ("info_corrected", Some(NOW), None, None, None),
        (
            "info_corrected",
            Some(NOW),
            None,
            Some(long_name.as_str()),
            None,
        ),
        ("info_corrected", Some(NOW), None, None, Some(" ")),
    ] {
        assert_eq!(
            TrackingEventInput::new(kind, occurred_at, description, carrier, tracking).map(|_| ()),
            Err(ShipmentRuleError::Validation),
            "{kind} {carrier:?} {tracking:?}"
        );
    }
}

#[test]
fn a_shipment_keeps_at_most_200_events() {
    let almost = ShipmentState {
        events: 199,
        ..state(ShipmentStatus::InTransit)
    };
    let (full, position) = almost
        .apply(&input("in_transit", NOW), NOW)
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(position, MAX_EVENTS);
    assert_eq!(
        full.apply(&input("delivered", NOW), NOW).map(|_| ()),
        Err(ShipmentRuleError::LimitReached)
    );
}

#[test]
fn the_dispatch_instant_is_between_the_confirmation_and_now() {
    let dispatch = |shipped_at| {
        ShipmentDispatch::new(Some(" Correios "), None, shipped_at)
            .unwrap_or_else(|error| panic!("{error}"))
    };
    assert_eq!(dispatch(None).carrier(), Some("Correios"));
    assert_eq!(dispatch(None).tracking_code(), None);
    assert_eq!(dispatch(None).instant(NOW - 10, NOW), Ok(NOW));
    assert_eq!(
        dispatch(Some(NOW - 10)).instant(NOW - 10, NOW),
        Ok(NOW - 10)
    );
    for shipped_at in [NOW - 11, NOW + 1, -5] {
        assert_eq!(
            dispatch(Some(shipped_at)).instant(NOW - 10, NOW),
            Err(ShipmentRuleError::Validation)
        );
    }
    let long = "a".repeat(101);
    for (carrier, tracking) in [(Some(""), None), (None, Some(long.as_str()))] {
        assert!(ShipmentDispatch::new(carrier, tracking, None).is_err());
    }
}
