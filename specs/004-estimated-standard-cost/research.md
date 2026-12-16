# Research: Custo estimado e custo padrão por variante (Ciclo 19)

Decisões técnicas que completam o spec. As decisões de produto vêm do clarify de 2026-12-16 (seção *Clarifications* do [spec.md](spec.md)). Decisões tomadas sem consulta estão também em [decisoes-autonomas.md](decisoes-autonomas.md).

## R1 — Contexto e módulos

- **Decision**: novo contexto `costing` com o layout dos contextos industriais anteriores: `src/costing.rs` (domínio puro: value objects, cálculo da estimativa, regras da taxa de overhead e margem), `src/costing/application.rs` (`CostingService`, porta `CostingRepository`, autorização), `src/costing/infrastructure.rs` (`PgCostingRepository`, SQL das tabelas `costing_*`, chamadas aos adapters dos outros contextos e à auditoria), `src/presentation/costing.rs` (rotas e DTOs).
- **Rationale**: ADR-017 define Costing como dono do custo estimado/padrão/real, da política de overhead e dos snapshots (§5.12). O layout igual ao de `resources` e `engineering` reduz custo de revisão.
- **Alternatives**: colocar o cálculo no Inventory ou no Engineering (rejeitado: mistura donos); serviço de cálculo genérico em `shared` (rejeitado pelo AGENTS.md).

## R2 — Leitura dos insumos por adapters dos contextos donos

- **Decision**: o `PgCostingRepository` lê os insumos, numa única transação curta de leitura, por funções `pub(crate) async fn ..._on_connection(&mut PgConnection, ...)` criadas nos contextos donos, sem `FOR SHARE` (são leituras para cálculo, não validação de referência):
  - Catalog: nova `variant_cost_profile_on_connection` (existência, produto, SKU e estado da variante, sem lock), usada na estimativa e na fixação (a fixação recusa variante arquivada por esse estado, lido depois do lock do cabeçalho), e nova `product_variants_on_connection` (produto existe? + variantes do produto em ordem de criação, `created_at, id`, até `limit`). O `variant_status_on_connection` existente (com `FOR SHARE`) não é usado pelo Costing.
  - Product Engineering: nova `current_specification_on_connection` → `Option<CurrentSpecification>` com `version_id`, `version_number`, itens (`material_id`, `kind`, `base_quantity`, `planned_loss_percent`, posição) e operações (`sequence`, `name`, `work_center_id`, `machine_id`, `setup_minutes`, `per_unit_minutes`) da versão `approved` da variante.
  - Inventory: nova `material_average_costs_on_connection(tenant, &[MaterialId])` → mapa `MaterialId → Option<Decimal>` lido de `inventory_material_stock_balances.average_unit_cost`; ausência de linha ou `NULL` = sem custo (ADR-018).
  - Materials: nova `material_base_units_on_connection(tenant, &[MaterialId])` → mapa `MaterialId → UnitOfMeasure` (unidade-base imutável, ADR-007).
  - Resources: novas `labor_rates_effective_on_connection(tenant, &[WorkCenterId], CivilDate)` e `machine_rates_effective_on_connection(tenant, &[MachineId], CivilDate)` → mapa `id → Option<EffectiveRate { rate_id, hourly_rate, effective_from }>` (taxa não cancelada de maior início ≤ data, como `RateSchedule::effective_on`); a de máquina traz também depreciação, energia e manutenção para o snapshot.
  - Pricing: nova `current_price_on_connection(tenant, VariantId)` → `Option<(Decimal, Currency)>`.
- **Rationale**: o projeto já usa esse padrão (ADR-021, `variant_status_on_connection` etc.) e o teste arquitetural verifica que um contexto não cita tabelas de outro. Uma transação permite reutilizar a mesma conexão e manter a fixação atômica.
- **Alternatives**: chamar os serviços de aplicação dos outros contextos (rejeitado: reautorização com permissões que o papel pode não ter, ex. `auditor` sem `inventory.stock.read`; e não roda na transação da fixação); views SQL compartilhadas (rejeitado: acoplam esquema).

## R3 — Consistência de leitura

- **Decision**: estimativa e fixação usam transação `READ COMMITTED` (padrão do projeto). A fixação trava primeiro o cabeçalho de custo da variante (R6) e depois lê os insumos. O snapshot guarda exatamente os valores usados, então é sempre explicável mesmo que um custo médio mude entre duas leituras da mesma transação.
- **Rationale**: transações curtas, sem `SERIALIZABLE` (rejeitado no ADR-021); a auditabilidade exigida (FR-008/FR-013) vem de guardar as origens, não do isolamento.
- **Alternatives**: `REPEATABLE READ` na estimativa (rejeitado: ganho marginal, diverge da convenção); travar saldos e taxas com `FOR SHARE` (rejeitado: bloquearia movimentos de estoque sem necessidade).

## R4 — Fórmulas, escala e arredondamento

- **Decision** (domínio, `rust_decimal`, `RoundingStrategy::MidpointNearestEven`):
  - necessidade bruta = `base_quantity × (1 + planned_loss_percent / 100)` — exata, sem arredondar (≤ 10 casas: 6 da quantidade + 4 da perda); exibida com escala normalizada.
  - custo de item = `round6(necessidade_bruta × average_unit_cost)`.
  - mão de obra da operação = `round6(per_unit_minutes × labor_hourly_rate / 60)`; máquina = `round6(per_unit_minutes × machine_hourly_rate / 60)` (multiplica antes de dividir; divisão com a precisão de 28 dígitos do `Decimal`, arredondada uma vez).
  - minutos de mão de obra direta = Σ `per_unit_minutes` de todas as operações (exato); overhead = `round6(minutos_totais × overhead_hourly_rate / 60)`; horas exibidas = `round6(minutos_totais / 60)` (informativo).
  - `setup_minutes` é copiado na linha como informativo e nunca entra em cálculo (clarify).
  - totais por componente = soma das linhas arredondadas do componente; total = soma dos cinco componentes. Todos com 6 casas.
  - margem em valor = `round2(preço − total)`; margem percentual = `round2((preço − total) / preço × 100)`; preço zero → percentual `null`.
  - overflow de `Decimal` em qualquer passo → erro de domínio `Overflow` mapeado como indisponível (`503`), nunca pânico (impossível com os limites atuais: quantidade ≤ 10^9, custo ≤ 10^9, taxas ≤ 10^9).
- **Rationale**: ADR-018 fixa custo unitário com 6 casas e metade-para-o-par; o custo de uma unidade de variante é um custo unitário. Arredondar por linha e somar mantém a composição somando exatamente o total.
- **Alternatives**: arredondar a 2 casas por linha (rejeitado: perde precisão de itens baratos); não arredondar linhas (rejeitado: composição exibida não soma o total).

## R5 — Estimativa incompleta e pendências

- **Decision**: o domínio recebe `Option` para cada custo/taxa. Pendências: `material_without_cost {material_id}`, `labor_rate_missing {work_center_id}`, `machine_rate_missing {machine_id}`, `overhead_rate_missing`. Linha afetada mostra os dados de origem e `cost: null`; o total do componente afetado e o total geral ficam `null`; componentes não afetados mostram total. Uma operação com `per_unit_minutes = 0` não gera pendência de taxa (custo zero sem precisar de taxa) — o valor é zero mesmo sem taxa; a linha mostra `labor_rate: null` e custo `0.000000`.
- **Rationale**: FR-009 (nunca somar faltante como zero) com o caso de borda "operação só com preparação" (spec Edge Cases).
- **Alternatives**: marcar pendência mesmo com tempo zero (rejeitado: obriga cadastrar taxa irrelevante para o custo estimado).

## R6 — Custo padrão: cabeçalho, snapshot e concorrência

- **Decision**: tabela `costing_variant_cost_headers (tenant_id, variant_id)` PK, com `current_standard_cost_id` (nullable, FK composta). Fixação: `INSERT ... ON CONFLICT DO NOTHING` + `SELECT ... FOR UPDATE` no cabeçalho, verificação da chave de idempotência, leitura dos insumos (R2), cálculo no domínio, recusa se incompleta/sem versão/variante arquivada, `INSERT` do snapshot (cabeçalho + linhas), `UPDATE` do cabeçalho para o novo padrão, auditoria — tudo numa transação. O snapshot (`costing_standard_costs` e linhas) é imutável por gatilho (recusa `UPDATE`; recusa `DELETE` exceto em cascata do tenant, `pg_trigger_depth() > 1`, técnica da 0022). "Vigente" = id apontado pelo cabeçalho, então o snapshot nunca precisa ser alterado.
- **Rationale**: mesmo padrão de cabeçalho travado do ADR-021; a constraint de PK + FK garante exatamente um vigente; snapshot nunca reescrito (FR-013).
- **Alternatives**: flag `is_current` no snapshot com índice parcial (rejeitado: exige `UPDATE` no snapshot antigo); advisory lock (rejeitado: convenção do projeto).

## R7 — Idempotência

- **Decision**: fixação de padrão e inclusão de taxa de overhead exigem `Idempotency-Key` (UUID). Índice único `(tenant_id, idempotency_key)` em cada tabela. Padrão: mesma chave e mesma variante → devolve o padrão original (`201`, sem nova auditoria); mesma chave com outra variante → `409 idempotency_key_reused`. A chave é verificada sob o lock do cabeçalho; violação do índice único numa corrida entre variantes diferentes é relida e resolvida da mesma forma (nunca erro interno). Taxa de overhead: mesma chave e mesmos dados (`hourly_rate`, `effective_from`) → original (`201`); dados diferentes → `409 idempotency_key_reused`; verificada antes das regras de vigência (como ADR-019). Cancelar é idempotente por natureza.
- **Rationale**: constituição IV e AGENTS.md (escopo e resultado de idempotência definidos); paridade com ADR-019/ADR-021.

## R8 — Taxa de overhead com vigência

- **Decision**: tabela `costing_overhead_rates` com `hourly_rate NUMERIC(15,6) CHECK (>= 0)`, `effective_from DATE CHECK (2000-01-01..9999-12-31)`, `cancelled_at/cancelled_by_user_id` anuláveis juntos, `idempotency_key`, autor e instante; índice único parcial `(tenant_id, effective_from) WHERE cancelled_at IS NULL`; gatilhos de imutabilidade iguais aos de `resources_labor_rates`. Serialização por cabeçalho `costing_overhead_schedules (tenant_id PK)` criado com `ON CONFLICT DO NOTHING` e travado `FOR UPDATE` antes de ler as taxas. Regras no domínio do Costing (`OverheadSchedule::validate_new_rate`, `effective_on`, `ensure_cancellable`), espelhando as do ADR-019 com erros próprios (`rate_not_after_latest`, `rate_before_today`, `rate_already_effective`). Data atual pelo `resources::application::Clock` (UTC), injetado no `CostingService`.
- **Rationale**: decisão do clarify (vigência igual às taxas do Resources); travar uma linha do próprio contexto evita travar `tenants` (Identity).
- **Alternatives**: reutilizar `RateSchedule` do Resources (rejeitado: acopla erros e semântica de outro contexto; só `CivilDate` e o `Clock` são reaproveitados como tipos de valor/infra); travar a linha do tenant (rejeitado: escreve lock em tabela de outro contexto).

## R9 — Permissões

- **Decision**: `Permission::CostingRead` (`costing.read`) e `Permission::CostingManage` (`costing.manage`) em `src/identity.rs`. `owner`, `administrator`, `production_manager`: ambas; `auditor`: `costing.read`. Operações de leitura exigem `costing.read`; fixar padrão, incluir e cancelar taxa de overhead exigem `costing.read` **e** `costing.manage`. `inventory.costs.read` não autoriza Costing.
- **Rationale**: clarify. Exigir as duas para escrever segue o padrão do ADR-019 (gestão + leitura de custo) e evita escrever sem ver o resultado.
- **Invariante**: as rotas de Costing expõem custos médios (ADR-018: `inventory.costs.read`) e taxas (ADR-019: `resources.read` + `inventory.costs.read`). Todos os papéis que recebem `costing.read` já têm essas duas permissões (`owner`, `administrator`, `production_manager`, `auditor`), então nenhum papel passa a ver custo ou taxa que antes não via. O ADR-022 registra a regra "todo papel com `costing.read` tem `inventory.costs.read` e `resources.read`" e `tests/unit/identity.rs` a protege.

## R10 — Contrato HTTP

- **Decision**: rotas em `/api/v1/admin/costing` documentadas em `docs/openapi-admin-costing.yaml` (fonte: [contracts/costing.yaml](contracts/costing.yaml)):
  - `GET /variants/{variant_id}/cost` — estimativa atual + padrão vigente (resumo) + preço vigente + margens (FR-015, FR-022, FR-023).
  - `POST /variants/{variant_id}/standard-costs` — fixa padrão (`Idempotency-Key`), `201` com o snapshot completo.
  - `GET /variants/{variant_id}/standard-costs` — histórico paginado (resumos, mais recente primeiro).
  - `GET /standard-costs/{standard_cost_id}` — snapshot completo, com `is_current` e `specification_version_is_current`.
  - `GET /products/{product_id}/cost-summary` — resumo por produto (FR-024, FR-026).
  - `GET /overhead-rates` (histórico paginado, por início), `GET /overhead-rates/effective?date=AAAA-MM-DD` (padrão: hoje UTC; `rate: null` se não houver), `POST /overhead-rates` (`Idempotency-Key`), `POST /overhead-rates/{rate_id}/cancel`.
  - Ordem de verificação: `401` → `403` → `422` de formato → chave de idempotência → `404` → regras (`409`/`422`).
  - Códigos refinados (ADR-016): `409` `incomplete_estimate`, `no_current_specification`, `archived_variant`, `idempotency_key_reused`, `rate_not_after_latest`, `rate_before_today`, `rate_already_effective`; `422` `validation_error`.
  - Decimais como texto JSON com 6 casas (custos, taxas, minutos) ou 2 casas (preço, margens); datas `AAAA-MM-DD`; instantes RFC 3339 UTC.
  - Estimativa: objeto com `status` ∈ `complete | incomplete | no_current_specification`; quando `no_current_specification`, linhas e totais ausentes (`null`).
- **Rationale**: segue os contratos do ADR-019 (`/effective`, `/cancel`) e ADR-021; um único `GET .../cost` cobre FR-015 e FR-022 sem duplicar cálculo.
- **Alternatives**: `GET .../estimate` separado (rejeitado: mesma informação sem margens; mais uma rota a proteger).

## R11 — Pendências na recusa da fixação

- **Decision**: a recusa por estimativa incompleta responde `409 incomplete_estimate` com o formato de erro existente (código e mensagem); as pendências detalhadas são obtidas em `GET /variants/{id}/cost`. O formato global de erro não ganha campos novos.
- **Rationale**: `ApiError` só tem `code`/`message`; ampliar o formato de erro afeta todos os contratos (mudança fora do escopo). A estimativa já lista as pendências (FR-009).
- **Alternatives**: incluir `details` no erro (rejeitado: muda o contrato comum de erro de todas as APIs).

## R12 — Resumo por produto

- **Decision**: uma transação lê as variantes do produto (até 101, para detectar truncamento, ordem `created_at, id`), a versão vigente de cada uma, e em lote os custos médios, unidades, taxas, taxa de overhead, preços e cabeçalhos de padrão; calcula as estimativas no domínio. Variantes arquivadas entram, marcadas pelo `status`. Menor/maior estimado considera só estimativas completas; menor/maior padrão considera só variantes com padrão vigente; contadores `incomplete_count`, `without_specification_count`, `without_standard_count`; `truncated: true` se havia mais de 100.
- **Rationale**: FR-024/FR-026; evita N consultas por variante usando listas de ids.
- **Alternatives**: paginar o resumo (rejeitado: menor/maior perde sentido parcial).

## R13 — Migration

- **Decision**: `migrations/0025_costing.sql`: `costing_overhead_schedules`, `costing_overhead_rates`, `costing_variant_cost_headers`, `costing_standard_costs`, `costing_standard_cost_items`, `costing_standard_cost_operations`; FKs compostas `(tenant_id, …)` para `tenants`, `catalog_variants`, `engineering_specification_versions`, `materials`, `resources_work_centers`, `resources_machines`, `resources_labor_rates`, `resources_machine_rates`, `costing_overhead_rates`, `identity` users (como as tabelas da 0022/0023), com `ON DELETE CASCADE` só a partir de `tenants` e `NO ACTION` nas demais (remoção isolada recusada, remoção do tenant em cascata, técnica da 0024); checks de escala/sinal; índices com `tenant_id`; gatilhos de imutabilidade; ampliação de `audit_events_action_check`/`audit_events_entity_type_check` copiando a lista vigente da última migration que as alterou e acrescentando `costing.overhead_rate.created`, `costing.overhead_rate.cancelled`, `costing.standard_cost.fixed` e os tipos `overhead_rate` e `standard_cost`.
- **Rationale**: P1-92; FR-013/FR-014; convenções das migrations 0022–0024. Número 0025 porque a última é 0024.

## R14 — Auditoria

- **Decision**: eventos na mesma transação pelo adapter `record_audit_event_on_connection` do Identity: `costing.overhead_rate.created` / `.cancelled` (tipo `overhead_rate`) e `costing.standard_cost.fixed` (tipo `standard_cost`). Repetições idempotentes e cancelamento repetido não auditam.

## R15 — Testes

- **Decision**: domínio em `tests/unit/costing.rs` (fórmulas, arredondamento metade-para-o-par, pendências, margem, regras de vigência do overhead); aplicação em `tests/unit/costing/application.rs` com fake da porta (autorização por papel, recusas, idempotência, mapeamento de erros); `tests/unit/identity.rs` (matriz de permissões); integração HTTP + PostgreSQL em `tests/integration/costing_api.rs` (registrar `[[test]]` no `Cargo.toml`) com cálculo de ponta a ponta, snapshot imutável após mudanças, fixações concorrentes, inclusões concorrentes de overhead, idempotência, matriz cross-tenant e permissões; `tests/integration/migrations.rs` (constraints, gatilhos, cascata do tenant, lista de auditoria); `tests/integration/architecture_boundaries.rs` (domínio puro, adapters explícitos, rotas só sob `/api/v1/admin/costing`).
