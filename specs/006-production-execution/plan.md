# Implementation Plan: Execução da produção e apontamentos

**Branch**: `feat/parte-1-ciclo-21-execucao-producao` | **Date**: 2026-12-17 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `/specs/006-production-execution/spec.md`

## Summary

Ciclo 21 da Parte 1 (P1-100 a P1-104). Tornar alcançáveis os estados de execução do ADR-023: iniciar, pausar (com motivo, histórico em `production_order_pauses`) e retomar a ordem; iniciar, pausar, retomar e concluir cada operação sem dependência de sequência, só com a ordem em produção. Registrar, com `Idempotency-Key` por tipo e só com a ordem em produção: consumo real de material (saída valorizada pelo custo médio pela porta do Inventory, baixando primeiro a reserva da ordem — nova coluna `consumed_quantity` — e o excedente, ou todo o consumo de material fora da ficha, com motivo e limitado à disponibilidade livre), perda de material (saída valorizada, só disponibilidade livre), mão de obra e máquina (operação já iniciada, recursos ativos, snapshot da taxa vigente na data de trabalho ou "sem taxa"), refugo de peças (sem estoque) e retrabalho (marcação em consumo e tempos). Estorno total, uma vez, com motivo e chave, que no consumo/perda devolve o material pelo mesmo valor e restaura exatamente a reserva baixada. Rotas sob `/api/v1/admin/production/orders/{order_id}` com `production.manage`; leitura com `production.read`; sem custo nas respostas. Detalhes em [research.md](research.md) (R1–R15).

## Technical Context

**Language/Version**: Rust 1.100.1 (edition 2024, `rust-toolchain.toml`)

**Primary Dependencies**: Axum 0.8, SQLx 0.9 (PostgreSQL, `rust_decimal`, `uuid`; datas civis pelo tipo de data já usado em Resources/Production), rust_decimal 1, async-trait, thiserror, uuid, serde. Nenhuma dependência nova.

**Storage**: PostgreSQL (Compose local). Migration nova `0027_production_execution.sql`.

**Testing**: `cargo test`: unitários em `tests/unit/` (domínio em `tests/unit/production.rs` e `tests/unit/inventory/reservation.rs`; aplicação com fakes em `tests/unit/production/application.rs`; ligados por `#[cfg(test)] #[path]` já existentes); integração HTTP + PostgreSQL em `tests/integration/production_api.rs` (já registrado no `Cargo.toml`) com `TEST_DATABASE_URL`; `tests/integration/migrations.rs`, `inventory_api.rs` e `architecture_boundaries.rs` estendidos. OpenAPI validado por `scripts/validate-openapi.py`.

**Target Platform**: servidor Linux (backend HTTP)

**Project Type**: web service (monólito modular)

**Performance Goals**: cada apontamento numa transação curta com um lock de ordem, no máximo uma linha de saldo e uma reserva; listas paginadas por índice `(tenant_id, order_id, recorded_at, id)`; `material-usage` em consultas agregadas por ordem, sem N+1.

**Constraints**: decimal exato, nunca ponto flutuante; transações `READ COMMITTED` curtas sem I/O externo; Production não escreve em tabelas de Inventory nem lê tabelas de Resources/Materials diretamente (adapters `*_on_connection` dos donos); respostas sem custo, valor ou taxa; regras e respostas existentes do Inventory inalteradas, exceto os três motivos novos nas listagens e a disponibilidade usando o restante da reserva (idêntica enquanto não houver consumo); papéis inalterados.

**Scale/Scope**: 23 operações HTTP novas em Production (3 de ordem, 4 de operação, 5 POST e 5 GET de apontamentos, 5 estornos, `material-usage`); 6 tabelas novas, 5 tabelas alteradas (`production_orders`, `production_order_operations`, `inventory_material_reservations`, `inventory_material_stock_movements`, `audit_events`); 3 adapters novos no Inventory e 1 em Resources.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Princípio (constituição 1.1.0) | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | Execução no contexto `production` (§5.11). Consumo, perda e devolução são movimentos gravados só pelo Inventory, pela porta `reservation_infrastructure` (R2); a regra de divisão reserva/excedente é domínio do Inventory (`ConsumptionSplit`, R3). Recursos lidos por adapters do Resources (R9). Domínio puro (sem SQLx/Axum/`async`). Nada genérico. Teste arquitetural impede Production de citar tabelas alheias. | ✅ |
| II. Tenant e autorização | Tabelas novas com `tenant_id` e FKs compostas (inclusive operação da mesma ordem); tenant da sessão; `404` idêntico entre lojas; `production.manage`/`production.read` (clarify Q2); dados de colaborador só como id (sem PII nas respostas); sem custo nas respostas; sem rota pública. | ✅ |
| III. Test-first | Red-Green por fatia: domínio → aplicação com fakes → migration → adapters → HTTP + PostgreSQL com concorrência real (mesma chave, mesma ordem/material, pausa × apontamento, excedente × liberação) e matriz cross-tenant. | ✅ |
| IV. Contratos e integridade | `/api/v1`, OpenAPI acrescido; `NUMERIC` com escala, `DATE`, `timestamptz`; gatilhos de imutabilidade e de estorno único; idempotência por tipo (R6/R7); concorrência por lock da ordem + lock da linha de saldo (R6); saída valorizada pelo custo médio do ADR-018; snapshots de taxa (R8); todo efeito de estoque rastreável por movimento. | ✅ |
| V. Entrega incremental | Somente o Ciclo 21: conclusão, entrada de acabado, custo real, variação e encerramento ficam no Ciclo 22; o valor dos apontamentos não é calculado. Decisões de produto do clarify; técnicas em [decisoes-autonomas.md](decisoes-autonomas.md). Nenhuma dependência nova. | ✅ |

**Re-check pós-design**: ✅ sem violações. Nenhuma entrada em Complexity Tracking.

## Sessões do plano da Parte 1

| Sessão | Entrega neste ciclo |
|---|---|
| P1-103 | Domínio de execução em `src/production.rs` (start/pause/resume da ordem, transições da operação, `OrderNotInProgress`) + `tests/unit/production.rs`; migration (colunas de início, operações, `production_order_pauses`); casos de uso e rotas `start`/`pause`/`resume` e de operação |
| P1-100 | `ConsumptionSplit` em `src/inventory/reservation.rs` + testes; `consumed_quantity` e motivos novos na migration; adapter `consume_for_origin_on_connection`; tabela e caso de uso de consumo; disponibilidade pelo restante |
| P1-101 | Value objects `WorkHours`/`WorkDate`; adapter `employee_profile_on_connection`; tabelas e casos de uso de mão de obra e máquina com snapshot da taxa |
| P1-102 | Tabelas e casos de uso de perda (adapter `record_production_loss_on_connection`) e refugo; marcação `is_rework`; estornos (adapter `return_to_origin_on_connection`) com auditoria |
| P1-104 | `src/presentation/production.rs` (rotas, DTOs, códigos novos), `docs/openapi-admin-production.yaml` e `docs/openapi-admin-inventory.yaml`; `tests/integration/production_api.rs` com concorrência e repetição, matriz cross-tenant; `inventory_api.rs`; `architecture_boundaries.rs`; ADR-023 (seção de execução do Ciclo 21), ADR-018 (nota de consumo da reserva e motivos), `docs/saida-parte-1-admin.md` e status P1-100..104 em `docs/backend_parte_1_admin.md` após os gates |

## Project Structure

### Documentation (this feature)

```text
specs/006-production-execution/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── decisoes-autonomas.md
├── contracts/
│   └── production-execution.yaml
├── checklists/
│   └── requirements.md
└── tasks.md             # /speckit-tasks
```

### Source Code (repository root)

```text
docs/
├── decisions/ADR-023-producao.md            # + seção "Execução (Ciclo 21)" e alternativas
├── decisions/ADR-018-valorizacao-estoque.md # + nota: consumo de reserva e motivos de produção
├── openapi-admin-production.yaml            # + rotas do Ciclo 21
├── openapi-admin-inventory.yaml             # + motivos production_* nas listagens
├── saida-parte-1-admin.md                   # Ciclo 21
└── backend_parte_1_admin.md                 # status P1-100..104
migrations/
└── 0027_production_execution.sql            # novo
src/
├── production.rs                            # + execução, value objects, erros
├── production/application.rs                # + casos de uso, porta estendida, ConflictKind novos
├── production/infrastructure.rs             # + PostgreSQL dos apontamentos, pausas, estornos, auditoria
├── inventory/material_stock.rs              # + 3 motivos
├── inventory/infrastructure.rs              # + parse dos motivos
├── inventory/reservation.rs                 # + ConsumptionSplit, perda, restauração
├── inventory/reservation_infrastructure.rs  # + consumo, perda, devolução; disponibilidade pelo restante
├── resources/infrastructure.rs              # + employee_profile_on_connection
└── presentation/production.rs               # + rotas/DTOs
tests/
├── unit/production.rs
├── unit/production/application.rs
├── unit/inventory/reservation.rs
└── integration/
    ├── production_api.rs, migrations.rs, inventory_api.rs, architecture_boundaries.rs
```

**Structure Decision**: segue o módulo `production` criado no Ciclo 20; nenhum módulo novo. Se `src/production/infrastructure.rs` ou `src/presentation/production.rs` crescerem demais, dividir em submódulos `execution` dentro do mesmo contexto (decisão local do implementador, registrada em `decisoes-autonomas.md`).

## Contrato HTTP (resumo)

Ver [research R12](research.md#r12--contrato-http) e [contracts/production-execution.yaml](contracts/production-execution.yaml). Status: `201` criação/estorno (também na repetição), `200` transições e leituras, `401`, `403`, `404`, `409` (`order_not_in_progress`, `operation_not_started`, `reason_required`, `already_reversed`, `machine_not_in_work_center`, `invalid_transition`, `inactive_reference`, `insufficient_availability`, `idempotency_key_reused`), `422` (`validation_error`). Ordem: `401 → 403 → 422 → chave → 404 → 409`. A resposta de ordem (`GET /orders/{id}` e transições) ganha `started_at`, `started_by_user_id`, `pauses` e, nas operações, `started_at`, `completed_at`, `status_changed_at` (aditivo).

## Riscos e mitigação

- **Consumo invadindo reservas de outras ordens**: divisão sob o lock da linha de saldo e da reserva (R2/R3); teste concorrente (SC-002).
- **Deadlock**: ordem de locks ordem → saldo → reserva; um saldo por apontamento; liberação já trava saldos em ordem de `material_id` depois da ordem (R6).
- **Duplicidade por repetição**: advisory lock da chave + `UNIQUE`; teste com 10 pedidos paralelos (SC-001).
- **Apontamento em ordem recém-pausada**: lock da ordem antes de checar o estado (R6); teste pausa × apontamento.
- **Mudança da disponibilidade existente**: fórmula com `consumed_quantity` idêntica enquanto não houver consumo; testes do Ciclo 20 continuam verdes.
- **Estorno dobrado ou restauração acima do consumido**: gatilho de estorno único e restauração exatamente igual a `from_reservation_quantity` (R7); constraint `consumed_quantity ≥ 0`.
- **Vazamento de custo/PII**: DTOs sem valores e com `has_rate`; teste de ausência de campos.
- **Ampliação de constraints de auditoria e motivos**: copiar listas vigentes e acrescentar; testes garantem valores antigos aceitos.

## Complexity Tracking

Sem violações da constituição.
