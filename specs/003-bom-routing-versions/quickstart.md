# Quickstart: validar a ficha técnica e o roteiro versionados

Guia para provar o Ciclo 18 de ponta a ponta. Regras: [data-model.md](data-model.md) e [research.md](research.md). Rotas: [contracts/engineering.yaml](contracts/engineering.yaml) (publicado em `docs/openapi-admin-engineering.yaml`).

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
cargo test --locked --lib engineering
cargo test --locked --lib identity
```

Deve provar:
- Quantidade: `1.25 m` aceita; `0`, negativa e `0.0000001` recusadas; `150 cm` num material de base `m` vira `1.5`; conversão que exigiria mais de 6 casas é recusada sem arredondar.
- Perda: `5` sobre `1.25` → necessidade bruta `1.3125`; `100`, `-1` e `5.00001` recusados.
- Material repetido e sequência repetida recusados; mais de 200 itens ou 100 operações recusados; operação com os dois tempos zero recusada.
- Transições: `draft→approved`, `approved→obsolete` aceitas; todas as outras → `InvalidTransition`; `revision` desatualizada → `StaleRevision`; aprovar sem item ou sem operação → `IncompleteSpecification`.
- Aplicação com fakes: `owner`, `administrator`, `production_manager` leem e alteram; `auditor` só lê; `catalog_manager`, `materials_manager`, `inventory_manager` → `Forbidden`; variante/versão/referência de outro tenant → `NotFound`; idempotência da criação (mesma chave → original; pedido diferente → `IdempotencyKeyReused`); repetição de aprovar/tornar obsoleta sem novo evento.
- Matriz de Identity: `engineering.read` e `engineering.manage` nos papéis do clarify.

## 2. Migration e constraints

```bash
cargo test --locked --test migrations
```

Deve provar: a migration 0023 aplica sobre a base existente; recusa segunda versão `approved` e segundo `draft` da mesma variante; recusa FK de item/operação para material, conversão, centro ou máquina de outro tenant; recusa alterar item, operação, `notes` ou `revision` de versão aprovada e excluir versão aprovada ou obsoleta (gatilhos); recusa transição `obsolete→approved`; impede remover conversão usada por item; aceita as novas ações de auditoria.

## 3. API e PostgreSQL

```bash
cargo test --locked --test engineering_api
cargo test --locked --test architecture_boundaries
```

Deve provar:
1. Fluxo completo com `production_manager` (US2, SC-001): criar rascunho da variante M, preencher 10 itens (um `packaging`) e 5 operações (uma com máquina), aprovar; `current` devolve a versão 1 com itens e operações na ordem.
2. Revisão (US3): criar revisão da versão 1, mudar uma quantidade, aprovar; versão 1 fica `obsolete` com conteúdo idêntico ao aprovado; `PUT` na versão 1 → `409 invalid_transition`.
3. Cópia (US4, SC-004): copiar a versão 2 da variante M para a variante G; rascunho com `origin: copy`, `source_version_id` e conteúdo idêntico; editar o rascunho não muda a origem.
4. Obsolescência: tornar a vigente obsoleta → `current` com `version: null`; a variante continua listável/precificável pelas APIs existentes (SC-005).
5. Regras: segundo rascunho → `409 draft_already_exists`; variante arquivada → `409 archived_variant`; material inativo novo no `PUT` → `409 inactive_reference`; máquina de outro centro → `409 machine_work_center_mismatch`; unidade não habilitada → `409 unit_not_allowed`; `revision` antiga → `409 stale_revision`; material repetido → `422 duplicate_material`.
6. Idempotência: mesma `Idempotency-Key` e mesmo corpo → `201` com o mesmo `id`; corpo diferente → `409 idempotency_key_reused`; aprovar duas vezes → `200` igual e um só evento de auditoria.
7. Concorrência (SC-002): várias aprovações simultâneas do mesmo rascunho e várias criações simultâneas de rascunho da mesma variante → no máximo uma vigente e um rascunho; as demais respostas são `200` idênticas (aprovação repetida) ou `409`; nenhuma `500`.
8. Remoção de conversão em uso por item → `409` pelo contrato do Materials.
9. Permissões: `auditor` → `200` nas leituras e `403` nas escritas; `catalog_manager` → `403` em todas as rotas; nenhuma resposta contém custo ou taxa.
10. Matriz entre tenants (SC-003): todas as rotas com variante, versão, versão de origem, material, centro ou máquina de outro tenant → `404` idêntico ao de ID inexistente; nada é alterado.
11. Auditoria: cada mutação gera o evento de R14 na mesma transação; repetições idempotentes não geram.

## 4. Gates do CI (antes de push)

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
/tmp/fdc-openapi-venv/bin/python scripts/validate-openapi.py
```

Todos devem passar (SC-006).
