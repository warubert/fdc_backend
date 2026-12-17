---

description: "Tasks do Ciclo 20 — ordens de produção: planejamento e reserva de materiais"
---

# Tasks: Ordens de produção — planejamento e reserva de materiais

**Input**: Design documents from `/specs/005-production-orders-reservation/`

**Prerequisites**: [plan.md](plan.md), [spec.md](spec.md), [research.md](research.md), [data-model.md](data-model.md), [contracts/production.yaml](contracts/production.yaml), [contracts/inventory-availability.yaml](contracts/inventory-availability.yaml), [quickstart.md](quickstart.md), [decisoes-autonomas.md](decisoes-autonomas.md)

**Tests**: obrigatórios. O AGENTS.md exige TDD (Red-Green-Refactor): cada tarefa de teste é escrita e executada antes da implementação correspondente e deve falhar pelo motivo esperado. Corpos de teste ficam em `tests/` (unitários em `tests/unit/` espelhando `src/`, ligados por `#[cfg(test)] #[path = "..."] mod tests;`; integração em `tests/integration/`, registrada em `Cargo.toml`).

**Organization**: tarefas agrupadas por história. US1 (ADR) vem antes de qualquer código, porque o AGENTS.md exige a decisão registrada antes da implementação (P1-95). US2 → US3 → US4 seguem o ciclo de vida da ordem; US5 (consultas) fecha o contrato.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: pode rodar em paralelo (arquivos diferentes, sem dependência pendente)
- **[Story]**: história da spec (US1…US5)
- Citações de campo usam `data-model.md` › `Entidade.campo`

---

## Phase 1: Setup

**Purpose**: alvos de teste e esqueleto de módulos para o crate compilar entre as tarefas

- [X] T001 Registrar o alvo de integração `production_api` (path `tests/integration/production_api.rs`) em `Cargo.toml` e criar o arquivo com o helper de setup (tenants A e B, um usuário por papel, cliente HTTP autenticado, `TEST_DATABASE_URL`, identificadores exclusivos e limpeza) e fixtures criadas pelas APIs existentes (produto com variantes M e G; variante arquivada; materiais de base `m` e `unit` com saldo por entrada manual; centros `CORTE` e `COST`; máquina `RETA-01` em `COST`; versão aprovada da ficha com itens `direct_material` e `packaging`, perda planejada e operações com e sem máquina e com preparação; materiais com custo por entrada com custo, taxas de mão de obra e de máquina vigentes e taxa de overhead para permitir fixar o custo padrão pela API de Costing; uma variante sem custo padrão), seguindo `tests/integration/costing_api.rs`
- [X] T002 [P] Criar `src/production.rs`, `src/production/application.rs`, `src/production/infrastructure.rs`, `src/presentation/production.rs`, `src/inventory/reservation.rs` e `src/inventory/reservation_infrastructure.rs` vazios (com `pub mod production;` em `src/lib.rs` e `src/presentation.rs` e `pub mod reservation; pub mod reservation_infrastructure;` em `src/inventory.rs`), e `tests/unit/production.rs`, `tests/unit/production/application.rs` e `tests/unit/inventory/reservation.rs` vazios ligados por `#[cfg(test)] #[path = "..."] mod tests;` nos respectivos arquivos de `src/`

---

## Phase 2: User Story 1 - Registrar a decisão de Production (Priority: P1) ⚠️ bloqueante

**Goal**: ADR-023 publicado e ADR-003, ADR-017, ADR-018, ADR-022, arquitetura §5.8/§5.11 e plano da Parte 1 coerentes (FR-001, FR-002, FR-003)

**Independent Test**: cada item do aceite de P1-95 tem decisão e alternativas no ADR-023; os demais documentos apontam para ele

> Mudança documental: a verificação é objetiva (checklist do aceite e coerência entre documentos), sem teste artificial.

- [X] T003 [US1] Escrever `docs/decisions/ADR-023-producao.md` (status Accepted; contexto Ciclo 20): estados da ordem e das operações e a tabela completa de transições com o ciclo que implementa cada uma (FR-001, research.md R3, data-model.md › production); ordem iniciada não cancelável (D4); snapshot congelado no planejamento e imutabilidade (FR-008, FR-012, R4); reserva na liberação, tudo-ou-nada, necessidade arredondada para cima (FR-016, FR-017, R5, R6, D9); disponibilidade = saldo − reservas, podendo ficar negativa com movimentos existentes aceitos (clarify Q2, FR-024); conclusão parcial até o planejado e conclusão declarada (clarify Q4); refugo e retrabalho absorvidos nas peças boas, perda além da planejada com motivo (clarify Q5); consumo acima do planejado (D2); idempotência dos apontamentos (D3); valorização da entrada de acabado pelo custo padrão congelado na liberação e variação no encerramento, liberação exige padrão (clarify Q1, FR-019a, R9); permissões `production.read`/`production.manage` e papéis (clarify Q3, R11); concorrência e locks (R5, R8); contrato HTTP e códigos (R12, D7, D8); auditoria (R14); fora do escopo (execução, conclusão, custo real, custo planejado de ordem, MRP, capacidade, facção, lote/série, fiscal, reserva de acabado, rota pública); alternativas consideradas (clarify e research)
- [X] T004 [US1] Adicionar nota de status em `docs/decisions/ADR-003-autorizacao-equipe-auditoria.md` (permissões `production.*` pelo ADR-023), `docs/decisions/ADR-017-escopo-industrial-parte-1.md` (permissões de produção decididas no ADR-023), `docs/decisions/ADR-018-valorizacao-estoque.md` (reservas e disponibilidade de materiais no Inventory pelo ADR-023, sem mudar respostas existentes) e `docs/decisions/ADR-022-custeio.md` (padrão congelado na liberação da ordem); referenciar o ADR-023 em `docs/arquitetura_plano.md` §5.8 e §5.11 e no texto do Ciclo 20 em `docs/backend_parte_1_admin.md`; no ADR-022, a nota registra também que o custo planejado de ordem não entra no Ciclo 20 (D11)
- [X] T005 [US1] Verificar a coerência: conferir, item por item, o aceite de P1-95 em `docs/backend_parte_1_admin.md` contra o ADR-023 e confirmar por `grep -n "production\.\|ADR-023" docs/decisions/ docs/arquitetura_plano.md docs/backend_parte_1_admin.md` que ADR-003, ADR-017, ADR-018, ADR-022, ADR-023 e a arquitetura não se contradizem

**Checkpoint**: decisão registrada; nenhum código de produção foi escrito antes deste ponto

---

## Phase 3: Foundational (Blocking Prerequisites)

**Purpose**: permissões, tipos de domínio, estrutura do schema, porta e composição usados por todas as histórias

**⚠️ CRITICAL**: começa só depois do ADR da Fase 2; nenhuma história de implementação (US2–US5) começa antes desta fase

- [X] T006 [P] Teste (Red) em `tests/unit/identity.rs`: `production.read` e `production.manage` existem com essas chaves; `owner`, `administrator` e `production_manager` têm ambas; `auditor` tem só `production.read`; `catalog_manager`, `materials_manager`, `inventory_manager`, `procurement_manager` e `customer_manager` não têm nenhuma; as permissões anteriores de cada papel não mudam (FR-028)
- [X] T007 Implementar em `src/identity.rs` `Permission::ProductionRead|ProductionManage` e atribuí-las conforme research.md R11, até T006 passar
- [X] T008 [P] Testes (Red) de value objects e estados em `tests/unit/production.rs`: data-model.md › production.OrderQuantity (0 e 1.000.001 recusados; 1 e 1.000.000 aceitos), data-model.md › production.OrderNote e data-model.md › production.CancellationReason (vazio, só espaços, espaços nas pontas, caracteres de controle e acima do limite recusados), data-model.md › production.OrderNumber (0 recusado), data-model.md › production.ProductionOrderStatus e data-model.md › production.OperationStatus com as chaves de texto do contrato e a tabela completa de `can_transition_to` (todas as transições da tabela aceitas; todas as outras recusadas)
- [X] T009 Implementar em `src/production.rs` os IDs (data-model.md › production.ProductionOrderId, data-model.md › production.StandardCostRef), os value objects e estados de T008 e `ProductionError` (validação, `InvalidTransition`, `StaleRevision`, `SpecificationNotCurrent`) e data-model.md › production.TransitionOutcome, sem `sqlx`, `axum`, `presentation` nem `async fn`, até T008 passar
- [X] T010 [P] Testes (Red) de domínio da reserva em `tests/unit/inventory/reservation.rs`: data-model.md › inventory::reservation.MaterialAvailability (`available = on_hand − reserved`, negativo permitido); data-model.md › inventory::reservation.ReservationRequest (todos com disponível ≥ necessidade → `Ok`; um material faltando → `Err` com a lista completa de faltas `{material_id, required, available, shortage}`; disponível negativo vira falta igual à necessidade + |disponível|); data-model.md › inventory::reservation.ReservationOrigin e data-model.md › inventory::reservation.MaterialReservationStatus com chaves `production_order`, `active`, `released`
- [X] T011 Implementar `src/inventory/reservation.rs` (tipos de T010, sem I/O), até T010 passar
- [X] T012 [P] Testes (Red) de migration em `tests/integration/migrations.rs`: a 0026 aplica sobre a base existente; as tabelas e índices de data-model.md › production_order_counters, production_orders, production_order_materials, production_order_operations e inventory_material_reservations existem; `audit_events` aceita as ações e o tipo de data-model.md › Auditoria e continua aceitando todos os valores anteriores; as FKs compostas recusam variante, versão, material, centro, máquina e custo padrão de outro tenant; recusam remover isoladamente variante, versão, material, centro, máquina e custo padrão referenciados; a unicidade recusa número repetido na loja, chave de idempotência repetida na loja, material repetido no snapshot e segunda reserva da mesma origem e material; a remoção do tenant inteiro apaga as tabelas novas em cascata (checks e gatilhos de cada regra ficam nas histórias, T020, T031 e T040)
- [X] T013 Escrever `migrations/0026_production.sql` com as cinco tabelas, colunas e tipos, chaves primárias e únicas, FKs compostas (`CASCADE` só a partir de `tenants` e da ordem para o snapshot; `RESTRICT`/`NO ACTION` para variante, versão, material, centro, máquina, custo padrão e usuários), índices com `tenant_id` e a ampliação das constraints de auditoria (lista vigente copiada da 0025), implementando cada coluna citada — data-model.md › production_order_counters.tenant_id, data-model.md › production_order_counters.next_number; data-model.md › production_orders.id, data-model.md › production_orders.tenant_id, data-model.md › production_orders.number, data-model.md › production_orders.variant_id, data-model.md › production_orders.specification_version_id, data-model.md › production_orders.specification_version_number, data-model.md › production_orders.quantity, data-model.md › production_orders.due_date, data-model.md › production_orders.note, data-model.md › production_orders.status, data-model.md › production_orders.revision, data-model.md › production_orders.standard_cost_id, data-model.md › production_orders.idempotency_key, data-model.md › production_orders.created_by_user_id, data-model.md › production_orders.created_at, data-model.md › production_orders.planned_by_user_id, data-model.md › production_orders.planned_at, data-model.md › production_orders.released_by_user_id, data-model.md › production_orders.released_at, data-model.md › production_orders.cancelled_by_user_id, data-model.md › production_orders.cancelled_at, data-model.md › production_orders.cancellation_reason, data-model.md › production_orders.updated_at; data-model.md › production_order_materials.tenant_id, data-model.md › production_order_materials.order_id, data-model.md › production_order_materials.position, data-model.md › production_order_materials.material_id, data-model.md › production_order_materials.kind, data-model.md › production_order_materials.base_quantity, data-model.md › production_order_materials.base_unit_code, data-model.md › production_order_materials.planned_loss_percent, data-model.md › production_order_materials.required_quantity; data-model.md › production_order_operations.id, data-model.md › production_order_operations.tenant_id, data-model.md › production_order_operations.order_id, data-model.md › production_order_operations.sequence, data-model.md › production_order_operations.name, data-model.md › production_order_operations.work_center_id, data-model.md › production_order_operations.machine_id, data-model.md › production_order_operations.setup_minutes, data-model.md › production_order_operations.per_unit_minutes, data-model.md › production_order_operations.planned_minutes, data-model.md › production_order_operations.status; data-model.md › inventory_material_reservations.id, data-model.md › inventory_material_reservations.tenant_id, data-model.md › inventory_material_reservations.material_id, data-model.md › inventory_material_reservations.origin_kind, data-model.md › inventory_material_reservations.origin_id, data-model.md › inventory_material_reservations.quantity, data-model.md › inventory_material_reservations.status, data-model.md › inventory_material_reservations.created_by_user_id, data-model.md › inventory_material_reservations.created_at, data-model.md › inventory_material_reservations.released_by_user_id, data-model.md › inventory_material_reservations.released_at, data-model.md › inventory_material_reservations.release_reason ; os checks de faixa/escala/coerência e os gatilhos entram por TDD em T021, T032 e T041 — até T012 passar
- [X] T014 Definir em `src/production/application.rs` a porta `ProductionRepository` (operações de US2–US5: `create_order`, `update_draft`, `refresh_specification`, `plan_order`, `release_order`, `cancel_order`, `get_order`, `list_orders`, `order_availability`) com `ProductionRepositoryError`, `ProductionApplicationError` com `ConflictKind` (`InvalidTransition`, `StaleRevision`, `NoCurrentSpecification`, `SpecificationNotCurrent`, `ArchivedVariant`, `InactiveReference`, `NoStandardCost`, `InsufficientAvailability`, `NotPlanned`, `IdempotencyKeyReused`) e `ProductionService::new(identity, repository)`; compor `PgProductionRepository` e o serviço em `src/bootstrap.rs` e montar o router de `src/presentation/production.rs` ainda sem rotas. Até a tarefa de infraestrutura de cada história, os métodos ainda não implementados devolvem `Err(ProductionRepositoryError::Storage)` (nunca `panic!`, `todo!` ou `unimplemented!`), e nenhuma rota os expõe; ao fim da Fase 7 nenhum desses retornos provisórios pode restar (verificado pelos testes HTTP de todas as rotas e por revisão em T052)

**Checkpoint**: permissões, domínio base, estrutura do schema e composição prontos

---

## Phase 4: User Story 2 - Criar e planejar uma ordem de produção (Priority: P1) 🎯 MVP

**Goal**: criar rascunho, editar, atualizar especificação e planejar congelando o snapshot (FR-004 a FR-012, FR-022, FR-023)

**Independent Test**: criar ordem para variante com versão vigente, editar, planejar e conferir que o snapshot não muda depois de aprovar nova versão

- [X] T015 [P] [US2] Testes (Red) de domínio em `tests/unit/production.rs`: `ProductionOrder::draft` nasce `draft` com `revision = 1`; `edit` e `refresh_specification` só em `draft`, conferem e incrementam `revision` (`StaleRevision` com número antigo); `plan` exige versão apontada = vigente (`SpecificationNotCurrent`), gera data-model.md › production.PlannedMaterial com `required_quantity` = ceil6(base × (100 + perda) × q / 100) (1,25 m, 5%, 50 un → 65,625; 0,333333, 2,5%, 7 un → 2,391664275 arredondado para cima a 2,391665) e data-model.md › production.PlannedOperation com `planned_minutes = setup + per_unit × q` e estado `pending`; `plan` fora de `draft` → `InvalidTransition`; data-model.md › production.SpecificationSource sem itens ou operações recusado
- [X] T016 [US2] Implementar em `src/production.rs` `ProductionOrder` (data-model.md › production.ProductionOrder), `draft`, `edit`, `refresh_specification`, `plan` e o cálculo do snapshot, até T015 passar
- [X] T017 [P] [US2] Testes (Red) de aplicação com fakes em `tests/unit/production/application.rs`: criar, editar, atualizar especificação e planejar exigem `production.read` + `production.manage` (`owner`, `administrator`, `production_manager` passam; `auditor` e os demais papéis → `Forbidden`); tenant vem da sessão; erros do repositório (`NotFound`, conflitos) mapeados para `ProductionApplicationError` sem mudar a ordem; criação repetida com a mesma chave devolve a original e com pedido diferente → `IdempotencyKeyReused`
- [X] T018 [US2] Implementar em `src/production/application.rs` os casos de uso `create_order`, `update_draft`, `refresh_specification` e `plan_order`, até T017 passar
- [X] T019 [P] [US2] Testes (Red) HTTP + PostgreSQL em `tests/integration/production_api.rs`: `POST /orders` → `201`, `draft`, número 1 e depois 2 (data-model.md › production_orders.number), `specification_version_id` da vigente; variante arquivada → `409 archived_variant`; variante sem versão vigente → `409 no_current_specification`; mesma `Idempotency-Key` e corpo → mesmo `id` e um único evento `production.order.created`; mesma chave com outro corpo → `409 idempotency_key_reused`; `PUT` com `revision` atual → `200` e `revision` + 1, com `revision` antigo → `409 stale_revision`; `plan` → `200`, `planned`, `materials` e `operations` conforme quickstart.md §3.1; aprovar nova versão depois → ordem inalterada (SC-003); rascunho com versão obsoleta → `plan` `409 specification_not_current` e `refresh-specification` resolve; `PUT`/`plan` em ordem planejada → `409 invalid_transition`; quantidade 0, observação vazia ou corpo com campo extra → `422`; eventos `updated`, `specification_refreshed`, `planned` gravados
- [X] T020 [P] [US2] Testes (Red) de constraints e gatilhos de ordem e snapshot em `tests/integration/migrations.rs`: checks de data-model.md › production_orders.specification_version_number, data-model.md › production_orders.quantity, data-model.md › production_orders.due_date, data-model.md › production_orders.note, data-model.md › production_orders.status, data-model.md › production_orders.revision e dos pares de autoria (planned/released/cancelled `NULL` juntos; trio de cancelamento presente ⇔ `status = cancelled`); recusa mudar `variant_id`, `quantity`, `due_date`, `note`, `specification_version_id` ou `specification_version_number` fora de `draft`; recusa transição fora da tabela (ex.: `draft → released`, `cancelled → draft`); recusa `DELETE` de ordem; checks de data-model.md › production_order_materials.position, data-model.md › production_order_materials.base_unit_code, data-model.md › production_order_materials.base_quantity, data-model.md › production_order_materials.planned_loss_percent, data-model.md › production_order_materials.required_quantity, data-model.md › production_order_materials.kind e data-model.md › production_order_operations.sequence, data-model.md › production_order_operations.name, data-model.md › production_order_operations.setup_minutes, data-model.md › production_order_operations.per_unit_minutes, data-model.md › production_order_operations.planned_minutes, data-model.md › production_order_operations.status; recusa `UPDATE`/`DELETE` de linhas de materiais; recusa `DELETE` de operação e `UPDATE` de operação que não seja de `status` por transição válida; a remoção do tenant continua em cascata
- [X] T021 [US2] Acrescentar à `migrations/0026_production.sql` os checks e gatilhos de T020 (técnica `pg_trigger_depth() > 1` para a cascata do tenant, como a 0025), até T020 passar
- [X] T022 [US2] Implementar em `src/production/infrastructure.rs` `create_order` (contador por loja com `INSERT ... ON CONFLICT DO NOTHING` + `UPDATE ... RETURNING`, research.md R7; `pg_advisory_xact_lock` da chave e verificação de idempotência antes das regras, R8; `variant_status_on_connection` e `current_specification_on_connection`), `update_draft`, `refresh_specification` e `plan_order` (lock `FOR UPDATE` da ordem, `revision`, `material_base_units_on_connection`, inserção do snapshot) e `get_order` (ordem, snapshot e reservas em lote), com auditoria por `record_audit_event_on_connection` na mesma transação (R14)
- [X] T023 [US2] Implementar em `src/presentation/production.rs` `POST /orders`, `GET /orders/{order_id}`, `PUT /orders/{order_id}`, `POST /orders/{order_id}/refresh-specification` e `POST /orders/{order_id}/plan` com DTOs de contracts/production.yaml (`deny_unknown_fields`, decimais como texto, ordem `401` → `403` → `422` → chave → `404` → `409`) e os códigos refinados, até T019 passar

**Checkpoint**: ordens criadas, editadas e planejadas com snapshot imutável

---

## Phase 5: User Story 3 - Liberar a ordem reservando materiais (Priority: P1)

**Goal**: liberação com reserva tudo-ou-nada no Inventory, sem reserva excessiva sob concorrência, e padrão congelado (FR-013 a FR-019a, FR-021, FR-025a)

**Independent Test**: liberações concorrentes com saldo para uma só → exatamente uma liberada; saldo físico inalterado

- [X] T024 [P] [US3] Testes (Red) de domínio em `tests/unit/production.rs`: `release(standard_cost_id)` só de `planned` → `Applied` (de `released` → `Ok(AlreadyInState)` sem alterar nada; demais → `InvalidTransition`) e define `standard_cost_id` uma única vez
- [X] T025 [US3] Implementar `release` em `src/production.rs`, até T024 passar
- [X] T026 [P] [US3] Testes (Red) de aplicação com fakes em `tests/unit/production/application.rs`: liberar e consultar disponibilidade exigem as permissões (`auditor` lê disponibilidade, não libera); conflitos `ArchivedVariant`, `InactiveReference`, `NoStandardCost`, `InsufficientAvailability`, `NotPlanned` repassados; liberação repetida devolve a ordem sem nova chamada de reserva
- [X] T027 [US3] Implementar em `src/production/application.rs` `release_order` e `order_availability`, até T026 passar
- [X] T028 [P] [US3] Implementar em `src/costing/infrastructure.rs` `pub(crate) async fn current_standard_cost_id_on_connection(connection, tenant_id, variant_id) -> Result<Option<StandardCostId>, sqlx::Error>` (lê só o ponteiro de `costing_variant_cost_headers`, sem valores; research.md R2, R9)
- [X] T029 [US3] Implementar em `src/inventory/reservation_infrastructure.rs` `reserve_materials_on_connection` (linhas de saldo garantidas e travadas `FOR UPDATE` em ordem de `material_id`, soma das reservas ativas em lote, `ReservationRequest::evaluate`, inserção em lote; devolve as faltas sem gravar) e `material_availability_on_connection` (saldo, reservado total e da própria origem, sem lock), conforme research.md R5
- [X] T030 [P] [US3] Testes (Red) HTTP + PostgreSQL em `tests/integration/production_api.rs`: disponibilidade de ordem planejada (necessidade, saldo, reservado por outras, para a ordem, disponível, falta, `releasable`) e `409 not_planned` em rascunho; liberar → `200`, `released`, reservas ativas, `standard_cost_id` preenchido, saldo físico inalterado (consulta de saldo existente) e disponibilidade reduzida exatamente pelo reservado (SC-002); falta → `409 insufficient_availability` sem reservas e ordem `planned`; sem padrão → `409 no_standard_cost`; material inativo → `409 inactive_reference`; variante arquivada → `409 archived_variant`; um único evento `production.order.released` gravado; liberar de novo → `200` igual, sem nova reserva nem evento; concorrência (SC-001): N ordens planejadas cujo total excede o saldo liberadas ao mesmo tempo (tarefas `tokio` com `Barrier`) → total reservado ≤ saldo, só as que cabem liberadas, demais `409 insufficient_availability`, nenhuma `500`; duas liberações simultâneas da mesma ordem → uma reserva por material; fixar novo padrão depois → `standard_cost_id` da ordem não muda; nenhuma resposta tem campos de custo (FR-029)
- [X] T031 [P] [US3] Testes (Red) de constraints e gatilhos de reserva e liberação em `tests/integration/migrations.rs`: checks de data-model.md › inventory_material_reservations.quantity, data-model.md › inventory_material_reservations.origin_kind, data-model.md › inventory_material_reservations.status e do trio de liberação (`NULL` juntos ⇔ `active`; data-model.md › inventory_material_reservations.release_reason 1–500); recusa `released → active`, qualquer outro `UPDATE` e `DELETE` de reserva; check de data-model.md › production_orders.standard_cost_id não nulo em `released`/`in_progress`/`paused`/`completed`/`closed`; recusa alterar `standard_cost_id` depois de definido
- [X] T032 [US3] Acrescentar à `migrations/0026_production.sql` os checks e gatilhos de T031, até T031 passar
- [X] T033 [US3] Implementar em `src/production/infrastructure.rs` `release_order` (ordem das verificações de research.md R10: lock da ordem, idempotência no estado, `variant_status_on_connection`, `lock_material_active_on_connection`, `work_center_status_on_connection`, `machine_profile_on_connection`, `current_standard_cost_id_on_connection`, `reserve_materials_on_connection`, atualização da ordem e auditoria `production.order.released`; a trilha das reservas fica nas próprias linhas, research.md R14) e `order_availability`
- [X] T034 [US3] Implementar em `src/presentation/production.rs` `GET /orders/{order_id}/availability` e `POST /orders/{order_id}/release`, até T030 passar

**Checkpoint**: gate do ciclo — liberação com reserva sem excesso sob concorrência

---

## Phase 6: User Story 4 - Cancelar uma ordem e liberar as reservas (Priority: P1)

**Goal**: cancelamento em `draft`/`planned`/`released` com liberação idempotente das reservas (FR-020, FR-021)

**Independent Test**: liberar, cancelar duas vezes e conferir disponibilidade restaurada e um único evento

- [X] T035 [P] [US4] Testes (Red) de domínio em `tests/unit/production.rs`: `cancel(reason)` de `draft`, `planned` e `released` → `cancelled`; de `cancelled` → `Ok(AlreadyInState)`; de `in_progress`, `paused`, `completed`, `closed` → `InvalidTransition`
- [X] T036 [US4] Implementar `cancel` em `src/production.rs`, até T035 passar
- [X] T037 [P] [US4] Testes (Red) de aplicação com fakes em `tests/unit/production/application.rs`: cancelar exige as permissões; repetição devolve a ordem sem nova liberação
- [X] T038 [US4] Implementar `cancel_order` em `src/production/application.rs` e `release_reservations_on_connection` em `src/inventory/reservation_infrastructure.rs` (research.md R5), até T037 passar
- [X] T039 [P] [US4] Testes (Red) HTTP + PostgreSQL em `tests/integration/production_api.rs`: cancelar rascunho e planejada → `200 cancelled` com motivo; um evento `production.order.cancelled` por cancelamento efetivo; cancelar liberada → reservas `released` (motivo = motivo do cancelamento) e disponibilidade igual à anterior à liberação (SC-002); repetir → `200` igual, sem novo evento nem nova liberação (SC-005); editar/planejar/liberar cancelada → `409 invalid_transition`; motivo vazio ou acima de 500 → `422`; liberação e cancelamento simultâneos da mesma ordem → nenhuma reserva ativa em ordem cancelada
- [X] T040 [P] [US4] Testes (Red) de constraints em `tests/integration/migrations.rs`: check de conteúdo de data-model.md › production_orders.cancellation_reason (vazio, só espaços, espaços nas pontas e acima de 500 caracteres recusados) e de data-model.md › inventory_material_reservations.release_reason com as mesmas regras; transição `released → cancelled` aceita pelo gatilho com reservas liberadas na mesma transação; `in_progress → cancelled` recusada
- [X] T041 [US4] Acrescentar à `migrations/0026_production.sql` os checks de conteúdo de `cancellation_reason` e `release_reason` (1–500 caracteres, `btrim(x) = x`, não vazio), até T040 passar
- [X] T042 [US4] Implementar em `src/production/infrastructure.rs` `cancel_order` (lock da ordem, idempotência no estado, `release_reservations_on_connection` na mesma transação, auditoria `production.order.cancelled`) e em `src/presentation/production.rs` `POST /orders/{order_id}/cancel`, até T039 passar

**Checkpoint**: ciclo de vida do Ciclo 20 completo

---

## Phase 7: User Story 5 - Consultar ordens e disponibilidade de materiais (Priority: P2)

**Goal**: lista filtrada e paginada, disponibilidade por material no Inventory, matriz entre tenants e permissões (FR-024 a FR-030)

**Independent Test**: filtros retornam só ordens da loja; disponibilidade por material reflete saldo e reservas; recurso de outro tenant → `404` idêntico

- [X] T043 [P] [US5] Testes (Red) de aplicação com fakes em `tests/unit/production/application.rs` (listar exige `production.read`; `limit` > 100 ou `offset` > 10.000 → validação) e em `tests/unit/inventory/application.rs` (disponibilidade por material exige `inventory.stock.read`; `production_manager` → `Forbidden`; `inventory_manager` e `auditor` passam)
- [X] T044 [US5] Implementar `list_orders` em `src/production/application.rs` e o caso de uso de disponibilidade por material em `src/inventory/application.rs` (porta de leitura própria do Inventory implementada em `src/inventory/reservation_infrastructure.rs`), até T043 passar
- [X] T045 [P] [US5] Testes (Red) HTTP + PostgreSQL em `tests/integration/production_api.rs` (lista por `status`, `variant_id`, `due_from`/`due_to`, ordenada por número decrescente, paginada; `limit` 101, `offset` 10.001 e `due_from` > `due_to` → `422`) e em `tests/integration/inventory_api.rs` (`GET /api/v1/admin/inventory/materials/{id}/availability`: saldo, reservado, disponível e reservas ativas com origem; material sem movimento → `on_hand` 0; saída manual que deixa o saldo abaixo do reservado é aceita como antes e `available` fica negativo; nova liberação do material → `409 insufficient_availability` (FR-024); respostas existentes de saldo e movimento inalteradas)
- [X] T046 [US5] Implementar em `src/production/infrastructure.rs` `list_orders` (índices de data-model.md › production_orders) e em `src/presentation/production.rs` `GET /orders`; implementar a rota de disponibilidade em `src/presentation/inventory.rs`, até T045 passar
- [X] T047 [P] [US5] Testes HTTP em `tests/integration/production_api.rs`: matriz entre tenants (SC-004) — todas as rotas de Production com ordem ou variante de outro tenant e a disponibilidade com material de outro tenant → `404` idêntico ao de ID inexistente, sem alterar nada; permissões — `auditor` `200` nas leituras e `403` nas escritas; `inventory_manager`, `catalog_manager`, `materials_manager`, `procurement_manager`, `customer_manager` → `403` em Production; `401` sem sessão
- [X] T048 [P] [US5] Teste arquitetural em `tests/integration/architecture_boundaries.rs`: `src/production*` não cita tabelas de outros contextos (`catalog_`, `engineering_`, `materials`, `resources_`, `costing_`, `inventory_`) nem importa `axum`/`sqlx` no domínio; `src/inventory/reservation.rs` puro; rotas de Production só sob `/api/v1/admin/production`

**Checkpoint**: contrato completo e protegido

---

## Phase 8: Polish & Cross-Cutting Concerns

- [X] T049 [P] Publicar `docs/openapi-admin-production.yaml` a partir de contracts/production.yaml e acrescentar a rota e o schema de contracts/inventory-availability.yaml a `docs/openapi-admin-inventory.yaml`, alinhados aos DTOs implementados; `python scripts/validate-openapi.py`
- [X] T050 [P] Atualizar `docs/saida-parte-1-admin.md` (Ciclo 20: rotas, permissões, reservas, decisões) e o README se houver lista de alvos de teste
- [X] T051 Executar quickstart.md (§1 a §4) e corrigir o que falhar
- [X] T052 Revisão final: nenhum retorno provisório `Storage` de T014 restante; nenhum `unwrap`/`expect`/`panic!` em caminho de entrada, banco ou configuração; logs sem PII; transações sem I/O externo
- [X] T053 Rodar os gates do CI: `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo check --locked`, `cargo test --locked`, `cargo audit`, `python scripts/validate-openapi.py`; só então marcar P1-95..P1-99 como `[x]` em `docs/backend_parte_1_admin.md`

---

## Phase 9: Convergence

- [X] T054 [US5] Fazer `GET /api/v1/admin/inventory/materials/{material_id}/availability` com identificador malformado seguir `401 → 403 → 422` (FR-027; `contracts/inventory-availability.yaml` lista `422`): teste em `tests/integration/production_api.rs` (anônimo `401`, `production_manager` `403`, `inventory_manager` `422`) e em `tests/unit/inventory/application.rs`; `InventoryService::reject_malformed_material_availability` em `src/inventory/application.rs`; `PathRejection` no handler de `src/presentation/inventory.rs`; `422` em `docs/openapi-admin-inventory.yaml` (decisão D21)

## Dependencies & Execution Order

### Phase Dependencies

- **Setup (Phase 1)** → **US1/ADR (Phase 2)** → **Foundational (Phase 3)** → **US2 (Phase 4)** → **US3 (Phase 5)** → **US4 (Phase 6)** → **US5 (Phase 7)** → **Polish (Phase 8)**

### User Story Dependencies

- **US1**: bloqueia todo código (decisão antes da implementação).
- **US2**: depende da Foundational.
- **US3**: depende de US2 (precisa de ordem planejada).
- **US4**: depende de US3 para o cancelamento de liberada (rascunho/planejada só dependem de US2).
- **US5**: depende de US2–US4 para listar e para a matriz completa; a disponibilidade por material depende de US3.

### Within Each User Story

- Teste (Red) → implementação mínima (Green) → refatoração; domínio → aplicação → migration → infraestrutura → HTTP.

### Parallel Opportunities

- T006, T008, T010, T012 em paralelo; em cada história, os testes [P] de domínio, aplicação, HTTP e migration podem ser escritos em paralelo antes das implementações.

---

## Parallel Example: User Story 3

```bash
Task: "Testes (Red) de domínio de release em tests/unit/production.rs"            # T024
Task: "Testes (Red) de aplicação em tests/unit/production/application.rs"          # T026
Task: "Testes (Red) HTTP + PostgreSQL em tests/integration/production_api.rs"      # T030
Task: "Testes (Red) de constraints em tests/integration/migrations.rs"             # T031
```

---

## Implementation Strategy

### MVP First

1. Setup + ADR + Foundational.
2. US2 (criar e planejar) → validar.
3. US3 (liberar com reserva) → validar o gate do ciclo.

### Incremental Delivery

US4 (cancelar) e US5 (consultas, disponibilidade por material, matriz e permissões) completam o contrato; Polish publica OpenAPI, documentação e roda os gates.

---

## Notes

- Nenhum commit, push ou branch novo é feito pelas tarefas; o usuário decide depois da revisão.
- Não remover nem enfraquecer testes existentes.
