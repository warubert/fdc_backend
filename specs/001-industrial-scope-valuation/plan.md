# Implementation Plan: Escopo industrial e valorização do estoque

**Branch**: `feat/parte-1-ciclo-16-escopo-industrial-valorizacao` | **Date**: 2026-12-15 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `/specs/001-industrial-scope-valuation/spec.md`

## Summary

Ciclo 16 da Parte 1 (P1-75 a P1-80). Registrar o ADR-017, que traz produção e custeio industrial para a Parte 1, e o ADR-018, de valorização. Depois, dar valor ao estoque de materiais e de produtos acabados por custo médio ponderado móvel. O estado vigente (valor e custo médio) fica na mesma linha de saldo que já é travada a cada movimento. Cada movimento passa a guardar o seu valor, e duas tabelas novas por tipo de item registram as valorizações do saldo existente (manuais ou automáticas) e as reavaliações. O Procurement passa ao Inventory o valor de aquisição já com frete e desconto rateados. O custo só aparece em rotas novas: as consultas exigem `inventory.costs.read` e `inventory.stock.read`, e as mutações exigem `inventory.costs.read` e `inventory.stock.adjust`. Detalhes em [research.md](research.md).

## Technical Context

**Language/Version**: Rust 1.100.1 (edition 2024, `rust-toolchain.toml`)

**Primary Dependencies**: Axum 0.8, SQLx 0.9 (PostgreSQL, `rust_decimal`), rust_decimal 1, async-trait, thiserror, uuid. Nenhuma dependência nova.

**Storage**: PostgreSQL (Compose local). Migration nova `0021_inventory_valuation.sql`.

**Testing**: `cargo test`: unitários em `tests/unit/` (domínio e aplicação com fakes) e integração HTTP + PostgreSQL em `tests/integration/` com `TEST_DATABASE_URL`. OpenAPI validado por `scripts/validate-openapi.py`.

**Target Platform**: servidor Linux (backend HTTP)

**Project Type**: web service (monólito modular)

**Performance Goals**: uma escrita a mais por movimento, na mesma transação e no mesmo lock de linha; consultas paginadas (limit ≤ 100, offset ≤ 10.000) indexadas por `tenant_id`.

**Constraints**: decimal exato (sem ponto flutuante); centavos com metade para o par; custo médio com 6 casas; transações curtas; contratos atuais compatíveis (SC-006).

**Scale/Scope**: um local de estoque por tenant; duas famílias de item (variante e material); 9 rotas novas e 2 requests alterados.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Princípio (constituição 1.1.0) | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | A valorização fica em Inventory; o Procurement só calcula o custo de aquisição e chama a porta existente na mesma conexão (ADR-008). O domínio `inventory::valuation` é puro, sem SQLx nem Axum. Nenhum contexto escreve em tabela de outro. | ✅ |
| II. Tenant e autorização | Todas as tabelas novas têm `tenant_id` e FKs compostas. A permissão nova é separada da leitura de quantidade. `404` idêntico entre tenants. Custo nunca em rota pública. | ✅ |
| III. Test-first | O plano exige Red-Green por sessão: domínio → aplicação com fakes → migration → HTTP + PostgreSQL, incluindo o teste concorrente. | ✅ |
| IV. Contratos e integridade | Rotas em `/api/v1`, com OpenAPI atualizado. `NUMERIC` com escala e `CHECK`s. Snapshots imutáveis (movimentos append-only). Idempotência definida (R8). Concorrência pelo lock de saldo existente. | ✅ |
| V. Entrega incremental | Escopo limitado ao Ciclo 16; papéis de produção ficam para os ciclos seguintes. As decisões de produto foram tomadas pelo usuário (Clarifications). A emenda 1.1.0 da constituição já está registrada. | ✅ |
| Escopo da constituição | A seção de escopo foi emendada (1.1.0) para incluir produção e custeio industrial na Parte 1. | ✅ |

**Re-check pós-design**: ✅ sem violações. Nenhuma entrada em Complexity Tracking.

## Sessões do plano da Parte 1

| Sessão | Entrega neste ciclo |
|---|---|
| P1-75 | `docs/decisions/ADR-017-escopo-industrial-parte-1.md` ([research R9](research.md#r9-escopo-do-adr-017-decisões-já-tomadas)); handoff da Parte 2 atualizado em `backend_parte_1_admin.md` e `arquitetura_plano.md` (a Parte 2 depende do gate do Ciclo 22) |
| P1-76 | `docs/decisions/ADR-018-valorizacao-estoque.md` (R1–R8); altera o ADR-008 (status/nota) e complementa o ADR-003 (nova permissão) |
| P1-77 | `src/inventory/valuation.rs` + `tests/unit/inventory/valuation.rs`; migration 0021 + casos em `tests/integration/migrations.rs` |
| P1-78 | Valor de aquisição no domínio de Procurement; `record_material_movement_on_connection` com custo de entrada; teste concorrente |
| P1-79 | `unit_cost` opcional nos movimentos manuais; saídas e ajustes valorizados; valorização manual do saldo existente; reavaliação; valorização automática |
| P1-80 | Rotas de consulta de valorização e histórico; OpenAPI (`openapi-admin-inventory.yaml`, `openapi-admin-materials.yaml`); `tests/integration/inventory_valuation_api.rs`; matriz entre tenants; gates do CI |

## Project Structure

### Documentation (this feature)

```text
specs/001-industrial-scope-valuation/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── contracts/
│   └── inventory-valuation.yaml
├── checklists/
│   └── requirements.md
└── tasks.md             # /speckit-tasks
```

### Source Code (repository root)

```text
docs/
├── decisions/ADR-017-escopo-industrial-parte-1.md   # novo
├── decisions/ADR-018-valorizacao-estoque.md         # novo
├── decisions/ADR-008-…                              # nota de alteração
├── openapi-admin-inventory.yaml                     # rotas de valorização
├── openapi-admin-materials.yaml                     # unit_cost no movimento de material
├── backend_parte_1_admin.md / arquitetura_plano.md  # handoff da Parte 2, status P1-75..80
migrations/
└── 0021_inventory_valuation.sql                     # novo
src/
├── identity.rs                                      # Permission::InventoryCostsRead + papéis
├── inventory.rs                                     # pub mod valuation; StockMovement com custo opcional
├── inventory/valuation.rs                           # novo: regras puras de custo médio
├── inventory/material_stock.rs                      # movimento de material com custo opcional
├── inventory/application.rs                         # casos de uso: consultar, valorizar, reavaliar
├── inventory/infrastructure.rs                      # persistência valorizada sob o lock do saldo
├── procurement.rs                                   # valor de aquisição da linha recebida
├── procurement/infrastructure.rs                    # passa o valor ao Inventory
└── presentation/inventory.rs                        # rotas e DTOs de valorização
tests/
├── unit/inventory/valuation.rs                      # novo
├── unit/procurement.rs                              # rateio
├── unit/identity.rs                                 # matriz de permissões
└── integration/
    ├── inventory_valuation_api.rs                   # novo (registrar em Cargo.toml)
    ├── migrations.rs, procurement_api.rs, inventory_api.rs
```

**Structure Decision**: monólito único existente, com módulos por contexto em `src/`. A valorização é um submódulo de `inventory`, testes em `tests/unit` (espelhando `src/`) e integração registrada em `Cargo.toml`.

## Riscos e mitigação

- **Arquivo grande** (`src/inventory/infrastructure.rs` tem cerca de 1.200 linhas): a persistência valorizada pode ir para `src/inventory/valuation_infrastructure.rs` se passar de cerca de 300 linhas novas, sem refatorar o código existente.
- **Rateio com centavos em recebimentos parciais**: desvio máximo de R$ 0,005 por linha, aceito e documentado no ADR-018 (R4).
- **Duas famílias de item (i64 × Decimal)**: o domínio de valorização opera em `Decimal`, e a variante converte `i64` na fronteira.

## Complexity Tracking

Sem violações da constituição.
