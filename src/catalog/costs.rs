//! Lista de materiais e custos da variante (ADR-027, ciclo R5).
//!
//! O custo é uma estimativa calculada na leitura com o custo unitário atual de cada material
//! (Materials). Fórmula:
//! - custo da linha = quantidade (unidade-base) × custo unitário;
//! - materiais = soma exata das linhas;
//! - perda = materiais × percentual de perda ÷ 100 (só sobre os materiais);
//! - total = materiais + perda + mão de obra + máquina;
//! - margem = preço efetivo − total; percentual = margem ÷ preço × 100.
//!
//! Cada valor exibido é arredondado a duas casas, com metade para longe do zero; o total soma os
//! componentes já arredondados, para que a soma exibida feche. Sem custo de algum material, os
//! valores que dependem dele ficam pendentes (`None`).

use super::{CatalogError, Price};
use crate::materials::MaterialId;
use rust_decimal::{Decimal, RoundingStrategy};
use std::collections::{HashMap, HashSet};

/// Máximo de materiais diferentes em uma variante.
pub const MAX_VARIANT_MATERIALS: usize = 100;

const MONEY_SCALE: u32 = 2;
const QUANTITY_SCALE: u32 = 6;

/// Quantidade de material por peça, na unidade-base do material: positiva, até seis casas.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MaterialQuantity(Decimal);

impl MaterialQuantity {
    pub fn new(amount: Decimal) -> Result<Self, CatalogError> {
        let amount = amount.normalize();
        if amount <= Decimal::ZERO
            || amount.scale() > QUANTITY_SCALE
            || amount > Decimal::from(1_000_000_000_u32)
        {
            return Err(CatalogError::Validation);
        }
        Ok(Self(amount))
    }

    pub const fn amount(self) -> Decimal {
        self.0
    }
}

/// Percentual de perda sobre os materiais: de 0 a 100, até duas casas.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LossPercent(Decimal);

impl LossPercent {
    pub fn new(amount: Decimal) -> Result<Self, CatalogError> {
        let mut amount = amount.normalize();
        if amount.is_sign_negative() && !amount.is_zero()
            || amount > Decimal::ONE_HUNDRED
            || amount.scale() > MONEY_SCALE
        {
            return Err(CatalogError::Validation);
        }
        amount.rescale(MONEY_SCALE);
        Ok(Self(amount))
    }

    pub const fn amount(self) -> Decimal {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VariantMaterial {
    pub material_id: MaterialId,
    pub quantity: MaterialQuantity,
}

/// Dados de custo da variante: materiais, mão de obra e máquina em BRL por peça e perda.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VariantCostSheet {
    materials: Vec<VariantMaterial>,
    labor_cost: Price,
    machine_cost: Price,
    loss_percent: LossPercent,
}

/// Linha calculada: `unit_cost` e `cost` ficam `None` sem custo do material.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CostLine {
    pub material_id: MaterialId,
    pub quantity: Decimal,
    pub unit_cost: Option<Decimal>,
    pub cost: Option<Decimal>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CostBreakdown {
    pub lines: Vec<CostLine>,
    pub materials_cost: Option<Decimal>,
    pub loss_cost: Option<Decimal>,
    pub labor_cost: Decimal,
    pub machine_cost: Decimal,
    pub total_cost: Option<Decimal>,
    pub margin: Option<Decimal>,
    pub margin_percent: Option<Decimal>,
    /// Materiais sem custo unitário, na ordem da lista.
    pub materials_without_cost: Vec<MaterialId>,
}

impl VariantCostSheet {
    pub fn new(
        materials: Vec<VariantMaterial>,
        labor_cost: Price,
        machine_cost: Price,
        loss_percent: LossPercent,
    ) -> Result<Self, CatalogError> {
        let mut seen = HashSet::with_capacity(materials.len());
        if materials.len() > MAX_VARIANT_MATERIALS
            || !materials
                .iter()
                .all(|material| seen.insert(material.material_id))
        {
            return Err(CatalogError::Validation);
        }
        Ok(Self {
            materials,
            labor_cost,
            machine_cost,
            loss_percent,
        })
    }

    /// Variante sem materiais e sem custos.
    pub fn empty() -> Self {
        Self {
            materials: Vec::new(),
            labor_cost: Price(Decimal::new(0, MONEY_SCALE)),
            machine_cost: Price(Decimal::new(0, MONEY_SCALE)),
            loss_percent: LossPercent(Decimal::new(0, MONEY_SCALE)),
        }
    }

    pub fn materials(&self) -> &[VariantMaterial] {
        &self.materials
    }

    pub const fn labor_cost(&self) -> Price {
        self.labor_cost
    }

    pub const fn machine_cost(&self) -> Price {
        self.machine_cost
    }

    pub const fn loss_percent(&self) -> LossPercent {
        self.loss_percent
    }

    /// Calcula o custo com o custo unitário atual de cada material (BRL por unidade-base).
    pub fn breakdown(
        &self,
        unit_costs: &HashMap<MaterialId, Option<Decimal>>,
        effective_price: Option<Price>,
    ) -> CostBreakdown {
        let mut exact_materials = Decimal::ZERO;
        let mut materials_without_cost = Vec::new();
        let lines = self
            .materials
            .iter()
            .map(|material| {
                let unit_cost = unit_costs.get(&material.material_id).copied().flatten();
                let exact = unit_cost.map(|cost| material.quantity.amount() * cost);
                match exact {
                    Some(exact) => exact_materials += exact,
                    None => materials_without_cost.push(material.material_id),
                }
                CostLine {
                    material_id: material.material_id,
                    quantity: material.quantity.amount(),
                    unit_cost,
                    cost: exact.map(round_money),
                }
            })
            .collect();
        let labor_cost = self.labor_cost.amount();
        let machine_cost = self.machine_cost.amount();
        let complete = materials_without_cost.is_empty();
        let materials_cost = complete.then(|| round_money(exact_materials));
        let loss_cost = complete.then(|| {
            round_money(exact_materials * self.loss_percent.amount() / Decimal::ONE_HUNDRED)
        });
        let total_cost = materials_cost
            .zip(loss_cost)
            .map(|(materials, loss)| materials + loss + labor_cost + machine_cost);
        let price = effective_price.map(Price::amount);
        let margin = total_cost.zip(price).map(|(total, price)| price - total);
        let margin_percent = margin
            .zip(price)
            .filter(|(_, price)| !price.is_zero())
            .map(|(margin, price)| round_money(margin * Decimal::ONE_HUNDRED / price));
        CostBreakdown {
            lines,
            materials_cost,
            loss_cost,
            labor_cost,
            machine_cost,
            total_cost,
            margin,
            margin_percent,
            materials_without_cost,
        }
    }
}

fn round_money(amount: Decimal) -> Decimal {
    let mut rounded =
        amount.round_dp_with_strategy(MONEY_SCALE, RoundingStrategy::MidpointAwayFromZero);
    rounded.rescale(MONEY_SCALE);
    rounded
}

#[cfg(test)]
#[path = "../../tests/unit/catalog/costs.rs"]
mod tests;
