---

description: "Tasks do Ciclo 18 — ficha técnica e roteiro versionados por variante"
---

# Tasks: Ficha técnica e roteiro versionados por variante

**Input**: Design documents from `/specs/003-bom-routing-versions/`

**Prerequisites**: [plan.md](plan.md), [spec.md](spec.md), [research.md](research.md), [data-model.md](data-model.md), [contracts/engineering.yaml](contracts/engineering.yaml), [quickstart.md](quickstart.md), [decisoes-autonomas.md](decisoes-autonomas.md)

**Tests**: obrigatórios. O AGENTS.md exige TDD (Red-Green-Refactor): cada tarefa de teste é escrita e executada antes da implementação correspondente e deve falhar pelo motivo esperado. Corpos de teste ficam em `tests/` (unitários em `tests/unit/` espelhando `src/`, ligados por `#[cfg(test)] #[path = "..."] mod tests;`; integração em `tests/integration/`, registrada em `Cargo.toml`).

**Organization**: tarefas agrupadas por história. US1 (ADR) vem antes de qualquer código, porque o AGENTS.md exige a decisão registrada antes da implementação (P1-85).

## Format: `[ID] [P?] [Story] Description`

- **[P]**: pode rodar em paralelo (arquivos diferentes, sem dependência pendente)
- **[Story]**: história da spec (US1…US5)
- Citações de campo usam `data-model.md` › `Entidade.campo`

---

## Phase 1: Setup

**Purpose**: alvos de teste e esqueleto de módulos para o crate compilar entre as tarefas

- [X] T001 Registrar o alvo de integração `engineering_api` (path `tests/integration/engineering_api.rs`) em `Cargo.toml` e criar o arquivo com o helper de setup (tenants A e B, um usuário por papel, cliente HTTP autenticado, `TEST_DATABASE_URL`, identificadores exclusivos e limpeza) e fixtures criadas pelas APIs existentes (produto com variantes M e G, variante arquivada, materiais de base `m`, `unit` e `g` com conversão `cm`, material inativo, centros `CORTE`/`COST`/`ACAB`, máquina `RETA-01` em `COST`, máquina em outro centro, centro inativo), seguindo `tests/integration/resources_api.rs`
- [X] T002 [P] Criar `src/engineering.rs`, `src/engineering/application.rs`, `src/engineering/infrastructure.rs` e `src/presentation/engineering.rs` vazios (com `pub mod engineering;` em `src/lib.rs` e `src/presentation.rs`), e `tests/unit/engineering.rs` e `tests/unit/engineering/application.rs` vazios ligados por `#[cfg(test)] #[path = "../tests/unit/engineering.rs"] mod tests;` em `src/engineering.rs` e `#[cfg(test)] #[path = "../../tests/unit/engineering/application.rs"] mod tests;` em `src/engineering/application.rs`

---

## Phase 2: User Story 1 - Registrar a decisão de Product Engineering (Priority: P1) ⚠️ bloqueante

**Goal**: ADR-021 publicado e ADR-003, ADR-017 e arquitetura §5.9 coerentes (FR-001)

**Independent Test**: cada item do aceite de P1-85 tem decisão e alternativas no ADR-021; ADR-003, ADR-017 e a arquitetura apontam para ele

> Mudança documental: a verificação é objetiva (checklist do aceite e coerência entre documentos), sem teste artificial.

- [X] T003 [US1] Escrever `docs/decisions/ADR-021-engenharia-do-produto.md` (status Accepted; contexto Ciclo 18): versão por variante com ficha e roteiro juntos (clarify Q4, research.md R2), estados `draft → approved → obsolete`, uma vigente e um rascunho por variante, versão aprovada imutável e mudanças por nova revisão (R3, R10); itens (material, tipo `direct_material`/`packaging`, quantidade por unidade com 6 casas sem arredondar normalizada na unidade-base, unidade permitida, perda planejada percentual com 4 casas e necessidade bruta derivada — clarify Q1/Q2, R11); roteiro (sequência única, centro obrigatório, máquina opcional do mesmo centro, preparação e tempo por unidade em minutos — clarify Q5, R11, D5); cópia entre variantes e revisão sem verificar ativos, aprovação verificando tudo (R12, D4); embalagem de fabricação como material com tipo `packaging` e embalagem de expedição fora; variante sem ficha continua vendável; variante arquivada (D8); concorrência, revisão otimista e idempotência (R4–R6, D1–D3); permissões e papéis (clarify Q3, R15); auditoria (R14); fora do escopo (custo, ordens, reservas, subconjuntos/fichas aninhadas, rendimento ≠ 1, aprovação em duas etapas, MRP, capacidade, facção, lote/série, fiscal); alternativas consideradas (clarify e research)
- [X] T004 [US1] Adicionar nota de status em `docs/decisions/ADR-003-autorizacao-equipe-auditoria.md` (permissões `engineering.read`/`engineering.manage` pelo ADR-021) e em `docs/decisions/ADR-017-escopo-industrial-parte-1.md` (permissões de ficha técnica decididas no ADR-021); referenciar o ADR-021 em `docs/arquitetura_plano.md` §5.9 e no texto do Ciclo 18 em `docs/backend_parte_1_admin.md`
- [X] T005 [US1] Verificar a coerência: conferir, item por item, o aceite de P1-85 em `docs/backend_parte_1_admin.md` contra o ADR-021 e confirmar por `grep -n "engineering\.\|ADR-021" docs/decisions/ docs/arquitetura_plano.md` que ADR-003, ADR-017, ADR-021 e a arquitetura não se contradizem

**Checkpoint**: decisão registrada; nenhum código de produção foi escrito antes deste ponto

---

## Phase 3: Foundational (Blocking Prerequisites)

**Purpose**: permissões, tipos de domínio, schema, adapters dos contextos donos, porta e composição usados por todas as histórias

**⚠️ CRITICAL**: começa só depois do ADR da Fase 2; nenhuma história de implementação (US2–US5) começa antes desta fase

- [X] T006 [P] Teste (Red) em `tests/unit/identity.rs`: `engineering.read` e `engineering.manage` existem com essas chaves; `owner`, `administrator` e `production_manager` têm ambas; `auditor` tem só `engineering.read`; `catalog_manager`, `materials_manager`, `inventory_manager`, `procurement_manager` e `customer_manager` não têm nenhuma; as permissões anteriores de cada papel não mudam
- [X] T007 Implementar em `src/identity.rs` `Permission::EngineeringRead|EngineeringManage` e atribuí-las conforme research.md R15, até T006 passar
- [X] T008 [P] Testes (Red) de value objects em `tests/unit/engineering.rs`: data-model.md › ItemQuantity (> 0, escala ≤ 6, limite superior; `0`, negativo e `0.0000001` recusados), data-model.md › PlannedLossPercent (0 aceito, `99.9999` aceito, `100`, `-1` e `5.00001` recusados), data-model.md › OperationSequence (1 e 9.999 aceitos; 0 e 10.000 recusados), data-model.md › OperationName (trim, 1–100, sem caracteres de controle), data-model.md › OperationMinutes (≥ 0, escala ≤ 6, limite superior), data-model.md › VersionNotes (≤ 1.000; vazio → ausente), data-model.md › ItemKind e data-model.md › SpecificationStatus com as chaves de texto do contrato; data-model.md › SpecificationStatus só permite `Draft→Approved` e `Approved→Obsolete`
- [X] T009 Implementar em `src/engineering.rs` os IDs (data-model.md › SpecificationVersionId), os value objects de T008 (data-model.md › VersionNumber, DraftRevision, ItemKind, ItemQuantity, PlannedLossPercent, OperationSequence, OperationName, OperationMinutes, VersionNotes, SpecificationStatus) e `EngineeringError` (data-model.md › Erros de domínio), sem `sqlx`, `axum`, `presentation` nem `async fn`, até T008 passar
- [X] T010 [P] Testes (Red) de migration em `tests/integration/migrations.rs`: a 0023 aplica sobre a base existente; as tabelas e índices de data-model.md › engineering_variant_specifications, engineering_specification_versions, engineering_creation_requests, engineering_specification_items e engineering_specification_operations existem; `audit_events` aceita as sete ações `engineering.specification_version.*` e o tipo `specification_version` e continua aceitando todos os valores anteriores (os testes de constraint de cada regra ficam nas histórias)
- [X] T011 Escrever `migrations/0023_engineering.sql` com as cinco tabelas, checks, FKs compostas (`RESTRICT` para variante, material, conversão, centro e máquina; `CASCADE` de itens/operações para a versão; `SET NULL (coluna)` para data-model.md › engineering_specification_versions.source_version_id e data-model.md › engineering_creation_requests.version_id), índices com `tenant_id` (inclusive os únicos parciais de vigente e rascunho), gatilhos de imutabilidade (data-model.md › Gatilhos) e a ampliação das constraints de auditoria (lista vigente da 0022 + research.md R14), implementando cada coluna citada — data-model.md › engineering_variant_specifications.tenant_id, data-model.md › engineering_variant_specifications.variant_id, data-model.md › engineering_variant_specifications.next_version_number, data-model.md › engineering_variant_specifications.created_at; data-model.md › engineering_specification_versions.tenant_id, data-model.md › engineering_specification_versions.id, data-model.md › engineering_specification_versions.variant_id, data-model.md › engineering_specification_versions.version_number, data-model.md › engineering_specification_versions.status, data-model.md › engineering_specification_versions.revision, data-model.md › engineering_specification_versions.origin, data-model.md › engineering_specification_versions.source_version_id, data-model.md › engineering_specification_versions.notes, data-model.md › engineering_specification_versions.creation_idempotency_key, data-model.md › engineering_specification_versions.created_by, data-model.md › engineering_specification_versions.approved_by, data-model.md › engineering_specification_versions.obsoleted_by, data-model.md › engineering_specification_versions.created_at, data-model.md › engineering_specification_versions.approved_at, data-model.md › engineering_specification_versions.obsoleted_at; data-model.md › engineering_creation_requests.tenant_id, data-model.md › engineering_creation_requests.idempotency_key, data-model.md › engineering_creation_requests.variant_id, data-model.md › engineering_creation_requests.source_version_id, data-model.md › engineering_creation_requests.notes, data-model.md › engineering_creation_requests.version_id, data-model.md › engineering_creation_requests.created_at; data-model.md › engineering_specification_items.tenant_id, data-model.md › engineering_specification_items.version_id, data-model.md › engineering_specification_items.material_id, data-model.md › engineering_specification_items.position, data-model.md › engineering_specification_items.kind, data-model.md › engineering_specification_items.quantity, data-model.md › engineering_specification_items.unit_code, data-model.md › engineering_specification_items.base_quantity, data-model.md › engineering_specification_items.planned_loss_percent; data-model.md › engineering_specification_operations.tenant_id, data-model.md › engineering_specification_operations.version_id, data-model.md › engineering_specification_operations.sequence, data-model.md › engineering_specification_operations.name, data-model.md › engineering_specification_operations.work_center_id, data-model.md › engineering_specification_operations.machine_id, data-model.md › engineering_specification_operations.setup_minutes, data-model.md › engineering_specification_operations.run_minutes_per_unit — e a regra de data-model.md › engineering_specification_versions.source_version_id (nota sobre `source_version_id`), até T010 passar
- [X] T012 [P] Teste (Red) de arquitetura em `tests/integration/architecture_boundaries.rs`: `src/engineering.rs` não contém `sqlx`, `axum`, `presentation`, `reqwest` nem `async fn`; `src/engineering/infrastructure.rs` contém `record_audit_event_on_connection`, `variant_status_on_connection`, `material_unit_profile_on_connection`, `work_center_status_on_connection` e `machine_profile_on_connection` e não contém `audit_events`, `catalog_variants`, `FROM materials`, `JOIN materials`, `materials_unit_conversions`, `resources_work_centers` nem `resources_machines` em SQL; nenhuma rota `/api/v1/admin/engineering` fica fora de `src/presentation/engineering.rs` e nenhuma rota de Engineering fica fora de `/api/v1/admin/`. Rodar e confirmar que falha pelos adapters ausentes
- [X] T013 Implementar os adapters `pub(crate)` nos contextos donos, cada um com `FOR SHARE` e filtrado por `tenant_id` (research.md R8): `variant_status_on_connection` em `src/catalog/infrastructure.rs` (devolve `Option<VariantStatus>`), `material_unit_profile_on_connection` em `src/materials/infrastructure.rs` (ativo, unidade-base e se a unidade pedida está habilitada), `work_center_status_on_connection` e `machine_profile_on_connection` em `src/resources/infrastructure.rs` (ativo e centro da máquina); e o esqueleto de `src/engineering/infrastructure.rs` (`PgEngineeringRepository::new`, helper de auditoria que chama `record_audit_event_on_connection`, `map_database_error` traduzindo os índices únicos e FKs para os erros do contrato sem expor SQL), até T012 passar
- [X] T014 Definir em `src/engineering/application.rs` `EngineeringApplicationError` (`Validation(ValidationKind)`, `Unauthenticated`, `Forbidden`, `NotFound`, `Conflict(ConflictKind)`, `Storage`) com uma variante para cada código refinado de research.md R7, a porta `EngineeringRepository` (ampliada por história), `EngineeringService::new(identity, repository)`, a tabela pura `required_permission(operation) -> Permission` (leituras → `engineering.read`; escritas → `engineering.manage`) e o helper de autorização que devolve o `TenantId` da sessão (research.md R15)
- [X] T015 Implementar em `src/presentation/engineering.rs` o `router()` vazio, `map_engineering_error` (com `ApiError::refined` para os códigos de research.md R7) e os DTOs de paginação; compor serviço e router em `src/bootstrap.rs`; `cargo check --locked` e `cargo test --locked --test architecture_boundaries` passam

**Checkpoint**: crate compila com o contexto vazio composto; permissões, schema e adapters prontos

---

## Phase 4: User Story 2 - Montar e aprovar a ficha técnica e o roteiro de uma variante (Priority: P1) 🎯 MVP

**Goal**: criar rascunho vazio, substituir conteúdo, aprovar e consultar uma versão (FR-002–FR-006, FR-009, FR-011–FR-019, FR-021, FR-023–FR-027, FR-030)

**Independent Test**: spec US2 — rascunho da variante M, dois materiais e três operações, aprovar, `GET` da versão mostra `approved` com itens e operações na ordem e nas unidades informadas

### Tests for User Story 2 ⚠️

- [X] T016 [P] [US2] Testes (Red) de domínio em `tests/unit/engineering.rs`: `SpecificationItem` (data-model.md › SpecificationItem.quantity, .unit, .base_quantity, .planned_loss, .kind) converte `150 cm` em `1.5 m`, mantém quantidade e unidade informadas, calcula `gross_base_quantity` de `1.25` com `5` = `1.3125`, recusa unidade não permitida (`UnitNotAllowed`) e conversão com mais de 6 casas (`QuantityPrecision`); `RoutingOperation` (data-model.md › RoutingOperation.sequence, .name, .work_center_id, .machine_id, .setup_minutes, .run_minutes_per_unit) recusa os dois tempos zero; `SpecificationContent` (data-model.md › SpecificationContent.items, .operations, .notes) recusa material repetido, sequência repetida, mais de 200 itens e mais de 100 operações e ordena operações por sequência; `SpecificationVersion` (data-model.md › SpecificationVersion.status, .revision) aceita `replace_content` só em `Draft` com revisão igual (incrementa), recusa revisão antiga (`StaleRevision`) e conteúdo de versão aprovada (`InvalidTransition`); `approve` exige `Draft`, revisão igual, ≥ 1 item e ≥ 1 operação (`IncompleteSpecification`); `ApprovalReadiness` devolve `InactiveReference`, `UnitNotAllowed`, `MachineWorkCenterMismatch` ou `ArchivedVariant` conforme o relatório de referências
- [X] T017 [P] [US2] Testes (Red) de aplicação com fakes em `tests/unit/engineering/application.rs`: criar rascunho vazio, substituir conteúdo, aprovar e obter exigem as permissões de research.md R15 (`auditor` lê e recebe `Forbidden` ao escrever; `catalog_manager` recebe `Forbidden` em tudo); variante, versão, material, centro ou máquina inexistente ou de outro tenant → `NotFound`; segundo rascunho → `Conflict(DraftAlreadyExists)`; variante arquivada → `Conflict(ArchivedVariant)`; material/centro/máquina inativo novo ou trocado no `PUT` → `Conflict(InactiveReference)` e inativo já presente sem troca → aceito (FR-021); máquina de outro centro → `Conflict(MachineWorkCenterMismatch)`; idempotência da criação (mesma chave e pedido → versão original sem novo evento; pedido diferente → `Conflict(IdempotencyKeyReused)`); aprovar torna a vigente anterior obsoleta; aprovar de novo → mesma versão sem novo evento (FR-028)
- [X] T018 [P] [US2] Testes (Red) de constraint em `tests/integration/migrations.rs`: recusam segunda versão `approved` e segundo `draft` da mesma variante e aceitam em outra variante; recusam data-model.md › engineering_specification_items.material_id repetido na versão, .quantity ≤ 0, .planned_loss_percent = 100, .kind fora do enum e .unit_code não habilitado para o material (FK para conversão); recusam data-model.md › engineering_specification_operations.sequence repetida e os dois tempos zero; recusam FK de variante, material, conversão, centro ou máquina de outro tenant; recusam `UPDATE` de item/operação, `notes` ou `revision` de versão aprovada e transição `obsolete→approved` (gatilhos); recusam `DELETE` de versão aprovada; recusam `DELETE` direto de variante, material, conversão, centro de trabalho ou máquina referenciados por item/operação de qualquer versão (FR-020); aceitam remover o tenant inteiro com versões aprovadas (cascata; research.md R9)
- [X] T019 [P] [US2] Testes (Red) HTTP + PostgreSQL em `tests/integration/engineering_api.rs`: cenários 1–9 da US2 com `production_manager` (incluindo item `packaging` e necessidade bruta na resposta); uma versão com 10 itens e 5 operações é montada e aprovada só por estas APIs (SC-001); o `GET` devolve os itens na ordem informada no `PUT` (`position` 1..n) e as operações por sequência (FR-012, FR-018); `201` com `Idempotency-Key` e `422` sem ela; `409 draft_already_exists`, `409 archived_variant`, `409 inactive_reference`, `409 unit_not_allowed`, `409 machine_work_center_mismatch`, `409 stale_revision`, `409 incomplete_specification`, `422 duplicate_material`, `422 duplicate_sequence`, `422 quantity_precision`, `422 too_many_entries`; `auditor` `200` em `GET` e `403` em escritas; `catalog_manager` `403`; `tenant_id` enviado no corpo é ignorado; respostas sem campo de custo, valor ou taxa; eventos `engineering.specification_version.created`, `.updated` e `.approved` em `audit_events` com o ID da versão; variante sem ficha continua com `GET`/ativação de produto e consulta de estoque inalterados (FR-023, SC-005)

### Implementation for User Story 2

- [X] T020 [US2] Implementar em `src/engineering.rs` `SpecificationItem` (data-model.md › SpecificationItem.material_id, data-model.md › SpecificationItem.kind, data-model.md › SpecificationItem.quantity, data-model.md › SpecificationItem.unit, data-model.md › SpecificationItem.base_quantity, data-model.md › SpecificationItem.planned_loss), `RoutingOperation` (data-model.md › RoutingOperation.sequence, data-model.md › RoutingOperation.name, data-model.md › RoutingOperation.work_center_id, data-model.md › RoutingOperation.machine_id, data-model.md › RoutingOperation.setup_minutes, data-model.md › RoutingOperation.run_minutes_per_unit), `SpecificationContent` (data-model.md › SpecificationContent.notes, data-model.md › SpecificationContent.items, data-model.md › SpecificationContent.operations), `SpecificationVersion` com `replace_content` e `approve` (data-model.md › SpecificationVersion.number, data-model.md › SpecificationVersion.status, data-model.md › SpecificationVersion.revision, data-model.md › SpecificationVersion.content, data-model.md › SpecificationVersion.created_by, data-model.md › SpecificationVersion.approved_by) e `ApprovalReadiness`, usando `crate::materials::UnitOfMeasure::factor_to_reference` para converter, até T016 passar
- [X] T021 [US2] Ampliar `EngineeringRepository` e implementar em `src/engineering/application.rs` os casos de uso criar rascunho vazio (com chave de idempotência), substituir conteúdo, aprovar e obter versão (research.md R5, R6, R18), até T017 passar
- [X] T022 [US2] Implementar a persistência em `src/engineering/infrastructure.rs`: criação com `INSERT ... ON CONFLICT DO NOTHING` + `FOR UPDATE` no cabeçalho, número por `next_version_number`, registro em `engineering_creation_requests` verificado antes das regras; substituição de conteúdo com `FOR UPDATE` na versão, perfis das referências novas/trocadas pelos adapters, `DELETE`+`INSERT` dos itens e operações e `revision + 1`; aprovação sob lock do cabeçalho com relatório de referências completo pelos adapters, obsolescência da vigente anterior antes de aprovar a nova; leitura com três consultas por `(tenant_id, version_id)`; auditoria na mesma transação (research.md R4, R8, R14), até T018 passar
- [X] T023 [US2] Implementar em `src/presentation/engineering.rs` as rotas `POST /variants/{variant_id}/specification-versions` (sem `source_version_id` nesta história), `GET/PUT /specification-versions/{version_id}` e `POST .../approve` com DTOs conforme `contracts/engineering.yaml` (CreateVersionRequest, ReplaceContentRequest, RevisionRequest, SpecificationVersion, Item, Operation), decimais como string, até T019 passar

**Checkpoint**: uma variante ganha versão aprovada de ponta a ponta

---

## Phase 5: User Story 3 - Revisar uma ficha aprovada sem alterar o histórico (Priority: P1)

**Goal**: revisão a partir de versão da mesma variante, obsolescência manual, exclusão de rascunho e serialização sob concorrência (FR-003–FR-008, FR-010, FR-022, FR-026, FR-028)

**Independent Test**: spec US3 — aprovar v1, revisar (v2), alterar, aprovar, v1 obsoleta e idêntica; tornar a vigente obsoleta deixa a variante sem vigente

### Tests for User Story 3 ⚠️

- [X] T024 [P] [US3] Testes (Red) de domínio em `tests/unit/engineering.rs`: `SpecificationVersion::make_obsolete` só em `Approved` (`InvalidTransition` para `Draft`), `is_deletable` só em `Draft`; criar revisão de uma versão copia itens e operações iguais com `origin = Revision` e `source_version_id` (data-model.md › SpecificationVersion.origin, .source_version_id)
- [X] T025 [P] [US3] Testes (Red) de aplicação com fakes em `tests/unit/engineering/application.rs`: revisão a partir de versão aprovada, obsoleta ou rascunho da mesma variante cria o rascunho com o próximo número e não verifica referências ativas (D4); com rascunho aberto → `Conflict(DraftAlreadyExists)`; tornar obsoleta: vigente → obsoleta; já obsoleta → mesma versão sem evento; rascunho → `Conflict(InvalidTransition)`; excluir: rascunho → ok, aprovada/obsoleta → `Conflict(InvalidTransition)`; número de rascunho excluído não é reaproveitado; variante arquivada permite excluir e editar rascunho e tornar obsoleta (D8)
- [X] T026 [P] [US3] Testes (Red) HTTP + PostgreSQL em `tests/integration/engineering_api.rs`: cenários 1–6 da US3; `DELETE` de rascunho `204` e de aprovada `409 invalid_transition`; número após exclusão não se repete; concorrência com PostgreSQL — várias aprovações simultâneas (rascunho aprovado em paralelo com a mesma `revision`) e várias criações simultâneas de rascunho da mesma variante terminam com no máximo uma vigente e um rascunho, as demais respostas `200` idênticas ou `409`, nenhuma `500` (SC-002); a versão obsoleta mantém itens e operações idênticos ao aprovado; eventos `.revised`, `.obsoleted` (inclusive o da obsolescência automática) e `.deleted`

### Implementation for User Story 3

- [X] T027 [US3] Implementar em `src/engineering.rs` `make_obsolete` (data-model.md › SpecificationVersion.obsoleted_by), `is_deletable` e a criação de revisão e de cópia (data-model.md › SpecificationVersion.origin, data-model.md › SpecificationVersion.source_version_id), até T024 passar
- [X] T028 [US3] Implementar em `src/engineering/application.rs` criar com `source_version_id` da mesma variante (revisão), tornar obsoleta e excluir rascunho, até T025 passar
- [X] T029 [US3] Implementar em `src/engineering/infrastructure.rs` revisão (cópia de itens/operações em SQL na mesma transação, sem consultar estado ativo), obsolescência e exclusão sob o lock do cabeçalho com auditoria; e em `src/presentation/engineering.rs` `DELETE /specification-versions/{version_id}`, `POST .../obsolete` e `source_version_id` no `POST` de criação, até T026 passar

**Checkpoint**: histórico imutável e transições serializadas

---

## Phase 6: User Story 4 - Copiar a especificação de uma variante para outra (Priority: P2)

**Goal**: cópia de versão de qualquer estado para outra variante da loja (FR-008, FR-022, FR-025)

**Independent Test**: spec US4 — copiar a versão aprovada da M para a G; a G ganha rascunho idêntico, independente da origem

### Tests for User Story 4 ⚠️

- [X] T030 [P] [US4] Testes (Red) de aplicação com fakes em `tests/unit/engineering/application.rs`: origem de outra variante → rascunho com `origin = Copy`, próximo número da variante de destino e conteúdo igual; origem de outro tenant → `NotFound`; destino arquivado → `Conflict(ArchivedVariant)`; destino com rascunho → `Conflict(DraftAlreadyExists)`; alterar o destino não altera a origem
- [X] T031 [P] [US4] Testes (Red) HTTP + PostgreSQL em `tests/integration/engineering_api.rs`: cenários 1–3 da US4; cópia de rascunho de outra variante e posterior exclusão da origem deixa `source_version_id: null` e `origin: copy` no destino; repetir a criação com a mesma chave depois da exclusão do rascunho criado → `409 idempotency_key_reused`; evento `.copied`

### Implementation for User Story 4

- [X] T032 [US4] Implementar a cópia entre variantes em `src/engineering/application.rs` e `src/engineering/infrastructure.rs` (origem resolvida no tenant da sessão; cabeçalho do destino travado; `origin = 'copy'`), até T030 e T031 passarem

**Checkpoint**: cópia entre variantes funciona

---

## Phase 7: User Story 5 - Consultar fichas e roteiros (Priority: P2)

**Goal**: listar versões e obter a vigente (FR-024, FR-025, FR-027, FR-029, FR-030)

**Independent Test**: spec US5 — variante com versões obsoleta, vigente e rascunho; listar, obter vigente e cada versão

### Tests for User Story 5 ⚠️

- [X] T033 [P] [US5] Testes (Red) de aplicação com fakes em `tests/unit/engineering/application.rs`: listar exige `engineering.read`, ordena por número e valida `limit` (1–100) e `offset` (≤ 10.000) → `Validation`; vigente ausente → `None`; variante de outro tenant → `NotFound`
- [X] T034 [P] [US5] Testes (Red) HTTP + PostgreSQL em `tests/integration/engineering_api.rs`: cenários 1–3 da US5 (lista paginada com estados e instantes; `current` com `version: null`; `403` sem permissão); matriz entre tenants de todas as oito operações com variante, versão, versão de origem, material, centro e máquina do tenant B usados pelo tenant A → `404` com corpo idêntico ao de ID inexistente, sem alterar nada no tenant B (SC-003)

### Implementation for User Story 5

- [X] T035 [US5] Implementar listagem e vigente em `src/engineering/application.rs`, `src/engineering/infrastructure.rs` (índice `(tenant_id, variant_id, version_number)`) e as rotas `GET /variants/{variant_id}/specification-versions` e `GET .../current` em `src/presentation/engineering.rs` (SpecificationVersionSummary, CurrentVersion), até T033 e T034 passarem

**Checkpoint**: todas as operações do contrato funcionam e estão isoladas por loja

---

## Phase 8: Polish & Cross-Cutting Concerns

- [X] T036 [P] Publicar `docs/openapi-admin-engineering.yaml` a partir de `specs/003-bom-routing-versions/contracts/engineering.yaml`, ajustado ao comportamento implementado; acrescentar em `docs/openapi-admin-materials.yaml`, na remoção de conversão, que o `409` também ocorre quando a unidade está em uso por item de ficha técnica (research.md R16); validar com `python scripts/validate-openapi.py`
- [X] T037 [P] Teste HTTP em `tests/integration/engineering_api.rs`: remover pela API do Materials uma conversão usada por item de ficha → `409` no formato já documentado e a conversão continua existindo (FR-020)
- [X] T038 Acrescentar ao `README.md` uma seção "Ficha técnica e roteiro" no padrão das seções de contexto existentes, com as permissões `engineering.read`/`engineering.manage` e os papéis que as recebem, link para `docs/openapi-admin-engineering.yaml`, pré-requisitos (`TEST_DATABASE_URL`, base dedicada) e os comandos exatos `cargo test --locked --test engineering_api` e `cargo test --locked --test migrations engineering`; atualizar `docs/saida-parte-1-admin.md` com o Ciclo 18; marcar P1-85 a P1-89 como `[x]` em `docs/backend_parte_1_admin.md` somente depois de todos os gates passarem
- [X] T039 Executar os cenários de `quickstart.md` e todos os gates do CI (`cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo check --locked`, `cargo test --locked`, `cargo audit`, `python scripts/validate-openapi.py`); registrar os resultados reais

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup (Phase 1)**: sem dependências
- **US1 / ADR (Phase 2)**: depois do Setup; bloqueia todo código de produção
- **Foundational (Phase 3)**: depois da Fase 2; bloqueia US2–US5
- **US2 (Phase 4)**: depois da Fundação
- **US3 (Phase 5)**: depende de US2 (revisa versões aprovadas)
- **US4 (Phase 6)**: depende de US3 (reusa a criação com origem)
- **US5 (Phase 7)**: depende de US2; a matriz entre tenants percorre as rotas de US2–US4
- **Polish (Phase 8)**: depois das histórias

### Within Each User Story

- Testes (Red) antes da implementação, falhando pelo motivo esperado
- Domínio → aplicação → infraestrutura → apresentação
- As tarefas de uma história que editam o mesmo arquivo rodam em sequência

### Parallel Opportunities

- T006, T008, T010 e T012 (arquivos diferentes) em paralelo dentro da Fundação
- Os testes Red de cada história (domínio, aplicação, migration, HTTP) são de arquivos diferentes e podem ser escritos em paralelo
- T036 e T037 em paralelo

---

## Parallel Example: User Story 2

```bash
# Escrever juntos os testes Red da US2:
Task: "T016 Testes de domínio em tests/unit/engineering.rs"
Task: "T017 Testes de aplicação em tests/unit/engineering/application.rs"
Task: "T018 Testes de constraint em tests/integration/migrations.rs"
Task: "T019 Testes HTTP em tests/integration/engineering_api.rs"
```

---

## Implementation Strategy

### MVP First

1. Setup → ADR (US1) → Fundação
2. US2 (montar e aprovar) → validar de forma independente

### Incremental Delivery

1. US3 (revisão, obsolescência, concorrência)
2. US4 (cópia entre variantes)
3. US5 (consultas e matriz entre tenants)
4. Polish: contratos publicados, README, saída da Parte 1, gates e status do plano

---

## Notes

- Nenhum commit, push ou branch nova faz parte destas tarefas
- Não remover nem enfraquecer testes existentes
- Toda decisão nova vai para `decisoes-autonomas.md`
