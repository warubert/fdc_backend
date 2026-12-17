# Implementation Plan: Conclusão da produção, custo real e fechamento do escopo industrial

**Branch**: `feat/parte-1-ciclo-22-conclusao-custo-real` | **Date**: 2026-12-17 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `/specs/007-production-completion-actual-cost/spec.md`

## Summary

Ciclo 22 da Parte 1 (P1-105 a P1-110). **Conclusão**: entregas de peças boas (`production_outputs`, com `Idempotency-Key`) só com a ordem em produção, limitadas à quantidade planejada sob o lock da ordem, cada uma gerando pela porta do Inventory uma entrada de acabado `production_output` valorizada por `round2(quantidade × custo padrão unitário congelado)`; a entrega que atinge o total exige todas as operações concluídas e conclui a ordem; declaração de conclusão abaixo do planejado (inclusive zero) com motivo; estorno único da entrega por saída `production_output_reversal` pelo custo médio. **Custo real** (Costing): domínio puro a partir dos fatos da ordem entregues por Production (consumos, perdas, mão de obra e máquina com snapshots de taxa, refugo, peças boas), valores das saídas lidos do Inventory e taxa de overhead vigente na data de cada apontamento de mão de obra; linhas a 6 casas metade-para-o-par, pendências em vez de zero, custo por peça boa. **Encerramento**: transação única que libera reservas remanescentes, congela o snapshot do custo real (também incompleto) com os componentes unitários do padrão, dos quais a variação deriva (D9) e passa a ordem a `closed`, sem editar nem criar movimentos. **Variação** padrão × real por componente sobre as peças boas. **Relatórios**: custo por ordem e por variante (Costing), produção por dia (Production), estoque valorizado existente. **Fechamento**: matriz cross-tenant, revisão de autorização/PII/logs, relatório de saída, teste ponta a ponta. Detalhes em [research.md](research.md) (R1–R15).

## Technical Context

**Language/Version**: Rust 1.100.1 (edition 2024, `rust-toolchain.toml`)

**Primary Dependencies**: Axum 0.8, SQLx 0.9 (PostgreSQL, `rust_decimal`, `uuid`, datas civis já usadas), rust_decimal 1, async-trait, thiserror, uuid, serde. Nenhuma dependência nova.

**Storage**: PostgreSQL (Compose local). Migration nova `0028_production_completion_costing.sql`.

**Testing**: `cargo test`: unitários em `tests/unit/` espelhando `src/` (`tests/unit/costing.rs` ou `tests/unit/costing/actual.rs`, `tests/unit/production.rs`, `tests/unit/production/application.rs`, `tests/unit/costing/application.rs`, `tests/unit/inventory.rs`), ligados por `#[cfg(test)] #[path = "..."] mod tests;`; integração HTTP + PostgreSQL em `tests/integration/production_api.rs` (já registrado) com `TEST_DATABASE_URL`; `migrations.rs`, `inventory_api.rs`, `architecture_boundaries.rs` estendidos. OpenAPI validado por `scripts/validate-openapi.py`.

**Target Platform**: servidor Linux (backend HTTP)

**Project Type**: web service (monólito modular)

**Performance Goals**: entrega numa transação curta com o lock da ordem e uma linha de saldo de variante; encerramento numa transação com liberação (uma linha de saldo por material, em ordem de `material_id`) e gravação do snapshot em lote; fatos da ordem em poucas consultas agregadas por ordem (sem N+1); relatórios por índices com `tenant_id` e paginação limitada.

**Constraints**: decimal exato; transações `READ COMMITTED` curtas sem I/O externo; Production não escreve em tabelas de Inventory/Costing nem lê tabelas de Costing; Costing não lê tabelas de Production (fatos pelo adapter de Production, D6); respostas de Production sem custo; regras e respostas existentes do Inventory inalteradas, exceto os dois motivos novos de variante nas listagens; papéis e permissões inalterados.

**Scale/Scope**: 10 operações HTTP novas (Production: `POST/GET outputs`, `POST outputs/{id}/reverse`, `POST complete`, `POST close`, `GET reports/output`; Costing: `GET actual-cost`, `GET variance`, `GET reports/production-orders`, `GET reports/variants`); 4 tabelas novas (`production_outputs`, `costing_actual_costs`, `costing_actual_cost_lines`, `costing_actual_cost_issues`), 4 alteradas (`production_orders`, `production_scrap_entries` (índice), `inventory_stock_movements` (motivos), `audit_events`).

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Princípio (constituição 1.1.0) | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | Entregas, conclusão e encerramento em Production; entrada/saída de acabado e liberação gravadas só pelo Inventory (portas `*_on_connection`); custo real, variação e snapshot no Costing (ADR-017), com domínio puro em `src/costing/actual.rs`; fatos de Production por adapter, sem leitura cruzada de tabelas (D6, teste arquitetural). Nada genérico. | ✅ |
| II. Tenant e autorização | Tabelas novas com `tenant_id` e FKs compostas; tenant da sessão; `404` idêntico; `production.manage`/`production.read` em Production e `costing.read` + `production.read` no custo (clarify Q3); sem PII de colaborador além do id; sem custo em Production; sem rota pública. | ✅ |
| III. Test-first | Red-Green por fatia: domínio (custo real, variação, entrega) → aplicação com fakes → migration → adapters → HTTP + PostgreSQL com concorrência real (entregas que estouram o total, repetição da mesma chave, encerramento concorrente), matriz cross-tenant e fluxo ponta a ponta. | ✅ |
| IV. Contratos e integridade | `/api/v1`, OpenAPI de production/costing/inventory; `NUMERIC` com escala, `timestamptz`, `DATE`; snapshots imutáveis por gatilho; idempotência por tipo (entrega e estorno) e por estado (conclusão/encerramento); concorrência pelo lock da ordem + linha de saldo; valorização pelas regras do ADR-018; custo real a partir de snapshots (ADR-022/023). | ✅ |
| V. Entrega incremental | Somente o Ciclo 22; custo planejado de ordem, ajuste de estoque ao custo real e reabertura fora. Decisões de produto do clarify; técnicas em [decisoes-autonomas.md](decisoes-autonomas.md). Nenhuma dependência nova. | ✅ |

**Re-check pós-design**: ✅ sem violações. Nenhuma entrada em Complexity Tracking.

## Sessões do plano da Parte 1

| Sessão | Entrega neste ciclo |
|---|---|
| P1-105 | Domínio de entrega/conclusão em `src/production.rs` + testes; motivos de variante em `src/inventory.rs` + recusa manual; refatoração `record_variant_movement_on_connection` e portas `record_production_output_on_connection`/`reverse_production_output_on_connection`; adapter `standard_cost_unit_total_on_connection` no Costing; migration (colunas de conclusão, `production_outputs`, motivos, auditoria); casos de uso e rotas `outputs`, `outputs/{id}/reverse`, `complete` |
| P1-106 | `src/costing/actual.rs` (fatos, linhas, pendências, componentes, custo por peça) + testes; adapter `order_cost_facts_on_connection` em Production; adapter `material_movement_values_on_connection` no Inventory; caso de uso e rota `actual-cost` provisória |
| P1-107 | Migration das tabelas de snapshot do Costing; `freeze_actual_cost_on_connection`; caso de uso e rota `close` (liberação + snapshot + estado + auditoria); `actual-cost` devolvendo o snapshot da ordem encerrada |
| P1-108 | `Variance` em `src/costing/actual.rs` + testes; componentes unitários do padrão congelado no snapshot (variação derivada, D9); rota `variance` provisória/congelada |
| P1-109 | Relatórios `costing/reports/production-orders`, `costing/reports/variants`, `production/reports/output`; índices; OpenAPI e testes HTTP |
| P1-110 | Matriz cross-tenant de todas as rotas novas; revisão de autorização, PII e logs; teste ponta a ponta em `production_api.rs`; `architecture_boundaries.rs`; ADR-023/ADR-022/ADR-018 atualizados; `docs/saida-parte-1-admin.md`; status P1-105..110 em `docs/backend_parte_1_admin.md` após os gates |

## Project Structure

### Documentation (this feature)

```text
specs/007-production-completion-actual-cost/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── decisoes-autonomas.md
├── contracts/
│   └── production-completion.yaml
├── checklists/
│   └── requirements.md
└── tasks.md             # /speckit-tasks
```

### Source Code (repository root)

```text
docs/
├── decisions/ADR-023-producao.md            # + seção "Conclusão e encerramento (Ciclo 22)"
├── decisions/ADR-022-custeio.md             # + seção "Custo real e variação (Ciclo 22)"
├── decisions/ADR-018-valorizacao-estoque.md # + motivos production_output* de variante
├── openapi-admin-production.yaml            # + rotas de Production do Ciclo 22
├── openapi-admin-costing.yaml               # + custo real, variação, relatórios
├── openapi-admin-inventory.yaml             # + motivos de variante nas listagens
├── saida-parte-1-admin.md                   # fechamento do escopo industrial
└── backend_parte_1_admin.md                 # status P1-105..110
migrations/
└── 0028_production_completion_costing.sql   # novo
src/
├── production.rs                            # + entrega, conclusão, encerramento, erros
├── production/application.rs                # + casos de uso e porta
├── production/infrastructure.rs             # + conclusão/encerramento (ou submódulo)
├── production/infrastructure/completion.rs  # novo: entregas, estorno, conclusão, encerramento, fatos, relatório
├── costing.rs                               # + mod actual
├── costing/actual.rs                        # novo: domínio do custo real e da variação
├── costing/application.rs                   # + casos de uso de custo real, variação, relatórios
├── costing/infrastructure.rs                # + freeze/leitura de snapshot, relatórios, adapter do padrão unitário
├── inventory.rs                             # + motivos de variante
├── inventory/infrastructure.rs              # + record_variant_movement_on_connection e portas de produção
├── inventory/valuation_infrastructure.rs    # + material_movement_values_on_connection
├── presentation/production.rs               # + rotas/DTOs de Production
└── presentation/costing.rs                  # + rotas/DTOs de custo real e relatórios
tests/
├── unit/costing.rs (ou unit/costing/actual.rs), unit/costing/application.rs
├── unit/production.rs, unit/production/application.rs
├── unit/inventory.rs
└── integration/
    ├── production_api.rs, migrations.rs, inventory_api.rs, architecture_boundaries.rs
```

**Structure Decision**: segue os módulos `production`, `costing` e `inventory` existentes; nenhum módulo de topo novo. O domínio do custo real fica em `src/costing/actual.rs` para não inchar `src/costing.rs`; o adapter de conclusão de Production em `src/production/infrastructure/completion.rs`, ao lado de `execution.rs` e `entries.rs`.

## Contrato HTTP (resumo)

Ver [research R12](research.md#r12--contrato-http) e [contracts/production-completion.yaml](contracts/production-completion.yaml). Status: `201` entrega/estorno (também na repetição), `200` transições e leituras, `401`, `403`, `404`, `409` (`order_not_in_progress`, `output_exceeds_planned`, `operations_not_completed`, `already_reversed`, `insufficient_stock`, `invalid_transition`, `idempotency_key_reused`, `not_started`), `422`. Ordem `401 → 403 → 422 → chave → 404 → 409`. A resposta de ordem ganha `good_quantity`, `scrap_quantity`, `completed_at`, `completed_by_user_id`, `completion_reason`, `closed_at`, `closed_by_user_id`, `closing_note` (aditivo).

## Riscos e mitigação

- **Entregas acima do planejado sob concorrência**: soma e inserção sob `FOR UPDATE` da ordem; teste com entregas paralelas (SC-001).
- **Duplicidade por repetição**: advisory lock da chave + `UNIQUE`; teste com 10 pedidos paralelos (SC-002).
- **Encerramento duplicado**: lock da ordem + `UNIQUE (tenant_id, order_id)` no snapshot; teste concorrente (SC-004).
- **Deadlock no encerramento**: ordem → saldos de material em ordem de `material_id` (liberação existente) → tabelas do Costing; nenhuma outra transação trava Costing antes da ordem.
- **Custo real somando zero por falta de dado**: domínio com `Option` por linha/componente e pendências; testes de pendência por tipo.
- **Divergência entre custo provisório e congelado**: o mesmo cálculo de domínio e a mesma coleta de fatos nos dois caminhos; teste compara provisório imediatamente antes do encerramento com o snapshot.
- **Regressão na rota manual de movimento de variante**: refatoração para `record_variant_movement_on_connection` coberta pelos testes existentes de `inventory_api.rs` e `inventory_valuation_api.rs`.
- **Vazamento de custo/PII**: DTOs de Production sem valores; linhas de custo só com ids de colaborador; testes de ausência de campos; revisão dos logs (`tracing` sem corpo de requisição).
- **Ampliação de constraints (motivos, auditoria, gatilho da ordem)**: copiar listas/funções vigentes da 0027 e acrescentar; testes garantem valores antigos aceitos.

## Complexity Tracking

Sem violações da constituição.
