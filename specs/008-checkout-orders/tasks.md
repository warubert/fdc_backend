# Tasks: Checkout e pedidos sem pagamento integrado (Parte 2 — Ciclo 7)

**Input**: Design documents from `specs/008-checkout-orders/`
**Prerequisites**: plan.md, spec.md, research.md, data-model.md, contracts/checkout-orders-api.md, quickstart.md

**Tests**: obrigatórios. O projeto exige TDD (AGENTS.md, constituição III): cada tarefa de teste é escrita e executada **antes** da implementação correspondente e precisa falhar pelo motivo esperado. Testes ficam em `tests/` (unitários em `tests/unit/` via `#[cfg(test)] #[path = "..."] mod tests;` no fonte; integração em `tests/integration/`, com alvo registrado em `Cargo.toml`).

**Organization**: por user story (spec.md). US1 (convidado), US2 (autenticado) e US3 (reserva/idempotência/concorrência) são P1; US4 (consulta/cancelamento/expiração) e US5 (ADR) são P2. A fundação entrega schema, domínio do pedido, portas e a transação; cada story acrescenta o caminho HTTP e os testes que a provam.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: pode rodar em paralelo (arquivos diferentes, sem dependência pendente)
- **[Story]**: US1…US5 da spec

---

## Phase 1: Setup

- [X] T001 Conferir o estado: branch `feat/parte-2-ciclo-7-checkout`, árvore limpa exceto `specs/008-checkout-orders/` e `.specify/feature.json`, PostgreSQL local acessível (`docker compose up -d postgres`); rodar `cargo test --locked --test cart_api --test shipping_api --test coupon_redemption --test consumer_account_api --test migrations --test architecture_boundaries --test rate_limit_api` como linha de base e, se algo falhar antes de qualquer mudança, registrar em `specs/008-checkout-orders/decisoes-autonomas.md`
- [X] T002 Registrar em `Cargo.toml` o alvo `[[test]]` `checkout_api` (`tests/integration/checkout_api.rs`), criando o arquivo com o helper de setup dos testes existentes (`tests/integration/shipping_api.rs`: base dedicada por `TEST_DATABASE_URL`, loja/IDs únicos, limpeza), sem testes ainda

---

## Phase 2: Foundational (bloqueia todas as stories)

### Schema (data-model.md)

- [X] T003 Escrever testes de migration (falham antes) em `tests/integration/migrations.rs` para `migrations/0043_sales_orders_reservations.sql`:
  - `sales_order_counters.last_number` ≥ 1;
  - `sales_orders.number` ≥ 1 e único por tenant (repetível em outro); `sales_orders.status` e `sales_orders.payment_status` aceitam só os valores de data-model.md e recusam `awaiting_payment` com `cancelled` (e `cancelled` com `pending`); `sales_orders.cancelled_at`/`sales_orders.cancel_reason` preenchidos juntos e só fora de `awaiting_payment`, `expired` ⇔ `cancel_reason = expired`; `sales_orders.customer_id`/`sales_orders.consumer_account_id` nulos juntos; FK `(tenant_id, customer_id)` recusa cliente de outro tenant; convidado exige `sales_orders.guest_cart_token_hash` e `sales_orders.guest_access_token_hash` de 32 bytes e autenticado os recusa; `sales_orders.guest_access_token_hash` único; `sales_orders.idempotency_key` recusa formato inválido e é única por tenant; `sales_orders.request_fingerprint` 32 bytes; `sales_orders.contact_email`, `sales_orders.ship_state`, `sales_orders.ship_postal_code`, `sales_orders.ship_country`, `sales_orders.currency` recusam valores fora da regra; `sales_orders.shipping_fee` ≥ 0; `sales_orders.shipping_earliest_date` ≤ `sales_orders.shipping_latest_date`; `sales_orders.discount` entre 0 e `sales_orders.subtotal`; `sales_orders.total` = subtotal − desconto + frete; `sales_orders.expires_at` > `sales_orders.created_at`; campos de cupom (`sales_orders.coupon_code`, `sales_orders.coupon_discount_type`, `sales_orders.coupon_discount_value`) juntos;
  - `sales_order_items.position` 1..50 e PK por pedido; `sales_order_items.quantity` 1..99; FK `(tenant_id, product_id, variant_id)` recusa variante de outro produto ou de outro tenant; `sales_order_items.variant_id` único por pedido; `sales_order_items.line_subtotal` = preço × quantidade, `sales_order_items.line_discount` entre 0 e `line_subtotal`, `sales_order_items.line_total` = subtotal − desconto; `sales_order_items.height_cm` 50..250 e `sales_order_items.requires_height` ⇔ altura presente; apagar a variante anula `product_id`/`variant_id` e preserva o snapshot; apagar o pedido apaga os itens;
  - `inventory_stock_reservations.quantity` 1..99; `inventory_stock_reservations.reference_type` só `sales_order`; unicidade `(tenant_id, reference_type, reference_id, variant_id)`; `inventory_stock_reservations.released_at`/`inventory_stock_reservations.release_reason` juntos; `inventory_stock_reservations.expires_at` > `created_at`; FK de variante de outro tenant recusada;
  - `sales_carts.checked_out_at`/`sales_carts.checked_out_order_id` juntos e incompatíveis com `merged_into_cart_id`; uma conta pode ter um carrinho consumido e um ativo;
  - `promotions_coupon_redemptions.released_at` existe e é anulável; `customers.height_cm` 50..250 ou nulo; `catalog_products.requires_height` não nulo e `true` por padrão (inclusive para linhas existentes);
  - apagar o tenant apaga pedidos, itens, contadores e reservas
- [X] T004 Criar `migrations/0043_sales_orders_reservations.sql` conforme data-model.md, com `sales_order_counters.tenant_id`, `sales_order_counters.last_number`; `sales_orders.id`, `sales_orders.tenant_id`, `sales_orders.number`, `sales_orders.status`, `sales_orders.payment_status`, `sales_orders.customer_id`, `sales_orders.consumer_account_id`, `sales_orders.guest_cart_token_hash`, `sales_orders.guest_access_token_hash`, `sales_orders.idempotency_key`, `sales_orders.request_fingerprint`, `sales_orders.contact_name`, `sales_orders.contact_email`, `sales_orders.contact_phone`, `sales_orders.ship_recipient_name`, `sales_orders.ship_street`, `sales_orders.ship_number`, `sales_orders.ship_complement`, `sales_orders.ship_district`, `sales_orders.ship_city`, `sales_orders.ship_state`, `sales_orders.ship_postal_code`, `sales_orders.ship_country`, `sales_orders.shipping_method_name`, `sales_orders.shipping_fee`, `sales_orders.shipping_earliest_date`, `sales_orders.shipping_latest_date`, `sales_orders.shipping_estimate_only`, `sales_orders.shipping_quote_id`, `sales_orders.coupon_code`, `sales_orders.coupon_discount_type`, `sales_orders.coupon_discount_value`, `sales_orders.currency`, `sales_orders.subtotal`, `sales_orders.discount`, `sales_orders.total`, `sales_orders.created_at`, `sales_orders.expires_at`, `sales_orders.cancelled_at`, `sales_orders.cancel_reason`; `sales_order_items.tenant_id`, `sales_order_items.order_id`, `sales_order_items.position`, `sales_order_items.product_id`, `sales_order_items.variant_id`, `sales_order_items.quantity`, `sales_order_items.product_name`, `sales_order_items.variant_name`, `sales_order_items.sku`, `sales_order_items.options`, `sales_order_items.unit_price`, `sales_order_items.line_subtotal`, `sales_order_items.line_discount`, `sales_order_items.line_total`, `sales_order_items.requires_height`, `sales_order_items.height_cm`; `inventory_stock_reservations.id`, `inventory_stock_reservations.tenant_id`, `inventory_stock_reservations.variant_id`, `inventory_stock_reservations.reference_type`, `inventory_stock_reservations.reference_id`, `inventory_stock_reservations.quantity`, `inventory_stock_reservations.created_at`, `inventory_stock_reservations.expires_at`, `inventory_stock_reservations.released_at`, `inventory_stock_reservations.release_reason`; `sales_carts.checked_out_at`, `sales_carts.checked_out_order_id`; `promotions_coupon_redemptions.released_at`; `customers.height_cm`; `catalog_products.requires_height`; mais recriação do índice `sales_carts_one_active_per_account` com `checked_out_at IS NULL`, índice parcial de usos não devolvidos e índices de data-model.md); fazer T003 passar

### Catálogo: marca "exige altura" (FR-019, research R10)

- [X] T005 Escrever testes (falham antes) para `catalog_products.requires_height` (padrão `true`; `PUT`/`POST` com `false` grava; ausente = `true`, D10): domínio/aplicação em `tests/unit/catalog.rs`/`tests/unit/catalog/application.rs`, HTTP Admin em `tests/integration/catalog_api.rs`, catálogo público (lista e detalhe) em `tests/integration/storefront_public_api.rs`
- [X] T006 Implementar `requires_height` no Catalog (`src/catalog.rs` e `src/catalog/*`), no DTO Admin (`src/presentation/catalog.rs` `ProductRequest`/resposta), na leitura pública (`src/storefront/*`, `src/presentation/public_storefront.rs`) e nas OpenAPI `docs/openapi-admin-catalog.yaml` e `docs/openapi-public-storefront.yaml`; fazer T005 passar

### Domínio do pedido (data-model.md §Domínio, research R4/R5/R10/R14)

- [X] T007 [P] Escrever testes de domínio (falham antes) em `tests/unit/sales/order.rs`: transições (`AwaitingPayment→Cancelled` antes do prazo; `AwaitingPayment→Expired` no prazo ou depois; cancelar `Cancelled` é repetição sem efeito; cancelar `Expired`/vencido é `NotCancellable`; qualquer outra transição recusada); `effective_status(now)` exatamente no instante `expires_at` já é `Expired`; `ORDER_TTL_HOURS = 72`; `HeightCm` aceita 50 e 250 e recusa 49, 251; `OrderContact` (nome vazio/201 caracteres, e-mail sem `@`, telefone > 40) e `ShippingAddress` (CEP com hífen normalizado, 7 dígitos, UF inválida, país ≠ BR, campos obrigatórios vazios); `build_order_lines`: snapshot de cada linha comprável do resumo do carrinho, desconto por linha somando o desconto (maior resto, empate pela ordem), altura obrigatória ausente → erro, altura para variante fora do carrinho ou repetida → erro, altura em item que não exige → ignorada, carrinho sem linhas → erro; `OrderTotals` (R14) com e sem cupom, frete grátis e o total; `checkout_fingerprint_input` estável na ordem das alturas e sensível a cada campo
- [X] T008 Criar `src/sales/order.rs` (registrar `pub mod order;` em `src/sales.rs`; `#[cfg(test)] #[path = "../../tests/unit/sales/order.rs"] mod tests;`) com os tipos e funções de data-model.md §Domínio, reaproveitando `allocate_discount`, `Quantity`, `LineOption` e `PurchasableVariant` (que ganha `requires_height`); sem SQLx/Axum; fazer T007 passar e rodar `cargo test --locked --lib sales`

### Inventory: reservas e disponibilidade (research R3, data-model.md `inventory_stock_reservations.*`)

- [X] T009 Escrever testes de integração (falham antes) em `tests/integration/checkout_api.rs` (seção Inventory, chamando as funções de conexão numa transação de teste): `reserve_variants_on_connection` reserva todos os itens quando o disponível (saldo − reservas ativas no instante dado) cobre cada um; recusa com a lista das variantes faltantes e **não insere nenhuma** quando um item falta; variante sem saldo tem disponível zero; reserva vencida (`inventory_stock_reservations.expires_at` ≤ instante) não conta; reserva liberada não conta; `release_reservations_on_connection` preenche `inventory_stock_reservations.released_at`/`inventory_stock_reservations.release_reason` só das ativas do pedido e é idempotente; a suficiência do carrinho (`StockSufficiencyReader`) desconta reservas ativas no instante informado
- [X] T010 Implementar em `src/inventory/infrastructure.rs`: `reserve_variants_on_connection(conn, tenant, reference_id, items, expires_at, now)` com `SELECT … FROM inventory_stock_balances … ORDER BY variant_id, location_id FOR UPDATE`, soma das reservas ativas, conferência e inserção em lote; `release_reservations_on_connection(conn, tenant, reference_id, reason, now)`; `StockSufficiencyReader::sufficient_variants` passa a receber o instante e descontar reservas ativas (ajustar a porta em `src/sales/application.rs`, o `CartService` e os fakes em `tests/unit/sales/…`); fazer T009 passar e rodar `cargo test --locked --test cart_api`

### Promotions: resgate na transação e devolução (research R12, data-model.md `promotions_coupon_redemptions.released_at`)

- [X] T011 Escrever testes (falham antes) em `tests/integration/coupon_redemption.rs`: `redeem_on_connection` tem o mesmo comportamento do `redeem` atual (limite global/por cliente sob lock, idempotência por chave, conflito com dados diferentes) dentro de uma transação do chamador e é desfeito pelo rollback dela; `release_redemption_on_connection` marca `promotions_coupon_redemptions.released_at` pela chave, é idempotente e o uso devolvido deixa de contar nos limites e no `redemption_count` do Admin; a mesma chave depois de devolvida não cria novo uso
- [X] T012 Refatorar `src/promotions/infrastructure.rs`: extrair `redeem_on_connection` (o `redeem` existente passa a abrir a transação e chamá-lo), criar `release_redemption_on_connection`, fazer as contagens (avaliação, resgate, `redemption_count`) ignorarem `released_at IS NOT NULL`; atualizar a descrição de `redemption_count` em `docs/openapi-admin-promotions.yaml`; fazer T011 passar e rodar `cargo test --locked --test coupon_redemption`

### Customers/Consumers: altura no perfil (FR-019b, research R10, data-model.md `customers.height_cm`)

- [X] T013 Escrever testes (falham antes): `tests/integration/consumer_account_api.rs` — `GET /account` traz `height_cm` (`null` inicialmente); `PUT /account/profile` sem `height_cm` mantém, com `null` remove, com 172 define, com 49/251/`"172"` → `422`; anonimização do cliente apaga a altura; a API Admin de clientes não expõe a altura; `set_height_on_connection` grava dentro da transação do chamador; testes unitários dos casos de uso de perfil em `tests/unit/customers/…`/`tests/unit/consumers/…` conforme os arquivos existentes
- [X] T014 Implementar `customers.height_cm` em `src/customers/application.rs`/`src/customers/infrastructure.rs` (`ConsumerProfile` com altura, atualização opcional, `set_height_on_connection`, anonimização zera), `src/consumers/application.rs` (view/comando) e `src/presentation/consumer_account.rs` (DTOs); atualizar `docs/openapi-public-storefront.yaml` (conta e perfil); fazer T013 passar

### Sales: carrinho consumido, persistência do pedido, portas e transação (research R2, R5–R8, R11)

- [X] T015 Escrever testes (falham antes) em `tests/integration/cart_api.rs`: carrinho com `sales_carts.checked_out_at` preenchido responde `404` em todas as rotas do carrinho e da cotação; a conta com carrinho consumido abre um carrinho novo; linhas do carrinho trazem `requires_height`
- [X] T016 Implementar em `src/sales/infrastructure.rs` e `src/presentation/cart.rs`: filtro `checked_out_at IS NULL` em todas as leituras/mutações de carrinho ativo e em `open_account`; `requires_height` lido pelo adapter de `PurchasableVariantReader` em `src/storefront/infrastructure.rs` (que já implementa a porta) e exposto nas linhas; atualizar `docs/openapi-public-storefront.yaml` (linha do carrinho); fazer T015 passar
- [X] T017 [P] Escrever testes de aplicação (falham antes) em `tests/unit/sales/checkout.rs` com fakes de todas as portas e `ControlledClock`: ordem do fluxo do plano (§Design Notes); chave ausente/malformada → `Validation` sem tocar portas; replay com mesmo dono e impressão devolve o pedido sem chamar recálculo, frete nem transação de criação (convidado: chama a rotação do token); mesma chave com outro dono/impressão → `IdempotencyConflict`; carrinho não pronto → `CartNotReady`; cupom não aplicável → `CouponNotApplicable`; cada resultado da porta `CheckoutShipping` mapeado (`Confirmed`, `QuoteChanged`, `MethodUnavailable`, `NotAvailable`, `NotFound`, `NotQuotable`); `expected_total` divergente → `TotalChanged` sem chamar a transação; recusas da transação (`ItemsUnavailable`, `CartChanged`, `CartNotFound`, `CouponNotApplicable`, `DuplicateKey`→replay) mapeadas; `PlaceOrder` carrega `expires_at = now + 72h`, chave de resgate `order-<uuid sem hífens>`, altura do perfil = a do primeiro item que exige (D9) e nenhuma para convidado; endereço salvo só com consumidor autenticado
- [X] T018 Criar `src/sales/checkout.rs` (registrar em `src/sales.rs`; `#[path]` para `tests/unit/sales/checkout.rs`): `CheckoutError`, comandos/visões, portas `OrderTransactions` (`place`, `rotate_guest_token`, `cancel`, `expire_one`, `expire_due`), `OrderReader` (por chave, por id+conta, por id+hash do token, lista paginada), `CheckoutShipping`, `CheckoutAddressBook` e `CheckoutService` (checkout); expor em `src/sales/application.rs` o recálculo do carrinho necessário (carrinho armazenado + resumo + identidade + impressão do ADR-033) sem mudar contratos existentes; fazer T017 passar
- [X] T019 Escrever testes de integração (falham antes) em `tests/integration/checkout_api.rs` (seção transação, chamando `PgOrderTransactions` com dados montados no banco de teste): `place` grava pedido, itens, reservas, uso de cupom, consumo do carrinho e altura no perfil; com um item sem disponível, com cupom esgotado depois da reserva ou com a impressão do carrinho divergente, nada fica gravado (pedido, reserva, uso, consumo, contador) e o erro é o esperado (`ItemsUnavailable`, `CouponNotApplicable`, `CartChanged`); carrinho já consumido → `CartNotFound`; chave repetida → `DuplicateKey`; `place` materializa antes os pedidos vencidos da loja (≤ 100), liberando reservas e devolvendo usos; números sequenciais por loja e independentes entre lojas; `cancel` e `expire_one` são condicionais e idempotentes (efeitos uma única vez); `rotate_guest_token` troca o hash
- [X] T020 Implementar em `src/sales/infrastructure.rs` as funções de conexão de Sales — `lock_cart_for_checkout_on_connection` (carrinho ativo `FOR UPDATE` + impressão atual), `next_order_number_on_connection` (`sales_order_counters.last_number`), `insert_order_on_connection` (colunas de `sales_orders` e `sales_order_items` citadas em T004, inserção em lote), `consume_cart_on_connection` (`sales_carts.checked_out_at`, `sales_carts.checked_out_order_id`), `rotate_guest_token_on_connection` (`sales_orders.guest_access_token_hash`), `cancel_order_on_connection`/`expire_orders_on_connection` (`UPDATE` condicional de `sales_orders.status`/`sales_orders.payment_status`/`sales_orders.cancelled_at`/`sales_orders.cancel_reason` pelo instante da aplicação, devolvendo IDs afetados) — e o `PgOrderReader`; criar `src/order_transactions.rs` (registrar em `src/lib.rs`) com `PgOrderTransactions` implementando `OrderTransactions`: `place` = transação única [expirar vencidos da loja (≤100) liberando reservas e devolvendo usos] → travar carrinho/conferir impressão → número → inserir pedido/itens → reservar → resgatar cupom → consumir carrinho → altura no perfil → commit; `cancel`/`expire_one`/`expire_due` = transição condicional + liberar reservas + devolver uso; unicidade da chave → `DuplicateKey`; **sem SQL próprio** (só `sales::infrastructure`, `inventory::infrastructure`, `promotions::infrastructure`, `customers::infrastructure`); fazer T019 passar
- [X] T021 Escrever antes (falha) em `tests/integration/shipping_api.rs` o teste do adapter de frete (cotação vigente → `Confirmed` com a mesma cotação; vencida sem mudança → `Confirmed` com a nova; tarifa/janela mudada → `QuoteChanged`; modalidade removida → `MethodUnavailable`; CEP fora → `NotAvailable`; cotação de outro carrinho → `NotFound`) e implementar os adapters: `ShippingCheckoutAdapter` em `src/shipping/infrastructure.rs` (impl `CheckoutShipping` sobre `ShippingQuoteService::revalidate`; `Requoted` sem mudança de tarifa/janela → `Confirmed` com a cotação nova; com mudança → `QuoteChanged`) e `ConsumerCheckoutAddressBook` em `src/consumers/infrastructure.rs` (perfil e endereço salvo da própria conta via `ConsumersService`); compor `CheckoutService` em `src/bootstrap.rs`

**Checkpoint**: schema, domínio, portas, transação e adapters prontos; nenhuma rota de checkout ainda.

---

## Phase 3: User Story 1 — Convidado conclui a compra (P1) 🎯 MVP

**Goal**: `POST /checkout` para convidado cria pedido aguardando pagamento com snapshots, reservas, uso de cupom e carrinho consumido.

**Independent Test**: spec US1 e quickstart (linhas US1-*).

- [X] T022 [US1] Escrever testes HTTP+PostgreSQL (falham antes) em `tests/integration/checkout_api.rs`: jornada do convidado (carrinho com 2 variantes de produtos diferentes, cupom 10%, cotação, altura no item que exige) → `201` com `order_access_token` (64 hex) e OrderDetail de contracts/checkout-orders-api.md (estado `awaiting_payment`/`pending`, `expires_at` = criação + 72 h, itens com snapshot, `discount` por item somando o desconto, totais = subtotal − desconto + frete, frete com `estimate_only: true`), reservas ativas por item, uso de cupom gravado, carrinho passa a `404`; mudar preço/nome/opções da variante e regras de frete não altera o pedido relido; campos de preço/total falsos ignorados; altura ausente/49/251/variante fora do carrinho/repetida → `422 validation_error` sem efeito; produto `requires_height=false` → altura não exigida e `height_cm: null`; nenhum cliente criado no CRM; `cart_not_ready` (vazio, linha indisponível); cupom esgotado entre carrinho e checkout → `422 coupon_not_applicable` sem efeito; cotação vencida sem mudança segue; tarifa alterada → `409 shipping_quote_changed`; modalidade removida → `422 shipping_method_unavailable`; CEP do endereço fora → `422 shipping_not_available`; `expected_total` divergente → `409 checkout_total_changed`; corpo > 16 KiB → `413`; resposta `Cache-Control: no-store`; contato inválido (nome vazio, e-mail sem `@`) e endereço inválido (CEP de 7 dígitos, UF `XX`, país `AR`, campo obrigatório vazio) → `422 validation_error`; carrinho com disponibilidade degradada → `422 cart_not_ready`; cotação de outro carrinho → `404`; frete grátis aplicado quando o subtotal após o cupom atinge o mínimo da modalidade (FR-012); números de pedido 1, 2 na loja A e 1 na loja B (FR-017); a resposta não contém custo, margem, saldo, IDs de tenant/cliente/conta, hashes, chave de idempotência nem foto (FR-005, FR-030); logs capturados (padrão de `tests/integration/cart_api.rs`) não contêm token do carrinho, token do pedido, e-mail, telefone, nome nem endereço (FR-032)
- [X] T023 [US1] Criar `src/presentation/checkout.rs` (registrar em `src/presentation.rs` e no router) com `POST /api/v1/public/stores/{store_slug}/checkout`: extração de `Idempotency-Key`, `X-Cart-Token`/`Authorization`, limite de corpo 16 KiB, DTOs de contracts/checkout-orders-api.md, mapeamento de `CheckoutError` com `ApiError::refined` (códigos de research R9, mensagens estáticas), `201`/`200`, `no-store`; logs sem dado pessoal (FR-032); fazer T022 passar

**Checkpoint**: US1 funcional (gate do ciclo para convidado).

---

## Phase 4: User Story 2 — Consumidor autenticado conclui a compra (P1)

**Goal**: checkout com bearer, endereço salvo ou informado, contato do perfil, pedido ligado ao cliente e altura salva no perfil.

**Independent Test**: spec US2 e quickstart (linhas US2-*).

- [X] T024 [US2] Escrever testes HTTP+PostgreSQL (falham antes) em `tests/integration/checkout_api.rs`: consumidor registrado, endereço salvo, carrinho da conta, cotação pelo endereço salvo → `201` sem `order_access_token`, contato do perfil (campos informados prevalecem), endereço copiado; editar perfil/endereço e anonimizar o cliente não altera o pedido; endereço salvo de outra conta/loja → `404`; `shipping_address_id` sem `Authorization` → `422`; bearer inválido com `X-Cart-Token` válido → `401`; altura informada fica no perfil (`GET /account`), e mudar o perfil depois não muda o pedido; cupom com limite por consumidor respeitado
- [X] T025 [US2] Completar o caminho autenticado em `src/sales/checkout.rs`/`src/presentation/checkout.rs` (o que T022/T023 não cobriram) e fazer T024 passar

**Checkpoint**: US1 e US2 funcionais.

---

## Phase 5: User Story 3 — Sem venda além do disponível e sem duplicidade (P1)

**Goal**: concorrência, atomicidade e idempotência provadas em PostgreSQL.

**Independent Test**: spec US3 e quickstart (linhas US3-*).

- [X] T026 [US3] Escrever testes HTTP+PostgreSQL (falham antes, onde o comportamento ainda faltar) em `tests/integration/checkout_api.rs`: saldo 1 e dois checkouts simultâneos de carrinhos distintos → 1 × `201` e 1 × `409 items_unavailable`; 20 checkouts simultâneos disputando N unidades → exatamente N pedidos e Σ reservas ativas ≤ saldo (SC-002); carrinho com item A ok e B sem saldo → `409` e nenhuma reserva de A nem pedido nem uso de cupom (SC-004); repetir checkout concluído com a mesma chave (convidado com o mesmo `X-Cart-Token`) → `200`, mesmo `id`/`number`, novo token e o anterior passa a `404`, nenhuma reserva/uso extra (SC-003); mesma chave com outro corpo ou outro dono → `409 idempotency_key_conflict`; mesma chave disparada em paralelo → um pedido; dois checkouts simultâneos do mesmo carrinho com chaves diferentes → 1 pedido e 1 `404`; carrinho alterado entre o recálculo e a gravação (provocado por fake/controle de corrida no teste de aplicação T017 se impraticável via HTTP) → `409 cart_changed`; tentativa recusada (`items_unavailable`) pode ser repetida com a mesma chave após repor saldo; reserva ativa reduz o disponível no carrinho e na cotação de outro consumidor; ajuste de estoque abaixo do reservado é aceito e o carrinho mostra indisponível; falha simulada no meio da transação (ex.: cupom esgotado depois da reserva) não deixa pedido, reserva nem uso
- [X] T027 [US3] Ajustar `src/order_transactions.rs`, `src/sales/checkout.rs`, `src/inventory/infrastructure.rs` e `src/sales/infrastructure.rs` até T026 passar, sem enfraquecer testes

**Checkpoint**: P2-34 provado.

---

## Phase 6: User Story 4 — Consulta, cancelamento e expiração (P2)

**Goal**: `GET /orders`, `GET /orders/{id}`, `POST /orders/{id}/cancel`; expiração de 72 h.

**Independent Test**: spec US4 e quickstart (linhas US4-*).

- [X] T028 [P] [US4] Escrever testes de aplicação (falham antes) em `tests/unit/sales/checkout.rs`: listar exige consumidor; detalhe por conta ou por hash do token; pedido vencido lido dispara `expire_one` e é apresentado `expired`/`cancelled`; cancelar pedido aguardando → `cancel`; cancelar cancelado → replay sem efeito; cancelar vencido → `NotCancellable`; corrida (0 linhas afetadas) relê e decide de novo
- [X] T029 [US4] Escrever testes HTTP+PostgreSQL (falham antes) em `tests/integration/checkout_api.rs`: lista só da conta e da loja, `created_at DESC`, `limit`/`offset` (padrão 25, máximo 100, inválido `422`); detalhe por bearer e por `X-Order-Token`; pedido de outra conta, outra loja, token de outro pedido, token ausente/malformado, UUID malformado → o mesmo `404` (SC-006); cancelar → `200` cancelado com `cancel_reason: consumer_requested`, reservas liberadas, `redemption_count` cai; repetir → `200` sem efeito; serviços montados com `ControlledClock` (padrão de `shipping_api.rs`): relógio +72 h → pedido `expired`/`cancelled`, unidades de volta ao disponível sem gravação prévia, cancelar `409 order_not_cancellable`, uso do cupom devolvido uma única vez após a materialização (leitura e lote do checkout); cancelamento e expiração concorrentes terminam em um estado e efeitos únicos (SC-007, SC-008)
- [X] T030 [US4] Implementar em `src/sales/checkout.rs` (`list`, `get`, `cancel`) e `src/presentation/checkout.rs` as rotas `GET /orders`, `GET /orders/{order_id}`, `POST /orders/{order_id}/cancel` com `no-store`; fazer T028 e T029 passar
- [X] T031 [P] [US4] Escrever teste (falha antes) em `tests/integration/rate_limit_api.rs` para as cotas `checkout` e `order_access` (só com `X-Order-Token`) e implementar em `src/presentation/rate_limit.rs`

**Checkpoint**: P2-35 completo.

---

## Phase 7: User Story 5 — Regras documentadas (P2)

- [X] T032 [US5] Escrever `docs/decisions/ADR-034-checkout-pedidos-e-reservas.md`: estados e transições (pedido, pagamento, reserva) e quem as dispara, expiração de 72 h e materialização lazy (D4), cancelamento e devolução do uso do cupom (altera ADR-032), repetição/idempotência e rotação do token do convidado (D5, D6), modelo de itens e totais com arredondamento (R14), snapshot sem FK reescrevível e `SET NULL` da variante (D7), número por loja (D8), **foto: não guardada** e o motivo, **altura**: obrigatória por item quando o produto exige (`requires_height`, padrão `true`, altera ADR-027), cm 50–250, salva no perfil (altera ADR-031; D9; finalidade, minimização, anonimização), convidado sem cliente no CRM, Unit of Work de composição (D2), erros estáticos (D3), cotas, logs, lacunas (sem worker; sem baixa física; Admin de pedidos no Ciclo 8; pagamento na Parte 3) e alternativas
- [X] T033 [US5] Conferir o ADR contra o domínio: cada transição permitida/proibida do ADR tem teste em `tests/unit/sales/order.rs` (completar se faltar); citar o ADR-034 em `docs/arquitetura_plano.md` §5.8 e §5.15 e resolver os parágrafos "decisão pendente da P2-31" (foto e altura) de `docs/backend_parte_2_loja.md` apontando para o ADR

---

## Phase 8: Polish & Cross-Cutting

- [X] T034 Escrever teste de arquitetura (falha antes) em `tests/integration/architecture_boundaries.rs`: `src/order_transactions.rs` não contém `FROM `, `JOIN `, `INSERT`, `UPDATE `, `DELETE` nem `sqlx::query`, nem referências a storage/media, `ShippingQuoteService` ou clientes HTTP (FR-025: nada de rede dentro da transação); fontes de `sales` continuam sem SQL alheio, sem `inventory::infrastructure`/`promotions::infrastructure`/`customers::infrastructure` e sem `shipping_`; `src/sales/order.rs` sem `sqlx`/`axum`; nenhuma fonte contém `payment` SDK/rota de gateway (busca por `mercadopago`, `/payments`); ajustar o código até passar
- [X] T035 [P] Completar `docs/openapi-public-storefront.yaml` com as 4 rotas, esquemas (OrderDetail, OrderSummary, CheckoutRequest/Response), cabeçalhos (`Idempotency-Key`, `X-Cart-Token`, `X-Order-Token`), erros refinados e exemplos; validar com `python scripts/validate-openapi.py`
- [X] T036 [P] Atualizar `README.md` com o comando do novo teste (`cargo test --locked --test checkout_api`) e pré-requisitos
- [X] T037 Rodar os cenários de `specs/008-checkout-orders/quickstart.md` e todos os gates do CI: `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo check --locked`, `cargo test --locked`, `cargo audit`, `python scripts/validate-openapi.py`; corrigir falhas na mesma fatia
- [X] T038 Marcar `[x]` em P2-31..P2-35 de `docs/backend_parte_2_loja.md` somente depois de T037 passar

---

## Dependencies & Execution Order

- Setup (T001–T002) → Foundational (T003–T021) → US1 (T022–T023) → US2 (T024–T025) → US3 (T026–T027) → US4 (T028–T031) → US5 (T032–T033) → Polish (T034–T038).
- Na fundação: T003→T004 primeiro; T005–T006 (Catalog), T007–T008 (domínio), T009–T010 (Inventory), T011–T012 (Promotions), T013–T014 (perfil) dependem só do schema; T015–T016 dependem de T006; T017–T018 dependem de T008; T019–T020 dependem de T010, T012, T014, T016, T018; T021 depende de T018.
- US2 reusa a rota de US1; US3 prova propriedades do mesmo caminho; US4 depende de pedidos criados por US1/US2; US5 documenta o que as stories implementaram.
- Dentro de cada story: teste → implementação (TDD); domínio → aplicação → infraestrutura → HTTP.

## Parallel Opportunities

- Após T004: T005, T007, T009, T011 e T013 em paralelo (arquivos diferentes).
- T017 em paralelo com T015.
- US4: T028 e T031 em paralelo com T029.
- Polish: T035 e T036 em paralelo.

## Implementation Strategy

MVP = Setup + Foundational + US1 (gate: checkout cria pedido aguardando pagamento sem gateway). US2 e US3 completam P2-32/P2-34; US4 entrega P2-35 e a expiração; US5 fecha o aceite de P2-31. Cada checkpoint roda o teste focado da story antes de avançar.

## Phase 9: Convergence

- [X] T039 Registrar no log do checkout o motivo da recusa e o prefixo de 5 dígitos do CEP, sem dado pessoal, per plan: Design Notes/Logs e FR-032 (partial)
