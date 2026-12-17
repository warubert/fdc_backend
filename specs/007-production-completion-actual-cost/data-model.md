# Data Model — Ciclo 22

Migration nova: `migrations/0028_production_completion_costing.sql`. Convenções da 0026/0027: PK `(tenant_id, id)`, FKs compostas por tenant, `ON DELETE CASCADE` só a partir de `tenants` (e da ordem para os filhos dentro de Production), referências a outros contextos `NO ACTION`, `users` `RESTRICT`, imutabilidade por gatilho, `timestamptz` com `clock_timestamp()`, decimais `NUMERIC` com escala verificada.

## Production

### `production_orders` (alterada)

| Coluna nova | Tipo | Regra |
|---|---|---|
| `completed_by_user_id` | UUID → `users` | par com `completed_at`; obrigatório em `completed`/`closed` |
| `completed_at` | timestamptz | gravado uma vez, em `in_progress → completed` |
| `good_quantity` | INTEGER | peças boas na conclusão; `0 ≤ good_quantity ≤ quantity`; obrigatório em `completed`/`closed`; imutável depois |
| `completion_reason` | TEXT (1–500, sem espaços nas pontas) | obrigatório quando `good_quantity < quantity`; nulo quando igual |
| `closed_by_user_id` | UUID → `users` | par com `closed_at`; obrigatório em `closed` |
| `closed_at` | timestamptz | gravado uma vez, em `completed → closed` |
| `closing_note` | TEXT (1–500) | opcional |

Gatilho `production_orders_guard_update` substituído (copiando o vigente da 0027) para também: gravar os campos de conclusão só em `in_progress → completed` e os de encerramento só em `completed → closed`, e recusar mudança posterior. A tabela de transições não muda.

### `production_outputs` (nova) — entrega de peças boas

| Coluna | Tipo | Regra |
|---|---|---|
| `id`, `tenant_id` | UUID | PK `(tenant_id, id)` |
| `order_id` | UUID | FK `(tenant_id, order_id)` → `production_orders` `CASCADE` |
| `idempotency_key` | UUID | `UNIQUE (tenant_id, idempotency_key)` |
| `variant_id` | UUID | FK `(tenant_id, variant_id)` → `catalog_variants` `NO ACTION` |
| `quantity` | INTEGER | 1..1.000.000 |
| `movement_id` | UUID | FK `(tenant_id, movement_id)` → `inventory_stock_movements` `NO ACTION` |
| `return_movement_id` | UUID | FK idem; par com o estorno |
| `recorded_by_user_id`, `recorded_at` | | autor e instante |
| `reversed_by_user_id`, `reversed_at`, `reversal_reason`, `reversal_idempotency_key` | | estorno único, mesma constraint de pares do Ciclo 21; `UNIQUE (tenant_id, reversal_idempotency_key)` |

Índices: `(tenant_id, order_id, recorded_at, id)`, `(tenant_id, recorded_at)`, `(tenant_id, variant_id, recorded_at)`. Gatilhos `production_entries_guard_update` (estorno único) e `production_guard_delete`.

### `production_scrap_entries` (alterada)

Índice novo `(tenant_id, recorded_at)` para o relatório por período.

### Auditoria

`audit_events_action_check` ampliada (lista vigente da 0027 + `production.output.recorded`, `production.output.reversed`, `production.order.completed`, `production.order.closed`); `audit_events_entity_type_check` + `production_output`.

## Inventory

### `inventory_stock_movements` (alterada)

`reason_key` ampliado (lista vigente + `production_output`, `production_output_reversal`). Nenhuma coluna nova. Esses motivos só nascem pela porta de produção; a rota manual os recusa (`422`).

### Reservas

Sem mudança de esquema: o encerramento usa a liberação existente (`active → released`, motivo, autor, instante).

## Costing

### `costing_actual_costs` (nova) — snapshot do custo real e da variação

| Coluna | Tipo | Regra |
|---|---|---|
| `id`, `tenant_id` | UUID | PK `(tenant_id, id)` |
| `order_id` | UUID | `UNIQUE (tenant_id, order_id)`; sem FK (D5) |
| `order_number` | INTEGER | cópia |
| `variant_id` | UUID | FK → variantes `NO ACTION` |
| `standard_cost_id` | UUID | FK `(tenant_id, variant_id, standard_cost_id)` → `costing_standard_costs` (mesma FK usada por `production_orders`) |
| `planned_quantity`, `good_quantity`, `scrap_quantity` | INTEGER | `good ≤ planned`; `≥ 0` |
| `completed_at`, `closed_at` | timestamptz | cópias |
| `direct_material_cost`, `packaging_cost`, `material_loss_cost`, `labor_cost`, `machine_cost`, `overhead_cost` | NUMERIC(21,6) NULL | `NULL` = indisponível (pendência no componente) |
| `total_cost` | NUMERIC(21,6) NULL | soma dos componentes; `NULL` se algum é `NULL` (CHECK) |
| `unit_cost` | NUMERIC(21,6) NULL | `NULL` com total `NULL` ou `good_quantity = 0` |
| `is_complete` | BOOLEAN | `= (total_cost IS NOT NULL)` (CHECK) |
| `rework_cost` | NUMERIC(21,6) NULL | informação |
| `planned_setup_minutes` | NUMERIC | informação |
| `standard_unit_direct_material_cost`, `standard_unit_packaging_cost`, `standard_unit_labor_cost`, `standard_unit_machine_cost`, `standard_unit_overhead_cost` | NUMERIC(21,6) NOT NULL ≥ 0 | cópia dos componentes do snapshot do padrão congelado (perdas de material têm padrão 0, sem coluna) |
| `standard_unit_total` | NUMERIC(21,6) NOT NULL | `= soma dos cinco componentes unitários` (CHECK) |
| `frozen_by_user_id`, `frozen_at` | | autor e instante do congelamento (= encerramento) |

A variação não é gravada: é derivada pelo domínio (`Variance::compute`) dos valores congelados (componentes reais, `standard_unit_*` e `good_quantity`), de forma determinística; mudanças posteriores de padrão, custo ou taxa não a alteram (decisão D9).

Índices: `(tenant_id, closed_at DESC, id)`, `(tenant_id, variant_id, closed_at)`.

### `costing_actual_cost_lines` (nova)

| Coluna | Tipo | Regra |
|---|---|---|
| `tenant_id`, `actual_cost_id`, `position` | | PK `(tenant_id, actual_cost_id, position)`; FK → `costing_actual_costs` `CASCADE` |
| `component` | TEXT | `direct_material`, `packaging`, `material_loss`, `labor`, `machine`, `overhead` |
| `source_kind` | TEXT | `material_consumption`, `material_loss`, `labor_entry`, `machine_entry` |
| `source_id` | UUID | id do apontamento (sem FK, D5) |
| `material_id` | UUID NULL | FK → `materials` `NO ACTION` (consumo/perda) |
| `movement_id` | UUID NULL | FK → `inventory_material_stock_movements` `NO ACTION` |
| `base_quantity`, `over_planned_quantity` | NUMERIC NULL | consumo/perda |
| `employee_id` / `machine_id` | UUID NULL | FKs → Resources `NO ACTION` |
| `hours` | NUMERIC NULL | tempo |
| `work_date` | DATE NULL | tempo/overhead |
| `rate_id` | UUID NULL | taxa de mão de obra, de máquina ou de overhead usada |
| `rate` | NUMERIC NULL | valor da taxa por hora |
| `is_rework` | BOOLEAN | |
| `value` | NUMERIC(21,6) NULL | `NULL` = indisponível |

### `costing_actual_cost_issues` (nova)

`(tenant_id, actual_cost_id, position)` PK; `code` (`material_without_cost`, `labor_rate_missing`, `machine_rate_missing`, `overhead_rate_missing`), `source_id` (apontamento), `reference_id` (material/centro/máquina, quando houver), `work_date` (taxas).

Gatilhos de imutabilidade (`UPDATE`/`DELETE` recusados) nas três tabelas, como `costing_standard_costs`. Remoção do tenant apaga em cascata (incluir na lista de cascata do tenant, como a 0024 fez).

## Domínio (Rust)

- `src/costing/actual.rs` (novo, puro): `OrderCostFacts` (tipo de entrada), `ActualCostComponent`, `ActualCostLine`, `ActualCostIssue`, `ActualCostResult::compute(...)`, `Variance::compute(...)`; sem `async`, SQLx ou Axum.
- `src/production.rs`: `OutputQuantity` (1..1.000.000), `CompletionReason`, `ClosingNote`, regra `OutputPlan::evaluate(planned, delivered, new) -> {Partial, ReachesPlanned} | ExceedsPlanned`, `ProductionError::{OutputExceedsPlanned, OperationsNotCompleted}`.
- `src/inventory.rs`: `StockMovementReason::{ProductionOutput, ProductionOutputReversal}` com recusa na rota manual.

## Estados

Sem estados novos. Transições usadas: `in_progress → completed` (entrega que atinge o total ou declaração) e `completed → closed` (encerramento). Entregas e estornos só em `in_progress`.
