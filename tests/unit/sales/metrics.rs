use super::*;
use crate::sales::order::OrderStatus;
use rust_decimal::Decimal;

fn date(value: &str) -> LocalDate {
    LocalDate::parse(value).unwrap_or_else(|error| panic!("valid date {value}: {error}"))
}

#[test]
fn a_local_date_is_a_real_calendar_day_in_iso_form() {
    for valid in ["2026-01-01", "2026-12-31", "2028-02-29", "2000-02-29"] {
        assert_eq!(date(valid).to_string(), valid);
    }
    for invalid in [
        "",
        "2026-1-01",
        "26-01-01",
        "2026/01/01",
        "2026-13-01",
        "2026-00-10",
        "2026-04-31",
        "2027-02-29",
        "1900-02-29",
        "2026-01-00",
        "0000-01-01",
        "2026-01-01T00:00",
        "+026-01-01",
        "2026-01-+1",
    ] {
        assert!(LocalDate::parse(invalid).is_err(), "{invalid}");
    }
    assert!(date("2026-12-31") < date("2027-01-01"));
}

#[test]
fn a_period_is_ordered_and_covers_at_most_366_days() {
    let period = |from, to| Period::new(date(from), date(to));
    assert!(period("2026-12-01", "2026-12-01").is_ok());
    // Ano bissexto inteiro: 366 dias.
    assert!(period("2028-01-01", "2028-12-31").is_ok());
    assert!(period("2027-01-01", "2028-01-01").is_ok());
    assert!(period("2027-01-01", "2028-01-02").is_err());
    assert!(period("2026-12-02", "2026-12-01").is_err());
    let valid =
        period("2026-12-01", "2026-12-02").unwrap_or_else(|error| panic!("valid period: {error}"));
    assert_eq!(valid.from().to_string(), "2026-12-01");
    assert_eq!(valid.to().to_string(), "2026-12-02");
}

fn money(cents: i64) -> Decimal {
    Decimal::new(cents, 2)
}

fn data(orders: i64, total: Decimal) -> MetricsData {
    MetricsData {
        sales: SalesTotals {
            orders,
            total,
            subtotal: total,
            discount: money(0),
            delivery_fee: money(0),
        },
        costs: Some(costs(2, 1, 20_000, 7_550)),
        by_status: vec![(OrderStatus::Confirmed, orders, total)],
        daily: vec![DailySales {
            date: "2026-12-01".to_owned(),
            orders,
            total,
            costs: Some(SaleCosts::default()),
        }],
        top_products: vec![ProductSales {
            product_id: None,
            product_name: "Camiseta".to_owned(),
            units: 3,
            revenue: total,
            costs: Some(costs(2, 1, 20_000, 7_550)),
        }],
    }
}

fn costs(with: i64, without: i64, revenue: i64, cost: i64) -> SaleCosts {
    SaleCosts {
        units_with_cost: with,
        units_without_cost: without,
        revenue_with_cost: money(revenue),
        cost: money(cost),
    }
}

fn metrics(orders: i64, total: Decimal) -> SalesMetrics {
    let period = Period::new(date("2026-12-01"), date("2026-12-02"))
        .unwrap_or_else(|error| panic!("valid period: {error}"));
    SalesMetrics::new(
        period,
        "America/Sao_Paulo".to_owned(),
        data(orders, total),
        true,
    )
}

#[test]
fn the_average_order_value_rounds_half_away_from_zero() {
    assert_eq!(
        metrics(2, money(30_000)).average_order_value,
        Some(money(15_000))
    );
    assert_eq!(
        metrics(3, money(10_000)).average_order_value,
        Some(money(3_333))
    );
    // 0,25 / 10 = 0,025 → 0,03.
    assert_eq!(metrics(10, money(25)).average_order_value, Some(money(3)));
    assert_eq!(metrics(0, money(0)).average_order_value, None);
}

#[test]
fn every_status_is_reported_even_without_orders() {
    let report = metrics(2, money(30_000));
    let statuses: Vec<(&str, i64, Decimal)> = report
        .by_status
        .iter()
        .map(|(status, orders, total)| (status.key(), *orders, *total))
        .collect();
    assert_eq!(
        statuses,
        [
            ("awaiting_payment", 0, money(0)),
            ("confirmed", 2, money(30_000)),
            ("cancelled", 0, money(0)),
            ("expired", 0, money(0)),
        ]
    );
}

/// ADR-042: o lucro é das peças com custo; as demais ficam fora dos dois lados da conta.
#[test]
fn profit_and_margin_cover_only_the_units_with_cost() {
    let known = costs(2, 1, 20_000, 7_550);
    assert_eq!(known.profit(), Some(money(12_450)));
    assert_eq!(known.margin_percent(), Some(money(6_225)));
    // 1,00 de 3,00: 33,333… → 33,33; prejuízo é negativo.
    assert_eq!(costs(1, 0, 300, 200).margin_percent(), Some(money(3_333)));
    assert_eq!(costs(1, 0, 1_000, 1_500).profit(), Some(money(-500)));
    assert_eq!(
        costs(1, 0, 1_000, 1_500).margin_percent(),
        Some(money(-5_000))
    );
    // Sem nenhuma peça com custo o lucro é desconhecido, não zero.
    assert_eq!(costs(0, 4, 0, 0).profit(), None);
    assert_eq!(costs(0, 4, 0, 0).margin_percent(), None);
    // Peça dada de graça: há prejuízo, mas não há percentual.
    assert_eq!(costs(1, 0, 0, 500).profit(), Some(money(-500)));
    assert_eq!(costs(1, 0, 0, 500).margin_percent(), None);
}

#[test]
fn hidden_costs_leave_every_level_of_the_report_but_not_the_units() {
    let period = Period::new(date("2026-12-01"), date("2026-12-02"))
        .unwrap_or_else(|error| panic!("valid period: {error}"));
    let report = |show| SalesMetrics::new(period, "UTC".to_owned(), data(2, money(30_000)), show);
    let (shown, hidden) = (report(true), report(false));
    assert_eq!((shown.units, hidden.units), (3, 3));
    assert!(shown.costs.is_some() && shown.daily[0].costs.is_some());
    assert!(shown.top_products[0].costs.is_some());
    assert!(hidden.costs.is_none() && hidden.daily[0].costs.is_none());
    assert!(hidden.top_products[0].costs.is_none());
}
