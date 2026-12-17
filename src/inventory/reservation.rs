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

/// Motivo da recusa de um consumo ou perda de produção (research R3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConsumptionRejection {
    /// Há quantidade acima da reserva restante da origem e o apontamento não tem motivo.
    ReasonRequired,
    /// O saldo físico não cobre a quantidade ou a disponibilidade livre não cobre o excedente.
    Insufficient,
}

/// Divisão de um consumo entre a reserva restante da origem e o excedente acima do planejado
/// (ADR-023 D2, research R3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConsumptionSplit {
    pub from_reservation: Decimal,
    pub over_planned: Decimal,
}

impl ConsumptionSplit {
    /// Baixa primeiro a reserva restante da origem; o excedente exige motivo e disponibilidade
    /// livre (`on_hand − reservas ativas restantes de todas as origens`) suficiente. O saldo
    /// físico sempre precisa cobrir a quantidade inteira. A parte dentro da própria reserva não
    /// depende da disponibilidade livre, que pode estar negativa por movimentos manuais.
    pub fn evaluate(
        quantity: Decimal,
        reserved_remaining_for_origin: Decimal,
        on_hand: Decimal,
        reserved_remaining_total: Decimal,
        has_reason: bool,
    ) -> Result<Self, ConsumptionRejection> {
        let from_reservation = quantity.min(reserved_remaining_for_origin.max(Decimal::ZERO));
        let over_planned = quantity - from_reservation;
        if over_planned > Decimal::ZERO && !has_reason {
            return Err(ConsumptionRejection::ReasonRequired);
        }
        if on_hand < quantity {
            return Err(ConsumptionRejection::Insufficient);
        }
        if over_planned > Decimal::ZERO && on_hand - reserved_remaining_total < over_planned {
            return Err(ConsumptionRejection::Insufficient);
        }
        Ok(Self {
            from_reservation,
            over_planned,
        })
    }
}

/// Perda de material (decisão D3): nunca baixa a reserva; exige saldo físico e disponibilidade
/// livre que cubram a quantidade inteira.
pub fn evaluate_loss(
    quantity: Decimal,
    on_hand: Decimal,
    reserved_remaining_total: Decimal,
) -> Result<(), ConsumptionRejection> {
    if on_hand < quantity || on_hand - reserved_remaining_total < quantity {
        return Err(ConsumptionRejection::Insufficient);
    }
    Ok(())
}

/// Quantidade reservada e consumida de uma reserva ativa: o consumo nunca passa da quantidade
/// reservada e a restauração (estorno) nunca deixa o consumido negativo.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReservationConsumption {
    quantity: Decimal,
    consumed: Decimal,
}

impl ReservationConsumption {
    pub const fn new(quantity: Decimal, consumed: Decimal) -> Self {
        Self { quantity, consumed }
    }

    pub const fn consumed(self) -> Decimal {
        self.consumed
    }

    /// `quantity − consumed`.
    pub fn remaining(self) -> Decimal {
        self.quantity - self.consumed
    }

    /// Baixa `amount` (≥ 0); `None` se passaria da quantidade reservada.
    pub fn consume(self, amount: Decimal) -> Option<Self> {
        let consumed = self.consumed.checked_add(amount)?;
        (amount >= Decimal::ZERO && consumed <= self.quantity).then_some(Self {
            quantity: self.quantity,
            consumed,
        })
    }

    /// Devolve `amount` (≥ 0) à reserva; `None` se o consumido ficaria negativo.
    pub fn restore(self, amount: Decimal) -> Option<Self> {
        let consumed = self.consumed.checked_sub(amount)?;
        (amount >= Decimal::ZERO && consumed >= Decimal::ZERO).then_some(Self {
            quantity: self.quantity,
            consumed,
        })
    }
}

/// Reserva gravada, como lida pelas consultas (instantes em UTC, ISO 8601).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialReservationRecord {
    pub id: Uuid,
    pub material_id: MaterialId,
    pub origin: ReservationOrigin,
    pub quantity: Decimal,
    /// Parte já consumida pela origem (Ciclo 21); restante = `quantity − consumed_quantity`.
    pub consumed_quantity: Decimal,
    pub status: MaterialReservationStatus,
    pub created_at: String,
    pub released_at: Option<String>,
}

#[cfg(test)]
#[path = "../../tests/unit/inventory/reservation.rs"]
mod tests;
