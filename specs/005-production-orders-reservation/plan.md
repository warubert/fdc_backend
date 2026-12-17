# Implementation Plan: Ordens de produção — planejamento e reserva de materiais

**Branch**: `feat/parte-1-ciclo-20-ordens-producao` | **Date**: 2026-12-16 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `/specs/005-production-orders-reservation/spec.md`

## Summary

Ciclo 20 da Parte 1 (P1-95 a P1-99). Registrar o ADR-023 (Production) com estados completos da ordem e das operações, reserva na liberação, conclusão parcial até o planejado, cancelamento, refugo/retrabalho absorvidos nas peças boas, idempotência dos apontamentos e valorização da entrada de acabado pelo custo padrão congelado na liberação (variação apurada no encerramento). Criar o contexto `production`: ordem em rascunho apontando a versão vigente da ficha (ADR-021), edição com `revision`, planejamento que congela o snapshot de materiais (necessidade total arredondada para cima a 6 casas) e operações (estado próprio `pending`), liberação que reserva todos os materiais no Inventory na mesma transação, tudo-ou-nada, serializada pelo lock da linha de saldo de cada material, e congela o `standard_cost_id`, e cancelamento com liberação idempotente das reservas. Reservas pertencem ao Inventory (`inventory_material_reservations`), não alteram o saldo físico; disponibilidade = saldo − reservas ativas, podendo ficar negativa quando movimentos existentes reduzem o saldo (clarify Q2). Permissões `production.read`/`production.manage`. Insumos lidos por adapters `*_on_connection` dos contextos donos. Detalhes em [research.md](research.md) (R1–R15).

## Technical Context

**Language/Version**: Rust 1.100.1 (edition 2024, `rust-toolchain.toml`)

**Primary Dependencies**: Axum 0.8, SQLx 0.9 (PostgreSQL, `rust_decimal`, `uuid`), rust_decimal 1, async-trait, thiserror, uuid, serde. Nenhuma dependência nova.

**Storage**: PostgreSQL (Compose local). Migration nova `0026_production.sql`.

**Testing**: `cargo test`: unitários em `tests/unit/` (domínio em `tests/unit/production.rs` e `tests/unit/inventory/reservation.rs`, aplicação com fakes em `tests/unit/production/application.rs`, ligados por `#[cfg(test)] #[path]`); integração HTTP + PostgreSQL em `tests/integration/production_api.rs` (registrar `[[test]]` em `Cargo.toml`) com `TEST_DATABASE_URL`; `tests/integration/migrations.rs`, `inventory_api.rs` e `architecture_boundaries.rs` estendidos; `tests/unit/identity.rs` (matriz). OpenAPI validado por `scripts/validate-openapi.py`.

**Target Platform**: servidor Linux (backend HTTP)

**Project Type**: web service (monólito modular)

**Performance Goals**: liberação de uma ordem com até 200 materiais numa transação curta: locks das linhas de saldo em ordem de `material_id`, soma das reservas ativas por um índice parcial `(tenant_id, material_id)` em uma consulta em lote, inserção em lote; consultas de ordem e disponibilidade sem N+1 (consultas em lote por lista de ids).

**Constraints**: decimal exato (`rust_decimal`), arredondamento para cima da necessidade, nunca ponto flutuante; transações curtas `READ COMMITTED` sem I/O externo; nenhuma rota pública; respostas sem custo, valor ou taxa; respostas e regras existentes de Inventory inalteradas (só uma rota nova); só a lista de permissões dos papéis muda.

**Scale/Scope**: 1 contexto novo; 7 caminhos HTTP com 9 operações em Production + 1 rota no Inventory; 2 permissões novas; 5 tabelas novas; 4 adapters novos (3 no Inventory, 1 no Costing).

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Princípio (constituição 1.1.0) | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | Contexto `production` próprio (ADR-017, §5.11). Domínio puro em `src/production.rs` e `src/inventory/reservation.rs` (sem SQLx/Axum/`async fn`). Reservas pertencem ao Inventory e são gravadas só por adapters do Inventory; leitura de Catalog, Engineering, Materials, Resources e Costing por adapters `pub(crate) *_on_connection` dos donos (R2); Production não cita tabelas de outros contextos (teste arquitetural). Uma porta de repositório; nada genérico. | ✅ |
| II. Tenant e autorização | Tabelas com `tenant_id` e FKs compostas; tenant da sessão; `404` idêntico entre tenants; permissões próprias (`production.*`); disponibilidade por material com `inventory.stock.read`; sem rota pública; nenhuma resposta com custo. | ✅ |
| III. Test-first | Red-Green por sessão: domínio → aplicação com fakes → migration → adapters → HTTP + PostgreSQL com concorrência real e matriz entre tenants. | ✅ |
| IV. Contratos e integridade | `/api/v1`, OpenAPI novo (`docs/openapi-admin-production.yaml`) e acréscimo ao de Inventory; `NUMERIC` com escala e checks, `DATE`, `timestamptz`, FKs compostas, índices com `tenant_id`, gatilhos de imutabilidade e de transição; idempotência definida (R8); concorrência por lock da linha de saldo + ordem de locks (R5) e lock da ordem; reserva rastreável, saldo físico nunca alterado fora de movimentos. | ✅ |
| V. Entrega incremental | Somente o Ciclo 20: execução, apontamentos, conclusão, custo real e encerramento só definidos no ADR, sem rotas. Decisões de produto do clarify; técnicas em [decisoes-autonomas.md](decisoes-autonomas.md). Nenhuma dependência nova. | ✅ |

**Re-check pós-design**: ✅ sem violações. Nenhuma entrada em Complexity Tracking.

## Sessões do plano da Parte 1

| Sessão | Entrega neste ciclo |
|---|---|
| P1-95 | `docs/decisions/ADR-023-producao.md` (estados e transições de ordem e operação por ciclo, reserva na liberação, conclusão parcial até o planejado, cancelamento, refugo/retrabalho, consumo acima do planejado, idempotência dos apontamentos, valorização padrão + variação, permissões, contrato, alternativas, fora do escopo); notas de status no ADR-003 (permissões), ADR-017 (permissões de produção decididas no ADR-023), ADR-018 (reservas e disponibilidade no Inventory) e ADR-022 (padrão congelado na liberação); referências na arquitetura §5.8 e §5.11; link no plano da Parte 1 (Ciclo 20) |
| P1-96 | `src/production.rs` (value objects, estados, transições, `ProductionOrder`, cálculo do snapshot) + `tests/unit/production.rs`; `src/inventory/reservation.rs` (disponibilidade, avaliação tudo-ou-nada) + `tests/unit/inventory/reservation.rs` |
| P1-97 | `migrations/0026_production.sql` (tabelas, FKs compostas, índices, gatilhos, auditoria) + casos em `tests/integration/migrations.rs` |
| P1-98 | `src/identity.rs` (permissões e papéis) + `tests/unit/identity.rs`; `src/production/application.rs` (`ProductionService`, porta `ProductionRepository`) + `tests/unit/production/application.rs` com fakes; adapters: `src/inventory/reservation_infrastructure.rs` (reservar, liberar, disponibilidade), `src/costing/infrastructure.rs` (`current_standard_cost_id_on_connection`); `src/production/infrastructure.rs` (`PgProductionRepository`) |
| P1-99 | `src/presentation/production.rs` (rotas, DTOs, códigos refinados) e rota de disponibilidade em `src/presentation/inventory.rs` (+ caso de uso de leitura no Inventory), composição em `src/bootstrap.rs`; `docs/openapi-admin-production.yaml` e acréscimo em `docs/openapi-admin-inventory.yaml`; `tests/integration/production_api.rs` e `inventory_api.rs`; `architecture_boundaries.rs`; `docs/saida-parte-1-admin.md` e status P1-95..99 em `docs/backend_parte_1_admin.md` após os gates |

## Project Structure

### Documentation (this feature)

```text
specs/005-production-orders-reservation/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── decisoes-autonomas.md
├── contracts/
│   ├── production.yaml
│   └── inventory-availability.yaml
├── checklists/
│   └── requirements.md
└── tasks.md             # /speckit-tasks
```

### Source Code (repository root)

```text
docs/
├── decisions/ADR-023-producao.md                       # novo
├── decisions/ADR-003-…, ADR-017-…, ADR-018-…, ADR-022-…  # notas de status
├── arquitetura_plano.md                                # §5.8 e §5.11 referenciam o ADR-023
├── openapi-admin-production.yaml                       # novo (a partir de contracts/production.yaml)
├── openapi-admin-inventory.yaml                        # + disponibilidade por material
├── saida-parte-1-admin.md                              # Ciclo 20
└── backend_parte_1_admin.md                            # link do ADR e status P1-95..99
migrations/
└── 0026_production.sql                                 # novo
src/
├── lib.rs                                              # pub mod production
├── identity.rs                                         # ProductionRead/Manage
├── inventory.rs                                        # pub mod reservation, reservation_infrastructure
├── inventory/reservation.rs                            # novo: domínio
├── inventory/reservation_infrastructure.rs             # novo: adapters + leitura de disponibilidade
├── inventory/application.rs                            # + caso de uso de disponibilidade por material
├── costing/infrastructure.rs                           # + current_standard_cost_id_on_connection
├── production.rs                                       # novo: domínio
├── production/application.rs                           # novo: casos de uso, porta
├── production/infrastructure.rs                        # novo: PostgreSQL + auditoria
├── presentation.rs                                     # pub mod production
├── presentation/production.rs                          # novo: rotas/DTOs
├── presentation/inventory.rs                           # + rota de disponibilidade
└── bootstrap.rs                                        # composição do ProductionService + router
tests/
├── unit/production.rs                                  # novo
├── unit/production/application.rs                      # novo
├── unit/inventory/reservation.rs                       # novo
├── unit/identity.rs                                    # matriz
└── integration/
    ├── production_api.rs                               # novo (registrar em Cargo.toml)
    ├── migrations.rs, inventory_api.rs, architecture_boundaries.rs
```

**Structure Decision**: monólito único com módulo por contexto em `src/`, como `resources`, `engineering` e `costing`. Testes unitários espelham `src/` em `tests/unit/`; integração registrada no `Cargo.toml`.

## Contrato HTTP (resumo)

- Base: `/api/v1/admin/production` (ver [research R12](research.md)).
- `POST/GET /orders`; `GET/PUT /orders/{order_id}`; `POST /orders/{order_id}/refresh-specification`; `POST /orders/{order_id}/plan`; `GET /orders/{order_id}/availability`; `POST /orders/{order_id}/release`; `POST /orders/{order_id}/cancel`. Inventory: `GET /api/v1/admin/inventory/materials/{material_id}/availability`.
- Status: `201` criação (e repetição idempotente), `200` leituras e transições, `401`, `403`, `404`, `409` (`invalid_transition`, `stale_revision`, `no_current_specification`, `specification_not_current`, `archived_variant`, `inactive_reference`, `no_standard_cost`, `insufficient_availability`, `not_planned`, `idempotency_key_reused`), `422` (`validation_error`).
- Ordem de verificação: `401` → `403` → `422` de formato → chave de idempotência → `404` → regras.

## Riscos e mitigação

- **Reserva excessiva sob concorrência**: lock `FOR UPDATE` da linha de saldo de cada material em ordem de `material_id` antes de somar reservas; teste concorrente real (SC-001).
- **Deadlock entre liberações e movimentos**: ordem determinística de locks (ordem → saldos por `material_id`); movimentos travam um material por vez.
- **Ordem liberada sem saldo físico depois de saídas manuais**: aceito por decisão (clarify Q2); disponibilidade negativa é exibida como falta.
- **Gatilhos bloquearem a remoção do tenant**: exceção `pg_trigger_depth() > 1`; teste de migration remove tenant com ordens e reservas.
- **Ampliação das constraints de auditoria**: copiar a lista vigente da 0025 e acrescentar; teste garante valores antigos aceitos.
- **Vazamento de custo**: respostas só com `standard_cost_id`; teste verifica ausência de campos de custo.

## Complexity Tracking

Sem violações da constituição.
