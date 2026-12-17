# Research — Ciclo 22: conclusão, custo real e fechamento do escopo industrial

Decisões técnicas do plano. As decisões de produto estão no `## Clarifications` do [spec.md](spec.md); as tomadas sem consulta, em [decisoes-autonomas.md](decisoes-autonomas.md).

## R1 — Dono de cada parte

- **Production** (§5.11): entregas de produção (`production_outputs`), declaração de conclusão, encerramento, relatório de produção por período (só quantidades). Continua sem escrever em tabelas de outros contextos.
- **Inventory** (§5.8): entrada de acabado por produção e sua reversão, por porta nova no próprio Inventory; liberação das reservas remanescentes (porta existente `release_reservations_on_connection`); valores dos movimentos de material (porta de leitura nova).
- **Costing** (§5.12, ADR-017): cálculo do custo real e da variação (domínio puro), snapshot congelado (tabelas próprias), consultas de custo real/variação e relatórios de custo.
- **Alternativas rejeitadas**: custo real dentro de Production (ADR-017 dá o custo real ao Costing); Costing lendo tabelas de Production (proibido pela constituição — Production entrega os fatos por adapter).

## R2 — Fatos de custo da ordem (fronteira Production → Costing)

Production expõe `order_cost_facts_on_connection(conn, tenant, order_id) -> Option<OrderCostFacts>` (`pub(crate)` em `src/production/infrastructure/`), com: número, variante, estado, quantidade planejada, `standard_cost_id`, instantes de conclusão/encerramento, peças boas (soma das entregas não estornadas), refugo (soma dos refugos não estornados), materiais do snapshot (material → tipo `direct_material`/`packaging`), tempo de preparação planejado total (soma de `setup_minutes` das operações), e os apontamentos **não estornados**: consumos (id, material, quantidade-base, parte da reserva, parte acima do planejado, retrabalho, `movement_id`), perdas (id, material, quantidade-base, `movement_id`), mão de obra (id, operação, colaborador, horas, data, retrabalho, `labor_rate_id`, taxa), máquina (id, operação, máquina, horas, data, retrabalho, `machine_rate_id`, taxa).

O tipo `OrderCostFacts` é definido no domínio do Costing (`src/costing/actual.rs`), que é quem o consome; Production o preenche. Assim a dependência de tipos aponta Production → Costing, como já acontece com `current_standard_cost_id_on_connection`.

**Estornados ficam de fora**: o estorno de consumo/perda devolve exatamente o valor da saída original (ADR-018), então excluir o par apontamento+estorno é equivalente a somar os dois.

## R3 — Valores das saídas de material

Inventory expõe `material_movement_values_on_connection(conn, tenant, movement_ids) -> HashMap<Uuid, Option<Decimal>>` com `|value_delta|` de cada movimento (2 casas, ADR-018). `NULL` → "sem custo" → pendência `material_without_cost` (referência: id do apontamento e do material). Uma consulta `WHERE tenant_id = $1 AND id = ANY($2)`, sem N+1.

## R4 — Fórmulas do custo real (domínio do Costing)

Função pura `ActualCost::compute(facts, movement_values, overhead_rates_by_date, standard) -> ActualCostResult`:

- **Materiais diretos** / **embalagem**: uma linha por consumo, valor = valor da saída; tipo pelo snapshot da ordem; material fora da ficha → materiais diretos.
- **Perdas de material**: uma linha por perda, valor = valor da saída.
- **Mão de obra**: uma linha por apontamento, `round6(horas × taxa)`; sem taxa → pendência `labor_rate_missing` (referência: apontamento).
- **Máquinas**: uma linha por apontamento, `round6(horas × taxa)`; sem taxa → `machine_rate_missing`.
- **Overhead**: uma linha por apontamento de mão de obra, `round6(horas × taxa de overhead vigente na data de trabalho)` (clarify Q5); sem taxa → `overhead_rate_missing` (referência: apontamento; data).
- Arredondamento metade-para-o-par a 6 casas por linha (ADR-022); total do componente = soma das linhas; total = soma dos componentes; componente com pendência → total do componente `None`; qualquer pendência → total `None`.
- **Custo por peça** = `round6(total / peças boas)`; `None` com zero peças ou total indisponível.
- **Retrabalho**: soma das linhas marcadas `is_rework` (consumo, mão de obra, máquina e o overhead do apontamento de retrabalho) como informação; `None` se alguma dessas linhas não tem valor.
- Ordem sem apontamentos: componentes `0` (nada apontado não é pendência).

## R5 — Variação (domínio do Costing)

- Padrão da ordem = componentes do snapshot do custo padrão congelado (`standard_cost_id`) × peças boas (exato, sem arredondar: componentes por unidade têm 6 casas e peças são inteiras). Perdas de material têm padrão 0.
- `variação = real − padrão` por componente e total; `percentual = round2(variação / padrão × 100)`, metade-para-o-par; `None` com padrão 0 ou real indisponível.
- **Zero peças boas** (clarify Q4): variação e percentual `None` em todos os componentes.
- Informação: tempo de preparação planejado (minutos) e valor de retrabalho.
- Ordem não encerrada: variação provisória sobre as peças boas entregues até o momento (`is_provisional = true`).
- A variação não é gravada: o snapshot guarda os componentes reais, os componentes unitários do padrão congelado e as peças boas, e a variação é derivada deles pela mesma função de domínio (D9).

## R6 — Entrada de acabado e sua reversão (Inventory)

- Refatorar o corpo de `PgInventoryRepository::record_movement` em `record_variant_movement_on_connection(conn, tenant, variant, actor, key, &movement)` (mesmo padrão de `record_material_movement_on_connection`), mantendo o comportamento atual da rota manual (que passa a abrir a transação e chamar a função).
- Dois motivos novos em `StockMovementReason`: `production_output` (entrada) e `production_output_reversal` (saída). A rota manual os recusa (`422`), como os motivos `production_*` de material (ADR-018).
- Porta `record_production_output_on_connection(conn, tenant, variant, actor, key, quantity, value)`: entrada `production_output` com `EntryCost::Value(round2(quantidade × custo padrão unitário))`. A variante só precisa existir (arquivada aceita: a ordem foi liberada com ela ativa).
- Porta `reverse_production_output_on_connection(conn, tenant, variant, actor, key, quantity)`: saída `production_output_reversal` valorizada pelo **custo médio vigente** (regra de saída do ADR-018); saldo insuficiente → `insufficient_stock`. Ver D2 em `decisoes-autonomas.md`.
- A chave do movimento é gerada pelo servidor (`Uuid::new_v4`) e guardada na entrega, como nos consumos do Ciclo 21.
- O valor do custo padrão unitário vem do Costing: adapter `standard_cost_unit_total_on_connection(conn, tenant, standard_cost_id) -> Option<Decimal>`.

## R7 — Conclusão

- Entrega: advisory lock da chave (`production_output:{tenant}:{key}`) → replay (mesma quantidade → original; diferente → `idempotency_key_reused`) → ordem `FOR UPDATE` → `404` → estado `in_progress` (`order_not_in_progress`) → soma das peças boas não estornadas + quantidade ≤ planejada (`output_exceeds_planned`) → se atinge o total, todas as operações `completed` (`operations_not_completed`) → porta do Inventory → insert → se atinge o total, ordem `completed` (autor, instante, peças boas = planejada, sem motivo) → auditoria `production.output.recorded` (+ `production.order.completed`).
- Declaração (`POST /complete`): ordem `FOR UPDATE` → já `completed`/`closed` → devolve a ordem sem gravação (idempotente, como as transições do Ciclo 21) → estado `in_progress` (`order_not_in_progress` para os demais; `invalid_transition` não é usado aqui para manter a regra comum dos apontamentos) → todas as operações concluídas (`operations_not_completed`) → motivo obrigatório (1 a 500, `422`) quando peças boas < planejada; ignorado/nulo quando igual (não ocorre: igual conclui automaticamente) → `completed` com peças boas atuais. Sem `Idempotency-Key` (transição, como `start`/`pause`; D3).
- Estorno de entrega: mesmo fluxo dos estornos do Ciclo 21 (chave por tipo, `already_reversed`, `order_not_in_progress`), com a porta `reverse_production_output_on_connection`.
- Peças boas e refugo são somados sob o lock da ordem; o refugo não limita entregas (ADR-023: só as peças boas têm teto).

## R8 — Encerramento

Transação única `READ COMMITTED`: ordem `FOR UPDATE` → `404` → já `closed` → devolve sem gravação → estado ≠ `completed` → `invalid_transition` → `release_reservations_on_connection(origem da ordem, motivo = nota do encerramento ou "production order closed")` → `order_cost_facts_on_connection` → `freeze_actual_cost_on_connection(conn, tenant, facts, actor)` (Costing: lê valores dos movimentos pela porta do Inventory, taxas de overhead e snapshot do padrão das próprias tabelas, calcula e grava snapshot, linhas e pendências) → ordem `closed` (autor, instante, nota opcional até 500) → auditoria `production.order.closed`. Encerramentos concorrentes: o segundo espera o lock e devolve a ordem já encerrada; `UNIQUE (tenant_id, order_id)` no snapshot é a rede de segurança.

Ordem de locks: ordem → saldos de material (liberação, em ordem de `material_id`) → tabelas de Costing. Não há I/O externo.

## R9 — Snapshot do custo real (Costing)

Tabelas `costing_actual_costs` (cabeçalho, uma por ordem), `costing_actual_cost_lines` e `costing_actual_cost_issues`, imutáveis por gatilho (`UPDATE`/`DELETE` recusados, como `costing_standard_costs`). O cabeçalho copia número da ordem, variante, `standard_cost_id`, os componentes unitários do padrão, quantidades e instantes de conclusão/encerramento, para que relatórios não leiam tabelas de Production. Sem FK para `production_orders` (como as reservas do Inventory, ADR-023 D5): `order_id` único por loja. FKs compostas para variante, padrão, taxas e usuário.

## R10 — Consultas de custo real e variação

`GET /api/v1/admin/costing/production-orders/{order_id}/actual-cost` e `.../variance`. Ordem encerrada → snapshot; senão → recalcula a partir dos fatos (provisório). Ordens em `draft`/`planned`/`released`/`cancelled` → `409 not_started` (sem execução; cancelada não tem custo). `404` para ordem inexistente ou de outra loja. Permissões: `costing.read` + `production.read` (clarify Q3), verificadas antes do `422`.

## R11 — Relatórios

- `GET /api/v1/admin/costing/reports/production-orders?closed_from&closed_to&variant_id&limit&offset` — snapshots por `closed_at` desc, `id`; índice `(tenant_id, closed_at DESC, id)` e `(tenant_id, variant_id, closed_at)`.
- `GET /api/v1/admin/costing/reports/variants?closed_from&closed_to&limit&offset` — agregado por variante: ordens, ordens incompletas, peças boas, custo real total e médio ponderado (só completas: `round6(Σ total / Σ peças)`), padrão vigente da variante (cabeçalho do Costing), variação acumulada (Σ variação total das completas com peças > 0); paginado por `variant_id`.
- `GET /api/v1/admin/production/reports/output?from&to&variant_id&limit&offset` — por dia UTC (`recorded_at`) e variante: peças boas (entregas não estornadas) e refugo (não estornado); `production.read`; índices `(tenant_id, recorded_at)` em `production_outputs` e o existente de refugo por ordem + novo `(tenant_id, recorded_at)` em `production_scrap_entries`.
- Período: `from`/`to` datas obrigatórias, `from ≤ to`, no máximo 366 dias (`422`). Paginação `limit` 1..100 (padrão 50), `offset` 0..10.000.
- Estoque valorizado: rota existente `GET /api/v1/admin/inventory/valuation` (ADR-018), sem mudança de contrato.

## R12 — Contrato HTTP

Ver [contracts/production-completion.yaml](contracts/production-completion.yaml). Status: `201` entrega/estorno (também na repetição), `200` transições e leituras, `401`, `403`, `404`, `409` (`order_not_in_progress`, `output_exceeds_planned`, `operations_not_completed`, `already_reversed`, `insufficient_stock`, `invalid_transition`, `idempotency_key_reused`, `not_started`), `422`. Ordem `401 → 403 → 422 → chave → 404 → 409`. A resposta de ordem ganha (aditivo) `good_quantity`, `scrap_quantity`, `completed_at`, `completed_by_user_id`, `completion_reason`, `closed_at`, `closed_by_user_id`, `closing_note`.

## R13 — Permissões e PII

Nenhuma permissão nova. Production: `production.manage` para entregas, conclusão, estorno e encerramento; `production.read` para listas e relatório de produção. Costing: `costing.read` + `production.read` para custo real, variação e relatórios de custo. Linhas de mão de obra trazem só `employee_id` (sem nome/documento). A invariante do ADR-022 (quem tem `costing.read` tem `inventory.costs.read`) continua válida e coberta pela matriz de papéis.

## R14 — Testes

- Domínio: `tests/unit/costing.rs` (ou `tests/unit/costing/actual.rs` com `#[path]`) — fórmulas, arredondamento, pendências, zero peças, variação; `tests/unit/production.rs` — regras de entrega/conclusão/encerramento; `tests/unit/inventory.rs` — motivos novos recusados na rota manual.
- Aplicação com fakes: `tests/unit/production/application.rs` e `tests/unit/costing/application.rs` — autorização, ordem de verificação, idempotência.
- Integração HTTP + PostgreSQL: `tests/integration/production_api.rs` (fixture completa já existente) — entregas, concorrência (entregas simultâneas que estouram o total; 10 repetições da mesma chave), conclusão, estorno, encerramento repetido/concorrente, custo real/variação com valores à mão, relatórios, matriz cross-tenant de todas as rotas novas, fluxo ponta a ponta compra → recebimento → ficha → padrão → ordem → liberação → consumo/apontamentos → conclusão → encerramento → custo real/variação. `migrations.rs` (tabelas, gatilhos, constraints), `inventory_api.rs` (motivos recusados), `architecture_boundaries.rs` (Costing sem tabelas `production_`, Production sem tabelas `costing_`/`inventory_`).

## R15 — Documentação

ADR-023 (seção "Conclusão e encerramento (Ciclo 22)"), ADR-022 (seção "Custo real e variação (Ciclo 22)"), ADR-018 (motivos `production_output*` de variante), OpenAPI de production, costing e inventory (motivos nas listagens), `docs/saida-parte-1-admin.md` (APIs industriais, matriz, revisão de autorização/PII/logs, validações), `docs/backend_parte_1_admin.md` (P1-105..110 `[x]` só após os gates).
