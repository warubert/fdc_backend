//! Domínio de Shipping (ADR-033): regras de entrega por faixa de CEP e cotação de frete.
//! Dinheiro é `Decimal` em BRL com duas casas; prazos são dias corridos; nada aqui faz I/O.

use rust_decimal::Decimal;
use std::{collections::HashSet, fmt};
use thiserror::Error;

pub mod application;
pub mod carrier;
pub mod carrier_service;
pub mod infrastructure;
pub mod shipment;
pub mod shipments;

pub const MAX_REGIONS: usize = 200;
pub const MAX_METHODS_PER_REGION: usize = 5;
pub const MAX_PREPARATION_DAYS: u16 = 30;
pub const MAX_TRANSIT_DAYS: u16 = 60;
/// Validade fixa de uma cotação: 30 minutos.
pub const QUOTE_TTL_SECONDS: i64 = 30 * 60;
const SECONDS_PER_DAY: i64 = 86_400;
const MAX_REGION_NAME_CHARS: usize = 80;
const MAX_METHOD_NAME_CHARS: usize = 60;
/// 9.999.999,99, o teto de `NUMERIC(12,2)` usado pelo projeto para tarifas.
const MAX_AMOUNT_CENTS: i64 = 999_999_999;
/// Moeda de todos os valores de frete.
pub const CURRENCY: &str = "BRL";

#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum ShippingError {
    #[error("shipping input is invalid: {field}")]
    Validation { field: &'static str },
    /// Nomes das duas regiões cujas faixas compartilham ao menos um CEP.
    #[error("shipping regions overlap")]
    Overlap { first: String, second: String },
}

const fn invalid(field: &'static str) -> ShippingError {
    ShippingError::Validation { field }
}

/// CEP de 8 dígitos; a ordem lexicográfica é a numérica.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct PostalCode(String);

impl PostalCode {
    /// Aceita `NNNNNNNN` ou `NNNNN-NNN`, com espaços nas pontas.
    pub fn parse(raw: &str) -> Result<Self, ShippingError> {
        let raw = raw.trim();
        let digits = match (raw.get(..5), raw.get(5..6), raw.get(6..)) {
            (Some(head), Some("-"), Some(tail)) if raw.len() == 9 => format!("{head}{tail}"),
            _ => raw.to_owned(),
        };
        (digits.len() == 8 && digits.bytes().all(|byte| byte.is_ascii_digit()))
            .then_some(Self(digits))
            .ok_or(invalid("postal_code"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Os 5 primeiros dígitos, o único trecho que vai para log.
    pub fn prefix(&self) -> &str {
        self.0.get(..5).unwrap_or_default()
    }
}

/// Nome aparado, de 1 a `max` caracteres.
fn name(raw: &str, max: usize, field: &'static str) -> Result<String, ShippingError> {
    let name = raw.trim();
    (1..=max)
        .contains(&name.chars().count())
        .then(|| name.to_owned())
        .ok_or(invalid(field))
}

/// Valor não negativo, com no máximo duas casas, devolvido com exatamente duas.
fn money(value: Decimal, field: &'static str) -> Result<Decimal, ShippingError> {
    let mut value = value.normalize();
    if value < Decimal::ZERO || value.scale() > 2 || value > Decimal::new(MAX_AMOUNT_CENTS, 2) {
        return Err(invalid(field));
    }
    value.rescale(2);
    Ok(value)
}

fn days(value: i64, max: u16, field: &'static str) -> Result<u16, ShippingError> {
    u16::try_from(value)
        .ok()
        .filter(|value| *value <= max)
        .ok_or(invalid(field))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShippingMethodRule {
    pub name: String,
    pub fee: Decimal,
    pub free_shipping_min_subtotal: Option<Decimal>,
    pub transit_min_days: u16,
    pub transit_max_days: u16,
}

impl ShippingMethodRule {
    pub fn new(
        raw_name: &str,
        fee: Decimal,
        free_shipping_min_subtotal: Option<Decimal>,
        transit_min_days: i64,
        transit_max_days: i64,
    ) -> Result<Self, ShippingError> {
        let transit_min_days = days(transit_min_days, MAX_TRANSIT_DAYS, "transit_min_days")?;
        let transit_max_days = days(transit_max_days, MAX_TRANSIT_DAYS, "transit_max_days")?;
        if transit_min_days > transit_max_days {
            return Err(invalid("transit_min_days"));
        }
        Ok(Self {
            name: name(raw_name, MAX_METHOD_NAME_CHARS, "method_name")?,
            fee: money(fee, "fee")?,
            free_shipping_min_subtotal: free_shipping_min_subtotal
                .map(|value| money(value, "free_shipping_min_subtotal"))
                .transpose()?,
            transit_min_days,
            transit_max_days,
        })
    }
}

/// Faixa fechada de CEP com suas modalidades, na ordem informada.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShippingRegionRule {
    pub name: String,
    pub postal_code_start: PostalCode,
    pub postal_code_end: PostalCode,
    pub methods: Vec<ShippingMethodRule>,
}

impl ShippingRegionRule {
    pub fn new(
        raw_name: &str,
        postal_code_start: PostalCode,
        postal_code_end: PostalCode,
        methods: Vec<ShippingMethodRule>,
    ) -> Result<Self, ShippingError> {
        let name = name(raw_name, MAX_REGION_NAME_CHARS, "region_name")?;
        if postal_code_start > postal_code_end {
            return Err(invalid("postal_code_range"));
        }
        if !(1..=MAX_METHODS_PER_REGION).contains(&methods.len()) {
            return Err(invalid("methods"));
        }
        let mut names = HashSet::new();
        if !methods
            .iter()
            .all(|method| names.insert(method.name.as_str()))
        {
            return Err(invalid("method_name"));
        }
        Ok(Self {
            name,
            postal_code_start,
            postal_code_end,
            methods,
        })
    }

    pub fn contains(&self, postal_code: &PostalCode) -> bool {
        (&self.postal_code_start..=&self.postal_code_end).contains(&postal_code)
    }
}

/// Configuração de entrega de uma loja; vazia é válida e não atende CEP algum.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ShippingRules {
    pub preparation_days: u16,
    pub regions: Vec<ShippingRegionRule>,
}

impl ShippingRules {
    pub fn new(
        preparation_days: i64,
        regions: Vec<ShippingRegionRule>,
    ) -> Result<Self, ShippingError> {
        let rules = Self {
            preparation_days: days(preparation_days, MAX_PREPARATION_DAYS, "preparation_days")?,
            regions,
        };
        rules.validate()?;
        Ok(rules)
    }

    /// Limites do conjunto: quantidade, nomes únicos e nenhum CEP em duas regiões.
    pub fn validate(&self) -> Result<(), ShippingError> {
        if self.preparation_days > MAX_PREPARATION_DAYS {
            return Err(invalid("preparation_days"));
        }
        if self.regions.len() > MAX_REGIONS {
            return Err(invalid("regions"));
        }
        let mut names = HashSet::new();
        if !self
            .regions
            .iter()
            .all(|region| names.insert(region.name.as_str()))
        {
            return Err(invalid("region_name"));
        }
        let mut ordered: Vec<&ShippingRegionRule> = self.regions.iter().collect();
        ordered.sort_by(|left, right| left.postal_code_start.cmp(&right.postal_code_start));
        // Ordenadas pelo início, basta comparar vizinhas: faixas fechadas.
        let overlap = ordered
            .windows(2)
            .find(|pair| pair[1].postal_code_start <= pair[0].postal_code_end);
        match overlap {
            Some(pair) => Err(ShippingError::Overlap {
                first: pair[0].name.clone(),
                second: pair[1].name.clone(),
            }),
            None => Ok(()),
        }
    }

    pub fn region_for(&self, postal_code: &PostalCode) -> Option<&ShippingRegionRule> {
        self.regions
            .iter()
            .find(|region| region.contains(postal_code))
    }
}

/// Deslocamento fixo, em minutos, dos fusos aceitos pela loja. O Brasil não tem horário de
/// verão desde 2019 (ADR-033); fuso desconhecido usa `America/Sao_Paulo`.
pub fn utc_offset_minutes(timezone: &str) -> i16 {
    match timezone {
        "America/Noronha" => -120,
        "America/Campo_Grande"
        | "America/Cuiaba"
        | "America/Porto_Velho"
        | "America/Boa_Vista"
        | "America/Manaus" => -240,
        "America/Eirunepe" | "America/Rio_Branco" => -300,
        _ => -180,
    }
}

/// Data do calendário civil em dias desde 1970-01-01; exibida como `AAAA-MM-DD`.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct LocalDate(pub i64);

impl fmt::Display for LocalDate {
    /// Algoritmo `civil_from_days` de Howard Hinnant (calendário gregoriano).
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let shifted = self.0 + 719_468;
        let era = shifted.div_euclid(146_097);
        let day_of_era = shifted.rem_euclid(146_097);
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        // Mês contado a partir de março.
        let shifted_month = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
        let month = if shifted_month < 10 {
            shifted_month + 3
        } else {
            shifted_month - 9
        };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        write!(formatter, "{year:04}-{month:02}-{day:02}")
    }
}

/// Entrada do cálculo: regras vigentes, destino, subtotal comprável após cupom, fuso da loja
/// e o instante da emissão.
#[derive(Clone, Copy, Debug)]
pub struct QuoteInput<'a> {
    pub rules: &'a ShippingRules,
    pub rules_version: i64,
    pub postal_code: &'a PostalCode,
    pub subtotal_after_discount: Decimal,
    pub timezone: &'a str,
    pub now_unix: i64,
}

/// Uma modalidade cotada. `code` é a posição dela na cotação, a partir de 1.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QuoteOption {
    pub code: u8,
    pub name: String,
    pub configured_fee: Decimal,
    pub free_shipping_min_subtotal: Option<Decimal>,
    pub fee: Decimal,
    pub free_shipping_applied: bool,
    pub transit_min_days: u16,
    pub transit_max_days: u16,
    /// Dias corridos com o preparo, contados a partir do dia seguinte.
    pub min_days: u16,
    pub max_days: u16,
    pub earliest_date: LocalDate,
    pub latest_date: LocalDate,
}

/// A região da tabela que atendeu o CEP, como estava na emissão.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QuotedRegion {
    pub name: String,
    pub postal_code_start: PostalCode,
    pub postal_code_end: PostalCode,
}

/// Snapshot de uma cotação: tudo o que foi informado ao comprador e o que o produziu.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QuoteComputation {
    pub postal_code: PostalCode,
    /// `None` na cotação da transportadora.
    pub region: Option<QuotedRegion>,
    pub preparation_days: u16,
    pub rules_version: i64,
    pub timezone: String,
    pub utc_offset_minutes: i16,
    pub subtotal_after_discount: Decimal,
    pub options: Vec<QuoteOption>,
    pub issued_at: i64,
    pub expires_at: i64,
}

impl QuoteComputation {
    /// Quanto falta para a modalidade sair grátis. `None` sem mínimo ou com frete já grátis.
    pub fn free_shipping_remaining(&self, option: &QuoteOption) -> Option<Decimal> {
        if option.free_shipping_applied {
            return None;
        }
        option
            .free_shipping_min_subtotal
            .map(|minimum| minimum - self.subtotal_after_discount)
    }
}

/// `None` quando nenhuma região atende o CEP.
pub fn compute_quote(input: QuoteInput<'_>) -> Option<QuoteComputation> {
    let region = input.rules.region_for(input.postal_code)?;
    let quoted = QuotedRegion {
        name: region.name.clone(),
        postal_code_start: region.postal_code_start.clone(),
        postal_code_end: region.postal_code_end.clone(),
    };
    Some(snapshot(input, Some(quoted), &region.methods))
}

/// Cotação com as modalidades da transportadora, sem região (ADR-039); `None` sem modalidade.
pub fn compute_carrier_quote(
    input: QuoteInput<'_>,
    methods: &[ShippingMethodRule],
) -> Option<QuoteComputation> {
    (!methods.is_empty()).then(|| snapshot(input, None, methods))
}

fn snapshot(
    input: QuoteInput<'_>,
    region: Option<QuotedRegion>,
    methods: &[ShippingMethodRule],
) -> QuoteComputation {
    let preparation_days = input.rules.preparation_days;
    let utc_offset_minutes = utc_offset_minutes(input.timezone);
    let local_day = input
        .now_unix
        .saturating_add(i64::from(utc_offset_minutes) * 60)
        .div_euclid(SECONDS_PER_DAY);
    let mut subtotal = input.subtotal_after_discount;
    subtotal.rescale(2);
    let options = methods
        .iter()
        .zip(1_u8..)
        .map(|(method, code)| {
            let free_shipping_applied = method
                .free_shipping_min_subtotal
                .is_some_and(|minimum| subtotal >= minimum);
            let fee = if free_shipping_applied {
                Decimal::new(0, 2)
            } else {
                method.fee
            };
            let min_days = preparation_days.saturating_add(method.transit_min_days);
            let max_days = preparation_days.saturating_add(method.transit_max_days);
            // A contagem começa no dia seguinte: prazo zero também é o dia seguinte.
            let date = |days: u16| LocalDate(local_day + i64::from(days.max(1)));
            QuoteOption {
                code,
                name: method.name.clone(),
                configured_fee: method.fee,
                free_shipping_min_subtotal: method.free_shipping_min_subtotal,
                fee,
                free_shipping_applied,
                transit_min_days: method.transit_min_days,
                transit_max_days: method.transit_max_days,
                min_days,
                max_days,
                earliest_date: date(min_days),
                latest_date: date(max_days),
            }
        })
        .collect();
    QuoteComputation {
        postal_code: input.postal_code.clone(),
        region,
        preparation_days,
        rules_version: input.rules_version,
        timezone: input.timezone.to_owned(),
        utc_offset_minutes,
        subtotal_after_discount: subtotal,
        options,
        issued_at: input.now_unix,
        expires_at: input.now_unix.saturating_add(QUOTE_TTL_SECONDS),
    }
}

/// Por que uma cotação precisa ser refeita, em ordem de prioridade.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RevalidationReason {
    Expired,
    PostalCodeChanged,
    CartChanged,
    RulesChanged,
}

/// O que vale agora, para comparar com o snapshot de uma cotação.
#[derive(Clone, Copy, Debug)]
pub struct QuoteConditions<'a> {
    pub now_unix: i64,
    pub postal_code: &'a PostalCode,
    pub cart_fingerprint: &'a [u8],
    pub subtotal_after_discount: Decimal,
    pub rules_version: i64,
}

/// `None` quando a cotação ainda vale. No instante de expiração ela já está expirada.
pub fn revalidation_reason(
    quote: &QuoteComputation,
    quote_fingerprint: &[u8],
    current: QuoteConditions<'_>,
) -> Option<RevalidationReason> {
    if current.now_unix >= quote.expires_at {
        Some(RevalidationReason::Expired)
    } else if *current.postal_code != quote.postal_code {
        Some(RevalidationReason::PostalCodeChanged)
    } else if current.cart_fingerprint != quote_fingerprint
        || current.subtotal_after_discount != quote.subtotal_after_discount
    {
        Some(RevalidationReason::CartChanged)
    } else if current.rules_version != quote.rules_version {
        Some(RevalidationReason::RulesChanged)
    } else {
        None
    }
}

#[cfg(test)]
#[path = "../tests/unit/shipping.rs"]
pub(crate) mod tests;
