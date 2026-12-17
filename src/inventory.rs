use crate::catalog::VariantId;
use rust_decimal::Decimal;
use thiserror::Error;
use uuid::Uuid;

pub mod application;
pub mod infrastructure;
pub mod material_stock;
pub mod reservation;
pub mod reservation_infrastructure;
pub mod valuation;
pub(crate) mod valuation_infrastructure;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StockMovementType {
    Inbound,
    Outbound,
    Adjustment,
}

impl StockMovementType {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Inbound => "inbound",
            Self::Outbound => "outbound",
            Self::Adjustment => "adjustment",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StockMovementReason {
    OpeningStock,
    InventoryCount,
    Damage,
    Loss,
    InternalUse,
    Return,
    Other,
    /// Entrada de acabado por entrega de produção (só pela porta de Production).
    ProductionOutput,
    /// Saída de acabado pelo estorno de uma entrega de produção.
    ProductionOutputReversal,
}

impl StockMovementReason {
    pub const fn key(self) -> &'static str {
        match self {
            Self::OpeningStock => "opening_stock",
            Self::InventoryCount => "inventory_count",
            Self::Damage => "damage",
            Self::Loss => "loss",
            Self::InternalUse => "internal_use",
            Self::Return => "return",
            Self::Other => "other",
            Self::ProductionOutput => "production_output",
            Self::ProductionOutputReversal => "production_output_reversal",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum InventoryError {
    #[error("inventory input is invalid")]
    Validation,
    #[error("stock cannot become negative")]
    InsufficientStock,
    #[error("stock quantity is outside the supported range")]
    QuantityOverflow,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StockItemKind {
    Variant,
    Material,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StockThreshold {
    quantity: Decimal,
    item_kind: StockItemKind,
}

impl StockThreshold {
    pub fn new(quantity: Decimal, item_kind: StockItemKind) -> Result<Self, InventoryError> {
        if quantity.is_sign_negative()
            || quantity.scale() > 6
            || (item_kind == StockItemKind::Variant
                && (!quantity.fract().is_zero() || quantity > Decimal::from(i64::MAX)))
        {
            return Err(InventoryError::Validation);
        }
        Ok(Self {
            quantity,
            item_kind,
        })
    }

    pub const fn quantity(self) -> Decimal {
        self.quantity
    }

    pub const fn item_kind(self) -> StockItemKind {
        self.item_kind
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StockMovement {
    movement_type: StockMovementType,
    quantity_delta: i64,
    reason: StockMovementReason,
    note: Option<String>,
    entry_cost: Option<valuation::EntryCost>,
}

impl StockMovement {
    pub fn new(
        movement_type: StockMovementType,
        quantity: i64,
        reason: StockMovementReason,
        note: Option<&str>,
    ) -> Result<Self, InventoryError> {
        let quantity_delta = match movement_type {
            StockMovementType::Inbound if quantity > 0 => quantity,
            StockMovementType::Outbound if quantity > 0 => -quantity,
            StockMovementType::Adjustment if quantity != 0 => quantity,
            _ => return Err(InventoryError::Validation),
        };
        let note = note.map(str::trim).filter(|note| !note.is_empty());
        if note.is_some_and(|note| note.chars().count() > 500)
            || (reason == StockMovementReason::Other && note.is_none())
        {
            return Err(InventoryError::Validation);
        }

        Ok(Self {
            movement_type,
            quantity_delta,
            reason,
            note: note.map(ToOwned::to_owned),
            entry_cost: None,
        })
    }

    /// Informa o custo unitário da entrada (ADR-018). Saídas e ajustes negativos sempre usam
    /// o custo médio, então recusam custo informado.
    pub fn with_entry_cost(self, entry_cost: valuation::EntryCost) -> Result<Self, InventoryError> {
        if self.quantity_delta <= 0 {
            return Err(InventoryError::Validation);
        }
        Ok(Self {
            entry_cost: Some(entry_cost),
            ..self
        })
    }

    pub fn entry_cost(&self) -> Option<valuation::EntryCost> {
        self.entry_cost
    }

    pub fn movement_type(&self) -> StockMovementType {
        self.movement_type
    }

    pub fn quantity_delta(&self) -> i64 {
        self.quantity_delta
    }

    pub fn reason(&self) -> StockMovementReason {
        self.reason
    }

    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StockBalance {
    quantity: i64,
}

impl StockBalance {
    pub fn new(quantity: i64) -> Result<Self, InventoryError> {
        if quantity < 0 {
            return Err(InventoryError::InsufficientStock);
        }
        Ok(Self { quantity })
    }

    pub fn quantity(self) -> i64 {
        self.quantity
    }

    pub fn apply(self, movement: &StockMovement) -> Result<Self, InventoryError> {
        let quantity = self
            .quantity
            .checked_add(movement.quantity_delta)
            .ok_or(InventoryError::QuantityOverflow)?;
        Self::new(quantity)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct StockLocationId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct StockMovementId(pub Uuid);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StockBalanceSummary {
    pub variant_id: VariantId,
    pub location_id: StockLocationId,
    pub location_name: String,
    pub quantity: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StockMovementSummary {
    pub id: StockMovementId,
    pub variant_id: VariantId,
    pub location_id: StockLocationId,
    pub movement_type: StockMovementType,
    pub quantity_delta: i64,
    pub reason: StockMovementReason,
    pub note: Option<String>,
    pub balance_after: i64,
    pub actor_user_id: crate::identity::UserId,
    pub occurred_at: String,
}

#[cfg(test)]
#[path = "../tests/unit/inventory.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/inventory/low_stock_threshold.rs"]
mod low_stock_threshold_tests;
