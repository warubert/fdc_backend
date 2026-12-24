//! Ciclo 22 (ADR-023/ADR-022/ADR-018): entregas de peças boas com entrada de acabado,
//! conclusão, estorno de entrega, custo real, encerramento, variação e relatórios.
//!
//! Submódulo de `production_api` (decisão D11): reutiliza o harness, o fixture e os cadastros
//! do Ciclo 20/21. Mesmo comando: `cargo test --locked --test production_api`.

use super::{
    Actor, Harness, MAIN_MATERIALS, TestResult, assert_no_cost_fields, concurrently_keyed, ensure,
    expect, expect_error, id_of, operation_id, run_with_server, uuid_at,
};
use reqwest::{Method, Response, StatusCode};
use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::{Value, json};
use std::str::FromStr;
use uuid::Uuid;

const OUTPUT_KEYS: [&str; 8] = [
    "id",
    "movement_id",
    "order_id",
    "quantity",
    "recorded_at",
    "recorded_by_user_id",
    "reversal",
    "variant_id",
];

fn dec(text: &str) -> TestResult<Decimal> {
    Ok(Decimal::from_str(text)?)
}

fn decimal_at(body: &Value, pointer: &str) -> TestResult<Decimal> {
    dec(body
        .pointer(pointer)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{pointer} missing: {body}"))?)
}

fn round2(value: Decimal) -> Decimal {
    value.round_dp_with_strategy(2, RoundingStrategy::MidpointNearestEven)
}

fn sorted_keys(body: &Value) -> TestResult<Vec<String>> {
    let mut keys: Vec<String> = body
        .as_object()
        .ok_or_else(|| format!("object expected: {body}"))?
        .keys()
        .cloned()
        .collect();
    keys.sort_unstable();
    Ok(keys)
}

impl Harness {
    /// `POST /orders/{order}/outputs`.
    async fn output(
        &self,
        actor: Actor,
        order: Uuid,
        key: Option<Uuid>,
        quantity: i64,
    ) -> TestResult<Response> {
        self.record_entry(actor, order, "outputs", key, json!({"quantity": quantity}))
            .await
    }

    /// Entrega com chave nova; exige `201`.
    async fn deliver(&self, order: Uuid, quantity: i64) -> TestResult<Value> {
        let response = self
            .output(
                Actor::ProductionManager,
                order,
                Some(Uuid::new_v4()),
                quantity,
            )
            .await?;
        expect(response, StatusCode::CREATED, "output").await
    }

    /// Inicia e conclui todas as operações da ordem.
    async fn complete_operations(&self, order: &Value) -> TestResult<()> {
        let id = id_of(order)?;
        let count = order["operations"]
            .as_array()
            .map(Vec::len)
            .ok_or_else(|| format!("operations missing: {order}"))?;
        for index in 0..count {
            let operation = operation_id(order, index)?;
            for action in ["start", "complete"] {
                let response = self
                    .execute(
                        Actor::ProductionManager,
                        id,
                        &format!("operations/{operation}/{action}"),
                        None,
                    )
                    .await?;
                expect(response, StatusCode::OK, "operation transition").await?;
            }
        }
        Ok(())
    }

    /// Custo padrão unitário total de um snapshot do Costing.
    async fn standard_unit_total(&self, standard: Uuid) -> TestResult<Decimal> {
        Ok(sqlx::query_scalar(
            "SELECT total_cost FROM costing_standard_costs WHERE tenant_id = $1 AND id = $2",
        )
        .bind(self.fixture.tenant_id)
        .bind(standard)
        .fetch_one(&self.database)
        .await?)
    }

    /// Histórico valorizado da variante (mais recente primeiro), pela rota do Inventory.
    async fn variant_entries(&self, variant: Uuid) -> TestResult<Vec<Value>> {
        let response = self
            .send(
                Actor::Owner,
                Method::GET,
                &format!("/api/v1/admin/inventory/variants/{variant}/valuation/entries?limit=100"),
                None,
                None,
            )
            .await?;
        let body = expect(response, StatusCode::OK, "variant valuation entries").await?;
        Ok(body.as_array().cloned().unwrap_or_default())
    }

    /// Saldo de acabado da variante pela rota do Inventory.
    async fn variant_stock(&self, variant: Uuid) -> TestResult<i64> {
        let response = self
            .send(
                Actor::Owner,
                Method::GET,
                &format!("/api/v1/admin/inventory/variants/{variant}/stock"),
                None,
                None,
            )
            .await?;
        let body = expect(response, StatusCode::OK, "variant stock").await?;
        body["quantity"]
            .as_i64()
            .ok_or_else(|| format!("variant stock quantity missing: {body}").into())
    }

    /// Ordem em produção com todas as operações concluídas.
    async fn ready_order(&self, variant: Uuid, quantity: i64) -> TestResult<Value> {
        let order = self.started_order(variant, quantity).await?;
        self.complete_operations(&order).await?;
        self.get_order(id_of(&order)?).await
    }
}

// --- US1: entregas, conclusão e estorno (T010) ---

#[tokio::test]
async fn outputs_enter_finished_goods_at_the_standard_cost_and_complete_the_order() {
    run_with_server(|harness| Box::pin(outputs_flow(harness))).await;
}

async fn outputs_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let unit_total = harness.standard_unit_total(world.standard_m).await?;
    let manager = harness.fixture.user_id(Actor::ProductionManager);

    // Entregas 6 + 4 de uma ordem de 10 com as operações concluídas: duas entradas pelo custo
    // padrão e a ordem concluída pela entrega que atinge o total.
    let order = harness.ready_order(world.variant_m, 10).await?;
    let order_id = id_of(&order)?;
    let first = harness.deliver(order_id, 6).await?;
    ensure(
        sorted_keys(&first)? == OUTPUT_KEYS,
        format!("output keys: {first}"),
    )?;
    ensure(first["reversal"].is_null(), "fresh output has no reversal")?;
    ensure(
        first["variant_id"] == json!(world.variant_m),
        "output variant",
    )?;
    let partial = harness.get_order(order_id).await?;
    ensure(
        partial["status"] == "in_progress" && partial["good_quantity"] == 6,
        format!("partial order: {partial}"),
    )?;
    let second = harness.deliver(order_id, 4).await?;
    let completed = harness.get_order(order_id).await?;
    ensure(
        completed["status"] == "completed"
            && completed["good_quantity"] == 10
            && completed["scrap_quantity"] == 0
            && completed["completion_reason"].is_null()
            && completed["completed_by_user_id"] == json!(manager)
            && completed["completed_at"].is_string()
            && completed["closed_at"].is_null(),
        format!("completed order: {completed}"),
    )?;
    assert_no_cost_fields(&completed)?;
    let entries = harness.variant_entries(world.variant_m).await?;
    let mut values: Vec<Decimal> = Vec::new();
    for entry in entries
        .iter()
        .filter(|entry| entry["movement_reason"] == "production_output")
    {
        values.push(decimal_at(entry, "/value_delta")?);
    }
    let expected = vec![
        round2(Decimal::from(4) * unit_total),
        round2(Decimal::from(6) * unit_total),
    ];
    ensure(
        values == expected,
        format!("finished goods entries {values:?}, expected {expected:?}"),
    )?;
    ensure(
        harness.variant_stock(world.variant_m).await? == 10,
        "finished goods stock is 10",
    )?;
    ensure(
        harness
            .entity_audit("production_output", uuid_at(&second, "/id")?)
            .await?
            == ["production.output.recorded"],
        "output audit",
    )?;
    ensure(
        harness
            .audit_actions(order_id)
            .await?
            .last()
            .map(String::as_str)
            == Some("production.order.completed"),
        "completion audit",
    )?;
    let response = harness
        .output(Actor::ProductionManager, order_id, Some(Uuid::new_v4()), 1)
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "order_not_in_progress",
        "output on a completed order",
    )
    .await?;

    // Lista paginada sem campos de custo.
    let response = harness
        .production(
            Actor::Auditor,
            Method::GET,
            &format!("/orders/{order_id}/outputs?limit=1&offset=0"),
            None,
            None,
        )
        .await?;
    let page = expect(response, StatusCode::OK, "list outputs").await?;
    ensure(
        page["total"] == 2
            && page["limit"] == 1
            && page["offset"] == 0
            && page["items"].as_array().map(Vec::len) == Some(1)
            && page["items"][0]["id"] == first["id"],
        format!("output page: {page}"),
    )?;
    assert_no_cost_fields(&page)?;

    // 6 + 5 de 10 → acima do planejado; o total com operação aberta → operações pendentes.
    let open = harness.started_order(world.variant_m, 10).await?;
    let open_id = id_of(&open)?;
    harness.deliver(open_id, 6).await?;
    let response = harness
        .output(Actor::ProductionManager, open_id, Some(Uuid::new_v4()), 5)
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "output_exceeds_planned",
        "output above the plan",
    )
    .await?;
    let response = harness
        .output(Actor::ProductionManager, open_id, Some(Uuid::new_v4()), 4)
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "operations_not_completed",
        "output reaching the plan with open operations",
    )
    .await?;
    let response = harness
        .output(Actor::ProductionManager, open_id, Some(Uuid::new_v4()), 0)
        .await?;
    expect(response, StatusCode::UNPROCESSABLE_ENTITY, "output of 0").await?;
    let response = harness
        .output(Actor::ProductionManager, open_id, None, 1)
        .await?;
    expect(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "output without key",
    )
    .await?;

    // Declaração: sem motivo → 422; com operações abertas → 409; depois com motivo → concluída.
    let response = harness
        .execute(
            Actor::ProductionManager,
            open_id,
            "complete",
            Some(json!({})),
        )
        .await?;
    expect(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "complete without reason",
    )
    .await?;
    let response = harness
        .execute(
            Actor::ProductionManager,
            open_id,
            "complete",
            Some(json!({"reason": "Faltou malha"})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "operations_not_completed",
        "complete with open operations",
    )
    .await?;
    harness.complete_operations(&open).await?;
    let response = harness
        .execute(
            Actor::Auditor,
            open_id,
            "complete",
            Some(json!({"reason": "Faltou malha"})),
        )
        .await?;
    expect(response, StatusCode::FORBIDDEN, "auditor completes").await?;
    let response = harness
        .execute(
            Actor::ProductionManager,
            open_id,
            "complete",
            Some(json!({"reason": "Faltou malha"})),
        )
        .await?;
    let declared = expect(response, StatusCode::OK, "declare completion").await?;
    ensure(
        declared["status"] == "completed"
            && declared["good_quantity"] == 6
            && declared["completion_reason"] == "Faltou malha",
        format!("declared completion: {declared}"),
    )?;
    let audits = harness.audit_actions(open_id).await?.len();
    let response = harness
        .execute(
            Actor::ProductionManager,
            open_id,
            "complete",
            Some(json!({"reason": "Outro motivo"})),
        )
        .await?;
    let repeated = expect(response, StatusCode::OK, "repeat completion").await?;
    ensure(
        repeated["completion_reason"] == "Faltou malha"
            && harness.audit_actions(open_id).await?.len() == audits,
        "repeated completion writes nothing",
    )?;

    // Declaração de ordem liberada (não iniciada) → ordem fora de produção.
    let planned = harness.planned_order(world.variant_m, 2).await?;
    let planned_id = id_of(&planned)?;
    let response = harness
        .release(Actor::ProductionManager, planned_id)
        .await?;
    expect(response, StatusCode::OK, "release").await?;
    let response = harness
        .execute(
            Actor::ProductionManager,
            planned_id,
            "complete",
            Some(json!({"reason": "Não iniciada"})),
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "order_not_in_progress",
        "complete a released order",
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn outputs_are_reversed_at_the_average_cost_and_archived_variants_still_receive_them() {
    run_with_server(|harness| Box::pin(output_reversal_flow(harness))).await;
}

async fn output_reversal_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let order = harness.started_order(world.variant_m, 10).await?;
    let order_id = id_of(&order)?;
    let output = harness.deliver(order_id, 4).await?;
    let output_id = id_of(&output)?;
    let key = Uuid::new_v4();
    let response = harness
        .reverse(
            Actor::ProductionManager,
            order_id,
            "outputs",
            output_id,
            Some(key),
            "Lançada em duplicidade",
        )
        .await?;
    let reversed = expect(response, StatusCode::CREATED, "reverse output").await?;
    let return_movement = uuid_at(&reversed, "/reversal/return_movement_id")?;
    ensure(
        reversed["reversal"]["reason"] == "Lançada em duplicidade",
        format!("reversal: {reversed}"),
    )?;
    let response = harness
        .reverse(
            Actor::ProductionManager,
            order_id,
            "outputs",
            output_id,
            Some(key),
            "Lançada em duplicidade",
        )
        .await?;
    let replayed = expect(response, StatusCode::CREATED, "replayed reversal").await?;
    ensure(replayed == reversed, "replayed reversal is the original")?;
    ensure(
        harness.entity_audit("production_output", output_id).await?
            == ["production.output.recorded", "production.output.reversed"],
        "reversal audited once, replay not audited",
    )?;
    let entries = harness.variant_entries(world.variant_m).await?;
    let inbound = entries
        .iter()
        .find(|entry| entry["movement_reason"] == "production_output")
        .ok_or("production output entry missing")?;
    let outbound = entries
        .iter()
        .find(|entry| entry["movement_reason"] == "production_output_reversal")
        .ok_or("production output reversal entry missing")?;
    ensure(
        outbound["id"] == json!(return_movement)
            && decimal_at(outbound, "/value_delta")? == -decimal_at(inbound, "/value_delta")?,
        format!("reversal at the average cost: {outbound} vs {inbound}"),
    )?;
    ensure(
        harness.variant_stock(world.variant_m).await? == 0,
        "stock back to zero",
    )?;
    let response = harness
        .reverse(
            Actor::ProductionManager,
            order_id,
            "outputs",
            output_id,
            Some(Uuid::new_v4()),
            "De novo",
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "already_reversed",
        "second reversal",
    )
    .await?;
    ensure(
        harness.get_order(order_id).await?["good_quantity"] == 0,
        "reversed output is not counted",
    )?;

    // Saldo insuficiente: o acabado entregue saiu por outro motivo.
    let output = harness.deliver(order_id, 3).await?;
    let response = harness
        .send(
            Actor::Owner,
            Method::POST,
            &format!(
                "/api/v1/admin/inventory/variants/{}/movements",
                world.variant_m
            ),
            Some(Uuid::new_v4()),
            Some(json!({"movement_type": "outbound", "quantity": 2, "reason": "damage"})),
        )
        .await?;
    expect(response, StatusCode::CREATED, "damage").await?;
    let response = harness
        .reverse(
            Actor::ProductionManager,
            order_id,
            "outputs",
            id_of(&output)?,
            Some(Uuid::new_v4()),
            "Sem saldo",
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "insufficient_stock",
        "reversal without stock",
    )
    .await?;

    // Estorno com a ordem pausada → fora de produção.
    let response = harness
        .execute(
            Actor::ProductionManager,
            order_id,
            "pause",
            Some(json!({"reason": "Parada"})),
        )
        .await?;
    expect(response, StatusCode::OK, "pause").await?;
    let response = harness
        .reverse(
            Actor::ProductionManager,
            order_id,
            "outputs",
            id_of(&output)?,
            Some(Uuid::new_v4()),
            "Pausada",
        )
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "order_not_in_progress",
        "reversal on a paused order",
    )
    .await?;

    // Variante arquivada depois da liberação continua recebendo as entregas da ordem.
    harness.fix_standard(world.variant_g).await?;
    let order_g = harness.started_order(world.variant_g, 2).await?;
    harness
        .command(
            Actor::Owner,
            Method::POST,
            &format!("/api/v1/admin/catalog/variants/{}/archive", world.variant_g),
            json!({}),
        )
        .await?;
    harness.deliver(id_of(&order_g)?, 1).await?;
    Ok(())
}

#[tokio::test]
async fn concurrent_outputs_never_exceed_the_plan_and_a_repeated_key_records_once() {
    run_with_server(|harness| Box::pin(concurrent_outputs_flow(harness))).await;
}

async fn concurrent_outputs_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let order = harness.ready_order(world.variant_m, 10).await?;
    let order_id = id_of(&order)?;
    let path = format!("/orders/{order_id}/outputs");
    let requests = (0..4)
        .map(|_| {
            (
                Method::POST,
                path.clone(),
                Some(Uuid::new_v4()),
                Some(json!({"quantity": 3})),
            )
        })
        .collect();
    let results = concurrently_keyed(harness, Actor::ProductionManager, requests).await?;
    let created = results
        .iter()
        .filter(|(status, _)| *status == StatusCode::CREATED)
        .count();
    let exceeded = results
        .iter()
        .filter(|(status, body)| {
            *status == StatusCode::CONFLICT && body["error"]["code"] == "output_exceeds_planned"
        })
        .count();
    ensure(
        created == 3 && exceeded == 1,
        format!("concurrent outputs: {results:?}"),
    )?;
    ensure(
        harness.get_order(order_id).await?["good_quantity"] == 9,
        "only the outputs that fit were recorded",
    )?;

    let other = harness.started_order(world.variant_m, 10).await?;
    let other_id = id_of(&other)?;
    let key = Uuid::new_v4();
    let path = format!("/orders/{other_id}/outputs");
    let requests = (0..10)
        .map(|_| {
            (
                Method::POST,
                path.clone(),
                Some(key),
                Some(json!({"quantity": 2})),
            )
        })
        .collect();
    let results = concurrently_keyed(harness, Actor::ProductionManager, requests).await?;
    ensure(
        results.iter().all(|(status, body)| {
            *status == StatusCode::CREATED && body["id"] == results[0].1["id"]
        }),
        format!("repeated key: {results:?}"),
    )?;
    let movements: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM inventory_stock_movements \
         WHERE tenant_id = $1 AND reason_key = 'production_output' AND variant_id = $2",
    )
    .bind(harness.fixture.tenant_id)
    .bind(world.variant_m)
    .fetch_one(&harness.database)
    .await?;
    ensure(
        movements == 4,
        format!("finished goods entries: {movements}"),
    )?;
    let response = harness
        .output(Actor::ProductionManager, other_id, Some(key), 3)
        .await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "idempotency_key_reused",
        "same key with another quantity",
    )
    .await?;
    Ok(())
}

// --- US2: custo real provisório (T018) ---

const ACTUAL_COST_KEYS: [&str; 14] = [
    "components",
    "frozen_at",
    "good_quantity",
    "is_complete",
    "is_provisional",
    "issues",
    "lines",
    "order_id",
    "order_number",
    "rework_cost",
    "scrap_quantity",
    "status",
    "unit_cost",
    "variant_id",
];

const ACTUAL_COST_LINE_KEYS: [&str; 15] = [
    "base_quantity",
    "component",
    "employee_id",
    "hours",
    "is_rework",
    "machine_id",
    "material_id",
    "movement_id",
    "over_planned_quantity",
    "rate",
    "rate_id",
    "source_id",
    "source_kind",
    "value",
    "work_date",
];

impl Harness {
    /// `GET /api/v1/admin/costing/production-orders/{order}/{view}` (actual-cost ou variance).
    async fn order_cost(&self, actor: Actor, order: Uuid, view: &str) -> TestResult<Response> {
        self.send(
            actor,
            Method::GET,
            &format!("/api/v1/admin/costing/production-orders/{order}/{view}"),
            None,
            None,
        )
        .await
    }

    /// Custo real lido pelo auditor; exige `200`.
    async fn actual_cost(&self, order: Uuid) -> TestResult<Value> {
        let response = self
            .order_cost(Actor::Auditor, order, "actual-cost")
            .await?;
        expect(response, StatusCode::OK, "actual cost").await
    }

    /// Apontamento com chave nova; exige `201` e devolve o corpo.
    async fn entry(&self, order: Uuid, entries: &str, body: Value) -> TestResult<Value> {
        let response = self
            .record_entry(
                Actor::ProductionManager,
                order,
                entries,
                Some(Uuid::new_v4()),
                body,
            )
            .await?;
        expect(response, StatusCode::CREATED, entries).await
    }

    /// Apontamentos da ordem de custo: devolve (ordem iniciada, colaborador).
    ///
    /// Malha 5 m (100,00) + malha 2 m estornada + saco 3 un (0,54) + perda de malha 1 m
    /// (20,00) + mão de obra no corte 2 h × 25 + máquina na costura 3 h × 6 + overhead
    /// 2 h × 30 + refugo 1 + entrega de 4 peças.
    async fn costed_order(&self, world: &super::World) -> TestResult<(Value, Uuid)> {
        let order = self.started_order(world.variant_m, 10).await?;
        let order_id = id_of(&order)?;
        let corte = operation_id(&order, 0)?;
        let costura = operation_id(&order, 1)?;
        for operation in [corte, costura] {
            let response = self
                .execute(
                    Actor::ProductionManager,
                    order_id,
                    &format!("operations/{operation}/start"),
                    None,
                )
                .await?;
            expect(response, StatusCode::OK, "start operation").await?;
        }
        let fabric = world.materials[0];
        let bag = world.materials[2];
        self.entry(
            order_id,
            "material-consumptions",
            json!({"material_id": fabric, "quantity": "5", "unit_code": "m"}),
        )
        .await?;
        let reversed = self
            .entry(
                order_id,
                "material-consumptions",
                json!({"material_id": fabric, "quantity": "2", "unit_code": "m"}),
            )
            .await?;
        let response = self
            .reverse(
                Actor::ProductionManager,
                order_id,
                "material-consumptions",
                id_of(&reversed)?,
                Some(Uuid::new_v4()),
                "Lançado em dobro",
            )
            .await?;
        expect(response, StatusCode::CREATED, "reverse consumption").await?;
        self.entry(
            order_id,
            "material-consumptions",
            json!({"material_id": bag, "quantity": "3", "unit_code": "unit"}),
        )
        .await?;
        self.entry(
            order_id,
            "material-losses",
            json!({"material_id": fabric, "quantity": "1", "unit_code": "m",
                   "reason": "Rasgo no enfesto"}),
        )
        .await?;
        let (_, employee) = self.employee("Ana").await?;
        let today = self.utc_date(0).await?;
        self.entry(
            order_id,
            "labor-entries",
            json!({"operation_id": corte, "employee_id": employee, "hours": "2",
                   "work_date": today}),
        )
        .await?;
        self.entry(
            order_id,
            "machine-entries",
            json!({"operation_id": costura, "machine_id": world.reta, "hours": "3",
                   "work_date": today}),
        )
        .await?;
        self.entry(
            order_id,
            "scrap-entries",
            json!({"operation_id": costura, "quantity": 1, "reason": "Costura torta"}),
        )
        .await?;
        self.deliver(order_id, 4).await?;
        Ok((self.get_order(order_id).await?, employee))
    }
}

fn component(body: &Value, name: &str) -> TestResult<Option<Decimal>> {
    match body.pointer(&format!("/components/{name}")) {
        Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(dec(text)?)),
        other => Err(format!("component {name}: {other:?}").into()),
    }
}

#[tokio::test]
async fn provisional_actual_cost_is_computed_from_the_entries() {
    run_with_server(|harness| Box::pin(provisional_actual_cost_flow(harness))).await;
}

async fn provisional_actual_cost_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let (order, employee) = harness.costed_order(&world).await?;
    let order_id = id_of(&order)?;
    let cost = harness.actual_cost(order_id).await?;
    ensure(
        sorted_keys(&cost)? == ACTUAL_COST_KEYS,
        format!("actual cost keys: {cost}"),
    )?;
    ensure(
        cost["is_provisional"] == json!(true)
            && cost["is_complete"] == json!(true)
            && cost["frozen_at"].is_null()
            && cost["status"] == "in_progress"
            && cost["good_quantity"] == 4
            && cost["scrap_quantity"] == 1
            && cost["order_id"] == json!(order_id)
            && cost["variant_id"] == json!(world.variant_m)
            && cost["issues"] == json!([]),
        format!("provisional header: {cost}"),
    )?;
    let expected = [
        ("direct_material", "100"),
        ("packaging", "0.54"),
        ("material_loss", "20"),
        ("labor", "50"),
        ("machine", "18"),
        ("overhead", "60"),
        ("total", "248.54"),
    ];
    for (name, value) in expected {
        ensure(
            component(&cost, name)? == Some(dec(value)?),
            format!("{name} = {value}: {cost}"),
        )?;
    }
    ensure(
        decimal_at(&cost, "/unit_cost")? == dec("62.135")?
            && decimal_at(&cost, "/rework_cost")? == Decimal::ZERO,
        format!("unit and rework: {cost}"),
    )?;
    let lines = cost["lines"]
        .as_array()
        .ok_or_else(|| format!("lines: {cost}"))?;
    let line_keys: Vec<&str> = ACTUAL_COST_LINE_KEYS.to_vec();
    ensure(
        lines.len() == 6,
        format!("6 lines (reversed excluded): {cost}"),
    )?;
    for line in lines {
        ensure(
            sorted_keys(line)? == line_keys,
            format!("line keys: {line}"),
        )?;
        if line["source_kind"] == "labor_entry" {
            ensure(
                line["employee_id"] == json!(employee),
                format!("labor line carries only the employee id: {line}"),
            )?;
        }
    }

    // Máquina sem taxa: pendência; componente, total e custo por peça indisponíveis.
    let bare = harness
        .create_reference(
            Actor::Owner,
            "/api/v1/admin/resources/machines",
            json!({"name": "Reta sem taxa", "code": "RETA-02", "work_center_id": world.cost}),
        )
        .await?;
    let today = harness.utc_date(0).await?;
    let costura = operation_id(&order, 1)?;
    let machine = harness
        .entry(
            order_id,
            "machine-entries",
            json!({"operation_id": costura, "machine_id": bare, "hours": "1",
                   "work_date": today}),
        )
        .await?;
    let cost = harness.actual_cost(order_id).await?;
    ensure(
        cost["is_complete"] == json!(false)
            && component(&cost, "machine")?.is_none()
            && component(&cost, "total")?.is_none()
            && cost["unit_cost"].is_null()
            && component(&cost, "labor")? == Some(dec("50")?),
        format!("incomplete: {cost}"),
    )?;
    ensure(
        cost["issues"]
            == json!([{"code": "machine_rate_missing", "source_id": id_of(&machine)?,
                       "reference_id": bare, "work_date": today}]),
        format!("issue: {cost}"),
    )?;

    // Ordem liberada → 409 not_started; sem costing.read → 403; inexistente → 404.
    let planned = harness.planned_order(world.variant_m, 10).await?;
    let released = id_of(&planned)?;
    let response = harness.release(Actor::ProductionManager, released).await?;
    expect(response, StatusCode::OK, "release").await?;
    let response = harness
        .order_cost(Actor::Auditor, released, "actual-cost")
        .await?;
    expect_error(response, StatusCode::CONFLICT, "not_started", "released").await?;
    let response = harness
        .order_cost(Actor::CatalogManager, order_id, "actual-cost")
        .await?;
    expect_error(
        response,
        StatusCode::FORBIDDEN,
        "forbidden",
        "no costing.read",
    )
    .await?;
    let response = harness
        .order_cost(Actor::Auditor, Uuid::new_v4(), "actual-cost")
        .await?;
    expect_error(
        response,
        StatusCode::NOT_FOUND,
        "not_found",
        "missing order",
    )
    .await?;
    Ok(())
}

// --- US3: encerramento (T025) ---

impl Harness {
    /// Inicia (se pendente) e conclui as operações ainda não concluídas da ordem.
    async fn finish_operations(&self, order: Uuid) -> TestResult<()> {
        let current = self.get_order(order).await?;
        let operations = current["operations"]
            .as_array()
            .cloned()
            .ok_or_else(|| format!("operations missing: {current}"))?;
        for operation in operations {
            let id = uuid_at(&operation, "/id")?;
            let actions: &[&str] = match operation["status"].as_str() {
                Some("pending") => &["start", "complete"],
                Some("in_progress") => &["complete"],
                _ => &[],
            };
            for action in actions {
                let response = self
                    .execute(
                        Actor::ProductionManager,
                        order,
                        &format!("operations/{id}/{action}"),
                        None,
                    )
                    .await?;
                expect(response, StatusCode::OK, "operation transition").await?;
            }
        }
        Ok(())
    }

    /// Conclui as operações e declara a conclusão com motivo.
    async fn declare_completion(&self, order: Uuid) -> TestResult<Value> {
        self.finish_operations(order).await?;
        let response = self
            .execute(
                Actor::ProductionManager,
                order,
                "complete",
                Some(json!({"reason": "Faltou malha"})),
            )
            .await?;
        expect(response, StatusCode::OK, "declare completion").await
    }

    async fn close_order(&self, order: Uuid, body: Value) -> TestResult<Response> {
        self.execute(Actor::ProductionManager, order, "close", Some(body))
            .await
    }

    async fn snapshot_count(&self, order: Uuid) -> TestResult<i64> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM costing_actual_costs WHERE tenant_id = $1 AND order_id = $2",
        )
        .bind(self.fixture.tenant_id)
        .bind(order)
        .fetch_one(&self.database)
        .await?)
    }

    async fn variant_movement_count(&self, variant: Uuid) -> TestResult<i64> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM inventory_stock_movements WHERE tenant_id = $1 AND variant_id = $2",
        )
        .bind(self.fixture.tenant_id)
        .bind(variant)
        .fetch_one(&self.database)
        .await?)
    }

    async fn material_movement_count(&self) -> TestResult<i64> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM inventory_material_stock_movements WHERE tenant_id = $1",
        )
        .bind(self.fixture.tenant_id)
        .fetch_one(&self.database)
        .await?)
    }
}

/// Componentes e custos do corpo como decimais, para comparar 6 casas com o provisório.
fn cost_values(body: &Value) -> TestResult<Vec<Option<Decimal>>> {
    let mut values = Vec::new();
    for name in [
        "direct_material",
        "packaging",
        "material_loss",
        "labor",
        "machine",
        "overhead",
        "total",
    ] {
        values.push(component(body, name)?);
    }
    for pointer in ["/unit_cost", "/rework_cost"] {
        values.push(match body.pointer(pointer) {
            Some(Value::String(text)) => Some(dec(text)?),
            _ => None,
        });
    }
    Ok(values)
}

#[tokio::test]
async fn closing_releases_reservations_and_freezes_the_actual_cost() {
    run_with_server(|harness| Box::pin(closing_flow(harness))).await;
}

async fn closing_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let manager = harness.fixture.user_id(Actor::ProductionManager);
    let (order, _) = harness.costed_order(&world).await?;
    let order_id = id_of(&order)?;

    // Em produção → invalid_transition.
    let response = harness.close_order(order_id, json!({})).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "invalid_transition",
        "in progress",
    )
    .await?;
    // Nota inválida → 422 (antes do estado).
    let response = harness
        .close_order(order_id, json!({"note": "x".repeat(501)}))
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "long note",
    )
    .await?;
    // Sem production.manage → 403.
    let response = harness
        .execute(Actor::Auditor, order_id, "close", Some(json!({})))
        .await?;
    expect_error(response, StatusCode::FORBIDDEN, "forbidden", "auditor").await?;

    harness.declare_completion(order_id).await?;
    ensure(
        harness.reservation_count(order_id, "active").await? == 3,
        "remaining reservations before closing",
    )?;
    let provisional = harness.actual_cost(order_id).await?;
    ensure(
        provisional["is_provisional"] == json!(true) && provisional["status"] == "completed",
        format!("provisional before closing: {provisional}"),
    )?;
    let variant_movements = harness.variant_movement_count(world.variant_m).await?;
    let material_movements = harness.material_movement_count().await?;

    let response = harness
        .close_order(order_id, json!({"note": "Lote encerrado"}))
        .await?;
    let closed = expect(response, StatusCode::OK, "close").await?;
    ensure(
        closed["status"] == "closed"
            && closed["closing_note"] == "Lote encerrado"
            && closed["closed_by_user_id"] == json!(manager)
            && closed["closed_at"].is_string()
            && closed["good_quantity"] == 4,
        format!("closed order: {closed}"),
    )?;
    assert_no_cost_fields(&closed)?;
    ensure(
        harness.reservation_count(order_id, "active").await? == 0
            && harness.reservation_count(order_id, "released").await? == 3,
        "reservations released",
    )?;
    ensure(
        harness.variant_movement_count(world.variant_m).await? == variant_movements
            && harness.material_movement_count().await? == material_movements,
        "closing creates no stock movement",
    )?;
    let frozen = harness.actual_cost(order_id).await?;
    ensure(
        frozen["is_provisional"] == json!(false)
            && frozen["is_complete"] == json!(true)
            && frozen["frozen_at"].is_string()
            && frozen["status"] == "closed"
            && frozen["good_quantity"] == 4
            && frozen["scrap_quantity"] == 1
            && frozen["order_number"] == provisional["order_number"]
            && frozen["lines"] == provisional["lines"]
            && frozen["issues"] == provisional["issues"],
        format!("frozen: {frozen}\nprovisional: {provisional}"),
    )?;
    ensure(
        cost_values(&frozen)? == cost_values(&provisional)?,
        format!("frozen values: {frozen}\nprovisional: {provisional}"),
    )?;

    // Repetição: mesma resposta, sem nova auditoria nem novo snapshot.
    let response = harness.close_order(order_id, json!({})).await?;
    let repeated = expect(response, StatusCode::OK, "repeat close").await?;
    ensure(
        repeated["closed_at"] == closed["closed_at"]
            && repeated["closing_note"] == "Lote encerrado",
        format!("repeated close: {repeated}"),
    )?;
    let closed_audits = harness
        .audit_actions(order_id)
        .await?
        .iter()
        .filter(|action| *action == "production.order.closed")
        .count();
    ensure(
        closed_audits == 1,
        format!("closed audits: {closed_audits}"),
    )?;
    ensure(harness.snapshot_count(order_id).await? == 1, "one snapshot")?;

    // Mudanças de custo depois do encerramento não alteram o snapshot (SC-005).
    let tomorrow = harness.utc_date(1).await?;
    harness
        .create_reference(
            Actor::Owner,
            "/api/v1/admin/costing/overhead-rates",
            json!({"hourly_rate": "99", "effective_from": tomorrow}),
        )
        .await?;
    let response = harness
        .order_cost(Actor::Auditor, order_id, "variance")
        .await?;
    let frozen_variance = expect(response, StatusCode::OK, "frozen variance").await?;
    harness.fix_standard(world.variant_m).await?;
    // Nova entrada de malha a 99,00 muda o custo médio do material consumido.
    let response = harness
        .material_movement(world.materials[0], "inbound", "10", "m", Some("99"))
        .await?;
    expect(response, StatusCode::CREATED, "inbound at a new cost").await?;
    ensure(
        harness.actual_cost(order_id).await? == frozen,
        "snapshot is immutable",
    )?;
    let response = harness
        .order_cost(Actor::Auditor, order_id, "variance")
        .await?;
    ensure(
        expect(response, StatusCode::OK, "variance after changes").await? == frozen_variance,
        "frozen variance is immutable",
    )?;

    // Cancelada → invalid_transition.
    let planned = harness.planned_order(world.variant_m, 10).await?;
    let cancelled = id_of(&planned)?;
    let response = harness
        .cancel(Actor::ProductionManager, cancelled, "Pedido desistiu")
        .await?;
    expect(response, StatusCode::OK, "cancel").await?;
    let response = harness.close_order(cancelled, json!({})).await?;
    expect_error(
        response,
        StatusCode::CONFLICT,
        "invalid_transition",
        "cancelled",
    )
    .await?;

    // Dois encerramentos simultâneos de uma ordem com custo incompleto: um snapshot, reservas
    // liberadas uma vez, custo congelado incompleto.
    let other = harness.started_order(world.variant_m, 10).await?;
    let other_id = id_of(&other)?;
    let costura = operation_id(&other, 1)?;
    let response = harness
        .execute(
            Actor::ProductionManager,
            other_id,
            &format!("operations/{costura}/start"),
            None,
        )
        .await?;
    expect(response, StatusCode::OK, "start costura").await?;
    let bare = harness
        .create_reference(
            Actor::Owner,
            "/api/v1/admin/resources/machines",
            json!({"name": "Reta sem taxa", "code": "RETA-03", "work_center_id": world.cost}),
        )
        .await?;
    let today = harness.utc_date(0).await?;
    harness
        .entry(
            other_id,
            "machine-entries",
            json!({"operation_id": costura, "machine_id": bare, "hours": "1",
                   "work_date": today}),
        )
        .await?;
    harness.declare_completion(other_id).await?;
    let path = format!("/orders/{other_id}/close");
    let requests = (0..2)
        .map(|_| (Method::POST, path.clone(), None, Some(json!({}))))
        .collect();
    let results = concurrently_keyed(harness, Actor::ProductionManager, requests).await?;
    ensure(
        results.iter().all(|(status, body)| {
            *status == StatusCode::OK && body["closed_at"] == results[0].1["closed_at"]
        }),
        format!("concurrent closes: {results:?}"),
    )?;
    ensure(
        harness.snapshot_count(other_id).await? == 1
            && harness.reservation_count(other_id, "released").await? == 3,
        "one snapshot and reservations released once",
    )?;
    let incomplete = harness.actual_cost(other_id).await?;
    ensure(
        incomplete["is_provisional"] == json!(false)
            && incomplete["is_complete"] == json!(false)
            && incomplete["unit_cost"].is_null()
            && component(&incomplete, "total")?.is_none()
            && incomplete["issues"][0]["code"] == "machine_rate_missing",
        format!("incomplete frozen: {incomplete}"),
    )?;
    Ok(())
}

// --- US4: variação (T030) ---

const VARIANCE_KEYS: [&str; 11] = [
    "actual",
    "good_quantity",
    "is_provisional",
    "order_id",
    "planned_setup_minutes",
    "rework_cost",
    "standard",
    "standard_cost_id",
    "standard_unit",
    "variance",
    "variance_percent",
];

/// Componentes unitários do padrão congelado (`*_cost` de `costing_standard_costs`).
async fn standard_unit_components(
    harness: &Harness,
    standard: Uuid,
) -> TestResult<Vec<(String, Decimal)>> {
    let row: (Decimal, Decimal, Decimal, Decimal, Decimal, Decimal) = sqlx::query_as(
        "SELECT direct_material_cost, packaging_cost, labor_cost, machine_cost, overhead_cost, \
         total_cost FROM costing_standard_costs WHERE tenant_id = $1 AND id = $2",
    )
    .bind(harness.fixture.tenant_id)
    .bind(standard)
    .fetch_one(&harness.database)
    .await?;
    Ok(vec![
        ("direct_material".to_owned(), row.0),
        ("packaging".to_owned(), row.1),
        ("material_loss".to_owned(), Decimal::ZERO),
        ("labor".to_owned(), row.2),
        ("machine".to_owned(), row.3),
        ("overhead".to_owned(), row.4),
        ("total".to_owned(), row.5),
    ])
}

fn part(body: &Value, group: &str, name: &str) -> TestResult<Option<Decimal>> {
    match body.pointer(&format!("/{group}/{name}")) {
        Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(dec(text)?)),
        other => Err(format!("{group}.{name}: {other:?} in {body}").into()),
    }
}

/// Confere padrão, real, variação e percentual de cada componente contra o cálculo à mão.
fn assert_variance(
    body: &Value,
    unit: &[(String, Decimal)],
    actual_cost: &Value,
    pieces: u32,
) -> TestResult<()> {
    for (name, unit_value) in unit {
        let standard = *unit_value * Decimal::from(pieces);
        let actual = component(actual_cost, name)?;
        ensure(
            part(body, "standard_unit", name)? == Some(*unit_value)
                && part(body, "standard", name)? == Some(standard)
                && part(body, "actual", name)? == actual,
            format!("{name} standard/actual: {body}"),
        )?;
        let variance = actual.map(|actual| actual - standard);
        ensure(
            part(body, "variance", name)? == variance,
            format!("{name} variance: {body}"),
        )?;
        let percent = variance.filter(|_| !standard.is_zero()).map(|variance| {
            (variance / standard * Decimal::ONE_HUNDRED)
                .round_dp_with_strategy(2, RoundingStrategy::MidpointNearestEven)
        });
        ensure(
            part(body, "variance_percent", name)? == percent,
            format!("{name} percent: {body}"),
        )?;
    }
    Ok(())
}

#[tokio::test]
async fn variance_compares_the_frozen_standard_with_the_actual_cost() {
    run_with_server(|harness| Box::pin(variance_flow(harness))).await;
}

async fn variance_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let unit = standard_unit_components(harness, world.standard_m).await?;
    let (order, _) = harness.costed_order(&world).await?;
    let order_id = id_of(&order)?;

    let response = harness
        .order_cost(Actor::Auditor, order_id, "variance")
        .await?;
    let provisional = expect(response, StatusCode::OK, "provisional variance").await?;
    ensure(
        sorted_keys(&provisional)? == VARIANCE_KEYS,
        format!("variance keys: {provisional}"),
    )?;
    ensure(
        provisional["is_provisional"] == json!(true)
            && provisional["good_quantity"] == 4
            && provisional["order_id"] == json!(order_id)
            && provisional["standard_cost_id"] == json!(world.standard_m)
            && decimal_at(&provisional, "/planned_setup_minutes")? == dec("45")?
            && decimal_at(&provisional, "/rework_cost")? == Decimal::ZERO
            && part(&provisional, "variance_percent", "material_loss")?.is_none(),
        format!("provisional variance: {provisional}"),
    )?;
    let actual = harness.actual_cost(order_id).await?;
    assert_variance(&provisional, &unit, &actual, 4)?;

    harness.declare_completion(order_id).await?;
    let response = harness.close_order(order_id, json!({})).await?;
    expect(response, StatusCode::OK, "close").await?;
    let response = harness
        .order_cost(Actor::Auditor, order_id, "variance")
        .await?;
    let frozen = expect(response, StatusCode::OK, "frozen variance").await?;
    ensure(
        frozen["is_provisional"] == json!(false)
            && frozen["standard_cost_id"] == json!(world.standard_m),
        format!("frozen variance: {frozen}"),
    )?;
    assert_variance(&frozen, &unit, &actual, 4)?;

    // Novo custo padrão depois do encerramento: a variação continua no padrão congelado.
    let newer = harness.fix_standard(world.variant_m).await?;
    ensure(newer != world.standard_m, "a new standard was fixed")?;
    let response = harness
        .order_cost(Actor::Auditor, order_id, "variance")
        .await?;
    ensure(
        expect(response, StatusCode::OK, "variance after new standard").await? == frozen,
        "variance keeps the frozen standard",
    )?;

    // Sem costing.read → 403; ordem liberada → 409 not_started.
    let response = harness
        .order_cost(Actor::CatalogManager, order_id, "variance")
        .await?;
    expect_error(
        response,
        StatusCode::FORBIDDEN,
        "forbidden",
        "no costing.read",
    )
    .await?;
    let planned = harness.planned_order(world.variant_m, 10).await?;
    let released = id_of(&planned)?;
    let response = harness.release(Actor::ProductionManager, released).await?;
    expect(response, StatusCode::OK, "release").await?;
    let response = harness
        .order_cost(Actor::Auditor, released, "variance")
        .await?;
    expect_error(response, StatusCode::CONFLICT, "not_started", "released").await?;
    Ok(())
}

// --- US5: relatórios (T035) ---

const ORDER_REPORT_KEYS: [&str; 14] = [
    "actual_total",
    "closed_at",
    "good_quantity",
    "is_complete",
    "order_id",
    "order_number",
    "product_id",
    "product_name",
    "scrap_quantity",
    "sku",
    "standard_total",
    "unit_cost",
    "variance_total",
    "variant_id",
];

const VARIANT_REPORT_KEYS: [&str; 11] = [
    "actual_total",
    "average_unit_cost",
    "current_standard_unit_cost",
    "good_quantity",
    "incomplete_orders",
    "orders",
    "product_id",
    "product_name",
    "sku",
    "variance_total",
    "variant_id",
];

impl Harness {
    async fn report(&self, actor: Actor, path: &str) -> TestResult<Response> {
        self.send(actor, Method::GET, path, None, None).await
    }

    async fn report_ok(&self, path: &str) -> TestResult<Value> {
        let response = self.report(Actor::Auditor, path).await?;
        expect(response, StatusCode::OK, path).await
    }

    /// Ordem encerrada com máquina sem taxa (custo incompleto) e zero peças.
    async fn incomplete_closed_order(&self, world: &super::World, code: &str) -> TestResult<Uuid> {
        let order = self.started_order(world.variant_m, 10).await?;
        let order_id = id_of(&order)?;
        let costura = operation_id(&order, 1)?;
        let response = self
            .execute(
                Actor::ProductionManager,
                order_id,
                &format!("operations/{costura}/start"),
                None,
            )
            .await?;
        expect(response, StatusCode::OK, "start costura").await?;
        let bare = self
            .create_reference(
                Actor::Owner,
                "/api/v1/admin/resources/machines",
                json!({"name": format!("Sem taxa {code}"), "code": code,
                       "work_center_id": world.cost}),
            )
            .await?;
        let today = self.utc_date(0).await?;
        self.entry(
            order_id,
            "machine-entries",
            json!({"operation_id": costura, "machine_id": bare, "hours": "1",
                   "work_date": today}),
        )
        .await?;
        self.declare_completion(order_id).await?;
        let response = self.close_order(order_id, json!({})).await?;
        expect(response, StatusCode::OK, "close incomplete").await?;
        Ok(order_id)
    }
}

fn items(body: &Value) -> TestResult<Vec<Value>> {
    body["items"]
        .as_array()
        .cloned()
        .ok_or_else(|| format!("items missing: {body}").into())
}

#[tokio::test]
async fn reports_summarize_closed_orders_and_daily_output() {
    run_with_server(|harness| Box::pin(reports_flow(harness))).await;
}

async fn reports_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let unit_total = harness.standard_unit_total(world.standard_m).await?;
    let (order, _) = harness.costed_order(&world).await?;
    let order_id = id_of(&order)?;
    harness.declare_completion(order_id).await?;
    let response = harness.close_order(order_id, json!({})).await?;
    expect(response, StatusCode::OK, "close").await?;
    let incomplete = harness.incomplete_closed_order(&world, "RETA-09").await?;
    let today = harness.utc_date(0).await?;
    let period = format!("closed_from={today}&closed_to={today}");
    // Produto arquivado depois do encerramento continua identificado nas linhas (ADR-025).
    harness
        .command(
            Actor::Owner,
            Method::POST,
            &format!("/api/v1/admin/catalog/products/{}/archive", world.product),
            json!({}),
        )
        .await?;
    let path = format!("/api/v1/admin/catalog/products/{}/variants", world.product);
    let response = harness
        .send(Actor::Owner, Method::GET, &path, None, None)
        .await?;
    let variants = expect(response, StatusCode::OK, &path).await?;
    let sku = variants
        .as_array()
        .and_then(|variants| {
            variants
                .iter()
                .find(|variant| variant["id"] == json!(world.variant_m))
        })
        .map(|variant| variant["sku"].clone())
        .ok_or_else(|| format!("variant M must be listed: {variants}"))?;
    let identity = json!({"sku": sku, "product_id": world.product,
                          "product_name": "Camiseta básica"});
    let identified = |row: &Value| {
        ["sku", "product_id", "product_name"]
            .iter()
            .all(|key| row[*key] == identity[*key])
    };

    // Por ordem: encerramento mais recente primeiro.
    let body = harness
        .report_ok(&format!(
            "/api/v1/admin/costing/reports/production-orders?{period}"
        ))
        .await?;
    let rows = items(&body)?;
    ensure(
        body["total"] == 2 && body["limit"] == 50 && body["offset"] == 0 && rows.len() == 2,
        format!("order report: {body}"),
    )?;
    for row in &rows {
        ensure(
            sorted_keys(row)? == ORDER_REPORT_KEYS,
            format!("order row keys: {row}"),
        )?;
        ensure(identified(row), format!("order row identity: {row}"))?;
    }
    let (newest, oldest) = (&rows[0], &rows[1]);
    let standard_total = unit_total * Decimal::from(4);
    ensure(
        newest["order_id"] == json!(incomplete)
            && newest["is_complete"] == json!(false)
            && newest["actual_total"].is_null()
            && newest["unit_cost"].is_null()
            && newest["variance_total"].is_null()
            && newest["good_quantity"] == 0
            && decimal_at(newest, "/standard_total")? == Decimal::ZERO,
        format!("incomplete row: {newest}"),
    )?;
    ensure(
        oldest["order_id"] == json!(order_id)
            && oldest["is_complete"] == json!(true)
            && oldest["good_quantity"] == 4
            && oldest["scrap_quantity"] == 1
            && decimal_at(oldest, "/actual_total")? == dec("248.54")?
            && decimal_at(oldest, "/unit_cost")? == dec("62.135")?
            && decimal_at(oldest, "/standard_total")? == standard_total
            && decimal_at(oldest, "/variance_total")? == dec("248.54")? - standard_total,
        format!("complete row: {oldest}"),
    )?;
    let filtered = harness
        .report_ok(&format!(
            "/api/v1/admin/costing/reports/production-orders?{period}&variant_id={}&limit=1",
            world.variant_g
        ))
        .await?;
    ensure(
        filtered["total"] == 0 && items(&filtered)?.is_empty(),
        format!("variant filter: {filtered}"),
    )?;
    let paged = harness
        .report_ok(&format!(
            "/api/v1/admin/costing/reports/production-orders?{period}&limit=1&offset=1"
        ))
        .await?;
    ensure(
        paged["total"] == 2
            && items(&paged)?.len() == 1
            && items(&paged)?[0]["order_id"] == json!(order_id),
        format!("paged: {paged}"),
    )?;

    // Por variante: incompletas contadas à parte e fora das médias.
    let body = harness
        .report_ok(&format!("/api/v1/admin/costing/reports/variants?{period}"))
        .await?;
    let rows = items(&body)?;
    ensure(
        body["total"] == 1 && rows.len() == 1,
        format!("variant report: {body}"),
    )?;
    let row = &rows[0];
    ensure(
        sorted_keys(row)? == VARIANT_REPORT_KEYS,
        format!("variant keys: {row}"),
    )?;
    ensure(identified(row), format!("variant row identity: {row}"))?;
    ensure(
        row["variant_id"] == json!(world.variant_m)
            && row["orders"] == 2
            && row["incomplete_orders"] == 1
            && row["good_quantity"] == 4
            && decimal_at(row, "/actual_total")? == dec("248.54")?
            && decimal_at(row, "/average_unit_cost")? == dec("62.135")?
            && decimal_at(row, "/current_standard_unit_cost")? == unit_total
            && decimal_at(row, "/variance_total")? == dec("248.54")? - standard_total,
        format!("variant row: {row}"),
    )?;

    // Produção por dia e variante: 4 peças boas e 1 refugo hoje.
    let body = harness
        .report_ok(&format!(
            "/api/v1/admin/production/reports/output?from={today}&to={today}"
        ))
        .await?;
    ensure(
        body["total"] == 1
            && body["items"]
                == json!([{"day": today, "variant_id": world.variant_m,
                           "sku": identity["sku"], "product_id": world.product,
                           "product_name": "Camiseta básica",
                           "good_quantity": 4, "scrap_quantity": 1}]),
        format!("output report: {body}"),
    )?;
    assert_no_cost_fields(&body)?;

    // Validação, permissões e estoque valorizado.
    for path in [
        "/api/v1/admin/costing/reports/production-orders?closed_from=2024-12-31&closed_to=2026-01-01",
        "/api/v1/admin/costing/reports/variants?closed_from=2026-02-01&closed_to=2026-01-01",
        "/api/v1/admin/costing/reports/variants?closed_to=2026-01-01",
        "/api/v1/admin/production/reports/output?from=2024-12-31&to=2026-01-01",
        "/api/v1/admin/production/reports/output?from=2026-01-01&to=2026-01-31&limit=101",
    ] {
        let response = harness.report(Actor::Auditor, path).await?;
        expect_error(
            response,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            path,
        )
        .await?;
    }
    for path in [
        format!("/api/v1/admin/costing/reports/production-orders?{period}"),
        format!("/api/v1/admin/costing/reports/variants?{period}"),
        format!("/api/v1/admin/production/reports/output?from={today}&to={today}"),
    ] {
        let response = harness.report(Actor::CatalogManager, &path).await?;
        expect_error(response, StatusCode::FORBIDDEN, "forbidden", &path).await?;
    }
    let response = harness
        .report(
            Actor::Auditor,
            &format!("/api/v1/admin/costing/reports/variants?closed_from=x&closed_to={today}"),
        )
        .await?;
    expect_error(
        response,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation_error",
        "bad date",
    )
    .await?;
    let response = harness
        .report(Actor::Owner, "/api/v1/admin/inventory/valuation?limit=100")
        .await?;
    let valuation = expect(response, StatusCode::OK, "inventory valuation").await?;
    let finished = items(&valuation)?
        .into_iter()
        .find(|row| row["item_id"] == json!(world.variant_m))
        .ok_or_else(|| format!("valuation lists the finished goods: {valuation}"))?;
    ensure(
        identified(&finished)
            && finished["material_name"].is_null()
            && finished["base_unit"].is_null(),
        format!("valuation variant identity: {finished}"),
    )?;
    let material = items(&valuation)?
        .into_iter()
        .find(|row| row["item_id"] == json!(world.materials[0]))
        .ok_or_else(|| format!("valuation lists the materials: {valuation}"))?;
    ensure(
        material["material_name"] == MAIN_MATERIALS[0].name
            && material["base_unit"] == MAIN_MATERIALS[0].base_unit
            && material["sku"].is_null()
            && material["product_id"].is_null()
            && material["product_name"].is_null(),
        format!("valuation material identity: {material}"),
    )?;
    Ok(())
}

// --- US6: matriz cross-tenant das rotas novas (T038) ---

/// Rotas novas com ordem/entrega no caminho: (método, caminho, exige chave, corpo).
fn completion_routes(order: Uuid, entry: Uuid) -> Vec<(Method, String, bool, Option<Value>)> {
    let production = "/api/v1/admin/production";
    let costing = "/api/v1/admin/costing/production-orders";
    vec![
        (
            Method::POST,
            format!("{production}/orders/{order}/outputs"),
            true,
            Some(json!({"quantity": 1})),
        ),
        (
            Method::GET,
            format!("{production}/orders/{order}/outputs"),
            false,
            None,
        ),
        (
            Method::POST,
            format!("{production}/orders/{order}/outputs/{entry}/reverse"),
            true,
            Some(json!({"reason": "Erro"})),
        ),
        (
            Method::POST,
            format!("{production}/orders/{order}/complete"),
            false,
            Some(json!({"reason": "Faltou"})),
        ),
        (
            Method::POST,
            format!("{production}/orders/{order}/close"),
            false,
            Some(json!({})),
        ),
        (
            Method::GET,
            format!("{costing}/{order}/actual-cost"),
            false,
            None,
        ),
        (
            Method::GET,
            format!("{costing}/{order}/variance"),
            false,
            None,
        ),
    ]
}

#[tokio::test]
async fn other_tenants_cannot_reach_outputs_costs_or_reports() {
    run_with_server(|harness| Box::pin(completion_tenant_flow(harness))).await;
}

async fn completion_tenant_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let (order, _) = harness.costed_order(&world).await?;
    let order_id = id_of(&order)?;
    let entry = harness.deliver(order_id, 1).await?;
    let entry_id = id_of(&entry)?;
    let open = harness.started_order(world.variant_m, 10).await?;
    let open_id = id_of(&open)?;
    harness.declare_completion(order_id).await?;
    let response = harness.close_order(order_id, json!({})).await?;
    expect(response, StatusCode::OK, "close").await?;
    let today = harness.utc_date(0).await?;

    // A ordem encerrada e uma ordem em produção de A respondem como inexistentes para B.
    for target in [order_id, open_id] {
        let foreign = completion_routes(target, entry_id);
        let missing = completion_routes(Uuid::new_v4(), Uuid::new_v4());
        for ((method, path, keyed, body), (_, missing_path, _, missing_body)) in
            foreign.into_iter().zip(missing)
        {
            let key = keyed.then(Uuid::new_v4);
            let response = harness
                .send(Actor::ForeignOwner, method.clone(), &path, key, body)
                .await?;
            let foreign_body = expect(response, StatusCode::NOT_FOUND, &path).await?;
            let response = harness
                .send(
                    Actor::ForeignOwner,
                    method,
                    &missing_path,
                    keyed.then(Uuid::new_v4),
                    missing_body,
                )
                .await?;
            let missing_body = expect(response, StatusCode::NOT_FOUND, &missing_path).await?;
            ensure(
                foreign_body == missing_body,
                format!("{path}: {foreign_body} differs from {missing_body}"),
            )?;
        }
    }

    // Relatórios de B não trazem dados de A.
    for path in [
        format!(
            "/api/v1/admin/costing/reports/production-orders?closed_from={today}&closed_to={today}"
        ),
        format!("/api/v1/admin/costing/reports/variants?closed_from={today}&closed_to={today}"),
        format!("/api/v1/admin/production/reports/output?from={today}&to={today}"),
    ] {
        let response = harness.report(Actor::ForeignOwner, &path).await?;
        let body = expect(response, StatusCode::OK, &path).await?;
        ensure(
            body["total"] == 0 && items(&body)?.is_empty(),
            format!("{path}: {body}"),
        )?;
    }

    // Nada mudou em A.
    ensure(
        harness.actual_cost(order_id).await?["is_provisional"] == json!(false)
            && harness.get_order(open_id).await?["status"] == "in_progress"
            && harness.get_order(order_id).await?["good_quantity"] == 5,
        "tenant A unchanged",
    )?;
    Ok(())
}

// --- US6: fluxo ponta a ponta numa loja nova (T039, FR-031, SC-007) ---

#[tokio::test]
async fn purchase_to_actual_cost_flow_matches_the_hand_calculation() {
    run_with_server(|harness| Box::pin(end_to_end_flow(harness))).await;
}

async fn end_to_end_flow(harness: &Harness) -> TestResult<()> {
    let owner = Actor::Owner;
    let product = harness
        .create_reference(
            owner,
            "/api/v1/admin/catalog/products",
            json!({"name": "Bata de linho"}),
        )
        .await?;
    let variant = harness
        .create_reference(
            owner,
            &format!("/api/v1/admin/catalog/products/{product}/variants"),
            super::variant_body("BATA-U", "U"),
        )
        .await?;
    let category = harness
        .create_reference(
            owner,
            "/api/v1/admin/materials/categories",
            json!({"name": "Linho e aviamentos"}),
        )
        .await?;
    let linen = harness
        .create_reference(
            owner,
            "/api/v1/admin/materials",
            json!({"name": "Linho cru", "category_id": category, "base_unit": "m"}),
        )
        .await?;
    let label = harness
        .create_reference(
            owner,
            "/api/v1/admin/materials",
            json!({"name": "Etiqueta", "category_id": category, "base_unit": "unit"}),
        )
        .await?;

    // Compra e recebimento: linho 40 m a 15,00 e etiqueta 100 a 0,50 (custo de aquisição).
    let supplier = harness
        .create_reference(
            owner,
            "/api/v1/admin/procurement/suppliers",
            json!({"name": "Tecelagem"}),
        )
        .await?;
    let response = harness
        .send(
            owner,
            Method::POST,
            "/api/v1/admin/procurement/orders",
            None,
            Some(json!({"supplier_id": supplier, "freight": "0.00", "discount": "0.00",
                        "additional_costs": "0.00", "items": [
                {"material_id": linen, "quantity": "40", "unit_code": "m", "unit_cost": "15.00"},
                {"material_id": label, "quantity": "100", "unit_code": "unit", "unit_cost": "0.50"}
            ]})),
        )
        .await?;
    let purchase = expect(response, StatusCode::CREATED, "purchase order").await?;
    let purchase_id = id_of(&purchase)?;
    let response = harness
        .send(
            owner,
            Method::POST,
            &format!("/api/v1/admin/procurement/orders/{purchase_id}/approve"),
            None,
            None,
        )
        .await?;
    expect(response, StatusCode::OK, "approve purchase").await?;
    let response = harness
        .send(
            owner,
            Method::POST,
            &format!("/api/v1/admin/procurement/orders/{purchase_id}/receipts"),
            Some(Uuid::new_v4()),
            Some(json!({"items": [
                {"purchase_order_item_id": uuid_at(&purchase, "/items/0/id")?, "quantity": "40"},
                {"purchase_order_item_id": uuid_at(&purchase, "/items/1/id")?, "quantity": "100"}
            ]})),
        )
        .await?;
    expect(response, StatusCode::CREATED, "receipt").await?;

    // Recursos e taxas: mão de obra 20/h, máquina 2 + 1 + 1 = 4/h, overhead 10/h.
    let center = harness
        .create_reference(
            owner,
            "/api/v1/admin/resources/work-centers",
            json!({"name": "Ateliê", "code": "ATEL"}),
        )
        .await?;
    harness.labor_rate(center, "20").await?;
    let machine = harness
        .create_reference(
            owner,
            "/api/v1/admin/resources/machines",
            json!({"name": "Overloque", "code": "OVL-01", "work_center_id": center}),
        )
        .await?;
    harness
        .create_reference(
            owner,
            &format!("/api/v1/admin/resources/machines/{machine}/rates"),
            json!({"depreciation_per_hour": "2", "energy_per_hour": "1",
                   "maintenance_per_hour": "1", "effective_from": "2020-01-01"}),
        )
        .await?;
    harness
        .create_reference(
            owner,
            "/api/v1/admin/costing/overhead-rates",
            json!({"hourly_rate": "10", "effective_from": "2020-01-01"}),
        )
        .await?;

    // Ficha aprovada e custo padrão.
    harness
        .approved_version(
            variant,
            vec![
                super::item(linen, "direct_material", "2", "m", "0"),
                super::item(label, "packaging", "1", "unit", "0"),
            ],
            vec![super::operation(
                10,
                "Montagem",
                center,
                Some(machine),
                "10",
                "6",
            )],
        )
        .await?;
    let standard = harness.fix_standard(variant).await?;
    let unit = standard_unit_components(harness, standard).await?;

    // Ordem de 5 peças: planejar, liberar (reserva 10 m e 5 etiquetas) e iniciar.
    let order = harness.started_order(variant, 5).await?;
    let order_id = id_of(&order)?;
    let operation = operation_id(&order, 0)?;
    let response = harness
        .execute(
            Actor::ProductionManager,
            order_id,
            &format!("operations/{operation}/start"),
            None,
        )
        .await?;
    expect(response, StatusCode::OK, "start operation").await?;
    let (_, employee) = harness.employee("Rita").await?;
    let today = harness.utc_date(0).await?;
    harness
        .entry(
            order_id,
            "material-consumptions",
            json!({"material_id": linen, "quantity": "10", "unit_code": "m"}),
        )
        .await?;
    harness
        .entry(
            order_id,
            "material-consumptions",
            json!({"material_id": label, "quantity": "5", "unit_code": "unit"}),
        )
        .await?;
    harness
        .entry(
            order_id,
            "material-losses",
            json!({"material_id": linen, "quantity": "1", "unit_code": "m",
                   "reason": "Falha no tecido"}),
        )
        .await?;
    harness
        .entry(
            order_id,
            "labor-entries",
            json!({"operation_id": operation, "employee_id": employee, "hours": "3",
                   "work_date": today}),
        )
        .await?;
    harness
        .entry(
            order_id,
            "machine-entries",
            json!({"operation_id": operation, "machine_id": machine, "hours": "2",
                   "work_date": today}),
        )
        .await?;
    harness
        .entry(
            order_id,
            "scrap-entries",
            json!({"operation_id": operation, "quantity": 1, "reason": "Mancha"}),
        )
        .await?;
    let response = harness
        .execute(
            Actor::ProductionManager,
            order_id,
            &format!("operations/{operation}/complete"),
            None,
        )
        .await?;
    expect(response, StatusCode::OK, "complete operation").await?;

    // Entrega das 5 peças conclui a ordem; encerramento congela o custo.
    harness.deliver(order_id, 5).await?;
    let completed = harness.get_order(order_id).await?;
    ensure(
        completed["status"] == "completed" && completed["good_quantity"] == 5,
        format!("completed: {completed}"),
    )?;
    let response = harness
        .close_order(order_id, json!({"note": "Lote fechado"}))
        .await?;
    let closed = expect(response, StatusCode::OK, "close").await?;
    assert_no_cost_fields(&closed)?;
    assert_no_cost_fields(&harness.get_order(order_id).await?)?;

    // Custo real à mão: linho 10 × 15 = 150; etiqueta 5 × 0,50 = 2,50; perda 15; mão de obra
    // 3 × 20 = 60; máquina 2 × 4 = 8; overhead 3 × 10 = 30; total 265,50; por peça 53,10.
    let cost = harness.actual_cost(order_id).await?;
    for (name, value) in [
        ("direct_material", "150"),
        ("packaging", "2.5"),
        ("material_loss", "15"),
        ("labor", "60"),
        ("machine", "8"),
        ("overhead", "30"),
        ("total", "265.5"),
    ] {
        ensure(
            component(&cost, name)? == Some(dec(value)?),
            format!("{name} = {value}: {cost}"),
        )?;
    }
    ensure(
        cost["is_provisional"] == json!(false)
            && cost["is_complete"] == json!(true)
            && decimal_at(&cost, "/unit_cost")? == dec("53.1")?
            && cost["scrap_quantity"] == 1,
        format!("actual cost: {cost}"),
    )?;
    let response = harness
        .order_cost(Actor::Auditor, order_id, "variance")
        .await?;
    let variance = expect(response, StatusCode::OK, "variance").await?;
    assert_variance(&variance, &unit, &cost, 5)?;

    // Saldos: linho 40 − 10 − 1 = 29; etiqueta 95; acabado 5; nenhuma reserva ativa.
    ensure(
        dec(&harness.material_stock(linen).await?)? == dec("29")?
            && dec(&harness.material_stock(label).await?)? == dec("95")?,
        "material balances",
    )?;
    ensure(
        harness.variant_stock(variant).await? == 5,
        "finished goods balance",
    )?;
    ensure(
        harness.reservation_count(order_id, "active").await? == 0,
        "no active reservation",
    )?;
    Ok(())
}

#[tokio::test]
async fn invalid_output_quantities_are_rejected_without_stock_entries() {
    run_with_server(|harness| Box::pin(invalid_output_flow(harness))).await;
}

async fn invalid_output_flow(harness: &Harness) -> TestResult<()> {
    let world = harness.world().await?;
    let order = harness.ready_order(world.variant_m, 10).await?;
    let order_id = id_of(&order)?;
    let movements = harness.variant_movement_count(world.variant_m).await?;
    for body in [
        json!({"quantity": 0}),
        json!({"quantity": -1}),
        json!({"quantity": 1.5}),
        json!({"quantity": 1_000_001}),
        json!({"quantity": "2"}),
        json!({"quantity": 2, "extra": true}),
    ] {
        let response = harness
            .record_entry(
                Actor::ProductionManager,
                order_id,
                "outputs",
                Some(Uuid::new_v4()),
                body.clone(),
            )
            .await?;
        expect_error(
            response,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            "invalid output",
        )
        .await
        .map_err(|error| format!("{body}: {error}"))?;
    }
    ensure(
        harness.variant_movement_count(world.variant_m).await? == movements
            && harness.get_order(order_id).await?["good_quantity"] == 0,
        "no output recorded",
    )?;
    Ok(())
}
