use super::*;
use crate::{
    application::Clock,
    identity::{TenantId, UserId},
    sales::{
        checkout::{ConfirmedDelivery, OrderRecord, OrderStorageError},
        metrics::{MetricsData, Period, SaleCosts, SalesTotals},
        order::{
            CancelReason, FulfillmentStatus, OrderContact, OrderStatus, PaymentStatus,
            ShippingAddress, StoreCancellation,
        },
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::sync::{Arc, Mutex, MutexGuard};
use uuid::Uuid;

const NOW: i64 = 1_800_000_000;

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|_| panic!("test double must not be poisoned"))
}

fn order(status: OrderStatus, expires_at_unix: i64) -> OrderRecord {
    OrderRecord {
        id: Uuid::new_v4(),
        number: 7,
        status,
        payment_status: PaymentStatus::Pending,
        created_at: "2027-01-01T00:00:00Z".to_owned(),
        expires_at: "2027-01-04T00:00:00Z".to_owned(),
        expires_at_unix,
        cancelled_at: None,
        cancel_reason: None,
        cancel_note: None,
        confirmed_at: None,
        fulfillment_status: FulfillmentStatus::Unfulfilled,
        customer_id: None,
        currency: "BRL".to_owned(),
        items: Vec::new(),
        subtotal: Decimal::ONE,
        discount: Decimal::ZERO,
        delivery_fee: Decimal::ZERO,
        total: Decimal::ONE,
        coupon: None,
        delivery: ConfirmedDelivery {
            quote_id: Uuid::nil(),
            method_name: "Padrão".to_owned(),
            fee: Decimal::ZERO,
            earliest_date: "2027-01-04".to_owned(),
            latest_date: "2027-01-08".to_owned(),
        },
        contact: OrderContact::new("Ana", "ana@example.com", None)
            .unwrap_or_else(|error| panic!("{error}")),
        address: ShippingAddress {
            recipient_name: "Ana".to_owned(),
            postal_code: "01310100".to_owned(),
            street: "Rua".to_owned(),
            number: "1".to_owned(),
            complement: None,
            district: "Centro".to_owned(),
            city: "São Paulo".to_owned(),
            state: "SP".to_owned(),
            country: "BR".to_owned(),
        },
        shipment: None,
    }
}

/// Uma loja em memória; `calls` registra o que foi alcançado.
struct World {
    tenant: TenantId,
    user: UserId,
    allowed: Mutex<Vec<OrderPermission>>,
    calls: Mutex<Vec<String>>,
    order: Mutex<Option<OrderRecord>>,
    filters: Mutex<Vec<OrderFilter>>,
    /// Outra transação leva o pedido a este estado antes da gravação.
    race: Mutex<Option<OrderStatus>>,
    top: Mutex<Vec<u32>>,
}

#[derive(Clone)]
struct Ports(Arc<World>);

impl Ports {
    fn new(allowed: &[OrderPermission], order: Option<OrderRecord>) -> Self {
        Self(Arc::new(World {
            tenant: TenantId(Uuid::new_v4()),
            user: UserId(Uuid::new_v4()),
            allowed: Mutex::new(allowed.to_vec()),
            calls: Mutex::default(),
            order: Mutex::new(order),
            filters: Mutex::default(),
            race: Mutex::default(),
            top: Mutex::default(),
        }))
    }

    fn staff(order: Option<OrderRecord>) -> Self {
        Self::new(&[OrderPermission::Read, OrderPermission::Manage], order)
    }

    fn service(&self) -> OrderAdminService {
        let ports = Arc::new(self.clone());
        OrderAdminService::new(
            ports.clone(),
            ports.clone(),
            ports.clone(),
            ports.clone(),
            ports.clone(),
            ports,
        )
    }

    fn calls(&self) -> Vec<String> {
        locked(&self.0.calls).clone()
    }

    fn called(&self, call: &str) {
        locked(&self.0.calls).push(call.to_owned());
    }

    fn id(&self) -> Uuid {
        locked(&self.0.order)
            .as_ref()
            .map_or_else(Uuid::new_v4, |order| order.id)
    }

    fn change(&self, change: impl FnOnce(&mut OrderRecord)) {
        if let Some(order) = locked(&self.0.order).as_mut() {
            change(order);
        }
    }

    /// Aplica a corrida combinada; `true` quando ela aconteceu.
    fn lose_race(&self) -> bool {
        let race = locked(&self.0.race).take();
        race.is_some_and(|status| {
            self.change(|order| order.status = status);
            true
        })
    }
}

impl Clock for Ports {
    fn now_unix(&self) -> i64 {
        NOW
    }
}

#[async_trait]
impl StaffAccess for Ports {
    async fn require(&self, permission: OrderPermission) -> Result<StaffScope, StaffError> {
        if !locked(&self.0.allowed).contains(&permission) {
            return Err(StaffError::Forbidden);
        }
        Ok(StaffScope {
            tenant_id: self.0.tenant,
            user_id: self.0.user,
        })
    }
}

#[async_trait]
impl OrderAdminReader for Ports {
    async fn list(
        &self,
        tenant: TenantId,
        filter: &OrderFilter,
        _: i64,
    ) -> Result<Vec<AdminOrderSummary>, OrderStorageError> {
        assert_eq!(tenant, self.0.tenant);
        self.called("list");
        locked(&self.0.filters).push(filter.clone());
        Ok(Vec::new())
    }

    async fn find(
        &self,
        tenant: TenantId,
        order_id: Uuid,
    ) -> Result<Option<OrderRecord>, OrderStorageError> {
        assert_eq!(tenant, self.0.tenant);
        self.called("find");
        Ok(locked(&self.0.order)
            .clone()
            .filter(|order| order.id == order_id))
    }
}

#[async_trait]
impl OrderOperations for Ports {
    async fn expire(&self, _: TenantId, _: Uuid, _: i64) -> Result<(), OrderStorageError> {
        self.called("expire");
        self.change(|order| {
            order.status = OrderStatus::Expired;
            order.payment_status = PaymentStatus::Cancelled;
        });
        Ok(())
    }

    async fn confirm(
        &self,
        _: TenantId,
        _: Uuid,
        actor: UserId,
        _: i64,
    ) -> Result<bool, OrderStorageError> {
        assert_eq!(actor, self.0.user);
        self.called("confirm");
        if self.lose_race() {
            return Ok(false);
        }
        self.change(|order| order.status = OrderStatus::Confirmed);
        Ok(true)
    }

    async fn cancel_by_store(
        &self,
        _: TenantId,
        _: Uuid,
        actor: UserId,
        cancellation: &StoreCancellation,
        _: i64,
    ) -> Result<bool, OrderStorageError> {
        assert_eq!(actor, self.0.user);
        self.called("cancel_by_store");
        if self.lose_race() {
            return Ok(false);
        }
        self.change(|order| {
            order.status = OrderStatus::Cancelled;
            order.cancel_reason = Some(cancellation.reason());
        });
        Ok(true)
    }
}

#[async_trait]
impl StoreCalendar for Ports {
    async fn timezone(&self, _: TenantId) -> Result<String, OrderStorageError> {
        Ok("America/Sao_Paulo".to_owned())
    }
}

#[async_trait]
impl ShipmentViewReader for Ports {
    async fn shipment_of_order(
        &self,
        _: TenantId,
        _: Uuid,
    ) -> Result<Option<ShipmentView>, OrderStorageError> {
        self.called("shipment");
        Ok(None)
    }
}

#[async_trait]
impl SalesMetricsReader for Ports {
    async fn read(
        &self,
        _: TenantId,
        _: &Period,
        _: &str,
        top: u32,
        _: i64,
    ) -> Result<MetricsData, OrderStorageError> {
        self.called("metrics");
        locked(&self.0.top).push(top);
        Ok(MetricsData {
            sales: SalesTotals::default(),
            costs: Some(SaleCosts::default()),
            by_status: Vec::new(),
            daily: Vec::new(),
            top_products: Vec::new(),
        })
    }
}

fn input() -> OrderListInput {
    OrderListInput::default()
}

fn text(value: &str) -> Option<String> {
    Some(value.to_owned())
}

#[tokio::test]
async fn permission_is_required_before_anything_is_read_or_validated() {
    let ports = Ports::new(&[], Some(order(OrderStatus::Confirmed, NOW)));
    let service = ports.service();
    let id = Some(ports.id());
    let bad = OrderListInput {
        limit: text("x"),
        ..input()
    };
    assert_eq!(
        service.list(&ports, bad).await.map(|_| ()),
        Err(OrderAdminError::Forbidden)
    );
    for result in [
        service.get(&ports, id).await,
        service.confirm(&ports, id).await,
        service.cancel(&ports, id, Some("x"), None).await,
    ] {
        assert_eq!(result.map(|_| ()), Err(OrderAdminError::Forbidden));
    }
    assert_eq!(
        service.metrics(&ports, None, None, None).await.map(|_| ()),
        Err(OrderAdminError::Forbidden)
    );
    assert!(ports.calls().is_empty(), "{:?}", ports.calls());
}

#[tokio::test]
async fn reading_needs_the_read_permission_and_operating_needs_manage() {
    let ports = Ports::new(
        &[OrderPermission::Read],
        Some(order(OrderStatus::AwaitingPayment, NOW + 1)),
    );
    let service = ports.service();
    let id = Some(ports.id());
    assert!(service.get(&ports, id).await.is_ok());
    assert!(service.list(&ports, input()).await.is_ok());
    for result in [
        service.confirm(&ports, id).await,
        service.cancel(&ports, id, Some("out_of_stock"), None).await,
    ] {
        assert_eq!(result.map(|_| ()), Err(OrderAdminError::Forbidden));
    }
    assert_eq!(
        service.authorize_manage(&ports).await,
        Err(OrderAdminError::Forbidden)
    );
}

#[tokio::test]
async fn filters_and_page_are_validated() {
    let ports = Ports::staff(None);
    let service = ports.service();
    let customer = Uuid::new_v4();
    let page = service
        .list(
            &ports,
            OrderListInput {
                status: text("confirmed"),
                fulfillment_status: text("shipped"),
                created_from: text("2026-12-01"),
                created_to: text("2026-12-02"),
                number: text("12"),
                customer_id: text(&customer.to_string()),
                limit: text("10"),
                offset: text("20"),
            },
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!((page.limit, page.offset), (10, 20));
    let filter = locked(&ports.0.filters)[0].clone();
    assert_eq!(filter.status, Some(OrderStatus::Confirmed));
    assert_eq!(filter.fulfillment, Some(FulfillmentStatus::Shipped));
    assert_eq!(filter.number, Some(12));
    assert_eq!(filter.customer_id, Some(customer));
    assert_eq!(filter.timezone, "America/Sao_Paulo");
    let default = service
        .list(&ports, input())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!((default.limit, default.offset), (50, 0));

    for invalid in [
        OrderListInput {
            status: text("paid"),
            ..input()
        },
        OrderListInput {
            fulfillment_status: text("lost"),
            ..input()
        },
        OrderListInput {
            created_from: text("2026-13-01"),
            ..input()
        },
        OrderListInput {
            created_to: text("yesterday"),
            ..input()
        },
        OrderListInput {
            created_from: text("2026-12-02"),
            created_to: text("2026-12-01"),
            ..input()
        },
        OrderListInput {
            number: text("0"),
            ..input()
        },
        OrderListInput {
            customer_id: text("x"),
            ..input()
        },
        OrderListInput {
            limit: text("0"),
            ..input()
        },
        OrderListInput {
            limit: text("101"),
            ..input()
        },
        OrderListInput {
            offset: text("10001"),
            ..input()
        },
        OrderListInput {
            offset: text("-1"),
            ..input()
        },
    ] {
        let described = format!("{invalid:?}");
        assert_eq!(
            service.list(&ports, invalid).await.map(|_| ()),
            Err(OrderAdminError::Validation),
            "{described}"
        );
    }
}

#[tokio::test]
async fn the_detail_records_the_expiry_and_hides_what_does_not_exist() {
    let ports = Ports::staff(Some(order(OrderStatus::AwaitingPayment, NOW)));
    let service = ports.service();
    let read = service
        .get(&ports, Some(ports.id()))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(read.status, OrderStatus::Expired);
    assert_eq!(ports.calls(), ["find", "expire", "find", "shipment"]);
    for id in [Some(Uuid::new_v4()), None] {
        assert_eq!(
            service.get(&ports, id).await.map(|_| ()),
            Err(OrderAdminError::NotFound)
        );
    }
}

#[tokio::test]
async fn confirming_is_idempotent_and_refuses_the_expired() {
    let ports = Ports::staff(Some(order(OrderStatus::AwaitingPayment, NOW + 1)));
    let service = ports.service();
    let id = Some(ports.id());
    for _ in 0..2 {
        let confirmed = service
            .confirm(&ports, id)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(confirmed.status, OrderStatus::Confirmed);
    }
    let writes = ports
        .calls()
        .iter()
        .filter(|call| *call == "confirm")
        .count();
    assert_eq!(writes, 1);

    let overdue = Ports::staff(Some(order(OrderStatus::AwaitingPayment, NOW)));
    assert_eq!(
        overdue
            .service()
            .confirm(&overdue, Some(overdue.id()))
            .await
            .map(|_| ()),
        Err(OrderAdminError::TransitionNotAllowed)
    );
    assert!(!overdue.calls().contains(&"confirm".to_owned()));
}

#[tokio::test]
async fn a_lost_race_is_decided_again_from_the_current_order() {
    for (winner, expected) in [
        (OrderStatus::Confirmed, Ok(OrderStatus::Confirmed)),
        (
            OrderStatus::Cancelled,
            Err(OrderAdminError::TransitionNotAllowed),
        ),
    ] {
        let ports = Ports::staff(Some(order(OrderStatus::AwaitingPayment, NOW + 1)));
        *locked(&ports.0.race) = Some(winner);
        let result = ports.service().confirm(&ports, Some(ports.id())).await;
        assert_eq!(result.map(|order| order.status), expected);
    }
    let ports = Ports::staff(Some(order(OrderStatus::Confirmed, NOW)));
    *locked(&ports.0.race) = Some(OrderStatus::Cancelled);
    let result = ports
        .service()
        .cancel(&ports, Some(ports.id()), Some("out_of_stock"), None)
        .await;
    assert_eq!(result.map(|order| order.status), Ok(OrderStatus::Cancelled));
}

#[tokio::test]
async fn the_store_cancellation_validates_its_reason_and_repeats_without_effect() {
    let ports = Ports::staff(Some(order(OrderStatus::Confirmed, NOW)));
    let service = ports.service();
    let id = Some(ports.id());
    for (reason, note) in [(None, None), (Some("expired"), None), (Some("other"), None)] {
        assert_eq!(
            service.cancel(&ports, id, reason, note).await.map(|_| ()),
            Err(OrderAdminError::Validation)
        );
    }
    assert!(ports.calls().is_empty());
    for reason in ["out_of_stock", "customer_request"] {
        let cancelled = service
            .cancel(&ports, id, Some(reason), None)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(cancelled.cancel_reason, Some(CancelReason::OutOfStock));
    }
    let writes = ports
        .calls()
        .iter()
        .filter(|call| *call == "cancel_by_store")
        .count();
    assert_eq!(writes, 1);
}

#[tokio::test]
async fn metrics_validate_the_period_and_the_ranking_size() {
    let ports = Ports::staff(None);
    let service = ports.service();
    let day = Some("2026-12-01");
    for (top, expected) in [(None, 10), (Some("1"), 1), (Some("50"), 50)] {
        let report = service
            .metrics(&ports, day, day, top)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(report.timezone, "America/Sao_Paulo");
        assert_eq!(locked(&ports.0.top).last(), Some(&expected));
    }
    for (from, to, top) in [
        (None, day, None),
        (day, None, None),
        (Some("x"), day, None),
        (Some("2026-12-02"), day, None),
        (Some("2025-01-01"), day, None),
        (day, day, Some("0")),
        (day, day, Some("51")),
        (day, day, Some("ten")),
    ] {
        assert_eq!(
            service.metrics(&ports, from, to, top).await.map(|_| ()),
            Err(OrderAdminError::Validation),
            "{from:?} {to:?} {top:?}"
        );
    }
}

/// ADR-042: custo e lucro exigem também a leitura do catálogo.
#[tokio::test]
async fn metrics_show_costs_only_to_who_reads_them_in_the_catalog() {
    let day = Some("2026-12-01");
    for (allowed, shown) in [
        (vec![OrderPermission::Read], false),
        (
            vec![OrderPermission::Read, OrderPermission::ReadCosts],
            true,
        ),
    ] {
        let ports = Ports::new(&allowed, None);
        let report = ports
            .service()
            .metrics(&ports, day, day, None)
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(report.costs.is_some(), shown);
    }
    let ports = Ports::new(&[OrderPermission::ReadCosts], None);
    assert_eq!(
        ports
            .service()
            .metrics(&ports, day, day, None)
            .await
            .map(|_| ()),
        Err(OrderAdminError::Forbidden)
    );
}
