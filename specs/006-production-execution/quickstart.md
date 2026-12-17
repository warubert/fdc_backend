# Quickstart: validar a execução da produção e os apontamentos

Guia para provar o Ciclo 21 de ponta a ponta. Regras: [data-model.md](data-model.md) e [research.md](research.md). Rotas: [contracts/production-execution.yaml](contracts/production-execution.yaml) (acrescentado a `docs/openapi-admin-production.yaml`); novos motivos de movimento documentados em `docs/openapi-admin-inventory.yaml`.

## Pré-requisitos

- PostgreSQL local do `compose.yaml` em execução (`docker compose up -d postgres`).
- Base dedicada de teste `fdc_backend_test`, como no README. Nunca use a base principal.
- Venv do validador OpenAPI fora do repositório, como no README (`/tmp/fdc-openapi-venv`).

```bash
export TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test
export DATABASE_URL=$TEST_DATABASE_URL
```

## 1. Domínio e aplicação (sem banco)

```bash
cargo test --locked --lib production
cargo test --locked --lib inventory::reservation
```

Deve provar:
- Transições de execução: `released → in_progress`, `in_progress ↔ paused`; operação `pending → in_progress → paused → in_progress → completed`; repetição para o estado atual → sem efeito; demais → `InvalidTransition`; operação com ordem fora de `in_progress` → `OrderNotInProgress`.
- `ConsumptionSplit`: reservado restante 65,625, saldo 100, reservas totais 65,625: consumo 60 → 60 da reserva, 0 acima; depois (restante 5,625, saldo 40, reservas 5,625) consumo 10 com motivo → 5,625 + 4,375; sem motivo → `ReasonRequired`; excedente > disponível livre → `Insufficient`; saldo < quantidade → `Insufficient`; material sem reserva → tudo acima do planejado.
- Perda: exige saldo e disponível livre ≥ quantidade; nunca toca a reserva.
- Horas `0`, `-1`, `24.0001`, `1.12345` → validação; data futura ou anterior ao início → validação; motivo vazio/501 caracteres → validação; refugo 0 ou 1.000.001 → validação; estorno duas vezes → `AlreadyReversed`.
- Aplicação com fakes: `owner`, `administrator`, `production_manager` executam; `auditor` só lê; outros → `Forbidden`; ordem de verificação (422 antes da chave, chave antes de 404, 404 antes de regras); repetição com a mesma chave devolve o original sem auditoria; chave com dados diferentes → `IdempotencyKeyReused`; apontamento em ordem pausada → `OrderNotInProgress`; tempo em operação pendente → `OperationNotStarted`; recurso inativo → `InactiveReference`; máquina de outro centro → `MachineNotInWorkCenter`.

## 2. Migration e constraints

```bash
cargo test --locked --test migrations
```

Deve provar: a 0027 aplica sobre a 0026; `consumed_quantity` entre 0 e a quantidade e só muda em reserva ativa; disponibilidade usa o restante; `started_at` obrigatório de `in_progress` em diante; uma pausa aberta por ordem; apontamentos recusam UPDATE (exceto preencher o estorno uma vez) e DELETE; bloco de estorno tudo-ou-nada; FKs compostas recusam material, colaborador, máquina, operação, taxa e movimento de outro tenant e operação de outra ordem; `from + over = base`; motivo obrigatório com excedente; novos motivos de movimento aceitos e antigos continuam; novas ações/tipos de auditoria aceitos e os antigos continuam; remoção do tenant apaga tudo em cascata.

## 3. API e PostgreSQL

```bash
cargo test --locked --test production_api
cargo test --locked --test inventory_api
cargo test --locked --test architecture_boundaries
```

Deve provar:
1. Fluxo: ordem liberada com 65,625 m de malha reservados → `start` (`200`, `in_progress`, `started_at`) → iniciar operação → consumo de 60 m (`201`, `from_reservation_quantity = 60`, saída `production_consumption` valorizada no Inventory, saldo 40) → consumo de 10 m com motivo (`5.625` + `4.375`) → `material-usage` com reserva restante 0 e 4,375 acima do planejado.
2. Mão de obra e máquina: taxa vigente na data → `has_rate = true`; nova taxa depois não muda o snapshot (consulta direta no banco); centro sem taxa → `has_rate = false`; colaborador inativo → `409 inactive_reference`; máquina de outro centro → `409 machine_not_in_work_center`; operação pendente → `409 operation_not_started`.
3. Perda, refugo, retrabalho: perda de 2 m (`production_loss`, reserva intacta); refugo de 3 peças sem alteração de estoque; consumo e horas com `is_rework = true`; perda/refugo sem motivo → `422`.
4. Estorno: consumo estornado → entrada `production_return` com o mesmo valor da saída, reserva restaurada exatamente; segundo estorno → `409 already_reversed`; mesma chave → `201` com o mesmo estorno; estorno com ordem pausada → `409 order_not_in_progress`.
5. Pausa: `pause` com motivo → apontamentos e transições de operação → `409 order_not_in_progress`; `resume` libera.
6. Concorrência: 10 consumos paralelos com a mesma chave → 1 registro e 1 movimento; consumos paralelos distintos da mesma ordem/material → soma exata, saldo e valor iguais ao serial, nenhuma reserva de outra ordem invadida; consumo × pausa simultâneos → resultado serial; consumo de excedente × liberação de outra ordem do mesmo material → nunca total reservado + consumido acima do saldo.
7. Matriz cross-tenant: todas as rotas novas com ordem, operação, apontamento, material, colaborador e máquina de outra loja → `404` idêntico ao inexistente.
8. Sem custo: nenhuma resposta das rotas novas contém `cost`, `value`, `rate` (exceto `has_rate`).
9. Inventory: os novos motivos aparecem na listagem de movimentos e são recusados como entrada na rota manual (`422`); disponibilidade por material reflete `quantity − consumed_quantity`.

## 4. Gates do CI

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
/tmp/fdc-openapi-venv/bin/python scripts/validate-openapi.py
```
