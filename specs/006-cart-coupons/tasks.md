# Tasks: Carrinho, promoções e cupons (Parte 2 — Ciclo 5)

**Input**: Design documents from `specs/006-cart-coupons/`
**Prerequisites**: plan.md, spec.md, research.md, data-model.md, contracts/cart-api.md, quickstart.md

**Tests**: obrigatórios. O projeto exige TDD (AGENTS.md, constituição III): cada tarefa de teste é escrita e executada **antes** da implementação correspondente e precisa falhar pelo motivo esperado. Testes ficam em `tests/` (unitários em `tests/unit/` via `#[cfg(test)] #[path = "..."] mod tests;` no fonte; integração em `tests/integration/`, com alvo registrado em `Cargo.toml`).

**Organization**: por user story (spec.md). US1 é pré-requisito de US2, US3 e US5; US4 depende só da fundação; US3 usa a regra de aplicabilidade criada na fundação.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: pode rodar em paralelo (arquivos diferentes, sem dependência pendente)
- **[Story]**: US1…US5 da spec

---

## Phase 1: Setup

- [X] T001 Conferir o estado: branch `feat/parte-2-ciclo-5-carrinho-cupons`, árvore limpa exceto `specs/006-cart-coupons/` e `.specify/feature.json`, PostgreSQL local acessível (`docker compose up -d postgres`); rodar `cargo test --locked --test promotions_notifications_api --test consumer_account_api --test migrations --test architecture_boundaries` como linha de base e, se algo falhar antes de qualquer mudança, registrar em `specs/006-cart-coupons/decisoes-autonomas.md`
- [X] T002 Registrar em `Cargo.toml` os alvos `[[test]]` `cart_api` (`tests/integration/cart_api.rs`) e `coupon_redemption` (`tests/integration/coupon_redemption.rs`), criando os arquivos com o helper de setup usado pelos testes existentes (ex.: `tests/integration/consumer_account_api.rs`), sem testes ainda

---

## Phase 2: Foundational (bloqueia todas as stories)

### Schema (data-model.md)

- [X] T003 Escrever testes de migration (falham antes) em `tests/integration/migrations.rs`: `sales_carts.token_hash` exige 32 bytes e é único (data-model.md `sales_carts.token_hash`); FK composta de `sales_carts.consumer_account_id` recusa conta de outro tenant e apagar a conta apaga o carrinho; índice `sales_carts_one_active_per_account` recusa dois carrinhos ativos da mesma conta e aceita um mesclado; `sales_carts.coupon_code` recusa código não normalizado ou > 64; `sales_carts.merged_into_cart_id` recusa o próprio ID e `sales_carts.merged_at` acompanha `merged_into_cart_id`; carrinho mesclado não pode ter conta; `sales_carts.expires_at` posterior a `created_at`; `sales_cart_items.variant_id` com FK `(tenant_id, product_id, variant_id)` recusa variante de outro produto e de outro tenant; `sales_cart_items.quantity` recusa 0 e 100; PK recusa a mesma variante duas vezes no carrinho; apagar o carrinho apaga as linhas; `promotions_coupon_redemptions.idempotency_key` recusa formato inválido e é única por tenant (repetível em outro tenant); `promotions_coupon_redemptions.coupon_id` e `promotions_coupon_redemptions.customer_id` recusam IDs de outro tenant; `promotions_coupon_redemptions.discount_amount` recusa negativo e maior que `promotions_coupon_redemptions.subtotal_amount`; `promotions_coupon_redemptions.currency` só `BRL`; `promotions_coupon_redemptions.discount_type` só `percentage`/`fixed_brl` e `promotions_coupon_redemptions.discount_value` recusa 0 e percentual > 100
- [X] T004 Criar `migrations/0041_sales_carts_coupon_redemptions.sql` conforme data-model.md, com `sales_carts.id`, `sales_carts.tenant_id`, `sales_carts.token_hash`, `sales_carts.consumer_account_id`, `sales_carts.coupon_code`, `sales_carts.merged_into_cart_id`, `sales_carts.merged_at`, `sales_carts.created_at`, `sales_carts.last_activity_at`, `sales_carts.expires_at` e o índice `sales_carts_one_active_per_account`; `sales_cart_items.tenant_id`, `sales_cart_items.cart_id`, `sales_cart_items.product_id`, `sales_cart_items.variant_id`, `sales_cart_items.quantity`, `sales_cart_items.added_at`; `promotions_coupon_redemptions.id`, `promotions_coupon_redemptions.tenant_id`, `promotions_coupon_redemptions.coupon_id`, `promotions_coupon_redemptions.coupon_code`, `promotions_coupon_redemptions.customer_id`, `promotions_coupon_redemptions.idempotency_key`, `promotions_coupon_redemptions.subtotal_amount`, `promotions_coupon_redemptions.discount_amount`, `promotions_coupon_redemptions.discount_type`, `promotions_coupon_redemptions.discount_value`, `promotions_coupon_redemptions.currency`, `promotions_coupon_redemptions.redeemed_at` e os índices de contagem; confirmar `UNIQUE (tenant_id, id)` em `customers` (adicionar se faltar); fazer T003 passar

### Domínio de Promotions (research R6, R7, R8)

- [X] T005 [P] Escrever testes de domínio (falham antes) em `tests/unit/promotions.rs`: `normalize_code` apara, põe em maiúsculas e recusa vazio, > 64 e caracteres fora de `[A-Z0-9_-]` (mesma regra de `Coupon::new`, que continua passando nos testes existentes); `CouponDiscount::amount_for` — 10% de 119.80 = 11.98, 15% de 0.10 = 0.02 (half-up de 0.015), 33.33% de 100.00 = 33.33, 100% = subtotal, fixo 50.00 sobre 30.00 = 30.00, subtotal 0 = 0.00, sempre duas casas; `Coupon::applicability` — `draft`/`inactive`/`archived` → `Status`; `now < starts_at` → `NotStarted`, `now == starts_at` aplicável; `now == expires_at` → `Expired`; `total_uses == usage_limit` → `UsageLimitReached`; com `per_customer_limit` e sem cliente → `RequiresCustomer`; `customer_uses == per_customer_limit` → `CustomerLimitReached`; `RedemptionKey` aceita 1–128 `[A-Za-z0-9_-]` e recusa o resto (data-model.md `promotions_coupon_redemptions.idempotency_key`)
- [X] T006 Implementar em `src/promotions.rs`: `normalize_code` (usada por `Coupon::new`), `CouponDiscount::amount_for` (half-up `MidpointAwayFromZero`, limitado ao subtotal), `NotApplicableReason`, `Coupon::applicability(now_unix, total_uses, customer_uses: Option<u32>)`, `RedemptionKey`; sem SQLx/Axum; fazer T005 passar e rodar `cargo test --locked --lib promotions`

### Domínio de Sales (research R7, R10, R11)

- [X] T007 [P] Escrever testes de domínio (falham antes) em `tests/unit/sales.rs`: `CartToken::parse` aceita 64 hex (normaliza maiúsculas), recusa 63/65 e não-hex, `Debug` não mostra o valor; `Quantity` aceita 1–99 e recusa 0 e 100, `checked_add` recusa soma > 99 (data-model.md `sales_cart_items.quantity`); `allocate_discount` — soma exata das parcelas para casos aleatórios determinísticos (propriedade em laço com várias combinações), maior resto recebe o centavo, empate pela ordem de inclusão, desconto 0 → tudo 0; `price_cart` — só linhas `Purchasable` entram no subtotal, linha `NotPurchasable` sem preço, `Unavailable` com preço mas fora do subtotal, total = subtotal − desconto ≥ 0, `ready_for_checkout` falso com carrinho vazio, com qualquer linha não comprável ou com disponibilidade degradada; `merge_lines` — soma por variante limitada a 99 (reporta `capped`), linhas novas até 50 na ordem de inclusão do convidado (reporta `dropped`), sem duplicar variante
- [X] T008 Criar `src/sales.rs` (registrar `pub mod sales;` em `src/lib.rs`, `#[path = "../tests/unit/sales.rs"]`): `CartToken`, `Quantity` (`MAX_LINE_QUANTITY = 99`), `MAX_CART_LINES = 50`, `CART_TTL_DAYS = 30`, `CartLine`, `LineState`, `PricedLine`, `CouponState`, `CartSummary`, `price_cart`, `allocate_discount`, `merge_lines`, `SalesError`; dinheiro em `Decimal` com duas casas e moeda BRL; sem SQLx/Axum; fazer T007 passar

### Portas e leitura de variante comprável (research R4)

- [X] T009 Escrever teste de integração (falha antes) em `tests/integration/cart_api.rs` que exercite `PurchasableVariantReader` sobre PostgreSQL real: retorna nome, slug, variante, SKU, opções e preço efetivo (próprio da variante ou do produto) para par válido publicado e `active`; omite par com variante de outro produto, variante `inactive`, produto não publicado, produto `archived`/`draft` e IDs de outro tenant
- [X] T010 Definir em `src/sales/application.rs` as portas `PurchasableVariantReader`, `StockSufficiencyReader`, `CouponEvaluator`, `CartRepository` e os tipos `PurchasableVariant`, `StockUnavailable`; implementar `public_variants_on_connection` em `src/catalog/infrastructure.rs` (uma consulta para variantes + uma para opções, filtradas por `published_ids`, `status = 'active'` de produto e variante e preço efetivo não nulo) e `impl PurchasableVariantReader for PgStorefrontRepository` em `src/storefront/infrastructure.rs` (snapshot `REPEATABLE READ READ ONLY`, publicações via `published_among`); fazer T009 passar

**Checkpoint**: schema, regras puras e leitura de variante prontos.

---

## Phase 3: User Story 1 — Visitante monta um carrinho na loja (P1) 🎯 MVP

**Goal**: criar carrinho de convidado, ler, adicionar (somando), alterar quantidade, remover; recálculo de preço no servidor; isolamento por loja.

**Independent Test**: quickstart, linhas "Criar carrinho de convidado" até "Token de outra loja".

### Tests (escrever primeiro, ver falhar)

- [X] T011 [P] [US1] Escrever testes de aplicação com fakes (falham antes) em `tests/unit/sales/application.rs`: criar carrinho gera token e guarda só o hash (fake do repositório recebe 32 bytes); loja não resolvida → `NotFound`; token malformado → `NotFound` sem consultar o repositório; adicionar variante não comprável → `ItemNotPurchasable` sem chamar a escrita; adicionar a mesma variante soma; soma > 99 → `Validation`; 51ª linha → `LineLimit`; alterar/remover linha ausente → `NotFound`; o resumo usa o preço do fake do Catalog, nunca valor de entrada (o comando não tem campo de preço)
- [X] T012 [P] [US1] Escrever testes HTTP com PostgreSQL (falham antes) em `tests/integration/cart_api.rs`: `POST /cart` → `201` com `cart_token` de 64 hex e carrinho vazio `0.00 BRL`, `Cache-Control: no-store`; `POST /cart/items` com `unit_price`, `subtotal` e `total` extras no corpo → preço do Catalog; mesma variante duas vezes → uma linha com a soma; variante inexistente, variante de outro produto, de outra loja, produto não publicado, `archived` e variante `inactive` → `422 item_not_purchasable` com corpo idêntico; `quantity` 0, 100, `1.5`, `"2"` → `422`; `PUT /cart/items/{variant_id}` define a quantidade; `DELETE` remove; linha ausente → `404`; 51ª variante → `409 cart_line_limit_reached`; token de outra loja, inexistente, malformado e expirado (ajustar `expires_at` no banco) → `404` idênticos; sem `X-Cart-Token` → `404`; loja fechada → `404` indistinguível; resposta nunca contém `tenant_id`, `customer_id`, `cost`, `stock`/`quantity_available` nem o ID interno do carrinho; corpo acima de 16 KiB → `413`; repetição conforme research R12 — `PUT` da mesma quantidade duas vezes dá o mesmo carrinho, `POST /cart/items` repetido soma, `DELETE` repetido `404`; logs capturados durante o teste não contêm o `cart_token` (FR-002)
- [X] T013 [P] [US1] Escrever teste de concorrência (falha antes) em `tests/integration/cart_api.rs`: 20 adições simultâneas da mesma variante (quantidade 1) no mesmo carrinho resultam em uma linha com quantidade 20; 60 adições simultâneas de variantes distintas resultam em exatamente 50 linhas e as demais `409`

### Implementation

- [X] T014 [US1] Implementar `CartService` em `src/sales/application.rs` (com `#[cfg(test)] #[path = "../../tests/unit/sales/application.rs"] mod tests;`) (`create_guest`, `get`, `add_item`, `set_quantity`, `remove_item`) com resolução da loja pelo resolvedor existente, `CartCredential::{Guest(CartToken), Consumer(..)}` (consumidor fica para US5), leitura de variante fora da transação e montagem do resumo via `price_cart`; fazer T011 passar
- [X] T015 [US1] Implementar `PgCartRepository` em `src/sales/infrastructure.rs`: criar com `sales_carts.token_hash` e `sales_carts.expires_at` (data-model.md), busca por hash filtrando `consumer_account_id IS NULL`, `merged_into_cart_id IS NULL` e `expires_at > now()`, renovação de `sales_carts.last_activity_at`/`expires_at` em toda operação, mutações com `SELECT … FOR UPDATE` no carrinho, contagem de linhas sob o lock, `INSERT … ON CONFLICT (tenant_id, cart_id, variant_id) DO UPDATE` respeitando `sales_cart_items.quantity`, ordem por `sales_cart_items.added_at`
- [X] T016 [US1] Implementar `src/presentation/cart.rs` (registrar em `src/presentation.rs`) com `POST /cart`, `GET /cart`, `POST /cart/items`, `PUT/DELETE /cart/items/{variant_id}`: extração de `X-Cart-Token`, DTOs do contrato `contracts/cart-api.md` (Money `{"amount","currency"}`, linhas `not_purchasable` só com IDs/quantidade/estado), `Cache-Control: no-store` em sucesso e erro, limite de corpo 16 KiB, erros refinados `item_not_purchasable` e `cart_line_limit_reached` via `ApiError::refined`; compor `CartService` e o repositório em `src/bootstrap.rs`; fazer T012 e T013 passar

**Checkpoint**: carrinho de convidado completo com preço recalculado.

---

## Phase 4: User Story 2 — Carrinho reflete preço e estoque atuais (P1)

**Goal**: estado por linha (`purchasable`/`unavailable`/`not_purchasable`), suficiência de saldo sem revelar quantidade, degradação conservadora.

**Independent Test**: quickstart, linhas "Mudar preço no Admin" até "Retirar produto da vitrine".

### Tests

- [X] T017 [P] [US2] Escrever testes de aplicação (falham antes) em `tests/unit/sales/application.rs`: fake de suficiência que falha ou demora > 2 s → todas as linhas `Unavailable`, `availability_degraded = true`, `ready_for_checkout = false`; linha ausente do fake de variantes → `NotPurchasable` fora do subtotal; duas leituras sem mudança → resumos iguais
- [X] T018 [P] [US2] Escrever teste de integração da porta (falha antes) em `tests/integration/cart_api.rs`: `StockSufficiencyReader` do Inventory devolve a variante quando a soma dos saldos nas localizações ≥ quantidade e omite quando menor; IDs de outro tenant omitidos
- [X] T019 [P] [US2] Escrever testes HTTP (falham antes) em `tests/integration/cart_api.rs`: mudar o preço da variante pelo Admin e ler → novo preço e subtotal; quantidade acima do saldo é aceita no `POST` e a linha aparece `unavailable` com `ready_for_checkout: false`, sem campo de estoque; saldo zero → aceito e `unavailable` (mesmo corpo de sucesso); retirar o produto da vitrine, arquivar o produto e desativar a variante → linha `not_purchasable` sem nome/preço e fora do subtotal; com todas as linhas compráveis → `ready_for_checkout: true`

### Implementation

- [X] T020 [US2] Implementar `impl StockSufficiencyReader for PgInventoryRepository` em `src/inventory/infrastructure.rs` (uma consulta `SUM(quantity) >= requested` por variante) e o uso em `CartService` com timeout de 2 s e `availability_degraded`; compor em `src/bootstrap.rs`; fazer T017, T018 e T019 passar

**Checkpoint**: gate "preço/estoque refletidos antes da confirmação" coberto.

---

## Phase 5: User Story 3 — Consumidor aplica um cupom (P2)

**Goal**: aplicar/remover/trocar um código; avaliação no Promotions; desconto distribuído; erro único.

**Independent Test**: quickstart, linhas "Cupom 10%" até "Cupom desativado depois de aplicado".

### Tests

- [X] T021 [P] [US3] Escrever testes de aplicação do Promotions (falham antes) em `tests/unit/promotions/application.rs` (registrar `#[path]` em `src/promotions/application.rs`): `CouponEvaluationService::evaluate` com fake de repositório — código inválido → `NotApplicable(InvalidCode)` sem consulta; inexistente → `NotFound`; usa contagens do fake (total e por cliente) e a regra `Coupon::applicability`; `Applicable` devolve código normalizado, tipo, valor e `discount_amount` de `amount_for`
- [X] T022 [P] [US3] Escrever testes de aplicação do Sales (falham antes) em `tests/unit/sales/application.rs`: aplicar cupom `NotApplicable` → erro `CouponNotApplicable` e repositório não grava `sales_carts.coupon_code`; aplicável → grava o código normalizado; leitura com cupom que passou a `NotApplicable` → `CouponState::NotApplicable`, desconto `0.00`; o subtotal passado ao avaliador é só o das linhas compráveis; o `customer_id` passado é `None` para convidado
- [X] T023 [P] [US3] Escrever testes HTTP (falham antes) em `tests/integration/cart_api.rs`: cupom 10% sobre 119.80 (duas linhas) → desconto 11.98, parcelas somam 11.98, preço unitário inalterado, preço-base do produto inalterado no Admin; fixo maior que o subtotal → desconto = subtotal, total `0.00`; código com espaços e minúsculas aplica; inexistente, de outra loja, `draft`, `inactive`, `archived`, antes do início, após o fim, esgotado (inserir resgates no banco), com `per_customer_limit` para convidado e com 65 caracteres → `422 coupon_not_applicable` com corpo idêntico e carrinho inalterado; trocar por outro código substitui; `DELETE /cart/coupon` remove (repetir é `200`); desativar o cupom no Admin depois de aplicado → leitura com `coupon.status = not_applicable` e desconto `0.00`; alterar quantidades recalcula desconto; cupom aplicado a carrinho vazio → `200` com o código e desconto `0.00`; aplicar o mesmo código duas vezes dá o mesmo carrinho; logs capturados não contêm o código digitado

### Implementation

- [X] T024 [US3] Implementar no Promotions: leitura do cupom por código normalizado e contagens de usos (`promotions_coupon_redemptions`, total e por `customer_id`) em `src/promotions/infrastructure.rs`; `CouponEvaluationService` em `src/promotions/application.rs` implementando a porta `sales::application::CouponEvaluator` (adapter explícito, sem Sales ler tabela do Promotions); log `tracing::info!` só com o motivo; fazer T021 passar
- [X] T025 [US3] Implementar em `CartService` `apply_coupon`/`remove_coupon` e a avaliação em toda leitura (distribuição por `allocate_discount`); persistência de `sales_carts.coupon_code` no `PgCartRepository`; rotas `PUT/DELETE /cart/coupon` em `src/presentation/cart.rs` com `422 coupon_not_applicable`; compor em `src/bootstrap.rs`; fazer T022 e T023 passar

**Checkpoint**: desconto recalculado no servidor, sem alterar preço-base.

---

## Phase 6: User Story 4 — Limites de uso respeitados sob concorrência (P2)

**Goal**: resgate interno idempotente e concorrente-seguro; `redemption_count` no Admin.

**Independent Test**: quickstart, linhas "20 resgates simultâneos" até "Admin lê cupom resgatado".

### Tests

- [X] T026 [P] [US4] Escrever testes de aplicação (falham antes) em `tests/unit/promotions/application.rs`: `CouponRedemptionService::redeem` recusa `RedemptionKey` inválida com `Validation` sem tocar o repositório; propaga `NotApplicable`, `IdempotencyConflict` e `Storage`; devolve `replayed` do repositório
- [X] T027 [P] [US4] Escrever testes de integração (falham antes) em `tests/integration/coupon_redemption.rs` com PostgreSQL real e o repositório real: limite global 1 e 20 resgates simultâneos com chaves distintas → exatamente 1 aceito, 19 `NotApplicable`; `per_customer_limit` 1, mesmo cliente com 20 chaves simultâneas → 1 aceito, e outro cliente ainda resgata com limite global disponível; mesma chave 10 vezes (sequencial e simultânea) → 1 linha em `promotions_coupon_redemptions`, todas as respostas iguais ao original com `replayed` a partir da segunda; mesma chave com subtotal, cliente ou código diferente → `IdempotencyConflict` sem nova linha; repetir após arquivar o cupom → resgate original; cupom expirado/`inactive` → `NotApplicable`; `discount_amount` gravado = cálculo do domínio (data-model.md `promotions_coupon_redemptions.discount_amount`, `promotions_coupon_redemptions.subtotal_amount`); mesma chave em outro tenant é independente
- [X] T028 [P] [US4] Escrever testes HTTP (falham antes) em `tests/integration/promotions_notifications_api.rs`: listagem e detalhe de cupom trazem `redemption_count` (0 sem resgates, N após N resgates via serviço), também em criação, atualização e arquivamento; outro tenant não vê contagem alheia

### Implementation

- [X] T029 [US4] Implementar `redeem_coupon_on_connection` em `src/promotions/infrastructure.rs` (sequência do research R8: idempotência primeiro, `FOR UPDATE` no cupom, contagens, `Coupon::applicability`, `amount_for`, insert; violação da unique de idempotência em corrida → reler e comparar) e `CouponRedemptionService` + porta `CouponRedemptionRepository` em `src/promotions/application.rs`; sem rota pública; fazer T026 e T027 passar
- [X] T030 [US4] Incluir `redemption_count` na leitura administrativa de cupons (`src/promotions/infrastructure.rs`, `src/promotions/application.rs`, `src/presentation/promotions.rs`); fazer T028 passar

**Checkpoint**: P2-25 coberto em PostgreSQL real.

---

## Phase 7: User Story 5 — Carrinho do consumidor autenticado (P3)

**Goal**: carrinho da conta via Bearer; junção do carrinho de convidado; limite por cliente com `customer_id` da sessão.

**Independent Test**: quickstart, linhas "Junção com carrinho da conta" e "Carrinho da conta A com sessão de B".

### Tests

- [X] T031 [P] [US5] Escrever testes de aplicação (falham antes) em `tests/unit/sales/application.rs`: com `Authorization` inválido → `Unauthenticated` (não cai para convidado); `POST /cart` autenticado devolve o existente ou cria; o avaliador recebe o `customer_id` da sessão; junção sem carrinho da conta transfere o de convidado; com carrinho da conta aplica `merge_lines`, cupom do convidado prevalece e o convidado fica marcado como mesclado; repetir a junção pela mesma conta devolve o carrinho sem somar; por outra conta → `NotFound`
- [X] T032 [P] [US5] Escrever testes HTTP (falham antes) em `tests/integration/cart_api.rs`: consumidor registra, `POST /cart` → `201`, de novo → `200` mesmo carrinho; `GET /cart` sem carrinho → `404`; logout e login recuperam o carrinho; sessão da conta B → carrinho próprio, nunca o da A; token de convidado de um carrinho que virou da conta → `404`; sessão de outra loja → `401`; junção com somas, `capped_variant_ids` e `dropped_variant_ids`, cupom do convidado prevalecendo, token antigo `404` e repetição `200` sem `merge`; cupom com `per_customer_limit` aplicável com sessão e recusado depois de N resgates do mesmo cliente; anonimizar o cliente pelo Admin apaga o carrinho da conta (sessão `401`)
- [X] T033 [P] [US5] Escrever teste de concorrência (falha antes) em `tests/integration/cart_api.rs`: 10 `POST /cart` autenticados simultâneos → um único carrinho da conta; 5 junções simultâneas do mesmo token → somas aplicadas uma única vez

### Implementation

- [X] T034 [US5] Implementar a autenticação do consumidor no Sales por porta `ConsumerAuthenticator` (adapter sobre `ConsumerAccountService::authenticate`, devolvendo `account_id` e `customer_id`), `CartCredential::Consumer`, obtenção/criação do carrinho da conta (`INSERT … ON CONFLICT DO NOTHING` + releitura, apagando o expirado) e `merge` com locks em ordem de ID, `sales_carts.merged_into_cart_id`/`sales_carts.merged_at` e `sales_carts.consumer_account_id` (data-model.md) em `src/sales/application.rs` e `src/sales/infrastructure.rs`; rota `POST /cart/merge` e precedência de `Authorization` em `src/presentation/cart.rs`; fazer T031, T032 e T033 passar

**Checkpoint**: todas as stories funcionais.

---

## Phase 8: Polish & Cross-Cutting

- [X] T035 [P] Escrever testes arquiteturais (falham antes, se aplicável) em `tests/integration/architecture_boundaries.rs`: `src/sales*` não contém SQL sobre `catalog_`, `storefront_`, `inventory_`, `promotions_`, `consumer_` ou `customers` e não importa `*::infrastructure` de outros contextos nem `identity::application`; `src/promotions*` não referencia `sales_`; domínio `src/sales.rs` não importa `sqlx`/`axum`; ajustar o código se algum falhar
- [X] T036 [P] Escrever `docs/decisions/ADR-032-carrinho-e-cupons.md` (contexto `sales`; token e transporte; expiração; limites; estados de linha e prontidão; política de disponibilidade e risco de inferência; avaliação, fronteira de vigência, erro único, prioridade do ADR-010 não aplicada; arredondamento e distribuição; resgate interno, concorrência e idempotência; junção; privacidade/anonimização; lacunas: limpeza periódica, rate limit no P2-42) e marcar `docs/decisions/ADR-010-cupons-notificacoes-internas.md` como alterado pelo ADR-032 (contagem de usos e resgate)
- [X] T037 [P] Atualizar `docs/openapi-public-storefront.yaml` (rotas do carrinho, esquemas `Cart`, `CartItem`, `CartCoupon`, `MergeReport`, esquema de segurança `cartToken` em cabeçalho `X-Cart-Token`, erros `item_not_purchasable`, `cart_line_limit_reached`, `coupon_not_applicable`, `no-store`) e `docs/openapi-admin-promotions.yaml` (`redemption_count`); rodar `python scripts/validate-openapi.py`
- [X] T038 [P] Atualizar `docs/arquitetura_plano.md` (§5.5 e §5.15 citam o ADR-032), `README.md` (comandos `cargo test --locked --test cart_api` e `--test coupon_redemption`) e, só após o aceite, marcar `[x]` P2-21..P2-25 em `docs/backend_parte_2_loja.md`
- [X] T039 Rodar os gates completos: `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo check --locked`, `cargo test --locked`, `cargo audit`, `python scripts/validate-openapi.py`; corrigir falhas e repetir até passar; registrar resultados

---

## Dependencies & Execution Order

- Phase 1 → Phase 2 → US1 → (US2, US3, US5 em sequência no mesmo arquivo de testes/serviço); US4 depende só da Phase 2 (T004–T006) e pode rodar em paralelo com US1–US3 (arquivos distintos, exceto `src/promotions/*` compartilhado com US3: fazer T024 antes de T029).
- Polish depois de todas as stories.

## Parallel Examples

- Phase 2: T005 ∥ T007 (arquivos diferentes); T003 antes de T004.
- US1: T011 ∥ T012 ∥ T013; depois T014 → T015 → T016.
- US4: T026 ∥ T027 ∥ T028; depois T029 → T030.

## Implementation Strategy

MVP = Phase 1 + 2 + US1 + US2 (gate "nenhum total do cliente é autoridade"). Depois US3 (cupom), US4 (resgate), US5 (conta). Cada checkpoint roda os testes focados do quickstart antes de avançar.
