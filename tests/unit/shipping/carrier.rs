use super::{CarrierRate, CarrierSettings, carrier_methods};
use crate::shipping::{
    PostalCode, QuoteInput, ShippingError, ShippingMethodRule, compute_carrier_quote,
    tests as domain,
};
use rust_decimal::Decimal;

fn decimal(value: &str) -> Decimal {
    value
        .parse()
        .unwrap_or_else(|error| panic!("valid decimal {value}: {error}"))
}

fn rate(name: &str, fee: &str, min_days: i64, max_days: i64) -> CarrierRate {
    CarrierRate {
        name: name.to_owned(),
        fee: decimal(fee),
        min_days,
        max_days,
    }
}

fn names(methods: &[ShippingMethodRule]) -> Vec<&str> {
    methods.iter().map(|method| method.name.as_str()).collect()
}

#[test]
fn the_carrier_needs_an_origin_only_when_enabled() {
    assert_eq!(
        CarrierSettings::new(false, None, None),
        Ok(CarrierSettings::default())
    );
    let settings = CarrierSettings::new(true, Some("50000-123"), Some(decimal("199.9")))
        .unwrap_or_else(|error| panic!("valid settings: {error}"));
    assert_eq!(
        settings.origin_postal_code.as_ref().map(PostalCode::as_str),
        Some("50000123")
    );
    assert_eq!(
        settings
            .free_shipping_min_subtotal
            .map(|minimum| minimum.to_string()),
        Some("199.90".to_owned())
    );
    for (enabled, origin, minimum) in [
        (true, None, None),
        (false, Some("5000012"), None),
        (true, Some("50000123"), Some("-1")),
        (true, Some("50000123"), Some("1.001")),
    ] {
        assert!(matches!(
            CarrierSettings::new(enabled, origin, minimum.map(decimal)),
            Err(ShippingError::Validation { .. })
        ));
    }
}

#[test]
fn rates_become_methods_from_the_cheapest_and_only_it_can_be_free() {
    let methods = carrier_methods(
        vec![
            rate("Correios SEDEX", "32.5", 1, 1),
            rate("Correios PAC", "18.61", 5, 7),
        ],
        Some(decimal("200.00")),
    );
    assert_eq!(names(&methods), ["Correios PAC", "Correios SEDEX"]);
    assert_eq!(methods[0].fee.to_string(), "18.61");
    assert_eq!(methods[1].fee.to_string(), "32.50");
    assert_eq!(
        methods[0].free_shipping_min_subtotal,
        Some(decimal("200.00"))
    );
    assert_eq!(methods[1].free_shipping_min_subtotal, None);
    // Dias úteis: o máximo ganha 2 dias a cada 5 ou fração; o mínimo não muda.
    let transit = |method: &ShippingMethodRule| (method.transit_min_days, method.transit_max_days);
    assert_eq!(transit(&methods[0]), (5, 11));
    assert_eq!(transit(&methods[1]), (1, 3));
}

#[test]
fn unusable_rates_are_dropped_one_by_one() {
    let methods = carrier_methods(
        vec![
            rate("Zero", "0", 1, 1),
            rate("Negativa", "-1", 1, 1),
            rate(" ", "10", 1, 1),
            rate("Invertida", "10", 3, 2),
            rate("Prazo negativo", "10", -1, 2),
            rate("Longa", "10", 1, 45),
            rate("Absurda", "10", 1, i64::MAX),
            rate("Cara", "10000000", 1, 1),
            rate("PAC", "20", 1, 2),
            rate("PAC", "19", 1, 2),
            rate("Arredondada", "10.005", 0, 0),
        ],
        None,
    );
    assert_eq!(names(&methods), ["Arredondada", "PAC"]);
    assert_eq!(methods[0].fee.to_string(), "10.01");
    assert_eq!(
        (methods[0].transit_min_days, methods[0].transit_max_days),
        (0, 0)
    );
    // Do nome repetido fica a mais barata.
    assert_eq!(methods[1].fee.to_string(), "19.00");

    let many = (1..=12)
        .map(|index| rate(&format!("M{index}"), &index.to_string(), 1, 1))
        .collect();
    let methods = carrier_methods(many, None);
    assert_eq!(methods.len(), 10);
    assert_eq!(methods[9].name, "M10");
}

#[test]
fn a_carrier_quote_has_no_region_and_adds_the_preparation_of_the_store() {
    let rules = domain::rules(2, vec![]);
    let postal_code =
        PostalCode::parse("69900000").unwrap_or_else(|error| panic!("postal code: {error}"));
    let input = QuoteInput {
        rules: &rules,
        rules_version: 7,
        postal_code: &postal_code,
        subtotal_after_discount: decimal("200"),
        timezone: "America/Sao_Paulo",
        now_unix: 1_798_470_000,
    };
    assert_eq!(compute_carrier_quote(input, &[]), None);

    let methods = carrier_methods(
        vec![rate("PAC", "18.61", 5, 7), rate("SEDEX", "32.50", 1, 1)],
        Some(decimal("200")),
    );
    let quote = compute_carrier_quote(input, &methods)
        .unwrap_or_else(|| panic!("the carrier serves any postal code"));
    assert_eq!(quote.region, None);
    assert_eq!(quote.rules_version, 7);
    let shown: Vec<_> = quote
        .options
        .iter()
        .map(|option| {
            (
                option.code,
                option.name.as_str(),
                option.fee.to_string(),
                option.min_days,
                option.max_days,
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (1, "PAC", "0.00".to_owned(), 7, 13),
            (2, "SEDEX", "32.50".to_owned(), 3, 5)
        ]
    );
}
