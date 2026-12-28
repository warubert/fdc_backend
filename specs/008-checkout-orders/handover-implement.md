# Handover — Implementação da Parte 2, Ciclo 7 (checkout e pedidos sem pagamento integrado)

Você é o agente de implementação deste ciclo. Você **não vê** a conversa que gerou estes artefatos; tudo o que precisa está aqui e nos arquivos citados. Você é dono de toda a implementação: roda o implement, valida, roda o converge e repete até convergir.

## Objetivo

Implementar P2-31 a P2-35 do `docs/backend_parte_2_loja.md` no contexto `sales`: ADR-034 com os estados de pedido, pagamento e reserva, expiração de 72 h, cancelamento, repetição, itens/totais, "sem foto no pedido" e altura do cliente; checkout público (`POST /checkout`) para convidado (`X-Cart-Token`) e consumidor autenticado (bearer), com `Idempotency-Key`, tudo recalculado no servidor e a cotação revalidada; pedido com vários itens e snapshots; reserva de estoque por item, uso de cupom, consumo do carrinho e altura no perfil numa única transação curta; consulta (`GET /orders`, `GET /orders/{id}`) e cancelamento (`POST /orders/{id}/cancel`) por sessão ou `X-Order-Token`. Resultado esperado: todas as tarefas de `tasks.md` marcadas `[X]`, gates do CI passando, ADR-034 e OpenAPI (pública, Admin de catálogo e de promoções) atualizados, sem nenhuma chamada de pagamento.

## Localização

- Raiz do repositório: `/home/will/projetos/fdc/fdc_backend`
- Branch atual: `feat/parte-2-ciclo-7-checkout` (criada a partir de `origin/main`, sem upstream). Não troque de branch.
- `FEATURE_DIR`: `specs/008-checkout-orders/`
- `specs/008-checkout-orders/spec.md` (inclui a seção Clarifications)
- `specs/008-checkout-orders/plan.md` (Design Notes com o fluxo exato do checkout)
- `specs/008-checkout-orders/tasks.md` (T001–T038)
- `specs/008-checkout-orders/research.md` (R1–R14)
- `specs/008-checkout-orders/data-model.md`
- `specs/008-checkout-orders/contracts/checkout-orders-api.md`
- `specs/008-checkout-orders/quickstart.md`
- `specs/008-checkout-orders/decisoes-autonomas.md` (D1–D12; acrescente as suas a partir de D13)

## Comandos speckit

Leia cada arquivo **inteiro** e siga-o à risca (onde ele pedir confirmação ao usuário, aplique a seção Autonomia abaixo):

- implement: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-implement/SKILL.md`
- converge: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-converge/SKILL.md`

Scripts ficam em `.specify/scripts/bash/`. `.specify/feature.json` já aponta para `specs/008-checkout-orders`. Não há `.specify/extensions.yml` (sem hooks).

## Fluxo obrigatório

1. Rode o `implement`: execute as tarefas de `tasks.md` em ordem e marque-as `[X]` ao concluir.
2. Rode os testes e gates do projeto e corrija o que falhar.
3. Rode o `converge`.
4. Se o converge anexou tarefas ou algum gate falhou, volte ao passo 1 (implement sobre as tarefas pendentes). Registre uma linha por rodada no relatório: `Converge rodada N: X tarefas anexadas`.
5. Termine quando o converge reportar **Converged** e todos os gates passarem na mesma rodada, ou ao atingir o limite do passo 6.
6. No máximo 4 rodadas de converge. Se o converge anexar tarefas equivalentes às da rodada anterior por 2 rodadas seguidas, ou se o limite for atingido, escolha uma resolução definitiva, registre-a e encerre com o relatório indicando o que ficou pendente.

## Autonomia

Não pergunte nada ao usuário nem pare para pedir decisão. Decida pela opção mais conservadora e coerente com a documentação, a constituição, os ADRs, o spec e as decisões existentes, e registre cada decisão em `specs/008-checkout-orders/decisoes-autonomas.md` (fase, contexto, opções, escolha, justificativa). Só encerre sem convergir diante de um bloqueio externo impossível de contornar (serviço indisponível, credencial ausente, ferramenta que não pode ser instalada). Nesse caso, faça tudo o que for possível e descreva o bloqueio no relatório.

## Regras do projeto que não podem ser violadas

Fontes: `AGENTS.md` (e `CLAUDE.md`, que aponta para ele), `.specify/memory/constitution.md`, `docs/arquitetura_plano.md` (§5.8 Inventory, §5.15 Sales, §7.1 snapshots, §7.3 concorrência/idempotência), ADRs `docs/decisions/ADR-016` (códigos de erro refinados), `ADR-027` (modelo do pedido e do catálogo), `ADR-031` (consumidor), `ADR-032` (carrinho e cupons), `ADR-033` (frete), `ADR-015`/`ADR-020` (limitador por endereço). Resumo:

- **TDD Red-Green-Refactor**: para cada tarefa de implementação, escreva/adapte primeiro o teste, rode-o e confirme que **falha pelo motivo esperado**, depois implemente o mínimo, rode de novo e refatore. Não implemente antes de ver a falha.
- **Organização dos testes**: todo teste em `tests/`. Unitários em `tests/unit/` espelhando `src/` (ex.: `tests/unit/sales/order.rs`, `tests/unit/sales/checkout.rs`), ligados por `#[cfg(test)] #[path = "..."] mod tests;` no fonte (sem corpo de teste em `src/`). Integração em `tests/integration/`, com alvo `[[test]]` registrado no `Cargo.toml` (`checkout_api`). Sem cópias duplicadas.
- **Arquitetura**: domínio do pedido (`src/sales/order.rs`) sem Axum/SQLx/HTTP/DTO; regras no domínio/caso de uso; handlers finos. `sales` não usa SQL em tabelas de outros contextos nem importa `inventory::infrastructure`, `promotions::infrastructure`, `consumers::infrastructure`, `catalog::infrastructure`, `identity::*` (teste `sales_reaches_other_contexts_only_through_ports`) e não contém `shipping_` (teste do Ciclo 6). A transação multi-contexto usa a porta `OrderTransactions` de Sales, implementada em `src/order_transactions.rs` **sem SQL próprio**, chamando funções `*_on_connection` de cada contexto dono (padrão de `consumers/infrastructure.rs` → `customers::infrastructure::create_customer_for_consumer_on_connection`). Revalidação de frete pela porta `CheckoutShipping` implementada em `src/shipping/infrastructure.rs`; perfil/endereço pela porta `CheckoutAddressBook` implementada em `src/consumers/infrastructure.rs`. Sem `GenericRepository`/Unit of Work genérico; não exponha `sqlx::Transaction` a domínio/casos de uso.
- **Rust**: sem `unwrap`/`expect`/`panic!` em caminhos de entrada, banco ou rede; erros tipados; dinheiro em `rust_decimal::Decimal` (nunca float), BRL explícito, duas casas, arredondamento de research R14; **nenhuma dependência nova**; não atualizar dependências/toolchain.
- **Multi-tenancy e integridade**: toda tabela com `tenant_id`; tenant só pelo slug; FKs compostas `(tenant_id, …)`; índices com `tenant_id`; transações curtas, **sem rede/storage dentro delas** (a revalidação do frete acontece antes); concorrência de reserva por `FOR UPDATE` ordenado nas linhas de `inventory_stock_balances`; carrinho travado na transação; cancelamento/expiração por `UPDATE` condicional; o instante de comparação (expiração, disponibilidade) vem do `Clock` da aplicação, passado como parâmetro ao SQL.
- **Segurança**: preço/desconto/frete/total do cliente ignorados; `404` indistinguível para pedido/endereço/cotação de outra conta/loja ou credencial inválida; com `Authorization` presente, sessão inválida é `401` sem cair para convidado; token do pedido de 256 bits, só o hash no banco, nunca em URL/log/erro; respostas `Cache-Control: no-store`; corpo do checkout ≤ 16 KiB; cotas `checkout` e `order_access`; logs sem token, bearer, e-mail, telefone, nome ou endereço (CEP só prefixo de 5 dígitos).
- **Erros**: formato do ADR-016 (`ApiError::refined`, código e mensagem estáticos, sem detalhes dinâmicos). Novos códigos: `idempotency_key_conflict`, `items_unavailable`, `shipping_quote_changed`, `checkout_total_changed`, `cart_changed`, `order_not_cancellable` (409), `cart_not_ready`, `shipping_method_unavailable` (422); reutiliza `coupon_not_applicable`, `shipping_not_available`.
- **Contratos**: `/api/v1`; atualizar `docs/openapi-public-storefront.yaml` (checkout, pedidos, `height_cm` na conta, `requires_height` no catálogo e no carrinho), `docs/openapi-admin-catalog.yaml` (`requires_height`), `docs/openapi-admin-promotions.yaml` (`redemption_count` só usos não devolvidos); DTOs distintos do domínio.
- **Testes de integração** com PostgreSQL real em base dedicada (`TEST_DATABASE_URL`, ver README), dados com identificadores exclusivos e limpeza; nunca a base principal; nada desativado silenciosamente; nenhum serviço externo. Expiração testada com serviços montados com `ControlledClock` (padrão de `tests/integration/shipping_api.rs`). Captura de logs no padrão de `tests/integration/cart_api.rs`.
- **Escopo**: só P2-31..P2-35. Nada de API Admin de pedidos, transições do lojista, expedição/rastreio, outbox/inbox, worker, indicadores (Ciclo 8), baixa física do estoque, pagamento/SDK/endpoint simulado de gateway, e-mail ao consumidor (Parte 3), frontend.

## Decisões do clarify (do usuário)

1. **Expiração**: pedido aguardando pagamento expira **72 h** depois da criação: pedido `expired`, pagamento `cancelled`, reserva deixa de contar no disponível no instante do prazo, uso do cupom devolvido.
2. **Foto**: o pedido **não guarda foto**; a tela usa a foto atual do catálogo, quando existir.
3. **Altura**: **obrigatória em cada item** cujo produto exige altura; o produto tem a marca `requires_height`, **ligada por padrão** (inclusive produtos existentes), que o lojista desliga para itens que não precisam.
4. **Convidado**: o checkout de convidado **não cria cliente** no CRM; o pedido guarda só a cópia do contato e do endereço.
5. **Formato da altura**: centímetros inteiros **50–250**; a altura do consumidor autenticado **fica salva no perfil** para sugerir na próxima compra.

## Restrições surgidas no plano e no analyze

Ver `decisoes-autonomas.md` D2–D12 e `research.md`. Principais: Unit of Work específico em `src/order_transactions.rs` sem SQL (D2); erros estáticos, o consumidor relê o carrinho/recota (D3); expiração lazy com materialização idempotente por pedido (leitura/cancelamento) e em lote ≤ 100 no início da transação do checkout, antes do resgate do cupom (D4); repetição idempotente do convidado exige o mesmo `X-Cart-Token` e **gera um novo `order_access_token`** substituindo o hash (D5); impressão da requisição sem o conteúdo do carrinho (D6); FK do item para a variante com `ON DELETE SET NULL (product_id, variant_id)` (D7); número sequencial por loja via `sales_order_counters` (D8); altura salva no perfil = a do primeiro item que exige altura; `PUT /account/profile` com `height_cm` opcional (ausente mantém, `null` remove); API Admin do CRM não expõe a altura (D9); `requires_height` ausente no `PUT` de produto vale `true` (D10); cancelamento e expiração devolvem o uso do cupom (`promotions_coupon_redemptions.released_at`; contagens ignoram devolvidos) (D11); convidado só acessa o detalhe/cancelamento por token, sem lista (D12). Chave do resgate: `order-<uuid sem hífens>`. Migration `0043_sales_orders_reservations.sql`. ADR-034 novo (altera ADR-027, ADR-031 e ADR-032 nos pontos citados).

## Validação obrigatória

Primeiro os testes focados (quickstart.md), depois os gates do `.github/workflows/ci.yml`:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
```

- PostgreSQL local: `docker compose up -d postgres`; `TEST_DATABASE_URL` conforme README.
- `cargo audit` ausente: `cargo install cargo-audit --version 0.23.0 --locked`.
- OpenAPI: dependências de `scripts/requirements-openapi.txt` em virtualenv **fora** do repositório (ver README).
- O CI também roda testes `--ignored` com SeaweedFS/MailCatcher; rode-os se os serviços locais estiverem disponíveis. Se um teste de foto falhar com `503` (SeaweedFS sem volumes), a causa conhecida são buckets de teste órfãos no SeaweedFS local esgotando volumes; limpe apenas buckets de teste órfãos, nunca dados preexistentes que não sejam de teste, e registre a ação.
- Testes não relacionados que falharem também na linha de base (T001) devem ser registrados como preexistentes.

## Limites

- Não sair do escopo do spec/`tasks.md`.
- Não fazer commit, push nem criar/trocar branch.
- Não remover, ignorar nem enfraquecer testes existentes (adaptá-los a mudanças de contrato documentadas, como a porta de suficiência com instante, é permitido).
- Não alterar a constituição.
- Só marcar `[x]` em `docs/backend_parte_2_loja.md` depois que o aceite e os gates passarem.

## Formato do relatório final

1. Número de rodadas de implement/converge e uma linha por rodada (`Converge rodada N: X tarefas anexadas`).
2. Tarefas concluídas (IDs).
3. Tarefas pendentes e o motivo.
4. Arquivos alterados/criados.
5. Migrations.
6. Cada comando de validação executado na última rodada, com o resultado real (passou/falhou, contagem de testes quando houver).
7. Decisões que você registrou em `decisoes-autonomas.md` (IDs e resumo).
8. Bloqueios externos.
