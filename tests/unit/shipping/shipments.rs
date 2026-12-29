use super::*;
use crate::{
    application::Clock,
    fake_identity,
    identity::{Role, TenantId, UserId},
    shipping::shipment::{ShipmentStatus, TrackingEventKind},
};
use async_trait::async_trait;
use std::sync::{Arc, Mutex, MutexGuard};
use uuid::Uuid;

const NOW: i64 = 1_800_000_000;

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|_| panic!("test double must not be poisoned"))
}

#[derive(Default)]
struct Store {
    events: Mutex<Vec<(String, KeyedEvent)>>,
    writes: Mutex<u32>,
    /// Erro da próxima gravação.
    failure: Mutex<Option<ShipmentError>>,
    /// Gravação concorrente com a mesma chave vence antes do erro.
    race: Mutex<bool>,
}

impl Store {
    fn record(&self, order_id: Uuid, key: &str, event: TrackingEvent) {
        locked(&self.events).push((key.to_owned(), KeyedEvent { order_id, event }));
    }

    fn outcome(
        &self,
        order_id: Uuid,
        key: &str,
        event: TrackingEvent,
    ) -> Result<(), ShipmentError> {
        *locked(&self.writes) += 1;
        let failure = locked(&self.failure).take();
        if *locked(&self.race) || failure.is_none() {
            self.record(order_id, key, event);
        }
        failure.map_or(Ok(()), Err)
    }
}

fn event(kind: TrackingEventKind, occurred_at: i64, actor: UserId) -> TrackingEvent {
    TrackingEvent {
        position: 1,
        kind,
        occurred_at: "2027-01-01T00:00:00Z".to_owned(),
        occurred_at_unix: occurred_at,
        recorded_at: "2027-01-01T00:00:00Z".to_owned(),
        description: None,
        carrier: None,
        tracking_code: None,
        actor_user_id: actor,
    }
}

struct Ports(Arc<Store>);

impl Clock for Ports {
    fn now_unix(&self) -> i64 {
        NOW
    }
}

#[async_trait]
impl ShipmentTransactions for Ports {
    async fn dispatch(&self, command: DispatchShipment) -> Result<(), ShipmentError> {
        let mut stored = event(
            TrackingEventKind::Shipped,
            command.dispatch.shipped_at().unwrap_or(command.now_unix),
            command.actor,
        );
        stored.carrier = command.dispatch.carrier().map(str::to_owned);
        stored.tracking_code = command.dispatch.tracking_code().map(str::to_owned);
        self.0
            .outcome(command.order_id, &command.idempotency_key, stored)
    }

    async fn add_event(&self, command: AppendTracking) -> Result<(), ShipmentError> {
        let mut stored = event(
            command.event.kind(),
            command.event.occurred_at(),
            command.actor,
        );
        stored.description = command.event.description().map(str::to_owned);
        stored.carrier = command.event.carrier().map(str::to_owned);
        stored.tracking_code = command.event.tracking_code().map(str::to_owned);
        self.0
            .outcome(command.order_id, &command.idempotency_key, stored)
    }
}

#[async_trait]
impl ShipmentReader for Ports {
    async fn by_order(
        &self,
        _: TenantId,
        order_id: Uuid,
    ) -> Result<Option<Shipment>, ShipmentError> {
        let events: Vec<TrackingEvent> = locked(&self.0.events)
            .iter()
            .filter(|(_, keyed)| keyed.order_id == order_id)
            .map(|(_, keyed)| keyed.event.clone())
            .collect();
        Ok((!events.is_empty()).then(|| Shipment {
            id: Uuid::nil(),
            status: ShipmentStatus::Shipped,
            carrier: None,
            tracking_code: None,
            shipped_at: "2027-01-01T00:00:00Z".to_owned(),
            events,
        }))
    }

    async fn event_by_key(
        &self,
        _: TenantId,
        key: &str,
    ) -> Result<Option<KeyedEvent>, ShipmentError> {
        Ok(locked(&self.0.events)
            .iter()
            .find(|(stored, _)| stored == key)
            .map(|(_, keyed)| keyed.clone()))
    }
}

fn service(role: Role) -> (Arc<Store>, ShipmentService, AuthenticatedSession) {
    let (identity, actor) = fake_identity::identity(TenantId(Uuid::new_v4()), role);
    let store = Arc::new(Store::default());
    let ports = Arc::new(Ports(store.clone()));
    let service = ShipmentService::new(identity, ports.clone(), ports.clone(), ports);
    (store, service, actor)
}

fn key(value: &str) -> Option<String> {
    Some(value.to_owned())
}

fn dispatch(carrier: &str) -> DispatchInput {
    DispatchInput {
        carrier: key(carrier),
        ..DispatchInput::default()
    }
}

fn transit() -> EventInput {
    EventInput {
        kind: key("in_transit"),
        occurred_at: Some(NOW),
        ..EventInput::default()
    }
}

#[tokio::test]
async fn only_managers_ship_and_register_events() {
    for role in [Role::Auditor, Role::CatalogManager, Role::InventoryManager] {
        let (store, service, actor) = service(role);
        let order = Some(Uuid::new_v4());
        for result in [
            service
                .dispatch(&actor, order, key("k"), dispatch("Correios"))
                .await,
            service.add_event(&actor, order, None, transit()).await,
        ] {
            assert_eq!(result.map(|_| ()), Err(ShipmentError::Forbidden));
        }
        assert_eq!(
            service.authorize_manage(&actor).await,
            Err(ShipmentError::Forbidden)
        );
        assert_eq!(*locked(&store.writes), 0);
    }
}

#[tokio::test]
async fn the_key_is_required_and_well_formed() {
    let (store, service, actor) = service(Role::CustomerManager);
    let order = Some(Uuid::new_v4());
    let long = "a".repeat(129);
    for invalid in [None, key(""), key("a b"), Some(long)] {
        let result = service
            .dispatch(&actor, order, invalid.clone(), dispatch("Correios"))
            .await;
        assert_eq!(result.map(|_| ()), Err(ShipmentError::Validation));
        let result = service.add_event(&actor, order, invalid, transit()).await;
        assert_eq!(result.map(|_| ()), Err(ShipmentError::Validation));
    }
    let result = service
        .dispatch(&actor, None, key("k"), dispatch("Correios"))
        .await;
    assert_eq!(result.map(|_| ()), Err(ShipmentError::NotFound));
    assert_eq!(*locked(&store.writes), 0);
}

#[tokio::test]
async fn a_repetition_returns_the_original_and_a_different_one_conflicts() {
    let (store, service, actor) = service(Role::Owner);
    let order = Some(Uuid::new_v4());
    let first = service
        .dispatch(&actor, order, key("k"), dispatch("Correios"))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(first.created);
    let again = service
        .dispatch(&actor, order, key("k"), dispatch(" Correios "))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(!again.created);
    assert_eq!(again.shipment, first.shipment);
    assert_eq!(*locked(&store.writes), 1);
    for (order, input) in [
        (order, dispatch("Outra")),
        (Some(Uuid::new_v4()), dispatch("Correios")),
        (
            order,
            DispatchInput {
                shipped_at: Some(NOW - 1),
                ..dispatch("Correios")
            },
        ),
    ] {
        let result = service.dispatch(&actor, order, key("k"), input).await;
        assert_eq!(result.map(|_| ()), Err(ShipmentError::IdempotencyConflict));
    }
    let result = service.add_event(&actor, order, key("k"), transit()).await;
    assert_eq!(result.map(|_| ()), Err(ShipmentError::IdempotencyConflict));

    let added = service.add_event(&actor, order, key("e"), transit()).await;
    assert!(added.unwrap_or_else(|error| panic!("{error}")).created);
    let repeated = service.add_event(&actor, order, key("e"), transit()).await;
    assert!(!repeated.unwrap_or_else(|error| panic!("{error}")).created);
    let changed = EventInput {
        description: key("outra"),
        ..transit()
    };
    let result = service.add_event(&actor, order, key("e"), changed).await;
    assert_eq!(result.map(|_| ()), Err(ShipmentError::IdempotencyConflict));
}

#[tokio::test]
async fn refusals_are_reported_unless_the_same_request_already_won() {
    for error in [
        ShipmentError::NotAllowed,
        ShipmentError::InsufficientStock,
        ShipmentError::Closed,
        ShipmentError::NotFound,
        ShipmentError::Validation,
        ShipmentError::Storage,
    ] {
        let (store, service, actor) = service(Role::Administrator);
        let order = Some(Uuid::new_v4());
        *locked(&store.failure) = Some(error);
        let result = service
            .dispatch(&actor, order, key("k"), dispatch("Correios"))
            .await;
        assert_eq!(result.map(|_| ()), Err(error));
        // A requisição concorrente com a mesma chave venceu: devolve o registro dela.
        *locked(&store.failure) = Some(error);
        *locked(&store.race) = true;
        let result = service
            .dispatch(&actor, order, key("k"), dispatch("Correios"))
            .await;
        assert!(!result.unwrap_or_else(|error| panic!("{error}")).created);
    }
}
