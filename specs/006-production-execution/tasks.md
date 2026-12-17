---
description: "Task list — Ciclo 21: execução da produção e apontamentos"
---

# Tasks: Execução da produção e apontamentos

**Input**: Design documents from `/specs/006-production-execution/`

**Prerequisites**: [plan.md](plan.md), [spec.md](spec.md), [research.md](research.md), [data-model.md](data-model.md), [contracts/production-execution.yaml](contracts/production-execution.yaml), [quickstart.md](quickstart.md)

**Tests**: obrigatórios. O projeto exige TDD Red-Green-Refactor (AGENTS.md, constituição III): toda tarefa de teste vem antes da implementação correspondente e deve ser executada e **falhar pelo motivo esperado** antes da implementação. Testes ficam em `tests/` (unitários em `tests/unit/` espelhando `src/`, integração em `tests/integration/`), nunca inline em `src/`.

**Organization**: tarefas agrupadas por user story do spec; citações de campo no formato `data-model.md` → `Entidade.campo`.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: pode rodar em paralelo (arquivos diferentes, sem dependência pendente)
- **[Story]**: user story do spec (US1..US5)

---

## Phase 1: Setup

**Purpose**: confirmar a base antes de alterar código.

- [X] T001 Confirmar a base: PostgreSQL do `compose.yaml` ativo, `TEST_DATABASE_URL` apontando para a base dedicada `fdc_backend_test` (README) e `cargo test --locked` verde na branch `feat/parte-1-ciclo-21-execucao-producao` antes de qualquer mudança; registrar o resultado no relatório

---

## Phase 2: Foundational (Blocking Prerequisites)

**Purpose**: esquema, tipos e portas que todas as histórias usam.

**⚠️ CRITICAL**: nenhuma história começa antes desta fase.

### Testes (escrever primeiro, ver falhar)

- [X] T002 Escrever testes de migration em `tests/integration/migrations.rs` para a 0027 (research R1, R4, R7, R10, R13): `inventory_material_reservations.consumed_quantity` (data-model.md → `inventory_material_reservations.consumed_quantity`: limites, escala, só muda em reserva `active`, `active → released` continua aceito); motivos `production_consumption`/`production_loss`/`production_return` aceitos e antigos continuam (data-model.md → `inventory_material_stock_movements.reason_key`); `production_orders.started_at`/`started_by_user_id` juntos e obrigatórios de `in_progress` em diante (data-model.md → `production_orders.started_at`, `production_orders.started_by_user_id`); colunas de operação (data-model.md → `production_order_operations.started_at`, `production_order_operations.completed_at`, `production_order_operations.status_changed_at`) e `UNIQUE (tenant_id, order_id, id)`; `production_order_pauses` com uma pausa aberta por ordem e retomada preenchida uma vez (data-model.md → `production_order_pauses.reason`, `production_order_pauses.resumed_at`); para cada tabela de apontamento: `UNIQUE (tenant_id, idempotency_key)` (data-model.md → `production_entry_common.idempotency_key`), bloco de estorno tudo-ou-nada e preenchido uma única vez (data-model.md → `production_entry_common.reversed_at`, `production_entry_common.reversal_reason`, `production_entry_common.reversal_idempotency_key`), UPDATE de outras colunas e DELETE recusados, FKs compostas recusando referência de outro tenant, operação de outra ordem e centro diferente do da operação (data-model.md → `production_labor_entries.work_center_id`, `production_machine_entries.work_center_id`); `production_material_consumptions.from_reservation_quantity + over_planned_quantity = base_quantity` e `reason` obrigatório com excedente (data-model.md → `production_material_consumptions.over_planned_quantity`, `production_material_consumptions.reason`); `production_labor_entries.hours` e `work_date` (data-model.md → `production_labor_entries.hours`, `production_labor_entries.work_date`); taxa nula junto (data-model.md → `production_labor_entries.hourly_rate`, `production_machine_entries.hourly_rate`) e soma dos componentes da máquina; `production_scrap_entries.quantity` 1..1.000.000 e `reason` obrigatório (data-model.md → `production_scrap_entries.quantity`, `production_scrap_entries.reason`); ações e tipos de auditoria novos aceitos e antigos continuam; remoção do tenant apaga tudo em cascata. Rodar `cargo test --locked --test migrations` e confirmar a falha (migration inexistente)
- [X] T003 [P] Escrever testes de domínio em `tests/unit/inventory/reservation.rs` para `ConsumptionSplit::evaluate`, `evaluate_loss` e a restauração de consumo (research R3): exemplos 65,625/60/10 do spec, sem motivo → `ReasonRequired`, excedente acima do disponível livre → `Insufficient`, saldo < quantidade → `Insufficient`, material sem reserva → tudo acima do planejado, disponível negativo, restauração nunca abaixo de zero; rodar `cargo test --locked --lib inventory::reservation` e confirmar a falha
- [X] T004 [P] Escrever testes de domínio em `tests/unit/production.rs` para os value objects e erros novos (research R10, R11): `WorkHours` (0, negativo, 24.0001, 5 casas recusados; 24 e 0.0001 aceitos), `WorkDate::validate` (futura em UTC e anterior ao início da ordem recusadas), `ExecutionReason` (vazio, só espaços, 501 caracteres recusados), `ScrapQuantity` (0 e 1.000.001 recusados), `ReversalState::reverse` (segunda vez → `AlreadyReversed`); rodar `cargo test --locked --lib production` e confirmar a falha

### Implementação

- [X] T005 Criar `migrations/0027_production_execution.sql` implementando, conforme data-model.md, os campos: `production_orders.started_by_user_id`, `production_orders.started_at`; `production_order_operations.started_by_user_id`, `production_order_operations.started_at`, `production_order_operations.completed_by_user_id`, `production_order_operations.completed_at`, `production_order_operations.status_changed_by_user_id`, `production_order_operations.status_changed_at` (e as constraints `UNIQUE` novas da tabela); `inventory_material_reservations.consumed_quantity` (com o gatilho ampliado); `inventory_material_stock_movements.reason_key`; `audit_events.action`, `audit_events.entity_type`; `production_order_pauses.id`, `production_order_pauses.tenant_id`, `production_order_pauses.order_id`, `production_order_pauses.paused_by_user_id`, `production_order_pauses.paused_at`, `production_order_pauses.reason`, `production_order_pauses.resumed_by_user_id`, `production_order_pauses.resumed_at`; em cada tabela de apontamento `production_entry_common.id`, `production_entry_common.tenant_id`, `production_entry_common.order_id`, `production_entry_common.idempotency_key`, `production_entry_common.recorded_by_user_id`, `production_entry_common.recorded_at`, `production_entry_common.reversed_by_user_id`, `production_entry_common.reversed_at`, `production_entry_common.reversal_reason`, `production_entry_common.reversal_idempotency_key`; `production_material_consumptions.material_id`, `production_material_consumptions.input_quantity`, `production_material_consumptions.unit_code`, `production_material_consumptions.base_quantity`, `production_material_consumptions.from_reservation_quantity`, `production_material_consumptions.over_planned_quantity`, `production_material_consumptions.reason`, `production_material_consumptions.is_rework`, `production_material_consumptions.movement_id`, `production_material_consumptions.return_movement_id`; `production_material_losses.material_id`, `production_material_losses.input_quantity`, `production_material_losses.unit_code`, `production_material_losses.base_quantity`, `production_material_losses.reason`, `production_material_losses.movement_id`, `production_material_losses.return_movement_id`; `production_labor_entries.operation_id`, `production_labor_entries.employee_id`, `production_labor_entries.work_center_id`, `production_labor_entries.hours`, `production_labor_entries.work_date`, `production_labor_entries.is_rework`, `production_labor_entries.labor_rate_id`, `production_labor_entries.hourly_rate`; `production_machine_entries.operation_id`, `production_machine_entries.machine_id`, `production_machine_entries.work_center_id`, `production_machine_entries.hours`, `production_machine_entries.work_date`, `production_machine_entries.is_rework`, `production_machine_entries.machine_rate_id`, `production_machine_entries.hourly_rate`, `production_machine_entries.depreciation_rate`, `production_machine_entries.energy_rate`, `production_machine_entries.maintenance_rate`; `production_scrap_entries.operation_id`, `production_scrap_entries.quantity`, `production_scrap_entries.reason`. Com gatilhos de imutabilidade e de estorno único usando `production_guard_delete()` e exceção `pg_trigger_depth() > 1`, índices `(tenant_id, order_id, recorded_at, id)`, listas de auditoria copiadas da 0026 e acrescidas (research R13); rodar T002 até passar
- [X] T006 [P] Escrever antes, em `tests/unit/inventory/material_stock.rs`, o teste das chaves dos três motivos novos (`as_key` → `production_consumption`/`production_loss`/`production_return`) e vê-lo falhar; então acrescentar os motivos `ProductionConsumption`, `ProductionLoss`, `ProductionReturn` a `MaterialStockMovementReason` em `src/inventory/material_stock.rs` e ao parse em `src/inventory/infrastructure.rs` (research R4), sem alterar `MaterialMovementReasonRequest` de `src/presentation/inventory.rs` (a rota manual continua recusando-os)
- [X] T007 [P] Implementar `ConsumptionSplit`, `evaluate_loss` e a restauração em `src/inventory/reservation.rs` (research R3); rodar T003 até passar
- [X] T008 [P] Implementar `WorkHours`, `WorkDate`, `ExecutionReason`, `ScrapQuantity`, `ReversalState` e os erros `OrderNotInProgress`, `OperationNotStarted`, `AlreadyReversed`, `ReasonRequired` em `src/production.rs` (research R10, R11); rodar T004 até passar
- [X] T009 Escrever antes, em `tests/integration/production_api.rs`, um teste que libera uma ordem, ajusta por SQL de fixture `consumed_quantity` de uma reserva (data-model.md → `inventory_material_reservations.consumed_quantity`) e espera que `GET /orders/{id}/availability` e a disponibilidade por material do Inventory considerem só o restante; vê-lo falhar; então atualizar a disponibilidade em `src/inventory/reservation_infrastructure.rs` (`material_availability_on_connection`, a soma em `reserve_materials_on_connection` e a leitura de reservas) para usar `quantity − consumed_quantity` das reservas ativas e expor `consumed_quantity` no registro de reserva (data-model.md → `inventory_material_reservations.consumed_quantity`); rodar `cargo test --locked --test production_api` e `--test inventory_api` e confirmar que os testes do Ciclo 20 continuam verdes
- [X] T010 Acrescentar `ConflictKind::{OrderNotInProgress, OperationNotStarted, ReasonRequired, AlreadyReversed, MachineNotInWorkCenter}` e `ProductionOperation::Execute` (exige `production.read` + `production.manage`, research R14) em `src/production/application.rs`, e o mapeamento HTTP dos novos códigos `409` em `src/presentation/production.rs` (research R12), com teste de mapeamento/permissão em `tests/unit/production/application.rs` escrito antes e visto falhar

**Checkpoint**: esquema e tipos prontos; testes do Ciclo 20 verdes.

---

## Phase 3: User Story 1 - Iniciar, pausar e retomar a ordem e as operações (Priority: P1) 🎯 MVP

**Goal**: ordem e operações percorrem os estados de execução (FR-001 a FR-006).

**Independent Test**: liberar, iniciar, iniciar/pausar/retomar/concluir operação, pausar/retomar ordem; transições inválidas recusadas sem alterar ordem nem estoque.

### Tests for User Story 1

- [X] T011 [P] [US1] Escrever testes de domínio em `tests/unit/production.rs` para `ProductionOrder::start/pause/resume` e as transições da operação (data-model.md → "Transições"): permitidas, repetição → `Unchanged`, inválidas → `InvalidTransition`, operação com ordem fora de `in_progress` → `OrderNotInProgress`, operações sem dependência de sequência; rodar e ver falhar
- [X] T012 [P] [US1] Escrever testes de aplicação com fakes em `tests/unit/production/application.rs` para `start_order`, `pause_order`, `resume_order`, `change_operation_status`: autorização (`owner`/`administrator`/`production_manager` executam, `auditor` e outros → `Forbidden`), `404` de ordem/operação de outra loja, motivo da pausa validado antes do `404`, repetição sem gravação nem auditoria; rodar e ver falhar
- [X] T013 [US1] Escrever testes HTTP + PostgreSQL em `tests/integration/production_api.rs`: `POST /start|/pause|/resume` e `POST /operations/{id}/start|pause|resume|complete` (contracts/production-execution.yaml), estados, `started_at` e `pauses` na resposta de `GET /orders/{id}`, reservas e saldo inalterados, `409 invalid_transition`/`order_not_in_progress`, pausa × transição de operação concorrentes com resultado serial, matriz cross-tenant das rotas de transição (ordem e operação de outra loja → `404` idêntico ao inexistente) e `auditor` → `403`; rodar e ver falhar

### Implementation for User Story 1

- [X] T014 [US1] Implementar as transições de execução em `src/production.rs` (research R10); rodar T011 até passar
- [X] T015 [US1] Estender a porta `ProductionRepository` e implementar os casos de uso `start_order`, `pause_order`, `resume_order`, `change_operation_status` em `src/production/application.rs`; rodar T012 até passar
- [X] T016 [US1] Implementar em `src/production/infrastructure.rs` o lock da ordem, as gravações de `production_orders.started_at`/`started_by_user_id`, `production_order_pauses` e das colunas de operação (data-model.md → `production_orders.started_at`, `production_order_pauses.paused_at`, `production_order_pauses.resumed_at`, `production_order_operations.status_changed_at`) e a auditoria `production.order.started|paused|resumed` e `production.operation.*` na mesma transação; estender a leitura da ordem com início, pausas e campos de operação
- [X] T017 [US1] Expor as rotas e DTOs de transição em `src/presentation/production.rs` (campos aditivos na resposta de ordem); rodar T013 até passar

**Checkpoint**: US1 funcional e testada.

---

## Phase 4: User Story 2 - Registrar o consumo real de materiais (Priority: P1)

**Goal**: consumo com saída valorizada, baixa da reserva, excedente com motivo, material fora da ficha e estorno (FR-007 a FR-012, FR-021 a FR-025, FR-031, FR-032, FR-034).

**Independent Test**: com 65,625 m reservados, consumir 60 m e 10 m com motivo; conferir saídas, reserva, excedente e disponibilidade; estornar.

### Tests for User Story 2

- [X] T018 [P] [US2] Escrever testes de aplicação com fakes em `tests/unit/production/application.rs` para `record_material_consumption` e `reverse_material_consumption`: ordem de verificação (`422` → chave → `404` → `409`), replay com mesma chave sem auditoria, `idempotency_key_reused`, `order_not_in_progress` em ordem pausada/liberada, `reason_required`, `insufficient_availability`, `inactive_reference`, estorno duas vezes → `already_reversed`; rodar e ver falhar
- [X] T019 [US2] Escrever testes HTTP + PostgreSQL em `tests/integration/production_api.rs`: fluxo 60 m + 10 m com motivo (`from_reservation_quantity`, `over_planned_quantity`, `movement_id`; saída `production_consumption` valorizada pelo custo médio consultada no Inventory; saldo 40; reserva restante), consumo em unidade de conversão normalizado para a base (data-model.md → `production_material_consumptions.input_quantity`, `production_material_consumptions.unit_code`, `production_material_consumptions.base_quantity`), material fora da ficha com e sem motivo, `is_rework`, estorno com entrada `production_return` de mesmo valor e reserva restaurada exatamente (data-model.md → `production_material_consumptions.return_movement_id`), estorno repetido com a mesma chave, material sem custo; concorrência (SC-001, SC-002): 10 consumos paralelos com a mesma chave → 1 registro e 1 movimento, consumos paralelos distintos da mesma ordem/material → soma exata e saldo/valor iguais ao serial, consumo de excedente × liberação de outra ordem do mesmo material → reservado restante + consumido nunca acima do saldo, consumo × pausa simultâneos → resultado serial; matriz cross-tenant (ordem, consumo e material de outra loja → `404`); em `tests/integration/inventory_api.rs`, a saída `production_consumption` aparece na listagem de movimentos do material e a disponibilidade por material reflete o consumo; rodar e ver falhar

### Implementation for User Story 2

- [X] T020 [US2] Implementar `consume_for_origin_on_connection` e `return_to_origin_on_connection` em `src/inventory/reservation_infrastructure.rs` (research R2, R5): lock da linha de saldo, lock da reserva da origem, `ConsumptionSplit`, `record_material_movement_on_connection` com motivo e chave do servidor, atualização de `consumed_quantity` (data-model.md → `inventory_material_reservations.consumed_quantity`); devolução com `EntryCost::Value` do valor original ou sem custo (decisão D2)
- [X] T021 [US2] Implementar `record_material_consumption`, `list_material_consumptions` e `reverse_material_consumption` em `src/production/application.rs` (validação de quantidade/unidade via perfil de unidade do material, research R11); rodar T018 até passar
- [X] T022 [US2] Implementar a persistência em `src/production/infrastructure.rs` seguindo a sequência de locks de research R6/R7 (advisory lock da chave, replay, lock da ordem, porta do Inventory, inserção de `production_material_consumptions` — data-model.md → `production_material_consumptions.from_reservation_quantity`, `production_material_consumptions.over_planned_quantity`, `production_material_consumptions.reason`, `production_material_consumptions.is_rework`, `production_material_consumptions.movement_id` —, auditoria `production.material_consumption.recorded|reversed`)
- [X] T023 [US2] Expor `POST|GET /material-consumptions` e `POST /material-consumptions/{entry_id}/reverse` em `src/presentation/production.rs` (contracts/production-execution.yaml, sem custo); rodar T019 até passar

**Checkpoint**: US1 e US2 funcionais.

---

## Phase 5: User Story 3 - Apontar mão de obra e uso de máquina (Priority: P1)

**Goal**: apontamentos de tempo com snapshot da taxa e estorno (FR-013 a FR-016, FR-031, FR-033, FR-034).

**Independent Test**: apontar horas de colaborador e de máquina numa operação iniciada; nova taxa não muda o snapshot.

### Tests for User Story 3

- [X] T024 [US3] Escrever teste do adapter `employee_profile_on_connection` em `tests/integration/production_api.rs` (via apontamento: colaborador inexistente → `404`, inativo ou com função inativa → `409 inactive_reference`) e testes de aplicação com fakes em `tests/unit/production/application.rs` para `record_labor_entry`, `record_machine_entry` e estornos: ordem pausada ou não iniciada → `order_not_in_progress`; operação pendente → `operation_not_started`; pausada/concluída aceitas; máquina de outro centro → `machine_not_in_work_center`; centro/máquina inativos → `inactive_reference`; sem taxa → `has_rate = false`; data/horas inválidas → `422`; rodar e ver falhar
- [X] T025 [US3] Escrever testes HTTP + PostgreSQL em `tests/integration/production_api.rs`: snapshot de taxa de mão de obra e de máquina com componentes (data-model.md → `production_labor_entries.labor_rate_id`, `production_labor_entries.hourly_rate`, `production_machine_entries.machine_rate_id`, `production_machine_entries.hourly_rate`) conferido no banco, inclusão de taxa nova depois sem mudar o snapshot, taxa escolhida pela data de trabalho, `is_rework`, resposta sem valores de taxa, estorno; 10 apontamentos paralelos com a mesma chave → 1 registro; matriz cross-tenant (operação, colaborador, máquina e apontamento de outra loja → `404`); rodar e ver falhar

### Implementation for User Story 3

- [X] T026 [US3] Implementar `employee_profile_on_connection` (status do colaborador e da função, `FOR SHARE`) em `src/resources/infrastructure.rs` e aplicar `FOR SHARE` às leituras de centro e máquina usadas pelos apontamentos (research R9)
- [X] T027 [US3] Implementar `record_labor_entry`, `record_machine_entry`, listas e estornos em `src/production/application.rs`; rodar T024 até passar
- [X] T028 [US3] Implementar a persistência em `src/production/infrastructure.rs` (research R6/R7/R8: lock da ordem, operação da ordem com estado ≠ `pending`, taxa vigente na data via `labor_rates_effective_on_connection`/`machine_rates_effective_on_connection`, inserção de `production_labor_entries`/`production_machine_entries` — data-model.md → `production_labor_entries.work_center_id`, `production_machine_entries.depreciation_rate`, `production_machine_entries.energy_rate`, `production_machine_entries.maintenance_rate` —, auditoria `production.labor_entry.*`/`production.machine_entry.*`)
- [X] T029 [US3] Expor `POST|GET /labor-entries`, `POST|GET /machine-entries` e seus `/reverse` em `src/presentation/production.rs`; rodar T025 até passar

**Checkpoint**: US1–US3 funcionais.

---

## Phase 6: User Story 4 - Perdas de material, refugo e retrabalho (Priority: P2)

**Goal**: perda e refugo separados do consumo, com motivo, trilha e estorno (FR-017 a FR-020, FR-031 a FR-034).

**Independent Test**: registrar perda, refugo e retrabalho; só a perda baixa estoque; estornar perda e refugo.

### Tests for User Story 4

- [X] T030 [P] [US4] Escrever testes de aplicação com fakes em `tests/unit/production/application.rs` para `record_material_loss`, `record_scrap_entry` e estornos (ordem pausada → `order_not_in_progress`, motivo obrigatório → `422`, `insufficient_availability` na perda, operação de outra ordem → `404`, `already_reversed`); rodar e ver falhar
- [X] T031 [US4] Escrever testes HTTP + PostgreSQL em `tests/integration/production_api.rs`: perda de 2 m com saída `production_loss` e reserva intacta (data-model.md → `production_material_losses.base_quantity`, `production_material_losses.reason`, `production_material_losses.movement_id`), perda que invadiria reserva de outra ordem recusada, refugo de 3 peças sem alteração de estoque (data-model.md → `production_scrap_entries.operation_id`), estorno de perda com entrada `production_return` de mesmo valor e estorno de refugo; 10 estornos paralelos do mesmo apontamento com chaves diferentes → 1 estorno e no máximo 1 devolução; matriz cross-tenant (perda, refugo e operação de outra loja → `404`); rodar e ver falhar

### Implementation for User Story 4

- [X] T032 [US4] Implementar `record_production_loss_on_connection` em `src/inventory/reservation_infrastructure.rs` (research R2, decisão D3); a devolução reutiliza `return_to_origin_on_connection` com restauração zero
- [X] T033 [US4] Implementar `record_material_loss`, `record_scrap_entry`, listas e estornos em `src/production/application.rs`; rodar T030 até passar
- [X] T034 [US4] Implementar a persistência de `production_material_losses` e `production_scrap_entries` com auditoria `production.material_loss.*`/`production.scrap_entry.*` em `src/production/infrastructure.rs`
- [X] T035 [US4] Expor `POST|GET /material-losses`, `POST|GET /scrap-entries` e seus `/reverse` em `src/presentation/production.rs`; rodar T031 até passar

**Checkpoint**: todos os apontamentos funcionais.

---

## Phase 7: User Story 5 - Consultar a execução, concorrência e repetição (Priority: P2)

**Goal**: listas, uso de material, concorrência e isolamento (FR-025 a FR-030, SC-001, SC-002, SC-005, SC-006).

**Independent Test**: apontamentos repetidos e simultâneos sem duplicidade; matriz cross-tenant; `material-usage` coerente.

### Tests for User Story 5

- [X] T036 [US5] Escrever testes HTTP + PostgreSQL em `tests/integration/production_api.rs`: `GET /material-usage` (contracts/production-execution.yaml `MaterialUsageLine`) líquido de estornos e com material fora da ficha, `404` para ordem de outra loja; paginação (`limit` > 100 e `offset` > 10.000 → `422`) e ordem cronológica das listas de apontamentos; `auditor` lê as listas e recebe `403` em todas as escritas; nenhuma resposta das rotas novas contém campos de custo, valor ou taxa (além de `has_rate`); rodar e ver falhar (a rota `material-usage` ainda não existe)
- [X] T037 [US5] Escrever, em `tests/integration/inventory_api.rs`, o teste de guarda de que a rota manual de movimento de material recusa `production_consumption`, `production_loss` e `production_return` (`422`); como não há mudança de implementação associada (a rota já recusa motivos fora da lista manual, research R4), registrar no relatório que o teste passa de primeira por ser guarda de invariável existente

### Implementation for User Story 5

- [X] T038 [US5] Implementar `material_usage` (agregados por ordem a partir do snapshot, da reserva e dos apontamentos não estornados, sem N+1) em `src/production/application.rs` e `src/production/infrastructure.rs`, usando `reservations_by_origin_on_connection` do Inventory, e expor `GET /material-usage` em `src/presentation/production.rs`; rodar T036 até passar
- [X] T039 [US5] Estender `tests/integration/architecture_boundaries.rs` para garantir que `src/production/**` não cita tabelas `inventory_*`, `resources_*`, `materials*` nem `costing_*` e que o domínio novo (`src/production.rs`, `src/inventory/reservation.rs`) não importa SQLx/Axum; teste de guarda sem mudança de implementação associada — registrar no relatório se passa de primeira; se falhar, corrigir a violação na implementação, não o teste

**Checkpoint**: aceite de P1-104 coberto.

---

## Phase 8: Polish & Cross-Cutting Concerns

- [X] T040 [P] Acrescentar as rotas e schemas de `contracts/production-execution.yaml` a `docs/openapi-admin-production.yaml` (campos aditivos na ordem e nas operações, códigos `409` novos) e os motivos `production_*` às listagens de movimentos em `docs/openapi-admin-inventory.yaml`; rodar `/tmp/fdc-openapi-venv/bin/python scripts/validate-openapi.py`
- [X] T041 [P] Atualizar `docs/decisions/ADR-023-producao.md` com a seção "Execução (Ciclo 21)" (estados e transições implementados, operações sem sequência, apontamentos em operação iniciada, consumo/perda e reserva, material fora da ficha, snapshots de taxa, estorno, permissões, rotas, auditoria, alternativas — clarify Q1–Q5 e decisões D2–D4) e `docs/decisions/ADR-018-valorizacao-estoque.md` com a nota sobre `consumed_quantity` e os motivos de produção
- [X] T042 [P] Atualizar `docs/saida-parte-1-admin.md` (Ciclo 21) e, somente depois dos gates verdes, marcar P1-100..P1-104 como `[x]` em `docs/backend_parte_1_admin.md`; documentar no README os comandos de teste do quickstart se mudarem
- [X] T043 Executar os cenários de [quickstart.md](quickstart.md) e os gates do CI: `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo check --locked`, `cargo test --locked`, `cargo audit`, `/tmp/fdc-openapi-venv/bin/python scripts/validate-openapi.py`; corrigir falhas e repetir até todos passarem

---

## Dependencies & Execution Order

- **Setup (T001)** → **Foundational (T002–T010)** → histórias.
- **US1 (T011–T017)** primeiro: as demais exigem ordem `in_progress` e operações iniciadas.
- **US2 (T018–T023)** e **US3 (T024–T029)** dependem de US1; independentes entre si (arquivos compartilhados `src/production/*.rs` e `src/presentation/production.rs` exigem sequenciar as edições).
- **US4 (T030–T035)** depende de US2 (reutiliza `return_to_origin_on_connection`).
- **US5 (T036–T039)** depende de US2–US4.
- **Polish (T040–T043)** por último; T042 só marca o plano após T043 verde.
- Dentro de cada história: testes → ver falhar → implementação → testes verdes.

## Parallel Opportunities

- Fase 2: T003, T004 em paralelo (arquivos distintos); T006, T007, T008 em paralelo depois deles.
- US1: T011 e T012 em paralelo.
- US3: sem paralelismo seguro: T024 e T025 compartilham `tests/integration/production_api.rs`, e T026 só começa depois de T024 ter falhado (TDD).
- Polish: T040, T041, T042 em paralelo.

## Implementation Strategy

1. MVP = Setup + Foundational + US1 (execução de estados) → validar.
2. US2 (consumo, o principal efeito no estoque) → validar.
3. US3 → US4 → US5, validando cada incremento com o teste focado e depois `cargo test --locked`.
4. Polish e gates completos antes de declarar o ciclo concluído.

## Phase 9: Convergence

- [X] T044 Reordenar `reverse_entry` em `src/production/infrastructure/entries.rs` para buscar o apontamento na ordem (`404` para apontamento inexistente ou de outra ordem/loja) antes de `ensure_in_progress` (`409 order_not_in_progress`) e de `already_reversed`, com teste HTTP em `tests/integration/production_api.rs` (estorno de apontamento inexistente com a ordem pausada responde `404`) visto falhar antes da correção, per FR-027 (partial)
