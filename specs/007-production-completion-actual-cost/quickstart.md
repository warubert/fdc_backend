# Quickstart: validar conclusão, custo real e fechamento do escopo industrial

Guia para provar o Ciclo 22 de ponta a ponta. Regras: [data-model.md](data-model.md) e [research.md](research.md). Rotas: [contracts/production-completion.yaml](contracts/production-completion.yaml) (acrescentado a `docs/openapi-admin-production.yaml` e `docs/openapi-admin-costing.yaml`); motivos de variante novos em `docs/openapi-admin-inventory.yaml`.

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
cargo test --locked --lib costing
cargo test --locked --lib production
cargo test --locked --lib inventory
```

Deve provar:
- Custo real: consumo de R$ 1.200,00 (material direto) e R$ 4,50 (embalagem) → componentes separados; material fora da ficha → material direto; perda de R$ 40,00 → `material_loss`; mão de obra 2,5 h × R$ 30,00 = 75,000000; máquina 1,75 h × R$ 12,00 = 21,000000; overhead 2,5 h × R$ 8,00 = 20,000000 (taxa vigente na data de trabalho); linhas a 6 casas metade-para-o-par; total = soma dos componentes; custo por peça `round6(total / peças boas)`.
- Pendências: apontamento sem taxa → `labor_rate_missing`/`machine_rate_missing` e componente/total `None`; saída sem valor → `material_without_cost`; sem taxa de overhead na data → `overhead_rate_missing`; os demais componentes continuam calculados.
- Zero peças boas → custo por peça `None`, variação `None`; ordem sem apontamentos → componentes `0`.
- Variação: padrão unitário (materiais 10,5; embalagem 0,5; mão de obra 7; máquina 3; overhead 4) × 95 peças; `real − padrão`; percentual a 2 casas; padrão 0 → percentual `None`; perdas com padrão 0.
- Entrega: 60 + 40 de 100 → segunda atinge o total; 60 + 41 → `OutputExceedsPlanned`; atingir o total com operação aberta → `OperationsNotCompleted`; quantidade 0 ou 1.000.001 → validação; motivo vazio/501 → validação.
- Motivos `production_output` e `production_output_reversal` recusados na rota manual de movimento.
- Aplicação com fakes: `owner`, `administrator`, `production_manager` executam; `auditor` só lê; sem `costing.read` → `Forbidden` no custo real/variação/relatórios de custo; relatório de produção só com `production.read`; ordem de verificação `422 → chave → 404 → 409`; repetição com a mesma chave devolve a entrega sem auditoria; chave com dados diferentes → `IdempotencyKeyReused`; declaração/encerramento repetido → sem gravação.

## 2. Migration e constraints

```bash
cargo test --locked --test migrations
```

Deve provar: a 0028 aplica sobre a 0027; campos de conclusão obrigatórios em `completed`/`closed` e gravados uma vez; `good_quantity ≤ quantity`; motivo obrigatório quando abaixo do planejado; campos de encerramento só em `completed → closed`; `production_outputs` recusa UPDATE (exceto o estorno uma vez) e DELETE, e FKs compostas recusam variante, ordem e movimento de outro tenant; motivos novos de movimento de variante aceitos e antigos continuam; snapshot de custo real único por ordem, imutável (UPDATE/DELETE recusados), `total = soma` e `is_complete = total IS NOT NULL`; ações/tipos de auditoria novos aceitos e os antigos continuam; remoção do tenant apaga tudo em cascata.

## 3. API e PostgreSQL

```bash
cargo test --locked --test production_api
cargo test --locked --test inventory_api
cargo test --locked --test architecture_boundaries
```

Deve provar:
- Entregas 60 + 40 numa ordem de 100 com padrão R$ 25,00 → duas entradas `production_output` de R$ 1.500,00 e R$ 1.000,00 no estoque da variante; ordem `completed`; terceira entrega → `409 order_not_in_progress`.
- Entregas simultâneas que estourariam o total → só as que cabem; 10 pedidos paralelos com a mesma chave → uma entrega e uma entrada.
- Estorno de entrega → saída `production_output_reversal`; segundo → `409 already_reversed`; saldo insuficiente → `409 insufficient_stock`.
- Declarar conclusão com 90 de 100 e motivo → `completed` com 90; sem motivo → `422`; ordem pausada → `409 order_not_in_progress`; operação aberta → `409 operations_not_completed`; zero peças com motivo → aceito.
- Encerrar → reservas remanescentes `released`, disponibilidade recomposta, snapshot com custo real e variação; repetido e concorrente → um snapshot; `in_progress`/`cancelled` → `409 invalid_transition`; nenhum movimento antigo alterado.
- `GET .../actual-cost` e `.../variance` provisórios antes e congelados depois do encerramento; mudar custo médio, taxa ou padrão depois não altera o snapshot; ordem `released` → `409 not_started`.
- Relatórios: custo por ordem e por variante (incompletas à parte), produção por dia; período > 366 dias → `422`; sem `costing.read` → `403`.
- Matriz cross-tenant: todas as rotas novas respondem `404` idêntico (ou listas vazias nos relatórios) para recursos de outra loja.
- Fluxo ponta a ponta numa loja nova: compra → recebimento → ficha aprovada → custo padrão → ordem → planejar → liberar → iniciar → consumo/perda/mão de obra/máquina/refugo → concluir operações → entregas → encerrar → custo real e variação iguais aos calculados à mão; estoque de material, de acabado e reservas conferidos.
- Respostas de Production sem custo; linhas de mão de obra só com `employee_id`.
- Motivos `production_output*` recusados na rota manual (`inventory_api`); Costing não cita tabelas `production_*` e Production não cita tabelas `costing_*`/`inventory_*` (`architecture_boundaries`).

## 4. Gates do CI

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
/tmp/fdc-openapi-venv/bin/python scripts/validate-openapi.py
```
