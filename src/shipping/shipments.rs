//! Casos de uso da expedição (ADR-035): expedir um pedido confirmado e acrescentar
//! acontecimentos, com chave de idempotência por loja. A baixa de estoque, a projeção no pedido
//! e a auditoria são compostas por quem implementa [`ShipmentTransactions`].

use super::shipment::{
    ShipmentDispatch, ShipmentRuleError, ShipmentStatus, TrackingEventInput, TrackingEventKind,
};
use crate::{
    application::Clock,
    identity::{
        Permission, TenantId, UserId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
};
use async_trait::async_trait;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

const IDEMPOTENCY_KEY_MAX: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ShipmentError {
    #[error("shipment input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("order permission is required")]
    Forbidden,
    #[error("resource was not found")]
    NotFound,
    #[error("order cannot be shipped")]
    NotAllowed,
    #[error("stock is not sufficient for every item")]
    InsufficientStock,
    #[error("shipment no longer accepts events")]
    Closed,
    #[error("idempotency key was already used for another request")]
    IdempotencyConflict,
    #[error("shipment storage is unavailable")]
    Storage,
    #[error("shipment operation failed")]
    Internal,
}

impl From<ShipmentRuleError> for ShipmentError {
    fn from(error: ShipmentRuleError) -> Self {
        match error {
            ShipmentRuleError::Validation => Self::Validation,
            ShipmentRuleError::Closed | ShipmentRuleError::LimitReached => Self::Closed,
        }
    }
}

/// Corpo da expedição como chegou.
#[derive(Clone, Debug, Default)]
pub struct DispatchInput {
    pub carrier: Option<String>,
    pub tracking_code: Option<String>,
    pub shipped_at: Option<i64>,
}

/// Corpo do acontecimento como chegou.
#[derive(Clone, Debug, Default)]
pub struct EventInput {
    pub kind: Option<String>,
    pub occurred_at: Option<i64>,
    pub description: Option<String>,
    pub carrier: Option<String>,
    pub tracking_code: Option<String>,
}

/// Instantes em RFC 3339 UTC.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrackingEvent {
    pub position: u16,
    pub kind: TrackingEventKind,
    pub occurred_at: String,
    pub occurred_at_unix: i64,
    pub recorded_at: String,
    pub description: Option<String>,
    pub carrier: Option<String>,
    pub tracking_code: Option<String>,
    pub actor_user_id: UserId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Shipment {
    pub id: Uuid,
    pub status: ShipmentStatus,
    pub carrier: Option<String>,
    pub tracking_code: Option<String>,
    pub shipped_at: String,
    pub events: Vec<TrackingEvent>,
}

/// Acontecimento encontrado pela chave de idempotência.
#[derive(Clone, Debug)]
pub struct KeyedEvent {
    pub order_id: Uuid,
    pub event: TrackingEvent,
}

#[derive(Clone, Debug)]
pub struct DispatchShipment {
    pub tenant_id: TenantId,
    pub order_id: Uuid,
    pub actor: UserId,
    pub idempotency_key: String,
    pub dispatch: ShipmentDispatch,
    pub now_unix: i64,
}

#[derive(Clone, Debug)]
pub struct AppendTracking {
    pub tenant_id: TenantId,
    pub order_id: Uuid,
    pub actor: UserId,
    pub idempotency_key: String,
    pub event: TrackingEventInput,
    pub now_unix: i64,
}

/// Unit of Work da expedição: cada método é uma transação; a recusa não grava nada.
#[async_trait]
pub trait ShipmentTransactions: Send + Sync {
    async fn dispatch(&self, command: DispatchShipment) -> Result<(), ShipmentError>;

    async fn add_event(&self, command: AppendTracking) -> Result<(), ShipmentError>;
}

#[async_trait]
pub trait ShipmentReader: Send + Sync {
    async fn by_order(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
    ) -> Result<Option<Shipment>, ShipmentError>;

    async fn event_by_key(
        &self,
        tenant_id: TenantId,
        idempotency_key: &str,
    ) -> Result<Option<KeyedEvent>, ShipmentError>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShipmentOutcome {
    pub shipment: Shipment,
    /// `false` na repetição.
    pub created: bool,
}

#[derive(Clone)]
pub struct ShipmentService {
    identity: IdentityService,
    transactions: Arc<dyn ShipmentTransactions>,
    reader: Arc<dyn ShipmentReader>,
    clock: Arc<dyn Clock>,
}

fn valid_key(key: Option<String>) -> Result<String, ShipmentError> {
    key.filter(|key| {
        (1..=IDEMPOTENCY_KEY_MAX).contains(&key.len())
            && key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    })
    .ok_or(ShipmentError::Validation)
}

impl ShipmentService {
    pub fn new(
        identity: IdentityService,
        transactions: Arc<dyn ShipmentTransactions>,
        reader: Arc<dyn ShipmentReader>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            identity,
            transactions,
            reader,
            clock,
        }
    }

    /// Usado antes de recusar um corpo inválido.
    pub async fn authorize_manage(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<(), ShipmentError> {
        self.require(actor).await.map(|_| ())
    }

    /// `order_id` `None` é um identificador malformado, indistinguível de inexistente.
    pub async fn dispatch(
        &self,
        actor: &AuthenticatedSession,
        order_id: Option<Uuid>,
        idempotency_key: Option<String>,
        input: DispatchInput,
    ) -> Result<ShipmentOutcome, ShipmentError> {
        let tenant_id = self.require(actor).await?;
        let key = valid_key(idempotency_key)?;
        let dispatch = ShipmentDispatch::new(
            input.carrier.as_deref(),
            input.tracking_code.as_deref(),
            input.shipped_at,
        )?;
        let order_id = order_id.ok_or(ShipmentError::NotFound)?;
        let expected = dispatch.clone();
        // O instante omitido não entra na comparação da repetição.
        let same = move |found: &KeyedEvent| {
            found.order_id == order_id
                && found.event.kind == TrackingEventKind::Shipped
                && found.event.carrier.as_deref() == expected.carrier()
                && found.event.tracking_code.as_deref() == expected.tracking_code()
                && expected
                    .shipped_at()
                    .is_none_or(|instant| instant == found.event.occurred_at_unix)
        };
        if let Some(found) = self.reader.event_by_key(tenant_id, &key).await? {
            return self.replay(tenant_id, &found, same(&found)).await;
        }
        let result = self
            .transactions
            .dispatch(DispatchShipment {
                tenant_id,
                order_id,
                actor: actor.user_id,
                idempotency_key: key.clone(),
                dispatch,
                now_unix: self.clock.now_unix(),
            })
            .await;
        self.finish(tenant_id, order_id, &key, result, same).await
    }

    pub async fn add_event(
        &self,
        actor: &AuthenticatedSession,
        order_id: Option<Uuid>,
        idempotency_key: Option<String>,
        input: EventInput,
    ) -> Result<ShipmentOutcome, ShipmentError> {
        let tenant_id = self.require(actor).await?;
        let key = valid_key(idempotency_key)?;
        let event = TrackingEventInput::new(
            input.kind.as_deref().ok_or(ShipmentError::Validation)?,
            input.occurred_at,
            input.description.as_deref(),
            input.carrier.as_deref(),
            input.tracking_code.as_deref(),
        )?;
        let order_id = order_id.ok_or(ShipmentError::NotFound)?;
        let expected = event.clone();
        let same = move |found: &KeyedEvent| {
            found.order_id == order_id
                && found.event.kind == expected.kind()
                && found.event.occurred_at_unix == expected.occurred_at()
                && found.event.description.as_deref() == expected.description()
                && found.event.carrier.as_deref() == expected.carrier()
                && found.event.tracking_code.as_deref() == expected.tracking_code()
        };
        // Antes das regras de estado: a repetição vale mesmo com a expedição encerrada.
        if let Some(found) = self.reader.event_by_key(tenant_id, &key).await? {
            return self.replay(tenant_id, &found, same(&found)).await;
        }
        let result = self
            .transactions
            .add_event(AppendTracking {
                tenant_id,
                order_id,
                actor: actor.user_id,
                idempotency_key: key.clone(),
                event,
                now_unix: self.clock.now_unix(),
            })
            .await;
        self.finish(tenant_id, order_id, &key, result, same).await
    }

    /// Uma recusa pode vir de uma requisição concorrente com a mesma chave que já venceu.
    async fn finish(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
        key: &str,
        result: Result<(), ShipmentError>,
        same: impl FnOnce(&KeyedEvent) -> bool,
    ) -> Result<ShipmentOutcome, ShipmentError> {
        match result {
            Ok(()) => Ok(ShipmentOutcome {
                shipment: self.shipment(tenant_id, order_id).await?,
                created: true,
            }),
            Err(error) => match self.reader.event_by_key(tenant_id, key).await? {
                Some(found) => {
                    let matches = same(&found);
                    self.replay(tenant_id, &found, matches).await
                }
                None => Err(error),
            },
        }
    }

    async fn replay(
        &self,
        tenant_id: TenantId,
        found: &KeyedEvent,
        matches: bool,
    ) -> Result<ShipmentOutcome, ShipmentError> {
        if !matches {
            return Err(ShipmentError::IdempotencyConflict);
        }
        Ok(ShipmentOutcome {
            shipment: self.shipment(tenant_id, found.order_id).await?,
            created: false,
        })
    }

    async fn shipment(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
    ) -> Result<Shipment, ShipmentError> {
        self.reader
            .by_order(tenant_id, order_id)
            .await?
            .ok_or(ShipmentError::Storage)
    }

    async fn require(&self, actor: &AuthenticatedSession) -> Result<TenantId, ShipmentError> {
        self.identity
            .require_permission(actor, Permission::SalesOrdersManage)
            .await
            .map_err(|error| match error {
                IdentityError::Unauthenticated => ShipmentError::Unauthenticated,
                IdentityError::Forbidden => ShipmentError::Forbidden,
                IdentityError::Unavailable => ShipmentError::Storage,
                IdentityError::Validation | IdentityError::Conflict | IdentityError::Internal => {
                    ShipmentError::Internal
                }
            })
    }
}

#[cfg(test)]
#[path = "../../tests/unit/shipping/shipments.rs"]
mod tests;
