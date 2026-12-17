use super::{
    MaterialAvailability, MaterialReservationStatus, ReservationOrigin, ReservationRequest,
    Shortage,
};
use crate::materials::MaterialId;
use rust_decimal::Decimal;
use std::str::FromStr;
use uuid::Uuid;

fn dec(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap_or_else(|error| panic!("valid decimal {text}: {error}"))
}

#[test]
fn availability_is_on_hand_minus_active_reservations_and_may_be_negative() {
    let availability = MaterialAvailability::new(dec("100"), dec("65.625"));
    assert_eq!(availability.on_hand(), dec("100"));
    assert_eq!(availability.reserved(), dec("65.625"));
    assert_eq!(availability.available(), dec("34.375"));

    // Saída manual depois da reserva (clarify Q2): a disponibilidade fica negativa.
    let short = MaterialAvailability::new(dec("40"), dec("65.625"));
    assert_eq!(short.available(), dec("-25.625"));
}

#[test]
fn request_is_accepted_when_every_material_is_covered() {
    let fabric = MaterialId(Uuid::new_v4());
    let button = MaterialId(Uuid::new_v4());
    let lines = [
        (
            fabric,
            dec("65.625"),
            MaterialAvailability::new(dec("100"), dec("0")),
        ),
        (
            button,
            dec("200"),
            MaterialAvailability::new(dec("1000"), dec("800")),
        ),
    ];
    assert_eq!(ReservationRequest::evaluate(&lines), Ok(()));
}

#[test]
fn request_is_all_or_nothing_and_lists_every_shortage() {
    let fabric = MaterialId(Uuid::new_v4());
    let button = MaterialId(Uuid::new_v4());
    let bag = MaterialId(Uuid::new_v4());
    let lines = [
        (
            fabric,
            dec("65.625"),
            MaterialAvailability::new(dec("100"), dec("65.625")),
        ),
        (
            button,
            dec("200"),
            MaterialAvailability::new(dec("1000"), dec("0")),
        ),
        // Disponível negativo: a falta é a necessidade mais o valor absoluto do disponível.
        (
            bag,
            dec("51"),
            MaterialAvailability::new(dec("10"), dec("30")),
        ),
    ];
    assert_eq!(
        ReservationRequest::evaluate(&lines),
        Err(vec![
            Shortage {
                material_id: fabric,
                required: dec("65.625"),
                available: dec("34.375"),
                shortage: dec("31.250"),
            },
            Shortage {
                material_id: bag,
                required: dec("51"),
                available: dec("-20"),
                shortage: dec("71"),
            },
        ])
    );
}

#[test]
fn origin_and_status_keys_follow_the_contract() {
    let order = Uuid::new_v4();
    let origin = ReservationOrigin::ProductionOrder(order);
    assert_eq!(origin.kind(), "production_order");
    assert_eq!(origin.id(), order);
    assert_eq!(
        ReservationOrigin::from_parts("production_order", order),
        Some(origin)
    );
    assert_eq!(ReservationOrigin::from_parts("sales_order", order), None);

    assert_eq!(MaterialReservationStatus::Active.key(), "active");
    assert_eq!(MaterialReservationStatus::Released.key(), "released");
    assert_eq!(
        MaterialReservationStatus::from_key("active"),
        Some(MaterialReservationStatus::Active)
    );
    assert_eq!(
        MaterialReservationStatus::from_key("released"),
        Some(MaterialReservationStatus::Released)
    );
    assert_eq!(MaterialReservationStatus::from_key("consumed"), None);
}
