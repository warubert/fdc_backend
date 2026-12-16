---

description: "Tasks do Ciclo 19 — custo estimado e custo padrão por variante"
---

# Tasks: Custo estimado e custo padrão por variante

**Input**: Design documents from `/specs/004-estimated-standard-cost/`

**Prerequisites**: [plan.md](plan.md), [spec.md](spec.md), [research.md](research.md), [data-model.md](data-model.md), [contracts/costing.yaml](contracts/costing.yaml), [quickstart.md](quickstart.md), [decisoes-autonomas.md](decisoes-autonomas.md)

**Tests**: obrigatórios. O AGENTS.md exige TDD (Red-Green-Refactor): cada tarefa de teste é escrita e executada antes da implementação correspondente e deve falhar pelo motivo esperado. Corpos de teste ficam em `tests/` (unitários em `tests/unit/` espelhando `src/`, ligados por `#[cfg(test)] #[path = "..."] mod tests;`; integração em `tests/integration/`, registrada em `Cargo.toml`).

**Organization**: tarefas agrupadas por história. US1 (ADR) vem antes de qualquer código, porque o AGENTS.md exige a decisão registrada antes da implementação (P1-90). US3 (taxa de overhead) vem antes de US2 porque a estimativa completa de US2 precisa de uma taxa de overhead cadastrável pela API; as duas são P1.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: pode rodar em paralelo (arquivos diferentes, sem dependência pendente)
- **[Story]**: história da spec (US1…US5)
- Citações de campo usam `data-model.md` › `Entidade.campo`

---

## Phase 1: Setup

**Purpose**: alvos de teste e esqueleto de módulos para o crate compilar entre as tarefas

- [X] T001 Registrar o alvo de integração `costing_api` (path `tests/integration/costing_api.rs`) em `Cargo.toml` e criar o arquivo com o helper de setup (tenants A e B, um usuário por papel, cliente HTTP autenticado, `TEST_DATABASE_URL`, identificadores exclusivos e limpeza) e fixtures criadas pelas APIs existentes (produto com variantes M, G e P e preços; variante arquivada; materiais de base `m` e `unit` valorizados por entrada com custo e um material sem custo; centros `CORTE`/`COST`/`ACAB` com taxas de mão de obra vigentes e um centro sem taxa; máquina `RETA-01` em `COST` com taxa vigente e uma máquina sem taxa; versão aprovada da ficha com itens `direct_material` e `packaging` e operações com e sem máquina e com preparação), seguindo `tests/integration/engineering_api.rs`
- [X] T002 [P] Criar `src/costing.rs`, `src/costing/application.rs`, `src/costing/infrastructure.rs` e `src/presentation/costing.rs` vazios (com `pub mod costing;` em `src/lib.rs` e `src/presentation.rs`), e `tests/unit/costing.rs` e `tests/unit/costing/application.rs` vazios ligados por `#[cfg(test)] #[path = "../tests/unit/costing.rs"] mod tests;` em `src/costing.rs` e `#[cfg(test)] #[path = "../../tests/unit/costing/application.rs"] mod tests;` em `src/costing/application.rs`

---

## Phase 2: User Story 1 - Registrar a decisão de Costing (Priority: P1) ⚠️ bloqueante

**Goal**: ADR-022 publicado e ADR-003, ADR-017, ADR-019, arquitetura §5.12 e plano da Parte 1 coerentes (FR-001, FR-002)

**Independent Test**: cada item do aceite de P1-90 tem decisão e alternativas no ADR-022; ADR-003, ADR-017, ADR-019 e a arquitetura apontam para ele

> Mudança documental: a verificação é objetiva (checklist do aceite e coerência entre documentos), sem teste artificial.

- [X] T003 [US1] Escrever `docs/decisions/ADR-022-custeio.md` (status Accepted; contexto Ciclo 19): custo estimado (sob demanda, não persistido), padrão (snapshot imutável de estimativa completa) e real (Ciclos 20–22) (FR-002); componentes materiais diretos, embalagem, mão de obra, máquinas e overhead (FR-004); fórmulas, perda planejada pela necessidade bruta e preparação fora do estimado/padrão (clarify Q2, research.md R4, D5); política de overhead em BRL por hora de mão de obra direta, base em tempo e nunca custo de máquina, orientação de não incluir depreciação/energia/manutenção das máquinas cadastradas (clarify Q1, ADR-019), vigência por data (clarify Q5, R8, D8); escala 6 casas e metade-para-o-par por linha, margens 2 casas (R4, D6); custo incompleto e pendências (R5, D1); snapshots e o que guardam (R6, R13); margem contra o preço vigente, `null` sem preço/incompleto e percentual `null` com preço zero (FR-023); permissões e papéis, com a invariante de que todo papel com `costing.read` tem `inventory.costs.read` e `resources.read` (clarify Q3, R9, D9); idempotência e concorrência (R6–R8, D3); contrato HTTP e códigos (R10, R11, D4); auditoria (R14); fora do escopo (custo real e variações, custo planejado de ordem, sugestão de preço/markup, MRP, capacidade, facção, lote/série, fiscal, embalagem de expedição, rota pública); consequência para o Ciclo 22 (preparação só no real); alternativas consideradas (clarify e research)
- [X] T004 [US1] Adicionar nota de status em `docs/decisions/ADR-003-autorizacao-equipe-auditoria.md` (permissões `costing.read`/`costing.manage` pelo ADR-022), em `docs/decisions/ADR-017-escopo-industrial-parte-1.md` (permissões de custeio decididas no ADR-022) e em `docs/decisions/ADR-019-recursos-produtivos.md` (política de overhead definida no ADR-022); referenciar o ADR-022 em `docs/arquitetura_plano.md` §5.12 e no texto do Ciclo 19 em `docs/backend_parte_1_admin.md`
- [X] T005 [US1] Verificar a coerência: conferir, item por item, o aceite de P1-90 em `docs/backend_parte_1_admin.md` contra o ADR-022 e confirmar por `grep -n "costing\.\|ADR-022" docs/decisions/ docs/arquitetura_plano.md docs/backend_parte_1_admin.md` que ADR-003, ADR-017, ADR-019, ADR-022 e a arquitetura não se contradizem

**Checkpoint**: decisão registrada; nenhum código de produção foi escrito antes deste ponto

---

## Phase 3: Foundational (Blocking Prerequisites)

**Purpose**: permissões, tipos de domínio, estrutura do schema, porta e composição usados por todas as histórias (adapters dos contextos donos entram em US2 e US5, D11)

**⚠️ CRITICAL**: começa só depois do ADR da Fase 2; nenhuma história de implementação (US2–US5) começa antes desta fase

- [X] T006 [P] Teste (Red) em `tests/unit/identity.rs`: `costing.read` e `costing.manage` existem com essas chaves; `owner`, `administrator` e `production_manager` têm ambas; `auditor` tem só `costing.read`; `catalog_manager`, `materials_manager`, `inventory_manager`, `procurement_manager` e `customer_manager` não têm nenhuma; as permissões anteriores de cada papel não mudam; invariante (research.md R9, D9): todo papel com `costing.read` também tem `inventory.costs.read` e `resources.read` (FR-027)
- [X] T007 Implementar em `src/identity.rs` `Permission::CostingRead|CostingManage` e atribuí-las conforme research.md R9, até T006 passar
- [X] T008 [P] Testes (Red) de value objects em `tests/unit/costing.rs`: data-model.md › Value objects.OverheadHourlyRate (0 aceito; `12.000001` aceito; `12.0000001`, negativo e acima de 999.999.999,999999 recusados; parse de texto exato), data-model.md › Value objects.CostComponent, data-model.md › Value objects.Pendency e data-model.md › Value objects.EstimateStatus com as chaves de texto do contrato (`direct_material`, `packaging`, `labor`, `machine`, `overhead`; `material_without_cost`, `labor_rate_missing`, `machine_rate_missing`, `overhead_rate_missing`; `complete`, `incomplete`, `no_current_specification`)
- [X] T009 Implementar em `src/costing.rs` os IDs (data-model.md › Value objects.OverheadRateId, data-model.md › Value objects.StandardCostId), os value objects de T008 e `CostingError` (validação, `RateNotAfterLatest`, `RateBeforeToday`, `RateAlreadyEffective`, `IncompleteEstimate`, `NoCurrentSpecification`, `Overflow`), reaproveitando `crate::resources::CivilDate` (data-model.md › Value objects.CivilDate, D2), sem `sqlx`, `axum`, `presentation` nem `async fn`, até T008 passar
- [X] T010 [P] Testes (Red) de migration em `tests/integration/migrations.rs`: a 0025 aplica sobre a base existente; as tabelas e índices de data-model.md › costing_overhead_schedules, costing_overhead_rates, costing_variant_cost_headers, costing_standard_costs, costing_standard_cost_items e costing_standard_cost_operations existem; `audit_events` aceita `costing.overhead_rate.created`, `costing.overhead_rate.cancelled`, `costing.standard_cost.fixed` e os tipos `overhead_rate` e `standard_cost` e continua aceitando todos os valores anteriores; as FKs compostas recusam referência de outro tenant (variante, versão, material, centro, máquina, taxas) e cabeçalho apontando para snapshot de outra variante; as FKs `NO ACTION` recusam remover isoladamente material, centro, máquina, taxa ou versão referenciados por snapshot; a unicidade recusa material repetido no mesmo snapshot, chave de idempotência repetida na loja e segundo cabeçalho da mesma variante; a remoção do tenant inteiro apaga as tabelas novas em cascata (os testes de checks e gatilhos de cada regra ficam nas histórias, T017 e T030)
- [X] T011 Escrever `migrations/0025_costing.sql` com as seis tabelas, colunas e tipos, chaves primárias e únicas, FKs compostas (`CASCADE` só a partir de `tenants`, do cabeçalho para o snapshot e do snapshot para suas linhas; `NO ACTION` para variante, versão da ficha, material, centro, máquina e taxas), índices com `tenant_id` e a ampliação das constraints de auditoria (data-model.md › Auditoria; lista vigente copiada da última migration que alterou essas constraints), implementando cada coluna citada — data-model.md › costing_overhead_schedules.tenant_id, data-model.md › costing_overhead_schedules.created_at; data-model.md › costing_overhead_rates.id, data-model.md › costing_overhead_rates.tenant_id, data-model.md › costing_overhead_rates.hourly_rate, data-model.md › costing_overhead_rates.effective_from, data-model.md › costing_overhead_rates.idempotency_key, data-model.md › costing_overhead_rates.created_by_user_id, data-model.md › costing_overhead_rates.created_at, data-model.md › costing_overhead_rates.cancelled_by_user_id, data-model.md › costing_overhead_rates.cancelled_at; data-model.md › costing_variant_cost_headers.tenant_id, data-model.md › costing_variant_cost_headers.variant_id, data-model.md › costing_variant_cost_headers.current_standard_cost_id, data-model.md › costing_variant_cost_headers.updated_at; data-model.md › costing_standard_costs.id, data-model.md › costing_standard_costs.tenant_id, data-model.md › costing_standard_costs.variant_id, data-model.md › costing_standard_costs.specification_version_id, data-model.md › costing_standard_costs.specification_version_number, data-model.md › costing_standard_costs.reference_date, data-model.md › costing_standard_costs.overhead_rate_id, data-model.md › costing_standard_costs.overhead_hourly_rate, data-model.md › costing_standard_costs.overhead_effective_from, data-model.md › costing_standard_costs.direct_labor_minutes, data-model.md › costing_standard_costs.direct_material_cost, data-model.md › costing_standard_costs.packaging_cost, data-model.md › costing_standard_costs.labor_cost, data-model.md › costing_standard_costs.machine_cost, data-model.md › costing_standard_costs.overhead_cost, data-model.md › costing_standard_costs.total_cost, data-model.md › costing_standard_costs.idempotency_key, data-model.md › costing_standard_costs.created_by_user_id, data-model.md › costing_standard_costs.created_at; data-model.md › costing_standard_cost_items.tenant_id, data-model.md › costing_standard_cost_items.standard_cost_id, data-model.md › costing_standard_cost_items.position, data-model.md › costing_standard_cost_items.material_id, data-model.md › costing_standard_cost_items.kind, data-model.md › costing_standard_cost_items.base_quantity, data-model.md › costing_standard_cost_items.base_unit, data-model.md › costing_standard_cost_items.planned_loss_percent, data-model.md › costing_standard_cost_items.gross_quantity, data-model.md › costing_standard_cost_items.average_unit_cost, data-model.md › costing_standard_cost_items.cost; data-model.md › costing_standard_cost_operations.tenant_id, data-model.md › costing_standard_cost_operations.standard_cost_id, data-model.md › costing_standard_cost_operations.sequence, data-model.md › costing_standard_cost_operations.name, data-model.md › costing_standard_cost_operations.work_center_id, data-model.md › costing_standard_cost_operations.machine_id, data-model.md › costing_standard_cost_operations.setup_minutes, data-model.md › costing_standard_cost_operations.per_unit_minutes, data-model.md › costing_standard_cost_operations.labor_rate_id, data-model.md › costing_standard_cost_operations.labor_hourly_rate, data-model.md › costing_standard_cost_operations.labor_effective_from, data-model.md › costing_standard_cost_operations.labor_cost, data-model.md › costing_standard_cost_operations.machine_rate_id, data-model.md › costing_standard_cost_operations.machine_hourly_rate, data-model.md › costing_standard_cost_operations.machine_depreciation_per_hour, data-model.md › costing_standard_cost_operations.machine_energy_per_hour, data-model.md › costing_standard_cost_operations.machine_maintenance_per_hour, data-model.md › costing_standard_cost_operations.machine_effective_from, data-model.md › costing_standard_cost_operations.machine_cost ; os checks de faixa/sinal/escala/coerência e os gatilhos de imutabilidade entram depois, por TDD, em T019 e T031 (D11) — até T010 passar
- [X] T012 Definir em `src/costing/application.rs` a porta `CostingRepository` (operações de US2–US5: `variant_cost`, `fix_standard_cost`, `list_standard_costs`, `get_standard_cost`, `product_cost_summary`, `list_overhead_rates`, `effective_overhead_rate`, `append_overhead_rate`, `cancel_overhead_rate`) com `CostingRepositoryError`, `CostingApplicationError` com `ConflictKind` (`IncompleteEstimate`, `NoCurrentSpecification`, `ArchivedVariant`, `IdempotencyKeyReused`, `RateNotAfterLatest`, `RateBeforeToday`, `RateAlreadyEffective`) e `CostingService::new(identity, repository, clock)` com `resources::application::Clock` (D2); compor `PgCostingRepository` e o serviço em `src/bootstrap.rs` com `SystemClock`, e montar o router de `src/presentation/costing.rs` ainda sem rotas. Até a tarefa de infraestrutura de cada história, os métodos do `PgCostingRepository` ainda não implementados devolvem `Err(CostingRepositoryError::Storage)` (nunca `panic!`, `todo!` ou `unimplemented!`), e nenhuma rota os expõe; ao fim da Fase 7 nenhum desses retornos provisórios pode restar (verificado pelos testes HTTP + PostgreSQL de todas as rotas e por revisão em T042)

**Checkpoint**: permissões, domínio base, estrutura do schema e composição prontos

---

## Phase 4: User Story 3 - Manter a taxa de overhead da loja (Priority: P1)

**Goal**: taxa de overhead em BRL por hora de mão de obra direta com vigência por data, histórico e cancelamento (FR-012, FR-029)

**Independent Test**: registrar taxa vigente, registrar taxa futura, consultar a vigente hoje e o histórico, cancelar a futura, conferir recusas de vigência e idempotência

- [X] T013 [P] [US3] Testes (Red) de domínio em `tests/unit/costing.rs` para data-model.md › Taxa de overhead (`OverheadSchedule::validate_new_rate`, `effective_on`, `ensure_cancellable`): primeira taxa em qualquer data válida aceita; início ≤ último não cancelado → `RateNotAfterLatest`; com taxa existente, início anterior a hoje → `RateBeforeToday`; taxas canceladas ignoradas; vigente = não cancelada de maior início ≤ data; sem taxa → `None`; cancelar com início ≤ hoje → `RateAlreadyEffective`
- [X] T014 [US3] Implementar `OverheadSchedule` em `src/costing.rs` até T013 passar
- [X] T015 [P] [US3] Testes (Red) de aplicação com fake em `tests/unit/costing/application.rs`: incluir/cancelar exige `costing.read` e `costing.manage` (`auditor` → `Forbidden`; `inventory_manager` → `Forbidden`), listar e vigente exigem `costing.read`; `today` vem do `Clock`; entrada inválida → `Validation` antes de tocar o repositório; erros do repositório mapeados para `ConflictKind` e `NotFound`
- [X] T016 [US3] Implementar os casos de uso de taxa de overhead em `src/costing/application.rs` até T015 passar
- [X] T017 [P] [US3] Testes (Red) de migration em `tests/integration/migrations.rs` para data-model.md › costing_overhead_rates: recusa segunda taxa não cancelada com o mesmo `effective_from` na loja; recusa `hourly_rate` negativo ou acima de 999.999.999,999999 e data fora de 2000-01-01..9999-12-31; recusa alterar valor, data ou chave e desfazer cancelamento; recusa `DELETE` direto; `cancelled_at`/`cancelled_by_user_id` anuláveis juntos; com os gatilhos ativos, a remoção do tenant continua apagando em cascata (a recusa de mais de 6 casas fica no domínio, T008/D10)
- [X] T018 [P] [US3] Testes (Red) HTTP + PostgreSQL em `tests/integration/costing_api.rs` (quickstart §3 item 8): `POST /api/v1/admin/costing/overhead-rates` com `Idempotency-Key` → `201`; repetição com mesma chave e dados → `201` com o mesmo `id` e um só evento `costing.overhead_rate.created`; dados diferentes → `409 idempotency_key_reused`; sem chave ou chave inválida → `422`; `409 rate_not_after_latest` e `409 rate_before_today`; `GET .../effective` sem data usa hoje e devolve `rate: null` sem taxa; `GET .../overhead-rates` ordenado por início com canceladas; `POST .../{rate_id}/cancel` em taxa futura → `200` e evento `costing.overhead_rate.cancelled`; repetido → `200` igual sem novo evento; taxa vigente → `409 rate_already_effective`; inclusões simultâneas com o mesmo início → uma `201` e as demais `409`, nenhuma `500`
- [X] T019 [US3] Acrescentar em `migrations/0025_costing.sql` os checks e gatilhos de data-model.md › costing_overhead_rates (faixa e sinal de data-model.md › costing_overhead_rates.hourly_rate, faixa de data-model.md › costing_overhead_rates.effective_from, par anulável data-model.md › costing_overhead_rates.cancelled_at/data-model.md › costing_overhead_rates.cancelled_by_user_id, índice único parcial por início não cancelado, gatilhos de `UPDATE`/`DELETE`); implementar em `src/costing/infrastructure.rs` as operações de taxa de overhead (cabeçalho `costing_overhead_schedules` com `ON CONFLICT DO NOTHING` + `FOR UPDATE`, verificação da chave antes das regras, `OverheadSchedule` sob o lock, `record_audit_event_on_connection`; R7, R8, R14) e em `src/presentation/costing.rs` as rotas `GET/POST /api/v1/admin/costing/overhead-rates`, `GET .../effective` e `POST .../{rate_id}/cancel` com DTOs de texto decimal e os códigos de [contracts/costing.yaml](contracts/costing.yaml), até T017 e T018 passarem

**Checkpoint**: taxa de overhead mantida e consultável

---

## Phase 5: User Story 2 - Estimar o custo de uma variante (Priority: P1) 🎯 MVP

**Goal**: estimativa sob demanda com composição auditável e indicação de incompleto (FR-003 a FR-011, FR-015, FR-022, FR-023)

**Independent Test**: `GET /variants/{id}/cost` de uma variante com versão vigente confere com o cálculo manual linha a linha; pendências e sem versão vigente respondem como especificado

- [X] T020 [P] [US2] Testes (Red) de domínio em `tests/unit/costing.rs` para data-model.md › Resultado: CostEstimate (quickstart §1): item 1,25 m × (1 + 5/100) × 20,000000 → necessidade bruta 1,3125 e custo 26,250000; metade-para-o-par em 6 casas (0,0000005 → 0,000000; 0,0000015 → 0,000002); mão de obra 12 min × 30,000000/h → 6,000000; máquina 12 min × 6,000000/h → 1,200000; 7 min × 10,000000/h → 1,166667; preparação nunca entra; overhead 30 min × 12,000000/h → 6,000000; totais por componente = soma das linhas e total = soma dos componentes; ficha com 10 itens e 5 operações confere com cálculo manual (SC-001); material sem custo, centro sem taxa, máquina sem taxa e sem taxa de overhead → `Incomplete`, pendências na ordem de data-model.md, linha e totais afetados `None` e demais presentes (SC-002); taxa ou custo zero sem pendência; operação com tempo por unidade zero sem pendência de taxa (D5); sem versão → `NoCurrentSpecification`
- [X] T021 [P] [US2] Testes (Red) de domínio em `tests/unit/costing.rs` para data-model.md › Margem: preço 79,90 e custo 39,950000 → 39,95 e 50,00; custo maior que preço → negativos; preço zero → percentual `None`; sem preço ou sem custo → ambos `None`; arredondamento metade-para-o-par em 2 casas
- [X] T022 [US2] Implementar em `src/costing.rs` as entradas (data-model.md › Entradas do cálculo), `CostEstimate::calculate` e `Margin::calculate` (research.md R4, R5), sem ponto flutuante e com `Overflow` em vez de pânico, até T020 e T021 passarem
- [X] T023 [P] [US2] Testes (Red) de aplicação com fake em `tests/unit/costing/application.rs`: `variant_cost` exige `costing.read` (`owner`, `administrator`, `production_manager`, `auditor` → ok; `inventory_manager`, `procurement_manager`, `catalog_manager` → `Forbidden`); variante inexistente ou de outro tenant → `NotFound`; usa a data do `Clock`
- [X] T024 [P] [US2] Testes (Red) HTTP + PostgreSQL em `tests/integration/costing_api.rs` (quickstart §3 itens 1–3): fluxo completo com `production_manager` confere cada linha, cada origem (custo médio, taxa e início de vigência), cada total e o total em 6 casas, com preparação fora; material sem custo e centro sem taxa → `status: incomplete`, pendências e totais afetados `null`; variante sem versão vigente → `estimate.status: no_current_specification` com linhas e totais `null`; nova entrada de material com outro custo muda a estimativa seguinte sem gravar nada; preço e margens estimadas presentes; variante sem preço → `price: null` e margens `null`; variante arquivada → `200`
- [X] T025 [US2] Implementar `variant_cost` em `src/costing/application.rs` (até T023 passar) e em `src/costing/infrastructure.rs` (criando os adapters de leitura de research.md R2 nos contextos donos — `variant_cost_profile_on_connection` em `src/catalog/infrastructure.rs`, `current_specification_on_connection` em `src/engineering/infrastructure.rs`, `material_average_costs_on_connection` em `src/inventory/valuation_infrastructure.rs` (único local, ADR-006; sem linha ou `NULL` = sem custo), `material_base_units_on_connection` em `src/materials/infrastructure.rs`, `labor_rates_effective_on_connection` e `machine_rates_effective_on_connection` em `src/resources/infrastructure.rs` (não cancelada de maior início ≤ data) e `current_price_on_connection` em `src/pricing/infrastructure.rs`, todos escopados por `tenant_id` e em lote por lista de ids; uma transação de leitura chamando esses adapters, montando as entradas do domínio e lendo o resumo do padrão vigente; R2, R3), e a rota `GET /api/v1/admin/costing/variants/{variant_id}/cost` em `src/presentation/costing.rs` com o schema `VariantCost` de [contracts/costing.yaml](contracts/costing.yaml), até T024 passar

**Checkpoint**: MVP — o Admin consulta a estimativa auditável de cada variante

---

## Phase 6: User Story 4 - Fixar o custo padrão e consultar o histórico (Priority: P1)

**Goal**: custo padrão como snapshot imutável, vigente por variante, idempotente e serializado; histórico e consulta (FR-013, FR-014, FR-016 a FR-021, FR-029)

**Independent Test**: fixar, mudar custos/taxas/ficha, conferir snapshot idêntico; fixar de novo e conferir histórico e vigente; concorrência e idempotência

- [X] T026 [P] [US4] Testes (Red) de domínio em `tests/unit/costing.rs` para data-model.md › Custo padrão: `StandardCost::fix_from` aceita só `Complete`; `Incomplete` → `IncompleteEstimate`; `NoCurrentSpecification` → `NoCurrentSpecification`; o snapshot carrega todas as linhas, origens e totais da estimativa
- [X] T027 [US4] Implementar `StandardCost::fix_from` em `src/costing.rs` até T026 passar
- [X] T028 [P] [US4] Testes (Red) de aplicação com fake em `tests/unit/costing/application.rs`: fixar exige `costing.read` e `costing.manage` (`auditor` → `Forbidden`); `Idempotency-Key` ausente/inválida → `Validation`; recusas mapeadas (`IncompleteEstimate`, `NoCurrentSpecification`, `ArchivedVariant`, `IdempotencyKeyReused`); histórico e consulta exigem `costing.read` e validam paginação (`limit` 1–100, `offset` ≤ 10.000)
- [X] T029 [US4] Implementar os casos de uso de fixação, histórico e consulta em `src/costing/application.rs` até T028 passar
- [X] T030 [P] [US4] Testes (Red) de migration em `tests/integration/migrations.rs` para data-model.md › costing_standard_costs, costing_standard_cost_items, costing_standard_cost_operations e costing_variant_cost_headers: recusa `UPDATE` e `DELETE` direto de snapshot e de suas linhas; recusa `DELETE` direto do cabeçalho; recusa `total_cost` diferente da soma dos componentes; recusa custos, quantidades ou minutos negativos e escalas acima das de data-model.md; recusa perda fora de 0 ≤ perda < 100, sequência fora de 1..9.999, `kind` ou `base_unit` fora dos valores permitidos e nome vazio ou com mais de 100 caracteres; `labor_rate_id` nulo só com `per_unit_minutes = 0` e `machine_cost` nulo ⇔ sem máquina; com os gatilhos ativos, a remoção do tenant continua apagando cabeçalhos, snapshots e linhas em cascata
- [X] T031 [US4] Acrescentar em `migrations/0025_costing.sql` os checks e gatilhos de data-model.md › costing_standard_costs, costing_standard_cost_items, costing_standard_cost_operations e costing_variant_cost_headers (sinal e escala dos custos, quantidades e minutos; `CHECK` de data-model.md › costing_standard_costs.total_cost = soma dos componentes; faixas de data-model.md › costing_standard_cost_items.planned_loss_percent e data-model.md › costing_standard_cost_operations.sequence; domínios de data-model.md › costing_standard_cost_items.kind e data-model.md › costing_standard_cost_items.base_unit; tamanho de data-model.md › costing_standard_cost_operations.name; regra de nulidade de data-model.md › costing_standard_cost_operations.labor_rate_id e de data-model.md › costing_standard_cost_operations.machine_cost; gatilhos de imutabilidade de data-model.md › Gatilhos de imutabilidade dos snapshots e guarda de `DELETE` do cabeçalho), até T030 passar
- [X] T032 [P] [US4] Testes (Red) HTTP + PostgreSQL em `tests/integration/costing_api.rs` (quickstart §3 itens 2–7): `POST .../variants/{id}/standard-costs` → `201` com snapshot completo e vira `current_standard_cost`; após nova entrada de material, nova taxa de overhead e nova versão aprovada, `GET /standard-costs/{id}` idêntico e `specification_version_is_current: false` (SC-003); segunda fixação vira vigente, primeira `is_current: false`, histórico do mais recente ao mais antigo; mesma chave e variante → `201` mesmo `id` e um evento `costing.standard_cost.fixed`; mesma chave em outra variante → `409 idempotency_key_reused`; incompleta → `409 incomplete_estimate` e nada gravado; sem versão → `409 no_current_specification`; arquivada → `409 archived_variant`; fixações simultâneas com chaves diferentes → todas `201`, exatamente um vigente, nenhuma `500` (SC-004); depois da fixação, `GET .../cost` traz `current_standard_cost` e `standard_margin` calculada contra o preço vigente (FR-023), e `standard_margin` com `null` sem padrão ou sem preço
- [X] T033 [US4] Implementar em `src/costing/infrastructure.rs` a fixação (cabeçalho `ON CONFLICT DO NOTHING` + `FOR UPDATE`, chave sob o lock, releitura em violação de índice, cálculo, recusas, inserção do snapshot e linhas, troca do ponteiro, auditoria; R6, R7, R14), o histórico e a consulta, e em `src/presentation/costing.rs` as rotas `GET/POST /api/v1/admin/costing/variants/{variant_id}/standard-costs` e `GET /api/v1/admin/costing/standard-costs/{standard_cost_id}`, até T032 passar

**Checkpoint**: padrão fixado imutável, histórico consultável

---

## Phase 7: User Story 5 - Consultar custo por variante e resumo por produto com margem (Priority: P2)

**Goal**: resumo por produto com menor/maior, margens e contadores; leitura restrita a `costing.read` (FR-024 a FR-026)

**Independent Test**: produto com variantes completa, incompleta e sem ficha, com e sem preço; conferir menor/maior, margens, contadores e truncamento

- [X] T034 [P] [US5] Testes (Red) de domínio em `tests/unit/costing.rs` para a agregação do resumo (research.md R12): menor/maior estimado só entre completas; menor/maior padrão só entre variantes com padrão vigente; contadores `incomplete_count`, `without_specification_count`, `without_standard_count`; tudo `None`/zero para produto sem variantes
- [X] T035 [US5] Implementar a agregação do resumo em `src/costing.rs` até T034 passar
- [X] T036 [P] [US5] Testes (Red) de aplicação com fake em `tests/unit/costing/application.rs`: resumo exige `costing.read`; produto inexistente ou de outro tenant → `NotFound`
- [X] T037 [US5] Implementar `product_cost_summary` em `src/costing/application.rs` até T036 passar
- [X] T038 [P] [US5] Testes HTTP + PostgreSQL (Red) em `tests/integration/costing_api.rs` (quickstart §3 item 9): `GET /api/v1/admin/costing/products/{product_id}/cost-summary` com variantes completa, incompleta e sem ficha → linhas, menor/maior, margens (79,90 × 39,950000 → 39,95 e 50,00), contadores e `truncated: false`; variante sem preço → margens `null`; variante com margem negativa identificável (SC-006); produto com 101 variantes → 100 linhas e `truncated: true`
- [X] T039 [US5] Criar `product_variants_on_connection` em `src/catalog/infrastructure.rs` (research.md R2) e implementar `product_cost_summary` em `src/costing/infrastructure.rs` (variantes até 101 em ordem de criação e consultas em lote; R12) e a rota em `src/presentation/costing.rs` com o schema `ProductCostSummary`, até T038 passar

**Checkpoint**: todas as histórias entregues

---

## Phase 8: Polish & Cross-Cutting Concerns

- [X] T040 [P] Testes (Red) em `tests/integration/costing_api.rs` (quickstart §3 itens 10–11): matriz de permissões em todas as rotas (`auditor` → `200` nas leituras e `403` nas escritas; `inventory_manager`, `procurement_manager`, `catalog_manager`, `materials_manager`, `customer_manager` → `403` em todas; sem sessão → `401`); matriz entre tenants em todas as rotas com variante, produto, padrão ou taxa de outro tenant → `404` idêntico ao de ID inexistente e nada alterado (SC-005); ordem de verificação `401` → `403` → `422` → chave → `404` → regras (FR-027, FR-028, FR-030)
- [X] T041 [P] Testes (Red) em `tests/integration/architecture_boundaries.rs`: `src/costing.rs` sem `sqlx`, `axum`, `presentation`, `reqwest` nem `async fn`; `src/costing/infrastructure.rs` usa os adapters `*_on_connection` de R2 e `record_audit_event_on_connection` e não cita tabelas de outros contextos (`catalog_variants`, `catalog_products`, `engineering_specification`, `inventory_material_stock_balances`, `FROM materials`, `JOIN materials`, `resources_labor_rates`, `resources_machine_rates`, `pricing_product_prices`, `audit_events`); rotas com `costing` existem só sob `/api/v1/admin/costing` (FR-030); `src/costing/` não contém `todo!`, `unimplemented!`, `panic!`, `.unwrap()` nem `.expect(` em código de produção
- [X] T042 Corrigir o que T040 e T041 apontarem em `src/presentation/costing.rs`, `src/costing/application.rs` ou `src/costing/infrastructure.rs` até passarem
- [X] T043 [P] Publicar `docs/openapi-admin-costing.yaml` a partir de [contracts/costing.yaml](contracts/costing.yaml), alinhado ao comportamento implementado, e validar com `python scripts/validate-openapi.py`
- [X] T044 [P] Confirmar que as respostas existentes de Catalog, Pricing, Inventory, Resources e Engineering não mudaram (FR-025, SC-007): rodar `cargo test --locked --test catalog_api --test inventory_api --test inventory_valuation_api --test resources_api --test engineering_api` sem alterar esses testes
- [X] T045 Rodar os gates do CI: `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo check --locked`, `cargo test --locked`, `cargo audit`, `python scripts/validate-openapi.py`; corrigir falhas na mesma fatia e repetir até todos passarem
- [X] T046 Atualizar `docs/saida-parte-1-admin.md` (Ciclo 19: contexto, rotas, permissões, migration, como validar) e marcar P1-90..P1-94 como `[x]` em `docs/backend_parte_1_admin.md` somente depois de T045 passar

---

## Dependencies & Execution Order

- Phase 1 (Setup) → Phase 2 (US1, ADR) → Phase 3 (Foundational) → Phase 4 (US3) → Phase 5 (US2) → Phase 6 (US4) → Phase 7 (US5) → Phase 8 (Polish).
- US3 antes de US2: os testes de integração de US2 cadastram a taxa de overhead pela rota de US3. US4 depende de US2 (fixa a estimativa). US5 depende de US2 e US4 (estimado e padrão por variante).
- Dentro de cada fase: teste (Red) → implementação (Green) → refactor; T011 antes de T017/T030; T012 antes das tarefas de aplicação; adapters criados em T025 (US2) e T039 (US5), depois dos testes HTTP que os exercitam.

## Parallel Opportunities

- Phase 3: T006, T008 e T010 em paralelo (arquivos diferentes).
- Phase 4: T013, T015, T017 e T018 em paralelo; depois T014, T016 e T019.
- Phase 5: T020, T021, T023 e T024 em paralelo; depois T022 e T025.
- Phase 6: T026, T028, T030 e T032 em paralelo; depois T027, T029, T031 e T033.
- Phase 7: T034, T036 e T038 em paralelo.
- Phase 8: T040, T041, T043 e T044 em paralelo.

## Implementation Strategy

- **MVP**: Phases 1–5 (ADR, base, taxa de overhead e estimativa por variante).
- **Incremento 2**: Phase 6 (custo padrão e histórico).
- **Incremento 3**: Phase 7 (resumo por produto) e Phase 8 (matrizes, arquitetura, OpenAPI, documentação e gates).
- Cada fase termina com seus testes verdes; os gates completos rodam em T045.

## Phase 9: Convergence

- [X] T047 Ampliar o fluxo de padrão em `tests/integration/costing_api.rs` para que, além do custo médio, do overhead e da versão da ficha, uma nova taxa de mão de obra do centro, uma nova taxa da máquina e um novo preço da variante também mudem antes de `GET /standard-costs/{id}`, que precisa continuar idêntico ao snapshot fixado (com `specification_version_is_current: false`) per SC-003 (partial)
