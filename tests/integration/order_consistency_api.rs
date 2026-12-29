//! Atomicidade e repetição das operações de pedido (Parte 2, Ciclo 9, P2-43).
//!
//! Cada teste cria e remove um banco próprio no servidor de `TEST_DATABASE_URL`, onde
//! gatilhos de teste provocam falhas em cada gravação e no commit:
//! `cargo test --locked --test order_consistency_api`.

#[path = "support/store.rs"]
mod support;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::*;
use uuid::Uuid;

// --- Banco dedicado ---

struct Env {
    app: App,
    database: PgPool,
    store: Store,
}

async fn with_database<F>(flow: F)
where
    F: AsyncFnOnce(&Env) -> TestResult<()>,
{
    let run = async {
        let temporary = TemporaryDatabase::create("consistency").await?;
        let outcome: TestResult<()> = async {
            let database = migrated(&temporary.url).await?;
            let url = temporary.url.clone();
            let app = App::spawn(|config| {
                config.database_url = url.into();
                config.auth_rate_limit_per_minute = 100_000;
                config.store_read_rate_limit_per_minute = 100_000;
                config.store_write_rate_limit_per_minute = 100_000;
            })
            .await?;
            let store = add_store(&app, &database, "consistency").await?;
            open_for_sales(&app, &store, "Capital").await?;
            let env = Env {
                app,
                database,
                store,
            };
            let outcome = flow(&env).await;
            env.database.close().await;
            outcome
        }
        .await;
        temporary.remove().await?;
        outcome
    };
    let result: TestResult<()> = run.await;
    result.unwrap_or_else(|error| panic!("consistency flow failed: {error}"));
}

// --- Falhas planejadas ---

/// Contadores e sessões que não pertencem à transação do pedido.
const IGNORED_TABLES: &str = "'auth_rate_limits', '_sqlx_migrations'";

async fn business_tables(database: &PgPool) -> TestResult<Vec<String>> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public' \
         AND tablename NOT IN ({IGNORED_TABLES}) ORDER BY tablename"
    )))
    .fetch_all(database)
    .await?)
}

async fn execute(database: &PgPool, statement: String) -> TestResult<()> {
    sqlx::raw_sql(sqlx::AssertSqlSafe(statement))
        .execute(database)
        .await?;
    Ok(())
}

/// Cada gravação em tabela de negócio vira uma etapa numerada; a etapa `fail_at` falha.
async fn install_faults(database: &PgPool) -> TestResult<()> {
    execute(
        database,
        "CREATE SCHEMA test_fault; \
         CREATE SEQUENCE test_fault.step; \
         CREATE TABLE test_fault.writes (step bigint NOT NULL, target text NOT NULL); \
         CREATE TABLE test_fault.plan (fail_at bigint NOT NULL, fail_commit boolean NOT NULL); \
         INSERT INTO test_fault.plan VALUES (0, FALSE); \
         CREATE FUNCTION test_fault.statement() RETURNS trigger LANGUAGE plpgsql AS $$ \
         DECLARE current bigint := nextval('test_fault.step'); \
         BEGIN \
           IF current = (SELECT fail_at FROM test_fault.plan) THEN \
             RAISE EXCEPTION 'planned failure'; \
           END IF; \
           INSERT INTO test_fault.writes VALUES (current, TG_TABLE_NAME || ' ' || TG_OP); \
           RETURN NULL; \
         END $$; \
         CREATE FUNCTION test_fault.commit() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN \
           IF (SELECT fail_commit FROM test_fault.plan) THEN \
             RAISE EXCEPTION 'planned commit failure'; \
           END IF; \
           RETURN NULL; \
         END $$;"
            .to_owned(),
    )
    .await?;
    for table in business_tables(database).await? {
        execute(
            database,
            format!(
                "CREATE TRIGGER fault_statement BEFORE INSERT OR UPDATE OR DELETE ON \"{table}\" \
                 FOR EACH STATEMENT EXECUTE FUNCTION test_fault.statement();"
            ),
        )
        .await?;
    }
    // Só a transação que grava o pedido falha no commit: uma gravação feita fora dela
    // sobreviveria e apareceria como efeito parcial.
    execute(
        database,
        "CREATE CONSTRAINT TRIGGER fault_commit AFTER INSERT OR UPDATE ON sales_orders \
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION test_fault.commit();"
            .to_owned(),
    )
    .await
}

async fn arm(database: &PgPool, fail_at: i64, fail_commit: bool) -> TestResult<()> {
    execute(
        database,
        format!(
            "UPDATE test_fault.plan SET fail_at = {fail_at}, fail_commit = {fail_commit}; \
             TRUNCATE test_fault.writes; SELECT setval('test_fault.step', 1, FALSE);"
        ),
    )
    .await
}

/// Etapas numeradas desde o último [`arm`], inclusive a que falhou.
async fn steps_taken(database: &PgPool) -> TestResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT CASE WHEN is_called THEN last_value ELSE 0 END FROM test_fault.step",
    )
    .fetch_one(database)
    .await?)
}

/// Conteúdo de cada tabela de negócio.
async fn digest(database: &PgPool) -> TestResult<Vec<(String, String)>> {
    let query = business_tables(database)
        .await?
        .iter()
        .map(|table| {
            format!(
                "SELECT '{table}'::text AS source, md5(COALESCE(string_agg(t::text, ',' \
                 ORDER BY t::text), '')) AS digest FROM \"{table}\" t"
            )
        })
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    Ok(
        sqlx::query_as(sqlx::AssertSqlSafe(format!("{query} ORDER BY source")))
            .fetch_all(database)
            .await?,
    )
}

fn changed(before: &[(String, String)], after: &[(String, String)]) -> Vec<String> {
    before
        .iter()
        .zip(after)
        .filter(|(before, after)| before != after)
        .map(|(before, _)| before.0.clone())
        .collect()
}

/// Uma requisição que pode ser repetida tal como está.
struct Request {
    method: Method,
    path: String,
    headers: Vec<(&'static str, String)>,
    body: Option<Value>,
}

impl Request {
    /// A requisição pronta para ser enviada por uma tarefa concorrente.
    fn builder(&self, app: &App) -> reqwest::RequestBuilder {
        let mut request = app
            .client
            .request(self.method.clone(), format!("{}{}", app.base, self.path));
        for (name, value) in &self.headers {
            request = request.header(*name, value);
        }
        match &self.body {
            Some(body) => request.json(body),
            None => request,
        }
    }

    async fn send(&self, app: &App) -> TestResult<Reply> {
        app.send(
            self.method.clone(),
            &self.path,
            &self.headers,
            self.body.as_ref(),
        )
        .await
    }
}

/// Falha o commit e depois cada gravação, exigindo `503` sem efeito algum, até a operação
/// passar. Devolve as etapas gravadas pela execução que passou e a resposta dela.
async fn fail_every_step(
    env: &Env,
    operation: &str,
    request: &Request,
    success: StatusCode,
) -> TestResult<(Vec<String>, Reply)> {
    let before = digest(&env.database).await?;
    let refused = async |step: &str| -> TestResult<()> {
        let reply = request.send(&env.app).await?;
        ensure(
            reply.status == StatusCode::SERVICE_UNAVAILABLE,
            format!("{operation} ({step}): {} {}", reply.status, reply.text),
        )?;
        let partial = changed(&before, &digest(&env.database).await?);
        ensure(
            partial.is_empty(),
            format!("{operation} ({step}): partial effect in {partial:?}"),
        )
    };
    arm(&env.database, 0, true).await?;
    refused("commit").await?;
    for step in 1..100 {
        arm(&env.database, step, false).await?;
        let reply = request.send(&env.app).await?;
        if steps_taken(&env.database).await? < step {
            ensure(
                reply.status == success,
                format!("{operation}: {} {}", reply.status, reply.text),
            )?;
            let steps = sqlx::query_scalar("SELECT target FROM test_fault.writes ORDER BY step")
                .fetch_all(&env.database)
                .await?;
            arm(&env.database, 0, false).await?;
            return Ok((steps, reply));
        }
        ensure(
            reply.status == StatusCode::SERVICE_UNAVAILABLE,
            format!("{operation} (step {step}): {} {}", reply.status, reply.text),
        )?;
        let partial = changed(&before, &digest(&env.database).await?);
        ensure(
            partial.is_empty(),
            format!("{operation} (step {step}): partial effect in {partial:?}"),
        )?;
    }
    Err(format!("{operation}: too many steps").into())
}

fn includes(operation: &str, steps: &[String], expected: &[&str]) -> TestResult<()> {
    let missing: Vec<&&str> = expected
        .iter()
        .filter(|expected| !steps.iter().any(|step| step == **expected))
        .collect();
    ensure(
        missing.is_empty(),
        format!("{operation}: steps {missing:?} not exercised in {steps:?}"),
    )
}

// --- Cenários ---

async fn count(env: &Env, query: &'static str) -> TestResult<i64> {
    Ok(sqlx::query_scalar(query).fetch_one(&env.database).await?)
}

async fn create_coupon(env: &Env, code: &str) -> TestResult<()> {
    env.app
        .expect(
            StatusCode::CREATED,
            Method::POST,
            "/api/v1/admin/coupons",
            &env.store.staff(),
            Some(&json!({
                "code": code,
                "discount_type": "fixed_brl",
                "discount_value": "1.00",
                "priority": 0,
                "status": "active"
            })),
        )
        .await?;
    Ok(())
}

fn email(name: &str) -> String {
    format!("{name}-{}@example.test", Uuid::new_v4().simple())
}

/// Vence o prazo de um pedido aguardando pagamento, como se 72 horas tivessem passado.
async fn make_due(env: &Env, order: Uuid) -> TestResult<()> {
    sqlx::query(
        "UPDATE sales_orders SET created_at = now() - interval '4 days', \
         expires_at = now() - interval '1 day' WHERE id = $1",
    )
    .bind(order)
    .execute(&env.database)
    .await?;
    sqlx::query(
        "UPDATE inventory_stock_reservations SET created_at = now() - interval '4 days', \
         expires_at = now() - interval '1 day' WHERE reference_id = $1",
    )
    .bind(order)
    .execute(&env.database)
    .await?;
    Ok(())
}

async fn guest_order(env: &Env, product: Product, coupon: Option<&str>) -> TestResult<Placed> {
    let ready = ready_cart(
        &env.app,
        &env.store,
        &[product],
        None,
        &email("compra"),
        coupon,
    )
    .await?;
    place(&env.app, &env.store, &ready, &Uuid::new_v4().to_string()).await
}

fn checkout_request(env: &Env, ready: &Ready) -> Request {
    Request {
        method: Method::POST,
        path: env.store.public("/checkout"),
        headers: ready.headers(&Uuid::new_v4().to_string()).to_vec(),
        body: Some(ready.body.clone()),
    }
}

fn staff_request(env: &Env, order: Uuid, suffix: &str, body: Option<Value>) -> Request {
    let mut headers = env.store.staff().to_vec();
    headers.push(("idempotency-key", Uuid::new_v4().to_string()));
    Request {
        method: Method::POST,
        path: format!("/api/v1/admin/orders/{order}{suffix}"),
        headers,
        body,
    }
}

fn consumer_cancel_request(env: &Env, order: &Placed) -> Request {
    Request {
        method: Method::POST,
        path: env.store.public(&format!("/orders/{}/cancel", order.id)),
        headers: vec![("x-order-token", order.token.clone())],
        body: None,
    }
}

/// Todas as igualdades entre estoque, pedidos, cupom e avisos.
async fn assert_coherent(env: &Env, initial_stock: i64) -> TestResult<()> {
    for (label, query) in [
        (
            "balance equals initial stock plus movements",
            "SELECT count(*) FROM inventory_stock_balances b WHERE b.quantity <> $1 + COALESCE(( \
             SELECT SUM(m.quantity_delta) FROM inventory_stock_movements m \
             WHERE m.variant_id = b.variant_id), 0)",
        ),
        (
            "active reservations equal open and unshipped order items",
            "SELECT count(*) FROM inventory_stock_balances b WHERE $1 >= 0 AND COALESCE(( \
             SELECT SUM(r.quantity) FROM inventory_stock_reservations r \
             WHERE r.variant_id = b.variant_id AND r.released_at IS NULL), 0) <> COALESCE(( \
             SELECT SUM(i.quantity) FROM sales_order_items i \
             JOIN sales_orders o ON o.id = i.order_id WHERE i.variant_id = b.variant_id \
             AND o.fulfillment_status = 'unfulfilled' AND (o.status = 'confirmed' \
             OR (o.status = 'awaiting_payment' AND o.expires_at > now()))), 0)",
        ),
        (
            "coupon uses equal orders still standing",
            "SELECT abs((SELECT count(*) FROM promotions_coupon_redemptions \
             WHERE released_at IS NULL AND $1 >= 0) - (SELECT count(*) FROM sales_orders \
             WHERE coupon_code IS NOT NULL AND status IN ('awaiting_payment', 'confirmed')))",
        ),
        (
            "one placed notice per order and one cancelled notice per cancelled order",
            "SELECT abs((SELECT count(*) FROM admin_notification_events WHERE $1 >= 0) - \
             (SELECT count(*) + count(*) FILTER (WHERE status = 'cancelled') FROM sales_orders))",
        ),
    ] {
        let broken: i64 = sqlx::query_scalar(query)
            .bind(initial_stock)
            .fetch_one(&env.database)
            .await?;
        ensure(broken == 0, format!("{label}: {broken} divergences"))?;
    }
    Ok(())
}

#[tokio::test]
async fn a_failure_at_any_step_of_checkout_leaves_nothing_behind() {
    with_database(async |env| {
        let product = add_product(&env.database, &env.store, "camisa", "10.00", 20).await?;
        create_coupon(env, "UMREAL").await?;
        let consumer = register(&env.app, &env.store, &email("conta")).await?;
        // Um pedido vencido com cupom, que o próximo checkout expira.
        let old = guest_order(env, product, Some("UMREAL")).await?;
        make_due(env, old.id).await?;
        let guest = ready_cart(
            &env.app,
            &env.store,
            &[product],
            None,
            &email("compra"),
            Some("UMREAL"),
        )
        .await?;
        let account = ready_cart(
            &env.app,
            &env.store,
            &[product],
            Some(&consumer),
            "",
            Some("UMREAL"),
        )
        .await?;
        install_faults(&env.database).await?;

        let request = checkout_request(env, &account);
        let (steps, reply) =
            fail_every_step(env, "consumer checkout", &request, StatusCode::CREATED).await?;
        includes(
            "consumer checkout",
            &steps,
            &[
                "sales_orders UPDATE",
                "sales_order_items INSERT",
                "inventory_stock_reservations INSERT",
                "inventory_stock_reservations UPDATE",
                "promotions_coupon_redemptions INSERT",
                "promotions_coupon_redemptions UPDATE",
                "sales_carts UPDATE",
                "customers UPDATE",
                "admin_notification_events INSERT",
            ],
        )?;
        // A mesma chave, depois de todas as falhas, criou um pedido só.
        let replayed = request.send(&env.app).await?;
        ensure(
            replayed.status == StatusCode::OK
                && replayed.body["order"]["id"] == reply.body["order"]["id"],
            format!("replay: {} {}", replayed.status, replayed.text),
        )?;

        let request = checkout_request(env, &guest);
        let (steps, _) =
            fail_every_step(env, "guest checkout", &request, StatusCode::CREATED).await?;
        includes(
            "guest checkout",
            &steps,
            &[
                "sales_order_items INSERT",
                "inventory_stock_reservations INSERT",
                "promotions_coupon_redemptions INSERT",
                "admin_notification_events INSERT",
            ],
        )?;
        ensure(
            count(env, "SELECT count(*) FROM sales_orders").await? == 3,
            "one order per checkout",
        )?;
        assert_coherent(env, 20).await
    })
    .await;
}

#[tokio::test]
async fn a_failure_at_any_step_of_an_order_operation_leaves_the_order_as_it_was() {
    with_database(async |env| {
        let product = add_product(&env.database, &env.store, "camisa", "10.00", 20).await?;
        create_coupon(env, "UMREAL").await?;
        let by_consumer = guest_order(env, product, Some("UMREAL")).await?;
        let by_store = guest_order(env, product, Some("UMREAL")).await?;
        let shipped = guest_order(env, product, None).await?;
        let due = guest_order(env, product, Some("UMREAL")).await?;
        install_faults(&env.database).await?;

        let request = consumer_cancel_request(env, &by_consumer);
        let (steps, _) = fail_every_step(env, "consumer cancel", &request, StatusCode::OK).await?;
        includes(
            "consumer cancel",
            &steps,
            &[
                "sales_orders UPDATE",
                "inventory_stock_reservations UPDATE",
                "promotions_coupon_redemptions UPDATE",
                "admin_notification_events INSERT",
            ],
        )?;

        let request = staff_request(
            env,
            by_store.id,
            "/cancel",
            Some(json!({"reason": "out_of_stock"})),
        );
        let (steps, _) = fail_every_step(env, "store cancel", &request, StatusCode::OK).await?;
        includes(
            "store cancel",
            &steps,
            &[
                "sales_orders UPDATE",
                "inventory_stock_reservations UPDATE",
                "promotions_coupon_redemptions UPDATE",
                "audit_events INSERT",
                "admin_notification_events INSERT",
            ],
        )?;

        let request = staff_request(env, shipped.id, "/confirm", None);
        let (steps, _) = fail_every_step(env, "confirm", &request, StatusCode::OK).await?;
        includes(
            "confirm",
            &steps,
            &[
                "sales_orders UPDATE",
                "inventory_stock_reservations UPDATE",
                "audit_events INSERT",
            ],
        )?;

        let request = staff_request(
            env,
            shipped.id,
            "/shipment",
            Some(json!({"carrier": "Correios", "tracking_code": "AA1"})),
        );
        let (steps, _) = fail_every_step(env, "dispatch", &request, StatusCode::CREATED).await?;
        includes(
            "dispatch",
            &steps,
            &[
                "sales_orders UPDATE",
                "inventory_stock_balances UPDATE",
                "inventory_stock_movements INSERT",
                "inventory_stock_reservations UPDATE",
                "shipping_shipments INSERT",
                "audit_events INSERT",
            ],
        )?;

        let occurred: i64 = count(env, "SELECT floor(extract(epoch FROM now()))::bigint").await?;
        let request = staff_request(
            env,
            shipped.id,
            "/shipment/events",
            Some(json!({"kind": "delivered", "occurred_at": occurred})),
        );
        let (steps, _) =
            fail_every_step(env, "tracking event", &request, StatusCode::CREATED).await?;
        includes(
            "tracking event",
            &steps,
            &[
                "shipping_tracking_events INSERT",
                "sales_orders UPDATE",
                "audit_events INSERT",
            ],
        )?;

        arm(&env.database, 0, false).await?;
        make_due(env, due.id).await?;
        let request = Request {
            method: Method::GET,
            path: env.store.public(&format!("/orders/{}", due.id)),
            headers: vec![("x-order-token", due.token.clone())],
            body: None,
        };
        let (steps, reply) = fail_every_step(env, "expiry", &request, StatusCode::OK).await?;
        includes(
            "expiry",
            &steps,
            &[
                "sales_orders UPDATE",
                "inventory_stock_reservations UPDATE",
                "promotions_coupon_redemptions UPDATE",
            ],
        )?;
        ensure(reply.body["status"] == "expired", reply.text)?;
        assert_coherent(env, 20).await
    })
    .await;
}

/// Envia, "perde" a resposta e reenvia: o reenvio não grava nada de novo.
async fn replay(
    env: &Env,
    operation: &str,
    request: &Request,
    first: StatusCode,
    again: StatusCode,
    ignored: &[&str],
) -> TestResult<()> {
    let reply = request.send(&env.app).await?;
    ensure(
        reply.status == first,
        format!("{operation}: {} {}", reply.status, reply.text),
    )?;
    let before = digest(&env.database).await?;
    let repeated = request.send(&env.app).await?;
    ensure(
        repeated.status == again,
        format!("{operation} replay: {} {}", repeated.status, repeated.text),
    )?;
    let mut written = changed(&before, &digest(&env.database).await?);
    written.retain(|table| !ignored.contains(&table.as_str()));
    ensure(
        written.is_empty(),
        format!("{operation} replay wrote {written:?}"),
    )
}

#[tokio::test]
async fn repeating_an_operation_after_a_lost_response_changes_nothing() {
    with_database(async |env| {
        let product = add_product(&env.database, &env.store, "camisa", "10.00", 20).await?;
        create_coupon(env, "UMREAL").await?;
        let ready = ready_cart(
            &env.app,
            &env.store,
            &[product],
            None,
            &email("compra"),
            Some("UMREAL"),
        )
        .await?;
        let request = checkout_request(env, &ready);
        // O convidado recebe um token novo a cada repetição: só o pedido é regravado.
        replay(
            env,
            "checkout",
            &request,
            StatusCode::CREATED,
            StatusCode::OK,
            &["sales_orders"],
        )
        .await?;
        let by_consumer = guest_order(env, product, Some("UMREAL")).await?;
        let by_store = guest_order(env, product, Some("UMREAL")).await?;
        let shipped = guest_order(env, product, None).await?;

        let request = consumer_cancel_request(env, &by_consumer);
        replay(
            env,
            "consumer cancel",
            &request,
            StatusCode::OK,
            StatusCode::OK,
            &[],
        )
        .await?;
        let request = staff_request(
            env,
            by_store.id,
            "/cancel",
            Some(json!({"reason": "out_of_stock"})),
        );
        replay(
            env,
            "store cancel",
            &request,
            StatusCode::OK,
            StatusCode::OK,
            &[],
        )
        .await?;
        let request = staff_request(env, shipped.id, "/confirm", None);
        replay(
            env,
            "confirm",
            &request,
            StatusCode::OK,
            StatusCode::OK,
            &[],
        )
        .await?;
        let request = staff_request(
            env,
            shipped.id,
            "/shipment",
            Some(json!({"carrier": "Correios", "tracking_code": "AA1"})),
        );
        replay(
            env,
            "dispatch",
            &request,
            StatusCode::CREATED,
            StatusCode::OK,
            &[],
        )
        .await?;
        let occurred = count(env, "SELECT floor(extract(epoch FROM now()))::bigint").await?;
        let request = staff_request(
            env,
            shipped.id,
            "/shipment/events",
            Some(json!({"kind": "delivered", "occurred_at": occurred})),
        );
        replay(
            env,
            "tracking event",
            &request,
            StatusCode::CREATED,
            StatusCode::OK,
            &[],
        )
        .await?;

        ensure(
            count(
                env,
                "SELECT count(*) FROM inventory_stock_movements WHERE reference_id IS NOT NULL",
            )
            .await?
                == 1,
            "one sale movement",
        )?;
        ensure(
            count(env, "SELECT count(*) FROM promotions_coupon_redemptions").await? == 3,
            "one redemption per order with coupon",
        )?;
        assert_coherent(env, 20).await
    })
    .await;
}

#[tokio::test]
async fn simultaneous_order_operations_keep_stock_orders_and_coupons_coherent() {
    with_database(async |env| {
        let stock = 30;
        let shirt = add_product(&env.database, &env.store, "camisa", "10.00", stock).await?;
        let hat = add_product(&env.database, &env.store, "chapeu", "10.00", stock).await?;
        create_coupon(env, "UMREAL").await?;
        let mut requests = Vec::new();
        for index in 0..12 {
            let order = guest_order(env, shirt, (index % 2 == 0).then_some("UMREAL")).await?;
            match index % 4 {
                0 => {
                    requests.push(consumer_cancel_request(env, &order));
                    requests.push(staff_request(env, order.id, "/confirm", None));
                }
                1 => requests.push(staff_request(
                    env,
                    order.id,
                    "/cancel",
                    Some(json!({"reason": "out_of_stock"})),
                )),
                2 => {
                    let request = staff_request(env, order.id, "/confirm", None);
                    let reply = request.send(&env.app).await?;
                    ensure(reply.status == StatusCode::OK, reply.text)?;
                    requests.push(staff_request(
                        env,
                        order.id,
                        "/shipment",
                        Some(json!({"carrier": "Correios", "tracking_code": "AA1"})),
                    ));
                    requests.push(staff_request(
                        env,
                        order.id,
                        "/cancel",
                        Some(json!({"reason": "other", "note": "teste"})),
                    ));
                }
                _ => requests.push(staff_request(env, order.id, "/confirm", None)),
            }
        }
        for product in [shirt, hat] {
            for _ in 0..6 {
                let ready = ready_cart(
                    &env.app,
                    &env.store,
                    &[product],
                    None,
                    &email("compra"),
                    Some("UMREAL"),
                )
                .await?;
                requests.push(checkout_request(env, &ready));
            }
            let mut headers = env.store.staff().to_vec();
            headers.push(("idempotency-key", Uuid::new_v4().to_string()));
            requests.push(Request {
                method: Method::POST,
                path: format!(
                    "/api/v1/admin/inventory/variants/{}/movements",
                    product.variant
                ),
                headers,
                body: Some(json!({"movement_type": "inbound", "quantity": 5, "reason": "other", "note": "teste"})),
            });
        }
        let mut running = tokio::task::JoinSet::new();
        for request in &requests {
            let sending = request.builder(&env.app).send();
            let path = request.path.clone();
            running.spawn(async move {
                let response = sending.await?;
                let status = response.status();
                Ok::<_, reqwest::Error>((path, status, response.text().await?))
            });
        }
        while let Some(reply) = running.join_next().await {
            let (path, status, body) = reply??;
            // Disputas perdem por conflito; nada falha por erro interno ou indisponibilidade.
            ensure(
                status.is_success() || status == StatusCode::CONFLICT,
                format!("{path}: {status} {body}"),
            )?;
        }
        assert_coherent(env, stock).await
    })
    .await;
}
