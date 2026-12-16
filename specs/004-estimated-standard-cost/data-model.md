# Data Model: Custo estimado e custo padrão (Ciclo 19)

Referências: [spec.md](spec.md), [research.md](research.md) (R4–R8, R13). Todas as tabelas pertencem ao contexto Costing, têm `tenant_id` e usam FKs compostas `(tenant_id, …)`. Decimais `NUMERIC` com escala controlada por `CHECK (scale(x) <= n)`; instantes `TIMESTAMPTZ` UTC; datas civis `DATE`. Migration: `migrations/0025_costing.sql`.

## Domínio (puro, `src/costing.rs`)

### Value objects

| Tipo | Regra |
|---|---|
| `OverheadRateId`, `StandardCostId` | newtypes de `Uuid` |
| `OverheadHourlyRate` | `Decimal` ≥ 0, ≤ 999.999.999,999999, no máximo 6 casas, sem arredondar (parse de texto exato; mais casas → `Validation`) |
| `CivilDate` | reaproveitado de `crate::resources::CivilDate` (2000-01-01..9999-12-31 na entrada) |
| `CostComponent` | `direct_material`, `packaging`, `labor`, `machine`, `overhead` |
| `Pendency` | `MaterialWithoutCost(MaterialId)`, `LaborRateMissing(WorkCenterId)`, `MachineRateMissing(MachineId)`, `OverheadRateMissing` |
| `EstimateStatus` | `Complete`, `Incomplete`, `NoCurrentSpecification` |

### Entradas do cálculo (montadas pela infraestrutura a partir dos adapters)

- `EstimateInputs { reference_date, specification: Option<SpecificationInput>, overhead_rate: Option<RateInput> }`
- `SpecificationInput { version_id, version_number, items: Vec<ItemInput>, operations: Vec<OperationInput> }`
- `ItemInput { position, material_id, kind (direct_material|packaging), base_quantity, base_unit, planned_loss_percent, average_unit_cost: Option<Decimal> }`
- `OperationInput { sequence, name, work_center_id, machine_id: Option, setup_minutes, per_unit_minutes, labor_rate: Option<RateInput>, machine_rate: Option<MachineRateInput> }`
- `RateInput { rate_id, hourly_rate, effective_from }`; `MachineRateInput` = `RateInput` + `depreciation_per_hour`, `energy_per_hour`, `maintenance_per_hour`.

### Resultado: `CostEstimate` (não persistido)

- `status`, `reference_date`, `specification_version_id/number` (se houver).
- `items: Vec<ItemCostLine>`: dados de origem + `gross_quantity` (exata) + `average_unit_cost: Option` + `cost: Option<Decimal 6>`.
- `operations: Vec<OperationCostLine>`: dados de origem + `setup_minutes` (informativo) + `labor_rate: Option<RateInput>` + `labor_cost: Option` + `machine_rate: Option<MachineRateInput>` + `machine_cost: Option` (ausente sem máquina).
- `overhead: OverheadLine { direct_labor_minutes, direct_labor_hours (round6, informativo), rate: Option<RateInput>, cost: Option }`.
- `totals: ComponentTotals { direct_material, packaging, labor, machine, overhead, total }`, cada um `Option<Decimal 6>` (`None` quando alguma linha do componente está pendente; `total` `None` se qualquer componente for `None`).
- `pendencies: Vec<Pendency>` (ordem: itens por posição, operações por sequência, overhead).
- Regras: [research R4/R5](research.md). Função pura `CostEstimate::calculate(inputs) -> Result<CostEstimate, CostingError>` (erro só por overflow).

### Margem

`Margin::calculate(price: Option<Decimal>, cost: Option<Decimal>) -> MarginResult { amount: Option<Decimal 2>, percent: Option<Decimal 2> }`: ambos `None` sem preço ou sem custo; `percent` `None` com preço zero.

### Taxa de overhead

- `OverheadSchedule::validate_new_rate(active_starts, effective_from, today)` → `RateNotAfterLatest` | `RateBeforeToday` | ok (ADR-019 espelhado).
- `OverheadSchedule::effective_on(entries, date)` → taxa não cancelada de maior início ≤ data.
- `OverheadSchedule::ensure_cancellable(effective_from, today)` → `RateAlreadyEffective` se `effective_from <= today`.

### Custo padrão

- `StandardCost::fix_from(estimate)` → `Ok(snapshot)` só com `status = Complete`; `Incomplete` → `CostingError::IncompleteEstimate`; `NoCurrentSpecification` → `CostingError::NoCurrentSpecification`.

## Persistência (`migrations/0025_costing.sql`)

### `costing_overhead_schedules` — cabeçalho de serialização por loja

| Coluna | Tipo | Regras |
|---|---|---|
| `tenant_id` | UUID PK | FK `tenants(id)` `ON DELETE CASCADE` |
| `created_at` | timestamptz | default `now()` |

### `costing_overhead_rates`

| Coluna | Tipo | Regras |
|---|---|---|
| `id` | UUID PK | |
| `tenant_id` | UUID | FK `costing_overhead_schedules(tenant_id)` `ON DELETE CASCADE`; `UNIQUE (tenant_id, id)` |
| `hourly_rate` | NUMERIC(15,6) | `>= 0` |
| `effective_from` | DATE | `BETWEEN '2000-01-01' AND '9999-12-31'` |
| `idempotency_key` | UUID | `UNIQUE (tenant_id, idempotency_key)` |
| `created_by_user_id` | UUID | FK `users(id)` `RESTRICT` |
| `created_at` | timestamptz | default `now()` |
| `cancelled_by_user_id`, `cancelled_at` | UUID, timestamptz | anuláveis juntos (`CHECK`) |

- Índice único parcial `(tenant_id, effective_from) WHERE cancelled_at IS NULL`; índice `(tenant_id, effective_from, id)`.
- Gatilho de `UPDATE`: só permite `cancelled_*` de NULL para valor; linha cancelada imutável. Gatilho de `DELETE`: recusa salvo cascata (`pg_trigger_depth() > 1`).

### `costing_variant_cost_headers` — padrão vigente por variante

| Coluna | Tipo | Regras |
|---|---|---|
| `tenant_id`, `variant_id` | UUID | PK `(tenant_id, variant_id)`; FK `(tenant_id, variant_id)` → `catalog_variants(tenant_id, id)` `NO ACTION`; FK `tenant_id` → `tenants` `CASCADE` |
| `current_standard_cost_id` | UUID NULL | FK `(tenant_id, variant_id, current_standard_cost_id)` → `costing_standard_costs(tenant_id, variant_id, id)` (garante que o vigente é da própria variante; `DEFERRABLE INITIALLY DEFERRED` não é necessário: o snapshot é inserido antes do `UPDATE`) |
| `updated_at` | timestamptz | |

- Gatilho `BEFORE DELETE` recusa a exclusão direta do cabeçalho (salvo cascata do tenant, `pg_trigger_depth() > 1`), para que a remoção do cabeçalho nunca apague snapshots em cascata.

### `costing_standard_costs` — snapshot (imutável)

| Coluna | Tipo | Regras |
|---|---|---|
| `id` | UUID PK | `UNIQUE (tenant_id, id)`, `UNIQUE (tenant_id, variant_id, id)` |
| `tenant_id`, `variant_id` | UUID | FK `(tenant_id, variant_id)` → `costing_variant_cost_headers(tenant_id, variant_id)` `ON DELETE CASCADE` (o cabeçalho existe antes do snapshot; a cascata só ocorre na remoção do tenant, porque a exclusão direta do cabeçalho é recusada) |
| `specification_version_id` | UUID | FK `(tenant_id, specification_version_id)` → `engineering_specification_versions(tenant_id, id)` `NO ACTION` |
| `specification_version_number` | INTEGER | `> 0` |
| `reference_date` | DATE | data das taxas (UTC) |
| `overhead_rate_id` | UUID | FK `(tenant_id, overhead_rate_id)` → `costing_overhead_rates(tenant_id, id)` |
| `overhead_hourly_rate` | NUMERIC(15,6) | `>= 0` |
| `overhead_effective_from` | DATE | |
| `direct_labor_minutes` | NUMERIC | `>= 0`, `scale <= 6` |
| `direct_material_cost`, `packaging_cost`, `labor_cost`, `machine_cost`, `overhead_cost`, `total_cost` | NUMERIC(21,6) | `>= 0`; `CHECK (total_cost = direct_material_cost + packaging_cost + labor_cost + machine_cost + overhead_cost)` |
| `idempotency_key` | UUID | `UNIQUE (tenant_id, idempotency_key)` |
| `created_by_user_id` | UUID | FK `users(id)` `RESTRICT` |
| `created_at` | timestamptz | `clock_timestamp()` |

- Índice `(tenant_id, variant_id, created_at DESC, id DESC)` para o histórico.

### `costing_standard_cost_items` (imutável)

| Coluna | Tipo | Regras |
|---|---|---|
| `tenant_id`, `standard_cost_id`, `position` | UUID, UUID, INTEGER | PK `(tenant_id, standard_cost_id, position)`; FK → `costing_standard_costs(tenant_id, id)` `CASCADE` |
| `material_id` | UUID | FK `(tenant_id, material_id)` → `materials(tenant_id, id)` `NO ACTION` |
| `kind` | TEXT | `IN ('direct_material','packaging')` |
| `base_quantity` | NUMERIC | `> 0`, `scale <= 6` |
| `base_unit` | TEXT | unidade do catálogo fixo (ADR-007) |
| `planned_loss_percent` | NUMERIC | `>= 0 AND < 100`, `scale <= 4` |
| `gross_quantity` | NUMERIC | `> 0`, `scale <= 10` |
| `average_unit_cost` | NUMERIC | `>= 0`, `scale <= 6` |
| `cost` | NUMERIC(21,6) | `>= 0` |

`UNIQUE (tenant_id, standard_cost_id, material_id)`.

### `costing_standard_cost_operations` (imutável)

| Coluna | Tipo | Regras |
|---|---|---|
| `tenant_id`, `standard_cost_id`, `sequence` | UUID, UUID, INTEGER | PK; FK → `costing_standard_costs` `CASCADE`; `sequence BETWEEN 1 AND 9999` |
| `name` | TEXT | 1–100 |
| `work_center_id` | UUID | FK → `resources_work_centers(tenant_id, id)` `NO ACTION` |
| `machine_id` | UUID NULL | FK → `resources_machines(tenant_id, id)` `NO ACTION` |
| `setup_minutes`, `per_unit_minutes` | NUMERIC | `>= 0`, `scale <= 6` |
| `labor_rate_id` | UUID NULL | FK → `resources_labor_rates(tenant_id, id)`; NULL só com `per_unit_minutes = 0` |
| `labor_hourly_rate`, `labor_effective_from` | NUMERIC(15,6), DATE | anuláveis junto com `labor_rate_id` |
| `labor_cost` | NUMERIC(21,6) | `>= 0` |
| `machine_rate_id` | UUID NULL | FK → `resources_machine_rates(tenant_id, id)`; NULL sem máquina ou com `per_unit_minutes = 0` |
| `machine_hourly_rate`, `machine_depreciation_per_hour`, `machine_energy_per_hour`, `machine_maintenance_per_hour`, `machine_effective_from` | NUMERIC(15,6)…, DATE | anuláveis junto com `machine_rate_id` |
| `machine_cost` | NUMERIC(21,6) NULL | NULL ⇔ `machine_id` NULL |

### Gatilhos de imutabilidade dos snapshots

`costing_standard_costs`, `costing_standard_cost_items`, `costing_standard_cost_operations`: `BEFORE UPDATE` recusa sempre; `BEFORE DELETE` recusa salvo `pg_trigger_depth() > 1` (cascata do tenant).

### Auditoria

`audit_events_action_check` + `costing.overhead_rate.created`, `costing.overhead_rate.cancelled`, `costing.standard_cost.fixed`; `audit_events_entity_type_check` + `overhead_rate`, `standard_cost` (lista vigente copiada da última migration que alterou essas constraints).

## Transições e invariantes

- Taxa de overhead: `active → cancelled` (só se `effective_from > hoje UTC`); nenhuma outra mudança.
- Padrão vigente da variante: o cabeçalho aponta para no máximo um snapshot da própria variante; fixar troca o ponteiro; snapshots nunca mudam.
- Uma estimativa só vira padrão se `Complete`; variante arquivada não recebe padrão novo.
