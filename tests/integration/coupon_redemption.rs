//! Resgate interno de cupom em PostgreSQL real (Parte 2, Ciclo 5; ADR-032): limites sob
//! concorrência e idempotência. Não há rota pública; o checkout do Ciclo 7 chamará a operação.
//!
//! Requer `TEST_DATABASE_URL` apontando para uma base dedicada:
//! `cargo test --locked --test coupon_redemption`.

use fdc_backend::{
    bootstrap::{connect_database, run_migrations},
    identity::TenantId,
    promotions::{
        CouponDiscount, CouponRedemption,
        application::{
            CouponRedemptionService, PromotionsRepository, RedeemCoupon, RedemptionError,
        },
        infrastructure::{
            PgPromotionsRepository, redeem_on_connection, release_redemption_on_connection,
        },
    },
};
use rust_decimal::Decimal;
use sqlx::PgPool;
use std::{
    env,
    error::Error,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::task::JoinSet;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

/// Duas lojas com um dono e dois clientes cada.
struct Fixture {
    tenants: [Uuid; 2],
    owner: Uuid,
    customers: [[Uuid; 2]; 2],
}

struct Store {
    database: PgPool,
    fixture: Fixture,
    service: CouponRedemptionService,
}

impl Store {
    async fn coupon(
        &self,
        tenant: usize,
        code: &str,
        usage_limit: Option<i32>,
        per_customer_limit: Option<i32>,
    ) -> TestResult<Uuid> {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO promotions_coupons (id, tenant_id, code, discount_type, discount_value, \
             usage_limit, per_customer_limit, status, created_by_user_id) \
             VALUES ($1, $2, $3, 'percentage', 15, $4, $5, 'active', $6)",
        )
        .bind(id)
        .bind(self.fixture.tenants[tenant])
        .bind(code)
        .bind(usage_limit)
        .bind(per_customer_limit)
        .bind(self.fixture.owner)
        .execute(&self.database)
        .await?;
        Ok(id)
    }

    async fn set_coupon(&self, coupon: Uuid, assignment: &'static str) -> TestResult<()> {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE promotions_coupons SET {assignment} WHERE id = $1"
        )))
        .bind(coupon)
        .execute(&self.database)
        .await?;
        Ok(())
    }

    fn command(&self, tenant: usize, code: &str, customer: Option<usize>) -> RedeemCoupon {
        RedeemCoupon {
            tenant_id: TenantId(self.fixture.tenants[tenant]),
            code: code.to_owned(),
            customer_id: customer.map(|index| self.fixture.customers[tenant][index]),
            subtotal: Decimal::new(10, 2),
            idempotency_key: Uuid::new_v4().to_string(),
            now_unix: now(),
        }
    }

    async fn redeem(&self, command: RedeemCoupon) -> Result<CouponRedemption, RedemptionError> {
        self.service.redeem(command).await
    }

    /// Dispara todos os comandos ao mesmo tempo.
    async fn redeem_all(
        &self,
        commands: Vec<RedeemCoupon>,
    ) -> TestResult<Vec<Result<CouponRedemption, RedemptionError>>> {
        let mut tasks = JoinSet::new();
        for command in commands {
            let service = self.service.clone();
            tasks.spawn(async move { service.redeem(command).await });
        }
        let mut results = Vec::new();
        while let Some(result) = tasks.join_next().await {
            results.push(result?);
        }
        Ok(results)
    }

    async fn uses(&self, coupon: Uuid) -> TestResult<i64> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM promotions_coupon_redemptions WHERE coupon_id = $1",
        )
        .bind(coupon)
        .fetch_one(&self.database)
        .await?)
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())
        .unwrap_or_default()
}

fn ensure(condition: bool, message: impl Into<String>) -> TestResult<()> {
    if condition {
        Ok(())
    } else {
        Err(message.into().into())
    }
}

/// Um aceito e todos os demais recusados como não aplicáveis.
fn exactly_one_accepted(results: &[Result<CouponRedemption, RedemptionError>]) -> TestResult<()> {
    let accepted = results.iter().filter(|result| result.is_ok()).count();
    let refused = results
        .iter()
        .filter(|result| matches!(result, Err(RedemptionError::NotApplicable)))
        .count();
    ensure(
        accepted == 1 && refused == results.len() - 1,
        format!("accepted {accepted}, refused {refused}: {results:?}"),
    )
}

async fn with_store<F>(flow: F)
where
    F: AsyncFnOnce(&Store) -> TestResult<()>,
{
    let url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|error| panic!("test database migrations must apply: {error}"));
    let fixture = Fixture {
        tenants: [Uuid::new_v4(), Uuid::new_v4()],
        owner: Uuid::new_v4(),
        customers: [
            [Uuid::new_v4(), Uuid::new_v4()],
            [Uuid::new_v4(), Uuid::new_v4()],
        ],
    };
    let tenants = fixture.tenants;
    let owner = fixture.owner;
    let store = Store {
        database: database.clone(),
        fixture,
        service: CouponRedemptionService::new(Arc::new(PgPromotionsRepository::new(
            database.clone(),
        ))),
    };
    let result: TestResult<()> = async {
        insert_fixture(&database, &store.fixture).await?;
        flow(&store).await
    }
    .await;
    let cleanup: TestResult<()> = async {
        for statement in [
            "DELETE FROM promotions_coupon_redemptions WHERE tenant_id = ANY($1)",
            "DELETE FROM promotions_coupons WHERE tenant_id = ANY($1)",
            "DELETE FROM tenants WHERE id = ANY($1)",
        ] {
            sqlx::query(statement)
                .bind(tenants.as_slice())
                .execute(&database)
                .await?;
        }
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(owner)
            .execute(&database)
            .await?;
        Ok(())
    }
    .await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("redemption fixtures must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("redemption flow failed: {error}"));
}

async fn insert_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'x')")
        .bind(fixture.owner)
        .bind(format!("redemption-{}@example.test", fixture.owner))
        .execute(database)
        .await?;
    for (tenant, customers) in fixture.tenants.into_iter().zip(fixture.customers) {
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Loja', $2)")
            .bind(tenant)
            .bind(format!("redemption-{tenant}"))
            .execute(database)
            .await?;
        sqlx::query(
            "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
             VALUES ($1, $2, TRUE, 'owner')",
        )
        .bind(fixture.owner)
        .bind(tenant)
        .execute(database)
        .await?;
        for customer in customers {
            sqlx::query("INSERT INTO customers (id, tenant_id, name) VALUES ($1, $2, 'Ana')")
                .bind(customer)
                .bind(tenant)
                .execute(database)
                .await?;
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_global_limit_holds_under_concurrent_redemptions() {
    with_store(async |store| {
        let coupon = store.coupon(0, "ONCE", Some(1), None).await?;
        let commands = (0..20).map(|_| store.command(0, "ONCE", None)).collect();
        exactly_one_accepted(&store.redeem_all(commands).await?)?;
        ensure(store.uses(coupon).await? == 1, "exactly one use")?;
        ensure(
            store.redeem(store.command(0, "ONCE", None)).await
                == Err(RedemptionError::NotApplicable),
            "the limit stays exhausted",
        )
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_per_customer_limit_holds_and_other_customers_may_still_redeem() {
    with_store(async |store| {
        let coupon = store.coupon(0, "PERSONAL", Some(5), Some(1)).await?;
        let commands = (0..20)
            .map(|_| store.command(0, "PERSONAL", Some(0)))
            .collect();
        exactly_one_accepted(&store.redeem_all(commands).await?)?;
        ensure(
            store
                .redeem(store.command(0, "PERSONAL", Some(1)))
                .await
                .is_ok(),
            "another customer still redeems",
        )?;
        ensure(
            store.redeem(store.command(0, "PERSONAL", None)).await
                == Err(RedemptionError::NotApplicable),
            "a per-customer coupon needs a customer",
        )?;
        ensure(store.uses(coupon).await? == 2, "two uses")
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repeating_a_key_returns_the_original_and_counts_one_use() {
    with_store(async |store| {
        for simultaneous in [false, true] {
            let code = if simultaneous { "PARALLEL" } else { "SERIAL" };
            // O limite 1 prova que a repetição não passa pela avaliação.
            let coupon = store.coupon(0, code, Some(1), None).await?;
            let command = store.command(0, code, Some(0));
            let commands: Vec<RedeemCoupon> = (0..10).map(|_| command.clone()).collect();
            let results = if simultaneous {
                store.redeem_all(commands).await?
            } else {
                let mut results = Vec::new();
                for command in commands {
                    results.push(store.redeem(command).await);
                }
                results
            };
            let accepted = results.into_iter().collect::<Result<Vec<_>, _>>()?;
            ensure(
                accepted.iter().filter(|result| !result.replayed).count() == 1,
                format!("{code}: only one is new"),
            )?;
            let original = CouponRedemption {
                replayed: false,
                ..accepted[0].clone()
            };
            ensure(
                accepted.iter().all(|result| {
                    CouponRedemption {
                        replayed: false,
                        ..result.clone()
                    } == original
                }),
                format!("{code}: every answer is the original: {accepted:?}"),
            )?;
            // 15% de 0,10 = 0,015, meio para cima.
            ensure(
                original.discount_amount == Decimal::new(2, 2)
                    && original.subtotal == Decimal::new(10, 2)
                    && original.discount == CouponDiscount::Percentage(Decimal::new(15, 0))
                    && original.coupon_id == coupon,
                format!("{code}: snapshot {original:?}"),
            )?;
            let stored: (Decimal, Decimal) = sqlx::query_as(
                "SELECT subtotal_amount, discount_amount FROM promotions_coupon_redemptions \
                 WHERE coupon_id = $1",
            )
            .bind(coupon)
            .fetch_one(&store.database)
            .await?;
            ensure(
                stored == (Decimal::new(10, 2), Decimal::new(2, 2)),
                format!("{code}: stored {stored:?}"),
            )?;
            ensure(store.uses(coupon).await? == 1, format!("{code}: one use"))?;
        }
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn a_key_reused_with_different_data_is_a_conflict_and_is_scoped_by_store() {
    with_store(async |store| {
        let coupon = store.coupon(0, "FIRST", None, None).await?;
        let second = store.coupon(0, "SECOND", None, None).await?;
        let foreign = store.coupon(1, "FIRST", None, None).await?;
        let command = store.command(0, "FIRST", Some(0));
        let original = store.redeem(command.clone()).await?;
        for changed in [
            RedeemCoupon {
                subtotal: Decimal::new(11, 2),
                ..command.clone()
            },
            RedeemCoupon {
                customer_id: Some(store.fixture.customers[0][1]),
                ..command.clone()
            },
            RedeemCoupon {
                customer_id: None,
                ..command.clone()
            },
            RedeemCoupon {
                code: "SECOND".to_owned(),
                ..command.clone()
            },
        ] {
            ensure(
                store.redeem(changed).await == Err(RedemptionError::IdempotencyConflict),
                "different data under the same key",
            )?;
        }
        ensure(
            store.uses(coupon).await? == 1 && store.uses(second).await? == 0,
            "conflicts record nothing",
        )?;
        let elsewhere = RedeemCoupon {
            idempotency_key: command.idempotency_key.clone(),
            ..store.command(1, "FIRST", Some(0))
        };
        let other = store.redeem(elsewhere).await?;
        ensure(
            !other.replayed && other.coupon_id == foreign && other.id != original.id,
            "the key is independent per store",
        )?;

        // Repetir depois de o cupom ser arquivado ainda devolve o original.
        store.set_coupon(coupon, "status = 'archived'").await?;
        let replay = store.redeem(command).await?;
        ensure(
            replay.replayed && replay.id == original.id,
            "the original redemption survives the coupon",
        )?;
        for assignment in [
            "status = 'inactive'",
            "status = 'draft'",
            "status = 'active', expires_at = now() - interval '1 second'",
            "expires_at = NULL, starts_at = now() + interval '1 hour'",
        ] {
            store.set_coupon(second, assignment).await?;
            ensure(
                store.redeem(store.command(0, "SECOND", None)).await
                    == Err(RedemptionError::NotApplicable),
                format!("not applicable after {assignment}"),
            )?;
        }
        ensure(
            store.redeem(store.command(0, "MISSING", None)).await
                == Err(RedemptionError::NotApplicable),
            "unknown code",
        )
    })
    .await;
}

// --- Ciclo 7: resgate na transação do chamador e devolução do uso (ADR-034) ---

#[tokio::test]
async fn a_redemption_follows_the_callers_transaction() {
    with_store(async |store| {
        let coupon = store.coupon(0, "TXN", Some(1), None).await?;
        let command = store.command(0, "TXN", None).validate()?;
        let mut transaction = store.database.begin().await?;
        let redeemed = redeem_on_connection(&mut transaction, &command).await?;
        ensure(!redeemed.replayed, "a new use")?;
        let repeated = redeem_on_connection(&mut transaction, &command).await?;
        ensure(repeated.replayed, "the same key is replayed")?;
        transaction.rollback().await?;
        ensure(store.uses(coupon).await? == 0, "the rollback undoes it")?;

        let mut transaction = store.database.begin().await?;
        redeem_on_connection(&mut transaction, &command).await?;
        transaction.commit().await?;
        let mut transaction = store.database.begin().await?;
        let second = store.command(0, "TXN", None).validate()?;
        ensure(
            redeem_on_connection(&mut transaction, &second).await
                == Err(RedemptionError::NotApplicable),
            "the limit holds",
        )?;
        let other_data = RedeemCoupon {
            subtotal: Decimal::new(999, 2),
            idempotency_key: command.idempotency_key().to_owned(),
            ..store.command(0, "TXN", None)
        };
        ensure(
            redeem_on_connection(&mut transaction, &other_data.validate()?).await
                == Err(RedemptionError::IdempotencyConflict),
            "same key, other data",
        )
    })
    .await;
}

#[tokio::test]
async fn a_released_use_stops_counting_and_its_key_is_not_reused() {
    with_store(async |store| {
        let coupon = store.coupon(0, "BACK", Some(1), Some(1)).await?;
        let tenant = TenantId(store.fixture.tenants[0]);
        let command = store.command(0, "BACK", Some(0));
        let key = command.idempotency_key.clone();
        store.redeem(command.clone()).await?;
        let counts = PgPromotionsRepository::new(store.database.clone());
        ensure(
            counts
                .redemption_counts(tenant, &[coupon])
                .await?
                .get(&coupon)
                == Some(&1),
            "one use",
        )?;

        let mut connection = store.database.acquire().await?;
        for expected in [true, false] {
            let released =
                release_redemption_on_connection(&mut connection, tenant, &key, now()).await?;
            ensure(released == expected, format!("released {released}"))?;
        }
        drop(connection);
        ensure(
            !counts
                .redemption_counts(tenant, &[coupon])
                .await?
                .contains_key(&coupon),
            "the released use is not counted",
        )?;
        let again = store.redeem(command).await?;
        ensure(again.replayed, "the released key creates no new use")?;
        ensure(store.uses(coupon).await? == 1, "still one record")?;
        store.redeem(store.command(0, "BACK", Some(0))).await?;
        ensure(store.uses(coupon).await? == 2, "both limits are free again")
    })
    .await;
}
