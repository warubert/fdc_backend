//! Domínio do frete por transportadora (ADR-039): configuração da loja, o que se envia para
//! cotar e a conversão das tarifas recebidas em modalidades. Nada aqui conhece o provedor.

use super::{PostalCode, ShippingError, ShippingMethodRule, invalid, money};
use rust_decimal::{Decimal, RoundingStrategy};
use std::collections::HashSet;

/// Modalidades por cotação, da mais barata para a mais cara.
pub const MAX_CARRIER_METHODS: usize = 10;

/// Configuração da loja; o padrão é usar só a tabela por região.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CarrierSettings {
    pub enabled: bool,
    pub origin_postal_code: Option<PostalCode>,
    /// Subtotal a partir do qual a modalidade mais barata sai grátis.
    pub free_shipping_min_subtotal: Option<Decimal>,
}

impl CarrierSettings {
    pub fn new(
        enabled: bool,
        origin_postal_code: Option<&str>,
        free_shipping_min_subtotal: Option<Decimal>,
    ) -> Result<Self, ShippingError> {
        let origin_postal_code = origin_postal_code.map(PostalCode::parse).transpose()?;
        if enabled && origin_postal_code.is_none() {
            return Err(invalid("origin_postal_code"));
        }
        Ok(Self {
            enabled,
            origin_postal_code,
            free_shipping_min_subtotal: free_shipping_min_subtotal
                .map(|value| money(value, "free_shipping_min_subtotal"))
                .transpose()?,
        })
    }
}

/// Peso e medidas de uma unidade embalada.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PackageDimensions {
    pub weight_grams: u32,
    pub height_cm: u16,
    pub width_cm: u16,
    pub length_cm: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PackageItem {
    pub quantity: u32,
    pub dimensions: PackageDimensions,
}

/// Tarifa como recebida da transportadora, ainda não validada. Prazo em dias úteis.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CarrierRate {
    pub name: String,
    pub fee: Decimal,
    pub min_days: i64,
    pub max_days: i64,
}

/// Dias corridos que cobrem `days` dias úteis: 2 a mais a cada 5 ou fração.
fn calendar_days(days: i64) -> i64 {
    days.saturating_add(days.saturating_add(4).div_euclid(5).saturating_mul(2))
}

/// Tarifas utilizáveis como modalidades, da mais barata para a mais cara; as inválidas são
/// descartadas uma a uma. O frete grátis vale só para a mais barata.
pub fn carrier_methods(
    rates: Vec<CarrierRate>,
    free_shipping_min_subtotal: Option<Decimal>,
) -> Vec<ShippingMethodRule> {
    let mut methods: Vec<ShippingMethodRule> = rates
        .into_iter()
        .filter(|rate| rate.fee > Decimal::ZERO)
        .filter_map(|rate| {
            let fee = rate
                .fee
                .round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
            ShippingMethodRule::new(
                &rate.name,
                fee,
                None,
                rate.min_days,
                // Antes da conversão, para um mínimo maior que o máximo não passar.
                if rate.min_days <= rate.max_days {
                    calendar_days(rate.max_days)
                } else {
                    -1
                },
            )
            .ok()
        })
        .collect();
    methods.sort_by(|left, right| left.fee.cmp(&right.fee).then(left.name.cmp(&right.name)));
    let mut names = HashSet::new();
    methods.retain(|method| names.insert(method.name.clone()));
    methods.truncate(MAX_CARRIER_METHODS);
    if let Some(cheapest) = methods.first_mut() {
        cheapest.free_shipping_min_subtotal = free_shipping_min_subtotal;
    }
    methods
}

#[cfg(test)]
#[path = "../../tests/unit/shipping/carrier.rs"]
mod tests;
