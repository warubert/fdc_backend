use super::{
    LocalDate, MAX_REGIONS, PostalCode, QuoteComputation, QuoteConditions, QuoteInput,
    RevalidationReason, ShippingError, ShippingMethodRule, ShippingRegionRule, ShippingRules,
    compute_quote, revalidation_reason, utc_offset_minutes,
};
use crate::storefront::BRAZILIAN_TIMEZONES;
use rust_decimal::Decimal;

pub(super) fn amount(value: &str) -> Decimal {
    Decimal::from_str_exact(value).unwrap_or_else(|error| panic!("test amount: {error}"))
}

pub(super) fn postal(value: &str) -> PostalCode {
    PostalCode::parse(value).unwrap_or_else(|error| panic!("test postal code: {error}"))
}

pub(super) fn method(
    name: &str,
    fee: &str,
    free: Option<&str>,
    min: i64,
    max: i64,
) -> ShippingMethodRule {
    ShippingMethodRule::new(name, amount(fee), free.map(amount), min, max)
        .unwrap_or_else(|error| panic!("test method: {error}"))
}

pub(super) fn region(
    name: &str,
    start: &str,
    end: &str,
    methods: Vec<ShippingMethodRule>,
) -> ShippingRegionRule {
    ShippingRegionRule::new(name, postal(start), postal(end), methods)
        .unwrap_or_else(|error| panic!("test region: {error}"))
}

pub(super) fn rules(preparation: i64, regions: Vec<ShippingRegionRule>) -> ShippingRules {
    ShippingRules::new(preparation, regions).unwrap_or_else(|error| panic!("test rules: {error}"))
}

fn standard() -> ShippingMethodRule {
    method("Padrão", "15", None, 1, 2)
}

fn invalid<T: std::fmt::Debug>(result: Result<T, ShippingError>) {
    assert!(
        matches!(result, Err(ShippingError::Validation { .. })),
        "{result:?}"
    );
}

#[test]
fn postal_codes_accept_only_eight_digits_with_an_optional_hyphen() {
    for raw in ["01310-100", "01310100", "  01310-100 "] {
        assert_eq!(postal(raw).as_str(), "01310100", "{raw:?}");
    }
    assert_eq!(postal("00000000").as_str(), "00000000");
    assert_eq!(postal("99999999").as_str(), "99999999");
    for raw in [
        "",
        "0131010",
        "013101000",
        "ABCDE-FGH",
        "0131-0100",
        "01310--100",
        "01310 100",
        "01310-10a",
        "０１３１０１００",
    ] {
        invalid(PostalCode::parse(raw));
    }
}

#[test]
fn methods_validate_name_money_and_transit() {
    let ok = method("  Padrão ", "15", Some("200.5"), 0, 60);
    assert_eq!(ok.name, "Padrão");
    assert_eq!(ok.fee.to_string(), "15.00");
    assert_eq!(
        ok.free_shipping_min_subtotal.map(|value| value.to_string()),
        Some("200.50".to_owned())
    );
    assert_eq!(
        method("X", "9999999.99", Some("0"), 0, 0).transit_max_days,
        0
    );
    assert_eq!(method("X", "1.000", None, 0, 0).fee.to_string(), "1.00");
    let long = "a".repeat(61);
    for name in ["", "   ", long.as_str()] {
        invalid(ShippingMethodRule::new(name, amount("1"), None, 1, 2));
    }
    assert!(ShippingMethodRule::new(&"á".repeat(60), amount("1"), None, 1, 2).is_ok());
    for fee in ["-0.01", "1.001", "10000000"] {
        invalid(ShippingMethodRule::new("X", amount(fee), None, 1, 2));
        invalid(ShippingMethodRule::new(
            "X",
            amount("1"),
            Some(amount(fee)),
            1,
            2,
        ));
    }
    for (min, max) in [(3, 2), (-1, 2), (0, 61), (61, 61)] {
        invalid(ShippingMethodRule::new("X", amount("1"), None, min, max));
    }
}

#[test]
fn regions_validate_name_range_and_methods() {
    let new = |name: &str, start: &str, end: &str, methods| {
        ShippingRegionRule::new(name, postal(start), postal(end), methods)
    };
    let single = new(" Centro ", "01000000", "01000000", vec![standard()]);
    assert_eq!(single.map(|region| region.name), Ok("Centro".to_owned()));
    let long = "a".repeat(81);
    for name in ["", " ", long.as_str()] {
        invalid(new(name, "01000000", "01999999", vec![standard()]));
    }
    invalid(new("A", "02000000", "01999999", vec![standard()]));
    invalid(new("A", "01000000", "01999999", Vec::new()));
    let many: Vec<_> = (0..6)
        .map(|index| method(&format!("M{index}"), "1", None, 1, 1))
        .collect();
    invalid(new("A", "01000000", "01999999", many.clone()));
    assert!(new("A", "01000000", "01999999", many[..5].to_vec()).is_ok());
    invalid(new(
        "A",
        "01000000",
        "01999999",
        vec![standard(), method(" Padrão ", "1", None, 1, 1)],
    ));
}

#[test]
fn rules_validate_limits_and_reject_overlapping_ranges() {
    let one = |name: &str, start: &str, end: &str| region(name, start, end, vec![standard()]);
    assert!(ShippingRules::new(0, Vec::new()).is_ok());
    assert!(ShippingRules::new(30, Vec::new()).is_ok());
    invalid(ShippingRules::new(31, Vec::new()));
    invalid(ShippingRules::new(-1, Vec::new()));

    let numbered = |count: usize| -> Vec<ShippingRegionRule> {
        (0..count)
            .map(|index| {
                let code = format!("{index:08}");
                one(&format!("R{index}"), &code, &code)
            })
            .collect()
    };
    assert!(ShippingRules::new(0, numbered(MAX_REGIONS)).is_ok());
    invalid(ShippingRules::new(0, numbered(MAX_REGIONS + 1)));
    invalid(ShippingRules::new(
        0,
        vec![
            one("A", "01000000", "01999999"),
            one("A", "03000000", "03999999"),
        ],
    ));

    // Adjacentes, informadas fora de ordem: válidas.
    assert!(
        ShippingRules::new(
            0,
            vec![
                one("B", "02000000", "02999999"),
                one("A", "01000000", "01999999"),
            ],
        )
        .is_ok()
    );
    for (first, second) in [
        // Borda compartilhada.
        (("01000000", "01999999"), ("01999999", "02999999")),
        // Faixa contida.
        (("01000000", "05999999"), ("01310000", "01319999")),
        (("01310000", "01319999"), ("01000000", "05999999")),
        (("01000000", "01000000"), ("01000000", "01000000")),
    ] {
        let result = ShippingRules::new(
            0,
            vec![one("Um", first.0, first.1), one("Dois", second.0, second.1)],
        );
        let Err(ShippingError::Overlap {
            first: left,
            second: right,
        }) = result
        else {
            panic!("overlap expected for {first:?} {second:?}: {result:?}");
        };
        let mut names = [left, right];
        names.sort();
        assert_eq!(names, ["Dois".to_owned(), "Um".to_owned()]);
    }
}

#[test]
fn every_store_timezone_has_a_fixed_offset() {
    let expected = |timezone: &str| match timezone {
        "America/Noronha" => -120,
        "America/Campo_Grande"
        | "America/Cuiaba"
        | "America/Porto_Velho"
        | "America/Boa_Vista"
        | "America/Manaus" => -240,
        "America/Eirunepe" | "America/Rio_Branco" => -300,
        _ => -180,
    };
    for timezone in BRAZILIAN_TIMEZONES {
        assert_eq!(
            utc_offset_minutes(timezone),
            expected(timezone),
            "{timezone}"
        );
    }
    assert_eq!(utc_offset_minutes("Europe/Lisbon"), -180);
}

#[test]
fn days_since_the_epoch_format_as_civil_dates() {
    for (days, expected) in [
        (0, "1970-01-01"),
        (19_782, "2024-02-29"),
        (19_783, "2024-03-01"),
        (20_818, "2026-12-31"),
        (20_819, "2027-01-01"),
    ] {
        assert_eq!(LocalDate(days).to_string(), expected);
    }
}

/// 2026-12-31T02:30:00Z.
const LATE_EVENING: i64 = 1_798_684_200;

fn quote(
    rules: &ShippingRules,
    code: &str,
    subtotal: &str,
    timezone: &str,
    now_unix: i64,
) -> Option<QuoteComputation> {
    compute_quote(QuoteInput {
        rules,
        rules_version: 7,
        postal_code: &postal(code),
        subtotal_after_discount: amount(subtotal),
        timezone,
        now_unix,
    })
}

fn served(preparation: i64, methods: Vec<ShippingMethodRule>) -> ShippingRules {
    rules(
        preparation,
        vec![region("Capital", "01000000", "01999999", methods)],
    )
}

fn quoted(rules: &ShippingRules, subtotal: &str, timezone: &str) -> QuoteComputation {
    quote(rules, "01310100", subtotal, timezone, LATE_EVENING)
        .unwrap_or_else(|| panic!("the postal code is served"))
}

#[test]
fn only_postal_codes_inside_a_range_are_quoted() {
    let rules = served(0, vec![standard()]);
    for (code, expected) in [
        ("00999999", false),
        ("01000000", true),
        ("01999999", true),
        ("02000000", false),
    ] {
        assert_eq!(
            quote(&rules, code, "10", "America/Sao_Paulo", LATE_EVENING).is_some(),
            expected,
            "{code}"
        );
    }
    let empty = ShippingRules::default();
    assert!(quote(&empty, "01310100", "10", "America/Sao_Paulo", LATE_EVENING).is_none());
}

#[test]
fn free_shipping_starts_exactly_at_the_minimum_subtotal() {
    let rules = served(
        0,
        vec![
            method("Padrão", "15", Some("200.00"), 1, 1),
            method("Sempre", "9", Some("0.00"), 1, 1),
            method("Zero", "0", None, 1, 1),
        ],
    );
    for (subtotal, fee, free) in [
        ("199.99", "15.00", false),
        ("200.00", "0.00", true),
        ("200.01", "0.00", true),
    ] {
        let options = quoted(&rules, subtotal, "America/Sao_Paulo").options;
        assert_eq!(options[0].fee.to_string(), fee, "{subtotal}");
        assert_eq!(options[0].free_shipping_applied, free, "{subtotal}");
        assert_eq!(options[0].configured_fee.to_string(), "15.00");
        assert_eq!(options[1].fee.to_string(), "0.00");
        assert!(options[1].free_shipping_applied);
        assert_eq!(options[2].fee.to_string(), "0.00");
        assert!(!options[2].free_shipping_applied);
    }
}

#[test]
fn the_amount_left_for_free_shipping_is_known_until_it_is_reached() {
    let rules = served(
        0,
        vec![
            method("Padrão", "15", Some("400.01"), 1, 1),
            method("Sem mínimo", "9", None, 1, 1),
            method("Sempre", "9", Some("0.00"), 1, 1),
        ],
    );
    for (subtotal, remaining) in [
        ("0", Some("400.01")),
        ("350.5", Some("49.51")),
        ("400.00", Some("0.01")),
        ("400.01", None),
        ("500.00", None),
    ] {
        let quote = quoted(&rules, subtotal, "America/Sao_Paulo");
        let left: Vec<Option<String>> = quote
            .options
            .iter()
            .map(|option| {
                quote
                    .free_shipping_remaining(option)
                    .map(|value| value.to_string())
            })
            .collect();
        assert_eq!(
            left,
            [remaining.map(str::to_owned), None, None],
            "{subtotal}"
        );
    }
}

#[test]
fn the_window_counts_calendar_days_from_the_day_after_in_the_store_timezone() {
    let zero = quoted(
        &served(0, vec![method("A", "1", None, 0, 0)]),
        "1",
        "America/Sao_Paulo",
    );
    // 23:30 de 30/12 em São Paulo.
    assert_eq!(zero.options[0].earliest_date.to_string(), "2026-12-31");
    assert_eq!(zero.options[0].latest_date.to_string(), "2026-12-31");
    assert_eq!((zero.options[0].min_days, zero.options[0].max_days), (0, 0));

    let rules = served(2, vec![method("A", "1", None, 2, 4)]);
    let option = quoted(&rules, "1", "America/Sao_Paulo").options.remove(0);
    assert_eq!((option.min_days, option.max_days), (4, 6));
    assert_eq!(option.earliest_date.to_string(), "2027-01-03");
    assert_eq!(option.latest_date.to_string(), "2027-01-05");

    let rules = served(1, vec![method("A", "1", None, 1, 1)]);
    let sao_paulo = quoted(&rules, "1", "America/Sao_Paulo");
    assert_eq!(sao_paulo.utc_offset_minutes, -180);
    assert_eq!(sao_paulo.options[0].earliest_date.to_string(), "2027-01-01");
    // 00:30 de 31/12 em Noronha.
    let noronha = quoted(&rules, "1", "America/Noronha");
    assert_eq!(noronha.utc_offset_minutes, -120);
    assert_eq!(noronha.options[0].earliest_date.to_string(), "2027-01-02");
}

#[test]
fn a_quote_is_a_reproducible_snapshot_valid_for_thirty_minutes() {
    let rules = served(
        2,
        vec![
            method("Padrão", "15", None, 2, 4),
            method("Expressa", "35", None, 1, 1),
        ],
    );
    let first = quoted(&rules, "50", "America/Sao_Paulo");
    assert_eq!(first, quoted(&rules, "50", "America/Sao_Paulo"));
    assert_eq!(first.issued_at, LATE_EVENING);
    assert_eq!(first.expires_at, LATE_EVENING + 1800);
    let region = first
        .region
        .as_ref()
        .unwrap_or_else(|| panic!("a table quote has a region"));
    assert_eq!(region.name, "Capital");
    assert_eq!(region.postal_code_start.as_str(), "01000000");
    assert_eq!(region.postal_code_end.as_str(), "01999999");
    assert_eq!(first.preparation_days, 2);
    assert_eq!(first.rules_version, 7);
    assert_eq!(first.timezone, "America/Sao_Paulo");
    assert_eq!(first.postal_code.as_str(), "01310100");
    assert_eq!(first.subtotal_after_discount.to_string(), "50.00");
    let codes: Vec<(u8, &str)> = first
        .options
        .iter()
        .map(|option| (option.code, option.name.as_str()))
        .collect();
    assert_eq!(codes, [(1, "Padrão"), (2, "Expressa")]);
}

#[test]
fn a_quote_is_revalidated_for_one_reason_by_priority() {
    let rules = served(0, vec![standard()]);
    let issued = quoted(&rules, "50", "America/Sao_Paulo");
    let same = postal("01310100");
    let other = postal("01310200");
    let unchanged = QuoteConditions {
        now_unix: issued.expires_at - 1,
        postal_code: &same,
        cart_fingerprint: &[1; 32],
        subtotal_after_discount: amount("50.00"),
        rules_version: 7,
    };
    let reason = |current| revalidation_reason(&issued, &[1; 32], current);
    assert_eq!(reason(unchanged), None);
    let expired = QuoteConditions {
        now_unix: issued.expires_at,
        ..unchanged
    };
    assert_eq!(reason(expired), Some(RevalidationReason::Expired));
    let moved = QuoteConditions {
        postal_code: &other,
        ..unchanged
    };
    assert_eq!(reason(moved), Some(RevalidationReason::PostalCodeChanged));
    for cart in [
        QuoteConditions {
            cart_fingerprint: &[2; 32],
            ..unchanged
        },
        QuoteConditions {
            subtotal_after_discount: amount("49.99"),
            ..unchanged
        },
    ] {
        assert_eq!(reason(cart), Some(RevalidationReason::CartChanged));
    }
    let changed = QuoteConditions {
        rules_version: 8,
        ..unchanged
    };
    assert_eq!(reason(changed), Some(RevalidationReason::RulesChanged));

    let everything = QuoteConditions {
        now_unix: issued.expires_at,
        postal_code: &other,
        cart_fingerprint: &[2; 32],
        subtotal_after_discount: amount("1"),
        rules_version: 8,
    };
    assert_eq!(reason(everything), Some(RevalidationReason::Expired));
    let not_expired = QuoteConditions {
        now_unix: issued.issued_at,
        ..everything
    };
    assert_eq!(
        reason(not_expired),
        Some(RevalidationReason::PostalCodeChanged)
    );
    assert_eq!(
        reason(QuoteConditions {
            postal_code: &same,
            ..not_expired
        }),
        Some(RevalidationReason::CartChanged)
    );
}
