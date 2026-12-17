# Quickstart: validar ordens de produção, planejamento e reserva

Guia para provar o Ciclo 20 de ponta a ponta. Regras: [data-model.md](data-model.md) e [research.md](research.md). Rotas: [contracts/production.yaml](contracts/production.yaml) (publicado em `docs/openapi-admin-production.yaml`) e [contracts/inventory-availability.yaml](contracts/inventory-availability.yaml) (acrescentado a `docs/openapi-admin-inventory.yaml`).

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
cargo test --locked --lib production
cargo test --locked --lib inventory::reservation
cargo test --locked --lib identity
```

Deve provar:
- Transições: tabela completa da ordem e da operação (data-model) — permitidas passam, todas as outras falham com `InvalidTransition`.
- Necessidade: 1,25 m com 5% de perda × 50 un → 65,625 m; 0,333333 × (1 + 2,5/100) × 7 → arredondada para cima a 6 casas; tempo total = preparação + por unidade × quantidade.
- Rascunho: editar com `revision` antigo → `StaleRevision`; editar/planejar/atualizar fora de `draft` → `InvalidTransition`; planejar com versão diferente da vigente → `SpecificationNotCurrent`.
- Quantidade 0 ou acima de 1.000.000, observação/motivo vazios ou longos → validação.
- Reserva: todos com disponível ≥ necessidade → aceita; um material faltando → recusa com a lista de faltas e nada reservado; disponível negativo tratado como falta.
- Aplicação com fakes: `owner`, `administrator`, `production_manager` leem e alteram; `auditor` só lê; demais papéis → `Forbidden`; liberação repetida e cancelamento repetido idempotentes; criação com mesma chave devolve a original; chave com pedido diferente → `IdempotencyKeyReused`.
- Matriz de Identity: `production.read` e `production.manage` nos papéis do clarify.

## 2. Migration e constraints

```bash
cargo test --locked --test migrations
```

Deve provar: a 0026 aplica sobre a base existente; FKs compostas recusam variante, versão, material, centro, máquina e padrão de outro tenant; recusa alterar quantidade/variante/versão de ordem planejada; recusa transição de estado fora da tabela; recusa alterar ou apagar linhas do snapshot; reserva recusa quantidade ≤ 0, `released → active` e `DELETE`; `standard_cost_id` obrigatório em `released`; número único por loja; a remoção do tenant apaga tudo em cascata; aceita as novas ações e o tipo `production_order` de auditoria e continua aceitando os antigos.

## 3. API e PostgreSQL

```bash
cargo test --locked --test production_api
cargo test --locked --test inventory_api
cargo test --locked --test architecture_boundaries
```

Deve provar:
1. Fluxo (US2, US3): variante com versão vigente e custo padrão; criar (`201`, `draft`, número 1), editar, planejar (snapshot com materiais e operações), consultar disponibilidade, liberar (`released`, reservas criadas, `standard_cost_id` preenchido); saldo físico inalterado e disponibilidade do material reduzida exatamente pelo reservado.
2. Nova versão aprovada depois do planejamento → ordem mantém o snapshot (SC-003); rascunho com versão obsoleta → planejar `409 specification_not_current`; `refresh-specification` resolve.
3. Liberação recusada: falta de material → `409 insufficient_availability` sem reservas; variante sem padrão → `409 no_standard_cost`; material inativo → `409 inactive_reference`; variante arquivada → `409 archived_variant`.
4. Concorrência (SC-001): N ordens planejadas cujo total excede o saldo, liberadas ao mesmo tempo → reservado total ≤ saldo e só as que cabem são liberadas; nenhuma `500`. Liberação e cancelamento simultâneos da mesma ordem → nenhuma reserva ativa em ordem cancelada.
5. Cancelamento (US4, SC-002): cancelar liberada → reservas liberadas e disponibilidade igual à anterior à liberação; repetir → `200` igual, sem novo evento de auditoria.
6. Idempotência (SC-005): criar com a mesma chave → mesmo `id`, um evento; mesma chave com outro corpo → `409 idempotency_key_reused`; liberar de novo → sem nova reserva.
7. Disponibilidade por material (US5, FR-024/FR-026): saída manual que deixa o saldo abaixo do reservado é aceita como antes; `available` fica negativo; nova liberação do material recusada.
8. Permissões: `auditor` → `200` nas leituras e `403` nas escritas; `inventory_manager` → `403` nas rotas de Production e `200` na disponibilidade por material; `production_manager` → `403` na disponibilidade por material (sem `inventory.stock.read`).
9. Matriz entre tenants (SC-004): todas as rotas com ordem, variante ou material de outro tenant → `404` idêntico ao de ID inexistente; nada é alterado.
10. Nenhuma resposta de ordem ou disponibilidade contém custo, valor ou taxa (FR-029).

## 4. Gates do CI

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
```
