use super::*;
use crate::{
    application::Clock,
    sales::{
        CartLine, PurchasableVariant, Quantity,
        admin::{ShipmentView, ShipmentViewReader},
        application::{
            CartCredential, CartError, CartOwner, CartRepository, CartRepositoryError, CartService,
            ConsumerAuthenticator, ConsumerIdentity, CouponEvaluator, CouponOutcome, MergeReport,
            PurchasableVariantReader, SalesStorageError, StockSufficiencyReader, StockUnavailable,
            StoreResolver, StoredCart,
        },
        order::{
            CancelReason, FulfillmentStatus, OrderStatus, PaymentStatus, ShippingAddressInput,
        },
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
};
use uuid::Uuid;

const STORE: &str = "loja";
const NOW: i64 = 1_800_000_000;
const TTL: i64 = 72 * 3600;
const CART_TOKEN: &str = "1111111111111111111111111111111111111111111111111111111111111111";

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|_| panic!("test double must not be poisoned"))
}

fn money(cents: i64) -> Decimal {
    Decimal::new(cents, 2)
}

/// Estado controlado pelos testes, compartilhado por todas as portas.
struct World {
    tenant: TenantId,
    account: Uuid,
    customer: Uuid,
    saved_address: Uuid,
    tall: Uuid,
    lines: Vec<CartLine>,
    now: AtomicI64,
    stock: AtomicBool,
    stock_fails: AtomicBool,
    race_expired: AtomicBool,
    coupon: Mutex<Option<(String, bool)>>,
    delivery: Mutex<Option<DeliveryError>>,
    place_error: Mutex<Option<PlaceError>>,
    placed: Mutex<Vec<PlaceOrder>>,
    orders: Mutex<Vec<(PlaceOrder, OrderRecord)>>,
    expired: Mutex<Vec<Uuid>>,
    shipment: Mutex<Option<ShipmentView>>,
    shipment_fails: AtomicBool,
    costs: Mutex<Option<HashMap<Uuid, Decimal>>>,
}

struct Ports(Arc<World>);

#[async_trait]
impl ShipmentViewReader for Ports {
    async fn shipment_of_order(
        &self,
        _: TenantId,
        _: Uuid,
    ) -> Result<Option<ShipmentView>, OrderStorageError> {
        if self.0.shipment_fails.load(Ordering::SeqCst) {
            return Err(OrderStorageError);
        }
        Ok(locked(&self.0.shipment).clone())
    }
}

#[async_trait]
impl ItemCostReader for Ports {
    async fn unit_costs(
        &self,
        tenant_id: TenantId,
        variant_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Decimal>, OrderStorageError> {
        assert_eq!(tenant_id, self.0.tenant);
        assert_eq!(variant_ids.len(), self.0.lines.len());
        locked(&self.0.costs).clone().ok_or(OrderStorageError)
    }
}

impl Clock for Ports {
    fn now_unix(&self) -> i64 {
        self.0.now.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl StoreResolver for Ports {
    async fn resolve_store(&self, slug: &str) -> Result<Option<TenantId>, SalesStorageError> {
        Ok((slug == STORE).then_some(self.0.tenant))
    }
}

#[async_trait]
impl ConsumerAuthenticator for Ports {
    async fn authenticate(
        &self,
        _store_slug: &str,
        token: Option<&str>,
    ) -> Result<ConsumerIdentity, CartError> {
        (token == Some("session"))
            .then_some(ConsumerIdentity {
                tenant_id: self.0.tenant,
                account_id: self.0.account,
                customer_id: self.0.customer,
            })
            .ok_or(CartError::Unauthenticated)
    }
}

#[async_trait]
impl CartRepository for Ports {
    async fn find(
        &self,
        _tenant_id: TenantId,
        _owner: &CartOwner,
    ) -> Result<Option<StoredCart>, CartRepositoryError> {
        Ok(Some(StoredCart {
            id: Uuid::from_u128(7),
            lines: self.0.lines.clone(),
            coupon_code: locked(&self.0.coupon)
                .as_ref()
                .map(|(code, _)| code.clone()),
            expires_at: "2027-01-27T12:00:00Z".to_owned(),
        }))
    }

    async fn create_guest(&self, _: TenantId, _: &[u8]) -> Result<StoredCart, CartRepositoryError> {
        Err(CartRepositoryError::Storage)
    }
    async fn open_account(
        &self,
        _: TenantId,
        _: Uuid,
        _: &[u8],
    ) -> Result<(StoredCart, bool), CartRepositoryError> {
        Err(CartRepositoryError::Storage)
    }
    async fn merge(
        &self,
        _: TenantId,
        _: &[u8],
        _: Uuid,
    ) -> Result<(StoredCart, Option<MergeReport>), CartRepositoryError> {
        Err(CartRepositoryError::Storage)
    }
    async fn touch(&self, _: TenantId, _: Uuid) -> Result<String, CartRepositoryError> {
        Err(CartRepositoryError::Storage)
    }
    async fn add_item(
        &self,
        _: TenantId,
        _: &CartOwner,
        _: CartLine,
    ) -> Result<StoredCart, CartRepositoryError> {
        Err(CartRepositoryError::Storage)
    }
    async fn set_quantity(
        &self,
        _: TenantId,
        _: &CartOwner,
        _: Uuid,
        _: Quantity,
    ) -> Result<StoredCart, CartRepositoryError> {
        Err(CartRepositoryError::Storage)
    }
    async fn remove_item(
        &self,
        _: TenantId,
        _: &CartOwner,
        _: Uuid,
    ) -> Result<StoredCart, CartRepositoryError> {
        Err(CartRepositoryError::Storage)
    }
    async fn set_coupon(
        &self,
        _: TenantId,
        _: &CartOwner,
        _: Option<&str>,
    ) -> Result<StoredCart, CartRepositoryError> {
        Err(CartRepositoryError::Storage)
    }
}

#[async_trait]
impl PurchasableVariantReader for Ports {
    async fn purchasable_variants(
        &self,
        _tenant_id: TenantId,
        lines: &[(Uuid, Uuid)],
    ) -> Result<HashMap<Uuid, PurchasableVariant>, SalesStorageError> {
        Ok(lines
            .iter()
            .map(|(product_id, variant_id)| {
                let variant = PurchasableVariant {
                    product_id: *product_id,
                    product_name: "Vestido".to_owned(),
                    product_slug: "vestido".to_owned(),
                    variant_name: "Azul".to_owned(),
                    sku: "SKU".to_owned(),
                    options: Vec::new(),
                    unit_price: money(10_000),
                    requires_height: *variant_id == self.0.tall,
                };
                (*variant_id, variant)
            })
            .collect())
    }
}

#[async_trait]
impl StockSufficiencyReader for Ports {
    async fn sufficient_variants(
        &self,
        _tenant_id: TenantId,
        lines: &[(Uuid, u32)],
        _now_unix: i64,
    ) -> Result<HashSet<Uuid>, StockUnavailable> {
        if self.0.stock_fails.load(Ordering::SeqCst) {
            return Err(StockUnavailable);
        }
        Ok(if self.0.stock.load(Ordering::SeqCst) {
            lines.iter().map(|(variant, _)| *variant).collect()
        } else {
            HashSet::new()
        })
    }
}

#[async_trait]
impl CouponEvaluator for Ports {
    async fn evaluate(
        &self,
        _: TenantId,
        code: &str,
        _: Option<Uuid>,
        _: Decimal,
        _: i64,
    ) -> Result<CouponOutcome, SalesStorageError> {
        Ok(match locked(&self.0.coupon).as_ref() {
            Some((_, true)) => CouponOutcome::Applicable {
                code: code.to_owned(),
                discount: money(1_000),
            },
            _ => CouponOutcome::NotApplicable,
        })
    }
}

#[async_trait]
impl CheckoutAddressBook for Ports {
    async fn contact_defaults(
        &self,
        _: &ConsumerIdentity,
    ) -> Result<ContactDefaults, AddressBookError> {
        Ok(ContactDefaults {
            name: "Ana do Perfil".to_owned(),
            email: "conta@example.com".to_owned(),
            phone: Some("+55 11 90000-0000".to_owned()),
        })
    }

    async fn saved_address(
        &self,
        _: &ConsumerIdentity,
        address_id: Uuid,
    ) -> Result<ShippingAddressInput, AddressBookError> {
        (address_id == self.0.saved_address)
            .then(address)
            .ok_or(AddressBookError::NotFound)
    }
}

#[async_trait]
impl CheckoutShipping for Ports {
    async fn confirm(&self, request: &DeliveryRequest) -> Result<ConfirmedDelivery, DeliveryError> {
        if let Some(error) = *locked(&self.0.delivery) {
            return Err(error);
        }
        Ok(ConfirmedDelivery {
            quote_id: request.quote_id,
            method_name: "Padrão".to_owned(),
            fee: money(1_500),
            earliest_date: "2027-01-04".to_owned(),
            latest_date: "2027-01-08".to_owned(),
        })
    }
}

fn record(order: &PlaceOrder) -> OrderRecord {
    OrderRecord {
        id: order.order_id,
        number: 1,
        status: OrderStatus::AwaitingPayment,
        payment_status: PaymentStatus::Pending,
        created_at: "2027-01-01T00:00:00Z".to_owned(),
        expires_at: "2027-01-04T00:00:00Z".to_owned(),
        expires_at_unix: order.expires_at_unix,
        cancelled_at: None,
        cancel_reason: None,
        cancel_note: None,
        confirmed_at: None,
        fulfillment_status: FulfillmentStatus::Unfulfilled,
        customer_id: None,
        currency: "BRL".to_owned(),
        items: Vec::new(),
        subtotal: order.totals.subtotal,
        discount: order.totals.discount,
        delivery_fee: order.totals.delivery_fee,
        total: order.totals.total,
        coupon: None,
        delivery: order.delivery.clone(),
        contact: order.contact.clone(),
        address: order.address.clone(),
        shipment: None,
    }
}

fn close(record: &mut OrderRecord, status: OrderStatus, reason: CancelReason) {
    record.status = status;
    record.payment_status = PaymentStatus::Cancelled;
    record.cancel_reason = Some(reason);
}

#[async_trait]
impl OrderTransactions for Ports {
    async fn place(&self, order: PlaceOrder) -> Result<(), PlaceError> {
        locked(&self.0.placed).push(order.clone());
        let error = locked(&self.0.place_error).take();
        if let Some(error) = error
            && error != PlaceError::DuplicateKey
        {
            return Err(error);
        }
        let stored = record(&order);
        locked(&self.0.orders).push((order, stored));
        error.map_or(Ok(()), Err)
    }

    async fn rotate_guest_token(
        &self,
        _: TenantId,
        order_id: Uuid,
        token_hash: &[u8],
    ) -> Result<(), OrderStorageError> {
        for (order, _) in locked(&self.0.orders).iter_mut() {
            if order.order_id == order_id
                && let OrderOwner::Guest {
                    access_token_hash, ..
                } = &mut order.owner
            {
                *access_token_hash = token_hash.to_vec();
            }
        }
        Ok(())
    }

    async fn cancel(
        &self,
        _: TenantId,
        order_id: Uuid,
        now: i64,
    ) -> Result<bool, OrderStorageError> {
        let mut orders = locked(&self.0.orders);
        // Outra transação expirou o pedido entre a leitura e a gravação.
        if self.0.race_expired.load(Ordering::SeqCst) {
            for (_, stored) in orders.iter_mut() {
                close(stored, OrderStatus::Expired, CancelReason::Expired);
            }
        }
        let found = orders.iter_mut().find(|(order, stored)| {
            order.order_id == order_id
                && stored.status == OrderStatus::AwaitingPayment
                && now < stored.expires_at_unix
        });
        Ok(found
            .map(|(_, stored)| {
                close(
                    stored,
                    OrderStatus::Cancelled,
                    CancelReason::ConsumerRequested,
                )
            })
            .is_some())
    }

    async fn expire(&self, _: TenantId, order_id: Uuid, _: i64) -> Result<(), OrderStorageError> {
        locked(&self.0.expired).push(order_id);
        for (order, stored) in locked(&self.0.orders).iter_mut() {
            if order.order_id == order_id && stored.status == OrderStatus::AwaitingPayment {
                close(stored, OrderStatus::Expired, CancelReason::Expired);
            }
        }
        Ok(())
    }
}

#[async_trait]
impl OrderReader for Ports {
    async fn by_key(
        &self,
        _: TenantId,
        key: &str,
    ) -> Result<Option<KeyedOrder>, OrderStorageError> {
        Ok(locked(&self.0.orders)
            .iter()
            .find(|(order, _)| order.idempotency_key == key)
            .map(|(order, stored)| KeyedOrder {
                owner: order.owner.clone(),
                request_fingerprint: order.request_fingerprint.clone(),
                order: stored.clone(),
            }))
    }

    async fn find(
        &self,
        _: TenantId,
        order_id: Uuid,
        access: &OrderAccess,
    ) -> Result<Option<OrderRecord>, OrderStorageError> {
        Ok(locked(&self.0.orders)
            .iter()
            .filter(|(order, _)| order.order_id == order_id)
            .find(|(order, _)| match (&order.owner, access) {
                (OrderOwner::Account { account_id, .. }, OrderAccess::Account(id)) => {
                    account_id == id
                }
                (
                    OrderOwner::Guest {
                        access_token_hash, ..
                    },
                    OrderAccess::Guest(hash),
                ) => access_token_hash == hash,
                _ => false,
            })
            .map(|(_, stored)| stored.clone()))
    }

    async fn list(
        &self,
        _: TenantId,
        _: Uuid,
        _: u32,
        _: u32,
    ) -> Result<Vec<OrderSummary>, OrderStorageError> {
        Ok(locked(&self.0.orders)
            .iter()
            .map(|(_, stored)| OrderSummary {
                id: stored.id,
                number: stored.number,
                status: stored.status,
                payment_status: stored.payment_status,
                total: stored.total,
                currency: stored.currency.clone(),
                created_at: stored.created_at.clone(),
                expires_at: stored.expires_at.clone(),
                expires_at_unix: stored.expires_at_unix,
            })
            .collect())
    }
}

fn address() -> ShippingAddressInput {
    ShippingAddressInput {
        recipient_name: "Ana Souza".to_owned(),
        postal_code: "01310-100".to_owned(),
        street: "Av. Paulista".to_owned(),
        number: "1000".to_owned(),
        complement: None,
        district: "Bela Vista".to_owned(),
        city: "São Paulo".to_owned(),
        state: "SP".to_owned(),
        country: "BR".to_owned(),
    }
}

fn world() -> (Arc<World>, CheckoutService) {
    let (tall, flat) = (Uuid::new_v4(), Uuid::new_v4());
    let line = |variant_id| CartLine {
        product_id: Uuid::new_v4(),
        variant_id,
        quantity: Quantity::new(1).unwrap_or_else(|_| panic!("valid quantity")),
    };
    let world = Arc::new(World {
        tenant: TenantId(Uuid::new_v4()),
        account: Uuid::new_v4(),
        customer: Uuid::new_v4(),
        saved_address: Uuid::new_v4(),
        tall,
        lines: vec![line(flat), line(tall)],
        now: AtomicI64::new(NOW),
        stock: AtomicBool::new(true),
        stock_fails: AtomicBool::new(false),
        race_expired: AtomicBool::new(false),
        coupon: Mutex::new(None),
        delivery: Mutex::new(None),
        place_error: Mutex::new(None),
        placed: Mutex::default(),
        orders: Mutex::default(),
        expired: Mutex::default(),
        shipment: Mutex::default(),
        shipment_fails: AtomicBool::new(false),
        costs: Mutex::new(Some(HashMap::from([(tall, money(4_125))]))),
    });
    let ports = Arc::new(Ports(world.clone()));
    let carts = CartService::new(
        ports.clone(),
        ports.clone(),
        ports.clone(),
        ports.clone(),
        ports.clone(),
        ports.clone(),
        ports.clone(),
    );
    let service = CheckoutService::new(
        carts,
        ports.clone(),
        ports.clone(),
        ports.clone(),
        ports.clone(),
        ports.clone(),
        ports.clone(),
        ports,
    );
    (world, service)
}

fn tall(world: &World, height_cm: i64) -> ItemHeightInput {
    ItemHeightInput {
        variant_id: world.tall,
        height_cm,
        quantity: None,
    }
}

fn request(world: &World) -> CheckoutRequest {
    CheckoutRequest {
        idempotency_key: Some("key-1".to_owned()),
        contact_name: Some("Ana".to_owned()),
        contact_email: Some("Ana@Example.com".to_owned()),
        contact_phone: None,
        address: Some(address()),
        address_id: None,
        quote_id: Uuid::from_u128(9),
        method_code: "1".to_owned(),
        heights: vec![tall(world, 172)],
        expected_total: None,
    }
}

fn guest() -> CartCredential {
    CartCredential::Guest(Some(CART_TOKEN.to_owned()))
}

fn consumer() -> CartCredential {
    CartCredential::Consumer(Some("session".to_owned()))
}

#[tokio::test]
async fn a_guest_order_copies_the_recalculated_cart() -> Result<(), CheckoutError> {
    let (world, service) = world();
    let outcome = service.checkout(STORE, &guest(), request(&world)).await?;
    assert!(outcome.created);
    let token = outcome.access_token.unwrap_or_default();
    assert_eq!(token.len(), 64);
    let placed = locked(&world.placed)[0].clone();
    assert_eq!(
        placed.owner,
        OrderOwner::Guest {
            cart_token_hash: credentials::token_hash(CART_TOKEN),
            access_token_hash: credentials::token_hash(&token),
        }
    );
    assert_eq!(placed.expires_at_unix, NOW + TTL);
    assert_eq!(placed.totals.total, money(21_500));
    assert_eq!(placed.contact.email(), "ana@example.com");
    assert_eq!(placed.address.postal_code, "01310100");
    let heights: Vec<Option<u16>> = placed
        .lines
        .iter()
        .map(|line| line.height.map(|height| height.get()))
        .collect();
    assert_eq!(heights, [None, Some(172)]);
    assert_eq!(placed.profile_height, None);
    assert_eq!(outcome.order.id, placed.order_id);
    Ok(())
}

#[tokio::test]
async fn a_consumer_order_uses_the_profile_and_keeps_the_height() -> Result<(), CheckoutError> {
    let (world, service) = world();
    let mut input = request(&world);
    input.contact_name = None;
    input.contact_email = None;
    input.address = None;
    input.address_id = Some(world.saved_address);
    let outcome = service.checkout(STORE, &consumer(), input).await?;
    assert_eq!(outcome.access_token, None);
    let placed = locked(&world.placed)[0].clone();
    assert_eq!(placed.contact.name(), "Ana do Perfil");
    assert_eq!(placed.contact.email(), "conta@example.com");
    assert_eq!(placed.contact.phone(), Some("+55 11 90000-0000"));
    assert_eq!(placed.profile_height, Some(172));
    Ok(())
}

#[tokio::test]
async fn invalid_requests_place_nothing() {
    let (world, service) = world();
    type Change = fn(&mut CheckoutRequest, &World);
    let cases: [(&str, Change); 10] = [
        ("no key", |r, _| r.idempotency_key = None),
        ("bad key", |r, _| r.idempotency_key = Some("a b".to_owned())),
        ("long key", |r, _| r.idempotency_key = Some("a".repeat(129))),
        ("no address", |r, _| r.address = None),
        ("two addresses", |r, w| r.address_id = Some(w.saved_address)),
        ("guest without email", |r, _| r.contact_email = None),
        ("missing height", |r, _| r.heights.clear()),
        ("height too low", |r, w| r.heights = vec![tall(w, 49)]),
        ("repeated height", |r, w| {
            r.heights = vec![tall(w, 170), tall(w, 170)]
        }),
        ("unknown variant", |r, w| {
            r.heights.push(ItemHeightInput {
                variant_id: Uuid::new_v4(),
                ..tall(w, 170)
            })
        }),
    ];
    for (name, change) in cases {
        let mut input = request(&world);
        change(&mut input, &world);
        let result = service.checkout(STORE, &guest(), input).await;
        assert_eq!(result.err(), Some(CheckoutError::Validation), "{name}");
    }
    let mut input = request(&world);
    input.address = None;
    input.address_id = Some(world.saved_address);
    let result = service.checkout(STORE, &guest(), input).await;
    assert_eq!(result.err(), Some(CheckoutError::Validation), "guest saved");
    let mut input = request(&world);
    input.address = None;
    input.address_id = Some(Uuid::new_v4());
    let result = service.checkout(STORE, &consumer(), input).await;
    assert_eq!(result.err(), Some(CheckoutError::NotFound));
    let result = service.checkout("outra", &guest(), request(&world)).await;
    assert_eq!(result.err(), Some(CheckoutError::NotFound));
    let expired = CartCredential::Consumer(Some("old".to_owned()));
    let result = service.checkout(STORE, &expired, request(&world)).await;
    assert_eq!(result.err(), Some(CheckoutError::Unauthenticated));
    assert!(locked(&world.placed).is_empty());
}

#[tokio::test]
async fn stale_data_blocks_the_order() {
    let (world, service) = world();
    let attempt = async |input: CheckoutRequest| {
        service
            .checkout(STORE, &guest(), input)
            .await
            .map(|outcome| outcome.created)
    };
    for (error, expected) in [
        (DeliveryError::QuoteChanged, CheckoutError::QuoteChanged),
        (
            DeliveryError::MethodUnavailable,
            CheckoutError::MethodUnavailable,
        ),
        (DeliveryError::NotAvailable, CheckoutError::NotAvailable),
        (DeliveryError::NotFound, CheckoutError::NotFound),
        (DeliveryError::NotQuotable, CheckoutError::CartNotReady),
        (DeliveryError::Storage, CheckoutError::Storage),
    ] {
        *locked(&world.delivery) = Some(error);
        assert_eq!(attempt(request(&world)).await, Err(expected));
    }
    *locked(&world.delivery) = None;
    let mut input = request(&world);
    input.expected_total = Some(money(1));
    assert_eq!(attempt(input).await, Err(CheckoutError::TotalChanged));
    *locked(&world.coupon) = Some(("OFF".to_owned(), false));
    assert_eq!(
        attempt(request(&world)).await,
        Err(CheckoutError::CouponNotApplicable)
    );
    world.stock.store(false, Ordering::SeqCst);
    assert_eq!(
        attempt(request(&world)).await,
        Err(CheckoutError::CartNotReady)
    );
    assert!(locked(&world.placed).is_empty());
    world.stock.store(true, Ordering::SeqCst);
    *locked(&world.coupon) = None;
    for (error, expected) in [
        (PlaceError::CartGone, CheckoutError::NotFound),
        (PlaceError::CartChanged, CheckoutError::CartChanged),
        (
            PlaceError::ItemsUnavailable,
            CheckoutError::ItemsUnavailable,
        ),
        (
            PlaceError::CouponNotApplicable,
            CheckoutError::CouponNotApplicable,
        ),
        (PlaceError::Storage, CheckoutError::Storage),
    ] {
        *locked(&world.place_error) = Some(error);
        assert_eq!(attempt(request(&world)).await, Err(expected));
    }
}

#[tokio::test]
async fn repeating_the_key_returns_the_same_order() -> Result<(), CheckoutError> {
    let (world, service) = world();
    let first = service.checkout(STORE, &guest(), request(&world)).await?;
    let mut again = request(&world);
    again.expected_total = None;
    let second = service.checkout(STORE, &guest(), again).await?;
    assert!(!second.created);
    assert_eq!(second.order.id, first.order.id);
    assert_ne!(second.access_token, first.access_token);
    assert_eq!(locked(&world.placed).len(), 1);
    let read = async |token: Option<String>| {
        service
            .get(STORE, &OrderCredential::Guest(token), Some(first.order.id))
            .await
    };
    assert_eq!(
        read(first.access_token).await.err(),
        Some(CheckoutError::NotFound)
    );
    assert!(read(second.access_token).await.is_ok());

    let mut other = request(&world);
    other.method_code = "2".to_owned();
    let conflict = Some(CheckoutError::IdempotencyConflict);
    assert_eq!(
        service.checkout(STORE, &guest(), other).await.err(),
        conflict
    );
    let result = service.checkout(STORE, &consumer(), request(&world)).await;
    assert_eq!(result.err(), conflict);
    let other_cart = CartCredential::Guest(Some("2".repeat(64)));
    let result = service.checkout(STORE, &other_cart, request(&world)).await;
    assert_eq!(result.err(), conflict);

    world.now.store(NOW + TTL, Ordering::SeqCst);
    let late = service.checkout(STORE, &guest(), request(&world)).await?;
    assert_eq!(late.order.status, OrderStatus::Expired);
    Ok(())
}

#[tokio::test]
async fn a_concurrent_duplicate_key_is_replayed() -> Result<(), CheckoutError> {
    let (world, service) = world();
    *locked(&world.place_error) = Some(PlaceError::DuplicateKey);
    let outcome = service
        .checkout(STORE, &consumer(), request(&world))
        .await?;
    assert!(!outcome.created);
    Ok(())
}

#[tokio::test]
async fn reads_expire_and_cancellation_follows_the_state() -> Result<(), CheckoutError> {
    let (world, service) = world();
    let owner = OrderCredential::Consumer(Some("session".to_owned()));
    let id = service
        .checkout(STORE, &consumer(), request(&world))
        .await?
        .order
        .id;
    let anonymous = OrderCredential::Guest(None);
    assert_eq!(
        service.get(STORE, &anonymous, Some(id)).await.err(),
        Some(CheckoutError::NotFound)
    );
    assert_eq!(
        service.get(STORE, &owner, None).await.err(),
        Some(CheckoutError::NotFound)
    );
    let cancelled = service.cancel(STORE, &owner, Some(id)).await?;
    assert_eq!(cancelled.status, OrderStatus::Cancelled);
    let again = service.cancel(STORE, &owner, Some(id)).await?;
    assert_eq!(again, cancelled);

    let mut input = request(&world);
    input.idempotency_key = Some("key-2".to_owned());
    let id = service.checkout(STORE, &consumer(), input).await?.order.id;
    world.now.store(NOW + TTL, Ordering::SeqCst);
    let listed = service.list(STORE, Some("session"), 25, 0).await?;
    assert!(
        listed
            .iter()
            .all(|order| order.status != OrderStatus::AwaitingPayment)
    );
    assert_eq!(*locked(&world.expired), [id]);
    let read = service.get(STORE, &owner, Some(id)).await?;
    assert_eq!(read.status, OrderStatus::Expired);
    assert_eq!(
        service.cancel(STORE, &owner, Some(id)).await.err(),
        Some(CheckoutError::NotCancellable)
    );
    Ok(())
}

#[tokio::test]
async fn listing_needs_a_session_and_a_sane_page() {
    let (_, service) = world();
    for bearer in [None, Some("old")] {
        let result = service.list(STORE, bearer, 25, 0).await;
        assert_eq!(result.err(), Some(CheckoutError::Unauthenticated));
    }
    for limit in [0, 101] {
        let result = service.list(STORE, Some("session"), limit, 0).await;
        assert_eq!(result.err(), Some(CheckoutError::Validation));
    }
}

#[tokio::test]
async fn degraded_availability_blocks_the_checkout() {
    let (world, service) = world();
    world.stock_fails.store(true, Ordering::SeqCst);
    let result = service.checkout(STORE, &guest(), request(&world)).await;
    assert_eq!(result.err(), Some(CheckoutError::CartNotReady));
}

#[tokio::test]
async fn a_cancellation_that_loses_the_race_decides_again() -> Result<(), CheckoutError> {
    let (world, service) = world();
    let owner = OrderCredential::Consumer(Some("session".to_owned()));
    let id = service
        .checkout(STORE, &consumer(), request(&world))
        .await?
        .order
        .id;
    world.race_expired.store(true, Ordering::SeqCst);
    assert_eq!(
        service.cancel(STORE, &owner, Some(id)).await.err(),
        Some(CheckoutError::NotCancellable)
    );
    Ok(())
}

#[tokio::test]
async fn the_detail_carries_the_shipment_when_there_is_one() -> Result<(), CheckoutError> {
    let (world, service) = world();
    let owner = OrderCredential::Consumer(Some("session".to_owned()));
    let id = service
        .checkout(STORE, &consumer(), request(&world))
        .await?
        .order
        .id;
    assert_eq!(service.get(STORE, &owner, Some(id)).await?.shipment, None);
    let shipment = ShipmentView {
        id: Uuid::new_v4(),
        status: "shipped".to_owned(),
        carrier: None,
        tracking_code: None,
        shipped_at: "2027-01-02T00:00:00Z".to_owned(),
        events: Vec::new(),
    };
    *locked(&world.shipment) = Some(shipment.clone());
    assert_eq!(
        service.get(STORE, &owner, Some(id)).await?.shipment,
        Some(shipment)
    );
    world.shipment_fails.store(true, Ordering::SeqCst);
    assert_eq!(
        service.get(STORE, &owner, Some(id)).await.err(),
        Some(CheckoutError::Storage)
    );
    Ok(())
}

#[tokio::test]
async fn a_confirmed_order_is_not_cancelled_by_the_consumer() -> Result<(), CheckoutError> {
    let (world, service) = world();
    let owner = OrderCredential::Consumer(Some("session".to_owned()));
    let id = service
        .checkout(STORE, &consumer(), request(&world))
        .await?
        .order
        .id;
    for (_, stored) in locked(&world.orders).iter_mut() {
        stored.status = OrderStatus::Confirmed;
    }
    world.now.store(NOW + TTL, Ordering::SeqCst);
    assert_eq!(
        service.get(STORE, &owner, Some(id)).await?.status,
        OrderStatus::Confirmed
    );
    assert_eq!(
        service.cancel(STORE, &owner, Some(id)).await.err(),
        Some(CheckoutError::NotCancellable)
    );
    Ok(())
}

#[tokio::test]
async fn a_buyer_at_the_open_order_limit_is_told_so_and_can_still_repeat()
-> Result<(), CheckoutError> {
    let (world, service) = world();
    *locked(&world.place_error) = Some(PlaceError::TooManyOpenOrders);
    let refused = service.checkout(STORE, &guest(), request(&world)).await;
    assert_eq!(refused.err(), Some(CheckoutError::TooManyOpenOrders));
    assert!(locked(&world.orders).is_empty());

    let first = service.checkout(STORE, &guest(), request(&world)).await?;
    // Já no teto, a repetição do checkout concluído nem chega à transação.
    *locked(&world.place_error) = Some(PlaceError::TooManyOpenOrders);
    let again = service.checkout(STORE, &guest(), request(&world)).await?;
    assert!(!again.created);
    assert_eq!(again.order.id, first.order.id);
    assert_eq!(locked(&world.placed).len(), 2);
    Ok(())
}

/// ADR-042: o pedido leva o custo atual das peças que têm custo.
#[tokio::test]
async fn the_order_copies_the_current_unit_costs() -> Result<(), CheckoutError> {
    let (world, service) = world();
    service.checkout(STORE, &guest(), request(&world)).await?;
    assert_eq!(
        locked(&world.placed)[0].unit_costs,
        HashMap::from([(world.tall, money(4_125))])
    );
    Ok(())
}

#[tokio::test]
async fn a_cost_that_cannot_be_read_never_blocks_the_sale() -> Result<(), CheckoutError> {
    let (world, service) = world();
    *locked(&world.costs) = None;
    service.checkout(STORE, &guest(), request(&world)).await?;
    assert!(locked(&world.placed)[0].unit_costs.is_empty());
    Ok(())
}
