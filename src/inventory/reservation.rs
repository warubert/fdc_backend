//! Reservas de materiais para produção (ADR-023): disponibilidade e decisão tudo-ou-nada.
//! Domínio puro, sem SQLx, Axum nem I/O.
//!
//! A reserva pertence ao Inventory, não altera o saldo físico nem gera movimento.
//! Disponibilidade = saldo físico − soma das reservas ativas; pode ficar negativa quando
//! movimentos existentes reduzem o saldo abaixo do reservado (clarify Q2).

use crate::materials::MaterialId;
use rust_decimal::Decimal;
use uuid::Uuid;

/// Origem de uma reserva. A reserva não tem FK para a origem (D5); a unicidade é por origem e
/// material.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ReservationOrigin {
    ProductionOrder(Uuid),
}

impl ReservationOrigin {
    pub const fn kind(self) -> &'static str {
        match self {
            Self::ProductionOrder(_) => "production_order",
        }
    }

    pub const fn id(self) -> Uuid {
        match self {
            Self::ProductionOrder(id) => id,
        }
    }

    pub fn from_parts(kind: &str, id: Uuid) -> Option<Self> {
        match kind {
            "production_order" => Some(Self::ProductionOrder(id)),
            _ => None,
        }
    }
}

/// Estado de uma reserva: criada ativa, só pode passar a liberada.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MaterialReservationStatus {
    Active,
    Released,
}

impl MaterialReservationStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Released => "released",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "active" => Some(Self::Active),
            "released" => Some(Self::Released),
            _ => None,
        }
    }
}

/// Saldo físico e reservado (ativo) de um material na unidade-base.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MaterialAvailability {
    on_hand: Decimal,
    reserved: Decimal,
}

impl MaterialAvailability {
    pub const fn new(on_hand: Decimal, reserved: Decimal) -> Self {
        Self { on_hand, reserved }
    }

    pub const fn on_hand(self) -> Decimal {
        self.on_hand
    }

    pub const fn reserved(self) -> Decimal {
        self.reserved
    }

    /// `on_hand − reserved`; pode ser negativo.
    pub fn available(self) -> Decimal {
        self.on_hand - self.reserved
    }
}

/// Falta de um material: necessidade, disponível e `necessidade − disponível`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Shortage {
    pub material_id: MaterialId,
    pub required: Decimal,
    pub available: Decimal,
    pub shortage: Decimal,
}

/// Decisão tudo-ou-nada de um pedido de reserva.
pub struct ReservationRequest;

impl ReservationRequest {
    /// `Ok` quando todo material tem disponível ≥ necessidade; senão, a lista completa das
    /// faltas, na ordem recebida, e nada deve ser reservado.
    pub fn evaluate(
        lines: &[(MaterialId, Decimal, MaterialAvailability)],
    ) -> Result<(), Vec<Shortage>> {
        let shortages: Vec<Shortage> = lines
            .iter()
            .filter_map(|(material_id, required, availability)| {
                let available = availability.available();
                (available < *required).then(|| Shortage {
                    material_id: *material_id,
                    required: *required,
                    available,
                    shortage: *required - available,
                })
            })
            .collect();
        if shortages.is_empty() {
            Ok(())
        } else {
            Err(shortages)
        }
    }
}

/// Reserva gravada, como lida pelas consultas (instantes em UTC, ISO 8601).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialReservationRecord {
    pub id: Uuid,
    pub material_id: MaterialId,
    pub origin: ReservationOrigin,
    pub quantity: Decimal,
    pub status: MaterialReservationStatus,
    pub created_at: String,
    pub released_at: Option<String>,
}

#[cfg(test)]
#[path = "../../tests/unit/inventory/reservation.rs"]
mod tests;
