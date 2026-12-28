# Implementation Plan: Checkout e pedidos sem pagamento integrado (Parte 2 — Ciclo 7)

**Branch**: `feat/parte-2-ciclo-7-checkout` | **Date**: 2026-12-28 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/008-checkout-orders/spec.md`

## Summary

Entregar P2-31 a P2-35 no contexto `sales` (arquitetura §5.15): ADR-034 com estados (pedido `awaiting_payment`/`cancelled`/`expired`; pagamento `pending`/`cancelled`; reserva ativa/liberada), transições, expiração em 72 h, cancelamento, repetição, itens/totais, decisão "sem foto no pedido" e altura obrigatória por item quando o produto exige (marca `requires_height` no Catalog, padrão `true`; cm 50–250; salva no perfil do consumidor autenticado). O checkout público `POST /checkout` (convidado por `X-Cart-Token` ou consumidor por bearer, `Idempotency-Key` obrigatório) recalcula o carrinho pelo `CartService` existente, revalida a cotação pelo Shipping através de uma porta implementada no Shipping, e grava em **uma transação curta** — via Unit of Work específico (`OrderTransactions`) implementado num módulo de composição sem SQL próprio — o pedido (número sequencial por loja, snapshots de itens, contato, endereço, frete e cupom), uma reserva de estoque por item no Inventory (lock ordenado das linhas de saldo; disponível = saldo − reservas ativas), o resgate do cupom no Promotions, o consumo do carrinho e a altura no perfil do CRM. Consulta (`GET /orders`, `GET /orders/{id}`) e cancelamento (`POST /orders/{id}/cancel`) por sessão ou `X-Order-Token`. Expiração lazy: o instante da aplicação decide disponibilidade e estado efetivo; a materialização é idempotente (por pedido na leitura/cancelamento e em lote no início do checkout). Nenhuma chamada de pagamento.

## Technical Context

**Language/Version**: Rust (toolchain fixada no repositório/CI)

**Primary Dependencies**: Axum 0.8, SQLx 0.9, tokio, rust_decimal, serde/serde_json, sha2/rand via `src/credentials.rs`, async-trait, thiserror, uuid, tracing. **Nenhuma dependência nova.**

**Storage**: PostgreSQL 17 — `migrations/0043_sales_orders_reservations.sql` (3 tabelas Sales + 1 Inventory; colunas novas em `sales_carts`, `promotions_coupon_redemptions`, `customers`, `catalog_products`; ver [data-model.md](data-model.md)). `ON DELETE SET NULL (colunas)` exige PG ≥ 15 (Compose usa 17).

**Testing**: unitários em `tests/unit/` espelhando `src/` (`tests/unit/sales/order.rs`, `tests/unit/sales/checkout.rs`, ajustes em `tests/unit/sales.rs`, `tests/unit/promotions/…`, `tests/unit/inventory/…` se houver regra pura) via `#[cfg(test)] #[path] mod tests;`; integração com PostgreSQL real (`TEST_DATABASE_URL`) em `tests/integration/checkout_api.rs` (novo alvo `[[test]]` no `Cargo.toml`) com HTTP + serviços montados com `ControlledClock` para expiração (padrão de `shipping_api.rs`), mais `migrations`, `cart_api`, `shipping_api`, `coupon_redemption`, `consumer_account_api`, `catalog_*`/`storefront_public_api` (campo `requires_height`), `rate_limit_api`, `architecture_boundaries`; `scripts/validate-openapi.py`.

**Target Platform**: servidor Linux (monólito HTTP)

**Project Type**: web-service (backend modular)

**Performance Goals**: checkout = resumo do carrinho (consultas fixas existentes) + revalidação (≤ 1 inserção de cotação) + 1 transação com nº fixo de comandos por item (lock de saldos em uma consulta, soma de reservas em uma consulta, inserções em lote por `unnest`); lote de expiração limitado a 100 pedidos.

**Constraints**: tenant só pelo slug; `sales` não usa SQL de outros contextos nem `inventory::infrastructure`/`promotions::infrastructure`/`shipping_` (teste existente); o módulo de composição `src/order_transactions.rs` não contém SQL; nenhuma rede/storage dentro da transação; instantes de comparação vêm do `Clock`; valores do cliente ignorados; respostas `no-store`; tokens, bearer, e-mail, telefone, nome e endereço fora de logs; erros no formato do ADR-016 (mensagens estáticas, sem detalhes dinâmicos).

**Scale/Scope**: 4 rotas públicas novas; 3 contratos públicos alterados (conta, catálogo, carrinho) e 1 Admin (produto); 4 tabelas novas; ≤ 50 itens por pedido.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Princípio | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | Sales dono de pedidos e do caso de uso; Inventory dono das reservas e da disponibilidade; Promotions dono dos usos (resgate/devolução); Customers dono da altura do perfil; Catalog dono de `requires_height`; Shipping dono da revalidação e implementa a porta de Sales. A transação multi-contexto é uma porta pequena de Sales (`OrderTransactions`), implementada num adapter de composição que só chama funções `*_on_connection` de cada dono (padrão do ADR-031). Domínio do pedido puro em `src/sales/order.rs`. Handlers finos | ✅ |
| II. Isolamento e autorização | Loja pelo slug; carrinho pela credencial do ADR-032; pedido pela conta da sessão ou pelo hash do `X-Order-Token`; endereço salvo só da própria conta; FKs compostas `(tenant_id, …)`; `404` indistinguível; resposta sem IDs internos/custos/saldo; cotas `checkout` e `order_access` | ✅ |
| III. Test-first | Cada tarefa de implementação precedida de teste que falha: domínio (transições, expiração efetiva, totais/arredondamento, alturas, contato/endereço, impressão), aplicação com fakes (ordem das portas, idempotência, recusas sem gravação, materialização), migration/constraints, HTTP+PostgreSQL (jornadas, snapshots, concorrência de reserva, chave repetida, corrida de carrinho, isolamento, cancelamento, expiração com relógio controlado), arquitetura e rate limit | ✅ |
| IV. Contratos e integridade | `/api/v1`; OpenAPI pública e Admin de catálogo atualizadas; `NUMERIC(12,2)` + CHECKs de coerência de totais; snapshots sem FK reescrevível; idempotência por `(tenant, Idempotency-Key)` com impressão e resultado definidos; concorrência por lock ordenado de saldos, lock do carrinho, lock do cupom (ADR-032) e `UPDATE` condicional no cancelamento/expiração | ✅ |
| V. Entrega incremental e simplicidade | Só P2-31..P2-35; sem Admin de pedidos, expedição, outbox, worker, pagamento; sem dependências novas; Unit of Work específico, não genérico | ✅ |

Re-check pós-design (Fase 1): sem violações.

## Project Structure

### Documentation (this feature)

```text
specs/008-checkout-orders/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── contracts/checkout-orders-api.md
├── checklists/requirements.md
├── decisoes-autonomas.md
└── tasks.md
```

### Source Code (repository root)

```text
migrations/0043_sales_orders_reservations.sql

src/
├── lib.rs                           # + pub mod order_transactions;
├── sales.rs                         # + pub mod order; pub mod checkout; PurchasableVariant.requires_height
├── sales/order.rs                   # NOVO domínio puro: OrderStatus/PaymentStatus/CancelReason, transições, effective_status, ORDER_TTL_HOURS,
│                                    # HeightCm, OrderContact, ShippingAddress, build_order_lines, OrderTotals, checkout_fingerprint_input
├── sales/checkout.rs                # NOVO aplicação: CheckoutService (checkout, list, get, cancel), portas OrderTransactions, OrderReader,
│                                    # CheckoutShipping, CheckoutAddressBook (endereço/perfil do consumidor), erros CheckoutError
├── sales/application.rs             # CartService: expõe o recálculo para o checkout (carrinho + resumo + identidade) sem mudar contratos; carrinho consumido = inexistente
├── sales/infrastructure.rs          # filtros checked_out_at; *_on_connection: lock/consumo do carrinho, contador, inserir pedido/itens, transições;
│                                    # leituras de pedido (por chave, por id+conta, por id+hash, lista); adapters PurchasableVariantReader (requires_height)
├── order_transactions.rs            # NOVO composição: PgOrderTransactions (place, cancel, expire_due) chamando funções de conexão de sales,
│                                    # inventory, promotions e customers; sem SQL próprio
├── inventory/infrastructure.rs      # reserve_variants_on_connection, release_reservations_on_connection; suficiência − reservas ativas (com instante)
├── inventory/application.rs         # (se preciso) tipos de reserva/erros; StockSufficiencyReader recebe o instante
├── promotions/infrastructure.rs     # redeem_on_connection (refatora redeem), release_redemption_on_connection; contagens ignoram devolvidos
├── customers/infrastructure.rs      # set_height_on_connection; altura no perfil do consumidor; anonimização zera altura
├── customers/application.rs         # ConsumerProfile com altura; update_consumer_profile aceita altura opcional
├── consumers/application.rs         # AccountView/ProfileUpdate com altura
├── catalog.rs / catalog/*           # Product.requires_height (padrão true), leitura/gravação; leitura pública do catálogo traz o campo
├── storefront/*                     # catálogo público: requires_height no DTO (dono da leitura pública)
├── shipping/infrastructure.rs       # ShippingCheckoutAdapter: impl sales::checkout::CheckoutShipping usando ShippingQuoteService::revalidate
├── consumers/infrastructure.rs      # ConsumerCheckoutAddressBook: impl sales::checkout::CheckoutAddressBook (perfil e endereço salvo via ConsumersService)
├── bootstrap.rs                     # monta CheckoutService e adapters
├── presentation.rs                  # + mod checkout
├── presentation/checkout.rs         # NOVO: POST /checkout, GET /orders, GET /orders/{id}, POST /orders/{id}/cancel; DTOs; no-store; 16 KiB
├── presentation/cart.rs             # requires_height nas linhas
├── presentation/consumer_account.rs # height_cm no GET /account e PUT /account/profile
├── presentation/catalog.rs          # requires_height no ProductRequest/resposta
├── presentation/public_storefront.rs# requires_height no produto público
└── presentation/rate_limit.rs       # cotas "checkout" e "order_access"

tests/
├── unit/sales/order.rs              # NOVO
├── unit/sales/checkout.rs           # NOVO (fakes das portas, ControlledClock)
├── unit/sales.rs                    # requires_height no resumo
├── integration/checkout_api.rs      # NOVO (Cargo.toml [[test]])
├── integration/migrations.rs        # tabelas, constraints, FKs, SET NULL, índices, cascata
├── integration/cart_api.rs          # disponível − reservas; carrinho consumido; requires_height
├── integration/coupon_redemption.rs # usos devolvidos não contam
├── integration/consumer_account_api.rs # height_cm no perfil
├── integration/(catálogo admin/público) # requires_height
├── integration/rate_limit_api.rs    # cotas novas
└── integration/architecture_boundaries.rs # order_transactions sem SQL; sales ⟂ infra alheia; domínio do pedido sem sqlx/axum

docs/
├── decisions/ADR-034-checkout-pedidos-e-reservas.md  # NOVO (altera ADR-032: devolução de uso; ADR-031: altura no perfil; ADR-027: requires_height)
├── openapi-public-storefront.yaml   # checkout, pedidos, height_cm, requires_height, erros novos
├── openapi-admin-catalog.yaml       # requires_height
├── openapi-admin-promotions.yaml    # descrição de redemption_count (usos não devolvidos)
├── arquitetura_plano.md             # §5.8/§5.15 citam ADR-034
└── backend_parte_2_loja.md          # [x] P2-31..P2-35 só após aceite; resolver os itens "decisão pendente" (foto, altura)
README.md                            # comando do teste novo
```

**Structure Decision**: Sales dono do pedido; a transação entre contextos usa uma porta específica de Sales e um adapter de composição fora de `sales/` (o teste de arquitetura proíbe Sales de importar a infraestrutura de Inventory/Promotions). O endereço salvo e o perfil chegam por porta implementada em `consumers/infrastructure.rs`; a revalidação de frete por porta implementada em `shipping/infrastructure.rs`.

## Design Notes

- **Checkout (aplicação)**: resolver loja (`404`) → se `Authorization`: autenticar (`401`) → validar corpo e chave (`422`) → procurar pedido por `(tenant, chave)`: existe → dono+impressão iguais ⇒ replay (`200`; convidado: rotação do token na mesma transação curta) ; senão `409 idempotency_key_conflict` → recalcular carrinho (`CartService`; `404` sem carrinho; `503` leitura degradada do catálogo) → `cart_not_ready` se não pronto → cupom do resumo `NotApplicable` ⇒ `422 coupon_not_applicable` → resolver endereço (inline ou salvo; `404`) e contato (perfil para autenticado) → alturas (`422`) → `expected_total` só depois do frete → `CheckoutShipping::confirm` (pode gravar nova cotação; recusas mapeadas) → montar pedido no domínio (linhas, totais, snapshot) → comparar `expected_total` (`409`) → `OrderTransactions::place(PlaceOrder)`: [expire_due da loja (≤100)] → lock do carrinho e conferência da impressão (`404`/`409 cart_changed`) → contador → inserir pedido+itens → reservar (`409 items_unavailable`, rollback) → resgatar cupom com chave `order-<uuid>` (`422 coupon_not_applicable`, rollback) → consumir carrinho → altura no perfil (autenticado) → commit. Violação de unicidade da chave ⇒ reler e aplicar a regra de replay.
- **Cancelamento**: carregar pedido por dono (`404`) → materializar expiração se vencido → domínio decide (`Cancelled` ⇒ replay; `Expired` ⇒ `409`) → `OrderTransactions::cancel` (UPDATE condicional; se 0 linhas, reler e decidir de novo).
- **Leitura**: pedido carregado por dono; se vencido e não materializado, `expire_one` idempotente; resposta pelo estado efetivo.
- **Erros refinados novos** (ADR-016): `409 idempotency_key_conflict`, `409 items_unavailable`, `409 shipping_quote_changed`, `409 checkout_total_changed`, `409 cart_changed`, `409 order_not_cancellable`, `422 cart_not_ready`, `422 shipping_method_unavailable`; reutiliza `422 coupon_not_applicable`, `422 shipping_not_available`.
- **Rate limit**: cotas `checkout` e `order_access` no limitador por endereço (ADR-015/020).
- **Logs**: `order_id`, `number`, motivo de recusa, variantes faltantes, prefixo de CEP; nada pessoal.

## Complexity Tracking

Sem violações da constituição. O adapter de composição `src/order_transactions.rs` é a menor estrutura que dá atomicidade (FR-020) respeitando o teste de fronteiras; não é um Unit of Work genérico.
