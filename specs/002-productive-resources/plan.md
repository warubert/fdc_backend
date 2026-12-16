# Implementation Plan: Recursos produtivos

**Branch**: `feat/parte-1-ciclo-17-recursos-produtivos` | **Date**: 2026-12-16 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `/specs/002-productive-resources/spec.md`

## Summary

Ciclo 17 da Parte 1 (P1-81 a P1-84). Registrar o ADR-019 (Resources) e criar o contexto `resources`: centros de trabalho, máquinas, funções e colaboradores com ativação/inativação, e taxas por hora de mão de obra (por centro de trabalho) e de máquina (depreciação + energia + manutenção), com início de vigência, sem sobreposição, imutáveis e canceláveis só antes de começarem a valer. Quatro permissões novas e o papel `production_manager`; dados de colaboradores só com permissão própria; valores de taxa só com `inventory.costs.read`. A sobreposição é impossível por construção (só `effective_from`, fim derivado) e as inclusões concorrentes são serializadas pelo lock da linha do recurso. Detalhes em [research.md](research.md).

## Technical Context

**Language/Version**: Rust 1.100.1 (edition 2024, `rust-toolchain.toml`)

**Primary Dependencies**: Axum 0.8, SQLx 0.9 (PostgreSQL, `rust_decimal`, `uuid`), rust_decimal 1, async-trait, thiserror, uuid. Nenhuma dependência nova (data civil própria, R2).

**Storage**: PostgreSQL (Compose local). Migration nova `0022_resources.sql`.

**Testing**: `cargo test`: unitários em `tests/unit/` (domínio e aplicação com fakes, ligados por `#[cfg(test)] #[path]`), integração HTTP + PostgreSQL em `tests/integration/resources_api.rs` (registrar em `Cargo.toml`) com `TEST_DATABASE_URL`; `tests/integration/migrations.rs`, `team_management.rs` e `architecture_boundaries.rs` estendidos. OpenAPI validado por `scripts/validate-openapi.py`.

**Target Platform**: servidor Linux (backend HTTP)

**Project Type**: web service (monólito modular)

**Performance Goals**: listagens paginadas (limit ≤ 100, offset ≤ 10.000) por índices iniciados em `tenant_id`; inclusão de taxa em uma transação curta com um lock de linha.

**Constraints**: decimal exato (sem ponto flutuante), 6 casas sem arredondar; datas civis `YYYY-MM-DD`; transações curtas; nenhuma rota pública; APIs existentes inalteradas exceto o enum de papéis.

**Scale/Scope**: 4 cadastros + 2 tipos de taxa; 18 caminhos HTTP novos (ver [contracts/resources.yaml](contracts/resources.yaml)); 1 papel e 4 permissões novos.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Princípio (constituição 1.1.0) | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | Contexto `resources` próprio (ADR-017, §5.10). Domínio puro em `src/resources.rs`, sem SQLx/Axum/`async fn`. Auditoria pelo adapter explícito `record_audit_event_on_connection` do Identity; nenhuma tabela de outro contexto é lida ou escrita. Nenhum trait genérico. | ✅ |
| II. Tenant e autorização | Todas as tabelas com `tenant_id` e FKs compostas; tenant vem da sessão; `404` idêntico entre tenants. Dados de colaborador com permissão própria; valores de taxa com permissão de custo; nada público. Auditoria sem PII. | ✅ |
| III. Test-first | Ordem Red-Green por sessão: domínio → aplicação com fakes → migration → HTTP + PostgreSQL, incluindo concorrência e matriz entre tenants. | ✅ |
| IV. Contratos e integridade | Rotas em `/api/v1`, OpenAPI novo e enum de papel atualizado no contrato de Identity. `NUMERIC(15,6)`, `DATE`, `timestamptz`; checks, FKs, índice único parcial e trigger de imutabilidade. Idempotência definida (R6). Concorrência por lock de linha + índice único (R4). Taxas são snapshots imutáveis. | ✅ |
| V. Entrega incremental | Escopo limitado ao Ciclo 17: sem apontamentos, overhead, custo de produto, turnos ou capacidade. Decisões de produto tomadas pelo usuário no clarify; decisões técnicas registradas em [decisoes-autonomas.md](decisoes-autonomas.md). Nenhuma dependência nova. | ✅ |

**Re-check pós-design**: ✅ sem violações. Nenhuma entrada em Complexity Tracking.

## Sessões do plano da Parte 1

| Sessão | Entrega neste ciclo |
|---|---|
| P1-81 | `docs/decisions/ADR-019-recursos-produtivos.md` (R1–R11, decisões do clarify, alternativas; regra de não dupla contagem com overhead para o Ciclo 19); nota de status no ADR-003 (permissões e papel) e no ADR-017 (papéis de Resources decididos no ADR-019) |
| P1-82 | `src/resources.rs` (domínio, `CivilDate`, taxas, regras de vigência) + `tests/unit/resources.rs`; `migrations/0022_resources.sql` + casos em `tests/integration/migrations.rs`; permissões e papel em `src/identity.rs` + `tests/unit/identity.rs` |
| P1-83 | `src/resources/application.rs` (`ResourcesService`, porta `ResourcesRepository`, porta `Clock`) + `tests/unit/resources/application.rs` com fakes; `src/resources/infrastructure.rs` (`PgResourcesRepository`) |
| P1-84 | `src/presentation/resources.rs` (rotas, DTOs, códigos refinados), composição em `src/bootstrap.rs`; `docs/openapi-admin-resources.yaml`; `production_manager` em `docs/openapi-admin-identity.yaml`; `tests/integration/resources_api.rs`; arquitetura; status P1-81..84 em `docs/backend_parte_1_admin.md` após os gates |

## Project Structure

### Documentation (this feature)

```text
specs/002-productive-resources/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── decisoes-autonomas.md
├── contracts/
│   └── resources.yaml
├── checklists/
│   └── requirements.md
└── tasks.md             # /speckit-tasks
```

### Source Code (repository root)

```text
docs/
├── decisions/ADR-019-recursos-produtivos.md   # novo
├── decisions/ADR-003-…, ADR-017-…             # notas de status
├── openapi-admin-resources.yaml               # novo (a partir de contracts/resources.yaml)
├── openapi-admin-identity.yaml                # enum de papéis + production_manager
└── backend_parte_1_admin.md                   # status P1-81..84
migrations/
└── 0022_resources.sql                         # novo
src/
├── lib.rs                                     # pub mod resources
├── identity.rs                                # permissões + Role::ProductionManager
├── resources.rs                               # novo: domínio
├── resources/application.rs                   # novo: casos de uso, portas
├── resources/infrastructure.rs                # novo: PostgreSQL + auditoria
├── presentation.rs                            # pub mod resources
├── presentation/resources.rs                  # novo: rotas/DTOs
└── bootstrap.rs                               # composição do ResourcesService + router
tests/
├── unit/resources.rs                          # novo
├── unit/resources/application.rs              # novo
├── unit/identity.rs                           # matriz
└── integration/
    ├── resources_api.rs                       # novo (registrar em Cargo.toml)
    ├── migrations.rs, team_management.rs, architecture_boundaries.rs
```

**Structure Decision**: monólito único com módulo por contexto em `src/`, como `materials`. Testes unitários espelham `src/` em `tests/unit/`; integração registrada no `Cargo.toml`.

## Contrato HTTP (resumo)

- Base: `/api/v1/admin/resources`. Recursos: `work-centers`, `machines`, `job-functions`, `employees`, cada um com `GET/POST` coleção, `GET/PUT /{id}` e `PUT /{id}/status`.
- Taxas: `work-centers/{id}/labor-rates` e `machines/{id}/rates`, cada um com `GET` (histórico) e `POST` (inclusão com `Idempotency-Key`), `GET .../effective?date=` e `POST .../{rate_id}/cancel`.
- Status HTTP: `201` criação (e repetição idempotente), `200` leitura/alteração/status/cancelamento, `401`, `403`, `404`, `409` (códigos refinados: `duplicate_code`, `duplicate_name`, `duplicate_registration_code`, `inactive_reference`, `inactive_resource`, `rate_not_after_latest`, `rate_before_today`, `rate_already_effective`, `idempotency_key_reused`), `422`.
- Ordem de verificação: `401` → `403` → `422` → `404` → `409` (R7).

## Riscos e mitigação

- **Lógica de calendário própria** (`CivilDate`, data UTC atual): testes de domínio cobrem bissextos, limites de mês e conversão de dias desde a época com datas conhecidas; a data atual vem de porta e é fixa nos testes.
- **Regra de vigência sob concorrência**: lock da linha do recurso + índice único parcial; teste concorrente com PostgreSQL.
- **Ampliação das constraints de auditoria e papel**: copiar as listas vigentes da migration mais recente que as define (0021 para auditoria; 0012 para papéis) e acrescentar valores; teste de migration garante que os valores antigos continuam aceitos.
- **Vazamento de PII**: respostas de `403`/`404` genéricas; auditoria só com IDs (testado em T026); nenhuma mensagem de log ou de erro com nome ou matrícula (T029, conferido por `grep` em T045).

## Complexity Tracking

Sem violações da constituição.
