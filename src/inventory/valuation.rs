//! Regras puras de valorização do estoque por custo médio ponderado móvel (ADR-018).
//!
//! Valores (movimento, valorização, reavaliação e estoque) ficam em centavos de BRL, com
//! 2 casas; custo unitário e custo médio ficam com 6 casas, por unidade da variante ou por
//! unidade-base do material. Todo arredondamento usa metade para o par. As quantidades são
//! sempre as da unidade-base; a variante converte seu `i64` na fronteira.

use rust_decimal::{Decimal, RoundingStrategy};
use thiserror::Error;

/// Casas decimais dos valores monetários (centavos).
pub const VALUE_SCALE: u32 = 2;
/// Casas decimais do custo unitário e do custo médio.
pub const UNIT_COST_SCALE: u32 = 6;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ValuationError {
    #[error("valuation input is invalid")]
    Validation,
    #[error("valuation input exceeds the supported precision or range")]
    Precision,
    #[error("item has no cost")]
    NoCost,
    #[error("item already has cost")]
    AlreadyValued,
    #[error("item has no stock")]
    EmptyStock,
}

/// Custo de uma entrada: custo unitário informado manualmente, na unidade da quantidade
/// informada, ou o valor total já calculado (custo de aquisição do Procurement).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryCost {
    UnitCost(Decimal),
    Value(Decimal),
}

impl EntryCost {
    /// Custo unitário informado manualmente: não negativo e com até 6 casas.
    pub fn informed(unit_cost: Decimal) -> Result<Self, ValuationError> {
        validate_unit_cost(unit_cost)?;
        Ok(Self::UnitCost(unit_cost))
    }

    /// Custo unitário como informado pelo usuário, gravado para comparar repetições.
    pub fn informed_unit_cost(entry_cost: Option<Self>) -> Option<Decimal> {
        match entry_cost {
            Some(Self::UnitCost(unit_cost)) => Some(unit_cost),
            Some(Self::Value(_)) | None => None,
        }
    }

    /// Compara o custo de uma repetição idempotente com o movimento gravado. O valor de uma
    /// entrada sem custo informado vem do custo médio e não participa da comparação.
    pub fn matches_recorded(
        entry_cost: Option<Self>,
        recorded_input_unit_cost: Option<Decimal>,
        recorded_value_delta: Option<Decimal>,
    ) -> bool {
        match entry_cost {
            Some(Self::UnitCost(unit_cost)) => recorded_input_unit_cost == Some(unit_cost),
            Some(Self::Value(value)) => {
                recorded_input_unit_cost.is_none() && recorded_value_delta == Some(value)
            }
            None => recorded_input_unit_cost.is_none(),
        }
    }

    /// Valor da entrada em centavos para a quantidade informada.
    fn value(self, input_quantity: Decimal) -> Result<Decimal, ValuationError> {
        match self {
            Self::UnitCost(unit_cost) => {
                validate_unit_cost(unit_cost)?;
                multiply_to_value(input_quantity.abs(), unit_cost)
            }
            Self::Value(value) => {
                validate_value(value)?;
                Ok(value)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CostState {
    value: Decimal,
    average: Decimal,
}

/// Estado valorizado de um item: quantidade na unidade-base e, se houver, valor e custo
/// médio. Sem custo (`None`) é diferente de custo zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Valuation {
    quantity: Decimal,
    cost: Option<CostState>,
}

/// Valor registrado em um movimento. `None` em ambos indica movimento sem valor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ValuedDelta {
    pub unit_cost: Option<Decimal>,
    pub value_delta: Option<Decimal>,
}

/// Valorização do saldo existente de um item sem custo (manual ou automática).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OpeningValuation {
    pub quantity: Decimal,
    pub unit_cost: Decimal,
    pub value: Decimal,
}

/// Resultado de um movimento valorizado. `opening` existe quando a entrada com custo
/// valorizou automaticamente o saldo antigo sem custo, antes de ser aplicada.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ValuationChange {
    pub valuation: Valuation,
    pub delta: ValuedDelta,
    pub opening: Option<OpeningValuation>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OpenedValuation {
    pub valuation: Valuation,
    pub opening: OpeningValuation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Revaluation {
    pub value_before: Decimal,
    pub value_after: Decimal,
    pub value_delta: Decimal,
    pub average_unit_cost_after: Decimal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RevaluedValuation {
    pub valuation: Valuation,
    pub revaluation: Revaluation,
}

impl Valuation {
    /// Restaura o estado gravado: `cost` é `(valor em estoque, custo médio)`.
    pub fn new(
        quantity: Decimal,
        cost: Option<(Decimal, Decimal)>,
    ) -> Result<Self, ValuationError> {
        if quantity.is_sign_negative() && !quantity.is_zero() {
            return Err(ValuationError::Validation);
        }
        let cost = cost
            .map(|(value, average)| {
                validate_value(value)?;
                validate_unit_cost(average)?;
                if quantity.is_zero() && !value.is_zero() {
                    return Err(ValuationError::Validation);
                }
                Ok(CostState { value, average })
            })
            .transpose()?;
        Ok(Self { quantity, cost })
    }

    pub fn quantity(&self) -> Decimal {
        self.quantity
    }

    pub fn stock_value(&self) -> Option<Decimal> {
        self.cost.map(|cost| cost.value)
    }

    pub fn average_unit_cost(&self) -> Option<Decimal> {
        self.cost.map(|cost| cost.average)
    }

    pub fn has_cost(&self) -> bool {
        self.cost.is_some()
    }

    /// Aplica um movimento. `quantity_delta` está na unidade-base; `input_quantity` está na
    /// unidade em que `EntryCost::UnitCost` foi informado (igual a `quantity_delta` quando a
    /// unidade é a base). Custo informado em saída ou ajuste negativo é recusado.
    pub fn movement(
        &self,
        quantity_delta: Decimal,
        input_quantity: Decimal,
        entry_cost: Option<EntryCost>,
    ) -> Result<ValuationChange, ValuationError> {
        if quantity_delta.is_zero()
            || input_quantity.is_sign_negative() != quantity_delta.is_sign_negative()
        {
            return Err(ValuationError::Validation);
        }
        if quantity_delta.is_sign_negative() {
            if entry_cost.is_some() {
                return Err(ValuationError::Validation);
            }
            return self.issue(-quantity_delta);
        }
        match entry_cost {
            Some(entry_cost) => {
                self.receive_with_cost(quantity_delta, entry_cost.value(input_quantity)?)
            }
            None => self.receive_without_cost(quantity_delta),
        }
    }

    /// Valoriza uma única vez o saldo de um item sem custo. `quantity_in_cost_unit` é o saldo
    /// expresso na unidade de `unit_cost`.
    pub fn open(
        &self,
        unit_cost: Decimal,
        quantity_in_cost_unit: Decimal,
    ) -> Result<OpenedValuation, ValuationError> {
        validate_unit_cost(unit_cost)?;
        if self.cost.is_some() {
            return Err(ValuationError::AlreadyValued);
        }
        if self.quantity.is_zero() || quantity_in_cost_unit <= Decimal::ZERO {
            return Err(ValuationError::EmptyStock);
        }
        let value = multiply_to_value(quantity_in_cost_unit, unit_cost)?;
        let base_unit_cost = divide_to_unit_cost(value, self.quantity)?;
        Ok(OpenedValuation {
            valuation: Self {
                quantity: self.quantity,
                cost: Some(CostState {
                    value,
                    average: base_unit_cost,
                }),
            },
            opening: OpeningValuation {
                quantity: self.quantity,
                unit_cost: base_unit_cost,
                value,
            },
        })
    }

    /// Altera só o valor em estoque de um item valorizado com saldo.
    pub fn revalue(&self, new_value: Decimal) -> Result<RevaluedValuation, ValuationError> {
        validate_value(new_value)?;
        let cost = self.cost.ok_or(ValuationError::NoCost)?;
        if self.quantity.is_zero() {
            return Err(ValuationError::EmptyStock);
        }
        if new_value == cost.value {
            return Err(ValuationError::Validation);
        }
        let average = divide_to_unit_cost(new_value, self.quantity)?;
        Ok(RevaluedValuation {
            valuation: Self {
                quantity: self.quantity,
                cost: Some(CostState {
                    value: new_value,
                    average,
                }),
            },
            revaluation: Revaluation {
                value_before: cost.value,
                value_after: new_value,
                value_delta: new_value - cost.value,
                average_unit_cost_after: average,
            },
        })
    }

    fn receive_with_cost(
        &self,
        quantity: Decimal,
        value_in: Decimal,
    ) -> Result<ValuationChange, ValuationError> {
        let unit_cost = divide_to_unit_cost(value_in, quantity)?;
        let (current_value, opening) = match self.cost {
            Some(cost) => (cost.value, None),
            None if self.quantity.is_zero() => (Decimal::ZERO, None),
            None => {
                let value = multiply_to_value(self.quantity, unit_cost)?;
                let opening = OpeningValuation {
                    quantity: self.quantity,
                    unit_cost,
                    value,
                };
                (value, Some(opening))
            }
        };
        let valuation = self.with_added(quantity, current_value, value_in)?;
        Ok(ValuationChange {
            valuation,
            delta: ValuedDelta {
                unit_cost: Some(unit_cost),
                value_delta: Some(value_in),
            },
            opening,
        })
    }

    fn receive_without_cost(&self, quantity: Decimal) -> Result<ValuationChange, ValuationError> {
        let Some(cost) = self.cost else {
            return Ok(ValuationChange {
                valuation: Self {
                    quantity: add(self.quantity, quantity)?,
                    cost: None,
                },
                delta: ValuedDelta {
                    unit_cost: None,
                    value_delta: None,
                },
                opening: None,
            });
        };
        let value_in = multiply_to_value(quantity, cost.average)?;
        let valuation = self.with_added(quantity, cost.value, value_in)?;
        Ok(ValuationChange {
            valuation,
            delta: ValuedDelta {
                unit_cost: Some(cost.average),
                value_delta: Some(value_in),
            },
            opening: None,
        })
    }

    fn issue(&self, quantity: Decimal) -> Result<ValuationChange, ValuationError> {
        if quantity > self.quantity {
            return Err(ValuationError::Validation);
        }
        let remaining = self.quantity - quantity;
        let Some(cost) = self.cost else {
            return Ok(ValuationChange {
                valuation: Self {
                    quantity: remaining,
                    cost: None,
                },
                delta: ValuedDelta {
                    unit_cost: None,
                    value_delta: None,
                },
                opening: None,
            });
        };
        // A saída que zera leva o valor restante; nas demais, o arredondamento nunca retira
        // mais do que o valor existente.
        let value_out = if remaining.is_zero() {
            cost.value
        } else {
            multiply_to_value(quantity, cost.average)?.min(cost.value)
        };
        Ok(ValuationChange {
            valuation: Self {
                quantity: remaining,
                cost: Some(CostState {
                    value: cost.value - value_out,
                    average: cost.average,
                }),
            },
            delta: ValuedDelta {
                unit_cost: Some(cost.average),
                value_delta: Some(-value_out),
            },
            opening: None,
        })
    }

    fn with_added(
        &self,
        quantity: Decimal,
        current_value: Decimal,
        value_in: Decimal,
    ) -> Result<Self, ValuationError> {
        let new_quantity = add(self.quantity, quantity)?;
        let new_value = add(current_value, value_in)?;
        Ok(Self {
            quantity: new_quantity,
            cost: Some(CostState {
                value: new_value,
                average: divide_to_unit_cost(new_value, new_quantity)?,
            }),
        })
    }
}

/// Arredonda para centavos com metade para o par.
pub fn round_value(value: Decimal) -> Decimal {
    value.round_dp_with_strategy(VALUE_SCALE, RoundingStrategy::MidpointNearestEven)
}

/// Arredonda custo unitário/médio para 6 casas com metade para o par.
pub fn round_unit_cost(value: Decimal) -> Decimal {
    value.round_dp_with_strategy(UNIT_COST_SCALE, RoundingStrategy::MidpointNearestEven)
}

fn validate_value(value: Decimal) -> Result<(), ValuationError> {
    if value.is_sign_negative() && !value.is_zero() {
        return Err(ValuationError::Validation);
    }
    if value.normalize().scale() > VALUE_SCALE {
        return Err(ValuationError::Precision);
    }
    Ok(())
}

fn validate_unit_cost(unit_cost: Decimal) -> Result<(), ValuationError> {
    if unit_cost.is_sign_negative() && !unit_cost.is_zero() {
        return Err(ValuationError::Validation);
    }
    if unit_cost.normalize().scale() > UNIT_COST_SCALE {
        return Err(ValuationError::Precision);
    }
    Ok(())
}

fn multiply_to_value(quantity: Decimal, unit_cost: Decimal) -> Result<Decimal, ValuationError> {
    quantity
        .checked_mul(unit_cost)
        .map(round_value)
        .ok_or(ValuationError::Precision)
}

fn divide_to_unit_cost(value: Decimal, quantity: Decimal) -> Result<Decimal, ValuationError> {
    value
        .checked_div(quantity)
        .map(round_unit_cost)
        .ok_or(ValuationError::Precision)
}

fn add(left: Decimal, right: Decimal) -> Result<Decimal, ValuationError> {
    left.checked_add(right).ok_or(ValuationError::Precision)
}

#[cfg(test)]
#[path = "../../tests/unit/inventory/valuation.rs"]
mod tests;
