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

// --- Consumo, perda e restauração da reserva (Ciclo 21, research R3) ---

use super::{ConsumptionRejection, ConsumptionSplit, ReservationConsumption, evaluate_loss};

#[test]
fn consumption_within_the_reservation_consumes_only_the_reservation() {
    // 65,625 m reservados para a ordem, saldo 100 m, reservas ativas totais 65,625 m.
    let split =
        ConsumptionSplit::evaluate(dec("60"), dec("65.625"), dec("100"), dec("65.625"), false);
    assert_eq!(
        split,
        Ok(ConsumptionSplit {
            from_reservation: dec("60"),
            over_planned: dec("0"),
        })
    );
}

#[test]
fn excess_beyond_the_remaining_reservation_needs_a_reason_and_free_availability() {
    // Depois de 60 m: restante 5,625, saldo 40, reservas totais 5,625.
    let split = ConsumptionSplit::evaluate(dec("10"), dec("5.625"), dec("40"), dec("5.625"), true);
    assert_eq!(
        split,
        Ok(ConsumptionSplit {
            from_reservation: dec("5.625"),
            over_planned: dec("4.375"),
        })
    );
    assert_eq!(
        ConsumptionSplit::evaluate(dec("10"), dec("5.625"), dec("40"), dec("5.625"), false),
        Err(ConsumptionRejection::ReasonRequired)
    );
}

#[test]
fn excess_above_free_availability_is_insufficient() {
    // Livre = 40 − 35 = 5: excedente de 10 − 5 = 5 cabe; de 11 − 5 = 6 não cabe.
    assert!(ConsumptionSplit::evaluate(dec("10"), dec("5"), dec("40"), dec("35"), true).is_ok());
    assert_eq!(
        ConsumptionSplit::evaluate(dec("11"), dec("5"), dec("40"), dec("35"), true),
        Err(ConsumptionRejection::Insufficient)
    );
}

#[test]
fn consumption_above_on_hand_is_insufficient() {
    assert_eq!(
        ConsumptionSplit::evaluate(dec("50"), dec("65.625"), dec("40"), dec("65.625"), false),
        Err(ConsumptionRejection::Insufficient)
    );
}

#[test]
fn material_without_reservation_is_entirely_over_planned() {
    assert_eq!(
        ConsumptionSplit::evaluate(dec("3"), dec("0"), dec("10"), dec("2"), true),
        Ok(ConsumptionSplit {
            from_reservation: dec("0"),
            over_planned: dec("3"),
        })
    );
    assert_eq!(
        ConsumptionSplit::evaluate(dec("3"), dec("0"), dec("10"), dec("2"), false),
        Err(ConsumptionRejection::ReasonRequired)
    );
}

#[test]
fn negative_free_availability_still_allows_consuming_the_own_reservation() {
    // Saída manual deixou o saldo (40) abaixo das reservas (65,625): o consumo dentro da
    // reserva da ordem é aceito se o saldo cobre; qualquer excedente é recusado.
    assert_eq!(
        ConsumptionSplit::evaluate(dec("30"), dec("65.625"), dec("40"), dec("65.625"), false),
        Ok(ConsumptionSplit {
            from_reservation: dec("30"),
            over_planned: dec("0"),
        })
    );
    assert_eq!(
        ConsumptionSplit::evaluate(dec("1"), dec("0"), dec("40"), dec("65.625"), true),
        Err(ConsumptionRejection::Insufficient)
    );
}

#[test]
fn loss_uses_only_on_hand_and_free_availability() {
    assert_eq!(evaluate_loss(dec("2"), dec("40"), dec("5.625")), Ok(()));
    // Livre = 40 − 39 = 1 < 2: invadiria a reserva de outra ordem.
    assert_eq!(
        evaluate_loss(dec("2"), dec("40"), dec("39")),
        Err(ConsumptionRejection::Insufficient)
    );
    assert_eq!(
        evaluate_loss(dec("41"), dec("40"), dec("0")),
        Err(ConsumptionRejection::Insufficient)
    );
}

#[test]
fn reservation_consumption_tracks_the_remaining_and_restores_never_below_zero() {
    let reservation = ReservationConsumption::new(dec("65.625"), dec("0"));
    assert_eq!(reservation.remaining(), dec("65.625"));
    let consumed = reservation.consume(dec("60"));
    assert_eq!(
        consumed.map(ReservationConsumption::remaining),
        Some(dec("5.625"))
    );
    assert_eq!(reservation.consume(dec("65.626")), None);
    let consumed = ReservationConsumption::new(dec("65.625"), dec("60"));
    assert_eq!(
        consumed
            .restore(dec("60"))
            .map(ReservationConsumption::consumed),
        Some(dec("0"))
    );
    assert_eq!(consumed.restore(dec("60.000001")), None);
    assert_eq!(consumed.restore(dec("-1")), None);
}
