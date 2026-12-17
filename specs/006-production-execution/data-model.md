# Data Model — Ciclo 21: execução da produção e apontamentos

Migration nova: `migrations/0027_production_execution.sql`. Convenções do Ciclo 20: `tenant_id` em toda tabela, FKs compostas `(tenant_id, …)`, `ON DELETE CASCADE` só a partir de `tenants` (e da ordem para seus filhos), referências a outros contextos `NO ACTION`, `users` `RESTRICT`, exclusão direta recusada por `production_guard_delete()`, instantes `timestamptz` (`clock_timestamp()`), decimais `NUMERIC` com `scale()` verificada. Ver [research.md](research.md).

## Alterações em tabelas existentes

### `production_orders` (Production)

| Coluna | Tipo | Regra |
|---|---|---|
| `started_by_user_id` | UUID FK users | presente junto com `started_at` |
| `started_at` | timestamptz | obrigatório quando `status IN ('in_progress','paused','completed','closed')` |

Gatilho `production_orders_guard_update`: `started_*` só são preenchidos na transição `released → in_progress` e não mudam depois.

### `production_order_operations` (Production)

| Coluna | Tipo | Regra |
|---|---|---|
| `started_by_user_id`, `started_at` | UUID FK users, timestamptz | primeiro início; juntos; obrigatórios quando `status <> 'pending'`; imutáveis depois de preenchidos |
| `completed_by_user_id`, `completed_at` | UUID FK users, timestamptz | juntos; presentes sse `status = 'completed'` |
| `status_changed_by_user_id`, `status_changed_at` | UUID FK users, timestamptz | juntos; última mudança de estado |

Constraints novas `UNIQUE (tenant_id, order_id, id)` (alvo de FKs que garantem operação da mesma ordem) e `UNIQUE (tenant_id, order_id, id, work_center_id)` (alvo de FKs que garantem o centro da operação nos apontamentos de tempo). Gatilho: identidade e snapshot continuam imutáveis; as colunas acima só mudam junto com uma transição válida.

### `inventory_material_reservations` (Inventory)

| Coluna | Tipo | Regra |
|---|---|---|
| `consumed_quantity` | NUMERIC NOT NULL DEFAULT 0 | `0 ≤ consumed_quantity ≤ quantity`, `scale ≤ 6` |

Restante = `quantity − consumed_quantity`. Gatilho: além de `active → released`, aceita mudar só `consumed_quantity` com `status = 'active'` antes e depois. Disponibilidade = saldo − Σ restante das ativas.

### `inventory_material_stock_movements` (Inventory)

| Coluna | Tipo | Regra |
|---|---|---|
| `reason_key` | TEXT | lista vigente + `production_consumption` (saída), `production_loss` (saída), `production_return` (entrada); gravados só pela porta de produção do Inventory |

### `audit_events`

| Coluna | Tipo | Regra |
|---|---|---|
| `action` | TEXT | lista vigente da 0026 + ações de [research R13](research.md#r13--auditoria) |
| `entity_type` | TEXT | lista vigente da 0026 + tipos de [research R13](research.md#r13--auditoria) |

## Tabelas novas (Production)

### `production_order_pauses`

| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID PK | |
| `tenant_id`, `order_id` | UUID | FK `(tenant_id, order_id)` → ordens, CASCADE |
| `paused_by_user_id`, `paused_at` | UUID, timestamptz | obrigatórios |
| `reason` | TEXT | 1..500, sem espaços nas pontas |
| `resumed_by_user_id`, `resumed_at` | UUID, timestamptz | juntos; nulos enquanto a pausa está aberta |

Índice único parcial `(tenant_id, order_id) WHERE resumed_at IS NULL` (uma pausa aberta). Gatilho: só preencher a retomada uma vez.

### `production_entry_common` (colunas comuns dos apontamentos)

Não é tabela: são as colunas presentes em toda tabela de apontamento (`production_material_consumptions`, `production_material_losses`, `production_labor_entries`, `production_machine_entries`, `production_scrap_entries`).

| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID PK | gerado no servidor (também chave do movimento, research R5) |
| `tenant_id` | UUID | FK tenants, CASCADE |
| `order_id` | UUID | FK `(tenant_id, order_id)` → ordens, CASCADE |
| `idempotency_key` | UUID | `UNIQUE (tenant_id, idempotency_key)` por tabela |
| `recorded_by_user_id`, `recorded_at` | UUID FK users, timestamptz | obrigatórios |
| `reversed_by_user_id`, `reversed_at` | UUID FK users, timestamptz | bloco de estorno: nulos juntos ou preenchidos juntos com `reversal_reason` e `reversal_idempotency_key` |
| `reversal_reason` | TEXT | 1..500, sem espaços nas pontas; parte do bloco de estorno |
| `reversal_idempotency_key` | UUID | `UNIQUE (tenant_id, reversal_idempotency_key)` por tabela; parte do bloco de estorno |

Gatilho: linha imutável exceto preencher o bloco de estorno uma única vez (nunca volta a nulo); DELETE recusado. Índice `(tenant_id, order_id, recorded_at, id)`.

### `production_material_consumptions`

| Coluna | Tipo | Regra |
|---|---|---|
| `material_id` | UUID | FK `(tenant_id, material_id)` → materials |
| `input_quantity`, `unit_code` | NUMERIC, TEXT | > 0, scale ≤ 6; FK `(tenant_id, material_id, unit_code)` → conversões |
| `base_quantity` | NUMERIC | > 0, scale ≤ 6 |
| `from_reservation_quantity` | NUMERIC | ≥ 0, scale ≤ 6 |
| `over_planned_quantity` | NUMERIC | ≥ 0, scale ≤ 6; `from + over = base_quantity` |
| `reason` | TEXT | 1..500; obrigatório quando `over_planned_quantity > 0` |
| `is_rework` | BOOLEAN | |
| `movement_id` | UUID | FK `(tenant_id, movement_id)` → movimentos de material |
| `return_movement_id` | UUID | FK → movimentos; presente sse estornado |

### `production_material_losses`

| Coluna | Tipo | Regra |
|---|---|---|
| `material_id` | UUID | FK `(tenant_id, material_id)` → materials |
| `input_quantity`, `unit_code` | NUMERIC, TEXT | > 0, scale ≤ 6; FK `(tenant_id, material_id, unit_code)` → conversões |
| `base_quantity` | NUMERIC | > 0, scale ≤ 6 |
| `reason` | TEXT | 1..500, obrigatório |
| `movement_id` | UUID | FK `(tenant_id, movement_id)` → movimentos de material |
| `return_movement_id` | UUID | FK → movimentos; presente sse estornado |

### `production_labor_entries`

| Coluna | Tipo | Regra |
|---|---|---|
| `operation_id` | UUID | FK `(tenant_id, order_id, operation_id)` → operações |
| `employee_id` | UUID | FK `(tenant_id, employee_id)` → colaboradores |
| `work_center_id` | UUID | FK → centros; igual ao centro da operação, garantido pela FK `(tenant_id, order_id, operation_id, work_center_id)` → operações |
| `hours` | NUMERIC | `0 < hours ≤ 24`, scale ≤ 4 |
| `work_date` | DATE | 2000-01-01..9999-12-31 |
| `is_rework` | BOOLEAN | |
| `labor_rate_id` | UUID | FK → taxas de mão de obra; nulo sem taxa |
| `hourly_rate` | NUMERIC | ≥ 0, scale ≤ 6; nulo junto com `labor_rate_id` |

### `production_machine_entries`

| Coluna | Tipo | Regra |
|---|---|---|
| `operation_id` | UUID | FK `(tenant_id, order_id, operation_id)` → operações |
| `machine_id` | UUID | FK `(tenant_id, machine_id)` → máquinas; máquina do centro da operação (caso de uso, `machine_not_in_work_center`) |
| `work_center_id` | UUID | FK `(tenant_id, order_id, operation_id, work_center_id)` → operações (centro da operação) |
| `hours` | NUMERIC | `0 < hours ≤ 24`, scale ≤ 4 |
| `work_date` | DATE | 2000-01-01..9999-12-31 |
| `is_rework` | BOOLEAN | |
| `machine_rate_id` | UUID | FK → taxas de máquina; nulo sem taxa |
| `hourly_rate`, `depreciation_rate`, `energy_rate`, `maintenance_rate` | NUMERIC | ≥ 0, scale ≤ 6; nulos juntos com `machine_rate_id`; `hourly_rate = depreciation_rate + energy_rate + maintenance_rate` |

### `production_scrap_entries`

| Coluna | Tipo | Regra |
|---|---|---|
| `operation_id` | UUID NULL | FK `(tenant_id, order_id, operation_id)` → operações |
| `quantity` | INTEGER | 1..1.000.000 |
| `reason` | TEXT | 1..500, obrigatório |

## Domínio (Rust)

- `src/production.rs`: `ProductionOrder::start/pause/resume` (com `TransitionOutcome`), `OperationState::start/pause/resume/complete`, value objects `WorkHours` (0 < h ≤ 24, ≤ 4 casas), `WorkDate::validate(order_started_on, today)`, `ExecutionReason` (1..500), `ScrapQuantity` (1..1.000.000), `ReversalState` (`not_reversed`/`reversed`, `reverse()` uma vez → `AlreadyReversed`); erros novos `OrderNotInProgress`, `OperationNotStarted`, `AlreadyReversed`, `ReasonRequired`.
- `src/inventory/reservation.rs`: `ConsumptionSplit::evaluate`, `evaluate_loss`, `ReservationConsumption::restore(amount)` (nunca abaixo de zero).

## Transições

Ordem (Ciclo 21): `released → in_progress` (start), `in_progress → paused` (pause, motivo), `paused → in_progress` (resume). Operação: `pending → in_progress → (paused ↔ in_progress) → completed`, só com ordem `in_progress`, sem dependência de sequência. Repetição para o estado atual → sem efeito.
