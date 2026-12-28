use super::{
    AddItem, CartCredential, CartError, CartOwner, CartRepository, CartRepositoryError,
    CartService, ConsumerAuthenticator, ConsumerIdentity, CouponEvaluator, CouponOutcome,
    MergeReport, PurchasableVariantReader, SalesStorageError, StockSufficiencyReader,
    StockUnavailable, StoreResolver, StoredCart,
};
use crate::{
    application::Clock,
    credentials,
    identity::TenantId,
    sales::{
        CartLine, CouponState, LineState, PurchasableVariant, Quantity, merge_lines,
        quantity_after_add,
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use uuid::Uuid;

const STORE: &str = "loja";
const EXPIRES_AT: &str = "2027-01-27T12:00:00Z";

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|_| panic!("test double must not be poisoned"))
}

fn money(cents: i64) -> Decimal {
    Decimal::new(cents, 2)
}

struct FakeStores(TenantId);

#[async_trait]
impl StoreResolver for FakeStores {
    async fn resolve_store(&self, slug: &str) -> Result<Option<TenantId>, SalesStorageError> {
        Ok((slug == STORE).then_some(self.0))
    }
}

#[derive(Clone)]
struct FakeCart {
    token_hash: Vec<u8>,
    account: Option<Uuid>,
    merged_into: Option<Uuid>,
    cart: StoredCart,
}

#[derive(Default)]
struct FakeRepository {
    carts: Mutex<Vec<FakeCart>>,
    calls: Mutex<Vec<&'static str>>,
}

impl FakeRepository {
    fn called(&self, call: &'static str) {
        locked(&self.calls).push(call);
    }

    fn change(
        &self,
        owner: &CartOwner,
        change: impl FnOnce(&mut StoredCart) -> Result<(), CartRepositoryError>,
    ) -> Result<StoredCart, CartRepositoryError> {
        let mut carts = locked(&self.carts);
        let found = carts
            .iter_mut()
            .filter(|cart| cart.merged_into.is_none())
            .find(|cart| match owner {
                CartOwner::Guest(hash) => &cart.token_hash == hash && cart.account.is_none(),
                CartOwner::Account(account) => cart.account == Some(*account),
            })
            .ok_or(CartRepositoryError::NotFound)?;
        change(&mut found.cart)?;
        Ok(found.cart.clone())
    }
}

#[async_trait]
impl CartRepository for FakeRepository {
    async fn create_guest(
        &self,
        _tenant_id: TenantId,
        token_hash: &[u8],
    ) -> Result<StoredCart, CartRepositoryError> {
        self.called("create_guest");
        let cart = StoredCart {
            id: Uuid::new_v4(),
            lines: Vec::new(),
            coupon_code: None,
            expires_at: EXPIRES_AT.to_owned(),
        };
        locked(&self.carts).push(FakeCart {
            token_hash: token_hash.to_vec(),
            account: None,
            merged_into: None,
            cart: cart.clone(),
        });
        Ok(cart)
    }

    async fn open_account(
        &self,
        tenant_id: TenantId,
        account_id: Uuid,
        token_hash: &[u8],
    ) -> Result<(StoredCart, bool), CartRepositoryError> {
        self.called("open_account");
        if let Ok(cart) = self.change(&CartOwner::Account(account_id), |_| Ok(())) {
            return Ok((cart, false));
        }
        let cart = self.create_guest(tenant_id, token_hash).await?;
        if let Some(created) = locked(&self.carts).last_mut() {
            created.account = Some(account_id);
        }
        Ok((cart, true))
    }

    async fn merge(
        &self,
        _tenant_id: TenantId,
        guest_token_hash: &[u8],
        account_id: Uuid,
    ) -> Result<(StoredCart, Option<MergeReport>), CartRepositoryError> {
        self.called("merge");
        let mut carts = locked(&self.carts);
        let guest = carts
            .iter()
            .position(|cart| cart.token_hash == guest_token_hash)
            .ok_or(CartRepositoryError::NotFound)?;
        let target = carts
            .iter()
            .position(|cart| cart.account == Some(account_id) && cart.merged_into.is_none());
        if carts[guest].account == Some(account_id) {
            return Ok((carts[guest].cart.clone(), None));
        }
        if let Some(merged_into) = carts[guest].merged_into {
            return target
                .filter(|&index| carts[index].cart.id == merged_into)
                .map(|index| (carts[index].cart.clone(), None))
                .ok_or(CartRepositoryError::NotFound);
        }
        if carts[guest].account.is_some() {
            return Err(CartRepositoryError::NotFound);
        }
        let Some(target) = target else {
            carts[guest].account = Some(account_id);
            return Ok((carts[guest].cart.clone(), Some(MergeReport::default())));
        };
        let source = carts[guest].cart.clone();
        let outcome = merge_lines(&carts[target].cart.lines, &source.lines);
        carts[guest].merged_into = Some(carts[target].cart.id);
        let cart = &mut carts[target].cart;
        cart.lines = outcome.lines;
        cart.coupon_code = source.coupon_code.or(cart.coupon_code.take());
        Ok((
            cart.clone(),
            Some(MergeReport {
                capped: outcome.capped,
                dropped: outcome.dropped,
            }),
        ))
    }

    async fn find(
        &self,
        _tenant_id: TenantId,
        owner: &CartOwner,
    ) -> Result<Option<StoredCart>, CartRepositoryError> {
        self.called("find");
        match self.change(owner, |_| Ok(())) {
            Ok(cart) => Ok(Some(cart)),
            Err(CartRepositoryError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn touch(
        &self,
        _tenant_id: TenantId,
        _cart_id: Uuid,
    ) -> Result<String, CartRepositoryError> {
        self.called("touch");
        Ok(EXPIRES_AT.to_owned())
    }

    async fn add_item(
        &self,
        _tenant_id: TenantId,
        owner: &CartOwner,
        line: CartLine,
    ) -> Result<StoredCart, CartRepositoryError> {
        self.called("add_item");
        self.change(owner, |cart| {
            let count = cart.lines.len();
            let existing = cart
                .lines
                .iter_mut()
                .find(|existing| existing.variant_id == line.variant_id);
            let quantity = quantity_after_add(
                existing.as_ref().map(|line| line.quantity),
                line.quantity,
                count,
            )?;
            match existing {
                Some(existing) => existing.quantity = quantity,
                None => cart.lines.push(line),
            }
            Ok(())
        })
    }

    async fn set_quantity(
        &self,
        _tenant_id: TenantId,
        owner: &CartOwner,
        variant_id: Uuid,
        quantity: Quantity,
    ) -> Result<StoredCart, CartRepositoryError> {
        self.called("set_quantity");
        self.change(owner, |cart| {
            cart.lines
                .iter_mut()
                .find(|line| line.variant_id == variant_id)
                .ok_or(CartRepositoryError::NotFound)?
                .quantity = quantity;
            Ok(())
        })
    }

    async fn set_coupon(
        &self,
        _tenant_id: TenantId,
        owner: &CartOwner,
        code: Option<&str>,
    ) -> Result<StoredCart, CartRepositoryError> {
        self.called("set_coupon");
        self.change(owner, |cart| {
            cart.coupon_code = code.map(str::to_owned);
            Ok(())
        })
    }

    async fn remove_item(
        &self,
        _tenant_id: TenantId,
        owner: &CartOwner,
        variant_id: Uuid,
    ) -> Result<StoredCart, CartRepositoryError> {
        self.called("remove_item");
        self.change(owner, |cart| {
            let before = cart.lines.len();
            cart.lines.retain(|line| line.variant_id != variant_id);
            (cart.lines.len() < before)
                .then_some(())
                .ok_or(CartRepositoryError::NotFound)
        })
    }
}

/// Catálogo publicado; `fails` faz toda leitura seguinte falhar.
#[derive(Default)]
struct FakeVariants {
    published: Mutex<HashMap<Uuid, PurchasableVariant>>,
    fails: Mutex<bool>,
}

impl FakeVariants {
    /// Publica uma variante e devolve `(product_id, variant_id)`.
    fn publish(&self, cents: i64) -> (Uuid, Uuid) {
        let (product_id, variant_id) = (Uuid::new_v4(), Uuid::new_v4());
        locked(&self.published).insert(
            variant_id,
            PurchasableVariant {
                product_id,
                product_name: "Camiseta".to_owned(),
                product_slug: "camiseta".to_owned(),
                variant_name: "P".to_owned(),
                sku: "CAM-P".to_owned(),
                options: Vec::new(),
                unit_price: money(cents),
                requires_height: true,
            },
        );
        (product_id, variant_id)
    }
}

#[async_trait]
impl PurchasableVariantReader for FakeVariants {
    async fn purchasable_variants(
        &self,
        _tenant_id: TenantId,
        lines: &[(Uuid, Uuid)],
    ) -> Result<HashMap<Uuid, PurchasableVariant>, SalesStorageError> {
        if *locked(&self.fails) {
            return Err(SalesStorageError);
        }
        let variants = locked(&self.published);
        Ok(lines
            .iter()
            .filter_map(|(product_id, variant_id)| {
                variants
                    .get(variant_id)
                    .filter(|variant| variant.product_id == *product_id)
                    .map(|variant| (*variant_id, variant.clone()))
            })
            .collect())
    }
}

/// Saldo ilimitado, salvo o informado; pode falhar ou demorar.
#[derive(Default)]
struct FakeStock {
    balances: Mutex<HashMap<Uuid, u32>>,
    fails: Mutex<bool>,
    delay: Mutex<Duration>,
}

#[async_trait]
impl StockSufficiencyReader for FakeStock {
    async fn sufficient_variants(
        &self,
        _tenant_id: TenantId,
        lines: &[(Uuid, u32)],
        _now_unix: i64,
    ) -> Result<HashSet<Uuid>, StockUnavailable> {
        let delay = *locked(&self.delay);
        tokio::time::sleep(delay).await;
        if *locked(&self.fails) {
            return Err(StockUnavailable);
        }
        let balances = locked(&self.balances);
        Ok(lines
            .iter()
            .filter(|(variant, quantity)| {
                balances
                    .get(variant)
                    .is_none_or(|balance| balance >= quantity)
            })
            .map(|(variant, _)| *variant)
            .collect())
    }
}

struct FakeClock;

impl Clock for FakeClock {
    fn now_unix(&self) -> i64 {
        150
    }
}

/// Aceita só os códigos cadastrados, com desconto fixo, e guarda o que recebeu.
#[derive(Default)]
struct FakeCoupons {
    applicable: Mutex<HashMap<&'static str, i64>>,
    evaluations: Mutex<Vec<(String, Option<Uuid>, Decimal)>>,
    fails: Mutex<bool>,
}

#[async_trait]
impl CouponEvaluator for FakeCoupons {
    async fn evaluate(
        &self,
        _tenant_id: TenantId,
        code: &str,
        customer_id: Option<Uuid>,
        subtotal: Decimal,
        _now_unix: i64,
    ) -> Result<CouponOutcome, SalesStorageError> {
        locked(&self.evaluations).push((code.to_owned(), customer_id, subtotal));
        if *locked(&self.fails) {
            return Err(SalesStorageError);
        }
        let code = code.trim().to_ascii_uppercase();
        Ok(match locked(&self.applicable).get(code.as_str()) {
            Some(cents) => CouponOutcome::Applicable {
                discount: money(*cents).min(subtotal),
                code,
            },
            None => CouponOutcome::NotApplicable,
        })
    }
}

/// Sessões válidas por token; cada uma é uma conta com o seu cliente.
#[derive(Default)]
struct FakeConsumers {
    sessions: Mutex<HashMap<String, ConsumerIdentity>>,
}

#[async_trait]
impl ConsumerAuthenticator for FakeConsumers {
    async fn authenticate(
        &self,
        _store_slug: &str,
        token: Option<&str>,
    ) -> Result<ConsumerIdentity, CartError> {
        token
            .and_then(|token| locked(&self.sessions).get(token).copied())
            .ok_or(CartError::Unauthenticated)
    }
}

struct Harness {
    tenant: TenantId,
    consumers: Arc<FakeConsumers>,
    coupons: Arc<FakeCoupons>,
    stock: Arc<FakeStock>,
    repository: Arc<FakeRepository>,
    variants: Arc<FakeVariants>,
    service: CartService,
}

fn harness() -> Harness {
    let repository = Arc::new(FakeRepository::default());
    let variants = Arc::new(FakeVariants::default());
    let stock = Arc::new(FakeStock::default());
    let coupons = Arc::new(FakeCoupons::default());
    let tenant = TenantId(Uuid::new_v4());
    let consumers = Arc::new(FakeConsumers::default());
    let service = CartService::new(
        Arc::new(FakeStores(tenant)),
        repository.clone(),
        variants.clone(),
        stock.clone(),
        coupons.clone(),
        Arc::new(FakeClock),
        consumers.clone(),
    )
    .with_availability_timeout(Duration::from_millis(50));
    Harness {
        tenant,
        consumers,
        coupons,
        stock,
        repository,
        variants,
        service,
    }
}

impl Harness {
    /// Uma sessão nova, de outra conta.
    fn sign_in(&self) -> (CartCredential, ConsumerIdentity) {
        let identity = ConsumerIdentity {
            tenant_id: self.tenant,
            account_id: Uuid::new_v4(),
            customer_id: Uuid::new_v4(),
        };
        let token = Uuid::new_v4().to_string();
        locked(&self.consumers.sessions).insert(token.clone(), identity);
        (CartCredential::Consumer(Some(token)), identity)
    }

    async fn guest(&self) -> CartCredential {
        let created = self
            .service
            .create(STORE, &CartCredential::Guest(None))
            .await
            .unwrap_or_else(|error| panic!("cart should be created: {error}"));
        let token = created
            .token
            .unwrap_or_else(|| panic!("guest cart should have a token"));
        CartCredential::Guest(Some(token.expose().to_owned()))
    }
}

fn add(item: (Uuid, Uuid), quantity: u32) -> AddItem {
    AddItem {
        product_id: item.0,
        variant_id: item.1,
        quantity,
    }
}

#[tokio::test]
async fn a_new_guest_cart_is_empty_and_only_the_token_hash_is_stored() {
    let harness = harness();
    let created = harness
        .service
        .create(STORE, &CartCredential::Guest(None))
        .await
        .unwrap_or_else(|error| panic!("cart should be created: {error}"));
    let token = created
        .token
        .unwrap_or_else(|| panic!("guest cart should have a token"));
    let stored = locked(&harness.repository.carts)[0].token_hash.clone();
    assert_eq!(stored.len(), 32);
    assert_eq!(stored, credentials::token_hash(token.expose()));
    assert!(created.created);
    assert!(created.view.summary.lines.is_empty());
    assert_eq!(created.view.summary.total.to_string(), "0.00");
    assert_eq!(created.view.expires_at, EXPIRES_AT);
}

#[tokio::test]
async fn unresolved_stores_and_malformed_tokens_never_reach_the_repository() {
    let harness = harness();
    for (store, credential) in [
        ("outra", CartCredential::Guest(None)),
        (STORE, CartCredential::Guest(None)),
        (STORE, CartCredential::Guest(Some("abc".to_owned()))),
        ("outra", CartCredential::Guest(Some("a".repeat(64)))),
    ] {
        assert_eq!(
            harness.service.get(store, &credential).await.err(),
            Some(CartError::NotFound)
        );
    }
    assert_eq!(
        harness
            .service
            .create("outra", &CartCredential::Guest(None))
            .await
            .err(),
        Some(CartError::NotFound)
    );
    assert!(locked(&harness.repository.calls).is_empty());
    assert_eq!(
        harness
            .service
            .get(STORE, &CartCredential::Guest(Some("a".repeat(64))))
            .await
            .err(),
        Some(CartError::NotFound)
    );
}

#[tokio::test]
async fn adding_sums_lines_and_prices_come_from_the_catalog() {
    let harness = harness();
    let cart = harness.guest().await;
    let item = harness.variants.publish(5990);
    for quantity in [1, 2] {
        harness
            .service
            .add_item(STORE, &cart, add(item, quantity))
            .await
            .unwrap_or_else(|error| panic!("item should be added: {error}"));
    }
    let view = harness
        .service
        .get(STORE, &cart)
        .await
        .unwrap_or_else(|error| panic!("cart should be read: {error}"));
    assert_eq!(view.summary.lines.len(), 1);
    assert_eq!(view.summary.lines[0].line.quantity.get(), 3);
    assert_eq!(view.summary.lines[0].state, LineState::Purchasable);
    assert_eq!(view.summary.subtotal.to_string(), "179.70");
}

#[tokio::test]
async fn invalid_items_and_limits_do_not_change_the_cart() {
    let harness = harness();
    let cart = harness.guest().await;
    let item = harness.variants.publish(100);
    let unknown = (item.0, Uuid::new_v4());
    let other_product = (Uuid::new_v4(), item.1);
    for wrong in [unknown, other_product] {
        assert_eq!(
            harness
                .service
                .add_item(STORE, &cart, add(wrong, 1))
                .await
                .err(),
            Some(CartError::ItemNotPurchasable)
        );
    }
    for quantity in [0, 100] {
        assert_eq!(
            harness
                .service
                .add_item(STORE, &cart, add(item, quantity))
                .await
                .err(),
            Some(CartError::Validation)
        );
    }
    assert!(!locked(&harness.repository.calls).contains(&"add_item"));

    harness
        .service
        .add_item(STORE, &cart, add(item, 99))
        .await
        .unwrap_or_else(|error| panic!("item should be added: {error}"));
    assert_eq!(
        harness
            .service
            .add_item(STORE, &cart, add(item, 1))
            .await
            .err(),
        Some(CartError::Validation)
    );
    for _ in 1..50 {
        let next = harness.variants.publish(100);
        harness
            .service
            .add_item(STORE, &cart, add(next, 1))
            .await
            .unwrap_or_else(|error| panic!("item should be added: {error}"));
    }
    let extra = harness.variants.publish(100);
    assert_eq!(
        harness
            .service
            .add_item(STORE, &cart, add(extra, 1))
            .await
            .err(),
        Some(CartError::LineLimit)
    );
}

#[tokio::test]
async fn quantity_is_replaced_and_missing_lines_are_not_found() {
    let harness = harness();
    let cart = harness.guest().await;
    let item = harness.variants.publish(1000);
    harness
        .service
        .add_item(STORE, &cart, add(item, 5))
        .await
        .unwrap_or_else(|error| panic!("item should be added: {error}"));
    let view = harness
        .service
        .set_quantity(STORE, &cart, item.1, 2)
        .await
        .unwrap_or_else(|error| panic!("quantity should be set: {error}"));
    assert_eq!(view.summary.subtotal.to_string(), "20.00");
    assert_eq!(
        harness
            .service
            .set_quantity(STORE, &cart, item.1, 0)
            .await
            .err(),
        Some(CartError::Validation)
    );
    assert_eq!(
        harness
            .service
            .set_quantity(STORE, &cart, Uuid::new_v4(), 1)
            .await
            .err(),
        Some(CartError::NotFound)
    );
    let view = harness
        .service
        .remove_item(STORE, &cart, item.1)
        .await
        .unwrap_or_else(|error| panic!("item should be removed: {error}"));
    assert!(view.summary.lines.is_empty());
    assert_eq!(
        harness
            .service
            .remove_item(STORE, &cart, item.1)
            .await
            .err(),
        Some(CartError::NotFound)
    );
}

#[tokio::test]
async fn unconfirmed_availability_makes_every_line_unavailable() {
    let harness = harness();
    let cart = harness.guest().await;
    let item = harness.variants.publish(1000);
    harness
        .service
        .add_item(STORE, &cart, add(item, 1))
        .await
        .unwrap_or_else(|error| panic!("item should be added: {error}"));
    for (fails, delay) in [(true, Duration::ZERO), (false, Duration::from_millis(500))] {
        *locked(&harness.stock.fails) = fails;
        *locked(&harness.stock.delay) = delay;
        let view = harness
            .service
            .get(STORE, &cart)
            .await
            .unwrap_or_else(|error| panic!("cart should be read: {error}"));
        assert!(view.summary.availability_degraded);
        assert!(!view.summary.ready_for_checkout);
        assert_eq!(view.summary.lines[0].state, LineState::Unavailable);
        assert_eq!(view.summary.subtotal.to_string(), "0.00");
    }
}

#[tokio::test]
async fn lines_reflect_current_stock_and_publication_and_reads_are_stable() {
    let harness = harness();
    let cart = harness.guest().await;
    let scarce = harness.variants.publish(1000);
    let withdrawn = harness.variants.publish(500);
    for item in [scarce, withdrawn] {
        harness
            .service
            .add_item(STORE, &cart, add(item, 3))
            .await
            .unwrap_or_else(|error| panic!("item should be added: {error}"));
    }
    locked(&harness.stock.balances).insert(scarce.1, 2);
    locked(&harness.variants.published).remove(&withdrawn.1);

    let read = || async {
        harness
            .service
            .get(STORE, &cart)
            .await
            .unwrap_or_else(|error| panic!("cart should be read: {error}"))
    };
    let view = read().await;
    let states: Vec<LineState> = view.summary.lines.iter().map(|line| line.state).collect();
    assert_eq!(states, [LineState::Unavailable, LineState::NotPurchasable]);
    assert_eq!(view.summary.subtotal.to_string(), "0.00");
    assert!(!view.summary.ready_for_checkout && !view.summary.availability_degraded);
    assert_eq!(view, read().await);
}

#[tokio::test]
async fn a_refused_coupon_is_not_stored_and_an_applicable_one_is_normalized() {
    let harness = harness();
    let cart = harness.guest().await;
    let buyable = harness.variants.publish(1000);
    let scarce = harness.variants.publish(700);
    for item in [buyable, scarce] {
        harness
            .service
            .add_item(STORE, &cart, add(item, 2))
            .await
            .unwrap_or_else(|error| panic!("item should be added: {error}"));
    }
    locked(&harness.stock.balances).insert(scarce.1, 1);
    assert_eq!(
        harness
            .service
            .apply_coupon(STORE, &cart, "nope")
            .await
            .err(),
        Some(CartError::CouponNotApplicable)
    );
    assert!(!locked(&harness.repository.calls).contains(&"set_coupon"));

    locked(&harness.coupons.applicable).insert("OFF", 500);
    let view = harness
        .service
        .apply_coupon(STORE, &cart, " off ")
        .await
        .unwrap_or_else(|error| panic!("coupon should apply: {error}"));
    assert_eq!(
        locked(&harness.repository.carts)[0]
            .cart
            .coupon_code
            .as_deref(),
        Some("OFF")
    );
    assert_eq!(view.summary.discount.to_string(), "5.00");
    assert_eq!(view.summary.total.to_string(), "15.00");
    // O avaliador só vê o subtotal comprável, e nenhum cliente para convidado.
    assert!(
        locked(&harness.coupons.evaluations)
            .iter()
            .all(|(_, customer, subtotal)| customer.is_none() && *subtotal == money(2000))
    );

    locked(&harness.coupons.applicable).clear();
    let view = harness
        .service
        .get(STORE, &cart)
        .await
        .unwrap_or_else(|error| panic!("cart should be read: {error}"));
    assert_eq!(
        view.summary.coupon,
        Some(CouponState::NotApplicable {
            code: "OFF".to_owned()
        })
    );
    assert_eq!(view.summary.discount.to_string(), "0.00");
    let view = harness
        .service
        .remove_coupon(STORE, &cart)
        .await
        .unwrap_or_else(|error| panic!("coupon should be removed: {error}"));
    assert_eq!(view.summary.coupon, None);
}

#[tokio::test]
async fn an_invalid_session_never_falls_back_to_the_guest_cart() {
    let harness = harness();
    harness.guest().await;
    for credential in [
        CartCredential::Consumer(None),
        CartCredential::Consumer(Some("expired".to_owned())),
    ] {
        assert_eq!(
            harness.service.get(STORE, &credential).await.err(),
            Some(CartError::Unauthenticated)
        );
        assert_eq!(
            harness.service.create(STORE, &credential).await.err(),
            Some(CartError::Unauthenticated)
        );
    }
}

#[tokio::test]
async fn the_account_cart_is_obtained_once_and_evaluates_coupons_for_the_customer() {
    let harness = harness();
    let (session, identity) = harness.sign_in();
    assert_eq!(
        harness.service.get(STORE, &session).await.err(),
        Some(CartError::NotFound)
    );
    for created in [true, false] {
        let cart = harness
            .service
            .create(STORE, &session)
            .await
            .unwrap_or_else(|error| panic!("cart should open: {error}"));
        assert_eq!(cart.created, created);
        assert!(cart.token.is_none());
    }
    locked(&harness.coupons.applicable).insert("OFF", 100);
    harness
        .service
        .apply_coupon(STORE, &session, "off")
        .await
        .unwrap_or_else(|error| panic!("coupon should apply: {error}"));
    assert!(
        locked(&harness.coupons.evaluations)
            .iter()
            .all(|(_, customer, _)| *customer == Some(identity.customer_id))
    );
}

#[tokio::test]
async fn merging_requires_a_session_and_a_guest_token_and_reports_only_once() {
    let harness = harness();
    let (session, identity) = harness.sign_in();
    let CartCredential::Consumer(bearer) = session.clone() else {
        panic!("session expected");
    };
    let guest = harness.guest().await;
    let CartCredential::Guest(token) = guest.clone() else {
        panic!("guest expected");
    };
    let item = harness.variants.publish(100);
    harness
        .service
        .add_item(STORE, &guest, add(item, 98))
        .await
        .unwrap_or_else(|error| panic!("item should be added: {error}"));
    assert_eq!(
        harness
            .service
            .merge(STORE, None, token.as_deref())
            .await
            .err(),
        Some(CartError::Unauthenticated)
    );
    for missing in [None, Some("abc")] {
        assert_eq!(
            harness
                .service
                .merge(STORE, bearer.as_deref(), missing)
                .await
                .err(),
            Some(CartError::NotFound)
        );
    }
    assert!(!locked(&harness.repository.calls).contains(&"merge"));

    harness
        .service
        .create(STORE, &session)
        .await
        .unwrap_or_else(|error| panic!("cart should open: {error}"));
    harness
        .service
        .add_item(STORE, &session, add(item, 5))
        .await
        .unwrap_or_else(|error| panic!("item should be added: {error}"));
    locked(&harness.coupons.applicable).insert("OFF", 100);
    harness
        .service
        .apply_coupon(STORE, &guest, "off")
        .await
        .unwrap_or_else(|error| panic!("coupon should apply: {error}"));
    let merged = harness
        .service
        .merge(STORE, bearer.as_deref(), token.as_deref())
        .await
        .unwrap_or_else(|error| panic!("carts should merge: {error}"));
    assert_eq!(
        merged.report,
        Some(MergeReport {
            capped: vec![item.1],
            dropped: Vec::new(),
        })
    );
    assert_eq!(merged.view.summary.lines[0].line.quantity.get(), 99);
    assert_eq!(
        merged.view.summary.coupon,
        Some(CouponState::Applied {
            code: "OFF".to_owned(),
            discount: money(100),
        })
    );
    assert_eq!(
        locked(&harness.coupons.evaluations)
            .last()
            .map(|(_, customer, _)| *customer),
        Some(Some(identity.customer_id))
    );
    let repeated = harness
        .service
        .merge(STORE, bearer.as_deref(), token.as_deref())
        .await
        .unwrap_or_else(|error| panic!("repeated merge should answer: {error}"));
    assert_eq!(repeated.report, None);
    assert_eq!(repeated.view.summary.lines[0].line.quantity.get(), 99);
    assert_eq!(
        harness.service.get(STORE, &guest).await.err(),
        Some(CartError::NotFound)
    );
    let (CartCredential::Consumer(other), _) = harness.sign_in() else {
        panic!("session expected");
    };
    assert_eq!(
        harness
            .service
            .merge(STORE, other.as_deref(), token.as_deref())
            .await
            .err(),
        Some(CartError::NotFound)
    );
}

/// O comando já gravado não pode responder erro: a repetição somaria de novo.
#[tokio::test]
async fn a_committed_add_answers_a_degraded_summary_when_the_catalog_read_fails() {
    let harness = harness();
    let cart = harness.guest().await;
    let item = harness.variants.publish(1000);
    harness
        .service
        .add_item(STORE, &cart, add(item, 2))
        .await
        .unwrap_or_else(|error| panic!("item should be added: {error}"));
    *locked(&harness.variants.fails) = true;

    // A leitura antes da escrita ainda recusa sem gravar.
    let other = (item.0, Uuid::new_v4());
    assert_eq!(
        harness
            .service
            .add_item(STORE, &cart, add(other, 1))
            .await
            .err(),
        Some(CartError::Storage)
    );
    *locked(&harness.variants.fails) = false;
    harness.variants.publish(500);

    // Falha só depois do commit: o resumo sai degradado, nunca um erro.
    let view = harness
        .service
        .set_quantity(STORE, &cart, item.1, 4)
        .await
        .unwrap_or_else(|error| panic!("quantity should be set: {error}"));
    assert_eq!(view.summary.lines[0].line.quantity.get(), 4);
    *locked(&harness.variants.fails) = true;
    let view = harness
        .service
        .set_quantity(STORE, &cart, item.1, 5)
        .await
        .unwrap_or_else(|error| panic!("committed change should answer: {error}"));
    assert_eq!(view.summary.lines.len(), 1);
    let line = &view.summary.lines[0];
    assert_eq!(line.line.quantity.get(), 5);
    assert_eq!(line.state, LineState::Unavailable);
    assert!(line.variant.is_none() && line.line_total.is_none());
    assert_eq!(view.summary.total.to_string(), "0.00");
    assert!(view.summary.availability_degraded && !view.summary.ready_for_checkout);
    // A leitura simples continua podendo responder indisponível.
    assert_eq!(
        harness.service.get(STORE, &cart).await.err(),
        Some(CartError::Storage)
    );
}

#[tokio::test]
async fn a_committed_change_keeps_answering_when_the_coupon_evaluation_fails() {
    let harness = harness();
    let cart = harness.guest().await;
    let item = harness.variants.publish(1000);
    harness
        .service
        .add_item(STORE, &cart, add(item, 1))
        .await
        .unwrap_or_else(|error| panic!("item should be added: {error}"));
    locked(&harness.coupons.applicable).insert("OFF", 100);
    harness
        .service
        .apply_coupon(STORE, &cart, "off")
        .await
        .unwrap_or_else(|error| panic!("coupon should apply: {error}"));
    *locked(&harness.coupons.fails) = true;

    let view = harness
        .service
        .add_item(STORE, &cart, add(item, 1))
        .await
        .unwrap_or_else(|error| panic!("committed add should answer: {error}"));
    assert_eq!(view.summary.lines[0].line.quantity.get(), 2);
    assert_eq!(
        view.summary.coupon,
        Some(CouponState::NotApplicable {
            code: "OFF".to_owned()
        })
    );
    assert_eq!(view.summary.discount.to_string(), "0.00");
    assert!(view.summary.availability_degraded && !view.summary.ready_for_checkout);
}

#[tokio::test]
async fn a_committed_merge_keeps_its_report_when_the_catalog_read_fails() {
    let harness = harness();
    let (session, _) = harness.sign_in();
    let CartCredential::Consumer(bearer) = session.clone() else {
        panic!("session expected");
    };
    let guest = harness.guest().await;
    let CartCredential::Guest(token) = guest.clone() else {
        panic!("guest expected");
    };
    let item = harness.variants.publish(100);
    harness
        .service
        .add_item(STORE, &guest, add(item, 98))
        .await
        .unwrap_or_else(|error| panic!("item should be added: {error}"));
    harness
        .service
        .create(STORE, &session)
        .await
        .unwrap_or_else(|error| panic!("cart should open: {error}"));
    harness
        .service
        .add_item(STORE, &session, add(item, 5))
        .await
        .unwrap_or_else(|error| panic!("item should be added: {error}"));
    *locked(&harness.variants.fails) = true;

    let merged = harness
        .service
        .merge(STORE, bearer.as_deref(), token.as_deref())
        .await
        .unwrap_or_else(|error| panic!("committed merge should answer: {error}"));
    assert_eq!(
        merged.report,
        Some(MergeReport {
            capped: vec![item.1],
            dropped: Vec::new(),
        })
    );
    assert_eq!(merged.view.summary.lines[0].line.quantity.get(), 99);
    assert!(merged.view.summary.availability_degraded);
}

#[test]
fn credentials_are_redacted_from_debug_output() {
    for credential in [
        CartCredential::Guest(Some("guest-secret".to_owned())),
        CartCredential::Consumer(Some("bearer-secret".to_owned())),
    ] {
        let debug = format!("{credential:?}");
        assert!(!debug.contains("secret"), "{debug}");
    }
    assert!(format!("{:?}", CartCredential::Guest(None)).contains("Guest"));
}

/// Ciclo 6 (ADR-033): a base da cotação de frete é o carrinho recalculado agora.
#[tokio::test]
async fn the_quote_basis_reflects_the_cart_after_the_coupon_without_renewing_it() {
    let harness = harness();
    locked(&harness.coupons.applicable).insert("DEZ", 1000);
    let cart = harness.guest().await;
    let empty = harness
        .service
        .quote_basis(STORE, &cart)
        .await
        .unwrap_or_else(|error| panic!("basis of an empty cart: {error}"));
    assert_eq!(empty.tenant_id, harness.tenant);
    assert_eq!(empty.customer_id, None);
    assert!(!empty.has_purchasable_line);
    assert_eq!(empty.fingerprint.len(), 32);

    let item = harness.variants.publish(5990);
    harness
        .service
        .add_item(STORE, &cart, add(item, 2))
        .await
        .unwrap_or_else(|error| panic!("item should be added: {error}"));
    let before = harness
        .service
        .quote_basis(STORE, &cart)
        .await
        .unwrap_or_else(|error| panic!("basis: {error}"));
    assert_eq!(before.cart_id, empty.cart_id);
    assert_ne!(before.fingerprint, empty.fingerprint);
    assert!(before.has_purchasable_line);
    assert_eq!(before.subtotal_after_discount, money(11_980));

    harness
        .service
        .apply_coupon(STORE, &cart, "dez")
        .await
        .unwrap_or_else(|error| panic!("coupon should apply: {error}"));
    locked(&harness.repository.calls).clear();
    let after = harness
        .service
        .quote_basis(STORE, &cart)
        .await
        .unwrap_or_else(|error| panic!("basis with coupon: {error}"));
    assert_eq!(after.subtotal_after_discount, money(10_980));
    assert_ne!(after.fingerprint, before.fingerprint);
    assert_eq!(*locked(&harness.repository.calls), ["find"]);

    let (session, identity) = harness.sign_in();
    harness
        .service
        .create(STORE, &session)
        .await
        .unwrap_or_else(|error| panic!("account cart: {error}"));
    let account = harness
        .service
        .quote_basis(STORE, &session)
        .await
        .unwrap_or_else(|error| panic!("account basis: {error}"));
    assert_eq!(account.customer_id, Some(identity.customer_id));
    assert_eq!(
        harness.service.quote_basis("outra", &cart).await.err(),
        Some(CartError::NotFound)
    );
}
