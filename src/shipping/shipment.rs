//! Domínio da expedição (ADR-035): situação, acontecimentos do rastreio e instantes. Sem I/O.

use thiserror::Error;

/// Acontecimentos por expedição, incluído o da própria expedição.
pub const MAX_EVENTS: u16 = 200;
const NAME_MAX_CHARS: usize = 100;
const DESCRIPTION_MAX_CHARS: usize = 500;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ShipmentRuleError {
    #[error("shipment input is invalid")]
    Validation,
    #[error("shipment no longer accepts events")]
    Closed,
    #[error("shipment has too many events")]
    LimitReached,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShipmentStatus {
    Shipped,
    InTransit,
    OutForDelivery,
    DeliveryFailed,
    Delivered,
    Returned,
}

impl ShipmentStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Shipped => "shipped",
            Self::InTransit => "in_transit",
            Self::OutForDelivery => "out_for_delivery",
            Self::DeliveryFailed => "delivery_failed",
            Self::Delivered => "delivered",
            Self::Returned => "returned",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [
            Self::Shipped,
            Self::InTransit,
            Self::OutForDelivery,
            Self::DeliveryFailed,
            Self::Delivered,
            Self::Returned,
        ]
        .into_iter()
        .find(|status| status.key() == key)
    }

    pub const fn is_final(self) -> bool {
        matches!(self, Self::Delivered | Self::Returned)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrackingEventKind {
    Shipped,
    InTransit,
    OutForDelivery,
    DeliveryFailed,
    Delivered,
    Returned,
    /// Correção de transportadora ou código; não muda a situação.
    InfoCorrected,
}

impl TrackingEventKind {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Shipped => "shipped",
            Self::InTransit => "in_transit",
            Self::OutForDelivery => "out_for_delivery",
            Self::DeliveryFailed => "delivery_failed",
            Self::Delivered => "delivered",
            Self::Returned => "returned",
            Self::InfoCorrected => "info_corrected",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [
            Self::Shipped,
            Self::InTransit,
            Self::OutForDelivery,
            Self::DeliveryFailed,
            Self::Delivered,
            Self::Returned,
            Self::InfoCorrected,
        ]
        .into_iter()
        .find(|kind| kind.key() == key)
    }

    const fn resulting_status(self, current: ShipmentStatus) -> ShipmentStatus {
        match self {
            Self::Shipped => ShipmentStatus::Shipped,
            Self::InTransit => ShipmentStatus::InTransit,
            Self::OutForDelivery => ShipmentStatus::OutForDelivery,
            Self::DeliveryFailed => ShipmentStatus::DeliveryFailed,
            Self::Delivered => ShipmentStatus::Delivered,
            Self::Returned => ShipmentStatus::Returned,
            Self::InfoCorrected => current,
        }
    }
}

/// Texto opcional sem espaços nas pontas; presente e vazio, longo ou com controle é recusado.
fn text(value: Option<&str>, max_chars: usize) -> Result<Option<String>, ShipmentRuleError> {
    value
        .map(|value| {
            let value = value.trim();
            let control = |character: char| character.is_control() && !"\n\r\t".contains(character);
            if value.is_empty() || value.chars().count() > max_chars || value.chars().any(control) {
                return Err(ShipmentRuleError::Validation);
            }
            Ok(value.to_owned())
        })
        .transpose()
}

/// Dados informados na expedição.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShipmentDispatch {
    carrier: Option<String>,
    tracking_code: Option<String>,
    shipped_at: Option<i64>,
}

impl ShipmentDispatch {
    pub fn new(
        carrier: Option<&str>,
        tracking_code: Option<&str>,
        shipped_at: Option<i64>,
    ) -> Result<Self, ShipmentRuleError> {
        Ok(Self {
            carrier: text(carrier, NAME_MAX_CHARS)?,
            tracking_code: text(tracking_code, NAME_MAX_CHARS)?,
            shipped_at,
        })
    }

    pub fn carrier(&self) -> Option<&str> {
        self.carrier.as_deref()
    }

    pub fn tracking_code(&self) -> Option<&str> {
        self.tracking_code.as_deref()
    }

    pub const fn shipped_at(&self) -> Option<i64> {
        self.shipped_at
    }

    /// O instante da expedição: o informado ou agora; nem futuro, nem antes da confirmação.
    pub fn instant(&self, confirmed_at: i64, now_unix: i64) -> Result<i64, ShipmentRuleError> {
        let instant = self.shipped_at.unwrap_or(now_unix);
        if instant > now_unix || instant < confirmed_at {
            return Err(ShipmentRuleError::Validation);
        }
        Ok(instant)
    }
}

/// Acontecimento informado pela loja depois da expedição.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrackingEventInput {
    kind: TrackingEventKind,
    occurred_at: i64,
    description: Option<String>,
    carrier: Option<String>,
    tracking_code: Option<String>,
}

impl TrackingEventInput {
    /// `carrier` e `tracking_code` só na correção, que exige ao menos um. A descrição é
    /// visível ao consumidor.
    pub fn new(
        kind: &str,
        occurred_at: Option<i64>,
        description: Option<&str>,
        carrier: Option<&str>,
        tracking_code: Option<&str>,
    ) -> Result<Self, ShipmentRuleError> {
        let kind = TrackingEventKind::from_key(kind)
            .filter(|kind| *kind != TrackingEventKind::Shipped)
            .ok_or(ShipmentRuleError::Validation)?;
        let carrier = text(carrier, NAME_MAX_CHARS)?;
        let tracking_code = text(tracking_code, NAME_MAX_CHARS)?;
        let informed = carrier.is_some() || tracking_code.is_some();
        if informed != (kind == TrackingEventKind::InfoCorrected) {
            return Err(ShipmentRuleError::Validation);
        }
        Ok(Self {
            kind,
            occurred_at: occurred_at.ok_or(ShipmentRuleError::Validation)?,
            description: text(description, DESCRIPTION_MAX_CHARS)?,
            carrier,
            tracking_code,
        })
    }

    pub const fn kind(&self) -> TrackingEventKind {
        self.kind
    }

    pub const fn occurred_at(&self) -> i64 {
        self.occurred_at
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    pub fn carrier(&self) -> Option<&str> {
        self.carrier.as_deref()
    }

    pub fn tracking_code(&self) -> Option<&str> {
        self.tracking_code.as_deref()
    }
}

/// Situação atual de uma expedição.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShipmentState {
    pub status: ShipmentStatus,
    pub carrier: Option<String>,
    pub tracking_code: Option<String>,
    pub last_occurred_at: i64,
    pub events: u16,
}

impl ShipmentState {
    /// A nova situação e a posição do acontecimento no histórico.
    pub fn apply(
        &self,
        event: &TrackingEventInput,
        now_unix: i64,
    ) -> Result<(Self, u16), ShipmentRuleError> {
        if self.status.is_final() {
            return Err(ShipmentRuleError::Closed);
        }
        if event.occurred_at > now_unix || event.occurred_at < self.last_occurred_at {
            return Err(ShipmentRuleError::Validation);
        }
        if self.events >= MAX_EVENTS {
            return Err(ShipmentRuleError::LimitReached);
        }
        let position = self.events + 1;
        let next = Self {
            status: event.kind.resulting_status(self.status),
            carrier: event.carrier.clone().or_else(|| self.carrier.clone()),
            tracking_code: event
                .tracking_code
                .clone()
                .or_else(|| self.tracking_code.clone()),
            last_occurred_at: event.occurred_at,
            events: position,
        };
        Ok((next, position))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/shipping/shipment.rs"]
mod tests;
