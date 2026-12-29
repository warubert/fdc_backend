use crate::catalog::VariantId;
use rust_decimal::Decimal;
use thiserror::Error;
use uuid::Uuid;

pub mod application;
pub mod infrastructure;
pub mod material_stock;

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
    /// Saída da expedição de um pedido (ADR-035); nunca lançada à mão.
    Sale,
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
            Self::Sale => "sale",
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

/// Tamanho máximo da observação de um movimento, em caracteres.
pub const MOVEMENT_NOTE_MAX_CHARS: usize = 500;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StockMovement {
    movement_type: StockMovementType,
    quantity_delta: i64,
    reason: StockMovementReason,
    note: Option<String>,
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
        if reason == StockMovementReason::Sale && movement_type != StockMovementType::Outbound {
            return Err(InventoryError::Validation);
        }
        let note = note.map(str::trim).filter(|note| !note.is_empty());
        if note.is_some_and(|note| note.chars().count() > MOVEMENT_NOTE_MAX_CHARS)
            || (reason == StockMovementReason::Other && note.is_none())
        {
            return Err(InventoryError::Validation);
        }

        Ok(Self {
            movement_type,
            quantity_delta,
            reason,
            note: note.map(ToOwned::to_owned),
        })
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

    /// Ajuste que leva o saldo à quantidade desejada (ADR-027, ciclo R4): movimento `adjustment`
    /// com motivo `inventory_count` e a diferença como delta; `None` quando já está no alvo.
    /// A observação é validada mesmo sem movimento.
    pub fn adjustment_to(
        self,
        target_quantity: i64,
        note: Option<&str>,
    ) -> Result<Option<StockMovement>, InventoryError> {
        validate_stock_target(target_quantity, note)?;
        let delta = target_quantity
            .checked_sub(self.quantity)
            .ok_or(InventoryError::QuantityOverflow)?;
        if delta == 0 {
            return Ok(None);
        }
        StockMovement::new(
            StockMovementType::Adjustment,
            delta,
            StockMovementReason::InventoryCount,
            note,
        )
        .map(Some)
    }

    pub fn apply(self, movement: &StockMovement) -> Result<Self, InventoryError> {
        let quantity = self
            .quantity
            .checked_add(movement.quantity_delta)
            .ok_or(InventoryError::QuantityOverflow)?;
        Self::new(quantity)
    }
}

/// Quantidade desejada de estoque: não negativa, com observação de até 500 caracteres.
pub fn validate_stock_target(
    target_quantity: i64,
    note: Option<&str>,
) -> Result<(), InventoryError> {
    if target_quantity < 0
        || note.is_some_and(|note| note.trim().chars().count() > MOVEMENT_NOTE_MAX_CHARS)
    {
        return Err(InventoryError::Validation);
    }
    Ok(())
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
    /// Pedido que originou a saída; só nas vendas.
    pub sales_order_id: Option<Uuid>,
}

#[cfg(test)]
#[path = "../tests/unit/inventory.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/inventory/low_stock_threshold.rs"]
mod low_stock_threshold_tests;
