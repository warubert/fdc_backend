# Implementation Plan: Ficha técnica e roteiro versionados por variante

**Branch**: `feat/parte-1-ciclo-18-ficha-tecnica-roteiro` | **Date**: 2026-12-16 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `/specs/003-bom-routing-versions/spec.md`

## Summary

Ciclo 18 da Parte 1 (P1-85 a P1-89). Registrar o ADR-021 (Product Engineering) e criar o contexto `engineering`: por variante do Catalog, versões numeradas que contêm juntos a ficha técnica (itens: material, tipo `direct_material`/`packaging`, quantidade por unidade com até 6 casas e unidade permitida, normalizada na unidade-base sem arredondar, perda planejada percentual) e o roteiro (operações por sequência única, centro de trabalho, máquina opcional do mesmo centro, preparação e tempo por unidade em minutos). Estados `draft → approved → obsolete`; uma vigente e um rascunho por variante garantidos por índices únicos parciais; versão aprovada imutável por gatilho; aprovação serializada pelo lock do cabeçalho da variante e tornando a anterior obsoleta na mesma transação. Rascunho editado por substituição integral com revisão otimista; criação (vazia, revisão ou cópia entre variantes) com `Idempotency-Key`. Catalog, Materials e Resources lidos por adapters `*_on_connection` dos contextos donos, com `FOR SHARE`. Permissões `engineering.read`/`engineering.manage`. Detalhes em [research.md](research.md) (R1–R18).

## Technical Context

**Language/Version**: Rust 1.100.1 (edition 2024, `rust-toolchain.toml`)

**Primary Dependencies**: Axum 0.8, SQLx 0.9 (PostgreSQL, `rust_decimal`, `uuid`), rust_decimal 1, async-trait, thiserror, uuid, serde. Nenhuma dependência nova.

**Storage**: PostgreSQL (Compose local). Migration nova `0023_engineering.sql`.

**Testing**: `cargo test`: unitários em `tests/unit/` (domínio em `tests/unit/engineering.rs`, aplicação com fakes em `tests/unit/engineering/application.rs`, ligados por `#[cfg(test)] #[path]`); integração HTTP + PostgreSQL em `tests/integration/engineering_api.rs` (registrar `[[test]]` em `Cargo.toml`) com `TEST_DATABASE_URL`; `tests/integration/migrations.rs` e `architecture_boundaries.rs` estendidos; `tests/unit/identity.rs` (matriz de permissões). OpenAPI validado por `scripts/validate-openapi.py`.

**Target Platform**: servidor Linux (backend HTTP)

**Project Type**: web service (monólito modular)

**Performance Goals**: leitura de uma versão com até 200 itens e 100 operações em três consultas indexadas por `(tenant_id, version_id)`; listagem paginada (limit ≤ 100, offset ≤ 10.000); transições em uma transação curta com um lock de linha do cabeçalho.

**Constraints**: decimal exato, sem arredondar (6 casas em quantidade/tempo, 4 em perda); transações curtas, sem I/O externo; nenhuma rota pública; nenhuma resposta com custo ou taxa; APIs existentes inalteradas (exceto o `409` documentado na remoção de conversão em uso e a lista de permissões nos papéis).

**Scale/Scope**: 1 contexto novo; 5 caminhos HTTP com 8 operações (ver [contracts/engineering.yaml](contracts/engineering.yaml)); 2 permissões novas; 5 tabelas novas.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Princípio (constituição 1.1.0) | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | Contexto `engineering` próprio (ADR-017, §5.9). Domínio puro em `src/engineering.rs` (sem SQLx/Axum/`async fn`). Leitura de Catalog, Materials e Resources somente por adapters `pub(crate) *_on_connection` criados nos contextos donos (R8); auditoria pelo adapter do Identity. Uma porta de repositório e nenhuma abstração genérica. Teste arquitetural protege. | ✅ |
| II. Tenant e autorização | Todas as tabelas com `tenant_id` e FKs compostas; tenant da sessão; `404` idêntico entre tenants inclusive para referências no corpo; permissões próprias; sem rota pública; sem custo nas respostas. | ✅ |
| III. Test-first | Red-Green por sessão: domínio → aplicação com fakes → migration → adapters → HTTP + PostgreSQL com concorrência e matriz entre tenants. | ✅ |
| IV. Contratos e integridade | `/api/v1`, OpenAPI novo (`docs/openapi-admin-engineering.yaml`); `NUMERIC` com escala, `timestamptz`, checks, FKs compostas `RESTRICT`, índices únicos parciais, gatilhos de imutabilidade; idempotência definida (R6); concorrência por lock + índice (R4); versão aprovada é o snapshot que ordens futuras referenciam. | ✅ |
| V. Entrega incremental | Somente o Ciclo 18: sem custo, ordem de produção, reserva, MRP ou capacidade. Decisões de produto do clarify; técnicas em [decisoes-autonomas.md](decisoes-autonomas.md). Nenhuma dependência nova. | ✅ |

**Re-check pós-design**: ✅ sem violações. Nenhuma entrada em Complexity Tracking.

## Sessões do plano da Parte 1

| Sessão | Entrega neste ciclo |
|---|---|
| P1-85 | `docs/decisions/ADR-021-engenharia-do-produto.md` (decisões do clarify, R2–R18, alternativas, fora do escopo); notas de status no ADR-003 (permissões) e no ADR-017 (permissões de ficha técnica decididas no ADR-021); referência na arquitetura §5.9 |
| P1-86 | `src/engineering.rs` (value objects, `SpecificationItem`, `RoutingOperation`, `SpecificationContent`, `SpecificationVersion`, `ApprovalReadiness`) + `tests/unit/engineering.rs` |
| P1-87 | `migrations/0023_engineering.sql` (tabelas, FKs compostas, índices parciais, gatilhos, auditoria) + casos em `tests/integration/migrations.rs` |
| P1-88 | `src/identity.rs` (permissões e papéis) + `tests/unit/identity.rs`; `src/engineering/application.rs` (`EngineeringService`, porta `EngineeringRepository`) + `tests/unit/engineering/application.rs` com fakes; adapters `variant_status_on_connection` (Catalog), `material_unit_profile_on_connection` (Materials), `work_center_status_on_connection` e `machine_profile_on_connection` (Resources); `src/engineering/infrastructure.rs` (`PgEngineeringRepository`) |
| P1-89 | `src/presentation/engineering.rs` (rotas, DTOs, códigos refinados), composição em `src/bootstrap.rs`; `docs/openapi-admin-engineering.yaml`; nota do `409` em `docs/openapi-admin-materials.yaml`; `tests/integration/engineering_api.rs`; `architecture_boundaries.rs`; `docs/saida-parte-1-admin.md` e status P1-85..89 em `docs/backend_parte_1_admin.md` após os gates |

## Project Structure

### Documentation (this feature)

```text
specs/003-bom-routing-versions/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── decisoes-autonomas.md
├── contracts/
│   └── engineering.yaml
├── checklists/
│   └── requirements.md
└── tasks.md             # /speckit-tasks
```

### Source Code (repository root)

```text
docs/
├── decisions/ADR-021-engenharia-do-produto.md  # novo
├── decisions/ADR-003-…, ADR-017-…              # notas de status
├── arquitetura_plano.md                        # §5.9 referencia o ADR-021
├── openapi-admin-engineering.yaml              # novo (a partir de contracts/engineering.yaml)
├── openapi-admin-materials.yaml                # 409 na remoção de conversão usada por ficha
├── saida-parte-1-admin.md                      # Ciclo 18
└── backend_parte_1_admin.md                    # status P1-85..89
migrations/
└── 0023_engineering.sql                        # novo
src/
├── lib.rs                                      # pub mod engineering
├── identity.rs                                 # EngineeringRead/Manage
├── catalog/infrastructure.rs                   # + variant_status_on_connection
├── materials/infrastructure.rs                 # + material_unit_profile_on_connection
├── resources/infrastructure.rs                 # + work_center_status_on_connection, machine_profile_on_connection
├── engineering.rs                              # novo: domínio
├── engineering/application.rs                  # novo: casos de uso, porta
├── engineering/infrastructure.rs               # novo: PostgreSQL + auditoria
├── presentation.rs                             # pub mod engineering
├── presentation/engineering.rs                 # novo: rotas/DTOs
└── bootstrap.rs                                # composição do EngineeringService + router
tests/
├── unit/engineering.rs                         # novo
├── unit/engineering/application.rs             # novo
├── unit/identity.rs                            # matriz
└── integration/
    ├── engineering_api.rs                      # novo (registrar em Cargo.toml)
    ├── migrations.rs, architecture_boundaries.rs
```

**Structure Decision**: monólito único com módulo por contexto em `src/`, como `resources`. Testes unitários espelham `src/` em `tests/unit/`; integração registrada no `Cargo.toml`.

## Contrato HTTP (resumo)

- Base: `/api/v1/admin/engineering`.
- `GET/POST /variants/{variant_id}/specification-versions` (listar; criar vazio/revisão/cópia com `Idempotency-Key`), `GET /variants/{variant_id}/specification-versions/current`.
- `GET/PUT/DELETE /specification-versions/{version_id}`; `POST .../approve` (corpo `revision`); `POST .../obsolete`.
- Status: `201` criação (e repetição idempotente), `200` leituras/alterações/transições, `204` exclusão, `401`, `403`, `404`, `409` (`draft_already_exists`, `invalid_transition`, `stale_revision`, `inactive_reference`, `archived_variant`, `unit_not_allowed`, `machine_work_center_mismatch`, `incomplete_specification`, `idempotency_key_reused`), `422` (`validation_error`, `duplicate_material`, `duplicate_sequence`, `quantity_precision`, `too_many_entries`).
- Ordem de verificação (R7): `401` → `403` → `422` de formato → chave de idempotência → `404` → regras.

## Riscos e mitigação

- **Corrida entre aprovação e inativação de material/recurso**: adapters com `FOR SHARE` dentro da transação de aprovação; a inativação (`UPDATE`) espera o commit. A garantia vem do lock do PostgreSQL e fica documentada no ADR-021; o teste concorrente obrigatório do ciclo é o de aprovações/criações simultâneas (SC-002, T026).
- **Duas vigentes sob concorrência**: lock do cabeçalho + índice parcial; teste concorrente com PostgreSQL (SC-002).
- **Gatilho de imutabilidade bloquear a remoção de tenant em cascata**: o gatilho permite quando a versão/tenant pai já foi removido (mesma técnica do ADR-019); teste de migration remove um tenant com versões aprovadas.
- **Ampliação da constraint de auditoria**: copiar a lista vigente da `0022` e acrescentar; teste de migration garante valores antigos aceitos.
- **Mudança no contrato do Materials**: só documentação do `409` já existente (FK em uso); nenhum código do Materials muda além do adapter de leitura.

## Complexity Tracking

Sem violações da constituição.
