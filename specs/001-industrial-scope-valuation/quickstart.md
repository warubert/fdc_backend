# Quickstart: validar a valorização do estoque

Guia para provar o Ciclo 16 de ponta a ponta. Regras: [data-model.md](data-model.md). Rotas: [contracts/inventory-valuation.yaml](contracts/inventory-valuation.yaml).

## Pré-requisitos

- PostgreSQL local do `compose.yaml` em execução (`docker compose up -d postgres`).
- Base dedicada de teste `fdc_backend_test`, como no README. Nunca use a base principal.
- Venv do validador OpenAPI fora do repositório, como no README.

```bash
export TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test
export DATABASE_URL=$TEST_DATABASE_URL
```

## 1. Domínio (sem banco)

```bash
cargo test --locked --lib inventory::valuation
```

Deve provar: os cenários da US1 e da US2 com os números da spec (R$ 200,00 → R$ 920,00 a R$ 23,00/m; saída de 5 m = R$ 115,00), o caso R$ 100,00 ÷ 3 m (33,333333; 33,33; 66,67), a saída que zera levando o restante, a valorização automática do saldo sem custo (10 m + 30 m a R$ 24,00 = R$ 960,00) e a reavaliação (R$ 960,00 → R$ 880,00, custo médio 22,000000), além das recusas (reavaliação sem saldo, sem custo, com valor negativo ou sem motivo).

## 2. Migration e constraints

```bash
cargo test --locked --test migrations
```

Deve provar: a migration 0021 aplica sobre uma base com movimentos antigos sem alterá-los, e as constraints recusam valor sem custo médio, saldo zero com valor, escala acima do limite e referência a item de outro tenant.

## 3. API e PostgreSQL

```bash
cargo test --locked --test inventory_valuation_api
cargo test --locked --test procurement_api --test inventory_api
```

Deve provar:
1. Recebimento com frete e desconto: o valor de entrada é `round2(qty × unit_cost × total/subtotal)`, e o recebimento repetido não muda o valor.
2. Dois recebimentos e saídas concorrentes no mesmo material: saldo, valor e custo médio iguais ao resultado serial (SC-002).
3. Valorização manual do saldo existente: idempotente; a segunda valorização do mesmo item → `409`.
4. Usuário sem `inventory.costs.read` (ex.: `catalog_manager`) e usuário com custo mas sem `inventory.stock.read` (`procurement_manager`): `403` nas consultas de valorização; as respostas de saldo e movimento não têm nenhum campo de custo (SC-004).
5. Usuário de outro tenant: `404` idêntico ao de item inexistente (SC-005).
6. Requisições atuais de movimento e recebimento, sem `unit_cost`, continuam com o mesmo status e o mesmo corpo de resposta (SC-006).

## 4. Gates do CI (antes de push)

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
/tmp/fdc-openapi-venv/bin/python scripts/validate-openapi.py
```

## Resultado esperado

Todos os comandos passam. A soma dos `value_delta` do histórico de cada item (`GET .../valuation/entries`) é igual ao `stock_value` atual do item.
