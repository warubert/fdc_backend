use super::{EntryCost, Valuation, ValuationError};
use rust_decimal::Decimal;
use std::str::FromStr;

fn d(value: &str) -> Decimal {
    Decimal::from_str(value).unwrap_or_else(|error| panic!("valid decimal {value}: {error}"))
}

fn empty() -> Valuation {
    Valuation::new(Decimal::ZERO, None)
        .unwrap_or_else(|error| panic!("empty valuation should be valid: {error}"))
}

fn valued(quantity: &str, value: &str, average: &str) -> Valuation {
    Valuation::new(d(quantity), Some((d(value), d(average))))
        .unwrap_or_else(|error| panic!("valued state should be valid: {error}"))
}

fn uncosted(quantity: &str) -> Valuation {
    Valuation::new(d(quantity), None)
        .unwrap_or_else(|error| panic!("uncosted state should be valid: {error}"))
}

#[test]
fn inbound_with_cost_on_empty_item_defines_average_cost() {
    let change = empty()
        .movement(d("10"), d("10"), Some(EntryCost::UnitCost(d("20.00"))))
        .unwrap_or_else(|error| panic!("inbound should be valued: {error}"));

    assert_eq!(change.valuation.quantity(), d("10"));
    assert_eq!(change.valuation.stock_value(), Some(d("200.00")));
    assert_eq!(change.valuation.average_unit_cost(), Some(d("20")));
    assert_eq!(change.delta.value_delta, Some(d("200.00")));
    assert_eq!(change.delta.unit_cost, Some(d("20")));
    assert!(change.opening.is_none());
}

#[test]
fn second_inbound_recalculates_weighted_average() {
    let change = valued("10", "200.00", "20")
        .movement(d("30"), d("30"), Some(EntryCost::UnitCost(d("24.00"))))
        .unwrap_or_else(|error| panic!("inbound should be valued: {error}"));

    assert_eq!(change.valuation.quantity(), d("40"));
    assert_eq!(change.valuation.stock_value(), Some(d("920.00")));
    assert_eq!(change.valuation.average_unit_cost(), Some(d("23")));
    assert_eq!(change.delta.value_delta, Some(d("720.00")));
}

#[test]
fn outbound_and_negative_adjustment_remove_value_at_average_cost() {
    let outbound = valued("40", "920.00", "23")
        .movement(d("-5"), d("-5"), None)
        .unwrap_or_else(|error| panic!("outbound should be valued: {error}"));
    assert_eq!(outbound.delta.value_delta, Some(d("-115.00")));
    assert_eq!(outbound.delta.unit_cost, Some(d("23")));
    assert_eq!(outbound.valuation.stock_value(), Some(d("805.00")));
    assert_eq!(outbound.valuation.average_unit_cost(), Some(d("23")));

    let adjustment = outbound
        .valuation
        .movement(d("-1"), d("-1"), None)
        .unwrap_or_else(|error| panic!("negative adjustment should be valued: {error}"));
    assert_eq!(adjustment.delta.value_delta, Some(d("-23.00")));
    assert_eq!(adjustment.valuation.stock_value(), Some(d("782.00")));
    assert_eq!(adjustment.valuation.average_unit_cost(), Some(d("23")));
}

#[test]
fn outbound_that_empties_stock_takes_the_remaining_value() {
    let change = valued("3", "100.00", "33.333333")
        .movement(d("-3"), d("-3"), None)
        .unwrap_or_else(|error| panic!("outbound should be valued: {error}"));

    assert_eq!(change.delta.value_delta, Some(d("-100.00")));
    assert_eq!(change.valuation.quantity(), Decimal::ZERO);
    assert_eq!(change.valuation.stock_value(), Some(Decimal::ZERO));
    assert_eq!(change.valuation.average_unit_cost(), Some(d("33.333333")));
}

#[test]
fn inexact_average_cost_keeps_value_consistent_in_cents() {
    let start = empty()
        .movement(d("3"), d("3"), Some(EntryCost::Value(d("100.00"))))
        .unwrap_or_else(|error| panic!("inbound should be valued: {error}"));
    assert_eq!(start.valuation.average_unit_cost(), Some(d("33.333333")));
    assert_eq!(start.delta.unit_cost, Some(d("33.333333")));

    let first = start
        .valuation
        .movement(d("-1"), d("-1"), None)
        .unwrap_or_else(|error| panic!("outbound should be valued: {error}"));
    assert_eq!(first.delta.value_delta, Some(d("-33.33")));

    let rest = first
        .valuation
        .movement(d("-2"), d("-2"), None)
        .unwrap_or_else(|error| panic!("outbound should be valued: {error}"));
    assert_eq!(rest.delta.value_delta, Some(d("-66.67")));
    assert_eq!(rest.valuation.stock_value(), Some(Decimal::ZERO));
}

#[test]
fn positive_adjustment_and_inbound_without_cost_use_current_average() {
    let adjustment = valued("40", "920.00", "23")
        .movement(d("2"), d("2"), None)
        .unwrap_or_else(|error| panic!("positive adjustment should be valued: {error}"));
    assert_eq!(adjustment.delta.value_delta, Some(d("46.00")));
    assert_eq!(adjustment.delta.unit_cost, Some(d("23")));
    assert_eq!(adjustment.valuation.stock_value(), Some(d("966.00")));
    assert_eq!(adjustment.valuation.average_unit_cost(), Some(d("23")));
    assert!(adjustment.opening.is_none());
}

#[test]
fn unit_cost_on_outbound_or_negative_adjustment_is_rejected() {
    let result = valued("40", "920.00", "23").movement(
        d("-5"),
        d("-5"),
        Some(EntryCost::UnitCost(d("10.00"))),
    );
    assert_eq!(result.err(), Some(ValuationError::Validation));
}

#[test]
fn inbound_with_cost_after_empty_stock_defines_new_average() {
    let change = valued("0", "0.00", "23")
        .movement(d("5"), d("5"), Some(EntryCost::UnitCost(d("30.00"))))
        .unwrap_or_else(|error| panic!("inbound should be valued: {error}"));

    assert_eq!(change.valuation.stock_value(), Some(d("150.00")));
    assert_eq!(change.valuation.average_unit_cost(), Some(d("30")));
    assert!(change.opening.is_none());
}

#[test]
fn movement_without_cost_on_uncosted_item_stays_without_value() {
    let inbound = uncosted("10")
        .movement(d("5"), d("5"), None)
        .unwrap_or_else(|error| panic!("inbound should be accepted: {error}"));
    assert_eq!(inbound.valuation.quantity(), d("15"));
    assert_eq!(inbound.valuation.stock_value(), None);
    assert_eq!(inbound.valuation.average_unit_cost(), None);
    assert_eq!(inbound.delta.value_delta, None);
    assert_eq!(inbound.delta.unit_cost, None);

    let outbound = inbound
        .valuation
        .movement(d("-15"), d("-15"), None)
        .unwrap_or_else(|error| panic!("outbound should be accepted: {error}"));
    assert_eq!(outbound.valuation.quantity(), Decimal::ZERO);
    assert_eq!(outbound.valuation.stock_value(), None);
    assert_eq!(outbound.delta.value_delta, None);
}

#[test]
fn inbound_with_cost_values_existing_uncosted_stock_automatically() {
    let change = uncosted("10")
        .movement(d("30"), d("30"), Some(EntryCost::UnitCost(d("24.00"))))
        .unwrap_or_else(|error| panic!("inbound should be valued: {error}"));

    let opening = change
        .opening
        .unwrap_or_else(|| panic!("existing stock should be valued automatically"));
    assert_eq!(opening.quantity, d("10"));
    assert_eq!(opening.unit_cost, d("24"));
    assert_eq!(opening.value, d("240.00"));
    assert_eq!(change.delta.value_delta, Some(d("720.00")));
    assert_eq!(change.valuation.quantity(), d("40"));
    assert_eq!(change.valuation.stock_value(), Some(d("960.00")));
    assert_eq!(change.valuation.average_unit_cost(), Some(d("24")));
}

#[test]
fn procurement_value_is_converted_to_base_unit_cost() {
    // 150 cm recebidos por R$ 30,00 em material de base `m`: 1,5 m a R$ 20,00/m.
    let change = uncosted("2")
        .movement(d("1.5"), d("150"), Some(EntryCost::Value(d("30.00"))))
        .unwrap_or_else(|error| panic!("inbound should be valued: {error}"));

    assert_eq!(change.delta.unit_cost, Some(d("20")));
    let opening = change
        .opening
        .unwrap_or_else(|| panic!("existing stock should be valued automatically"));
    assert_eq!(opening.value, d("40.00"));
    assert_eq!(change.valuation.stock_value(), Some(d("70.00")));
    assert_eq!(change.valuation.average_unit_cost(), Some(d("20")));
}

#[test]
fn manual_unit_cost_uses_the_informed_unit() {
    // 200 cm a R$ 0,25/cm = R$ 50,00 por 2 m.
    let change = empty()
        .movement(d("2"), d("200"), Some(EntryCost::UnitCost(d("0.25"))))
        .unwrap_or_else(|error| panic!("inbound should be valued: {error}"));

    assert_eq!(change.delta.value_delta, Some(d("50.00")));
    assert_eq!(change.delta.unit_cost, Some(d("25")));
    assert_eq!(change.valuation.average_unit_cost(), Some(d("25")));
}

#[test]
fn entry_value_uses_half_even_rounding() {
    // 1 × 0,125 = 0,125 → 0,12 (metade para o par); 1 × 0,135 → 0,14.
    let low = empty()
        .movement(d("1"), d("1"), Some(EntryCost::UnitCost(d("0.125"))))
        .unwrap_or_else(|error| panic!("inbound should be valued: {error}"));
    assert_eq!(low.delta.value_delta, Some(d("0.12")));
    let high = empty()
        .movement(d("1"), d("1"), Some(EntryCost::UnitCost(d("0.135"))))
        .unwrap_or_else(|error| panic!("inbound should be valued: {error}"));
    assert_eq!(high.delta.value_delta, Some(d("0.14")));
}

#[test]
fn manual_opening_values_existing_stock_once() {
    let opened = uncosted("10")
        .open(d("24.00"), d("10"))
        .unwrap_or_else(|error| panic!("opening valuation should be accepted: {error}"));

    assert_eq!(opened.opening.quantity, d("10"));
    assert_eq!(opened.opening.unit_cost, d("24"));
    assert_eq!(opened.opening.value, d("240.00"));
    assert_eq!(opened.valuation.stock_value(), Some(d("240.00")));
    assert_eq!(opened.valuation.average_unit_cost(), Some(d("24")));

    assert_eq!(
        opened.valuation.open(d("25.00"), d("10")).err(),
        Some(ValuationError::AlreadyValued)
    );
}

#[test]
fn manual_opening_in_another_unit_derives_base_unit_cost() {
    // Saldo de 3 m informado como 300 cm a R$ 0,1111/cm = R$ 33,33; custo-base 11,11/m.
    let opened = uncosted("3")
        .open(d("0.1111"), d("300"))
        .unwrap_or_else(|error| panic!("opening valuation should be accepted: {error}"));

    assert_eq!(opened.opening.value, d("33.33"));
    assert_eq!(opened.opening.unit_cost, d("11.11"));
    assert_eq!(opened.valuation.average_unit_cost(), Some(d("11.11")));
}

#[test]
fn manual_opening_rejects_empty_stock_and_invalid_cost() {
    assert_eq!(
        empty().open(d("10"), Decimal::ZERO).err(),
        Some(ValuationError::EmptyStock)
    );
    assert_eq!(
        uncosted("5").open(d("-1"), d("5")).err(),
        Some(ValuationError::Validation)
    );
    assert_eq!(
        uncosted("5").open(d("1.0000001"), d("5")).err(),
        Some(ValuationError::Precision)
    );
}

#[test]
fn revaluation_changes_only_value_and_average() {
    let revalued = valued("40", "960.00", "24")
        .revalue(d("880.00"))
        .unwrap_or_else(|error| panic!("revaluation should be accepted: {error}"));

    assert_eq!(revalued.valuation.quantity(), d("40"));
    assert_eq!(revalued.valuation.stock_value(), Some(d("880.00")));
    assert_eq!(revalued.valuation.average_unit_cost(), Some(d("22.000000")));
    assert_eq!(revalued.revaluation.value_before, d("960.00"));
    assert_eq!(revalued.revaluation.value_after, d("880.00"));
    assert_eq!(revalued.revaluation.value_delta, d("-80.00"));
    assert_eq!(revalued.revaluation.average_unit_cost_after, d("22"));
}

#[test]
fn revaluation_rejects_uncosted_empty_negative_equal_and_excess_scale() {
    assert_eq!(
        uncosted("10").revalue(d("10.00")).err(),
        Some(ValuationError::NoCost)
    );
    assert_eq!(
        valued("0", "0", "24").revalue(d("10.00")).err(),
        Some(ValuationError::EmptyStock)
    );
    let item = valued("40", "960.00", "24");
    assert_eq!(
        item.revalue(d("-1.00")).err(),
        Some(ValuationError::Validation)
    );
    assert_eq!(
        item.revalue(d("960.00")).err(),
        Some(ValuationError::Validation)
    );
    assert_eq!(
        item.revalue(d("1.001")).err(),
        Some(ValuationError::Precision)
    );
}

#[test]
fn entry_cost_rejects_negative_and_excess_scale() {
    assert_eq!(
        empty()
            .movement(d("1"), d("1"), Some(EntryCost::UnitCost(d("-0.01"))))
            .err(),
        Some(ValuationError::Validation)
    );
    assert_eq!(
        empty()
            .movement(d("1"), d("1"), Some(EntryCost::UnitCost(d("0.0000001"))))
            .err(),
        Some(ValuationError::Precision)
    );
    assert_eq!(
        empty()
            .movement(d("1"), d("1"), Some(EntryCost::Value(d("1.001"))))
            .err(),
        Some(ValuationError::Precision)
    );
}

#[test]
fn state_rejects_value_without_stock_and_excess_scale() {
    assert_eq!(
        Valuation::new(Decimal::ZERO, Some((d("1.00"), d("1")))).err(),
        Some(ValuationError::Validation)
    );
    assert_eq!(
        Valuation::new(d("1"), Some((d("1.001"), d("1")))).err(),
        Some(ValuationError::Precision)
    );
    assert_eq!(
        Valuation::new(d("1"), Some((d("1.00"), d("1.0000001")))).err(),
        Some(ValuationError::Precision)
    );
    assert_eq!(
        Valuation::new(d("-1"), None).err(),
        Some(ValuationError::Validation)
    );
}

#[test]
fn value_in_stock_always_equals_the_sum_of_recorded_values() {
    let mut total = Decimal::ZERO;
    let mut state = uncosted("7");
    let steps: [(&str, &str, Option<EntryCost>); 6] = [
        ("3", "3", Some(EntryCost::UnitCost(d("10.10")))),
        ("-4", "-4", None),
        ("2", "2", None),
        ("5", "5", Some(EntryCost::Value(d("51.23")))),
        ("-1", "-1", None),
        ("-12", "-12", None),
    ];
    for (delta, input, cost) in steps {
        let change = state
            .movement(d(delta), d(input), cost)
            .unwrap_or_else(|error| panic!("movement should be applied: {error}"));
        total += change
            .opening
            .as_ref()
            .map_or(Decimal::ZERO, |opening| opening.value);
        total += change.delta.value_delta.unwrap_or(Decimal::ZERO);
        assert_eq!(change.valuation.stock_value(), Some(total));
        state = change.valuation;
    }
    assert_eq!(state.quantity(), Decimal::ZERO);
    assert_eq!(state.stock_value(), Some(Decimal::ZERO));
}

#[test]
fn idempotent_replay_compares_the_informed_entry_cost() {
    let cost = d("0.125");
    // Entrada com custo informado: o valor gravado (0,12) é derivado; compara-se o informado.
    assert!(EntryCost::matches_recorded(
        Some(EntryCost::UnitCost(cost)),
        Some(cost),
        Some(d("0.12"))
    ));
    assert!(!EntryCost::matches_recorded(
        Some(EntryCost::UnitCost(d("0.13"))),
        Some(cost),
        Some(d("0.12"))
    ));
    assert!(!EntryCost::matches_recorded(
        None,
        Some(cost),
        Some(d("0.12"))
    ));
    assert!(!EntryCost::matches_recorded(
        Some(EntryCost::UnitCost(cost)),
        None,
        Some(d("23.00"))
    ));
    // Sem custo informado: o valor pelo custo médio não participa da comparação.
    assert!(EntryCost::matches_recorded(None, None, Some(d("23.00"))));
    assert!(EntryCost::matches_recorded(None, None, None));
    // Valor do Procurement: compara-se o valor.
    assert!(EntryCost::matches_recorded(
        Some(EntryCost::Value(d("27.00"))),
        None,
        Some(d("27.00"))
    ));
    assert!(!EntryCost::matches_recorded(
        Some(EntryCost::Value(d("27.00"))),
        None,
        Some(d("28.00"))
    ));
}

#[test]
fn informed_unit_cost_is_validated_before_reaching_storage() {
    assert_eq!(
        EntryCost::informed(d("0.25")),
        Ok(EntryCost::UnitCost(d("0.25")))
    );
    assert_eq!(EntryCost::informed(d("0")), Ok(EntryCost::UnitCost(d("0"))));
    assert_eq!(
        EntryCost::informed(d("-0.01")),
        Err(ValuationError::Validation)
    );
    assert_eq!(
        EntryCost::informed(d("0.0000001")),
        Err(ValuationError::Precision)
    );
}
