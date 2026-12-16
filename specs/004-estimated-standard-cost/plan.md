# Implementation Plan: Custo estimado e custo padrão por variante

**Branch**: `feat/parte-1-ciclo-19-custo-estimado-padrao` | **Date**: 2026-12-16 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `/specs/004-estimated-standard-cost/spec.md`

## Summary

Ciclo 19 da Parte 1 (P1-90 a P1-94). Registrar o ADR-022 (Costing) e criar o contexto `costing`: estimativa sob demanda do custo de uma unidade de cada variante a partir da versão vigente da ficha técnica e do roteiro (ADR-021), do custo médio dos materiais (ADR-018), das taxas de mão de obra por centro e de máquina vigentes hoje em UTC (ADR-019) e da taxa de overhead da loja em BRL por hora de mão de obra direta (com vigência por data). Só o tempo por unidade entra (preparação ignorada). Composição por componente (materiais diretos, embalagem, mão de obra, máquinas, overhead) e por item/operação com a origem de cada valor; custo ou taxa ausente marca a estimativa como incompleta, nunca zero. Arredondamento metade-para-o-par em 6 casas por linha, totais por soma. Custo padrão = snapshot imutável de uma estimativa completa, vigente apontado por um cabeçalho travado por variante, com `Idempotency-Key`. Consulta por variante com margem contra o preço vigente (ADR-005) e resumo por produto (menor/maior). Permissões `costing.read`/`costing.manage`. Insumos lidos por adapters `*_on_connection` dos contextos donos. Detalhes em [research.md](research.md) (R1–R15).

## Technical Context

**Language/Version**: Rust 1.100.1 (edition 2024, `rust-toolchain.toml`)

**Primary Dependencies**: Axum 0.8, SQLx 0.9 (PostgreSQL, `rust_decimal`, `uuid`), rust_decimal 1, async-trait, thiserror, uuid, serde. Nenhuma dependência nova.

**Storage**: PostgreSQL (Compose local). Migration nova `0025_costing.sql`.

**Testing**: `cargo test`: unitários em `tests/unit/` (domínio em `tests/unit/costing.rs`, aplicação com fakes em `tests/unit/costing/application.rs`, ligados por `#[cfg(test)] #[path]`); integração HTTP + PostgreSQL em `tests/integration/costing_api.rs` (registrar `[[test]]` em `Cargo.toml`) com `TEST_DATABASE_URL`; `tests/integration/migrations.rs` e `architecture_boundaries.rs` estendidos; `tests/unit/identity.rs` (matriz de permissões). OpenAPI validado por `scripts/validate-openapi.py`.

**Target Platform**: servidor Linux (backend HTTP)

**Project Type**: web service (monólito modular)

**Performance Goals**: estimativa de uma variante (até 200 itens e 100 operações) em uma transação de leitura com consultas em lote por lista de ids (versão vigente, custos médios, unidades, taxas, overhead, preço, cabeçalho de padrão), sem N+1; resumo por produto com as mesmas consultas em lote para até 100 variantes; fixação numa transação curta com um lock de linha.

**Constraints**: decimal exato (`rust_decimal`), metade-para-o-par, nunca ponto flutuante; transações curtas sem I/O externo; nenhuma rota pública; custos só em rotas de Costing com `costing.read`; respostas e contratos existentes inalterados (só a lista de permissões nos papéis muda).

**Scale/Scope**: 1 contexto novo; 7 caminhos HTTP com 9 operações (ver [contracts/costing.yaml](contracts/costing.yaml)); 2 permissões novas; 6 tabelas novas; 8 adapters novos em 6 contextos.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Princípio (constituição 1.1.0) | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | Contexto `costing` próprio (ADR-017, §5.12). Domínio puro em `src/costing.rs` (sem SQLx/Axum/`async fn`). Leitura de Catalog, Engineering, Inventory, Materials, Resources e Pricing somente por adapters `pub(crate) *_on_connection` criados nos contextos donos (R2); auditoria pelo adapter do Identity; Costing nunca escreve em tabelas de outro contexto. Uma porta de repositório; nenhuma abstração genérica. Teste arquitetural protege. | ✅ |
| II. Tenant e autorização | Tabelas com `tenant_id` e FKs compostas; tenant da sessão; `404` idêntico entre tenants; permissões próprias (`costing.*`); sem rota pública; custo nunca em respostas existentes nem fora do prefixo administrativo. | ✅ |
| III. Test-first | Red-Green por sessão: domínio → aplicação com fakes → migration → adapters → HTTP + PostgreSQL com concorrência e matriz entre tenants. | ✅ |
| IV. Contratos e integridade | `/api/v1`, OpenAPI novo (`docs/openapi-admin-costing.yaml`); `NUMERIC` com escala e checks, `DATE`, `timestamptz`, FKs compostas, índices únicos, gatilhos de imutabilidade; dinheiro em decimal BRL explícito; idempotência definida (R7); concorrência por lock de cabeçalho + constraints (R6, R8); snapshot do padrão nunca reescrito. | ✅ |
| V. Entrega incremental | Somente o Ciclo 19: sem custo real, ordem de produção, sugestão de preço ou rota pública. Decisões de produto do clarify; técnicas em [decisoes-autonomas.md](decisoes-autonomas.md). Nenhuma dependência nova. | ✅ |

**Re-check pós-design**: ✅ sem violações. Nenhuma entrada em Complexity Tracking.

## Sessões do plano da Parte 1

| Sessão | Entrega neste ciclo |
|---|---|
| P1-90 | `docs/decisions/ADR-022-custeio.md` (estimado/padrão/real, componentes, overhead por hora de MO sem dupla contagem com máquina, preparação fora do estimado, perda planejada, escala/arredondamento, snapshots, incompleto, margem, permissões, contrato, alternativas, fora do escopo); notas de status no ADR-003 (permissões) e no ADR-017 (permissões de custeio decididas no ADR-022); referência na arquitetura §5.12; nota no ADR-019 (overhead definido pelo ADR-022) |
| P1-91 | `src/costing.rs` (value objects, entradas, `CostEstimate::calculate`, `Margin`, `OverheadSchedule`, `StandardCost::fix_from`) + `tests/unit/costing.rs` |
| P1-92 | `migrations/0025_costing.sql` (tabelas, FKs compostas, índices, gatilhos, auditoria) + casos em `tests/integration/migrations.rs` |
| P1-93 | `src/identity.rs` (permissões e papéis) + `tests/unit/identity.rs`; `src/costing/application.rs` (`CostingService`, porta `CostingRepository`) + `tests/unit/costing/application.rs` com fakes; adapters de leitura (R2) em `src/catalog/infrastructure.rs`, `src/engineering/infrastructure.rs`, `src/inventory/valuation_infrastructure.rs`, `src/materials/infrastructure.rs`, `src/resources/infrastructure.rs`, `src/pricing/infrastructure.rs`; `src/costing/infrastructure.rs` (`PgCostingRepository`) |
| P1-94 | `src/presentation/costing.rs` (rotas, DTOs, códigos refinados), composição em `src/bootstrap.rs`; `docs/openapi-admin-costing.yaml`; `tests/integration/costing_api.rs`; `architecture_boundaries.rs`; `docs/saida-parte-1-admin.md` e status P1-90..94 em `docs/backend_parte_1_admin.md` após os gates |

## Project Structure

### Documentation (this feature)

```text
specs/004-estimated-standard-cost/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── decisoes-autonomas.md
├── contracts/
│   └── costing.yaml
├── checklists/
│   └── requirements.md
└── tasks.md             # /speckit-tasks
```

### Source Code (repository root)

```text
docs/
├── decisions/ADR-022-custeio.md                # novo
├── decisions/ADR-003-…, ADR-017-…, ADR-019-…   # notas de status
├── arquitetura_plano.md                        # §5.12 referencia o ADR-022
├── openapi-admin-costing.yaml                  # novo (a partir de contracts/costing.yaml)
├── saida-parte-1-admin.md                      # Ciclo 19
└── backend_parte_1_admin.md                    # status P1-90..94
migrations/
└── 0025_costing.sql                            # novo
src/
├── lib.rs                                      # pub mod costing
├── identity.rs                                 # CostingRead/Manage
├── catalog/infrastructure.rs                   # + variant_cost_profile_on_connection, product_variants_on_connection
├── engineering/infrastructure.rs               # + current_specification_on_connection
├── inventory/valuation_infrastructure.rs       # + material_average_costs_on_connection
├── materials/infrastructure.rs                 # + material_base_units_on_connection
├── resources/infrastructure.rs                 # + labor_rates_effective_on_connection, machine_rates_effective_on_connection
├── pricing/infrastructure.rs                   # + current_price_on_connection
├── costing.rs                                  # novo: domínio
├── costing/application.rs                      # novo: casos de uso, porta
├── costing/infrastructure.rs                   # novo: PostgreSQL + auditoria
├── presentation.rs                             # pub mod costing
├── presentation/costing.rs                     # novo: rotas/DTOs
└── bootstrap.rs                                # composição do CostingService + router
tests/
├── unit/costing.rs                             # novo
├── unit/costing/application.rs                 # novo
├── unit/identity.rs                            # matriz
└── integration/
    ├── costing_api.rs                          # novo (registrar em Cargo.toml)
    ├── migrations.rs, architecture_boundaries.rs
```

**Structure Decision**: monólito único com módulo por contexto em `src/`, como `resources` e `engineering`. Testes unitários espelham `src/` em `tests/unit/`; integração registrada no `Cargo.toml`.

## Contrato HTTP (resumo)

- Base: `/api/v1/admin/costing` (ver [research R10](research.md)).
- `GET /variants/{variant_id}/cost`; `GET/POST /variants/{variant_id}/standard-costs`; `GET /standard-costs/{standard_cost_id}`; `GET /products/{product_id}/cost-summary`; `GET/POST /overhead-rates`; `GET /overhead-rates/effective`; `POST /overhead-rates/{rate_id}/cancel`.
- Status: `201` criação (e repetição idempotente), `200` leituras e cancelamento, `401`, `403`, `404`, `409` (`incomplete_estimate`, `no_current_specification`, `archived_variant`, `idempotency_key_reused`, `rate_not_after_latest`, `rate_before_today`, `rate_already_effective`), `422` (`validation_error`).
- Ordem de verificação: `401` → `403` → `422` de formato → chave de idempotência → `404` → regras.

## Riscos e mitigação

- **Composição que não soma o total**: arredondar cada linha uma vez e somar linhas arredondadas (R4); `CHECK` no banco garante `total = Σ componentes` no snapshot.
- **Duas fixações vigentes sob concorrência**: lock do cabeçalho da variante + PK do cabeçalho; teste concorrente com PostgreSQL (SC-004).
- **Gatilhos de imutabilidade bloquearem a remoção do tenant**: exceção `pg_trigger_depth() > 1` (técnica da 0022/0024); teste de migration remove um tenant com snapshots.
- **FK circular cabeçalho ↔ snapshot**: cabeçalho criado com `current_standard_cost_id` nulo, snapshot inserido, depois `UPDATE` do ponteiro, na mesma transação; teste de migration cobre.
- **Ampliação das constraints de auditoria**: copiar a lista vigente da última migration que as alterou e acrescentar; teste garante valores antigos aceitos.
- **Vazamento de custo**: rotas só sob `/api/v1/admin/costing` com `costing.read` (teste arquitetural + matriz de permissões); nenhuma resposta existente muda.
- **Divergência estimado × real por preparação**: registrada no ADR-022 como consequência para o Ciclo 22.

## Complexity Tracking

Sem violações da constituição.
