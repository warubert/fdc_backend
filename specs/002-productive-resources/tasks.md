---

description: "Tasks do Ciclo 17 — recursos produtivos"
---

# Tasks: Recursos produtivos

**Input**: Design documents from `/specs/002-productive-resources/`

**Prerequisites**: [plan.md](plan.md), [spec.md](spec.md), [research.md](research.md), [data-model.md](data-model.md), [contracts/resources.yaml](contracts/resources.yaml), [quickstart.md](quickstart.md), [decisoes-autonomas.md](decisoes-autonomas.md)

**Tests**: obrigatórios. O AGENTS.md exige TDD (Red-Green-Refactor): cada tarefa de teste é escrita e executada antes da implementação correspondente e deve falhar pelo motivo esperado. Corpos de teste ficam em `tests/` (unitários em `tests/unit/` espelhando `src/`, ligados por `#[cfg(test)] #[path = "..."] mod tests;`; integração em `tests/integration/`, registrada em `Cargo.toml`).

**Organization**: tarefas agrupadas por história. US1 (ADR) vem antes de qualquer código, porque o AGENTS.md exige a decisão registrada antes da implementação (P1-81).

## Format: `[ID] [P?] [Story] Description`

- **[P]**: pode rodar em paralelo (arquivos diferentes, sem dependência pendente)
- **[Story]**: história da spec (US1…US5)
- Citações de campo usam `data-model.md` › `Entidade.campo`

---

## Phase 1: Setup

**Purpose**: alvos de teste e esqueleto de módulos para o crate compilar entre as tarefas

- [X] T001 Registrar o alvo de integração `resources_api` (path `tests/integration/resources_api.rs`) em `Cargo.toml` e criar o arquivo com o helper de setup (tenants A e B, um usuário por papel, cliente HTTP autenticado, `TEST_DATABASE_URL`, identificadores exclusivos e limpeza), seguindo `tests/integration/inventory_valuation_api.rs`
- [X] T002 [P] Criar `src/resources.rs`, `src/resources/application.rs`, `src/resources/infrastructure.rs` e `src/presentation/resources.rs` vazios (com `pub mod resources;` em `src/lib.rs` e `src/presentation.rs`), e `tests/unit/resources.rs` e `tests/unit/resources/application.rs` vazios ligados por `#[cfg(test)] #[path = "../tests/unit/resources.rs"] mod tests;` em `src/resources.rs` e `#[cfg(test)] #[path = "../../tests/unit/resources/application.rs"] mod tests;` em `src/resources/application.rs`

---

## Phase 2: User Story 1 - Registrar a decisão de Resources (Priority: P1) ⚠️ bloqueante

**Goal**: ADR-019 publicado e ADR-003/ADR-017 coerentes (FR-001, FR-002)

**Independent Test**: cada item do aceite de P1-81 tem decisão e alternativas no ADR-019; ADR-003 e ADR-017 apontam para ele

> Mudança documental: a verificação é objetiva (checklist do aceite e coerência entre documentos), sem teste artificial.

- [X] T003 [US1] Escrever `docs/decisions/ADR-019-recursos-produtivos.md` (status Accepted; contexto Ciclo 17): colaborador com dados mínimos (nome, função, matrícula opcional; sem CPF, contato, endereço, nascimento ou remuneração; sem exigir usuário do sistema), função, centro de trabalho, máquina (research.md R8); taxas em BRL/hora com 6 casas sem arredondar, início de vigência, fim derivado, sem sobreposição, imutáveis, cancelamento só antes de valer, reajuste não antes de hoje UTC e primeira taxa livre (R3–R6, decisões D2 e D7); taxa de mão de obra por centro de trabalho (clarify Q1); custo de máquina = depreciação + energia + manutenção, e regra de que esses componentes não podem entrar no overhead do Ciclo 19; permissões e papéis (R7, clarify Q2, D5); auditoria sem PII (R9); fora do escopo (turnos, capacidade, apontamentos, overhead, anonimização de colaborador); alternativas consideradas (clarify e research)
- [X] T004 [US1] Adicionar nota de status em `docs/decisions/ADR-003-autorizacao-equipe-auditoria.md` (permissões `resources.*` e papel `production_manager` pelo ADR-019) e em `docs/decisions/ADR-017-escopo-industrial-parte-1.md` (papéis e permissões de Resources decididos no ADR-019)
- [X] T005 [US1] Verificar a coerência: conferir, item por item, o aceite de P1-81 em `docs/backend_parte_1_admin.md` contra o ADR-019 e confirmar por `grep -n "production_manager\|resources\." docs/decisions/` que ADR-003, ADR-017 e ADR-019 não se contradizem

**Checkpoint**: decisão registrada; nenhum código de produção foi escrito antes deste ponto

---

## Phase 3: Foundational (Blocking Prerequisites)

**Purpose**: permissões, tipos de domínio compartilhados, schema, portas e composição usados por todas as histórias

**⚠️ CRITICAL**: começa só depois do ADR da Fase 2; nenhuma história de implementação (US2–US5) começa antes desta fase

- [X] T006 [P] Teste (Red) em `tests/unit/identity.rs`: `Role::from_key("production_manager")` existe; `production_manager` tem exatamente `resources.read`, `resources.manage`, `resources.employees.read`, `resources.employees.manage`, `inventory.costs.read` e `notifications.read`; `owner` e `administrator` têm as quatro de Resources; `auditor` tem `resources.read` e não as de colaborador nem `resources.manage`; `catalog_manager`, `materials_manager`, `inventory_manager`, `procurement_manager` e `customer_manager` não têm nenhuma de Resources
- [X] T007 Implementar em `src/identity.rs` `Permission::ResourcesRead|ResourcesManage|ResourcesEmployeesRead|ResourcesEmployeesManage` com as chaves e `Role::ProductionManager` em `Role::ALL`, conforme data-model.md › Identity (Permission, Role::ProductionManager, OWNER_PERMISSIONS, ADMINISTRATOR_PERMISSIONS, AUDITOR_PERMISSIONS), até T006 passar
- [X] T008 [P] Testes (Red) de domínio compartilhado em `tests/unit/resources.rs`: `CivilDate` (data-model.md › CivilDate) aceita `2028-02-29`, `2000-01-01` e `9999-12-31`, recusa `2027-02-29`, `2026-13-01`, `2026-04-31`, `1999-12-31`, `2026-1-01` e texto com espaços, formata de volta igual e ordena corretamente; conversão de dias desde 1970-01-01 para `CivilDate` acerta datas conhecidas (0 → 1970-01-01, 19723 → 2024-01-01, 20819 → 2027-01-01); `ResourceCode` (data-model.md › ResourceCode) faz trim, aceita 1–30 caracteres e recusa vazio, 31 caracteres e caracteres de controle; `ResourceStatus` (data-model.md › ResourceStatus) tem as chaves `active`/`inactive`
- [X] T009 Implementar em `src/resources.rs` os newtypes de ID (data-model.md › WorkCenterId, MachineId, JobFunctionId, EmployeeId, LaborRateId, MachineRateId), `ResourceStatus`, `ResourceCode`, `CivilDate` (com `from_days_since_unix_epoch`) e `ResourcesError` (data-model.md › ResourcesError), sem `sqlx`, `axum` nem `async fn`, até T008 passar
- [X] T010 [P] Testes (Red) de migration em `tests/integration/migrations.rs`: a 0022 aplica sobre a base existente; aceita `production_manager` em `memberships.role_key` e `team_invitations.role_key` e continua aceitando todos os papéis anteriores; aceita as 16 ações e os 6 tipos de entidade novos em `audit_events` e continua aceitando todos os valores anteriores (data-model.md › Alterações em tabelas existentes); as tabelas e índices de data-model.md › resources_work_centers, resources_machines, resources_job_functions, resources_employees, resources_labor_rates e resources_machine_rates existem (os testes de constraint de cada tabela ficam nas histórias)
- [X] T011 Escrever `migrations/0022_resources.sql` com as seis tabelas, checks, FKs compostas, índices únicos (inclusive os parciais), triggers de imutabilidade das taxas e a ampliação das constraints de papel (lista vigente da 0012 + `production_manager`) e de auditoria (lista vigente da 0021 + ações/tipos de research.md R9), implementando cada coluna citada — data-model.md › resources_work_centers.id, data-model.md › resources_work_centers.tenant_id, data-model.md › resources_work_centers.name, data-model.md › resources_work_centers.code, data-model.md › resources_work_centers.description, data-model.md › resources_work_centers.status, data-model.md › resources_work_centers.created_at, data-model.md › resources_work_centers.updated_at; data-model.md › resources_machines.id, data-model.md › resources_machines.tenant_id, data-model.md › resources_machines.work_center_id, data-model.md › resources_machines.name, data-model.md › resources_machines.code, data-model.md › resources_machines.status, data-model.md › resources_machines.created_at, data-model.md › resources_machines.updated_at; data-model.md › resources_job_functions.id, data-model.md › resources_job_functions.tenant_id, data-model.md › resources_job_functions.name, data-model.md › resources_job_functions.status, data-model.md › resources_job_functions.created_at, data-model.md › resources_job_functions.updated_at; data-model.md › resources_employees.id, data-model.md › resources_employees.tenant_id, data-model.md › resources_employees.job_function_id, data-model.md › resources_employees.name, data-model.md › resources_employees.registration_code, data-model.md › resources_employees.status, data-model.md › resources_employees.created_at, data-model.md › resources_employees.updated_at; data-model.md › resources_labor_rates.id, data-model.md › resources_labor_rates.tenant_id, data-model.md › resources_labor_rates.work_center_id, data-model.md › resources_labor_rates.hourly_rate, data-model.md › resources_labor_rates.effective_from, data-model.md › resources_labor_rates.idempotency_key, data-model.md › resources_labor_rates.created_by_user_id, data-model.md › resources_labor_rates.created_at, data-model.md › resources_labor_rates.cancelled_at, data-model.md › resources_labor_rates.cancelled_by_user_id; data-model.md › resources_machine_rates.id, data-model.md › resources_machine_rates.tenant_id, data-model.md › resources_machine_rates.machine_id, data-model.md › resources_machine_rates.depreciation_per_hour, data-model.md › resources_machine_rates.energy_per_hour, data-model.md › resources_machine_rates.maintenance_per_hour, data-model.md › resources_machine_rates.hourly_rate, data-model.md › resources_machine_rates.effective_from, data-model.md › resources_machine_rates.idempotency_key, data-model.md › resources_machine_rates.created_by_user_id, data-model.md › resources_machine_rates.created_at, data-model.md › resources_machine_rates.cancelled_at, data-model.md › resources_machine_rates.cancelled_by_user_id — e data-model.md › Alterações em tabelas existentes, até T010 passar
- [X] T012 Definir em `src/resources/application.rs` a porta `Clock` (`today_utc() -> CivilDate`) com `SystemClock` (data UTC a partir de `SystemTime` via `CivilDate::from_days_since_unix_epoch`), `ResourcesApplicationError` (`Validation`, `Unauthenticated`, `Forbidden`, `NotFound`, `Conflict(ConflictKind)`, `Storage`) com `ConflictKind` para cada código refinado de plan.md › Contrato HTTP, a porta `ResourcesRepository` (inicialmente vazia, ampliada por história) e `ResourcesService::new(identity, repository, clock)`, a tabela pura `required_permissions(operation) -> &'static [Permission]` com as permissões de cada operação e um helper de autorização que exige todas as permissões da operação e devolve o `TenantId` (research.md R7)
- [X] T013 [P] Teste (Red) de arquitetura em `tests/integration/architecture_boundaries.rs`: `src/resources.rs` não contém `sqlx`, `axum`, `presentation`, `reqwest` nem `async fn`; `src/resources/infrastructure.rs` contém `record_audit_event_on_connection` e não contém `audit_events`, `FROM materials`, `catalog_variants` nem `inventory_`; nenhum arquivo de `src/presentation/` fora de `resources.rs` registra rota `/api/v1/admin/resources`, e nenhuma rota de Resources fica fora de `/api/v1/admin/`. Rodar e confirmar que falha porque `src/resources/infrastructure.rs` ainda não chama `record_audit_event_on_connection`
- [X] T014 Implementar em `src/resources/infrastructure.rs` o `PgResourcesRepository::new(database)` e o helper `insert_resources_audit_on_connection` que chama `record_audit_event_on_connection` do Identity (research.md R9); em `src/presentation/resources.rs` o `router()` vazio, o `map_resources_error` (com `ApiError::refined` para os códigos de plan.md › Contrato HTTP) e os DTOs de paginação/status; compor o serviço e o router em `src/bootstrap.rs`, até T013 passar

**Checkpoint**: crate compila com o contexto vazio composto; permissões, papel e schema prontos

---

## Phase 4: User Story 2 - Manter centros de trabalho e máquinas (Priority: P1) 🎯 MVP

**Goal**: CRUD, ativação/inativação e listagem de centros e máquinas (FR-003, FR-004, FR-007, FR-019–FR-022)

**Independent Test**: spec US2 — criar centro `COST`, máquina `RETA-01` nele, editar ambos, inativar a máquina, conferir que continua consultável e que `cost` duplicado é recusado

### Tests for User Story 2 ⚠️

- [X] T015 [P] [US2] Testes (Red) de domínio em `tests/unit/resources.rs`: `WorkCenter::new` valida data-model.md › WorkCenter.name (trim, 1–100), WorkCenter.code (`ResourceCode`) e WorkCenter.description (trim, ≤ 500, vazio → ausente); `Machine::new` valida Machine.name (1–100) e Machine.code e recusa centro inativo (`InactiveReference`) ou de outro tenant (`CrossTenantReference`); `Machine` troca de centro só para centro ativo e mantém o centro atual inativo sem erro quando não há troca (decisão D6); transições de status idempotentes
- [X] T016 [P] [US2] Testes (Red) de aplicação com fakes em `tests/unit/resources/application.rs`: criar/editar/mudar status de centro e máquina exige `resources.manage`; listar/obter exige `resources.read`; `auditor` lê e recebe `Forbidden` ao escrever; `catalog_manager` recebe `Forbidden`; centro/máquina de outro tenant → `NotFound`; centro inexistente na criação de máquina → `NotFound`; código duplicado → `Conflict(DuplicateCode)`; centro inativo → `Conflict(InactiveReference)`; `limit` > 100 ou `offset` > 10.000 → `Validation`
- [X] T017 [P] [US2] Testes (Red) de constraint em `tests/integration/migrations.rs`: recusam data-model.md › resources_work_centers.code duplicado com outra caixa no mesmo tenant e aceitam em outro tenant; recusam resources_work_centers.name vazio/101 caracteres, resources_work_centers.description com 501 caracteres e resources_work_centers.status fora do enum; recusam resources_machines.work_center_id de outro tenant (FK composta) e resources_machines.code duplicado com outra caixa
- [X] T018 [P] [US2] Testes (Red) HTTP + PostgreSQL em `tests/integration/resources_api.rs`: fluxo da US2 (cenários 1–5) com `production_manager`; `PUT /status` idempotente; filtro `status` e `work_center_id` e paginação; `409 duplicate_code` e `409 inactive_reference`; `auditor` `200` em leitura e `403` em escrita; `catalog_manager` `403`; `404` idêntico para ID de outro tenant e ID inexistente; `tenant_id` do tenant B enviado no corpo é ignorado e o recurso é criado no tenant da sessão (FR-019); respostas sem nenhum campo de taxa; eventos `resources.work_center.*` e `resources.machine.*` em `audit_events` com o ID da entidade

### Implementation for User Story 2

- [X] T019 [US2] Implementar `WorkCenter` e `Machine` em `src/resources.rs` (data-model.md › WorkCenter.name, WorkCenter.code, WorkCenter.description, WorkCenter.status, Machine.name, Machine.code, Machine.work_center_id, Machine.status) até T015 passar
- [X] T020 [US2] Ampliar `ResourcesRepository` e implementar os casos de uso de centro e máquina em `src/resources/application.rs` (listar com filtro e paginação, obter, criar, atualizar, mudar status) até T016 passar
- [X] T021 [US2] Implementar a persistência de centros e máquinas em `src/resources/infrastructure.rs` (FOR UPDATE ao trocar centro e ao mudar status; mapeamento de `resources_work_centers_tenant_code_unique` e `resources_machines_tenant_code_unique` para `DuplicateCode`; auditoria na mesma transação; status atual sem alteração nem auditoria), respeitando data-model.md › resources_work_centers e › resources_machines, até T017 passar
- [X] T022 [US2] Implementar rotas e DTOs de `work-centers` e `machines` em `src/presentation/resources.rs` conforme `contracts/resources.yaml` (schemas WorkCenter, WorkCenterRequest, Machine, MachineRequest, StatusRequest) até T018 passar

**Checkpoint**: centros e máquinas funcionam de ponta a ponta

---

## Phase 5: User Story 3 - Manter colaboradores e funções com acesso restrito (Priority: P1)

**Goal**: CRUD de funções e colaboradores; colaboradores só com permissões próprias (FR-005–FR-007, FR-017, FR-019–FR-022)

**Independent Test**: spec US3 — `production_manager` cria função e colaboradora `M-001`; `auditor` recebe `403` em colaboradores

### Tests for User Story 3 ⚠️

- [X] T023 [P] [US3] Testes (Red) de domínio em `tests/unit/resources.rs`: `JobFunction::new` valida data-model.md › JobFunction.name (1–100); `Employee::new` valida Employee.name (1–200), Employee.registration_code (opcional, `ResourceCode`, vazio → ausente) e recusa função inativa ou de outro tenant; troca de função só para função ativa; manter a função atual inativa não falha (D6)
- [X] T024 [P] [US3] Testes (Red) de aplicação com fakes em `tests/unit/resources/application.rs`: funções exigem `resources.read`/`resources.manage`; colaboradores exigem `resources.employees.read`/`resources.employees.manage` e nunca aceitam só `resources.read`/`resources.manage`; `auditor` → `Forbidden` em colaboradores; nome de função duplicado → `Conflict(DuplicateName)`; matrícula duplicada → `Conflict(DuplicateRegistrationCode)`; função inativa → `Conflict(InactiveReference)`; função de outro tenant → `NotFound`
- [X] T025 [P] [US3] Testes (Red) de constraint em `tests/integration/migrations.rs`: recusam data-model.md › resources_job_functions.name duplicado com outra caixa; resources_employees.registration_code duplicado com outra caixa (e aceitam vários colaboradores sem matrícula); resources_employees.job_function_id de outro tenant; resources_employees.name com 201 caracteres; resources_employees.registration_code com espaços nas pontas
- [X] T026 [P] [US3] Testes (Red) HTTP + PostgreSQL em `tests/integration/resources_api.rs`: fluxo da US3 (cenários 1–5); `409 duplicate_name`, `409 duplicate_registration_code`, `409 inactive_reference`; `auditor` e `catalog_manager` `403` em todas as rotas de colaboradores, com corpo de erro genérico sem nome nem matrícula; `404` idêntico entre tenants; resposta de colaborador só com os campos do schema Employee (sem campo extra de dado pessoal); eventos `resources.employee.*` e `resources.job_function.*` sem nome nem matrícula (só IDs)

### Implementation for User Story 3

- [X] T027 [US3] Implementar `JobFunction` e `Employee` em `src/resources.rs` (data-model.md › JobFunction.name, JobFunction.status, Employee.name, Employee.job_function_id, Employee.registration_code, Employee.status) até T023 passar
- [X] T028 [US3] Implementar os casos de uso de funções e colaboradores em `src/resources/application.rs` até T024 passar
- [X] T029 [US3] Implementar a persistência de funções e colaboradores em `src/resources/infrastructure.rs` (mapeamento de `resources_job_functions_tenant_name_unique` e `resources_employees_tenant_registration_unique`; FOR UPDATE ao trocar função e mudar status; auditoria sem PII; nenhum `tracing` ou mensagem de erro com nome ou matrícula), respeitando data-model.md › resources_job_functions e › resources_employees, até T025 passar
- [X] T030 [US3] Implementar rotas e DTOs de `job-functions` e `employees` em `src/presentation/resources.rs` conforme `contracts/resources.yaml` (schemas JobFunction, JobFunctionRequest, Employee, EmployeeRequest) até T026 passar

**Checkpoint**: funções e colaboradores funcionam, com dados de colaborador restritos

---

## Phase 6: User Story 4 - Registrar taxas com vigência e histórico (Priority: P1)

**Goal**: taxas de mão de obra (por centro) e de máquina com vigência, imutáveis, idempotentes, canceláveis antes de valer, seguras sob concorrência (FR-008–FR-016, FR-018)

**Independent Test**: spec US4 — taxa de máquina 12,00 desde uma data passada, reajuste 15,00 numa data futura, consulta antes/no limite/depois; histórico inalterado; cancelamento da futura

### Tests for User Story 4 ⚠️

- [X] T031 [P] [US4] Testes (Red) de domínio em `tests/unit/resources.rs`: `HourlyRate` (data-model.md › HourlyRate) aceita 0 e 999999999.999999, recusa negativo, 7 casas (`Precision`) e acima do máximo; `MachineRateComposition` (data-model.md › MachineRateComposition) soma 5 + 4 + 3 = 12 exato; `RateSchedule::validate_new_rate` (data-model.md › RateSchedule) aceita primeira taxa no passado, recusa início ≤ último início (`RateNotAfterLatest`) e reajuste antes de hoje (`RateBeforeToday`), aceita reajuste hoje e no futuro; `effective_on` com taxas em 01/01 e 01/03 escolhe corretamente 31/12 (nenhuma), 01/01, 15/02, 28/02, 01/03 e 10/03, ignorando canceladas (data-model.md › RateEntry.cancelled); `ensure_cancellable` aceita início > hoje e recusa = hoje e passado (`RateAlreadyEffective`)
- [X] T032 [P] [US4] Testes (Red) de aplicação com fakes e relógio fixo em `tests/unit/resources/application.rs`: inclusão e cancelamento exigem `resources.manage` + `inventory.costs.read`; histórico e taxa vigente exigem `resources.read` + `inventory.costs.read` (`auditor` lê; `production_manager` lê e escreve; `inventory_manager`, que tem custo mas não `resources.read`, → `Forbidden`); a tabela pura de permissões exigidas por operação (`required_permissions`, research.md R7) declara exatamente {`resources.read`, `inventory.costs.read`} para leitura de taxas e {`resources.manage`, `inventory.costs.read`} para inclusão/cancelamento, cobrindo o caso sem custo que nenhum papel atual representa; recurso de outro tenant → `NotFound`; recurso inativo → `Conflict(InactiveResource)`; repetição com mesma chave e dados → taxa original; mesma chave com dados diferentes → `Conflict(IdempotencyKeyReused)`, verificada antes das regras de vigência; data de consulta inválida → `Validation`; sem taxa vigente → `None`
- [X] T033 [P] [US4] Testes (Red) de constraint em `tests/integration/migrations.rs`: recusam duas taxas não canceladas com o mesmo data-model.md › resources_labor_rates.effective_from no mesmo centro (e aceitam se uma estiver cancelada); resources_labor_rates.hourly_rate negativo; resources_labor_rates.idempotency_key repetida no tenant; resources_labor_rates.cancelled_at sem resources_labor_rates.cancelled_by_user_id; resources_machine_rates.hourly_rate diferente da soma de resources_machine_rates.depreciation_per_hour, resources_machine_rates.energy_per_hour e resources_machine_rates.maintenance_per_hour; resources_machine_rates.machine_id de outro tenant; o trigger recusa `UPDATE` de valor, data, recurso ou chave e a reversão do cancelamento, e recusa `DELETE`, em ambas as tabelas
- [X] T034 [P] [US4] Testes (Red) HTTP + PostgreSQL em `tests/integration/resources_api.rs`: fluxo da US4 (cenários 1–6) com datas relativas a hoje UTC; histórico ordenado e paginado com canceladas; `GET .../effective` com `rate: null`; `409 rate_not_after_latest`, `409 rate_before_today`, `409 rate_already_effective`, `409 inactive_resource`, `409 idempotency_key_reused`; `Idempotency-Key` ausente/inválido → `422`; valor com 7 casas → `422`; `hourly_rate` enviado no corpo da taxa de máquina é ignorado (como os demais campos desconhecidos nos DTOs existentes) e a resposta traz a soma dos componentes; `auditor` lê taxas e recebe `403` ao incluir; `catalog_manager` `403`; `404` idêntico entre tenants (inclusive `rate_id` de outro recurso); eventos `resources.labor_rate.*` e `resources.machine_rate.*`; repetição idempotente e cancelamento repetido sem novo evento
- [X] T035 [P] [US4] Teste (Red) concorrente em `tests/integration/resources_api.rs`: 8 inclusões simultâneas de taxa de máquina com o mesmo `effective_from` (chaves diferentes) no mesmo recurso → exatamente uma `201` e as demais `409`; 8 inclusões simultâneas com datas futuras distintas → o banco termina sem duas taxas não canceladas com o mesmo início e cada taxa aceita respeita R4 sobre as anteriores (SC-003)

### Implementation for User Story 4

- [X] T036 [US4] Implementar `HourlyRate`, `MachineRateComposition`, `RateEntry` e `RateSchedule` em `src/resources.rs` (data-model.md › HourlyRate, data-model.md › MachineRateComposition.depreciation, data-model.md › MachineRateComposition.energy, data-model.md › MachineRateComposition.maintenance, RateEntry.id, RateEntry.effective_from, RateEntry.cancelled, RateSchedule) até T031 passar
- [X] T037 [US4] Implementar os casos de uso de taxas em `src/resources/application.rs` (incluir, cancelar, histórico, vigente numa data), usando `Clock` para hoje UTC, até T032 passar
- [X] T038 [US4] Implementar a persistência de taxas em `src/resources/infrastructure.rs`: transação com verificação de idempotência, `SELECT ... FOR UPDATE` na linha do centro/máquina, exigência de recurso ativo, carga dos inícios não cancelados, `RateSchedule::validate_new_rate`, `INSERT` e auditoria; cancelamento com `FOR UPDATE` na taxa, idempotente, `ensure_cancellable` e auditoria; datas por `$n::date` e `to_char(..., 'YYYY-MM-DD')`; mapeamento de `resources_labor_rates_active_start_unique` e do índice equivalente das máquinas para `RateNotAfterLatest`; respeitando data-model.md › resources_labor_rates e › resources_machine_rates; até T033 passar
- [X] T039 [US4] Implementar rotas e DTOs de `labor-rates` e `rates` (histórico, inclusão com `Idempotency-Key`, `effective`, `cancel`) em `src/presentation/resources.rs` conforme `contracts/resources.yaml` (schemas LaborRate, LaborRateRequest, MachineRate, MachineRateRequest, CivilDate) até T034 e T035 passarem

**Checkpoint**: taxas com vigência e histórico funcionam de ponta a ponta, sob concorrência

---

## Phase 7: User Story 5 - Consultar recursos para os próximos ciclos (Priority: P2)

**Goal**: leituras sem dado pessoal e sem valor para quem não tem custo; matriz completa de acesso entre tenants (FR-018, FR-019, FR-021, SC-004, SC-005)

**Independent Test**: spec US5 — `auditor` (com `resources.read` e custo, sem colaboradores) lista ativos e consulta taxa vigente; nenhuma resposta de centro, máquina ou função traz valor de taxa ou dado pessoal; o caso sem custo é coberto na aplicação (T032, decisão D9)

- [X] T040 [P] [US5] Testes HTTP + PostgreSQL em `tests/integration/resources_api.rs`: US5 cenário 1 (filtro `status=active` com paginação em centros, máquinas e funções, com `auditor`); US5 cenário 2 é coberto na camada de aplicação por T032, porque nenhum papel da matriz de research.md R7 tem `resources.read` sem `inventory.costs.read`; aqui, conferir que as respostas de centros e máquinas não têm campo de taxa; matriz entre tenants que percorre todas as operações com ID dos 18 caminhos de `contracts/resources.yaml` com IDs do tenant B autenticado no tenant A e compara status e corpo com os de um ID inexistente (SC-005); varredura de todas as respostas de centros, máquinas e funções confirmando ausência de campos de valor de taxa e de dados de colaborador (SC-004)
- [X] T041 [US5] Corrigir em `src/presentation/resources.rs` ou `src/resources/application.rs` qualquer divergência encontrada por T040 (se não houver, registrar no relatório que T040 passou sem mudanças)

**Checkpoint**: todas as histórias funcionam e a matriz de acesso está coberta

---

## Phase 8: Polish & Cross-Cutting Concerns

- [X] T042 [P] Publicar `docs/openapi-admin-resources.yaml` a partir de `specs/002-productive-resources/contracts/resources.yaml`, ajustado ao comportamento implementado (códigos refinados, campos), e acrescentar `production_manager` aos enums/descrições de papel em `docs/openapi-admin-identity.yaml`; validar com `python scripts/validate-openapi.py`
- [X] T043 [P] Teste HTTP em `tests/integration/team_management.rs`: o proprietário convida um e-mail com papel `production_manager` e troca o papel de um membro para `production_manager`; a membership resultante recebe `200` em `GET /api/v1/admin/resources/employees`
- [X] T044 Acrescentar ao `README.md` uma seção "Recursos produtivos" no padrão das seções de contexto existentes, com link para `docs/openapi-admin-resources.yaml`, pré-requisitos (`TEST_DATABASE_URL`, base dedicada) e os comandos exatos `cargo test --locked --test resources_api` e `cargo test --locked --test migrations resources`; marcar P1-81 a P1-84 como `[x]` em `docs/backend_parte_1_admin.md` somente depois de todos os gates passarem
- [X] T045 Executar os cenários de `quickstart.md` e todos os gates do CI (`cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo check --locked`, `cargo test --locked`, `cargo audit`, `python scripts/validate-openapi.py`); revisar as ocorrências de `grep -rn "tracing::\|name\|registration_code" src/resources/infrastructure.rs src/presentation/resources.rs` e confirmar que nenhuma mensagem de log ou de erro inclui nome ou matrícula de colaborador; registrar os resultados reais

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup (Phase 1)**: sem dependências
- **US1 / ADR (Phase 2)**: depois do Setup; bloqueia todo código de produção
- **Foundational (Phase 3)**: depois da Fase 2; bloqueia US2–US5
- **US2 (Phase 4)**: depois da Fundação
- **US3 (Phase 5)**: depois da Fundação; independente de US2
- **US4 (Phase 6)**: depende de US2 (taxas referenciam centro e máquina)
- **US5 (Phase 7)**: depende de US2, US3 e US4 (percorre todas as rotas)
- **Polish (Phase 8)**: depois das histórias desejadas

### Within Each User Story

- Testes (Red) antes da implementação, falhando pelo motivo esperado
- Domínio → aplicação → infraestrutura → apresentação
- As tarefas de uma história que editam o mesmo arquivo rodam em sequência

### Parallel Opportunities

- T006, T008, T010 e T013 (arquivos diferentes) em paralelo dentro da Fundação
- Os quatro testes Red de cada história (domínio, aplicação, migration, HTTP) são de arquivos diferentes e podem ser escritos em paralelo
- US2 e US3 podem ser implementadas em paralelo depois da Fundação
- T042 e T043 em paralelo

---

## Parallel Example: User Story 4

```bash
# Escrever juntos os testes Red da US4:
Task: "T031 Testes de domínio de taxas em tests/unit/resources.rs"
Task: "T032 Testes de aplicação de taxas em tests/unit/resources/application.rs"
Task: "T033 Testes de constraint de taxas em tests/integration/migrations.rs"
Task: "T034 Testes HTTP de taxas em tests/integration/resources_api.rs"
```

---

## Implementation Strategy

### MVP First

1. Setup → ADR (US1) → Fundação
2. US2 (centros e máquinas) → validar de forma independente
3. US4 (taxas) sobre US2 → validar

### Incremental Delivery

1. US3 (colaboradores e funções) em paralelo ou depois de US2
2. US5 fecha a matriz de acesso entre tenants
3. Polish: contratos publicados, convite de `production_manager`, gates e status do plano

---

## Notes

- Nenhum commit, push ou branch nova faz parte destas tarefas
- Não remover nem enfraquecer testes existentes
- Toda decisão nova vai para `decisoes-autonomas.md`

## Phase 9: Convergence

- [X] T046 Tornar atômica a consulta de taxa vigente: substituir `labor_rate_entries`/`get_labor_rate` e `machine_rate_entries`/`get_machine_rate` por uma leitura única do histórico do recurso (uma consulta SQL) e escolher a taxa com `RateSchedule::effective_on` sobre esse mesmo resultado em `src/resources/application.rs`, para que um cancelamento concorrente nunca devolva taxa cancelada como vigente; cobrir com teste de aplicação em `tests/unit/resources/application.rs` cujo fake falha se a taxa for lida em consulta separada, per FR-012a / SC-001 (partial)
