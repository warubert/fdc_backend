---

description: "Tasks do Ciclo 16 — escopo industrial e valorização do estoque"
---

# Tasks: Escopo industrial e valorização do estoque

**Input**: Design documents from `/specs/001-industrial-scope-valuation/`

**Prerequisites**: [plan.md](plan.md), [spec.md](spec.md), [research.md](research.md), [data-model.md](data-model.md), [contracts/inventory-valuation.yaml](contracts/inventory-valuation.yaml), [quickstart.md](quickstart.md)

**Tests**: obrigatórios. O AGENTS.md exige TDD (Red-Green-Refactor): cada tarefa de teste é escrita e executada antes da implementação correspondente, e deve falhar pelo motivo esperado. Corpos de teste ficam em `tests/` (unitários em `tests/unit/` espelhando `src/`; integração em `tests/integration/`, registrada em `Cargo.toml`).

**Organization**: tarefas agrupadas por história. US5 (decisões) vem antes de qualquer código, inclusive da fase Foundational, porque o AGENTS.md exige ADR antes da implementação (P1-75/P1-76).

## Format: `[ID] [P?] [Story] Description`

- **[P]**: pode rodar em paralelo (arquivos diferentes, sem dependência pendente)
- **[Story]**: história da spec (US1…US5)
- Citações de campo usam `data-model.md` › `Entidade.campo`

---

## Phase 1: Setup

**Purpose**: alvos de teste e esqueleto de módulos

- [X] T001 Registrar o alvo de integração `inventory_valuation_api` (path `tests/integration/inventory_valuation_api.rs`) em `Cargo.toml` e criar o arquivo com o helper de setup (tenant, usuários por papel, `TEST_DATABASE_URL`), seguindo `tests/integration/inventory_api.rs`
- [X] T002 [P] Criar `src/inventory/valuation.rs` vazio e `tests/unit/inventory/valuation.rs` vazio, com `pub mod valuation;` em `src/inventory.rs` e o `#[cfg(test)] #[path = "../../tests/unit/inventory/valuation.rs"] mod tests;`, de modo que o crate compile entre T002 e T010

---

## Phase 2: User Story 5 - Registrar a decisão de escopo industrial (Priority: P1) ⚠️ bloqueante

**Goal**: ADR-017 e ADR-018 publicados e documentos coerentes (FR-001–FR-003)

**Independent Test**: cada item do aceite de P1-75 e P1-76 tem decisão e alternativas no ADR correspondente

> Mudança documental: a verificação é objetiva (checklist do aceite e coerência entre documentos), sem teste artificial.

- [X] T003 [P] [US5] Escrever `docs/decisions/ADR-017-escopo-industrial-parte-1.md`: donos, ordem dos ciclos, exclusões e dependência da Parte 2 no gate do Ciclo 22 (clarificações da spec), papéis futuros adiados para cada ciclo, alternativas (research.md R9)
- [X] T004 [P] [US5] Escrever `docs/decisions/ADR-018-valorizacao-estoque.md` com R1–R8 e R10 do research.md e as clarificações da spec sobre papéis com permissão de custo, consultas exigindo custo + leitura de estoque (matriz do data-model §7), saldo antigo sem custo, arredondamento e reavaliação, incluindo a restrição para a Parte 2 de não expor custo em rotas públicas (FR-017), declarando que altera o ADR-008 e complementa o ADR-003
- [X] T005 [US5] Adicionar nota "Alterado por ADR-018" em `docs/decisions/ADR-008-fornecedores-compras-recebimentos.md` e nota da nova permissão em `docs/decisions/ADR-003-autorizacao-equipe-auditoria.md`
- [X] T006 [US5] Atualizar o handoff da Parte 2 (depende do gate do Ciclo 22) em `docs/backend_parte_1_admin.md`, `docs/backend_parte_2_loja.md` (pré-requisito) e `docs/arquitetura_plano.md`, e marcar P1-75/P1-76 como `[x]` só depois de revisar T003–T005
- [X] T007 [US5] Verificar a coerência: `grep` por "produção/BOM" e "fora" em `docs/` e `.specify/memory/constitution.md`, sem contradição com o ADR-017

**Checkpoint**: decisões registradas; nenhum código de produção foi escrito antes deste ponto

---

## Phase 3: Foundational (Blocking Prerequisites)

**Purpose**: permissão, regras puras de custo médio e schema, usados por todas as histórias

**⚠️ CRITICAL**: começa só depois dos ADRs da Fase 2; nenhuma história de implementação (US1–US4) começa antes desta fase

- [X] T008 [P] Teste (Red): a matriz de papéis concede `inventory.costs.read` a `owner`, `administrator`, `auditor`, `inventory_manager` e `procurement_manager`, e não a `catalog_manager`, `materials_manager` e `customer_manager`, em `tests/unit/identity.rs`
- [X] T009 Implementar `Permission::InventoryCostsRead` (`inventory.costs.read`) e incluí-la nas listas de papéis em `src/identity.rs` (data-model.md › Permissão) até T008 passar
- [X] T010 [P] Testes (Red) das regras puras em `tests/unit/inventory/valuation.rs`: entrada com custo (US1 cenários 1–2), saída e ajuste negativo (US2 cenário 1), saída que zera levando o restante, ajuste positivo pelo custo médio, entrada sem custo em item valorizado pelo custo médio, `unit_cost` em saída ou ajuste negativo recusado (FR-007), retorno após saldo zero (FR-011), 100 ÷ 3 m (33,333333 / 33,33 / 66,67), item sem custo com movimento sem custo, valorização automática (10 m + 30 m a R$ 24,00 = R$ 960,00), valorização manual, reavaliação (R$ 960,00 → R$ 880,00, custo médio 22,000000) e recusas (`NoCost`, `AlreadyValued`, `EmptyStock`, valor negativo, escala acima do limite)
- [X] T011 Implementar em `src/inventory/valuation.rs` o value object `Valuation`, `EntryCost` (`UnitCost` | `Value`), `ValuedDelta` e `ValuationError`, com arredondamento `MidpointNearestEven` (research.md R3), respeitando data-model.md › Saldo valorizado.stock_value, Saldo valorizado.average_unit_cost, Movimento valorizado.unit_cost e Movimento valorizado.value_delta, até T010 passar
- [X] T012 [P] Testes (Red) de migration em `tests/integration/migrations.rs`: a 0021 aplica sobre base com movimentos antigos sem alterá-los (campos novos `NULL`), e as constraints recusam: valor sem custo médio (data-model.md › Saldo valorizado.stock_value / Saldo valorizado.average_unit_cost), saldo zero com valor ≠ 0, escala acima do limite (data-model.md › Movimento valorizado.unit_cost, Movimento valorizado.value_delta, Movimento valorizado.stock_value_after, Movimento valorizado.average_unit_cost_after), `unit_cost` sem `value_delta`, valorização `manual` sem `idempotency_key` e `automatic` sem `origin_movement_id` (data-model.md › Valorização do saldo existente.source / .idempotency_key / .origin_movement_id), segunda valorização do mesmo item, reavaliação com `value_delta` ≠ `value_after − value_before` ou motivo vazio (data-model.md › Reavaliação.value_delta / Reavaliação.reason), e referência a item de outro tenant
- [X] T013 Criar `migrations/0021_inventory_valuation.sql`: colunas e CHECKs nos saldos e movimentos (data-model.md §1–§2), `UNIQUE (tenant_id, id)` em `inventory_stock_movements`, as tabelas `inventory_stock_opening_valuations`, `inventory_material_stock_opening_valuations` (data-model.md › Valorização do saldo existente.quantity / .unit_cost / .value / .idempotency_key / .origin_movement_id), `inventory_stock_revaluations`, `inventory_material_stock_revaluations` (data-model.md › Reavaliação.quantity / .value_before / .value_after / .value_delta / .average_unit_cost_after / .reason / .idempotency_key), com FKs compostas e índices por `tenant_id`, até T012 passar

**Checkpoint**: permissão, regras de domínio e schema prontos

---

## Phase 4: User Story 1 - Recebimento de compra atualiza o custo do material (Priority: P1) 🎯 MVP

**Goal**: recebimento valoriza a entrada com frete e desconto rateados (FR-005, FR-008, FR-012a, FR-013, FR-014)

**Independent Test**: dois recebimentos com preços diferentes produzem custo médio R$ 23,00/m e valor R$ 920,00; repetição idempotente sem efeito; concorrência igual ao resultado serial

### Tests for User Story 1 ⚠️

- [X] T014 [P] [US1] Teste (Red) do valor de aquisição da linha (`round2(qty × unit_cost × total / subtotal)`, subtotal zero → 0,00, unidade não-base) em `tests/unit/procurement.rs`
- [X] T015 [P] [US1] Teste de integração (Red) em `tests/integration/procurement_api.rs`: recebimento valorizado (US1 cenários 1–3), repetição com a mesma chave sem mudar valor (cenário 4), material com saldo sem custo recebendo compra → valorização automática registrada com `origin_movement_id`
- [X] T016 [P] [US1] Teste de integração concorrente (Red) em `tests/integration/inventory_valuation_api.rs`: recebimentos e saídas simultâneos no mesmo material; saldo, valor e custo médio finais iguais ao resultado serial e `stock_value` = soma dos `value_delta` (SC-001, SC-002)

### Implementation for User Story 1

- [X] T017 [US1] Implementar o cálculo do valor de aquisição da linha recebida no domínio em `src/procurement.rs` (research.md R4) até T014 passar
- [X] T018 [US1] Estender `MaterialStockMovement` com custo de entrada opcional (`EntryCost`) em `src/inventory/material_stock.rs`, incluindo o custo na comparação de idempotência
- [X] T019 [US1] Em `record_material_movement_on_connection` (`src/inventory/infrastructure.rs`, ou `src/inventory/valuation_infrastructure.rs` se passar de cerca de 300 linhas), ler `stock_value`/`average_unit_cost` sob o `FOR UPDATE` existente, aplicar `Valuation`, gravar a valorização automática quando o item não tem custo (data-model.md › Valorização do saldo existente.origin_movement_id) e persistir data-model.md › Movimento valorizado.unit_cost / .value_delta / .stock_value_after / .average_unit_cost_after e Saldo valorizado.stock_value / .average_unit_cost
- [X] T020 [US1] Passar o valor calculado em T017 do recebimento para o Inventory em `src/procurement/infrastructure.rs`, na mesma transação, até T015 e T016 passarem

**Checkpoint**: recebimentos valorizam materiais (MVP)

---

## Phase 5: User Story 2 - Saídas e ajustes são valorizados (Priority: P1)

**Goal**: movimentos manuais de material e de variante carregam valor; `unit_cost` opcional (FR-004, FR-006, FR-006a, FR-007, FR-009, FR-010, FR-011)

**Independent Test**: saída de 5 m retira R$ 115,00 sem mudar o custo médio; ajuste positivo sem custo entra pelo custo médio; requisições antigas sem `unit_cost` continuam iguais

### Tests for User Story 2 ⚠️

- [X] T021 [P] [US2] Testes de aplicação (Red) com fakes em `tests/unit/inventory/application.rs` (novo; ligado por `#[path]` em `src/inventory/application.rs`): `unit_cost` exige `inventory.stock.adjust` + `inventory.costs.read` (`403` sem a segunda), `unit_cost` em saída ou ajuste negativo → validação, entrada sem custo em item valorizado → custo médio (FR-007)
- [X] T022 [P] [US2] Testes de integração (Red) em `tests/integration/inventory_api.rs`: US2 cenários 1–5 para variante e material, saída que zera e corpo de resposta inalterado para requisições sem `unit_cost` (SC-006)

### Implementation for User Story 2

- [X] T023 [US2] Estender `StockMovement` (variante) com custo de entrada opcional em `src/inventory.rs`, incluindo idempotência
- [X] T024 [US2] Aplicar `Valuation` em `record_movement` (variante) sob o lock do saldo em `src/inventory/infrastructure.rs`, com valorização automática (data-model.md › Valorização do saldo existente.source) e persistência de data-model.md › Movimento valorizado.unit_cost, Movimento valorizado.value_delta, Movimento valorizado.stock_value_after, Movimento valorizado.average_unit_cost_after, Saldo valorizado.stock_value e Saldo valorizado.average_unit_cost
- [X] T025 [US2] Autorização de `unit_cost` e repasse do custo nos casos de uso em `src/inventory/application.rs` até T021 passar
- [X] T026 [US2] Aceitar `unit_cost` opcional (string decimal, ≤ 6 casas; na unidade `unit_code` para material) em `MovementRequest` e `MaterialMovementRequest` em `src/presentation/inventory.rs`, sem mudar as respostas, até T022 passar

**Checkpoint**: todos os movimentos manuais são valorizados

---

## Phase 6: User Story 3 - Valorizar o estoque que já existe (Priority: P2)

**Goal**: valorização manual única e reavaliação (FR-012, FR-012b, FR-014)

**Independent Test**: item com saldo e sem custo é valorizado uma vez (repetição idempotente, segunda valorização `409`); reavaliação muda só o valor; histórico anterior intacto

### Tests for User Story 3 ⚠️

- [X] T027 [P] [US3] Testes de aplicação (Red) em `tests/unit/inventory/application.rs`: valorização e reavaliação exigem `inventory.stock.adjust` + `inventory.costs.read`; mapeamento de `AlreadyValued`/`NoCost`/`EmptyStock` para conflito e de motivo vazio para validação
- [X] T028 [P] [US3] Testes de integração (Red) em `tests/integration/inventory_valuation_api.rs`: `POST .../opening-valuation` e `POST .../revaluations` para variante e material (US3 cenários 1, 4 e 5), idempotência (mesma chave → `200` original; dados diferentes → `409`), reavaliação sem saldo/sem custo → `409`, valor negativo, igual ao atual ou sem motivo → `422`, `unit_code` não habilitado ou enviado para variante → `422`, e os movimentos anteriores à valorização continuam idênticos (mesmos campos, nenhum apagado — SC-003)

### Implementation for User Story 3

- [X] T029 [US3] Repositório: gravar a valorização manual (data-model.md › Valorização do saldo existente.idempotency_key / .quantity / .unit_cost / .value, com o valor calculado na unidade informada e o custo-base derivado) e a reavaliação (data-model.md › Reavaliação.*) sob o lock do saldo, com advisory lock na chave e auditoria via `insert_inventory_audit_on_connection`, em `src/inventory/infrastructure.rs` (ou `src/inventory/valuation_infrastructure.rs`)
- [X] T030 [US3] Casos de uso `value_existing_stock` e `revalue_stock` (variante e material) com portas na trait de repositório em `src/inventory/application.rs` até T027 passar
- [X] T031 [US3] Rotas `POST /api/v1/admin/inventory/{variants|materials}/{id}/opening-valuation` e `.../revaluations` com DTOs do contrato (`VariantOpeningValuationRequest`, `MaterialOpeningValuationRequest`, `RevaluationRequest`, `ValuationEntry`) em `src/presentation/inventory.rs` até T028 passar

**Checkpoint**: lojas existentes conseguem valorizar e corrigir o estoque

---

## Phase 7: User Story 4 - Consultar custo médio e estoque valorizado (Priority: P2)

**Goal**: consultas de valorização e histórico com permissão e isolamento (FR-015–FR-019)

**Independent Test**: números conferem após sequência conhecida; sem permissão → `403` e nenhum custo nas rotas atuais; outro tenant → `404` idêntico

### Tests for User Story 4 ⚠️

- [X] T032 [P] [US4] Testes de aplicação (Red) em `tests/unit/inventory/application.rs`: consultas exigem `inventory.costs.read` **e** `inventory.stock.read` (`403` sem qualquer uma das duas); limites de paginação
- [X] T033 [P] [US4] Testes de integração (Red) em `tests/integration/inventory_valuation_api.rs`: `GET /inventory/valuation` (filtros `item_kind`/`has_cost`, totais, itens "sem custo" com `has_cost=false` e campos `null`), `GET .../{id}/valuation`, `GET .../{id}/valuation/entries` (ordem e soma de `value_delta` = `stock_value`), `catalog_manager` → `403`, `procurement_manager` (custo sem leitura de estoque) → `403` nas consultas (US4 cenário 4), outro tenant → `404` idêntico ao inexistente (SC-004, SC-005) e varredura das respostas de saldo/movimento sem campos de custo

### Implementation for User Story 4

- [X] T034 [US4] Consultas de repositório (lista com totais, item, histórico em união por `occurred_at, id` — research.md R7) com índices existentes por `tenant_id` em `src/inventory/infrastructure.rs` (ou `src/inventory/valuation_infrastructure.rs`)
- [X] T035 [US4] Casos de uso de consulta com `require_permission(InventoryCostsRead)` e `require_permission(InventoryRead)` em `src/inventory/application.rs` até T032 passar
- [X] T036 [US4] Rotas `GET` de valorização e histórico com DTOs `ItemValuation`, `ValuationList` e `ValuationEntry` (valores como string decimal) em `src/presentation/inventory.rs` até T033 passar

**Checkpoint**: todas as histórias funcionam de forma independente

---

## Phase 8: Polish & Cross-Cutting Concerns

- [X] T037 [P] Incorporar o contrato em `docs/openapi-admin-inventory.yaml` (rotas de valorização, `unit_cost` em `StockMovementRequest`, versão de `info` incrementada) e em `docs/openapi-admin-materials.yaml` (`unit_cost` em `MaterialMovementRequest`); validar com `scripts/validate-openapi.py`
- [X] T038 [P] Teste arquitetural em `tests/integration/architecture_boundaries.rs`: `src/inventory/valuation.rs` não importa `sqlx`, `axum` nem `presentation`, e as rotas de valorização só existem sob `/api/v1/admin/inventory` (FR-017, research.md R10)
- [X] T039 [P] Atualizar `README.md` (comando do teste `inventory_valuation_api`) e `docs/saida-parte-1-admin.md` (APIs de valorização e permissão nova)
- [X] T040 Rodar a matriz entre tenants existente (`tests/integration/operations_api.rs` ou equivalente) incluindo as rotas novas
- [X] T041 Marcar P1-77 a P1-80 como `[x]` em `docs/backend_parte_1_admin.md` só depois dos aceites passarem
- [X] T042 Executar [quickstart.md](quickstart.md) e todos os gates do CI (`cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo check --locked`, `cargo test --locked`, `cargo audit`, `python scripts/validate-openapi.py`)

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup (1)** → **US5 / ADRs (2)** → **Foundational (3)** → **US1 (4)** → **US2 (5)** → **US3 (6)** → **US4 (7)** → **Polish (8)**
- O Setup só cria esqueleto e alvo de teste vazios; nenhuma regra é implementada antes dos ADRs

### User Story Dependencies

- **US1**: depende de US5 (Fase 2) e da Foundational (Fase 3)
- **US2**: depende da Fase 3; compartilha `src/inventory/infrastructure.rs` com US1 (T019 antes de T024, mesmo arquivo)
- **US3**: depende da Fase 3; usa as tabelas de valorização da T013
- **US4**: lê o que US1–US3 gravam; testável sozinho com dados criados pela API de movimentos

### Within Each User Story

- Testes escritos e falhando antes da implementação (Red → Green → Refactor)
- Domínio → repositório → caso de uso → handler

### Parallel Opportunities

- T008, T010 e T012 (arquivos de teste distintos); T003 e T004 (ADRs)
- Dentro de cada história, os testes marcados [P]
- T037, T038 e T039 no polish

---

## Parallel Example: User Story 1

```bash
Task: "T014 Teste do valor de aquisição em tests/unit/procurement.rs"
Task: "T015 Teste de recebimento valorizado em tests/integration/procurement_api.rs"
Task: "T016 Teste concorrente em tests/integration/inventory_valuation_api.rs"
```

---

## Implementation Strategy

### MVP First

1. Fase 1 + Fase 2 (US5, decisões) + Fase 3 (Foundational)
2. US1: recebimentos valorizados
3. **STOP and VALIDATE**: T015/T016 verdes, gates do CI

### Incremental Delivery

1. US1 → US2 (todos os movimentos com valor) → US3 (estoque existente) → US4 (consultas)
2. Cada história passa nos seus testes e nos gates do CI antes da próxima

---

## Notes

- Commits e push só quando o usuário pedir, depois de rodar todos os gates do CI
- Não marcar sessão do plano como concluída antes do aceite verificável
- Evitar conflito no mesmo arquivo: US1 → US2 em sequência por causa de `src/inventory/infrastructure.rs`

---

## Phase 9: Convergence

- [X] T043 Recusar com `409` uma chave de idempotência já usada por qualquer outra operação manual de valorização do tenant, inclusive entre variante e material (hoje `reject_key_of_other_operation` em `src/inventory/valuation_infrastructure.rs` só consulta a outra tabela do mesmo tipo de item, e a mesma chave passa ao ser reaproveitada de uma valorização de variante para uma de material). Cobrir com teste de integração (Red) em `tests/integration/inventory_valuation_api.rs`, per FR-014 (partial)
- [X] T044 Cobrir com teste (Red → verde) a decisão do ADR-018 de que valorização do saldo existente e reavaliação aceitam material inativo, enquanto movimentos de quantidade de material inativo continuam com `409`, em `tests/integration/inventory_valuation_api.rs` e/ou `tests/unit/inventory/application.rs`, per plan: ADR-018 › Material inativo (partial)
