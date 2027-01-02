//! Checkout e pedidos via PostgreSQL (Parte 2, Ciclo 7; ADR-034).
//!
//! Requer `TEST_DATABASE_URL` e `DATABASE_URL` apontando para a mesma base dedicada:
//! `cargo test --locked --test checkout_api`.

use argon2::{Argon2, PasswordHasher};
use axum::http::header;
use fdc_backend::{
    application::Clock,
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
    consumers::{
        application::ConsumerAccountService,
        infrastructure::{
            ConsumerCheckoutAddressBook, CustomersProfileAdapter, PgConsumerAccountRepository,
        },
    },
    customers::{application::CustomersService, infrastructure::PgCustomersRepository},
    identity::{TenantId, application::IdentityService, infrastructure::PgIdentityRepository},
    inventory::{
        application::{ReleaseReason, ReservationError},
        infrastructure::{
            PgInventoryRepository, release_reservations_on_connection,
            reserve_variants_on_connection,
        },
    },
    order_transactions::PgOrderTransactions,
    promotions::{application::CouponEvaluationService, infrastructure::PgPromotionsRepository},
    sales::{
        CartLine, LineOption, Quantity,
        application::{
            CartCredential, CartOwner, CartRepository, CartService, StockSufficiencyReader,
        },
        cart_fingerprint_input,
        checkout::{
            CheckoutError, CheckoutRequest, CheckoutService, ConfirmedDelivery, ItemCostReader,
            OrderAccess, OrderCredential, OrderOwner, OrderReader, OrderStorageError,
            OrderTransactions, PlaceError, PlaceOrder,
        },
        infrastructure::{PgCartRepository, PgOrderReader},
        order::{
            CancelReason, HeightCm, ItemHeightInput, OrderContact, OrderLine, OrderStatus,
            OrderTotals, ShippingAddress, ShippingAddressInput,
        },
    },
    shipping::{
        application::ShippingQuoteService,
        infrastructure::{
            ConsumerPostalCodeAdapter, PgShippingRepository, SalesCartQuoteSource,
            ShippingCheckoutAdapter, shipments::PgShipmentRepository,
        },
    },
    storefront::{application::StorefrontResolver, infrastructure::PgStorefrontRepository},
};
use reqwest::{Client, Method, StatusCode};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    collections::HashMap,
    env,
    error::Error,
    io,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicI64, Ordering},
    },
};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const OWNER_PASSWORD: &str = "checkout-test-password-123";
const A: usize = 0;
const B: usize = 1;
const CLOSED: usize = 2;

struct Fixture {
    tenants: [Uuid; 3],
    owners: [Uuid; 3],
}

impl Fixture {
    fn new() -> Self {
        Self {
            tenants: [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()],
            owners: [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()],
        }
    }

    fn slug(&self, store: usize) -> String {
        format!("checkout-{}", self.tenants[store])
    }

    fn owner_email(&self, store: usize) -> String {
        format!("checkout-owner-{}@example.test", self.owners[store])
    }
}

/// Um produto publicado e `active` com uma variante, inserido direto no banco.
#[derive(Clone, Copy, Debug)]
struct Seed {
    product: Uuid,
    variant: Uuid,
}

async fn seed_product(
    database: &PgPool,
    fixture: &Fixture,
    store: usize,
    price: &str,
    stock: i64,
) -> TestResult<Seed> {
    let product = Uuid::new_v4();
    let tenant = fixture.tenants[store];
    sqlx::query(
        "INSERT INTO catalog_products (id, tenant_id, name, slug, status, price) \
         VALUES ($1, $2, 'Camiseta', $3, 'active', $4::numeric)",
    )
    .bind(product)
    .bind(tenant)
    .bind(format!("camiseta-{}", product.simple()))
    .bind(price)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO storefront_product_publications \
         (tenant_id, product_id, published_by_user_id) VALUES ($1, $2, $3)",
    )
    .bind(tenant)
    .bind(product)
    .bind(fixture.owners[store])
    .execute(database)
    .await?;
    let variant = seed_variant(database, tenant, product, None, stock).await?;
    Ok(Seed { product, variant })
}

/// Variante `active` de um produto, com preço próprio opcional e uma opção "Tamanho".
async fn seed_variant(
    database: &PgPool,
    tenant: Uuid,
    product: Uuid,
    price: Option<&str>,
    stock: i64,
) -> TestResult<Uuid> {
    let variant = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO catalog_variants \
         (id, tenant_id, product_id, sku, option_signature, name, price) \
         VALUES ($1, $2, $3, $4, $4, 'P', $5::numeric)",
    )
    .bind(variant)
    .bind(tenant)
    .bind(product)
    .bind(format!("SKU-{}", variant.simple()))
    .bind(price)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO catalog_variant_options \
         (tenant_id, product_id, variant_id, option_name, option_name_key, option_value, \
          option_value_key) \
         VALUES ($1, $2, $3, 'Tamanho', 'tamanho', 'P', 'p')",
    )
    .bind(tenant)
    .bind(product)
    .bind(variant)
    .execute(database)
    .await?;
    set_stock(database, tenant, variant, stock).await?;
    Ok(variant)
}

async fn set_stock(database: &PgPool, tenant: Uuid, variant: Uuid, stock: i64) -> TestResult<()> {
    sqlx::query(
        "INSERT INTO inventory_stock_balances (tenant_id, location_id, variant_id, quantity) \
         SELECT tenant_id, id, $2, $3 FROM inventory_locations WHERE tenant_id = $1 \
         ON CONFLICT (tenant_id, location_id, variant_id) DO UPDATE SET quantity = $3",
    )
    .bind(tenant)
    .bind(variant)
    .bind(stock)
    .execute(database)
    .await?;
    Ok(())
}

fn ensure(condition: bool, message: impl Into<String>) -> TestResult<()> {
    if condition {
        Ok(())
    } else {
        Err(message.into().into())
    }
}

async fn database() -> PgPool {
    let url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|error| panic!("test database migrations must apply: {error}"));
    database
}

/// Cria as três lojas, executa o fluxo e remove tudo, mesmo quando o fluxo falha.
async fn with_fixture<F>(flow: F)
where
    F: AsyncFnOnce(&PgPool, &Arc<Fixture>) -> TestResult<()>,
{
    let database = database().await;
    let fixture = Arc::new(Fixture::new());
    let result: TestResult<()> = async {
        insert_fixture(&database, &fixture).await?;
        flow(&database, &fixture).await
    }
    .await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("checkout fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("checkout flow failed: {error}"));
}

async fn insert_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    let password_hash = Argon2::default()
        .hash_password(OWNER_PASSWORD.as_bytes())?
        .to_string();
    for store in [A, B, CLOSED] {
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Loja', $2)")
            .bind(fixture.tenants[store])
            .bind(fixture.slug(store))
            .execute(database)
            .await?;
        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
            .bind(fixture.owners[store])
            .bind(fixture.owner_email(store))
            .bind(&password_hash)
            .execute(database)
            .await?;
        sqlx::query(
            "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
             VALUES ($1, $2, TRUE, 'owner')",
        )
        .bind(fixture.owners[store])
        .bind(fixture.tenants[store])
        .execute(database)
        .await?;
    }
    Ok(())
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query("DELETE FROM auth_sessions WHERE user_id = ANY($1)")
        .bind(fixture.owners.as_slice())
        .execute(database)
        .await?;
    for statement in [
        "DELETE FROM promotions_coupon_redemptions WHERE tenant_id = ANY($1)",
        "DELETE FROM promotions_coupons WHERE tenant_id = ANY($1)",
        "DELETE FROM tenants WHERE id = ANY($1)",
    ] {
        sqlx::query(statement)
            .bind(fixture.tenants.as_slice())
            .execute(database)
            .await?;
    }
    sqlx::query("DELETE FROM users WHERE id = ANY($1)")
        .bind(fixture.owners.as_slice())
        .execute(database)
        .await?;
    Ok(())
}

// --- Inventory: reservas e disponibilidade ---

/// Um instante fixo para as comparações de expiração.
const NOW: i64 = 1_800_000_000;

async fn reserve(
    database: &PgPool,
    tenant: Uuid,
    order: Uuid,
    items: &[(Uuid, u32)],
    now: i64,
) -> Result<(), ReservationError> {
    let mut transaction = database
        .begin()
        .await
        .map_err(|_| ReservationError::Storage)?;
    reserve_variants_on_connection(
        &mut transaction,
        TenantId(tenant),
        order,
        items,
        now + 100,
        now,
    )
    .await?;
    transaction
        .commit()
        .await
        .map_err(|_| ReservationError::Storage)
}

async fn active_reserved(database: &PgPool, tenant: Uuid) -> TestResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT COALESCE(SUM(quantity), 0)::bigint FROM inventory_stock_reservations \
         WHERE tenant_id = $1 AND released_at IS NULL",
    )
    .bind(tenant)
    .fetch_one(database)
    .await?)
}

#[tokio::test]
async fn reservations_are_all_or_nothing_and_count_against_availability() {
    with_fixture(async |database, fixture| {
        let tenant = fixture.tenants[A];
        let shirt = seed_product(database, fixture, A, "10", 3).await?;
        let hat = seed_product(database, fixture, A, "10", 1).await?;
        let unstocked = Uuid::new_v4();
        let order = Uuid::new_v4();
        reserve(
            database,
            tenant,
            order,
            &[(shirt.variant, 2), (hat.variant, 1)],
            NOW,
        )
        .await?;
        ensure(
            active_reserved(database, tenant).await? == 3,
            "both reserved",
        )?;

        let other = Uuid::new_v4();
        let refused = reserve(
            database,
            tenant,
            other,
            &[(shirt.variant, 1), (hat.variant, 1), (unstocked, 1)],
            NOW,
        )
        .await;
        let Err(ReservationError::Unavailable(mut missing)) = refused else {
            return Err(format!("expected unavailable, got {refused:?}").into());
        };
        missing.sort_unstable();
        let mut expected = vec![hat.variant, unstocked];
        expected.sort_unstable();
        ensure(missing == expected, "the missing variants are listed")?;
        ensure(active_reserved(database, tenant).await? == 3, "nothing new")?;

        let inventory = PgInventoryRepository::new(database.clone());
        let lines = [(shirt.variant, 2), (hat.variant, 1)];
        let sufficient = inventory
            .sufficient_variants(TenantId(tenant), &lines, NOW)
            .await?;
        ensure(sufficient.is_empty(), "reservations reduce availability")?;
        let sufficient = inventory
            .sufficient_variants(TenantId(tenant), &[(shirt.variant, 1)], NOW)
            .await?;
        ensure(sufficient.contains(&shirt.variant), "one unit is left")?;
        // No instante do prazo a reserva já não conta, mesmo sem nada gravado.
        let sufficient = inventory
            .sufficient_variants(TenantId(tenant), &lines, NOW + 100)
            .await?;
        ensure(sufficient.len() == 2, "expired reservations do not count")?;
        reserve(
            database,
            tenant,
            Uuid::new_v4(),
            &[(hat.variant, 1)],
            NOW + 100,
        )
        .await?;

        let mut connection = database.acquire().await?;
        for expected in [2, 0] {
            let released = release_reservations_on_connection(
                &mut connection,
                TenantId(tenant),
                order,
                ReleaseReason::Cancelled,
                NOW,
            )
            .await?;
            ensure(released == expected, format!("released {released}"))?;
        }
        let reasons: Vec<String> = sqlx::query_scalar(
            "SELECT release_reason FROM inventory_stock_reservations \
             WHERE tenant_id = $1 AND reference_id = $2 AND released_at IS NOT NULL",
        )
        .bind(tenant)
        .bind(order)
        .fetch_all(database)
        .await?;
        ensure(reasons == ["cancelled", "cancelled"], "the reason is kept")?;
        let sufficient = inventory
            .sufficient_variants(TenantId(tenant), &[(shirt.variant, 3)], NOW)
            .await?;
        ensure(sufficient.contains(&shirt.variant), "released units return")
    })
    .await;
}

// --- Unit of Work do pedido ---

const TTL: i64 = 72 * 3600;

fn brl(value: i64) -> Decimal {
    Decimal::new(value * 100, 2)
}

/// Instante atual do banco: o carrinho expira pelo relógio dele.
async fn database_now(database: &PgPool) -> TestResult<i64> {
    Ok(
        sqlx::query_scalar("SELECT extract(epoch FROM now())::bigint")
            .fetch_one(database)
            .await?,
    )
}

/// Carrinho de convidado real e o pedido que o consumiria; 10,00 a unidade, 15,00 de frete.
async fn prepared_order(
    database: &PgPool,
    tenant: Uuid,
    items: &[(Seed, u32)],
    coupon: Option<&str>,
    now: i64,
) -> TestResult<PlaceOrder> {
    let tenant_id = TenantId(tenant);
    let carts = PgCartRepository::new(database.clone());
    let token_hash = credentials_hash();
    carts.create_guest(tenant_id, &token_hash).await?;
    let owner = CartOwner::Guest(token_hash.clone());
    let mut cart_lines = Vec::new();
    for (seed, quantity) in items {
        cart_lines.push(CartLine {
            product_id: seed.product,
            variant_id: seed.variant,
            quantity: Quantity::new(*quantity)?,
        });
    }
    let mut cart = None;
    for line in &cart_lines {
        cart = Some(carts.add_item(tenant_id, &owner, *line).await?);
    }
    if coupon.is_some() {
        cart = Some(carts.set_coupon(tenant_id, &owner, coupon).await?);
    }
    let cart = cart.ok_or("the cart has lines")?;
    let discount = if coupon.is_some() { brl(1) } else { brl(0) };
    let lines: Vec<OrderLine> = cart_lines
        .iter()
        .enumerate()
        .map(|(position, line)| {
            let line_subtotal = brl(10 * i64::from(line.quantity.get()));
            let discount = if position == 0 { discount } else { brl(0) };
            OrderLine {
                product_id: line.product_id,
                variant_id: line.variant_id,
                quantity: line.quantity.get(),
                product_name: "Camiseta".to_owned(),
                variant_name: "P".to_owned(),
                sku: "SKU".to_owned(),
                options: vec![LineOption {
                    name: "Tamanho".to_owned(),
                    value: "P".to_owned(),
                }],
                unit_price: brl(10),
                line_subtotal,
                discount,
                line_total: line_subtotal - discount,
                requires_height: true,
                height: HeightCm::new(170).ok(),
            }
        })
        .collect();
    let totals = OrderTotals::new(&lines, brl(15));
    Ok(PlaceOrder {
        tenant_id,
        order_id: Uuid::new_v4(),
        cart_id: cart.id,
        cart_fingerprint: fdc_backend::credentials::token_hash(&cart_fingerprint_input(
            &cart.lines,
            coupon,
        )),
        idempotency_key: Uuid::new_v4().to_string(),
        request_fingerprint: credentials_hash(),
        owner: OrderOwner::Guest {
            cart_token_hash: token_hash,
            access_token_hash: credentials_hash(),
        },
        // Um comprador por pedido: o teto de pedidos abertos tem testes próprios (ADR-036).
        contact: OrderContact::new("Ana", &format!("ana-{}@example.com", Uuid::new_v4()), None)?,
        address: ShippingAddress::new(ShippingAddressInput {
            recipient_name: "Ana".to_owned(),
            postal_code: "01310100".to_owned(),
            street: "Av. Paulista".to_owned(),
            number: "1000".to_owned(),
            complement: None,
            district: "Bela Vista".to_owned(),
            city: "São Paulo".to_owned(),
            state: "SP".to_owned(),
            country: "BR".to_owned(),
        })?,
        delivery: ConfirmedDelivery {
            quote_id: Uuid::new_v4(),
            method_name: "Padrão".to_owned(),
            fee: brl(15),
            earliest_date: "2027-01-04".to_owned(),
            latest_date: "2027-01-08".to_owned(),
        },
        lines,
        unit_costs: HashMap::new(),
        totals,
        coupon_code: coupon.map(str::to_owned),
        profile_height: None,
        now_unix: now,
        expires_at_unix: now + TTL,
    })
}

/// 32 bytes distintos a cada chamada.
fn credentials_hash() -> Vec<u8> {
    fdc_backend::credentials::token_hash(&Uuid::new_v4().to_string())
}

async fn seed_coupon(
    database: &PgPool,
    tenant: Uuid,
    owner: Uuid,
    code: &str,
    limit: i64,
) -> TestResult<()> {
    sqlx::query(
        "INSERT INTO promotions_coupons \
         (id, tenant_id, code, discount_type, discount_value, status, usage_limit, created_by_user_id) \
         VALUES ($1, $2, $3, 'fixed_brl', 1, 'active', $4, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(code)
    .bind(limit)
    .bind(owner)
    .execute(database)
    .await?;
    Ok(())
}

async fn count(database: &PgPool, table: &str, tenant: Uuid) -> TestResult<i64> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM {table} WHERE tenant_id = $1"
    )))
    .bind(tenant)
    .fetch_one(database)
    .await?)
}

async fn active_redemptions(database: &PgPool, tenant: Uuid) -> TestResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM promotions_coupon_redemptions \
         WHERE tenant_id = $1 AND released_at IS NULL",
    )
    .bind(tenant)
    .fetch_one(database)
    .await?)
}

fn guest_access(order: &PlaceOrder) -> OrderAccess {
    match &order.owner {
        OrderOwner::Guest {
            access_token_hash, ..
        } => OrderAccess::Guest(access_token_hash.clone()),
        OrderOwner::Account { account_id, .. } => OrderAccess::Account(*account_id),
    }
}

#[tokio::test]
async fn placing_an_order_is_atomic_and_numbered_per_store() {
    with_fixture(async |database, fixture| {
        let (a, b) = (fixture.tenants[A], fixture.tenants[B]);
        let now = database_now(database).await?;
        let transactions = PgOrderTransactions::new(database.clone());
        let reader = PgOrderReader::new(database.clone());
        let shirt = seed_product(database, fixture, A, "10", 10).await?;
        let hat = seed_product(database, fixture, A, "10", 1).await?;
        let other = seed_product(database, fixture, B, "10", 5).await?;
        seed_coupon(database, a, fixture.owners[A], "UMAVEZ", 1).await?;

        let order =
            prepared_order(database, a, &[(shirt, 2), (hat, 1)], Some("UMAVEZ"), now).await?;
        transactions.place(order.clone()).await?;
        let stored = reader
            .find(TenantId(a), order.order_id, &guest_access(&order))
            .await?
            .ok_or("the order is readable")?;
        ensure(stored.number == 1, "first number of the store")?;
        ensure(stored.status == OrderStatus::AwaitingPayment, "awaiting")?;
        ensure(stored.expires_at_unix == now + TTL, "72 h")?;
        ensure(stored.total == brl(30) - brl(1) + brl(15), "total")?;
        ensure(stored.items.len() == 2, "items")?;
        ensure(
            stored.items[0].options == order.lines[0].options
                && stored.items[0].height_cm == Some(170),
            "item snapshot",
        )?;
        let coupon = stored.coupon.ok_or("coupon snapshot")?;
        ensure(coupon.discount_type == "fixed_brl", "coupon type")?;
        ensure(stored.contact == order.contact, "contact")?;
        ensure(stored.address == order.address, "address")?;
        ensure(stored.delivery == order.delivery, "delivery")?;
        ensure(active_reserved(database, a).await? == 3, "reserved")?;
        ensure(active_redemptions(database, a).await? == 1, "redeemed")?;
        let carts = PgCartRepository::new(database.clone());
        let OrderOwner::Guest {
            cart_token_hash, ..
        } = order.owner.clone()
        else {
            return Err("guest".into());
        };
        ensure(
            carts
                .find(TenantId(a), &CartOwner::Guest(cart_token_hash))
                .await?
                .is_none(),
            "the cart was consumed",
        )?;
        ensure(
            reader
                .find(TenantId(b), order.order_id, &guest_access(&order))
                .await?
                .is_none(),
            "tenant scoped",
        )?;

        // Carrinho já consumido.
        let mut again = order.clone();
        again.order_id = Uuid::new_v4();
        again.idempotency_key = Uuid::new_v4().to_string();
        ensure(
            transactions.place(again).await == Err(PlaceError::CartGone),
            "consumed cart",
        )?;

        // Cada falha desfaz tudo.
        let numbered = async || -> TestResult<(i64, i64, i64, i64)> {
            Ok((
                count(database, "sales_orders", a).await?,
                active_reserved(database, a).await?,
                active_redemptions(database, a).await?,
                sqlx::query_scalar(
                    "SELECT last_number FROM sales_order_counters WHERE tenant_id = $1",
                )
                .bind(a)
                .fetch_one(database)
                .await?,
            ))
        };
        let before = numbered().await?;
        let sold_out = prepared_order(database, a, &[(shirt, 1), (hat, 1)], None, now).await?;
        ensure(
            transactions.place(sold_out).await == Err(PlaceError::ItemsUnavailable),
            "hat is gone",
        )?;
        let used = prepared_order(database, a, &[(shirt, 1)], Some("UMAVEZ"), now).await?;
        ensure(
            transactions.place(used).await == Err(PlaceError::CouponNotApplicable),
            "coupon limit",
        )?;
        let mut changed = prepared_order(database, a, &[(shirt, 1)], None, now).await?;
        changed.cart_fingerprint = credentials_hash();
        ensure(
            transactions.place(changed).await == Err(PlaceError::CartChanged),
            "cart changed",
        )?;
        let mut duplicate = prepared_order(database, a, &[(shirt, 1)], None, now).await?;
        duplicate.idempotency_key = order.idempotency_key.clone();
        ensure(
            transactions.place(duplicate).await == Err(PlaceError::DuplicateKey),
            "duplicate key",
        )?;
        ensure(numbered().await? == before, "nothing was written")?;

        let next = prepared_order(database, a, &[(shirt, 1)], None, now).await?;
        transactions.place(next.clone()).await?;
        let first_of_b = prepared_order(database, b, &[(other, 1)], None, now).await?;
        transactions.place(first_of_b.clone()).await?;
        for (tenant, order, number) in [(a, &next, 2), (b, &first_of_b, 1)] {
            let stored = reader
                .find(TenantId(tenant), order.order_id, &guest_access(order))
                .await?
                .ok_or("readable")?;
            ensure(stored.number == number, format!("number {}", stored.number))?;
        }
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn concurrent_checkouts_never_oversell() {
    with_fixture(async |database, fixture| {
        let tenant = fixture.tenants[A];
        let now = database_now(database).await?;
        let shirt = seed_product(database, fixture, A, "10", 5).await?;
        let mut orders = Vec::new();
        for _ in 0..20 {
            orders.push(prepared_order(database, tenant, &[(shirt, 1)], None, now).await?);
        }
        let mut tasks = tokio::task::JoinSet::new();
        for order in orders {
            let transactions = PgOrderTransactions::new(database.clone());
            tasks.spawn(async move { transactions.place(order).await });
        }
        let mut placed = 0;
        while let Some(result) = tasks.join_next().await {
            match result? {
                Ok(()) => placed += 1,
                Err(PlaceError::ItemsUnavailable) => {}
                Err(error) => return Err(error.into()),
            }
        }
        ensure(placed == 5, format!("{placed} orders"))?;
        ensure(count(database, "sales_orders", tenant).await? == 5, "five")?;
        ensure(active_reserved(database, tenant).await? == 5, "five units")?;
        let numbers: Vec<i64> = sqlx::query_scalar(
            "SELECT number FROM sales_orders WHERE tenant_id = $1 ORDER BY number",
        )
        .bind(tenant)
        .fetch_all(database)
        .await?;
        ensure(numbers == [1, 2, 3, 4, 5], "no gaps")
    })
    .await;
}

#[tokio::test]
async fn cancellation_and_expiration_give_back_stock_and_coupon() {
    with_fixture(async |database, fixture| {
        let tenant = fixture.tenants[A];
        let tenant_id = TenantId(tenant);
        let now = database_now(database).await?;
        let transactions = PgOrderTransactions::new(database.clone());
        let reader = PgOrderReader::new(database.clone());
        let shirt = seed_product(database, fixture, A, "10", 1).await?;
        seed_coupon(database, tenant, fixture.owners[A], "UMAVEZ", 1).await?;
        let read = async |order: &PlaceOrder| {
            reader
                .find(tenant_id, order.order_id, &guest_access(order))
                .await?
                .ok_or_else(|| Box::<dyn Error + Send + Sync>::from("readable"))
        };

        let first = prepared_order(database, tenant, &[(shirt, 1)], Some("UMAVEZ"), now).await?;
        transactions.place(first.clone()).await?;
        ensure(
            transactions
                .cancel(tenant_id, first.order_id, now + 10)
                .await?,
            "cancelled",
        )?;
        ensure(
            !transactions
                .cancel(tenant_id, first.order_id, now + 11)
                .await?,
            "only once",
        )?;
        let cancelled = read(&first).await?;
        ensure(cancelled.status == OrderStatus::Cancelled, "status")?;
        ensure(
            cancelled.cancel_reason == Some(CancelReason::ConsumerRequested)
                && cancelled.cancelled_at.is_some(),
            "reason",
        )?;
        ensure(active_reserved(database, tenant).await? == 0, "stock back")?;
        ensure(
            active_redemptions(database, tenant).await? == 0,
            "coupon back",
        )?;

        let second = prepared_order(database, tenant, &[(shirt, 1)], Some("UMAVEZ"), now).await?;
        transactions.place(second.clone()).await?;
        let late = now + TTL;
        ensure(
            !transactions
                .cancel(tenant_id, second.order_id, late)
                .await?,
            "expired orders are not cancelled",
        )?;
        transactions
            .expire(tenant_id, second.order_id, late - 1)
            .await?;
        ensure(
            read(&second).await?.status == OrderStatus::AwaitingPayment,
            "not due yet",
        )?;
        for _ in 0..2 {
            transactions
                .expire(tenant_id, second.order_id, late)
                .await?;
        }
        let expired = read(&second).await?;
        ensure(expired.status == OrderStatus::Expired, "expired")?;
        ensure(expired.cancel_reason == Some(CancelReason::Expired), "why")?;
        ensure(active_reserved(database, tenant).await? == 0, "stock back")?;
        ensure(
            active_redemptions(database, tenant).await? == 0,
            "coupon back",
        )?;

        // Um vencido que ninguém leu é expirado pelo checkout seguinte, antes do cupom.
        let third = prepared_order(database, tenant, &[(shirt, 1)], Some("UMAVEZ"), now).await?;
        transactions.place(third.clone()).await?;
        let mut fourth =
            prepared_order(database, tenant, &[(shirt, 1)], Some("UMAVEZ"), now).await?;
        fourth.now_unix = late;
        fourth.expires_at_unix = late + TTL;
        transactions.place(fourth.clone()).await?;
        ensure(read(&third).await?.status == OrderStatus::Expired, "swept")?;
        ensure(
            active_reserved(database, tenant).await? == 1,
            "only the new",
        )?;
        ensure(
            active_redemptions(database, tenant).await? == 1,
            "only the new",
        )
    })
    .await;
}

// --- HTTP: aplicação completa (quickstart do ciclo) ---

const CONSUMER_PASSWORD: &str = "checkout-consumer-password-123";

/// Tudo o que o processo de teste registrou em log, de todas as requisições.
#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Logs {
    fn text(&self) -> String {
        self.0.lock().map_or_else(
            |_| panic!("log buffer must not be poisoned"),
            |buffer| String::from_utf8_lossy(&buffer).into_owned(),
        )
    }
}

impl io::Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("poisoned"))?
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn logs() -> &'static Logs {
    static LOGS: OnceLock<Logs> = OnceLock::new();
    LOGS.get_or_init(|| {
        let logs = Logs::default();
        let writer = logs.clone();
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .init();
        logs
    })
}

/// Credenciais de uma requisição.
#[derive(Clone, Copy, Default)]
struct Auth<'a> {
    bearer: Option<&'a str>,
    cart: Option<&'a str>,
    order: Option<&'a str>,
}

fn bearer(token: &str) -> Auth<'_> {
    Auth {
        bearer: Some(token),
        ..Auth::default()
    }
}

fn cart_auth(token: &str) -> Auth<'_> {
    Auth {
        cart: Some(token),
        ..Auth::default()
    }
}

fn order_auth(token: &str) -> Auth<'_> {
    Auth {
        order: Some(token),
        ..Auth::default()
    }
}

struct Reply {
    status: StatusCode,
    cache_control: String,
    text: String,
    body: Value,
}

struct Api {
    base: String,
    client: Client,
    database: PgPool,
    fixture: Arc<Fixture>,
    /// Donos das lojas A e B.
    admin: Vec<String>,
}

fn expect(reply: &Reply, status: StatusCode, operation: &str) -> TestResult<()> {
    ensure(
        reply.status == status,
        format!(
            "{operation}: expected {status}, got {} {}",
            reply.status, reply.text
        ),
    )
}

fn refused(reply: &Reply, status: StatusCode, code: &str, operation: &str) -> TestResult<()> {
    expect(reply, status, operation)?;
    ensure(
        reply.body["error"]["code"] == code,
        format!("{operation}: expected {code}, got {}", reply.text),
    )
}

fn text(value: &Value) -> TestResult<String> {
    Ok(value
        .as_str()
        .ok_or_else(|| format!("expected a string, got {value}"))?
        .to_owned())
}

fn brl_json(amount: &str) -> Value {
    json!({"amount": amount, "currency": "BRL"})
}

/// Capital com "Padrão" (15,00, grátis a partir de 200,00) e "Expressa" (35,00).
fn settings(fee: &str, express: bool) -> Value {
    let mut methods = vec![json!({
        "name": "Padrão",
        "fee": brl_json(fee),
        "free_shipping_min_subtotal": brl_json("200.00"),
        "transit_min_days": 2,
        "transit_max_days": 4
    })];
    if express {
        methods.push(json!({
            "name": "Expressa",
            "fee": brl_json("35.00"),
            "transit_min_days": 1,
            "transit_max_days": 1
        }));
    }
    json!({
        "preparation_days": 2,
        "regions": [{
            "name": "Capital SP",
            "postal_code_start": "01000000",
            "postal_code_end": "01999999",
            "methods": methods
        }]
    })
}

fn inline_address() -> Value {
    json!({
        "recipient_name": "Recebedora Unica",
        "postal_code": "01310-100",
        "street": "Avenida Sigilosa",
        "number": "1000",
        "complement": "ap 12",
        "district": "Bela Vista",
        "city": "São Paulo",
        "state": "SP",
        "country": "BR"
    })
}

/// Corpo de um convidado, sem alturas.
fn guest_body(quote_id: &str, items: Value) -> Value {
    json!({
        "contact": {
            "name": "Compradora Unica",
            "email": "compradora.unica@example.com",
            "phone": "+55 11 91234-5678"
        },
        "shipping_address": inline_address(),
        "shipping_quote_id": quote_id,
        "shipping_method_code": "1",
        "items": items
    })
}

fn heights(seeds: &[Seed]) -> Value {
    seeds
        .iter()
        .map(|seed| json!({"variant_id": seed.variant, "height_cm": 172}))
        .collect()
}

impl Api {
    fn public(&self, store: usize, path: &str) -> String {
        format!("/api/v1/public/stores/{}{path}", self.fixture.slug(store))
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        auth: Auth<'_>,
        key: Option<&str>,
        body: Option<Value>,
    ) -> TestResult<Reply> {
        let mut request = self.client.request(method, format!("{}{path}", self.base));
        if let Some(token) = auth.bearer {
            request = request.bearer_auth(token);
        }
        if let Some(token) = auth.cart {
            request = request.header("X-Cart-Token", token);
        }
        if let Some(token) = auth.order {
            request = request.header("X-Order-Token", token);
        }
        if let Some(key) = key {
            request = request.header("Idempotency-Key", key);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await?;
        let status = response.status();
        let cache_control = response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let text = response.text().await?;
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        Ok(Reply {
            status,
            cache_control,
            text,
            body,
        })
    }

    async fn admin(
        &self,
        store: usize,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> TestResult<Reply> {
        self.send(method, path, bearer(&self.admin[store]), None, body)
            .await
    }

    async fn shipping(&self, store: usize, body: Value) -> TestResult<()> {
        let reply = self
            .admin(
                store,
                Method::PUT,
                "/api/v1/admin/shipping/settings",
                Some(body),
            )
            .await?;
        expect(&reply, StatusCode::OK, "shipping settings")
    }

    async fn percent_coupon(&self, code: &str) -> TestResult<()> {
        let reply = self
            .admin(
                A,
                Method::POST,
                "/api/v1/admin/coupons",
                Some(json!({
                    "code": code,
                    "discount_type": "percentage",
                    "discount_value": "10",
                    "status": "active"
                })),
            )
            .await?;
        expect(&reply, StatusCode::CREATED, "coupon")
    }

    async fn seed(&self, store: usize, price: &str, stock: i64) -> TestResult<Seed> {
        seed_product(&self.database, &self.fixture, store, price, stock).await
    }

    async fn add(&self, store: usize, auth: Auth<'_>, seed: Seed, quantity: u32) -> TestResult<()> {
        let reply = self
            .send(
                Method::POST,
                &self.public(store, "/cart/items"),
                auth,
                None,
                Some(json!({
                    "product_id": seed.product,
                    "variant_id": seed.variant,
                    "quantity": quantity
                })),
            )
            .await?;
        expect(&reply, StatusCode::OK, "add item")
    }

    async fn guest_cart(&self, store: usize, items: &[(Seed, u32)]) -> TestResult<String> {
        let reply = self
            .send(
                Method::POST,
                &self.public(store, "/cart"),
                Auth::default(),
                None,
                None,
            )
            .await?;
        expect(&reply, StatusCode::CREATED, "cart")?;
        let token = text(&reply.body["cart_token"])?;
        for (seed, quantity) in items {
            self.add(store, cart_auth(&token), *seed, *quantity).await?;
        }
        Ok(token)
    }

    async fn apply_coupon(&self, auth: Auth<'_>, code: &str) -> TestResult<()> {
        let reply = self
            .send(
                Method::PUT,
                &self.public(A, "/cart/coupon"),
                auth,
                None,
                Some(json!({"code": code})),
            )
            .await?;
        expect(&reply, StatusCode::OK, "apply coupon")
    }

    async fn quote(&self, store: usize, auth: Auth<'_>) -> TestResult<String> {
        let reply = self
            .send(
                Method::POST,
                &self.public(store, "/cart/shipping-quote"),
                auth,
                None,
                Some(json!({"postal_code": "01310100"})),
            )
            .await?;
        expect(&reply, StatusCode::CREATED, "quote")?;
        text(&reply.body["quote_id"])
    }

    async fn checkout(
        &self,
        store: usize,
        auth: Auth<'_>,
        key: &str,
        body: &Value,
    ) -> TestResult<Reply> {
        let reply = self
            .send(
                Method::POST,
                &self.public(store, "/checkout"),
                auth,
                Some(key),
                Some(body.clone()),
            )
            .await?;
        ensure(
            reply.cache_control == "no-store",
            format!("checkout cache-control {:?}", reply.cache_control),
        )?;
        Ok(reply)
    }

    /// Carrinho de convidado de uma variante, cotado, e o corpo do checkout.
    async fn ready(&self, items: &[(Seed, u32)]) -> TestResult<(String, Value)> {
        let cart = self.guest_cart(A, items).await?;
        let quote = self.quote(A, cart_auth(&cart)).await?;
        let seeds: Vec<Seed> = items.iter().map(|(seed, _)| *seed).collect();
        Ok((cart, guest_body(&quote, heights(&seeds))))
    }

    async fn order(&self, store: usize, auth: Auth<'_>, id: &str) -> TestResult<Reply> {
        let path = self.public(store, &format!("/orders/{id}"));
        let reply = self.send(Method::GET, &path, auth, None, None).await?;
        ensure(reply.cache_control == "no-store", "order no-store")?;
        Ok(reply)
    }

    async fn cancel(&self, store: usize, auth: Auth<'_>, id: &str) -> TestResult<Reply> {
        let path = self.public(store, &format!("/orders/{id}/cancel"));
        let reply = self.send(Method::POST, &path, auth, None, None).await?;
        ensure(reply.cache_control == "no-store", "cancel no-store")?;
        Ok(reply)
    }

    async fn orders(&self, auth: Auth<'_>, query: &str) -> TestResult<Reply> {
        let path = self.public(A, &format!("/orders{query}"));
        self.send(Method::GET, &path, auth, None, None).await
    }

    /// Consumidor registrado; devolve sessão e e-mail.
    async fn consumer(&self, store: usize, name: &str) -> TestResult<(String, String)> {
        let email = format!(
            "{name}-{}@example.test",
            self.fixture.tenants[store].simple()
        );
        let reply = self
            .send(
                Method::POST,
                &self.public(store, "/account/register"),
                Auth::default(),
                None,
                Some(json!({"name": "Ana Conta", "email": email, "password": CONSUMER_PASSWORD})),
            )
            .await?;
        expect(&reply, StatusCode::CREATED, "register")?;
        Ok((text(&reply.body["session"]["access_token"])?, email))
    }

    async fn account_cart(&self, session: &str, items: &[(Seed, u32)]) -> TestResult<String> {
        let reply = self
            .send(
                Method::POST,
                &self.public(A, "/cart"),
                bearer(session),
                None,
                None,
            )
            .await?;
        ensure(reply.status.is_success(), reply.text.clone())?;
        for (seed, quantity) in items {
            self.add(A, bearer(session), *seed, *quantity).await?;
        }
        self.quote(A, bearer(session)).await
    }

    async fn saved_address(&self, store: usize, session: &str) -> TestResult<String> {
        let mut body = inline_address();
        let fields = body.as_object_mut().ok_or("address object")?;
        fields.remove("country");
        fields.insert("label".to_owned(), json!("Casa"));
        let reply = self
            .send(
                Method::POST,
                &self.public(store, "/account/addresses"),
                bearer(session),
                None,
                Some(body),
            )
            .await?;
        expect(&reply, StatusCode::CREATED, "address")?;
        text(&reply.body["id"])
    }

    async fn cart_status(&self, cart: &str) -> TestResult<StatusCode> {
        Ok(self
            .send(
                Method::GET,
                &self.public(A, "/cart"),
                cart_auth(cart),
                None,
                None,
            )
            .await?
            .status)
    }

    /// Pedidos, unidades reservadas e usos de cupom ativos na loja A.
    async fn effects(&self) -> TestResult<(i64, i64, i64)> {
        let tenant = self.fixture.tenants[A];
        Ok((
            count(&self.database, "sales_orders", tenant).await?,
            active_reserved(&self.database, tenant).await?,
            active_redemptions(&self.database, tenant).await?,
        ))
    }
}

/// Sobe a aplicação com as lojas A e B abertas, com entrega configurada, e a terceira fechada.
async fn with_api<F>(flow: F)
where
    F: AsyncFnOnce(&Api) -> TestResult<()>,
{
    logs();
    with_fixture(async |database, fixture| {
        let mut config = AppConfig::from_env()?;
        // Todas as requisições saem de 127.0.0.1; o limite por IP é coberto em rate_limit_api.
        config.auth_rate_limit_per_minute = 100_000;
        config.store_read_rate_limit_per_minute = 100_000;
        config.store_write_rate_limit_per_minute = 100_000;
        let app = build_app(config).await?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
        });
        let mut api = Api {
            base,
            client: Client::new(),
            database: database.clone(),
            fixture: fixture.clone(),
            admin: Vec::new(),
        };
        let result = async {
            for (store, is_open) in [(A, true), (B, true), (CLOSED, false)] {
                let login = api
                    .send(
                        Method::POST,
                        "/api/v1/auth/login",
                        Auth::default(),
                        None,
                        Some(json!({
                            "email": api.fixture.owner_email(store),
                            "password": OWNER_PASSWORD
                        })),
                    )
                    .await?;
                expect(&login, StatusCode::OK, "admin login")?;
                let token = text(&login.body["access_token"])?;
                let selected = api
                    .send(
                        Method::PUT,
                        "/api/v1/identity/tenant",
                        bearer(&token),
                        None,
                        Some(json!({"tenant_id": api.fixture.tenants[store]})),
                    )
                    .await?;
                expect(&selected, StatusCode::OK, "select tenant")?;
                api.admin.push(token);
                let storefront = api
                    .admin(
                        store,
                        Method::PUT,
                        "/api/v1/admin/storefront/settings",
                        Some(json!({"is_open": is_open, "timezone": "America/Sao_Paulo"})),
                    )
                    .await?;
                expect(&storefront, StatusCode::OK, "storefront settings")?;
            }
            for store in [A, B] {
                api.shipping(store, settings("15.00", true)).await?;
            }
            flow(&api).await
        }
        .await;
        server.abort();
        let _ = server.await;
        result
    })
    .await;
}

// --- Ciclo 8: o consumidor vê a operação da loja (ADR-035) ---

#[tokio::test]
async fn the_consumer_sees_confirmation_shipment_and_a_neutral_store_cancellation() {
    with_api(async |api| {
        let shirt = api.seed(A, "50.00", 10).await?;
        let (cart, body) = api.ready(&[(shirt, 1)]).await?;
        let guest = api.checkout(A, cart_auth(&cart), "g", &body).await?;
        expect(&guest, StatusCode::CREATED, "guest checkout")?;
        let guest_token = text(&guest.body["order_access_token"])?;
        let guest_id = text(&guest.body["order"]["id"])?;

        let (session, _) = api.consumer(A, "envio").await?;
        let quote = api.account_cart(&session, &[(shirt, 1)]).await?;
        let address = api.saved_address(A, &session).await?;
        let account = api
            .checkout(
                A,
                bearer(&session),
                "a",
                &json!({
                    "shipping_address_id": address,
                    "shipping_quote_id": quote,
                    "shipping_method_code": "1",
                    "items": heights(&[shirt])
                }),
            )
            .await?;
        expect(&account, StatusCode::CREATED, "account checkout")?;
        let account_id = text(&account.body["order"]["id"])?;

        let admin_path = |id: &str, suffix: &str| format!("/api/v1/admin/orders/{id}{suffix}");
        for id in [&guest_id, &account_id] {
            let reply = api
                .admin(A, Method::POST, &admin_path(id, "/confirm"), None)
                .await?;
            expect(&reply, StatusCode::OK, "confirm")?;
        }
        for (auth, id) in [
            (order_auth(&guest_token), &guest_id),
            (bearer(&session), &account_id),
        ] {
            let order = api.order(A, auth, id).await?;
            ensure(
                order.body["status"] == "confirmed"
                    && order.body["payment_status"] == "pending"
                    && order.body["expires_at"].is_null()
                    && order.body["shipment"].is_null(),
                order.text.clone(),
            )?;
            refused(
                &api.cancel(A, auth, id).await?,
                StatusCode::CONFLICT,
                "order_not_cancellable",
                "consumer cancel of a confirmed order",
            )?;
        }

        for id in [&guest_id, &account_id] {
            let shipped = api
                .send(
                    Method::POST,
                    &admin_path(id, "/shipment"),
                    bearer(&api.admin[A]),
                    Some("expedicao"),
                    Some(json!({"carrier": "Correios", "tracking_code": "AA1"})),
                )
                .await?;
            // A mesma chave para outro pedido é outra requisição.
            if id == &guest_id {
                expect(&shipped, StatusCode::CREATED, "ship")?;
            } else {
                refused(
                    &shipped,
                    StatusCode::CONFLICT,
                    "idempotency_key_conflict",
                    "key reused for another order",
                )?;
            }
        }
        let shipped = api
            .send(
                Method::POST,
                &admin_path(&account_id, "/shipment"),
                bearer(&api.admin[A]),
                Some("expedicao-2"),
                Some(json!({"carrier": "Correios", "tracking_code": "AA2"})),
            )
            .await?;
        expect(&shipped, StatusCode::CREATED, "ship account order")?;

        for (auth, id, code) in [
            (order_auth(&guest_token), &guest_id, "AA1"),
            (bearer(&session), &account_id, "AA2"),
        ] {
            let order = api.order(A, auth, id).await?;
            let shipment = &order.body["shipment"];
            let expected = json!({
                "status": "shipped",
                "carrier": "Correios",
                "tracking_code": code,
                "shipped_at": shipment["shipped_at"],
                "events": [{
                    "kind": "shipped",
                    "occurred_at": shipment["events"][0]["occurred_at"],
                    "description": null
                }]
            });
            // Sem autor, chave, posição ou identificadores internos.
            ensure(*shipment == expected, order.text.clone())?;
        }

        // Cancelamento pela loja: o motivo interno e a observação não saem.
        let (cart, body) = api.ready(&[(shirt, 1)]).await?;
        let dropped = api.checkout(A, cart_auth(&cart), "d", &body).await?;
        expect(&dropped, StatusCode::CREATED, "checkout")?;
        let token = text(&dropped.body["order_access_token"])?;
        let id = text(&dropped.body["order"]["id"])?;
        let cancelled = api
            .admin(
                A,
                Method::POST,
                &admin_path(&id, "/cancel"),
                Some(json!({"reason": "suspected_fraud", "note": "observacao-interna"})),
            )
            .await?;
        expect(&cancelled, StatusCode::OK, "store cancel")?;
        let seen = api.order(A, order_auth(&token), &id).await?;
        ensure(
            seen.body["status"] == "cancelled" && seen.body["cancel_reason"] == "store_cancelled",
            seen.text.clone(),
        )?;
        ensure(
            !seen.text.contains("observacao-interna") && !seen.text.contains("suspected_fraud"),
            seen.text.clone(),
        )
    })
    .await;
}

// --- US1: convidado ---

#[tokio::test]
async fn a_guest_checks_out_and_the_order_keeps_what_was_bought() {
    with_api(async |api| {
        api.percent_coupon("DEZ").await?;
        let shirt = api.seed(A, "50.00", 10).await?;
        let hat = api.seed(A, "30.00", 10).await?;
        sqlx::query("UPDATE catalog_products SET requires_height = FALSE WHERE id = $1")
            .bind(hat.product)
            .execute(&api.database)
            .await?;
        let cart = api.guest_cart(A, &[(shirt, 2), (hat, 1)]).await?;
        api.apply_coupon(cart_auth(&cart), "DEZ").await?;
        let quote = api.quote(A, cart_auth(&cart)).await?;
        let mut body = guest_body(&quote, heights(&[shirt]));
        // Campos de preço enviados pelo cliente são ignorados.
        body["total"] = json!("0.01");
        body["shipping_fee"] = json!("0");
        body["discount"] = json!("999");
        body["expected_total"] = json!("132.00");
        let key = Uuid::new_v4().to_string();
        let reply = api.checkout(A, cart_auth(&cart), &key, &body).await?;
        expect(&reply, StatusCode::CREATED, "checkout")?;
        let token = text(&reply.body["order_access_token"])?;
        ensure(
            token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "256-bit token",
        )?;
        let order = reply.body["order"].clone();
        let id = text(&order["id"])?;
        let item = |seed: Seed, fields: Value| {
            let mut item = json!({
                "product_id": seed.product,
                "variant_id": seed.variant,
                "product_name": "Camiseta",
                "variant_name": "P",
                "sku": format!("SKU-{}", seed.variant.simple()),
                "options": [{"name": "Tamanho", "value": "P"}]
            });
            if let (Some(item), Value::Object(fields)) = (item.as_object_mut(), fields) {
                item.extend(fields);
            }
            item
        };
        let expected = json!({
            "id": id,
            "number": 1,
            "status": "awaiting_payment",
            "payment_status": "pending",
            "created_at": order["created_at"],
            "expires_at": order["expires_at"],
            "cancelled_at": null,
            "cancel_reason": null,
            "currency": "BRL",
            "items": [
                item(shirt, json!({
                    "quantity": 2, "unit_price": "50.00", "line_subtotal": "100.00",
                    "discount": "10.00", "line_total": "90.00",
                    "requires_height": true, "height_cm": 172
                })),
                item(hat, json!({
                    "quantity": 1, "unit_price": "30.00", "line_subtotal": "30.00",
                    "discount": "3.00", "line_total": "27.00",
                    "requires_height": false, "height_cm": null
                }))
            ],
            "subtotal": "130.00",
            "discount": "13.00",
            "shipping_fee": "15.00",
            "total": "132.00",
            "coupon": {"code": "DEZ", "discount_type": "percentage", "discount_value": "10"},
            "shipping": {
                "method_name": "Padrão",
                "fee": "15.00",
                "earliest_date": order["shipping"]["earliest_date"],
                "latest_date": order["shipping"]["latest_date"],
                "estimate_only": true
            },
            "contact": {
                "name": "Compradora Unica",
                "email": "compradora.unica@example.com",
                "phone": "+55 11 91234-5678"
            },
            "shipping_address": {
                "recipient_name": "Recebedora Unica",
                "postal_code": "01310100",
                "street": "Avenida Sigilosa",
                "number": "1000",
                "complement": "ap 12",
                "district": "Bela Vista",
                "city": "São Paulo",
                "state": "SP",
                "country": "BR"
            },
            // Ciclo 8 (ADR-035): a expedição aparece no detalhe; nula antes dela.
            "shipment": null
        });
        ensure(order == expected, format!("unexpected order: {order}"))?;
        let lifetime: i64 = sqlx::query_scalar(
            "SELECT extract(epoch FROM $1::timestamptz - $2::timestamptz)::bigint",
        )
        .bind(text(&order["expires_at"])?)
        .bind(text(&order["created_at"])?)
        .fetch_one(&api.database)
        .await?;
        ensure(lifetime == TTL, format!("lifetime {lifetime}"))?;
        ensure(api.effects().await? == (1, 3, 1), "order, stock and coupon")?;
        ensure(
            api.cart_status(&cart).await? == StatusCode::NOT_FOUND,
            "the cart was consumed",
        )?;
        let customers: i64 =
            sqlx::query_scalar("SELECT count(*) FROM customers WHERE tenant_id = $1")
                .bind(api.fixture.tenants[A])
                .fetch_one(&api.database)
                .await?;
        ensure(customers == 0, "a guest creates no customer")?;

        // Mudanças posteriores não reescrevem o pedido.
        sqlx::query("UPDATE catalog_products SET name = 'Outra', price = 99 WHERE id = $1")
            .bind(shirt.product)
            .execute(&api.database)
            .await?;
        sqlx::query("DELETE FROM catalog_variant_options WHERE variant_id = $1")
            .bind(shirt.variant)
            .execute(&api.database)
            .await?;
        api.shipping(A, settings("99.00", false)).await?;
        let read = api.order(A, order_auth(&token), &id).await?;
        expect(&read, StatusCode::OK, "read")?;
        ensure(read.body == order, format!("changed: {}", read.text))?;

        for field in [
            "tenant_id",
            "customer",
            "account",
            "hash",
            "idempotency",
            &key,
            "cost",
            "margin",
            "stock",
            "photo",
            &api.fixture.tenants[A].to_string(),
        ] {
            ensure(
                !reply.text.contains(field) && !read.text.contains(field),
                format!("the order exposed {field}"),
            )?;
        }
        let logged = logs().text();
        let placed = format!("order_id={id}");
        ensure(
            logged.lines().any(|line| {
                line.contains("order placed")
                    && line.contains(&placed)
                    && line.contains("postal_code_prefix")
                    && line.contains("01310")
            }),
            "the placed order is logged with the postal code prefix",
        )?;
        for secret in [
            cart.as_str(),
            token.as_str(),
            "compradora.unica@example.com",
            "91234-5678",
            "Compradora Unica",
            "Recebedora Unica",
            "Avenida Sigilosa",
            "01310100",
        ] {
            ensure(!logged.contains(secret), format!("logged {secret}"))?;
        }
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn invalid_checkouts_leave_no_trace() {
    with_api(async |api| {
        let shirt = api.seed(A, "50.00", 10).await?;
        let (cart, body) = api.ready(&[(shirt, 1)]).await?;
        let attempt = async |body: &Value| {
            api.checkout(A, cart_auth(&cart), &Uuid::new_v4().to_string(), body)
                .await
        };
        let changed = |pointer: &str, value: Value| {
            let mut body = body.clone();
            if let Some(found) = body.pointer_mut(pointer) {
                *found = value;
            }
            body
        };
        let item = |height: Value| json!({"variant_id": shirt.variant, "height_cm": height});
        let mut invalid = vec![
            changed("/items", json!([])),
            changed("/items", json!([item(json!(49))])),
            changed("/items", json!([item(json!(251))])),
            changed("/items", json!([item(json!("172"))])),
            changed("/items", json!([item(json!(170)), item(json!(170))])),
            changed(
                "/items",
                json!([item(json!(170)), {"variant_id": Uuid::new_v4(), "height_cm": 170}]),
            ),
            changed("/contact/name", json!("  ")),
            changed("/contact/email", json!("sem-arroba")),
            changed("/shipping_address/postal_code", json!("0131010")),
            changed("/shipping_address/state", json!("XX")),
            changed("/shipping_address/country", json!("AR")),
            changed("/shipping_address/street", json!("")),
            changed("/shipping_address", Value::Null),
            changed("/shipping_quote_id", json!("nope")),
        ];
        let mut saved = body.clone();
        saved["shipping_address"] = Value::Null;
        saved["shipping_address_id"] = json!(Uuid::new_v4());
        invalid.push(saved);
        let mut amount = body.clone();
        amount["expected_total"] = json!("abc");
        invalid.push(amount);
        for body in invalid {
            let reply = attempt(&body).await?;
            refused(
                &reply,
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_error",
                &body.to_string(),
            )?;
        }
        for key in ["", "a b", &"k".repeat(129)] {
            let reply = api.checkout(A, cart_auth(&cart), key, &body).await?;
            refused(
                &reply,
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_error",
                "key",
            )?;
        }
        let reply = api
            .send(
                Method::POST,
                &api.public(A, "/checkout"),
                cart_auth(&cart),
                None,
                Some(body.clone()),
            )
            .await?;
        refused(
            &reply,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            "no key",
        )?;

        let reply = attempt(&changed("/shipping_quote_id", json!(Uuid::new_v4()))).await?;
        refused(&reply, StatusCode::NOT_FOUND, "not_found", "unknown quote")?;
        let (other_cart, other_body) = api.ready(&[(shirt, 1)]).await?;
        let foreign = changed(
            "/shipping_quote_id",
            other_body["shipping_quote_id"].clone(),
        );
        let reply = attempt(&foreign).await?;
        refused(&reply, StatusCode::NOT_FOUND, "not_found", "foreign quote")?;
        let reply = attempt(&changed("/shipping_method_code", json!("9"))).await?;
        refused(
            &reply,
            StatusCode::UNPROCESSABLE_ENTITY,
            "shipping_method_unavailable",
            "unknown method",
        )?;
        let reply = attempt(&changed("/shipping_address/postal_code", json!("20000000"))).await?;
        refused(
            &reply,
            StatusCode::UNPROCESSABLE_ENTITY,
            "shipping_not_available",
            "outside the area",
        )?;
        let mut expected = body.clone();
        expected["expected_total"] = json!("1.00");
        let reply = attempt(&expected).await?;
        refused(
            &reply,
            StatusCode::CONFLICT,
            "checkout_total_changed",
            "total",
        )?;
        let mut large = body.clone();
        large["padding"] = json!("x".repeat(17 * 1024));
        let reply = attempt(&large).await?;
        refused(
            &reply,
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "large",
        )?;
        let reply = api.checkout(CLOSED, cart_auth(&cart), "k", &body).await?;
        refused(&reply, StatusCode::NOT_FOUND, "not_found", "closed store")?;
        let reply = api.checkout(B, cart_auth(&cart), "k", &body).await?;
        refused(&reply, StatusCode::NOT_FOUND, "not_found", "another store")?;

        api.shipping(A, settings("18.00", true)).await?;
        let reply = attempt(&body).await?;
        refused(
            &reply,
            StatusCode::CONFLICT,
            "shipping_quote_changed",
            "fee changed",
        )?;
        api.shipping(A, settings("15.00", false)).await?;
        let reply = attempt(&changed("/shipping_method_code", json!("2"))).await?;
        refused(
            &reply,
            StatusCode::UNPROCESSABLE_ENTITY,
            "shipping_method_unavailable",
            "removed method",
        )?;
        ensure(api.effects().await? == (0, 0, 0), "nothing was written")?;
        let logged = logs().text();
        ensure(
            logged
                .lines()
                .any(|line| line.contains("checkout refused") && line.contains("QuoteChanged")),
            "the refusal reason is logged",
        )?;
        ensure(
            api.cart_status(&cart).await? == StatusCode::OK
                && api.cart_status(&other_cart).await? == StatusCode::OK,
            "carts are intact",
        )?;

        // Cotação vencida sem mudança de tarifa ou prazo segue.
        sqlx::query(
            "UPDATE shipping_quotes SET issued_at = issued_at - interval '1 hour', \
             expires_at = expires_at - interval '1 hour' WHERE tenant_id = $1",
        )
        .bind(api.fixture.tenants[A])
        .execute(&api.database)
        .await?;
        let reply = attempt(&body).await?;
        expect(&reply, StatusCode::CREATED, "expired quote")
    })
    .await;
}

#[tokio::test]
async fn a_cart_that_cannot_be_ordered_is_refused() {
    with_api(async |api| {
        let shirt = api.seed(A, "50.00", 2).await?;
        let (cart, body) = api.ready(&[(shirt, 2)]).await?;
        set_stock(&api.database, api.fixture.tenants[A], shirt.variant, 1).await?;
        let reply = api.checkout(A, cart_auth(&cart), "a", &body).await?;
        refused(
            &reply,
            StatusCode::UNPROCESSABLE_ENTITY,
            "cart_not_ready",
            "unavailable line",
        )?;
        let empty = api.guest_cart(A, &[]).await?;
        let reply = api.checkout(A, cart_auth(&empty), "b", &body).await?;
        refused(
            &reply,
            StatusCode::UNPROCESSABLE_ENTITY,
            "cart_not_ready",
            "empty",
        )?;

        set_stock(&api.database, api.fixture.tenants[A], shirt.variant, 10).await?;
        seed_coupon(
            &api.database,
            api.fixture.tenants[A],
            api.fixture.owners[A],
            "UMAVEZ",
            1,
        )
        .await?;
        api.apply_coupon(cart_auth(&cart), "UMAVEZ").await?;
        let quote = api.quote(A, cart_auth(&cart)).await?;
        let body = guest_body(&quote, heights(&[shirt]));
        let (first, mut first_body) = api.ready(&[(shirt, 1)]).await?;
        api.apply_coupon(cart_auth(&first), "UMAVEZ").await?;
        first_body["shipping_quote_id"] = json!(api.quote(A, cart_auth(&first)).await?);
        let reply = api.checkout(A, cart_auth(&first), "c", &first_body).await?;
        expect(&reply, StatusCode::CREATED, "uses the coupon")?;
        let before = api.effects().await?;
        let reply = api.checkout(A, cart_auth(&cart), "d", &body).await?;
        refused(
            &reply,
            StatusCode::UNPROCESSABLE_ENTITY,
            "coupon_not_applicable",
            "exhausted",
        )?;
        ensure(api.effects().await? == before, "nothing more")
    })
    .await;
}

#[tokio::test]
async fn free_shipping_and_numbers_follow_each_store() {
    with_api(async |api| {
        let dear = api.seed(A, "200.00", 10).await?;
        let other = api.seed(B, "10.00", 10).await?;
        for (number, key) in [(1, "a"), (2, "b")] {
            let (cart, body) = api.ready(&[(dear, 1)]).await?;
            let reply = api.checkout(A, cart_auth(&cart), key, &body).await?;
            expect(&reply, StatusCode::CREATED, "order")?;
            let order = &reply.body["order"];
            ensure(
                order["number"] == number
                    && order["shipping_fee"] == "0.00"
                    && order["total"] == "200.00",
                format!("unexpected order: {order}"),
            )?;
        }
        let cart = api.guest_cart(B, &[(other, 1)]).await?;
        let quote = api.quote(B, cart_auth(&cart)).await?;
        // A mesma chave em outra loja é outra compra.
        let body = guest_body(&quote, heights(&[other]));
        let reply = api.checkout(B, cart_auth(&cart), "a", &body).await?;
        expect(&reply, StatusCode::CREATED, "order in B")?;
        ensure(reply.body["order"]["number"] == 1, "numbered per store")
    })
    .await;
}

// --- US2: consumidor autenticado ---

#[tokio::test]
async fn a_consumer_checks_out_with_saved_data() {
    with_api(async |api| {
        let shirt = api.seed(A, "50.00", 10).await?;
        let (session, email) = api.consumer(A, "ana").await?;
        let address = api.saved_address(A, &session).await?;
        let (other_session, _) = api.consumer(A, "bia").await?;
        let other_address = api.saved_address(A, &other_session).await?;
        let (foreign_session, _) = api.consumer(B, "cai").await?;
        let quote = api.account_cart(&session, &[(shirt, 1)]).await?;
        let body = json!({
            "shipping_address_id": address,
            "shipping_quote_id": quote,
            "shipping_method_code": "1",
            "items": heights(&[shirt])
        });
        for foreign in [other_address, Uuid::new_v4().to_string()] {
            let mut body = body.clone();
            body["shipping_address_id"] = json!(foreign);
            let reply = api.checkout(A, bearer(&session), "x", &body).await?;
            refused(
                &reply,
                StatusCode::NOT_FOUND,
                "not_found",
                "foreign address",
            )?;
        }
        let guest_cart = api.guest_cart(A, &[(shirt, 1)]).await?;
        for token in ["invalid", &foreign_session] {
            let auth = Auth {
                bearer: Some(token),
                cart: Some(&guest_cart),
                order: None,
            };
            let reply = api.checkout(A, auth, "x", &body).await?;
            refused(
                &reply,
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
                "never falls back to the guest cart",
            )?;
        }
        let reply = api.checkout(A, bearer(&session), "ana-1", &body).await?;
        expect(&reply, StatusCode::CREATED, "consumer checkout")?;
        ensure(
            reply.body.get("order_access_token").is_none(),
            "no token for an account",
        )?;
        let order = reply.body["order"].clone();
        let id = text(&order["id"])?;
        ensure(
            order["contact"] == json!({"name": "Ana Conta", "email": email, "phone": null})
                && order["shipping_address"]["street"] == "Avenida Sigilosa",
            format!("profile defaults: {order}"),
        )?;
        let account = api
            .send(
                Method::GET,
                &api.public(A, "/account"),
                bearer(&session),
                None,
                None,
            )
            .await?;
        ensure(account.body["height_cm"] == 172, account.text.clone())?;

        let update = api
            .send(
                Method::PUT,
                &api.public(A, "/account/profile"),
                bearer(&session),
                None,
                Some(json!({"name": "Outro Nome", "phone": "1199", "height_cm": 190})),
            )
            .await?;
        expect(&update, StatusCode::OK, "profile")?;
        let removed = api
            .send(
                Method::DELETE,
                &api.public(A, &format!("/account/addresses/{address}")),
                bearer(&session),
                None,
                None,
            )
            .await?;
        ensure(removed.status.is_success(), removed.text.clone())?;
        let read = api.order(A, bearer(&session), &id).await?;
        ensure(read.body == order, format!("profile edits: {}", read.text))?;
        let customer: Uuid =
            sqlx::query_scalar("SELECT customer_id FROM sales_orders WHERE id = $1::uuid")
                .bind(&id)
                .fetch_one(&api.database)
                .await?;
        let anonymized = api
            .admin(
                A,
                Method::POST,
                &format!("/api/v1/admin/customers/{customer}/anonymize"),
                None,
            )
            .await?;
        expect(&anonymized, StatusCode::OK, "anonymize")?;
        let kept: String =
            sqlx::query_scalar("SELECT contact_name FROM sales_orders WHERE id = $1::uuid")
                .bind(&id)
                .fetch_one(&api.database)
                .await?;
        ensure(kept == "Ana Conta", "the order outlives the anonymization")?;

        // Contato informado prevalece; o limite por consumidor vale.
        seed_coupon(
            &api.database,
            api.fixture.tenants[A],
            api.fixture.owners[A],
            "PORPESSOA",
            10,
        )
        .await?;
        sqlx::query("UPDATE promotions_coupons SET per_customer_limit = 1 WHERE tenant_id = $1")
            .bind(api.fixture.tenants[A])
            .execute(&api.database)
            .await?;
        for (key, expected) in [
            ("bia-1", StatusCode::CREATED),
            ("bia-2", StatusCode::UNPROCESSABLE_ENTITY),
        ] {
            api.account_cart(&other_session, &[(shirt, 1)]).await?;
            if expected == StatusCode::CREATED {
                api.apply_coupon(bearer(&other_session), "PORPESSOA")
                    .await?;
            } else {
                sqlx::query(
                    "UPDATE sales_carts SET coupon_code = 'PORPESSOA' \
                     WHERE tenant_id = $1 AND checked_out_at IS NULL \
                     AND consumer_account_id IS NOT NULL",
                )
                .bind(api.fixture.tenants[A])
                .execute(&api.database)
                .await?;
            }
            let quote = api.quote(A, bearer(&other_session)).await?;
            let mut body = guest_body(&quote, heights(&[shirt]));
            body["contact"] = json!({"name": "Presente"});
            let reply = api.checkout(A, bearer(&other_session), key, &body).await?;
            expect(&reply, expected, key)?;
            if expected == StatusCode::CREATED {
                ensure(reply.body["order"]["contact"]["name"] == "Presente", "sent")?;
            }
        }
        Ok(())
    })
    .await;
}

// --- US3: concorrência e idempotência ---

#[tokio::test]
async fn the_last_units_are_sold_once() {
    with_api(async |api| {
        let last = api.seed(A, "10.00", 1).await?;
        let (first, first_body) = api.ready(&[(last, 1)]).await?;
        let (second, second_body) = api.ready(&[(last, 1)]).await?;
        let (left, right) = tokio::join!(
            api.checkout(A, cart_auth(&first), "a", &first_body),
            api.checkout(A, cart_auth(&second), "b", &second_body)
        );
        let replies = [left?, right?];
        let created = replies
            .iter()
            .filter(|reply| reply.status == StatusCode::CREATED)
            .count();
        ensure(created == 1, "one winner")?;
        for reply in replies.iter().filter(|r| r.status != StatusCode::CREATED) {
            // O perdedor vê o estoque já reservado na releitura ou na reserva.
            ensure(
                reply.body["error"]["code"] == "items_unavailable"
                    || reply.body["error"]["code"] == "cart_not_ready",
                reply.text.clone(),
            )?;
        }
        ensure(api.effects().await? == (1, 1, 0), "one unit reserved")?;

        let pool = api.seed(A, "10.00", 4).await?;
        let mut carts = Vec::new();
        for _ in 0..20 {
            carts.push(api.ready(&[(pool, 1)]).await?);
        }
        let mut attempts = tokio::task::JoinSet::new();
        for (cart, body) in carts {
            let request = api
                .client
                .post(format!("{}{}", api.base, api.public(A, "/checkout")))
                .header("X-Cart-Token", cart)
                .header("Idempotency-Key", Uuid::new_v4().to_string())
                .json(&body);
            attempts.spawn(request.send());
        }
        let mut created = 0;
        while let Some(response) = attempts.join_next().await {
            if response??.status() == StatusCode::CREATED {
                created += 1;
            }
        }
        ensure(created == 4, format!("{created} orders for 4 units"))?;
        ensure(api.effects().await? == (5, 5, 0), "nothing oversold")
    })
    .await;
}

#[tokio::test]
async fn a_refused_order_leaves_nothing_and_can_be_retried() {
    with_api(async |api| {
        let tenant = api.fixture.tenants[A];
        let available = api.seed(A, "10.00", 5).await?;
        let scarce = api.seed(A, "10.00", 1).await?;
        seed_coupon(&api.database, tenant, api.fixture.owners[A], "UMAVEZ", 1).await?;
        let (cart, mut body) = api.ready(&[(available, 2), (scarce, 1)]).await?;
        api.apply_coupon(cart_auth(&cart), "UMAVEZ").await?;
        body["shipping_quote_id"] = json!(api.quote(A, cart_auth(&cart)).await?);
        // Outra compra leva a última unidade.
        let (other, other_body) = api.ready(&[(scarce, 1)]).await?;
        let reply = api.checkout(A, cart_auth(&other), "o", &other_body).await?;
        expect(&reply, StatusCode::CREATED, "takes the last one")?;
        let before = api.effects().await?;
        let reply = api.checkout(A, cart_auth(&cart), "k", &body).await?;
        ensure(
            reply.status == StatusCode::UNPROCESSABLE_ENTITY
                && reply.body["error"]["code"] == "cart_not_ready",
            reply.text.clone(),
        )?;
        ensure(api.effects().await? == before, "nothing partial")?;
        set_stock(&api.database, tenant, scarce.variant, 2).await?;
        let reply = api.checkout(A, cart_auth(&cart), "k", &body).await?;
        expect(&reply, StatusCode::CREATED, "same key after restock")?;

        // Ajuste abaixo do reservado é aceito e o carrinho mostra indisponível.
        set_stock(&api.database, tenant, available.variant, 3).await?;
        let waiting = api.guest_cart(A, &[(available, 1)]).await?;
        let path = format!(
            "/api/v1/admin/inventory/variants/{}/stock",
            available.variant
        );
        let adjusted = api
            .send(
                Method::PUT,
                &path,
                bearer(&api.admin[A]),
                Some(&Uuid::new_v4().to_string()),
                Some(json!({"quantity": 0})),
            )
            .await?;
        expect(
            &adjusted,
            StatusCode::OK,
            "adjust below the reserved amount",
        )?;
        let reply = api
            .send(
                Method::GET,
                &api.public(A, "/cart"),
                cart_auth(&waiting),
                None,
                None,
            )
            .await?;
        ensure(
            reply.body["items"][0]["purchase_state"] == "unavailable",
            reply.text.clone(),
        )
    })
    .await;
}

#[tokio::test]
async fn repeating_a_checkout_never_duplicates_it() {
    with_api(async |api| {
        let shirt = api.seed(A, "10.00", 10).await?;
        let (cart, body) = api.ready(&[(shirt, 1)]).await?;
        let first = api.checkout(A, cart_auth(&cart), "key", &body).await?;
        expect(&first, StatusCode::CREATED, "first")?;
        let id = text(&first.body["order"]["id"])?;
        let old = text(&first.body["order_access_token"])?;
        let again = api.checkout(A, cart_auth(&cart), "key", &body).await?;
        expect(&again, StatusCode::OK, "replay")?;
        ensure(again.body["order"] == first.body["order"], "same order")?;
        let new = text(&again.body["order_access_token"])?;
        ensure(new != old, "a new token")?;
        expect(
            &api.order(A, order_auth(&old), &id).await?,
            StatusCode::NOT_FOUND,
            "old token",
        )?;
        expect(
            &api.order(A, order_auth(&new), &id).await?,
            StatusCode::OK,
            "new token",
        )?;
        ensure(api.effects().await? == (1, 1, 0), "no extra effects")?;

        let mut other = body.clone();
        other["shipping_method_code"] = json!("2");
        let (other_cart, other_body) = api.ready(&[(shirt, 1)]).await?;
        let (session, _) = api.consumer(A, "ana").await?;
        for (auth, body) in [
            (cart_auth(&cart), &other),
            (cart_auth(&other_cart), &body),
            (cart_auth(&other_cart), &other_body),
            (bearer(&session), &body),
        ] {
            let reply = api.checkout(A, auth, "key", body).await?;
            refused(
                &reply,
                StatusCode::CONFLICT,
                "idempotency_key_conflict",
                "reused key",
            )?;
        }

        // Mesma chave em paralelo: um pedido.
        let (left, right) = tokio::join!(
            api.checkout(A, cart_auth(&other_cart), "parallel", &other_body),
            api.checkout(A, cart_auth(&other_cart), "parallel", &other_body)
        );
        let (left, right) = (left?, right?);
        let mut statuses = [left.status, right.status];
        statuses.sort_unstable();
        ensure(
            statuses == [StatusCode::OK, StatusCode::CREATED]
                && left.body["order"]["id"] == right.body["order"]["id"],
            format!("{} / {}", left.text, right.text),
        )?;
        ensure(api.effects().await? == (2, 2, 0), "two orders in total")?;

        // Mesmo carrinho, chaves diferentes: um pedido e um 404.
        let (cart, body) = api.ready(&[(shirt, 1)]).await?;
        let (left, right) = tokio::join!(
            api.checkout(A, cart_auth(&cart), "k1", &body),
            api.checkout(A, cart_auth(&cart), "k2", &body)
        );
        let mut statuses = [left?.status, right?.status];
        statuses.sort_unstable();
        ensure(
            statuses == [StatusCode::CREATED, StatusCode::NOT_FOUND],
            format!("{statuses:?}"),
        )?;

        // A reserva ativa reduz o disponível para os demais.
        let few = api.seed(A, "10.00", 2).await?;
        let (mine, mine_body) = api.ready(&[(few, 2)]).await?;
        let late = api.guest_cart(A, &[(few, 1)]).await?;
        let reply = api.checkout(A, cart_auth(&mine), "few", &mine_body).await?;
        expect(&reply, StatusCode::CREATED, "takes both")?;
        let quote = api
            .send(
                Method::POST,
                &api.public(A, "/cart/shipping-quote"),
                cart_auth(&late),
                None,
                Some(json!({"postal_code": "01310100"})),
            )
            .await?;
        ensure(!quote.status.is_success(), quote.text.clone())
    })
    .await;
}

// --- US4: consulta, cancelamento e expiração ---

#[tokio::test]
async fn orders_are_read_and_cancelled_only_by_their_owner() {
    with_api(async |api| {
        let tenant = api.fixture.tenants[A];
        let shirt = api.seed(A, "10.00", 10).await?;
        let (session, _) = api.consumer(A, "ana").await?;
        let (other_session, _) = api.consumer(A, "bia").await?;
        seed_coupon(&api.database, tenant, api.fixture.owners[A], "UMAVEZ", 1).await?;
        let mut ids = Vec::new();
        for key in ["a", "b", "c"] {
            let quote = api.account_cart(&session, &[(shirt, 1)]).await?;
            let body = guest_body(&quote, heights(&[shirt]));
            let reply = api.checkout(A, bearer(&session), key, &body).await?;
            expect(&reply, StatusCode::CREATED, key)?;
            ids.push(text(&reply.body["order"]["id"])?);
        }
        let (cart, mut body) = api.ready(&[(shirt, 1)]).await?;
        api.apply_coupon(cart_auth(&cart), "UMAVEZ").await?;
        body["shipping_quote_id"] = json!(api.quote(A, cart_auth(&cart)).await?);
        let guest = api.checkout(A, cart_auth(&cart), "g", &body).await?;
        expect(&guest, StatusCode::CREATED, "guest")?;
        let guest_id = text(&guest.body["order"]["id"])?;
        let guest_token = text(&guest.body["order_access_token"])?;

        let list = api.orders(bearer(&session), "").await?;
        expect(&list, StatusCode::OK, "list")?;
        ensure(list.cache_control == "no-store", "list no-store")?;
        ensure(
            list.body["limit"] == 25 && list.body["offset"] == 0,
            list.text.clone(),
        )?;
        let listed: Vec<&Value> = list.body["items"]
            .as_array()
            .ok_or("items")?
            .iter()
            .map(|order| &order["id"])
            .collect();
        // Mais recentes primeiro; no mesmo segundo, o desempate é o ID.
        let mut ids_by_recency: Vec<(String, String)> = list.body["items"]
            .as_array()
            .ok_or("items")?
            .iter()
            .map(|order| Ok((text(&order["created_at"])?, text(&order["id"])?)))
            .collect::<TestResult<_>>()?;
        ids_by_recency.sort_unstable_by(|left, right| right.cmp(left));
        let ordered: Vec<&str> = ids_by_recency.iter().map(|(_, id)| id.as_str()).collect();
        let mut expected: Vec<&str> = ids.iter().map(String::as_str).collect();
        expected.sort_unstable();
        let mut found = ordered.clone();
        found.sort_unstable();
        ensure(
            listed
                .iter()
                .map(|id| id.as_str().unwrap_or_default())
                .eq(ordered.iter().copied())
                && found == expected,
            list.text.clone(),
        )?;
        let first = &list.body["items"][0];
        ensure(
            first.as_object().is_some_and(|fields| fields.len() == 8)
                && first["total"] == "25.00"
                && first["status"] == "awaiting_payment",
            list.text.clone(),
        )?;
        let page = api.orders(bearer(&session), "?limit=1&offset=1").await?;
        ensure(page.body["items"][0]["id"] == *listed[1], page.text.clone())?;
        for query in ["?limit=0", "?limit=101", "?offset=-1", "?limit=x"] {
            let reply = api.orders(bearer(&session), query).await?;
            refused(
                &reply,
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_error",
                query,
            )?;
        }
        ensure(
            api.orders(bearer(&other_session), "").await?.body["items"] == json!([]),
            "another account",
        )?;
        for auth in [Auth::default(), bearer("invalid"), order_auth(&guest_token)] {
            let reply = api.orders(auth, "").await?;
            refused(&reply, StatusCode::UNAUTHORIZED, "unauthenticated", "list")?;
        }

        expect(
            &api.order(A, bearer(&session), &ids[0]).await?,
            StatusCode::OK,
            "owner",
        )?;
        expect(
            &api.order(A, order_auth(&guest_token), &guest_id).await?,
            StatusCode::OK,
            "guest token",
        )?;
        let wrong = "0".repeat(64);
        for (store, auth, id) in [
            (A, bearer(&other_session), ids[0].as_str()),
            (A, bearer(&session), guest_id.as_str()),
            (B, order_auth(&guest_token), guest_id.as_str()),
            (A, order_auth(&guest_token), ids[0].as_str()),
            (A, Auth::default(), guest_id.as_str()),
            (A, order_auth("nope"), guest_id.as_str()),
            (A, order_auth(&wrong), guest_id.as_str()),
            (A, order_auth(&guest_token), "not-a-uuid"),
            (A, bearer(&session), "00000000-0000-0000-0000-000000000000"),
        ] {
            for reply in [
                api.order(store, auth, id).await?,
                api.cancel(store, auth, id).await?,
            ] {
                refused(&reply, StatusCode::NOT_FOUND, "not_found", id)?;
            }
        }
        ensure(api.effects().await? == (4, 4, 1), "untouched")?;

        let cancelled = api.cancel(A, order_auth(&guest_token), &guest_id).await?;
        expect(&cancelled, StatusCode::OK, "cancel")?;
        ensure(
            cancelled.body["status"] == "cancelled"
                && cancelled.body["payment_status"] == "cancelled"
                && cancelled.body["cancel_reason"] == "consumer_requested"
                && cancelled.body["cancelled_at"].is_string(),
            cancelled.text.clone(),
        )?;
        ensure(api.effects().await? == (4, 3, 0), "stock and coupon back")?;
        let repeated = api.cancel(A, order_auth(&guest_token), &guest_id).await?;
        expect(&repeated, StatusCode::OK, "repeat")?;
        ensure(repeated.body == cancelled.body, "no new effect")?;
        expect(
            &api.cancel(A, bearer(&session), &ids[0]).await?,
            StatusCode::OK,
            "account cancel",
        )?;
        ensure(api.effects().await? == (4, 2, 0), "one more unit back")
    })
    .await;
}

/// Os mesmos adapters da aplicação, com o relógio do teste.
fn checkout_service(database: &PgPool, clock: Arc<ControlledClock>) -> CheckoutService {
    let storefront = Arc::new(PgStorefrontRepository::new(database.clone()));
    let resolver = Arc::new(StorefrontResolver::new(storefront.clone()));
    let consumers = Arc::new(PgConsumerAccountRepository::new(database.clone()));
    let customers = CustomersService::new(
        IdentityService::new(
            Arc::new(PgIdentityRepository::new(database.clone())),
            b"a-test-secret-that-is-long-enough-for-hmac",
        )
        .unwrap_or_else(|_| panic!("identity service")),
        Arc::new(PgCustomersRepository::new(database.clone())),
    );
    let profiles = Arc::new(CustomersProfileAdapter::new(customers));
    let accounts = ConsumerAccountService::new(
        resolver.clone(),
        consumers.clone(),
        profiles.clone(),
        clock.clone(),
    );
    let carts = CartService::new(
        resolver,
        Arc::new(PgCartRepository::new(database.clone())),
        storefront.clone(),
        Arc::new(PgInventoryRepository::new(database.clone())),
        Arc::new(CouponEvaluationService::new(Arc::new(
            PgPromotionsRepository::new(database.clone()),
        ))),
        clock.clone(),
        Arc::new(accounts.clone()),
    );
    let shipping_repository = Arc::new(PgShippingRepository::new(database.clone()));
    let quotes = ShippingQuoteService::new(
        Arc::new(SalesCartQuoteSource::new(carts.clone())),
        storefront,
        Arc::new(ConsumerPostalCodeAdapter::new(accounts)),
        shipping_repository.clone(),
        shipping_repository,
        clock.clone(),
    );
    CheckoutService::new(
        carts,
        Arc::new(ShippingCheckoutAdapter::new(quotes)),
        Arc::new(ConsumerCheckoutAddressBook::new(consumers, profiles)),
        Arc::new(PgOrderTransactions::new(database.clone())),
        Arc::new(PgOrderReader::new(database.clone())),
        Arc::new(PgShipmentRepository::new(database.clone())),
        Arc::new(NoCosts),
        clock,
    )
}

/// Peças sem custo cadastrado.
struct NoCosts;

#[async_trait::async_trait]
impl ItemCostReader for NoCosts {
    async fn unit_costs(
        &self,
        _: TenantId,
        _: &[Uuid],
    ) -> Result<HashMap<Uuid, Decimal>, OrderStorageError> {
        Ok(HashMap::new())
    }
}

/// Instante escolhido pelo teste.
struct ControlledClock(AtomicI64);

impl Clock for ControlledClock {
    fn now_unix(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

#[tokio::test]
async fn an_unpaid_order_expires_after_72_hours() {
    with_api(async |api| {
        let tenant = api.fixture.tenants[A];
        let slug = api.fixture.slug(A);
        let shirt = api.seed(A, "10.00", 2).await?;
        seed_coupon(&api.database, tenant, api.fixture.owners[A], "UMAVEZ", 1).await?;
        let (cart, mut body) = api.ready(&[(shirt, 2)]).await?;
        api.apply_coupon(cart_auth(&cart), "UMAVEZ").await?;
        body["shipping_quote_id"] = json!(api.quote(A, cart_auth(&cart)).await?);
        let reply = api.checkout(A, cart_auth(&cart), "old", &body).await?;
        expect(&reply, StatusCode::CREATED, "order")?;
        let id = Uuid::parse_str(&text(&reply.body["order"]["id"])?)?;
        let token = text(&reply.body["order_access_token"])?;
        let now = database_now(&api.database).await?;
        let clock = Arc::new(ControlledClock(AtomicI64::new(now)));
        let service = checkout_service(&api.database, clock.clone());
        let owner = OrderCredential::Guest(Some(token.clone()));
        let order = service.get(&slug, &owner, Some(id)).await?;
        ensure(order.status == OrderStatus::AwaitingPayment, "not yet")?;

        clock.0.store(now + TTL, Ordering::SeqCst);
        // Sem gravação: as unidades já voltaram ao disponível.
        let inventory = PgInventoryRepository::new(api.database.clone());
        let free = inventory
            .sufficient_variants(TenantId(tenant), &[(shirt.variant, 2)], now + TTL)
            .await?;
        ensure(free.contains(&shirt.variant), "units are free")?;
        ensure(api.effects().await? == (1, 2, 1), "nothing written yet")?;

        let (read, cancelled) = tokio::join!(
            service.get(&slug, &owner, Some(id)),
            service.cancel(&slug, &owner, Some(id))
        );
        let read = read?;
        ensure(
            read.status == OrderStatus::Expired
                && read.payment_status.key() == "cancelled"
                && read.cancel_reason == Some(CancelReason::Expired),
            "expired",
        )?;
        ensure(
            cancelled.err() == Some(CheckoutError::NotCancellable),
            "an expired order is not cancellable",
        )?;
        ensure(api.effects().await? == (1, 0, 0), "returned once")?;
        let http = api.order(A, order_auth(&token), &id.to_string()).await?;
        ensure(http.body["status"] == "expired", http.text.clone())?;
        let http = api.cancel(A, order_auth(&token), &id.to_string()).await?;
        refused(
            &http,
            StatusCode::CONFLICT,
            "order_not_cancellable",
            "cancel expired",
        )?;
        Ok(())
    })
    .await;
}

// --- Ciclo 9: teto de pedidos aguardando pagamento (ADR-036) ---

/// Carrinho pronto do convidado com o e-mail informado.
async fn ready_for(
    api: &Api,
    store: usize,
    seed: Seed,
    email: &str,
) -> TestResult<(String, Value)> {
    let cart = api.guest_cart(store, &[(seed, 1)]).await?;
    let quote = api.quote(store, cart_auth(&cart)).await?;
    let mut body = guest_body(&quote, heights(&[seed]));
    body["contact"]["email"] = json!(email);
    Ok((cart, body))
}

async fn buy(api: &Api, store: usize, seed: Seed, email: &str) -> TestResult<Reply> {
    let (cart, body) = ready_for(api, store, seed, email).await?;
    api.checkout(store, cart_auth(&cart), &Uuid::new_v4().to_string(), &body)
        .await
}

fn limited(reply: &Reply, operation: &str) -> TestResult<()> {
    refused(
        reply,
        StatusCode::CONFLICT,
        "open_order_limit_reached",
        operation,
    )
}

/// Pedidos, contador, unidades reservadas, cupons usados e avisos de pedido novo.
async fn written(api: &Api) -> TestResult<(i64, i64, i64, i64, i64)> {
    let tenant = api.fixture.tenants[A];
    let (orders, reserved, redeemed) = api.effects().await?;
    let number: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(last_number), 0) FROM sales_order_counters WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_one(&api.database)
    .await?;
    let notices: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admin_notification_events \
         WHERE tenant_id = $1 AND event_type = 'sales.order_placed'",
    )
    .bind(tenant)
    .fetch_one(&api.database)
    .await?;
    Ok((orders, number, reserved, redeemed, notices))
}

#[tokio::test]
async fn the_sixth_open_order_of_a_buyer_is_refused_until_one_closes() {
    with_api(async |api| {
        let tenant = api.fixture.tenants[A];
        let shirt = api.seed(A, "10.00", 100).await?;
        let other = api.seed(B, "10.00", 100).await?;
        seed_coupon(&api.database, tenant, api.fixture.owners[A], "UMAVEZ", 1).await?;
        let email = "teto@example.test";
        let mut ids = Vec::new();
        for variation in [
            "teto@example.test",
            "TETO@example.test",
            "Teto@Example.Test",
            "teto@EXAMPLE.TEST",
            "tEtO@example.test",
        ] {
            let reply = buy(api, A, shirt, variation).await?;
            expect(&reply, StatusCode::CREATED, variation)?;
            ids.push((
                text(&reply.body["order"]["id"])?,
                text(&reply.body["order_access_token"])?,
            ));
        }
        let before = written(api).await?;
        let (cart, mut body) = ready_for(api, A, shirt, "TeTo@example.test").await?;
        api.apply_coupon(cart_auth(&cart), "UMAVEZ").await?;
        body["shipping_quote_id"] = json!(api.quote(A, cart_auth(&cart)).await?);
        let reply = api.checkout(A, cart_auth(&cart), "sexto", &body).await?;
        limited(&reply, "sixth order")?;
        ensure(
            reply.body["error"]["message"] == "Too many orders are awaiting payment."
                && !reply.text.to_lowercase().contains(email),
            reply.text.clone(),
        )?;
        ensure(written(api).await? == before, "the refusal wrote nothing")?;
        ensure(
            api.cart_status(&cart).await? == StatusCode::OK,
            "the cart is still there",
        )?;

        // Outra loja conta os próprios pedidos.
        let elsewhere = buy(api, B, other, email).await?;
        expect(&elsewhere, StatusCode::CREATED, "another store")?;

        // Cancelar libera, e a mesma chave recusada antes agora cria o pedido.
        let cancelled = api.cancel(A, order_auth(&ids[0].1), &ids[0].0).await?;
        expect(&cancelled, StatusCode::OK, "cancel")?;
        let reply = api.checkout(A, cart_auth(&cart), "sexto", &body).await?;
        expect(&reply, StatusCode::CREATED, "after a cancellation")?;
        limited(&buy(api, A, shirt, email).await?, "full again")?;
        // No teto, repetir um checkout concluído devolve o pedido original.
        let again = api.checkout(A, cart_auth(&cart), "sexto", &body).await?;
        expect(&again, StatusCode::OK, "replay at the limit")?;
        ensure(
            again.body["order"]["id"] == reply.body["order"]["id"],
            again.text.clone(),
        )?;

        let confirmed = api
            .admin(
                A,
                Method::POST,
                &format!("/api/v1/admin/orders/{}/confirm", ids[1].0),
                None,
            )
            .await?;
        expect(&confirmed, StatusCode::OK, "confirm")?;
        let reply = buy(api, A, shirt, email).await?;
        expect(&reply, StatusCode::CREATED, "after a confirmation")?;
        limited(&buy(api, A, shirt, email).await?, "full once more")?;

        // Vencido deixa de contar antes mesmo de ser gravado como expirado.
        sqlx::query(
            "UPDATE sales_orders SET created_at = created_at - interval '80 hours', \
             expires_at = expires_at - interval '80 hours' WHERE tenant_id = $1 AND id = $2::uuid",
        )
        .bind(tenant)
        .bind(&ids[2].0)
        .execute(&api.database)
        .await?;
        let reply = buy(api, A, shirt, email).await?;
        expect(&reply, StatusCode::CREATED, "after an expiration")?;
        limited(&buy(api, A, shirt, email).await?, "full at the end")
    })
    .await;
}

#[tokio::test]
async fn an_account_is_limited_even_with_other_contact_emails() {
    with_api(async |api| {
        let shirt = api.seed(A, "10.00", 100).await?;
        let (session, email) = api.consumer(A, "teto").await?;
        let attempt = async |contact: &str, key: &str| -> TestResult<Reply> {
            let quote = api.account_cart(&session, &[(shirt, 1)]).await?;
            let mut body = guest_body(&quote, heights(&[shirt]));
            body["contact"]["email"] = json!(contact);
            api.checkout(A, bearer(&session), key, &body).await
        };
        for number in 0..5 {
            let reply = attempt(
                &format!("outro-{number}@example.test"),
                &format!("c{number}"),
            )
            .await?;
            expect(&reply, StatusCode::CREATED, "account order")?;
        }
        let before = written(api).await?;
        limited(
            &attempt("novo@example.test", "c5").await?,
            "same account, new email",
        )?;
        ensure(written(api).await? == before, "the refusal wrote nothing")?;

        // O e-mail da conta não foi usado em pedido algum, então o convidado passa; e pedidos
        // de convidado com o e-mail informado pela conta somam com os dela.
        expect(
            &buy(api, A, shirt, &email).await?,
            StatusCode::CREATED,
            "guest with an unused email",
        )?;
        for _ in 0..4 {
            expect(
                &buy(api, A, shirt, "outro-0@example.test").await?,
                StatusCode::CREATED,
                "guest sharing an email",
            )?;
        }
        limited(
            &buy(api, A, shirt, "OUTRO-0@example.test").await?,
            "guest reaches the email limit",
        )
    })
    .await;
}

#[tokio::test]
async fn simultaneous_checkouts_of_one_buyer_leave_at_most_five_open() {
    with_api(async |api| {
        let shirt = api.seed(A, "10.00", 100).await?;
        let mut carts = Vec::new();
        for _ in 0..20 {
            carts.push(ready_for(api, A, shirt, "rajada@example.test").await?);
        }
        let mut attempts = tokio::task::JoinSet::new();
        for (cart, body) in carts {
            let request = api
                .client
                .post(format!("{}{}", api.base, api.public(A, "/checkout")))
                .header("X-Cart-Token", cart)
                .header("Idempotency-Key", Uuid::new_v4().to_string())
                .json(&body);
            attempts.spawn(request.send());
        }
        let (mut created, mut refusals) = (0, 0);
        while let Some(response) = attempts.join_next().await {
            let response = response??;
            match response.status() {
                StatusCode::CREATED => created += 1,
                StatusCode::CONFLICT => {
                    let body: Value = response.json().await?;
                    ensure(
                        body["error"]["code"] == "open_order_limit_reached",
                        body.to_string(),
                    )?;
                    refusals += 1;
                }
                status => return Err(format!("unexpected {status}").into()),
            }
        }
        ensure(
            (created, refusals) == (5, 15),
            format!("{created} created, {refusals} refused"),
        )?;
        ensure(api.effects().await? == (5, 5, 0), "five open orders")
    })
    .await;
}

#[tokio::test]
async fn cleaning_an_expired_cart_keeps_the_order_and_the_repetition() {
    with_api(async |api| {
        let shirt = api.seed(A, "10.00", 5).await?;
        let (cart, body) = api.ready(&[(shirt, 1)]).await?;
        let first = api.checkout(A, cart_auth(&cart), "guardado", &body).await?;
        expect(&first, StatusCode::CREATED, "checkout")?;
        let id = text(&first.body["order"]["id"])?;
        let carts = async || count(&api.database, "sales_carts", api.fixture.tenants[A]).await;
        sqlx::query(
            "UPDATE sales_carts SET created_at = created_at - interval '40 days', \
             expires_at = now() - interval '2 days' WHERE tenant_id = $1",
        )
        .bind(api.fixture.tenants[A])
        .execute(&api.database)
        .await?;
        // Um carrinho novo dispara a limpeza do consumido.
        api.guest_cart(A, &[]).await?;
        ensure(carts().await? == 1, "only the new cart is left")?;
        let again = api.checkout(A, cart_auth(&cart), "guardado", &body).await?;
        expect(&again, StatusCode::OK, "replay after the cleanup")?;
        ensure(
            again.body["order"] == first.body["order"],
            again.text.clone(),
        )?;
        let token = text(&again.body["order_access_token"])?;
        expect(
            &api.order(A, order_auth(&token), &id).await?,
            StatusCode::OK,
            "the order is still readable",
        )?;
        ensure(api.effects().await? == (1, 1, 0), "one order")
    })
    .await;
}

/// Status, cabeçalhos (sem data nem ID da requisição) e corpo de um pedido recusado.
async fn observe(
    request: reqwest::RequestBuilder,
) -> TestResult<(StatusCode, Vec<(String, String)>, String)> {
    let response = request.send().await?;
    let status = response.status();
    let mut headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .filter(|(name, _)| !["date", "x-request-id"].contains(&name.as_str()))
        .map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            (name.as_str().to_owned(), value)
        })
        .collect();
    headers.sort();
    Ok((status, headers, response.text().await?))
}

#[tokio::test]
async fn someone_elses_order_answers_like_a_missing_one() {
    with_api(async |api| {
        let shirt = api.seed(A, "10.00", 5).await?;
        let (cart, body) = api.ready(&[(shirt, 1)]).await?;
        let guest = api.checkout(A, cart_auth(&cart), "g", &body).await?;
        expect(&guest, StatusCode::CREATED, "guest order")?;
        let existing = text(&guest.body["order"]["id"])?;
        let missing = Uuid::new_v4().to_string();
        let (session, _) = api.consumer(A, "alheia").await?;
        let wrong = "0".repeat(64);
        for (method, suffix) in [(Method::GET, ""), (Method::POST, "/cancel")] {
            for header_name in ["authorization", "x-order-token", "none"] {
                let mut answers = Vec::new();
                for id in [&existing, &missing] {
                    let path = api.public(A, &format!("/orders/{id}{suffix}"));
                    let mut request = api
                        .client
                        .request(method.clone(), format!("{}{path}", api.base));
                    request = match header_name {
                        "authorization" => request.bearer_auth(&session),
                        "x-order-token" => request.header("x-order-token", &wrong),
                        _ => request,
                    };
                    answers.push(observe(request).await?);
                }
                ensure(
                    answers[0] == answers[1] && answers[0].0 == StatusCode::NOT_FOUND,
                    format!("{method} {suffix} {header_name}: {answers:?}"),
                )?;
            }
        }
        ensure(api.effects().await? == (1, 1, 0), "untouched")
    })
    .await;
}

/// Faz a gravação do pedido da loja falhar até o gatilho sair; só atinge a loja do teste.
async fn break_order_insert(database: &PgPool, tenant: Uuid, broken: bool) -> TestResult<()> {
    let name = format!("test_break_order_{}", tenant.simple());
    let statement = if broken {
        format!(
            "CREATE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN RAISE EXCEPTION 'planned failure'; END $$; \
             CREATE TRIGGER {name} BEFORE INSERT ON sales_orders FOR EACH ROW \
             WHEN (NEW.tenant_id = '{tenant}') EXECUTE FUNCTION {name}();"
        )
    } else {
        format!("DROP TRIGGER {name} ON sales_orders; DROP FUNCTION {name}();")
    };
    sqlx::raw_sql(sqlx::AssertSqlSafe(statement))
        .execute(database)
        .await?;
    Ok(())
}

/// O pedido como o convidado o enviaria pelo caso de uso.
fn guest_request(key: &str, body: &Value) -> TestResult<CheckoutRequest> {
    let field = |name: &str| text(&body["shipping_address"][name]);
    Ok(CheckoutRequest {
        idempotency_key: Some(key.to_owned()),
        contact_name: Some(text(&body["contact"]["name"])?),
        contact_email: Some(text(&body["contact"]["email"])?),
        contact_phone: None,
        address: Some(ShippingAddressInput {
            recipient_name: field("recipient_name")?,
            postal_code: field("postal_code")?,
            street: field("street")?,
            number: field("number")?,
            complement: None,
            district: field("district")?,
            city: field("city")?,
            state: field("state")?,
            country: field("country")?,
        }),
        address_id: None,
        quote_id: Uuid::parse_str(&text(&body["shipping_quote_id"])?)?,
        method_code: "1".to_owned(),
        heights: body["items"]
            .as_array()
            .ok_or("items")?
            .iter()
            .map(|item| {
                Ok(ItemHeightInput {
                    variant_id: Uuid::parse_str(&text(&item["variant_id"])?)?,
                    height_cm: item["height_cm"].as_i64().ok_or("height")?,
                    quantity: item["quantity"].as_i64(),
                })
            })
            .collect::<TestResult<Vec<_>>>()?,
        expected_total: None,
    })
}

#[tokio::test]
async fn a_retry_after_a_failure_takes_the_deadline_of_the_retry_and_revives_nothing() {
    with_api(async |api| {
        let tenant = api.fixture.tenants[A];
        let slug = api.fixture.slug(A);
        let shirt = api.seed(A, "10.00", 5).await?;
        let start = database_now(&api.database).await?;
        let clock = Arc::new(ControlledClock(AtomicI64::new(start)));
        let service = checkout_service(&api.database, clock.clone());
        // Depois da falha, o relógio avança: dentro da validade da cotação (30 minutos) e dias
        // depois, quando ela venceu e a janela de entrega já é outra (ADR-034). Cinco dias mudam
        // a janela em qualquer horário de execução; poucos minutos só a mudam perto da meia-noite.
        for (wait, accepted) in [(29 * 60, true), (5 * 86_400, false)] {
            clock.0.store(start, Ordering::SeqCst);
            let (cart, body) = api.ready(&[(shirt, 1)]).await?;
            let credential = CartCredential::Guest(Some(cart));
            let key = Uuid::new_v4().to_string();
            let before = written(api).await?;
            break_order_insert(&api.database, tenant, true).await?;
            let failed = service
                .checkout(&slug, &credential, guest_request(&key, &body)?)
                .await;
            break_order_insert(&api.database, tenant, false).await?;
            ensure(failed.is_err(), "the planned failure reaches the caller")?;
            ensure(written(api).await? == before, "nothing partial")?;

            clock.0.store(start + wait, Ordering::SeqCst);
            let retried = service
                .checkout(&slug, &credential, guest_request(&key, &body)?)
                .await;
            if accepted {
                let order = retried?.order;
                ensure(
                    order.status == OrderStatus::AwaitingPayment
                        && order.expires_at_unix == start + wait + TTL,
                    format!("the retry sets its own deadline: {}", order.expires_at_unix),
                )?;
            } else {
                ensure(
                    retried
                        .err()
                        .is_some_and(|error| error.to_string() == "delivery quote changed"),
                    "an expired quote with another window is not revived",
                )?;
                ensure(written(api).await? == before, "nothing written")?;
            }
        }
        Ok(())
    })
    .await;
}

// --- Peças iguais para pessoas de alturas diferentes (ADR-037) ---

#[tokio::test]
async fn equal_pieces_may_be_split_by_height_without_splitting_the_stock() {
    with_api(async |api| {
        let shirt = api.seed(A, "33.33", 3).await?;
        let cart = api.guest_cart(A, &[(shirt, 3)]).await?;
        api.percent_coupon("DEZ").await?;
        api.apply_coupon(cart_auth(&cart), "DEZ").await?;
        let quote = api.quote(A, cart_auth(&cart)).await?;
        let entry = |quantity: Value, height: i64| {
            json!({"variant_id": shirt.variant, "quantity": quantity, "height_cm": height})
        };
        // Soma diferente da do carrinho, para mais ou para menos, ou divisão sem quantidade.
        for items in [
            json!([entry(json!(1), 160), entry(json!(1), 175)]),
            json!([entry(json!(2), 160), entry(json!(2), 175)]),
            json!([entry(json!(3), 160), entry(json!(0), 175)]),
            json!([entry(Value::Null, 160), entry(json!(2), 175)]),
        ] {
            let reply = api
                .checkout(A, cart_auth(&cart), "k", &guest_body(&quote, items))
                .await?;
            refused(
                &reply,
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_error",
                "split that does not match the cart",
            )?;
        }
        ensure(api.effects().await? == (0, 0, 0), "refusals leave nothing")?;

        let body = guest_body(&quote, json!([entry(json!(1), 160), entry(json!(2), 175)]));
        let placed = api.checkout(A, cart_auth(&cart), "k", &body).await?;
        expect(&placed, StatusCode::CREATED, "split checkout")?;
        let order = &placed.body["order"];
        let items = order["items"].as_array().ok_or("items")?;
        let split: Vec<_> = items
            .iter()
            .map(|item| (item["quantity"].as_i64(), item["height_cm"].as_i64()))
            .collect();
        ensure(
            split == [(Some(1), Some(160)), (Some(2), Some(175))]
                && items[0]["line_subtotal"] == "33.33"
                && items[1]["line_subtotal"] == "66.66"
                && items[0]["discount"] == "3.33"
                && items[1]["discount"] == "6.67"
                && order["subtotal"] == "99.99"
                && order["discount"] == "10.00",
            format!("one line per height: {}", placed.text),
        )?;
        let id = text(&order["id"])?;
        let retry = api.checkout(A, cart_auth(&cart), "k", &body).await?;
        expect(&retry, StatusCode::OK, "retry")?;
        ensure(
            api.effects().await? == (1, 3, 1),
            "one order, three units, one coupon use",
        )?;

        let admin_path = |suffix: &str| format!("/api/v1/admin/orders/{id}{suffix}");
        let confirmed = api
            .admin(A, Method::POST, &admin_path("/confirm"), None)
            .await?;
        expect(&confirmed, StatusCode::OK, "confirm")?;
        ensure(
            confirmed.body["items"].as_array().map(Vec::len) == Some(2),
            format!("the store sees both heights: {}", confirmed.text),
        )?;
        let shipped = api
            .send(
                Method::POST,
                &admin_path("/shipment"),
                bearer(&api.admin[A]),
                Some("envio"),
                Some(json!({"carrier": "Correios", "tracking_code": "AA1"})),
            )
            .await?;
        expect(&shipped, StatusCode::CREATED, "ship")?;
        let (movements, units, stock): (i64, i64, i64) = sqlx::query_as(
            "SELECT count(*), COALESCE(SUM(quantity_delta), 0)::bigint, \
             (SELECT SUM(quantity)::bigint FROM inventory_stock_balances WHERE variant_id = $2) \
             FROM inventory_stock_movements WHERE reference_id = $1::uuid AND variant_id = $2",
        )
        .bind(&id)
        .bind(shirt.variant)
        .fetch_one(&api.database)
        .await?;
        ensure(
            (movements, units, stock) == (1, -3, 0),
            format!("one stock write-off: {movements} {units} {stock}"),
        )
    })
    .await;
}
