# Quickstart: validar os recursos produtivos

Guia para provar o Ciclo 17 de ponta a ponta. Regras: [data-model.md](data-model.md) e [research.md](research.md). Rotas: [contracts/resources.yaml](contracts/resources.yaml) (publicado em `docs/openapi-admin-resources.yaml`).

## Pré-requisitos

- PostgreSQL local do `compose.yaml` em execução (`docker compose up -d postgres`).
- Base dedicada de teste `fdc_backend_test`, como no README. Nunca use a base principal.
- Venv do validador OpenAPI fora do repositório, como no README.

```bash
export TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test
export DATABASE_URL=$TEST_DATABASE_URL
```

## 1. Domínio e aplicação (sem banco)

```bash
cargo test --locked --lib resources
cargo test --locked --lib identity
```

Deve provar:
- `CivilDate`: `2028-02-29` aceito, `2027-02-29` e `2026-13-01` recusados, ordem correta.
- Taxa de máquina 5 + 4 + 3 = 12,000000; valor com 7 casas recusado; negativo recusado; zero aceito.
- Vigência: com taxas em 01/01 e 01/03, a data 15/02 escolhe a de 01/01 e 10/03 a de 01/03; antes de 01/01 → nenhuma; taxa cancelada é ignorada.
- Inclusão: início igual ou anterior ao da última taxa → `RateNotAfterLatest`; reajuste antes de hoje → `RateBeforeToday`; primeira taxa no passado aceita.
- Cancelamento: início > hoje aceito; início = hoje ou passado → `RateAlreadyEffective`.
- Aplicação com fakes e relógio fixo: cada papel recebe exatamente o acesso de R7 (`auditor` lê centros mas recebe `Forbidden` em colaboradores; `catalog_manager` recebe `Forbidden` em tudo; taxas exigem `inventory.costs.read`); recurso de outro tenant → `NotFound`; repetição idempotente devolve a taxa original.
- Matriz de Identity: `production_manager` com as quatro permissões de Resources, `inventory.costs.read` e `notifications.read`.

## 2. Migration e constraints

```bash
cargo test --locked --test migrations
```

Deve provar: a migration 0022 aplica sobre a base existente; recusa código duplicado com outra caixa, FK de máquina para centro de outro tenant, duas taxas não canceladas com o mesmo início no mesmo recurso, `hourly_rate` diferente da soma dos componentes, `UPDATE` de valor/data de taxa e `DELETE` de taxa (trigger); aceita `production_manager` em memberships e convites e as novas ações de auditoria.

## 3. API e PostgreSQL

```bash
cargo test --locked --test resources_api
cargo test --locked --test team_management
cargo test --locked --test architecture_boundaries
```

Deve provar:
1. Fluxo completo com `production_manager`: criar centro `COST`, máquina `RETA-01`, função "Costureira", colaboradora "Ana Souza" (`M-001`); taxa de mão de obra do centro e taxa de máquina; consulta de taxa vigente em datas antes, no limite e depois do reajuste; histórico com a taxa original inalterada (US1–US4, SC-001, SC-002, SC-006).
2. Código `cost` duplicado → `409 duplicate_code`; matrícula `m-001` duplicada → `409 duplicate_registration_code`; máquina em centro inativo → `409 inactive_reference`.
3. Inativar/reativar é idempotente; recurso inativo continua consultável e recusa taxa nova (`409 inactive_resource`).
4. Cancelamento: taxa futura → `200` com `status: cancelled`; repetido → `200` igual; taxa vigente → `409 rate_already_effective`.
5. Idempotência: mesma chave e dados → `201` com o mesmo `id`; mesma chave com outro valor → `409 idempotency_key_reused`.
6. Concorrência: várias inclusões simultâneas de taxas com o mesmo início no mesmo recurso → exatamente uma `201`, as demais `409`; nenhuma sobreposição no banco (SC-003).
7. Permissões: `auditor` → `200` em centros/máquinas/funções e taxas, `403` em colaboradores; `catalog_manager` → `403` em todas as rotas; nenhum corpo de `403` contém dado de colaborador; nenhuma resposta de centro/máquina contém valor de taxa (SC-004).
8. Matriz entre tenants: todas as rotas com ID de outro tenant → `404` idêntico ao de ID inexistente (SC-005).
9. Auditoria: cada mutação gera um evento com ação e tipo de R9; eventos de colaborador não contêm nome nem matrícula.
10. Convite e troca de papel para `production_manager` funcionam (team_management).

## 4. Gates do CI (antes de push)

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py   # com o venv do README
```
