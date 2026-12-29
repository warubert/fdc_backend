//! Domínio dos indicadores de vendas (ADR-035): datas, período e ticket médio. Sem I/O.

use super::order::OrderStatus;
use rust_decimal::{Decimal, RoundingStrategy};
use std::fmt;
use thiserror::Error;
use uuid::Uuid;

/// Dias de um período, inclusive as duas pontas.
pub const MAX_PERIOD_DAYS: i64 = 366;
const CURRENCY: &str = "BRL";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
#[error("sales period is invalid")]
pub struct PeriodError;

/// Dia do calendário (`AAAA-MM-DD`); o fuso é de quem o interpreta.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct LocalDate {
    year: i64,
    month: i64,
    day: i64,
}

impl LocalDate {
    pub fn parse(value: &str) -> Result<Self, PeriodError> {
        let bytes = value.as_bytes();
        let shaped = bytes.len() == 10
            && bytes.iter().enumerate().all(|(index, byte)| {
                if index == 4 || index == 7 {
                    *byte == b'-'
                } else {
                    byte.is_ascii_digit()
                }
            });
        if !shaped {
            return Err(PeriodError);
        }
        let number = |range: std::ops::Range<usize>| {
            value
                .get(range)
                .and_then(|part| part.parse::<i64>().ok())
                .ok_or(PeriodError)
        };
        let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let length = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return Err(PeriodError),
        };
        if year == 0 || !(1..=length).contains(&day) {
            return Err(PeriodError);
        }
        Ok(Self { year, month, day })
    }

    /// Dias desde 1970-01-01 (algoritmo civil do calendário gregoriano).
    fn epoch_day(self) -> i64 {
        let year = if self.month <= 2 {
            self.year - 1
        } else {
            self.year
        };
        let era = year.div_euclid(400);
        let year_of_era = year.rem_euclid(400);
        let month = (self.month + 9) % 12;
        let day_of_year = (153 * month + 2) / 5 + self.day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146_097 + day_of_era - 719_468
    }
}

impl fmt::Display for LocalDate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{:04}-{:02}-{:02}",
            self.year, self.month, self.day
        )
    }
}

/// Datas inclusivas, em ordem, de até [`MAX_PERIOD_DAYS`] dias.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Period {
    from: LocalDate,
    to: LocalDate,
}

impl Period {
    pub fn new(from: LocalDate, to: LocalDate) -> Result<Self, PeriodError> {
        let days = to.epoch_day() - from.epoch_day() + 1;
        if !(1..=MAX_PERIOD_DAYS).contains(&days) {
            return Err(PeriodError);
        }
        Ok(Self { from, to })
    }

    pub const fn from(&self) -> LocalDate {
        self.from
    }

    pub const fn to(&self) -> LocalDate {
        self.to
    }
}

/// Somas dos pedidos confirmados do período.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SalesTotals {
    pub orders: i64,
    pub total: Decimal,
    pub subtotal: Decimal,
    pub discount: Decimal,
    pub delivery_fee: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DailySales {
    /// `AAAA-MM-DD` no fuso da loja.
    pub date: String,
    pub orders: i64,
    pub total: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductSales {
    /// Nulo quando o produto foi apagado; o nome é o do pedido.
    pub product_id: Option<Uuid>,
    pub product_name: String,
    pub units: i64,
    /// Soma das linhas após desconto, sem frete.
    pub revenue: Decimal,
}

/// O que a persistência agrega.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MetricsData {
    pub sales: SalesTotals,
    pub by_status: Vec<(OrderStatus, i64, Decimal)>,
    pub daily: Vec<DailySales>,
    pub top_products: Vec<ProductSales>,
}

/// Indicadores de um período. Nenhum valor afirma pagamento recebido.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SalesMetrics {
    pub period: Period,
    pub timezone: String,
    pub currency: &'static str,
    pub sales: SalesTotals,
    /// Ausente sem vendas.
    pub average_order_value: Option<Decimal>,
    /// Sempre os quatro estados.
    pub by_status: Vec<(OrderStatus, i64, Decimal)>,
    pub daily: Vec<DailySales>,
    pub top_products: Vec<ProductSales>,
}

impl SalesMetrics {
    pub fn new(period: Period, timezone: String, data: MetricsData) -> Self {
        let average_order_value = (data.sales.orders > 0)
            .then(|| data.sales.total.checked_div(data.sales.orders.into()))
            .flatten()
            .map(|average| {
                average.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
            });
        let by_status = [
            OrderStatus::AwaitingPayment,
            OrderStatus::Confirmed,
            OrderStatus::Cancelled,
            OrderStatus::Expired,
        ]
        .into_iter()
        .map(|status| {
            data.by_status
                .iter()
                .find(|(found, _, _)| *found == status)
                .cloned()
                .unwrap_or((status, 0, Decimal::new(0, 2)))
        })
        .collect();
        Self {
            period,
            timezone,
            currency: CURRENCY,
            sales: data.sales,
            average_order_value,
            by_status,
            daily: data.daily,
            top_products: data.top_products,
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/sales/metrics.rs"]
mod tests;
