# Tasks: Segurança, contrato e handoff da loja (Parte 2 — Ciclo 9)

**Input**: Design documents from `specs/010-storefront-hardening-handoff/`
**Prerequisites**: plan.md, spec.md, research.md, data-model.md, contracts/public-hardening.md, quickstart.md

**Tests**: obrigatórios (AGENTS.md, constituição III). Mudança de comportamento: teste escrito e visto falhar **antes**. Teste de evidência que já nasce passando: validado por mutação temporária (plan.md, Design Notes) e registrado em `decisoes-autonomas.md`. Testes só em `tests/`.

**Organization**: por user story da spec. US1, US2 e US3 são P1; US4 e US5, P2.

## Phase 1: Setup

- [X] T001 Conferir a branch `feat/parte-2-ciclo-9-seguranca-handoff`, criar a base `fdc_backend_p2c9_test` (quickstart.md) e rodar `cargo test --locked` como linha de base; registrar falhas preexistentes em `specs/010-storefront-hardening-handoff/decisoes-autonomas.md`
- [X] T002 Registrar em `Cargo.toml` os alvos `store_isolation_api`, `order_consistency_api` e `store_journey_api` e criar os três arquivos em `tests/integration/` com seus fixtures (duas lojas completas, equipe por papel, catálogo publicado, estoque, frete, cupom, consumidores, limpeza), no padrão de `tests/integration/checkout_api.rs`

---

## Phase 2: Foundational (bloqueia as stories)

- [X] T003 Escrever em `tests/integration/migrations.rs`: base vazia até 45; dados de catálogo, cliente, cupom e estoque gravados com 1..=36 preservados por 37..=45; segunda execução do migrador sem mudança; existência e colunas dos seis índices de data-model.md (FR-014)
- [X] T004 Criar `migrations/0045_storefront_hardening_indexes.sql` com os índices de data-model.md; fazer T003 passar
- [X] T005 [P] Escrever em `tests/unit/config.rs` os limites `STORE_READ_RATE_LIMIT_PER_MINUTE` (600) e `STORE_WRITE_RATE_LIMIT_PER_MINUTE` (120): padrão, vazio, inválido, acima do padrão só em `local` (research.md R2)
- [X] T006 Implementar os limites em `src/config.rs` e `src/bootstrap.rs`; ajustar `tests/unit/health.rs`, `.env.example` e o bloco `env` do job `tests` em `.github/workflows/ci.yml`; fazer T005 passar

**Checkpoint**: schema e configuração prontos.

---

## Phase 3: User Story 2 - Resistência a abuso (Priority: P1) 🎯 MVP

**Goal**: toda rota pública limitada, pedidos abertos com teto, vitrine coerente e vencidos removidos. **Independent Test**: `rate_limit_api`, `checkout_api` e `storefront_public_api`.

Vem antes da US1 porque muda respostas que a matriz de isolamento fixa.

- [X] T007 [P] [US2] Escrever em `tests/unit/presentation/rate_limit.rs` a tabela de classificação de contracts/public-hardening.md: cada cota própria, leitura e escrita gerais, `HEAD` como `GET`, `order_access` só com `X-Order-Token`, grafias alternativas, barra final, caminho inexistente sob o prefixo e rotas administrativas sem cota (FR-006, FR-007)
- [X] T008 [US2] Escrever em `tests/integration/rate_limit_api.rs`: 601ª leitura e 121ª escrita recusadas com `Retry-After`, somando rotas e lojas; cotas geral e próprias independentes entre si e por endereço; `HEAD` consumindo `order_access`; operação não executada quando recusada; `503` sem executar a operação com o contador indisponível ou sem endereço de conexão. `test_config` fixa também os dois limites novos nos padrões (FR-006 a FR-008, SC-002)
- [X] T009 [US2] Implementar a classificação pura e as cotas gerais em `src/presentation/rate_limit.rs`; elevar os dois limites na configuração das suítes por HTTP real em `tests/integration/` e garantir que toda chamada a rota pública informe o endereço de conexão (`into_make_service_with_connect_info` ou `ConnectInfo`); fazer T007 e T008 passar
- [X] T010 [P] [US2] Escrever em `tests/unit/sales/order.rs` a decisão do teto (4 permite, 5 recusa) e em `tests/unit/sales/checkout.rs` a tradução do erro e a repetição de um checkout concluído com o comprador já no teto (FR-011)
- [X] T011 [US2] Escrever em `tests/integration/checkout_api.rs`: 6º pedido do mesmo e-mail (maiúsculas diferentes) e da mesma conta com outro e-mail recusado com `409 open_order_limit_reached`, sem pedido, reserva, cupom, aviso nem chave gravada; liberado após cancelar, confirmar ou vencer; outra loja independente; 20 checkouts simultâneos deixam no máximo 5 (FR-011, SC-005a)
- [X] T012 [US2] Implementar o teto em `src/sales/order.rs`, `src/sales/checkout.rs`, `src/sales/infrastructure/orders.rs`, `src/order_transactions.rs` e `src/presentation/checkout.rs` (research.md R4); usar e-mails distintos nos testes existentes que passam do teto sem que ele seja o objeto; fazer T010 e T011 passar
- [X] T013 [P] [US2] Escrever em `tests/unit/storefront/application/catalog.rs` que o instante do `Clock` chega à porta de disponibilidade, e em `tests/integration/storefront_public_api.rs` que a variante toda reservada fica `unavailable`, sai de `available_only` e volta após cancelamento ou vencimento, sem quantidade na resposta (FR-011a)
- [X] T014 [US2] Implementar o desconto das reservas em `src/inventory/infrastructure.rs` e o instante em `src/storefront/application/catalog.rs` e `src/bootstrap.rs`; fazer T013 passar
- [X] T015 [US2] Escrever em `tests/integration/cart_api.rs`, `tests/integration/shipping_api.rs` e `tests/integration/consumer_account_api.rs` a limpeza de data-model.md: apaga vencidos além da carência, no máximo 20, só da própria loja; preserva válidos, vencidos na carência, registros travados, pedidos e a repetição do checkout; falha da limpeza não altera a resposta; na recuperação de acesso, a limpeza não distingue conta existente de inexistente, nem pela resposta nem por rodar só em um dos casos (FR-009, FR-011b)
- [X] T016 [US2] Implementar a limpeza em `src/sales/infrastructure.rs`, `src/shipping/infrastructure.rs` e `src/consumers/infrastructure.rs` (research.md R6); fazer T015 passar
- [X] T017 [US2] Escrever em `tests/integration/consumer_account_api.rs`, `tests/integration/cart_api.rs` e `tests/integration/checkout_api.rs` as comparações de corpo, status e cabeçalhos entre alvo existente e inexistente em login, recuperação, cupom e pedido que ainda não existirem; corrigir o que divergir no contexto dono (FR-009, FR-015)

**Checkpoint**: limites e regras novas ativos em todas as rotas públicas.

---

## Phase 4: User Story 1 - Isolamento (Priority: P1)

**Goal**: evidência única e completa. **Independent Test**: `cargo test --locked --test store_isolation_api`.

- [X] T018 [US1] Escrever em `tests/integration/store_isolation_api.rs` a tabela da matriz com todas as rotas da Parte 2 e a verificação de completude contra as rotas de `src/presentation/` (`public_storefront.rs`, `public_storefront/`, `storefront/`, `consumer_account.rs`, `cart.rs`, `checkout.rs`, `shipping.rs`, `orders_admin.rs`, `notifications.rs`, `promotions.rs`); ver a completude falhar com a tabela incompleta (FR-001, FR-004)
- [X] T019 [US1] Executar na matriz, por rota: identificador da loja B × inexistente com mesmo status e corpo, sem credencial, credencial inválida e do outro tipo de identidade, com o conteúdo da loja B igual antes e depois (FR-001, FR-002, SC-001)
- [X] T020 [US1] Cobrir na matriz listagens, catálogo, avisos e indicadores só com dados próprios, `tenant_id` forjado em corpo, consulta e cabeçalho ignorado, identificador malformado sem `5xx`, loja desativada como inexistente e chave de idempotência igual em duas lojas (FR-003, edge cases)
- [X] T021 [US1] Cobrir na matriz cada rota administrativa da Parte 2 com um papel sem a permissão, esperando `403` sem efeito (FR-005)
- [X] T022 [US1] Validar a matriz por mutação temporária em ao menos um ponto de cada contexto (conteúdo, vitrine, conta, carrinho, frete, pedido, indicadores), desfazer e registrar em `decisoes-autonomas.md`; corrigir com teste qualquer vazamento encontrado (FR-015)

---

## Phase 5: User Story 3 - Consistência (Priority: P1)

**Goal**: tudo ou nada, e repetição segura. **Independent Test**: `cargo test --locked --test order_consistency_api`.

- [X] T023 [US3] Criar em `tests/integration/order_consistency_api.rs` o banco dedicado e os gatilhos de teste de research.md R7 (registro de etapas, falha planejada, falha no commit) e o resumo do conteúdo das tabelas de negócio
- [X] T024 [US3] Escrever a falha em cada etapa descoberta do checkout (convidado, e consumidor com cupom, altura e pedido vencido a expirar): nada parcial, `503`, e a repetição com a mesma chave cria um pedido. Incluir a falha seguida de vencimento do prazo antes da repetição, com relógio controlado: a repetição recalcula o prazo e não ressuscita nada (FR-012, edge case do prazo, SC-003)
- [X] T025 [US3] Escrever o mesmo para cancelamento pelo consumidor e pela loja, confirmação, expiração, expedição e evento de rastreio (FR-012, SC-003)
- [X] T026 [US3] Escrever a repetição após resposta perdida de cada operação, com um único movimento, uso de cupom, evento e aviso (FR-013)
- [X] T027 [US3] Escrever a carga simultânea mista (checkouts, cancelamentos, confirmações, expedições e ajuste de estoque sobre as mesmas variantes) e conferir as igualdades de coerência de plan.md (FR-013)
- [X] T028 [US3] Validar por mutação temporária ao menos uma gravação de cada operação fora da transação, desfazer e registrar em `decisoes-autonomas.md`; corrigir no contexto dono qualquer defeito encontrado, com teste (FR-015)

---

## Phase 6: User Story 4 - Contratos (Priority: P2)

**Goal**: contratos completos e verificados. **Independent Test**: `python scripts/validate-openapi.py` e `python -m unittest discover -s tests/scripts`.

- [X] T029 [P] [US4] Escrever em `tests/scripts/test_validate_openapi.py`, com arquivos temporários, as quatro recusas de contracts/public-hardening.md e o caso válido, inclusive rotas com vários métodos e em várias linhas (FR-016, FR-017)
- [X] T030 [US4] Implementar as verificações em `scripts/validate-openapi.py` (research.md R9), fazer T029 passar e acrescentar a execução do `unittest` ao job "OpenAPI contracts" de `.github/workflows/ci.yml`. O validador sobre `docs/` fica vermelho até T034, e isso é esperado
- [X] T031 [US4] Completar `docs/openapi-public-storefront.yaml`: exemplos, `429` e cota de cada operação, `409 open_order_limit_reached`, disponibilidade com reservas, idempotência, cabeçalhos e cache (FR-017, FR-018)
- [X] T032 [P] [US4] Completar exemplos, erros, idempotência e cache em `docs/openapi-admin-storefront.yaml` (FR-017, FR-018)
- [X] T033 [P] [US4] Completar exemplos, erros, idempotência e cache em `docs/openapi-admin-orders.yaml`, `docs/openapi-admin-shipping.yaml`, `docs/openapi-admin-promotions.yaml` e `docs/openapi-admin-notifications.yaml` (FR-017, FR-018)
- [X] T034 [US4] Corrigir exemplos inválidos ou divergências que o validador apontar nos demais `docs/openapi-*.yaml`; validador sem falhas (FR-016, SC-004)
- [X] T035 [US4] Escrever em `tests/integration/rate_limit_api.rs` a pré-verificação entre origens com todos os cabeçalhos de contracts/public-hardening.md, inclusive `X-Order-Token`, e a exposição de `Retry-After`; vê-la falhar e liberar o cabeçalho em `src/health.rs` (FR-019)

---

## Phase 7: User Story 5 - Jornada e saída (Priority: P2)

**Goal**: venda completa e relatório. **Independent Test**: `cargo test --locked --test store_journey_api`.

- [X] T036 [US5] Escrever em `tests/integration/store_journey_api.rs` a jornada de FR-020 só por HTTP (dados iniciais: só loja e equipe), como convidado e como consumidor com conta, com as cotas padrão e sem nenhum `429`: informações, página, coleção e homepage publicadas; produto, variante, preço, estoque e publicação; frete; cupom; descoberta, carrinho, cotação, checkout; aviso, confirmação, expedição, entrega e indicadores conferidos (SC-002, SC-005)
- [X] T037 [US5] Conferir na jornada, em todas as respostas públicas, a ausência de custo, margem, fornecedor, saldo e rascunho, `payment_status = pending` ao final, e os logs sem dados pessoais nem credenciais (FR-021)
- [X] T038 [P] [US5] Escrever `docs/decisions/ADR-036-protecao-da-loja-publica-e-saida-da-parte-2.md` com limites, teto, vitrine, limpeza, riscos aceitos e o que cabe à borda; marcar nos ADRs 012, 020, 029, 030, 031, 032, 033 e 034 o que ele altera ou resolve (FR-010)
- [X] T039 [US5] Escrever `docs/saida-parte-2-loja.md` conforme FR-022, com cada critério de saída de `docs/backend_parte_2_loja.md` ligado ao teste que o prova (SC-006)

---

## Phase 8: Polish & Cross-Cutting

- [X] T040 [P] Atualizar `docs/arquitetura_plano.md` (referência ao ADR-036) e `README.md` (variáveis novas, comandos dos alvos novos e do `unittest`)
- [X] T041 Conferir que o diff não inclui pagamento, gateway simulado, envio externo, tela, dependência nova nem segredo (FR-023)
- [X] T042 Rodar todos os comandos de `.github/workflows/ci.yml`, inclusive os testes opt-in; preencher os resultados reais em `docs/saida-parte-2-loja.md`; só então marcar `[x]` P2-41 a P2-45 em `docs/backend_parte_2_loja.md`

---

## Dependencies & Execution Order

- Setup → Foundational → US2 → US1. A US2 vem antes porque altera respostas públicas que a matriz fixa.
- US3 depende da US2 (o teto entra na transação do checkout). US4 depende da US2 (novos erros e cotas).
- US5 depende de todas. Polish encerra.
- Dentro de cada story, o teste vem antes da implementação que o faz passar.

## Parallel Example: User Story 2

```text
T007 tests/unit/presentation/rate_limit.rs
T010 tests/unit/sales/order.rs, tests/unit/sales/checkout.rs
T013 tests/unit/storefront/application/catalog.rs
```

## Implementation Strategy

MVP: Setup, Foundational e US2 (mudanças de comportamento). Depois US1 e US3 dão a evidência de segurança e consistência; US4 e US5 fecham contratos e handoff.

## Phase 9: Convergence

- [X] T043 Completar `docs/saida-parte-2-loja.md` com o mapa da matriz de isolamento, a tabela de limites, dados pessoais e logs, e os pré-requisitos da Parte 3 per FR-022 (partial)
