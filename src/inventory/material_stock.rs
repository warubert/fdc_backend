use super::valuation::EntryCost;
use crate::{
    identity::UserId,
    materials::{Material, MaterialId, MaterialsError, UnitOfMeasure},
};
use rust_decimal::Decimal;
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MaterialStockMovementId(pub Uuid);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialStockBalanceSummary {
    pub material_id: MaterialId,
    pub location_id: super::StockLocationId,
    pub location_name: String,
    pub quantity: Decimal,
    pub unit: UnitOfMeasure,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialStockMovementSummary {
    pub id: MaterialStockMovementId,
    pub material_id: MaterialId,
    pub location_id: super::StockLocationId,
    pub movement_type: MaterialStockMovementType,
    pub quantity_delta: Decimal,
    pub input_quantity: Decimal,
    pub input_unit: UnitOfMeasure,
    pub base_unit: UnitOfMeasure,
    pub reason: MaterialStockMovementReason,
    pub note: Option<String>,
    pub balance_after: Decimal,
    pub actor_user_id: UserId,
    pub occurred_at: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaterialStockMovementType {
    Inbound,
    Outbound,
    Adjustment,
}

impl MaterialStockMovementType {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Inbound => "inbound",
            Self::Outbound => "outbound",
            Self::Adjustment => "adjustment",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaterialStockMovementReason {
    OpeningStock,
    InventoryCount,
    Damage,
    Loss,
    InternalUse,
    Return,
    Other,
    PurchaseReceipt,
    /// Saída do consumo real de uma ordem de produção (só pela porta de produção).
    ProductionConsumption,
    /// Saída de uma perda de material registrada na produção.
    ProductionLoss,
    /// Entrada de devolução do estorno de um consumo ou perda de produção.
    ProductionReturn,
}

impl MaterialStockMovementReason {
    pub const fn key(self) -> &'static str {
        match self {
            Self::OpeningStock => "opening_stock",
            Self::InventoryCount => "inventory_count",
            Self::Damage => "damage",
            Self::Loss => "loss",
            Self::InternalUse => "internal_use",
            Self::Return => "return",
            Self::Other => "other",
            Self::PurchaseReceipt => "purchase_receipt",
            Self::ProductionConsumption => "production_consumption",
            Self::ProductionLoss => "production_loss",
            Self::ProductionReturn => "production_return",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum MaterialStockError {
    #[error("material stock input is invalid")]
    Validation,
    #[error("material stock cannot become negative")]
    InsufficientStock,
    #[error("material stock quantity is outside the supported range")]
    QuantityOverflow,
    #[error("quantity exceeds the supported decimal precision")]
    Precision,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialStockMovement {
    movement_type: MaterialStockMovementType,
    quantity_delta: Decimal,
    input_quantity: Decimal,
    input_unit: UnitOfMeasure,
    base_unit: UnitOfMeasure,
    reason: MaterialStockMovementReason,
    note: Option<String>,
    entry_cost: Option<EntryCost>,
}

impl MaterialStockMovement {
    pub fn new(
        movement_type: MaterialStockMovementType,
        quantity: Decimal,
        input_unit: UnitOfMeasure,
        material: &Material,
        reason: MaterialStockMovementReason,
        note: Option<&str>,
    ) -> Result<Self, MaterialStockError> {
        let quantity_delta = match movement_type {
            MaterialStockMovementType::Inbound if quantity > Decimal::ZERO => quantity,
            MaterialStockMovementType::Outbound if quantity > Decimal::ZERO => -quantity,
            MaterialStockMovementType::Adjustment if !quantity.is_zero() => quantity,
            _ => return Err(MaterialStockError::Validation),
        };
        let note = note.map(str::trim).filter(|note| !note.is_empty());
        if note.is_some_and(|note| note.chars().count() > 500)
            || (reason == MaterialStockMovementReason::Other && note.is_none())
        {
            return Err(MaterialStockError::Validation);
        }

        let converted = material
            .convert_to_base(quantity_delta, input_unit)
            .map_err(|error| match error {
                MaterialsError::Precision => MaterialStockError::Precision,
                _ => MaterialStockError::Validation,
            })?;

        Ok(Self {
            movement_type,
            quantity_delta: converted,
            input_quantity: quantity_delta.normalize(),
            input_unit,
            base_unit: material.base_unit(),
            reason,
            note: note.map(ToOwned::to_owned),
            entry_cost: None,
        })
    }

    /// Movimento gravado pela porta de produção do Inventory (research R4): a quantidade já
    /// chega convertida para a unidade-base (`base_quantity`) junto com a quantidade e a
    /// unidade informadas, ambas positivas. Consumo e perda são saídas; a devolução do estorno
    /// é entrada. Nenhum outro motivo é aceito aqui.
    pub fn production(
        movement_type: MaterialStockMovementType,
        base_quantity: Decimal,
        input_quantity: Decimal,
        input_unit: UnitOfMeasure,
        base_unit: UnitOfMeasure,
        reason: MaterialStockMovementReason,
    ) -> Result<Self, MaterialStockError> {
        let sign = match (movement_type, reason) {
            (
                MaterialStockMovementType::Outbound,
                MaterialStockMovementReason::ProductionConsumption
                | MaterialStockMovementReason::ProductionLoss,
            ) => -Decimal::ONE,
            (MaterialStockMovementType::Inbound, MaterialStockMovementReason::ProductionReturn) => {
                Decimal::ONE
            }
            _ => return Err(MaterialStockError::Validation),
        };
        if base_quantity <= Decimal::ZERO || input_quantity <= Decimal::ZERO {
            return Err(MaterialStockError::Validation);
        }
        let base_quantity = base_quantity.normalize();
        let input_quantity = input_quantity.normalize();
        if base_quantity.scale() > 6 || input_quantity.scale() > 6 {
            return Err(MaterialStockError::Precision);
        }
        Ok(Self {
            movement_type,
            quantity_delta: base_quantity * sign,
            input_quantity: input_quantity * sign,
            input_unit,
            base_unit,
            reason,
            note: None,
            entry_cost: None,
        })
    }

    /// Informa o custo da entrada (ADR-018). Saídas e ajustes negativos sempre usam o custo
    /// médio, então recusam custo informado. `EntryCost::UnitCost` está na unidade informada.
    pub fn with_entry_cost(self, entry_cost: EntryCost) -> Result<Self, MaterialStockError> {
        if self.quantity_delta <= Decimal::ZERO {
            return Err(MaterialStockError::Validation);
        }
        Ok(Self {
            entry_cost: Some(entry_cost),
            ..self
        })
    }

    pub fn entry_cost(&self) -> Option<EntryCost> {
        self.entry_cost
    }

    pub fn movement_type(&self) -> MaterialStockMovementType {
        self.movement_type
    }

    pub fn quantity_delta(&self) -> Decimal {
        self.quantity_delta
    }

    pub fn input_quantity(&self) -> Decimal {
        self.input_quantity
    }

    pub fn input_unit(&self) -> UnitOfMeasure {
        self.input_unit
    }

    pub fn base_unit(&self) -> UnitOfMeasure {
        self.base_unit
    }

    pub fn reason(&self) -> MaterialStockMovementReason {
        self.reason
    }

    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MaterialStockBalance {
    quantity: Decimal,
}

impl MaterialStockBalance {
    pub fn new(quantity: Decimal) -> Result<Self, MaterialStockError> {
        if quantity < Decimal::ZERO {
            return Err(MaterialStockError::InsufficientStock);
        }
        let quantity = quantity.normalize();
        if quantity.scale() > 6 {
            return Err(MaterialStockError::Precision);
        }
        Ok(Self { quantity })
    }

    pub fn quantity(self) -> Decimal {
        self.quantity
    }

    pub fn apply(self, movement: &MaterialStockMovement) -> Result<Self, MaterialStockError> {
        let quantity = self
            .quantity
            .checked_add(movement.quantity_delta)
            .ok_or(MaterialStockError::QuantityOverflow)?;
        Self::new(quantity)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/inventory/material_stock.rs"]
mod tests;
