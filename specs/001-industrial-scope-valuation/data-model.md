# Data Model: Escopo industrial e valorização do estoque

Migration nova: `migrations/0021_inventory_valuation.sql`. Todas as tabelas carregam `tenant_id`, com FKs compostas `(tenant_id, …)`, como nas migrations 0008, 0012 e 0013. Valores monetários em BRL: `NUMERIC` com `scale ≤ 2`; custo unitário e custo médio: `NUMERIC` com `scale ≤ 6`.

## 1. Saldo valorizado (alteração)

Tabelas `inventory_stock_balances` (variante) e `inventory_material_stock_balances` (material) ganham:

| Campo | Tipo | Regras |
|---|---|---|
| `stock_value` | `NUMERIC NULL` | `≥ 0`, `scale ≤ 2`. `NULL` = sem custo |
| `average_unit_cost` | `NUMERIC NULL` | `≥ 0`, `scale ≤ 6`, por unidade (variante) ou por unidade-base (material) |

Constraints:
- `CHECK ((stock_value IS NULL) = (average_unit_cost IS NULL))`.
- `CHECK (quantity <> 0 OR stock_value IS NULL OR stock_value = 0)`: saldo zero implica valor zero (FR-010).

Estados do item:

```text
sem custo (NULL/NULL) ──entrada com custo / valorização manual──▶ valorizado
valorizado ──saída que zera──▶ valorizado com saldo 0 e valor 0 (custo médio mantido)
valorizado com saldo 0 ──entrada com custo──▶ custo médio = custo da entrada (FR-011)
```

Itens sem linha de saldo também são "sem custo".

## 2. Movimento valorizado (alteração)

Tabelas `inventory_stock_movements` e `inventory_material_stock_movements` ganham:

| Campo | Tipo | Regras |
|---|---|---|
| `unit_cost` | `NUMERIC NULL` | `≥ 0`, `scale ≤ 6`. Variante: por unidade; material: por unidade-base |
| `value_delta` | `NUMERIC NULL` | `scale ≤ 2`; sinal igual ao de `quantity_delta` ou zero |
| `stock_value_after` | `NUMERIC NULL` | `≥ 0`, `scale ≤ 2` |
| `average_unit_cost_after` | `NUMERIC NULL` | `≥ 0`, `scale ≤ 6` |

Constraints:
- `CHECK ((unit_cost IS NULL) = (value_delta IS NULL))`.
- `CHECK ((stock_value_after IS NULL) = (average_unit_cost_after IS NULL))`.
- Movimentos anteriores à migration ficam com tudo `NULL` (sem backfill).
- `inventory_stock_movements` ganha `UNIQUE (tenant_id, id)` para receber FK composta (a tabela de material já tem, pela migration 0013).

Regras (domínio, [research R3](research.md#r3-aritmética-e-arredondamento)):
- Entrada com custo: `value_delta = round2(qty_input × unit_cost_input)` ou o valor informado pelo Procurement; `unit_cost` gravado = `round6(value_delta / quantity_delta)` na unidade-base. O `value_delta` é a fonte da verdade, e o `unit_cost` gravado é derivado dele.
- Saída / ajuste negativo em item valorizado: `unit_cost = average_unit_cost`; `value_delta = −round2(qty × avg)`, ou `−stock_value` quando zera.
- Entrada ou ajuste positivo sem custo em item valorizado: entra pelo custo médio (`value_delta = round2(qty × avg)`).
- `unit_cost` informado em saída ou ajuste negativo: recusado (validação).
- Item sem custo e movimento sem custo: tudo `NULL`.

## 3. Valorização do saldo existente (nova)

Tabelas `inventory_stock_opening_valuations` (variante) e `inventory_material_stock_opening_valuations` (material):

| Campo | Tipo | Regras |
|---|---|---|
| `id` | `UUID PK` | `UNIQUE (tenant_id, id)` |
| `tenant_id`, `location_id`, `variant_id`/`material_id` | `UUID` | FKs compostas para local e item |
| `source` | `TEXT` | `manual` ou `automatic` |
| `quantity` | `BIGINT` / `NUMERIC(scale ≤ 6)` | `> 0`: saldo valorizado |
| `unit_cost` | `NUMERIC` | `≥ 0`, `scale ≤ 6`, por unidade (variante) ou por unidade-base (material). Gravado como `round6(value / quantity)`, ou seja, derivado do valor |
| `value` | `NUMERIC` | `≥ 0`, `scale ≤ 2`. Manual: `round2(quantidade na unidade informada × custo unitário informado)`. Automática: `round2(quantity × unit_cost)`, com o `unit_cost` derivado da entrada de origem. É a fonte da verdade |
| `idempotency_key` | `UUID NULL` | obrigatório se `manual`; `UNIQUE (tenant_id, idempotency_key)` |
| `origin_movement_id` | `UUID NULL` | obrigatório se `automatic`; FK composta para o movimento de origem; `UNIQUE` |
| `actor_user_id` | `UUID` | FK `users` |
| `occurred_at` | `TIMESTAMPTZ` | default `clock_timestamp()` |

Constraints:
- `CHECK ((source = 'manual') = (idempotency_key IS NOT NULL))` e `CHECK ((source = 'automatic') = (origin_movement_id IS NOT NULL))`.
- Única por item: `UNIQUE (tenant_id, location_id, variant_id|material_id)`. Um item só sai de "sem custo" uma vez (US3, cenário 4).

## 4. Reavaliação (nova)

Tabelas `inventory_stock_revaluations` e `inventory_material_stock_revaluations`:

| Campo | Tipo | Regras |
|---|---|---|
| `id` | `UUID PK` | |
| `tenant_id`, `location_id`, item | `UUID` | FKs compostas |
| `quantity` | `BIGINT` / `NUMERIC` | `> 0`: saldo no momento |
| `value_before` | `NUMERIC` | `≥ 0`, `scale ≤ 2` |
| `value_after` | `NUMERIC` | `≥ 0`, `scale ≤ 2` |
| `value_delta` | `NUMERIC` | `= value_after − value_before`, `≠ 0` (o valor novo precisa ser diferente do atual) |
| `average_unit_cost_after` | `NUMERIC` | `scale ≤ 6` |
| `reason` | `TEXT` | obrigatório, `btrim <> ''`, `≤ 500` caracteres |
| `idempotency_key` | `UUID` | `UNIQUE (tenant_id, idempotency_key)` |
| `actor_user_id`, `occurred_at` | | como acima |

Validação: o item precisa ter saldo `> 0` e custo; senão `409` (FR-012b, casos-limite).

## 5. Custo de aquisição (Procurement, sem mudança de schema)

Valor da linha recebida = `round2(qty × unit_cost × total / subtotal)` ([research R4](research.md#r4-custo-de-aquisição-no-recebimento-rateio)), calculado no domínio de Procurement e passado ao Inventory pela função `record_material_movement_on_connection`, que ganha o custo de entrada como parâmetro.

## 6. Tipos de domínio (Rust)

- `inventory::valuation::Valuation` (value object): `quantity: Decimal`, `cost: Option<CostState { value, average }>`, com operações puras `inbound(qty, EntryCost)`, `outbound(qty)`, `positive_adjustment(qty, Option<EntryCost>)`, `open(unit_cost)`, `revalue(new_value)`. Elas retornam o novo estado e o `ValuedDelta`, ou um `ValuationError` (`Validation`, `Precision`, `NoCost`, `AlreadyValued`, `EmptyStock`).
- `EntryCost`: `UnitCost(Decimal)` (manual, na unidade informada) ou `Value(Decimal)` (Procurement).
- `Money2` / `UnitCost6` como newtypes com validação de escala, se ajudarem a proteger as invariantes. Não crie um tipo genérico de dinheiro para o projeto inteiro.

## 7. Permissão

`Permission::InventoryCostsRead` (`inventory.costs.read`) em `src/identity.rs`, para `owner`, `administrator`, `auditor`, `inventory_manager` e `procurement_manager`.

| Operação | Permissões exigidas |
|---|---|
| Consultas de valorização e histórico (`GET`) | `inventory.costs.read` + `inventory.stock.read` |
| `unit_cost` em movimento | `inventory.stock.adjust` + `inventory.costs.read` |
| Valorização do saldo existente e reavaliação | `inventory.stock.adjust` + `inventory.costs.read` |
| Recebimento de compra (valorização automática) | as atuais do ADR-008 (`procurement.orders.manage` + `inventory.stock.adjust`) |
