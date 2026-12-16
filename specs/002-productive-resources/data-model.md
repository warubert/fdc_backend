# Data Model — Ciclo 17: Recursos produtivos

Migration nova: `migrations/0022_resources.sql`. Todas as tabelas têm `tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE`, `PRIMARY KEY (id)`, `UNIQUE (tenant_id, id)` (alvo das FKs compostas) e índices iniciados por `tenant_id`. Regras de política: [research.md](research.md).

## Domínio (`src/resources.rs`)

| Tipo | Descrição / invariantes |
|---|---|
| `WorkCenterId`, `MachineId`, `JobFunctionId`, `EmployeeId`, `LaborRateId`, `MachineRateId` | newtypes de `Uuid` |
| `ResourceStatus` | `Active` \| `Inactive`; `key()` → `active`/`inactive` |
| `ResourceCode` | trim; 1–30 caracteres; sem caracteres de controle; comparação de unicidade sem distinção de maiúsculas/minúsculas (feita no banco) |
| `CivilDate` | ano/mês/dia válidos no calendário gregoriano; faixa 2000-01-01..=9999-12-31; parse/format estrito `YYYY-MM-DD`; `Ord` |
| `HourlyRate` | `Decimal` ≥ 0, escala ≤ 6, ≤ 999999999.999999; nunca arredonda |
| `MachineRateComposition` | `depreciation`, `energy`, `maintenance` (`HourlyRate` cada); `total()` = soma exata (escala ≤ 6, dentro do máximo) |
| `WorkCenter` | `id`, `tenant_id`, `name` (trim, 1–100), `code: ResourceCode`, `description: Option` (trim, ≤ 500, vazio → `None`), `status` |
| `Machine` | `id`, `tenant_id`, `name` (1–100), `code`, `work_center_id`, `status`; criação/troca de centro exige centro ativo do mesmo tenant |
| `JobFunction` | `id`, `tenant_id`, `name` (1–100), `status` |
| `Employee` | `id`, `tenant_id`, `name` (1–200), `job_function_id`, `registration_code: Option<ResourceCode>`, `status`; criação/troca de função exige função ativa do mesmo tenant |
| `RateEntry` | `id`, `effective_from: CivilDate`, `cancelled: bool` (visão mínima usada pelas regras de vigência) |
| `RateSchedule` (funções puras) | `validate_new_rate(existing_active_starts, new_start, today) -> Result` (R4); `effective_on(entries, date) -> Option<id>` ignora canceladas e escolhe o maior início ≤ data; `ensure_cancellable(effective_from, today)` exige `effective_from > today` |
| `ResourcesError` | `Validation`, `Precision`, `InactiveReference` (referência inativa em criação/troca), `InactiveResource` (taxa para recurso inativo), `CrossTenantReference`, `RateNotAfterLatest`, `RateBeforeToday`, `RateAlreadyEffective` |

Transições de estado: `active ⇄ inactive` (idempotente). Taxa: `vigente/futura → cancelled` somente se futura; `cancelled` é terminal.

## Tabelas

### `resources_work_centers`

| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID | PK |
| `tenant_id` | UUID | NOT NULL, FK tenants ON DELETE CASCADE |
| `name` | TEXT | NOT NULL, `char_length(btrim(name)) BETWEEN 1 AND 100` |
| `code` | TEXT | NOT NULL, `char_length(code) BETWEEN 1 AND 30`, `code = btrim(code)`; único por tenant em `lower(code)` |
| `description` | TEXT | NULL, `char_length(description) <= 500` |
| `status` | TEXT | NOT NULL, `IN ('active','inactive')` |
| `created_at` | TIMESTAMPTZ | NOT NULL DEFAULT now() |
| `updated_at` | TIMESTAMPTZ | NOT NULL DEFAULT now(); atualizado a cada alteração |

Índices: `UNIQUE (tenant_id, id)`; `UNIQUE INDEX resources_work_centers_tenant_code_unique ON (tenant_id, lower(code))`; `INDEX (tenant_id, status, lower(code), id)`.

### `resources_machines`

| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID | PK |
| `tenant_id` | UUID | NOT NULL, FK tenants ON DELETE CASCADE |
| `work_center_id` | UUID | NOT NULL; FK composta `(tenant_id, work_center_id) REFERENCES resources_work_centers (tenant_id, id) ON DELETE RESTRICT` |
| `name` | TEXT | NOT NULL, `char_length(btrim(name)) BETWEEN 1 AND 100` |
| `code` | TEXT | NOT NULL, `char_length(code) BETWEEN 1 AND 30`, `code = btrim(code)`; único por tenant em `lower(code)` |
| `status` | TEXT | NOT NULL, `IN ('active','inactive')` |
| `created_at` | TIMESTAMPTZ | NOT NULL DEFAULT now() |
| `updated_at` | TIMESTAMPTZ | NOT NULL DEFAULT now(); atualizado a cada alteração |

Índices: `UNIQUE (tenant_id, id)`; `UNIQUE INDEX resources_machines_tenant_code_unique ON (tenant_id, lower(code))`; `INDEX (tenant_id, work_center_id)`; `INDEX (tenant_id, status, lower(code), id)`.

### `resources_job_functions`

| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID | PK |
| `tenant_id` | UUID | NOT NULL, FK tenants ON DELETE CASCADE |
| `name` | TEXT | NOT NULL, `char_length(btrim(name)) BETWEEN 1 AND 100`; único por tenant em `lower(name)` |
| `status` | TEXT | NOT NULL, `IN ('active','inactive')` |
| `created_at` | TIMESTAMPTZ | NOT NULL DEFAULT now() |
| `updated_at` | TIMESTAMPTZ | NOT NULL DEFAULT now(); atualizado a cada alteração |

Índices: `UNIQUE (tenant_id, id)`; `UNIQUE INDEX resources_job_functions_tenant_name_unique ON (tenant_id, lower(name))`; `INDEX (tenant_id, status, lower(name), id)`.

### `resources_employees`

| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID | PK |
| `tenant_id` | UUID | NOT NULL, FK tenants ON DELETE CASCADE |
| `job_function_id` | UUID | NOT NULL; FK composta `(tenant_id, job_function_id) REFERENCES resources_job_functions (tenant_id, id) ON DELETE RESTRICT` |
| `name` | TEXT | NOT NULL, `char_length(btrim(name)) BETWEEN 1 AND 200` |
| `registration_code` | TEXT | NULL; quando presente `char_length BETWEEN 1 AND 30` e `= btrim(registration_code)`; único por tenant em `lower(registration_code)` |
| `status` | TEXT | NOT NULL, `IN ('active','inactive')` |
| `created_at` | TIMESTAMPTZ | NOT NULL DEFAULT now() |
| `updated_at` | TIMESTAMPTZ | NOT NULL DEFAULT now(); atualizado a cada alteração |

Índices: `UNIQUE (tenant_id, id)`; `UNIQUE INDEX resources_employees_tenant_registration_unique ON (tenant_id, lower(registration_code)) WHERE registration_code IS NOT NULL`; `INDEX (tenant_id, job_function_id)`; `INDEX (tenant_id, status, lower(name), id)`.
Sem CPF, contato, endereço, nascimento ou remuneração (clarify Q3).

### `resources_labor_rates`

| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID | PK |
| `tenant_id` | UUID | NOT NULL, FK tenants ON DELETE CASCADE |
| `work_center_id` | UUID | NOT NULL; FK composta `(tenant_id, work_center_id) REFERENCES resources_work_centers (tenant_id, id) ON DELETE RESTRICT` |
| `hourly_rate` | NUMERIC(15,6) | NOT NULL, `≥ 0` |
| `effective_from` | DATE | NOT NULL; único por recurso entre taxas não canceladas |
| `idempotency_key` | UUID | NOT NULL, `UNIQUE (tenant_id, idempotency_key)` |
| `created_by_user_id` | UUID | NOT NULL, FK users ON DELETE RESTRICT |
| `created_at` | TIMESTAMPTZ | NOT NULL DEFAULT now() |
| `cancelled_at` | TIMESTAMPTZ | NULL; `(cancelled_at IS NULL) = (cancelled_by_user_id IS NULL)` |
| `cancelled_by_user_id` | UUID | NULL, FK users ON DELETE RESTRICT |

Índices: `UNIQUE (tenant_id, id)`; `UNIQUE INDEX resources_labor_rates_active_start_unique ON (tenant_id, work_center_id, effective_from) WHERE cancelled_at IS NULL`; `INDEX (tenant_id, work_center_id, effective_from, id)`.
Imutável: a aplicação só faz `INSERT` e o `UPDATE` de cancelamento (`cancelled_at` e `cancelled_by_user_id` de NULL para valor). Um trigger `BEFORE UPDATE` recusa qualquer alteração das demais colunas e a reversão do cancelamento; um trigger `BEFORE DELETE` recusa exclusão.

### `resources_machine_rates`

| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID | PK |
| `tenant_id` | UUID | NOT NULL, FK tenants ON DELETE CASCADE |
| `machine_id` | UUID | NOT NULL; FK composta `(tenant_id, machine_id) REFERENCES resources_machines (tenant_id, id) ON DELETE RESTRICT` |
| `depreciation_per_hour` | NUMERIC(15,6) | NOT NULL, `≥ 0` |
| `energy_per_hour` | NUMERIC(15,6) | NOT NULL, `≥ 0` |
| `maintenance_per_hour` | NUMERIC(15,6) | NOT NULL, `≥ 0` |
| `hourly_rate` | NUMERIC(15,6) | NOT NULL, `≥ 0`; `CHECK (hourly_rate = depreciation_per_hour + energy_per_hour + maintenance_per_hour)` |
| `effective_from` | DATE | NOT NULL; único por recurso entre taxas não canceladas |
| `idempotency_key` | UUID | NOT NULL, `UNIQUE (tenant_id, idempotency_key)` |
| `created_by_user_id` | UUID | NOT NULL, FK users ON DELETE RESTRICT |
| `created_at` | TIMESTAMPTZ | NOT NULL DEFAULT now() |
| `cancelled_at` | TIMESTAMPTZ | NULL; `(cancelled_at IS NULL) = (cancelled_by_user_id IS NULL)` |
| `cancelled_by_user_id` | UUID | NULL, FK users ON DELETE RESTRICT |

Índices: `UNIQUE (tenant_id, id)`; `UNIQUE INDEX resources_machine_rates_active_start_unique ON (tenant_id, machine_id, effective_from) WHERE cancelled_at IS NULL`; `INDEX (tenant_id, machine_id, effective_from, id)`.
Imutável: a aplicação só faz `INSERT` e o `UPDATE` de cancelamento (`cancelled_at` e `cancelled_by_user_id` de NULL para valor). Um trigger `BEFORE UPDATE` recusa qualquer alteração das demais colunas e a reversão do cancelamento; um trigger `BEFORE DELETE` recusa exclusão.

### Alterações em tabelas existentes

- `memberships.memberships_role_key_check` e `team_invitations.team_invitations_role_key_check`: acrescentar `production_manager`, mantendo os papéis atuais.
- `audit_events.audit_events_action_check`: acrescentar as 16 ações de R9; `audit_events_entity_type_check`: acrescentar `work_center`, `machine`, `job_function`, `employee`, `labor_rate`, `machine_rate`. Todos os valores atuais são preservados (copiar a lista vigente da migration 0021).

## Identity (`src/identity.rs`)

- `Permission`: `ResourcesRead` (`resources.read`), `ResourcesManage` (`resources.manage`), `ResourcesEmployeesRead` (`resources.employees.read`), `ResourcesEmployeesManage` (`resources.employees.manage`).
- `Role::ProductionManager` (`production_manager`) em `Role::ALL`, com as quatro + `InventoryCostsRead` + `NotificationsRead`.
- `OWNER_PERMISSIONS` e `ADMINISTRATOR_PERMISSIONS`: + as quatro. `AUDITOR_PERMISSIONS`: + `ResourcesRead`.

## Porta de aplicação (`ResourcesRepository`)

Métodos por tenant (sempre recebem `TenantId` autorizado): listar/obter/criar/atualizar/mudar estado de centros, máquinas, funções e colaboradores; `append_labor_rate` / `append_machine_rate` (transação: verifica idempotência; trava a linha do recurso com `FOR UPDATE`; exige recurso ativo; carrega inícios não cancelados; aplica `RateSchedule::validate_new_rate`; insere; audita); `cancel_labor_rate` / `cancel_machine_rate` (trava a taxa; idempotente; `ensure_cancellable`; audita); `list_*_rates` (paginado); `effective_*_rate(date)`. Erros do repositório: `NotFound`, `Conflict(kind)`, `Domain(ResourcesError)`, `Storage`. Toda mutação grava auditoria na mesma transação via `record_audit_event_on_connection`.

A porta `Clock` (`fn today_utc(&self) -> CivilDate`) é injetada no `ResourcesService`; `SystemClock` em produção.
