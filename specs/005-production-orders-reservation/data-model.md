# Data Model: Ordens de produção — planejamento e reserva

Regras de negócio: [spec.md](spec.md). Decisões técnicas: [research.md](research.md). Contrato: [contracts/production.yaml](contracts/production.yaml) e [contracts/inventory-availability.yaml](contracts/inventory-availability.yaml).

## Domínio (Rust, sem I/O)

### `production` (`src/production.rs`)

| Tipo | Descrição | Invariantes |
|---|---|---|
| `ProductionOrderId`, `StandardCostRef` | newtypes `Uuid` | — |
| `OrderNumber(u32)` | número sequencial por loja | ≥ 1 |
| `OrderQuantity(u32)` | quantidade de unidades | 1 ≤ q ≤ 1.000.000 |
| `OrderNote` | observação | 1–1.000 caracteres, sem espaços nas pontas nem caracteres de controle |
| `CancellationReason` | motivo | 1–500 caracteres, mesmas regras de texto |
| `ProductionOrderStatus` | `Draft`, `Planned`, `Released`, `InProgress`, `Paused`, `Completed`, `Closed`, `Cancelled` | `can_transition_to` conforme a tabela abaixo |
| `OperationStatus` | `Pending`, `InProgress`, `Paused`, `Completed` | `can_transition_to` conforme a tabela abaixo |
| `SpecificationSource` | entrada do snapshot: `version_id`, itens (material, tipo, quantidade-base, perda, unidade-base) e operações (sequência, nome, centro, máquina, preparação, tempo por unidade) | itens ≥ 1, operações ≥ 1 (versão aprovada já garante) |
| `PlannedMaterial` | material, tipo, quantidade-base por unidade, unidade-base, perda, `required_quantity` | `required_quantity = ceil6(base × (100 + perda) × q / 100)`, > 0 |
| `PlannedOperation` | sequência, nome, centro, máquina, preparação, tempo por unidade, `planned_minutes = setup + per_unit × q`, estado `Pending` | — |
| `ProductionOrder` | id, número, variante, quantidade, prazo, observação, versão, `revision`, estado, materiais e operações planejados, `standard_cost_id` | ver regras abaixo |
| `ProductionError` | `InvalidTransition`, `StaleRevision`, `SpecificationNotCurrent`, `Validation(...)` | — |
| `TransitionOutcome` | `Applied`, `AlreadyInState` | devolvido por `release` e `cancel`; `AlreadyInState` = repetição idempotente, sem gravação |

Funções puras:
- `ProductionOrder::draft(...)` — cria em `Draft`, `revision = 1`.
- `edit(expected_revision, quantity, due_date, note)` — só `Draft`; confere `revision`; incrementa.
- `refresh_specification(expected_revision, current_version_id)` — só `Draft`; incrementa.
- `plan(expected_revision, current_version_id, source)` — só `Draft`; `source.version_id == self.version_id == current_version_id`, senão `SpecificationNotCurrent`; gera `PlannedMaterial`/`PlannedOperation`; `Planned`.
- `release(standard_cost_id)` — `Planned → Released` → `Applied`; já `Released` → `Ok(AlreadyInState)` sem alterar nada; demais → `InvalidTransition`.
- `cancel(reason)` — `Draft | Planned | Released → Cancelled` → `Applied`; já `Cancelled` → `Ok(AlreadyInState)`; demais → `InvalidTransition`.

Transições da ordem (todas definidas; **C20** = implementadas neste ciclo):

| De \ Para | planned | released | in_progress | paused | completed | closed | cancelled |
|---|---|---|---|---|---|---|---|
| draft | C20 | | | | | | C20 |
| planned | | C20 | | | | | C20 |
| released | | | C21 | | | | C20 |
| in_progress | | | | C21 | C22 | | |
| paused | | | C21 | | | | |
| completed | | | | | | C22 | |

Operação: `pending → in_progress`, `in_progress → paused`, `paused → in_progress`, `in_progress → completed` (todas C21).

### `inventory::reservation` (`src/inventory/reservation.rs`)

| Tipo | Descrição |
|---|---|
| `ReservationOrigin` | `ProductionOrder(Uuid)` (chave `production_order`) |
| `MaterialAvailability` | `on_hand`, `reserved`, `available = on_hand − reserved` (pode ser negativo, clarify Q2) |
| `ReservationRequest::evaluate(&[(MaterialId, required, MaterialAvailability)])` | `Ok(())` se `available ≥ required` para todos; senão `Err(Vec<Shortage { material_id, required, available, shortage }>)` |
| `MaterialReservationStatus` | `Active`, `Released` |

## Persistência (`migrations/0026_production.sql`)

### `production_order_counters`
`tenant_id` PK → `tenants` `ON DELETE CASCADE`; `next_number INTEGER NOT NULL CHECK (≥ 1)`.

### `production_orders`
| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID PK | `UNIQUE (tenant_id, id)` |
| `tenant_id` | UUID | → `tenants` CASCADE |
| `number` | INTEGER | `≥ 1`; `UNIQUE (tenant_id, number)` |
| `variant_id` | UUID | FK `(tenant_id, variant_id)` → `catalog_variants` RESTRICT |
| `specification_version_id` | UUID | FK `(tenant_id, …)` → `engineering_specification_versions` RESTRICT |
| `specification_version_number` | INTEGER | `≥ 1`; copiado da versão na criação e na atualização da especificação (a versão pode ficar obsoleta e o adapter de vigente não a lê mais) |
| `quantity` | INTEGER | `1..1000000` |
| `due_date` | DATE NULL | `2000-01-01..9999-12-31` |
| `note` | TEXT NULL | 1–1.000 caracteres sem espaços nas pontas |
| `status` | TEXT | `draft, planned, released, in_progress, paused, completed, closed, cancelled` |
| `revision` | INTEGER | `≥ 1` |
| `standard_cost_id` | UUID NULL | FK `(tenant_id, …)` → `costing_standard_costs` RESTRICT; `CHECK` não nulo quando `status IN (released, in_progress, paused, completed, closed)` |
| `idempotency_key` | UUID | `UNIQUE (tenant_id, idempotency_key)` |
| `created_by_user_id`, `created_at` | UUID, timestamptz | → `users` RESTRICT |
| `planned_by_user_id`, `planned_at` | NULL juntos | |
| `released_by_user_id`, `released_at` | NULL juntos | |
| `cancelled_by_user_id`, `cancelled_at`, `cancellation_reason` | NULL juntos; motivo 1–500 | `CHECK` presentes ⇔ `status = cancelled` |
| `updated_at` | timestamptz | |

Índices: `(tenant_id, status, number DESC)`, `(tenant_id, variant_id, number DESC)`, `(tenant_id, due_date)`.
Gatilhos (R4): campos de especificação (`variant_id`, `quantity`, `due_date`, `note`, `specification_version_id`, `specification_version_number`) imutáveis fora de `draft`; só transições da tabela; `standard_cost_id` definido uma vez; sem `DELETE` (exceto cascata do tenant).

### `production_order_materials`
| Coluna | Tipo | Regra |
|---|---|---|
| `tenant_id` | UUID | parte da PK `(tenant_id, order_id, position)` |
| `order_id` | UUID | FK `(tenant_id, order_id)` → `production_orders` CASCADE |
| `position` | INTEGER | `1..200`, a mesma posição do item na versão (ADR-021) |
| `material_id` | UUID | FK `(tenant_id, material_id)` → `materials` (`NO ACTION`, como 0024); `UNIQUE (tenant_id, order_id, material_id)` |
| `kind` | TEXT | `IN ('direct_material', 'packaging')` |
| `base_quantity` | NUMERIC | `> 0`, `scale ≤ 6` |
| `base_unit_code` | TEXT | não vazio (exposto como `base_unit` no contrato) |
| `planned_loss_percent` | NUMERIC | `0 ≤ x < 100`, `scale ≤ 4` |
| `required_quantity` | NUMERIC | `> 0`, `scale ≤ 6` |

Imutável (sem `UPDATE`/`DELETE`, exceto cascata do tenant).

### `production_order_operations`
| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID | `UNIQUE (tenant_id, id)` (para apontamentos do Ciclo 21) |
| `tenant_id` | UUID | parte da PK `(tenant_id, order_id, sequence)` |
| `order_id` | UUID | FK `(tenant_id, order_id)` → `production_orders` CASCADE |
| `sequence` | INTEGER | `1..9999` |
| `name` | TEXT | 1–100 caracteres, sem espaços nas pontas |
| `work_center_id` | UUID | FK composta → `resources_work_centers` RESTRICT |
| `machine_id` | UUID NULL | FK composta → `resources_machines` RESTRICT |
| `setup_minutes` | NUMERIC | `≥ 0`, `scale ≤ 6` |
| `per_unit_minutes` | NUMERIC | `≥ 0`, `scale ≤ 6` |
| `planned_minutes` | NUMERIC | `≥ 0`, `scale ≤ 6`, `= setup_minutes + per_unit_minutes × quantidade da ordem` (calculado no domínio) |
| `status` | TEXT | `IN ('pending','in_progress','paused','completed')`, padrão `pending` |

Sem `DELETE`; `UPDATE` só da coluna `status` por transição válida da operação (usado a partir do Ciclo 21).

### `inventory_material_reservations`
| Coluna | Tipo | Regra |
|---|---|---|
| `id` | UUID PK | |
| `tenant_id` | UUID | → `tenants` CASCADE |
| `material_id` | UUID | FK `(tenant_id, material_id)` → `materials` (`NO ACTION`) |
| `origin_kind` | TEXT | `IN ('production_order')` |
| `origin_id` | UUID | sem FK (R5) |
| `quantity` | NUMERIC | `> 0`, `scale ≤ 6` (unidade-base) |
| `status` | TEXT | `active, released` |
| `created_by_user_id`, `created_at` | | |
| `released_by_user_id`, `released_at`, `release_reason` | NULL juntos ⇔ `status = released`; motivo 1–500 (no cancelamento da ordem, o motivo do cancelamento) | |

`UNIQUE (tenant_id, origin_kind, origin_id, material_id)`; índice parcial `(tenant_id, material_id) WHERE status = 'active'`. Gatilho: só `active → released` (preenchendo os campos de liberação); demais `UPDATE` e `DELETE` recusados (exceto cascata do tenant).

### Auditoria
`audit_events_action_check` + `production.order.created|updated|specification_refreshed|planned|released|cancelled`; `audit_events_entity_type_check` + `production_order`.

## Relações

```text
catalog_variants ──< production_orders >── engineering_specification_versions
                          │   └── standard_cost_id ──> costing_standard_costs
                          ├──< production_order_materials >── materials
                          └──< production_order_operations >── resources_work_centers / resources_machines
materials ──< inventory_material_reservations  (origin_kind/origin_id → ordem, sem FK)
inventory_material_stock_balances (saldo físico; FOR UPDATE serializa reserva e movimento)
```

Disponibilidade = `inventory_material_stock_balances.quantity` (0 sem linha) − Σ `inventory_material_reservations.quantity WHERE status = 'active'`.
