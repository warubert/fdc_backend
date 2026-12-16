# Quickstart: validar o custo estimado e o custo padrão

Guia para provar o Ciclo 19 de ponta a ponta. Regras: [data-model.md](data-model.md) e [research.md](research.md). Rotas: [contracts/costing.yaml](contracts/costing.yaml) (publicado em `docs/openapi-admin-costing.yaml`).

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
cargo test --locked --lib costing
cargo test --locked --lib identity
```

Deve provar:
- Item: 1,25 m com 5% de perda e custo médio 20,000000 → necessidade bruta 1,3125 e custo 26,250000; arredondamento metade-para-o-par em 6 casas (ex.: 0,0000005 → 0,000000; 0,0000015 → 0,000002).
- Operação: 12 min/un com taxa de MO 30,000000/h → 6,000000; máquina 6,000000/h → 1,200000; preparação nunca entra; 7 min a 10,000000/h → 1,166667 (multiplica antes de dividir).
- Overhead: 30 min/un totais com taxa 12,000000/h → 6,000000; taxa zero → 0 sem pendência.
- Pendências: material sem custo, centro/máquina sem taxa, sem taxa de overhead → `incomplete`, linha e totais afetados `None`, demais totais presentes; operação com tempo por unidade zero não gera pendência de taxa.
- Sem versão vigente → `no_current_specification`.
- Margem: preço 79,90 e custo 39,950000 → 39,95 e 50,00%; preço zero → percentual `None`; sem preço → ambos `None`; custo maior que preço → negativos.
- Vigência do overhead: início ≤ último não cancelado → `RateNotAfterLatest`; anterior a hoje com taxa existente → `RateBeforeToday`; primeira taxa no passado aceita; cancelar vigente/passada → `RateAlreadyEffective`.
- Aplicação com fakes: `owner`, `administrator`, `production_manager` leem e alteram; `auditor` só lê; `inventory_manager`, `procurement_manager`, `catalog_manager`, `materials_manager`, `customer_manager` → `Forbidden`; fixação recusada para incompleta, sem versão e variante arquivada; idempotência da fixação e da taxa.
- Matriz de Identity: `costing.read` e `costing.manage` nos papéis do clarify.

## 2. Migration e constraints

```bash
cargo test --locked --test migrations
```

Deve provar: a migration 0025 aplica sobre a base existente; recusa segunda taxa de overhead não cancelada com o mesmo início; recusa alterar valor/data de taxa e desfazer cancelamento; recusa `UPDATE`/`DELETE` de snapshot e de suas linhas e `DELETE` direto do cabeçalho de custo; recusa FK de snapshot para variante, versão, material, centro, máquina ou taxa de outro tenant; recusa cabeçalho apontando para snapshot de outra variante; recusa `total_cost` diferente da soma dos componentes; a remoção do tenant inteiro apaga tudo em cascata; aceita as novas ações e tipos de auditoria e continua aceitando os antigos.

## 3. API e PostgreSQL

```bash
cargo test --locked --test costing_api
cargo test --locked --test architecture_boundaries
```

Deve provar:
1. Fluxo completo com `production_manager` (US2, SC-001): variante com versão vigente de 10 itens (um `packaging`) e 5 operações (uma com máquina e preparação), materiais valorizados por entrada com custo, taxas de MO/máquina vigentes e taxa de overhead; `GET .../cost` confere cada linha, cada total e o total contra o cálculo manual em 6 casas; preparação não entra.
2. Incompleta (US2, SC-002): material sem custo e centro sem taxa → `status: incomplete`, pendências listadas, totais afetados `null`; fixar → `409 incomplete_estimate` e nada gravado.
3. Sem versão vigente → `estimate.status: no_current_specification`; fixar → `409 no_current_specification`.
4. Padrão (US4, SC-003): fixar → `201` e vira `current_standard_cost`; registrar nova entrada de material com outro custo, nova taxa de overhead futura/vigente e aprovar nova versão; o snapshot (`GET /standard-costs/{id}`) continua idêntico e `specification_version_is_current` passa a `false`; fixar de novo cria o segundo, o primeiro sai de vigente e o histórico lista os dois do mais recente ao mais antigo.
5. Idempotência: mesma `Idempotency-Key` e mesma variante → `201` com o mesmo `id` e um único evento de auditoria; mesma chave em outra variante → `409 idempotency_key_reused`; overhead com mesma chave e dados diferentes → `409 idempotency_key_reused`.
6. Concorrência (SC-004): várias fixações simultâneas da mesma variante com chaves diferentes → todas `201`, um vigente, histórico coerente; várias inclusões simultâneas de taxa de overhead com o mesmo início → uma criada, demais `409 rate_not_after_latest`; nenhuma `500`.
7. Variante arquivada → fixar `409 archived_variant`; leituras continuam `200`.
8. Overhead (US3): primeira taxa no passado aceita; `effective` sem data usa hoje; `rate: null` sem taxa; taxa futura cancelável, vigente → `409 rate_already_effective`; cancelar de novo → `200` igual sem novo evento.
9. Resumo por produto (US5, SC-006): produto com variantes completa, incompleta e sem ficha, com preços; menor/maior, margens, contadores e `truncated: false`; variante sem preço → margens `null`.
10. Permissões (SC-005): `auditor` → `200` nas leituras e `403` nas escritas; `inventory_manager` (tem `inventory.costs.read`) → `403` em todas as rotas de Costing; respostas existentes de Catalog, Pricing, Inventory, Resources e Engineering não mudam.
11. Matriz entre tenants (SC-005): todas as rotas com variante, produto, padrão ou taxa de outro tenant → `404` idêntico ao de ID inexistente; nada é alterado.
12. Arquitetura: domínio `src/costing.rs` sem `sqlx`/`axum`/`async fn`; infraestrutura do Costing não cita tabelas de outros contextos e usa os adapters `*_on_connection`; rotas de custo só sob `/api/v1/admin/costing`.

## 4. Gates do CI (antes de push)

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
```

Resultado esperado: todos passam; `docs/openapi-admin-costing.yaml` validado.
