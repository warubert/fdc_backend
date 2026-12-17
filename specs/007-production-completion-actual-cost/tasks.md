---
description: "Task list — Ciclo 22: conclusão, custo real e fechamento do escopo industrial"
---

# Tasks: Conclusão da produção, custo real e fechamento do escopo industrial

**Input**: Design documents from `/specs/007-production-completion-actual-cost/`

**Prerequisites**: [plan.md](plan.md), [spec.md](spec.md), [research.md](research.md), [data-model.md](data-model.md), [contracts/production-completion.yaml](contracts/production-completion.yaml), [quickstart.md](quickstart.md), [decisoes-autonomas.md](decisoes-autonomas.md)

**Tests**: obrigatórios. O projeto exige TDD Red-Green-Refactor (AGENTS.md, constituição III): toda tarefa de teste vem antes da implementação correspondente e deve ser executada e **falhar pelo motivo esperado** antes da implementação. Testes ficam em `tests/` (unitários em `tests/unit/` espelhando `src/`, ligados por `#[cfg(test)] #[path = "..."] mod tests;`; integração em `tests/integration/`), nunca inline em `src/`.

**Organization**: tarefas agrupadas por user story do spec; citações de campo no formato `data-model.md` → `Entidade.campo`.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: pode rodar em paralelo (arquivos diferentes, sem dependência pendente)
- **[Story]**: user story do spec (US1..US6)

---

## Phase 1: Setup

**Purpose**: confirmar a base antes de alterar código.

- [X] T001 Confirmar a base: PostgreSQL do `compose.yaml` ativo, `TEST_DATABASE_URL` apontando para a base dedicada `fdc_backend_test` (README), `cargo test --locked` verde na branch `feat/parte-1-ciclo-22-conclusao-custo-real` antes de qualquer mudança; registrar o resultado no relatório

---

## Phase 2: Foundational (Blocking Prerequisites)

**Purpose**: esquema, tipos e portas que todas as histórias usam.

**⚠️ CRITICAL**: nenhuma história começa antes desta fase.

### Testes (escrever primeiro, ver falhar)

- [X] T002 Escrever testes de migration em `tests/integration/migrations.rs` para a 0028 (research R6, R7, R9): campos de conclusão gravados uma única vez em `in_progress → completed`, obrigatórios em `completed`/`closed` e imutáveis depois (data-model.md → `production_orders.completed_at`, `production_orders.completed_by_user_id`, `production_orders.good_quantity`, `production_orders.completion_reason`); campos de encerramento só em `completed → closed` (data-model.md → `production_orders.closed_at`, `production_orders.closed_by_user_id`, `production_orders.closing_note`); `production_outputs` com `UNIQUE (tenant_id, idempotency_key)`, quantidade 1..1.000.000, estorno tudo-ou-nada preenchido uma vez, UPDATE de outras colunas e DELETE recusados, FKs compostas recusando ordem, variante e movimento de outro tenant (data-model.md → `production_outputs.idempotency_key`, `production_outputs.quantity`, `production_outputs.variant_id`, `production_outputs.movement_id`, `production_outputs.return_movement_id`, `production_outputs.reversal_idempotency_key`); motivos `production_output`/`production_output_reversal` aceitos e antigos continuam (data-model.md → `inventory_stock_movements.reason_key`); `costing_actual_costs` único por ordem, `total_cost` = soma ou `NULL` quando algum componente é `NULL`, `is_complete = (total_cost IS NOT NULL)`, `good_quantity ≤ planned_quantity`, `standard_unit_total` = soma dos componentes unitários (data-model.md → `costing_actual_costs.standard_unit_total`), UPDATE/DELETE recusados nas três tabelas de snapshot (data-model.md → `costing_actual_costs.order_id`, `costing_actual_costs.total_cost`, `costing_actual_costs.is_complete`, `costing_actual_costs.good_quantity`, `costing_actual_cost_lines.component`, `costing_actual_cost_lines.source_kind`, `costing_actual_cost_issues.code`); ações e tipos de auditoria novos aceitos e antigos continuam; índices com `tenant_id` existem; remoção do tenant apaga tudo em cascata. Rodar `cargo test --locked --test migrations` e confirmar a falha (migration inexistente)
- [X] T003 [P] Escrever testes de domínio em `tests/unit/production.rs` (research R7): `OutputQuantity` (0 e 1.000.001 recusados; 1 e 1.000.000 aceitos), `OutputPlan::evaluate` (60+40 de 100 → atinge; 60+41 → `OutputExceedsPlanned`; 30 de 100 → parcial), regra de operações (`OperationsNotCompleted` quando atinge o total ou declara conclusão com operação não concluída), `CompletionReason` e `ClosingNote` (vazio, só espaços, 501 caracteres recusados); rodar `cargo test --locked --lib production` e confirmar a falha
- [X] T004 [P] Escrever testes em `tests/unit/inventory.rs` para `StockMovementReason::{ProductionOutput, ProductionOutputReversal}` (chaves `production_output`/`production_output_reversal`, data-model.md → `inventory_stock_movements.reason_key`) e em `tests/integration/inventory_api.rs` a recusa (`422`) desses motivos em `POST` de movimento manual de variante; rodar `cargo test --locked --lib inventory` e `cargo test --locked --test inventory_api` e confirmar a falha

### Implementação

- [X] T005 Criar `migrations/0028_production_completion_costing.sql` conforme data-model.md: colunas de conclusão e encerramento em `production_orders` e novo `production_orders_guard_update` copiado da 0027 e ampliado (data-model.md → `production_orders.completed_by_user_id`, `production_orders.completed_at`, `production_orders.good_quantity`, `production_orders.completion_reason`, `production_orders.closed_by_user_id`, `production_orders.closed_at`, `production_orders.closing_note`); tabela `production_outputs` (data-model.md → `production_outputs.order_id`, `production_outputs.idempotency_key`, `production_outputs.variant_id`, `production_outputs.quantity`, `production_outputs.movement_id`, `production_outputs.return_movement_id`, `production_outputs.reversed_by_user_id`, `production_outputs.reversed_at`, `production_outputs.reversal_reason`, `production_outputs.reversal_idempotency_key`) com índices e gatilhos `production_entries_guard_update`/`production_guard_delete`; índice `(tenant_id, recorded_at)` em `production_scrap_entries`; `reason_key` de `inventory_stock_movements` ampliado (data-model.md → `inventory_stock_movements.reason_key`); tabelas `costing_actual_costs` (data-model.md → `costing_actual_costs.order_id`, `costing_actual_costs.order_number`, `costing_actual_costs.variant_id`, `costing_actual_costs.standard_cost_id`, `costing_actual_costs.planned_quantity`, `costing_actual_costs.good_quantity`, `costing_actual_costs.scrap_quantity`, `costing_actual_costs.completed_at`, `costing_actual_costs.closed_at`, `costing_actual_costs.direct_material_cost`, `costing_actual_costs.packaging_cost`, `costing_actual_costs.material_loss_cost`, `costing_actual_costs.labor_cost`, `costing_actual_costs.machine_cost`, `costing_actual_costs.overhead_cost`, `costing_actual_costs.total_cost`, `costing_actual_costs.unit_cost`, `costing_actual_costs.is_complete`, `costing_actual_costs.rework_cost`, `costing_actual_costs.planned_setup_minutes`, `costing_actual_costs.standard_unit_direct_material_cost`, `costing_actual_costs.standard_unit_packaging_cost`, `costing_actual_costs.standard_unit_labor_cost`, `costing_actual_costs.standard_unit_machine_cost`, `costing_actual_costs.standard_unit_overhead_cost`, `costing_actual_costs.standard_unit_total`, `costing_actual_costs.frozen_by_user_id`, `costing_actual_costs.frozen_at`), `costing_actual_cost_lines` (data-model.md → `costing_actual_cost_lines.position`, `costing_actual_cost_lines.component`, `costing_actual_cost_lines.source_kind`, `costing_actual_cost_lines.source_id`, `costing_actual_cost_lines.material_id`, `costing_actual_cost_lines.movement_id`, `costing_actual_cost_lines.base_quantity`, `costing_actual_cost_lines.over_planned_quantity`, `costing_actual_cost_lines.employee_id`, `costing_actual_cost_lines.machine_id`, `costing_actual_cost_lines.hours`, `costing_actual_cost_lines.work_date`, `costing_actual_cost_lines.rate_id`, `costing_actual_cost_lines.rate`, `costing_actual_cost_lines.is_rework`, `costing_actual_cost_lines.value`), `costing_actual_cost_issues` (data-model.md → `costing_actual_cost_issues.code`, `costing_actual_cost_issues.source_id`, `costing_actual_cost_issues.reference_id`, `costing_actual_cost_issues.work_date`) com constraints, FKs compostas, índices `(tenant_id, closed_at DESC, id)` e `(tenant_id, variant_id, closed_at)` e gatilhos de imutabilidade; cascata de remoção do tenant; auditoria ampliada. Rodar T002 até passar
- [X] T006 [P] Implementar em `src/production.rs` `OutputQuantity`, `OutputPlan`, `CompletionReason`, `ClosingNote` e `ProductionError::{OutputExceedsPlanned, OperationsNotCompleted}` (domínio puro); rodar T003 até passar
- [X] T007 [P] Acrescentar `StockMovementReason::{ProductionOutput, ProductionOutputReversal}` em `src/inventory.rs`, o parse em `src/inventory/infrastructure.rs` e a recusa (`422`) desses motivos na rota manual em `src/presentation/inventory.rs`; rodar T004 até passar
- [X] T008 Refatorar `PgInventoryRepository::record_movement` em `src/inventory/infrastructure.rs` extraindo `record_variant_movement_on_connection(conn, tenant, variant, actor, key, &movement)` (research R6); a rota manual passa a abrir a transação e chamar a função; rodar `cargo test --locked --test inventory_api` e `--test inventory_valuation_api` e confirmar que continuam verdes (refatoração sem mudança de contrato)

**Checkpoint**: esquema, tipos e refatoração prontos; testes existentes verdes.

---

## Phase 3: User Story 1 - Registrar a produção concluída (Priority: P1) 🎯 MVP

**Goal**: entregas de peças boas com entrada de acabado valorizada pelo custo padrão, conclusão automática e declarada, estorno de entrega (P1-105).

**Independent Test**: ordem de 100 com padrão R$ 25,00: entregas 60 + 40 → duas entradas (R$ 1.500,00 e R$ 1.000,00) e ordem concluída; entrega extra recusada; declaração com 90 e motivo; estorno de entrega.

### Tests for User Story 1

- [X] T009 [P] [US1] Escrever testes de aplicação com fakes em `tests/unit/production/application.rs` (research R7, R13; decisões D3, D4): autorização (`owner`, `administrator`, `production_manager` executam; `auditor` só lê; demais `Forbidden`); ordem `422 → chave → 404 → 409`; replay da entrega com mesma chave devolve a original sem auditoria; chave com dados diferentes → `IdempotencyKeyReused`; entrega em ordem fora de `in_progress` → `OrderNotInProgress`; acima do planejado → `OutputExceedsPlanned`; atingir o total com operação aberta → `OperationsNotCompleted`; entrega que atinge o total conclui a ordem; declaração em ordem pausada → `OrderNotInProgress`; declaração repetida em `completed`/`closed` → devolve a ordem sem gravação; declaração sem motivo → validação; zero peças com motivo → aceita; estorno → `AlreadyReversed` na segunda vez e `OrderNotInProgress` fora de produção; rodar `cargo test --locked --lib production` e confirmar a falha
- [X] T010 [P] [US1] Escrever testes HTTP + PostgreSQL em `tests/integration/production_api.rs` (quickstart §3): entregas 60 + 40 com valores das entradas `production_output` conferidos pela rota de histórico valorizado do Inventory (`round2(quantidade × custo padrão unitário)`), ordem `completed` com `good_quantity = 100`; terceira entrega → `409 order_not_in_progress`; 60 + 41 → `409 output_exceeds_planned`; operação aberta → `409 operations_not_completed`; declaração com 90 e motivo → `completed`; sem motivo → `422`; estorno → saída `production_output_reversal` pelo custo médio; segundo estorno → `409 already_reversed`; saldo insuficiente → `409 insufficient_stock`; variante arquivada depois da liberação continua recebendo entregas da ordem; entregas simultâneas que estourariam o total → só as que cabem (SC-001); 10 pedidos paralelos com a mesma chave → uma entrega e uma entrada (SC-002); `GET /outputs` paginado sem campos de custo; rodar `cargo test --locked --test production_api` e confirmar a falha

### Implementation for User Story 1

- [X] T011 [P] [US1] Implementar no Inventory as portas `record_production_output_on_connection` (entrada com `EntryCost::Value(round2(quantidade × custo unitário))`) e `reverse_production_output_on_connection` (saída pelo custo médio; `insufficient_stock`) em `src/inventory/infrastructure.rs` sobre `record_variant_movement_on_connection` (research R6, decisão D2)
- [X] T012 [P] [US1] Implementar no Costing o adapter `standard_cost_unit_total_on_connection(conn, tenant, standard_cost_id)` em `src/costing/infrastructure.rs` (research R6)
- [X] T013 [US1] Implementar em `src/production/application.rs` os casos de uso `record_output`, `list_outputs`, `reverse_output` e `complete_order`, com tipos de registro, `ConflictKind` novos (`OutputExceedsPlanned`, `OperationsNotCompleted`, `InsufficientStock`) e métodos da porta de repositório (research R7); rodar T009 até passar
- [X] T014 [US1] Implementar em `src/production/infrastructure/completion.rs` (novo, declarado em `src/production/infrastructure.rs`) a persistência das entregas, estornos e da declaração de conclusão: advisory lock da chave → replay → ordem `FOR UPDATE` → validações → porta do Inventory → insert (data-model.md → `production_outputs.idempotency_key`, `production_outputs.variant_id`, `production_outputs.quantity`, `production_outputs.movement_id`, `production_outputs.return_movement_id`, `production_outputs.reversal_idempotency_key`, `production_outputs.reversal_reason`) → conclusão automática (data-model.md → `production_orders.good_quantity`, `production_orders.completed_at`) → auditoria `production.output.recorded|reversed` e `production.order.completed`; a ordem devolve `good_quantity` e `scrap_quantity` somados das entregas e refugos não estornados
- [X] T015 [US1] Expor em `src/presentation/production.rs` `POST/GET /orders/{order_id}/outputs`, `POST /orders/{order_id}/outputs/{entry_id}/reverse` e `POST /orders/{order_id}/complete`, com DTOs e códigos `output_exceeds_planned`, `operations_not_completed`, `insufficient_stock`; acrescentar à resposta de ordem os campos aditivos de conclusão e encerramento (contracts/production-completion.yaml `CompletionOrderFields`); rodar T010 até passar

**Checkpoint**: US1 funcional e testável sozinha.

---

## Phase 4: User Story 2 - Apurar o custo real da ordem (Priority: P1)

**Goal**: custo real provisório com composição, pendências e custo por peça (P1-106).

**Independent Test**: com consumos, perdas, tempos (com e sem taxa) e refugo, `GET actual-cost` confere cada componente, total, custo por peça e pendências.

### Tests for User Story 2

- [X] T016 [P] [US2] Escrever testes de domínio em `tests/unit/costing/actual.rs` (ligado por `#[path]` em `src/costing/actual.rs`) para `ActualCostResult::compute` (research R4; quickstart §1): componentes de material direto/embalagem pelo tipo do snapshot, material fora da ficha como material direto, perdas em `material_loss`, mão de obra/máquina `round6(horas × taxa)` metade-para-o-par, overhead por apontamento com a taxa da data de trabalho, total = soma dos componentes, custo por peça `round6(total / peças boas)`, pendências `material_without_cost`/`labor_rate_missing`/`machine_rate_missing`/`overhead_rate_missing` com componente e total `None` e demais componentes calculados, zero peças → custo por peça `None`, ordem sem apontamentos → componentes `0`, valor de retrabalho; rodar `cargo test --locked --lib costing` e confirmar a falha
- [X] T017 [P] [US2] Escrever testes de aplicação com fakes em `tests/unit/costing/application.rs` (ligado por `#[path]` em `src/costing/application.rs`) para `get_actual_cost` (research R10, R13): exige `costing.read` e `production.read` (`auditor` lê; papel sem `costing.read` → `Forbidden`); ordem inexistente → `NotFound`; ordem `draft`/`planned`/`released`/`cancelled` → `NotStarted` (decisão D7); ordem em produção/concluída → provisório; rodar `cargo test --locked --lib costing` e confirmar a falha
- [X] T018 [P] [US2] Escrever testes HTTP + PostgreSQL em `tests/integration/production_api.rs` para `GET /api/v1/admin/costing/production-orders/{order_id}/actual-cost` provisório: valores à mão a partir dos apontamentos da fixture (consumo, consumo estornado excluído, perda, mão de obra, máquina, overhead), pendência quando a máquina não tem taxa, `is_provisional = true`, linhas de mão de obra só com `employee_id`, `409 not_started` em ordem liberada, `403` sem `costing.read`; rodar `cargo test --locked --test production_api` e confirmar a falha

### Implementation for User Story 2

- [X] T019 [US2] Implementar `src/costing/actual.rs` (declarado em `src/costing.rs`): `OrderCostFacts`, `ActualCostComponent`, `ActualCostLine`, `ActualCostIssue`, `ActualCostResult::compute` (domínio puro, sem `async`/SQLx/Axum; research R2, R4); rodar T016 até passar
- [X] T020 [US2] Implementar o adapter `order_cost_facts_on_connection` em `src/production/infrastructure/completion.rs` preenchendo `OrderCostFacts` só com dados de Production, apontamentos não estornados e consultas agregadas por ordem (research R2)
- [X] T021 [P] [US2] Implementar o adapter `material_movement_values_on_connection` em `src/inventory/valuation_infrastructure.rs` (uma consulta `id = ANY($2)` por tenant; research R3)
- [X] T022 [US2] Implementar em `src/costing/application.rs` e `src/costing/infrastructure.rs` o caso de uso `get_actual_cost` provisório: fatos pelo adapter de Production, valores pelo Inventory, taxas de overhead vigentes por data das próprias tabelas (research R4, R10); rodar T017 até passar
- [X] T023 [US2] Expor `GET /api/v1/admin/costing/production-orders/{order_id}/actual-cost` em `src/presentation/costing.rs` com DTOs do contrato (`ActualCost`, `ActualCostLine`, `ActualCostIssue`) e código `not_started`; rodar T018 até passar

**Checkpoint**: US2 funcional (custo provisório).

---

## Phase 5: User Story 3 - Encerrar a ordem (Priority: P1)

**Goal**: encerramento com liberação de reservas e snapshot imutável do custo real (P1-107).

**Independent Test**: encerrar ordem concluída com reserva restante → reservas `released`, snapshot gravado; repetido e concorrente → um snapshot; mudanças de custo/taxa depois não alteram o snapshot.

### Tests for User Story 3

- [X] T024 [P] [US3] Escrever testes de aplicação com fakes em `tests/unit/production/application.rs` para `close_order` (research R8): autorização; ordem inexistente → `NotFound`; já `closed` → devolve sem gravação nem auditoria; estado ≠ `completed` → `InvalidTransition`; nota acima de 500 → validação; encerramento com custo incompleto aceito; rodar `cargo test --locked --lib production` e confirmar a falha
- [X] T025 [P] [US3] Escrever testes HTTP + PostgreSQL em `tests/integration/production_api.rs`: `POST /close` libera as reservas remanescentes (disponibilidade recomposta), grava o snapshot e `actual-cost` passa a `is_provisional = false` com os mesmos valores do provisório lido imediatamente antes; encerramento repetido → mesma resposta sem nova auditoria; dois encerramentos simultâneos → um snapshot e cada reserva liberada uma vez (SC-004); `in_progress`/`cancelled` → `409 invalid_transition`; nenhum movimento anterior alterado e nenhum ajuste de acabado criado; depois do encerramento, nova taxa de overhead, nova taxa de máquina, novo custo padrão e reavaliação de material não alteram `actual-cost` (SC-005); encerramento com pendência congela `is_complete = false`; rodar `cargo test --locked --test production_api` e confirmar a falha

### Implementation for User Story 3

- [X] T026 [US3] Implementar `freeze_actual_cost_on_connection(conn, tenant, facts, actor)` em `src/costing/infrastructure.rs`: calcula com `ActualCostResult::compute` e grava cabeçalho, linhas e pendências (data-model.md → `costing_actual_cost_lines.component`, `costing_actual_cost_lines.source_kind`, `costing_actual_cost_lines.rate`, `costing_actual_costs.order_id`, `costing_actual_costs.total_cost`, `costing_actual_costs.unit_cost`, `costing_actual_costs.is_complete`, `costing_actual_cost_lines.value`, `costing_actual_cost_issues.code`); e a leitura do snapshot no caso de uso `get_actual_cost` quando a ordem está encerrada (research R9, R10)
- [X] T027 [US3] Implementar `close_order` em `src/production/application.rs` e a transação em `src/production/infrastructure/completion.rs`: ordem `FOR UPDATE` → já `closed` → `invalid_transition` → `release_reservations_on_connection` → `order_cost_facts_on_connection` → `freeze_actual_cost_on_connection` → `closed` (data-model.md → `production_orders.closed_at`, `production_orders.closed_by_user_id`, `production_orders.closing_note`) → auditoria `production.order.closed` (research R8); rodar T024 até passar
- [X] T028 [US3] Expor `POST /orders/{order_id}/close` em `src/presentation/production.rs` (`CloseRequest`); rodar T025 até passar

**Checkpoint**: US3 funcional; ordem tem ciclo de vida completo.

---

## Phase 6: User Story 4 - Comparar o custo padrão com o real (Priority: P2)

**Goal**: variação por componente e total, provisória e congelada (P1-108).

**Independent Test**: ordem encerrada com 95 peças e padrão conhecido → padrão × 95, real, variação e percentual por componente.

### Tests for User Story 4

- [X] T029 [P] [US4] Escrever testes de domínio em `tests/unit/costing/actual.rs` para `Variance::compute` (research R5): padrão unitário × peças boas exato; `real − padrão`; percentual `round2` metade-para-o-par; padrão 0 → percentual `None`; perdas com padrão 0; componente real `None` → variação `None`; zero peças → tudo `None`; tempo de preparação planejado e retrabalho como informação; rodar `cargo test --locked --lib costing` e confirmar a falha
- [X] T030 [P] [US4] Escrever testes HTTP + PostgreSQL em `tests/integration/production_api.rs` para `GET /api/v1/admin/costing/production-orders/{order_id}/variance`: provisória antes do encerramento (`is_provisional = true`, sobre as peças entregues), congelada depois; novo custo padrão fixado depois do encerramento não altera a variação (usa o padrão congelado na liberação); valores à mão; `403` sem `costing.read`; `409 not_started`; rodar `cargo test --locked --test production_api` e confirmar a falha

### Implementation for User Story 4

- [X] T031 [US4] Implementar `Variance::compute` em `src/costing/actual.rs`; rodar T029 até passar
- [X] T032 [US4] Gravar no snapshot, em `freeze_actual_cost_on_connection`, os componentes unitários do padrão congelado e as informações da variação (data-model.md → `costing_actual_costs.standard_unit_direct_material_cost`, `costing_actual_costs.standard_unit_packaging_cost`, `costing_actual_costs.standard_unit_labor_cost`, `costing_actual_costs.standard_unit_machine_cost`, `costing_actual_costs.standard_unit_overhead_cost`, `costing_actual_costs.standard_unit_total`, `costing_actual_costs.planned_setup_minutes`, `costing_actual_costs.rework_cost`) e implementar o caso de uso `get_variance` em `src/costing/application.rs`/`src/costing/infrastructure.rs`: ordem encerrada → `Variance::compute` sobre os valores do snapshot; não encerrada → sobre o cálculo provisório e o padrão das próprias tabelas do Costing (decisão D9)
- [X] T033 [US4] Expor `GET .../variance` em `src/presentation/costing.rs` (`Variance`); rodar T030 até passar

**Checkpoint**: US4 funcional.

---

## Phase 7: User Story 5 - Relatórios administrativos de produção e custos (Priority: P2)

**Goal**: custo por ordem, custo por variante, produção por período; estoque valorizado existente (P1-109).

**Independent Test**: várias ordens encerradas em datas e variantes diferentes → relatórios com filtros, paginação, médias e permissões corretos.

### Tests for User Story 5

- [X] T034 [P] [US5] Escrever testes de aplicação com fakes em `tests/unit/costing/application.rs` e `tests/unit/production/application.rs` para os relatórios (research R11, R13): período obrigatório, `from ≤ to`, até 366 dias, `limit` 1..100, `offset` ≤ 10.000 (validação); relatórios de custo exigem `costing.read` + `production.read`; relatório de produção exige só `production.read`; rodar `cargo test --locked --lib` e confirmar a falha
- [X] T035 [P] [US5] Escrever testes HTTP + PostgreSQL em `tests/integration/production_api.rs`: `GET /api/v1/admin/costing/reports/production-orders` (filtro por período e variante, ordem `closed_at` desc, campos do contrato), `GET /api/v1/admin/costing/reports/variants` (incompletas contadas à parte e fora das médias, média ponderada `round6(Σ total / Σ peças)`, padrão vigente), `GET /api/v1/admin/production/reports/output` (peças boas e refugo por dia UTC e variante, líquidos de estornos), período > 366 dias → `422`, sem `costing.read` → `403` nos de custo, `GET /api/v1/admin/inventory/valuation` reflete a entrada de acabado; rodar `cargo test --locked --test production_api` e confirmar a falha

### Implementation for User Story 5

- [X] T036 [P] [US5] Implementar os relatórios de custo (casos de uso e SQL sobre `costing_actual_costs`, data-model.md → `costing_actual_costs.closed_at`, `costing_actual_costs.variant_id`) em `src/costing/application.rs`/`src/costing/infrastructure.rs` e as rotas em `src/presentation/costing.rs`
- [X] T037 [P] [US5] Implementar o relatório de produção por período (caso de uso e SQL sobre `production_outputs` e `production_scrap_entries`, data-model.md → `production_outputs.quantity`) em `src/production/application.rs`/`src/production/infrastructure/completion.rs` e a rota em `src/presentation/production.rs`; rodar T034 e T035 até passar

**Checkpoint**: US5 funcional.

---

## Phase 8: User Story 6 - Fechar o escopo industrial da Parte 1 (Priority: P2)

**Goal**: matriz cross-tenant, revisão de autorização/PII/logs, fluxo ponta a ponta, documentação (P1-110).

**Independent Test**: teste ponta a ponta e matriz cross-tenant verdes; relatório de saída atualizado.

### Tests for User Story 6

- [X] T038 [P] [US6] Escrever em `tests/integration/production_api.rs` a matriz cross-tenant de todas as rotas novas (Production e Costing): `404` idêntico ao inexistente para ordem/entrega de outra loja e listas/relatórios sem dados da outra loja (SC-006); rodar e confirmar a falha das rotas ainda não cobertas
- [X] T039 [P] [US6] Escrever em `tests/integration/production_api.rs` o teste ponta a ponta numa loja nova (FR-031, SC-007): compra → recebimento (custo de aquisição) → ficha aprovada → custo padrão → ordem → planejar → liberar → iniciar → consumo, perda, mão de obra, máquina, refugo → concluir operações → entregas → encerrar → custo real e variação iguais aos calculados à mão; saldos de material, de acabado e reservas conferidos; respostas de Production sem custo
- [X] T040 [P] [US6] Estender `tests/integration/architecture_boundaries.rs`: `src/costing/actual.rs` puro (sem SQLx/Axum/`async`) e sem `panic`/`unwrap`/`expect`; `src/costing/**` não cita tabelas `production_*`; `src/production/infrastructure/completion.rs` não cita tabelas `costing_*`/`inventory_*` e usa as portas `record_production_output_on_connection`, `reverse_production_output_on_connection`, `release_reservations_on_connection`, `freeze_actual_cost_on_connection`, `standard_cost_unit_total_on_connection`; incluir `completion.rs` na verificação de ausência de pânico; rodar e confirmar a falha onde aplicável

### Implementation for User Story 6

- [X] T041 [US6] Corrigir o que T038–T040 revelarem e revisar autorização, PII de colaboradores e logs das rotas novas (nenhum log de corpo; respostas de Production sem custo; custo só com `costing.read`), registrando a revisão
- [X] T042 [US6] Atualizar `docs/openapi-admin-production.yaml`, `docs/openapi-admin-costing.yaml` e `docs/openapi-admin-inventory.yaml` (motivos de variante) a partir de `contracts/production-completion.yaml`, incluindo os campos aditivos da ordem; rodar `/tmp/fdc-openapi-venv/bin/python scripts/validate-openapi.py`
- [X] T043 [US6] Atualizar `docs/decisions/ADR-023-producao.md` (seção "Conclusão e encerramento (Ciclo 22)", removendo o Ciclo 22 de "Fora do escopo"), `docs/decisions/ADR-022-custeio.md` (seção "Custo real e variação (Ciclo 22)") e `docs/decisions/ADR-018-valorizacao-estoque.md` (motivos `production_output*` de variante), com as decisões do clarify e de `decisoes-autonomas.md`
- [X] T044 [US6] Atualizar `docs/saida-parte-1-admin.md` (APIs industriais do Ciclo 22, mapa da matriz cross-tenant, revisão de autorização/PII/logs, validações executadas) e, só depois de todos os gates passarem, marcar P1-105..P1-110 `[x]` em `docs/backend_parte_1_admin.md`

**Checkpoint**: escopo industrial fechado.

---

## Phase 9: Polish & Cross-Cutting Concerns

- [X] T045 Rodar o quickstart inteiro (`specs/007-production-completion-actual-cost/quickstart.md` §1–§4) e todos os gates do CI: `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo check --locked`, `cargo test --locked`, `cargo audit`, `/tmp/fdc-openapi-venv/bin/python scripts/validate-openapi.py`; registrar os resultados reais

---

## Dependencies & Execution Order

- Phase 1 → Phase 2 → histórias.
- US1 (entregas) depende da Phase 2. US2 depende da Phase 2 (fatos e valores; pode começar em paralelo a US1, mas o teste HTTP de custo por peça usa entregas de US1). US3 depende de US1 (ordem concluída) e US2 (cálculo). US4 depende de US2 e US3 (snapshot). US5 depende de US3/US4 (snapshots) e US1 (entregas). US6 depende de todas.
- Dentro de cada história: testes (falhando) → domínio → aplicação → infraestrutura → HTTP.

## Parallel Opportunities

- Phase 2: T003 e T004 em paralelo com T002; T006 e T007 em paralelo depois de T005.
- US1: T009 e T010 em paralelo; T011 e T012 em paralelo.
- US2: T016, T017, T018 em paralelo; T021 em paralelo com T019; T020 depois de T019 (usa `OrderCostFacts`).
- US5: T036 e T037 em paralelo.
- US6: T038, T039, T040 em paralelo.

## Implementation Strategy

MVP = Phase 1 + Phase 2 + US1 (entrada de acabado). Depois US2 → US3 (ciclo de vida completo com custo real congelado) → US4 → US5 → US6. Cada checkpoint mantém `cargo test --locked` verde. Marcar P1-105..P1-110 no plano só ao final (T044), depois dos gates.

## Phase 10: Convergence

- [X] T046 Estender o teste de encerramento em `tests/integration/production_api/completion.rs` para cobrir mudança de custo médio de material depois do encerramento (nova entrada valorizada de material usado na ordem) sem alterar `actual-cost` nem `variance` per SC-005 (partial)
- [X] T047 Verificar no teste HTTP de estorno de entrega em `tests/integration/production_api/completion.rs` a auditoria `production.output.reversed` gravada uma única vez (repetição sem nova auditoria) per FR-032 (partial)
- [X] T048 Cobrir em `tests/integration/production_api/completion.rs` a recusa `422` de entrega com quantidade 0, negativa, fracionária e acima de 1.000.000 (sem movimento de estoque) per FR-001 (partial)
