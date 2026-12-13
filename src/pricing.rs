use crate::catalog::VariantId;
use rust_decimal::Decimal;
use thiserror::Error;

pub mod application;
pub mod infrastructure;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Currency {
    Brl,
}

impl Currency {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Brl => "BRL",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum PriceError {
    #[error("price amount cannot be negative")]
    NegativeAmount,
    #[error("price amount has more than two decimal places")]
    UnsupportedScale,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductPrice {
    variant_id: VariantId,
    amount: Decimal,
    currency: Currency,
}

impl ProductPrice {
    pub fn new(
        variant_id: VariantId,
        amount: Decimal,
        currency: Currency,
    ) -> Result<Self, PriceError> {
        if amount.is_sign_negative() {
            return Err(PriceError::NegativeAmount);
        }
        if amount.scale() > 2 {
            return Err(PriceError::UnsupportedScale);
        }
        Ok(Self {
            variant_id,
            amount,
            currency,
        })
    }

    pub fn amount(&self) -> Decimal {
        self.amount
    }

    pub fn variant_id(&self) -> VariantId {
        self.variant_id
    }

    pub fn currency(&self) -> Currency {
        self.currency
    }
}

#[cfg(test)]
#[path = "../tests/unit/pricing.rs"]
mod tests;
