# Implementation Plan: Carrinho, promoções e cupons (Parte 2 — Ciclo 5)

**Branch**: `feat/parte-2-ciclo-5-carrinho-cupons` | **Date**: 2026-12-28 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/006-cart-coupons/spec.md`

## Summary

Entregar P2-21 a P2-25: novo contexto `sales` com carrinho por loja (convidado por token opaco de 256 bits em `X-Cart-Token`, guardado como hash; consumidor pela sessão do ADR-031), expiração deslizante de 30 dias, linhas únicas por variante com FK composta para `catalog_variants (tenant_id, product_id, id)`, até 99 unidades por linha e 50 linhas. Cada resposta recalcula preço efetivo atual (porta `PurchasableVariantReader` implementada pelo Storefront sobre o Catalog), suficiência de saldo por linha sem revelar quantidade (porta `StockSufficiencyReader` do Inventory) e cupom (porta `CouponEvaluator` do Promotions) com erro público único `422 coupon_not_applicable`, arredondamento half-up e distribuição por maior resto. Promotions ganha `promotions_coupon_redemptions` e a operação interna de resgate com `FOR UPDATE` na linha do cupom e idempotência por `(tenant_id, idempotency_key)`, sem rota pública; Admin passa a ver `redemption_count`. Junção do carrinho de convidado no login. ADR-032 novo, ADR-010 alterado, OpenAPI pública e de promoções atualizadas.

## Technical Context

**Language/Version**: Rust (toolchain do CI)

**Primary Dependencies**: Axum 0.8, SQLx 0.9, tokio, rust_decimal, sha2/rand via `src/credentials.rs`, async-trait, thiserror, uuid, serde, tracing. **Nenhuma dependência nova.**

**Storage**: PostgreSQL 17 — `migrations/0041_sales_carts_coupon_redemptions.sql` (3 tabelas novas; ver [data-model.md](data-model.md)).

**Testing**: unitários em `tests/unit/` via `#[path]`; integração com PostgreSQL real (`TEST_DATABASE_URL`) em `tests/integration/cart_api.rs` e `tests/integration/coupon_redemption.rs` (novos alvos `[[test]]` no `Cargo.toml`), mais `promotions_notifications_api`, `migrations` e `architecture_boundaries`; `scripts/validate-openapi.py`.

**Target Platform**: servidor Linux (monólito HTTP)

**Project Type**: web-service (backend modular)

**Performance Goals**: leitura do carrinho em número fixo de consultas (carrinho+linhas; variantes compráveis em um snapshot; suficiência de saldo em uma consulta; cupom em até duas); disponibilidade com timeout de 2 s; mutações em uma transação curta sem I/O externo.

**Constraints**: tenant só pelo resolvedor do slug; `sales` não lê tabelas `catalog_*`, `storefront_*`, `inventory_*`, `promotions_*`, `consumer_*` nem `customers*` (FKs no schema são permitidas; consultas não); Promotions não lê tabelas de Sales; preços/totais do cliente ignorados; token do carrinho, bearer e código de cupom digitado fora de logs; respostas `no-store`; sem rota pública de resgate.

**Scale/Scope**: 8 rotas públicas novas; 3 tabelas; 1 campo aditivo no Admin de cupons; carrinho ≤ 50 linhas × 99 unidades.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Princípio | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | `sales` dono de carrinho; Promotions dono de avaliação, resgate e contagem; Storefront+Catalog fornecem variante comprável por porta implementada em `storefront/infrastructure.rs` com função `*_on_connection` do Catalog (padrão ADR-030); Inventory implementa a porta de suficiência; cálculo puro no domínio `sales`/`promotions`; handlers finos | ✅ |
| II. Isolamento e autorização | Loja pelo slug; carrinho filtrado por tenant e por hash/conta; FKs compostas por tenant (variante↔produto↔tenant, conta, cupom, cliente); `404` indistinguível; sessão do consumidor da mesma loja; resposta sem estoque, custo, IDs internos | ✅ |
| III. Test-first | Cada tarefa de implementação precedida de teste que falha: domínio (cálculo, distribuição, aplicabilidade), aplicação com fakes, migration, HTTP+PostgreSQL, concorrência (adição, resgate, junção), arquitetura | ✅ |
| IV. Contratos e integridade | `/api/v1`; OpenAPI pública e Admin; `NUMERIC(12,2)`/`Decimal`, BRL explícito, arredondamento documentado; `timestamptz`; idempotência do resgate `(tenant_id, idempotency_key)` com resultado original; junção idempotente por marcação; concorrência de cupom por `FOR UPDATE` e de carrinho por lock da linha do carrinho + PK por variante; resgate guarda snapshot do desconto | ✅ |
| V. Entrega incremental e simplicidade | Só P2-21..P2-25; sem checkout, pedido, reserva, frete, promoções automáticas; sem dependências novas; resgate só interno (clarify) | ✅ |

Re-check pós-design (Fase 1): sem violações.

## Project Structure

### Documentation (this feature)

```text
specs/006-cart-coupons/
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── contracts/cart-api.md
├── checklists/requirements.md
├── decisoes-autonomas.md
└── tasks.md
```

### Source Code (repository root)

```text
migrations/0041_sales_carts_coupon_redemptions.sql  # sales_carts, sales_cart_items, promotions_coupon_redemptions

src/
├── lib.rs                               # + pub mod sales;
├── sales.rs                             # NOVO domínio: CartToken, Quantity, limites, LineState, CartSummary, price_cart, allocate_discount, merge_lines
├── sales/application.rs                 # NOVO: CartService (create, get, add_item, set_quantity, remove_item, apply_coupon, remove_coupon, merge),
│                                        # portas CartRepository, PurchasableVariantReader, StockSufficiencyReader, CouponEvaluator, ConsumerAuthenticator, StoreResolver
├── sales/infrastructure.rs              # NOVO: PgCartRepository (locks, upsert de linha, junção, expiração)
├── promotions.rs                        # normalize_code, CouponDiscount::amount_for, NotApplicableReason, Coupon::applicability, RedemptionKey
├── promotions/application.rs            # CouponEvaluationService (impl CouponEvaluator), CouponRedemptionService + porta CouponRedemptionRepository; Coupon com redemption_count na leitura admin
├── promotions/infrastructure.rs         # contagem de usos, avaliação, redeem_coupon_on_connection (FOR UPDATE + idempotência), redemption_count nas listagens
├── catalog/infrastructure.rs            # public_variants_on_connection (pares produto/variante, active, publicados, preço efetivo)
├── storefront/infrastructure.rs         # impl PurchasableVariantReader for PgStorefrontRepository (snapshot + publicações + Catalog)
├── inventory/infrastructure.rs          # impl StockSufficiencyReader for PgInventoryRepository
├── consumers/application.rs             # reutiliza authenticate() via adapter da porta ConsumerAuthenticator (sem mudar comportamento)
├── bootstrap.rs                         # CartService e serviços de Promotions no AppState
├── presentation.rs                      # + mod cart; router
├── presentation/cart.rs                 # NOVO: rotas, extração X-Cart-Token/Bearer, DTOs, no-store, limite de corpo
└── presentation/promotions.rs           # redemption_count no DTO de cupom

tests/
├── unit/sales.rs                        # NOVO domínio
├── unit/sales/application.rs            # NOVO: fakes das portas
├── unit/promotions.rs                   # aplicabilidade, amount_for, normalize_code, RedemptionKey
├── unit/promotions/application.rs       # NOVO ou ampliado: avaliação e resgate com fakes
├── integration/cart_api.rs              # NOVO (Cargo.toml [[test]])
├── integration/coupon_redemption.rs     # NOVO (Cargo.toml [[test]]): concorrência e idempotência em PostgreSQL
├── integration/promotions_notifications_api.rs  # redemption_count
├── integration/migrations.rs            # tabelas, constraints, FKs compostas, índices
└── integration/architecture_boundaries.rs       # sales ⟂ tabelas/infra de outros contextos; promotions ⟂ sales

docs/
├── decisions/ADR-032-carrinho-e-cupons.md        # NOVO
├── decisions/ADR-010-cupons-notificacoes-internas.md  # status: alterado pelo ADR-032 (contagem e resgate)
├── openapi-public-storefront.yaml                # rotas do carrinho, cartToken, esquemas e erros
├── openapi-admin-promotions.yaml                 # redemption_count
├── arquitetura_plano.md                          # §5.5/§5.15 citam ADR-032
└── backend_parte_2_loja.md                       # [x] P2-21..P2-25 só após aceite
README.md                                         # comandos dos testes novos
```

**Structure Decision**: contexto próprio `sales` para o carrinho (arquitetura §5.15), consumindo Storefront/Catalog, Inventory, Promotions e Consumers só por portas; Promotions continua dono de toda regra de cupom e do registro de uso.

## Design Notes

- **Fluxo de leitura**: handler → `CartService::get(store_slug, credential)` → resolver loja (`404`) → autenticar consumidor se houver `Authorization` (`401`) ou localizar carrinho por hash do token (filtrando `consumer_account_id IS NULL`, não mesclado, não expirado) → renovar expiração → carregar linhas → `PurchasableVariantReader` → `StockSufficiencyReader` (timeout 2 s) → `CouponEvaluator` sobre o subtotal comprável (com `customer_id` da sessão) → `price_cart` → DTO.
- **Mutações**: validação de entrada → leitura de variante comprável (fora da transação) → transação curta com `FOR UPDATE` no carrinho → mudança → commit → leitura do resumo como acima.
- **Aplicar cupom**: avaliação com o subtotal atual; `NotApplicable` → `422 coupon_not_applicable` (log do motivo, sem código), carrinho intacto; `Applicable` → grava `coupon_code` e devolve o resumo.
- **Carrinho do consumidor**: `consumer_account_id` da sessão; `customer_id` da sessão vai para o `CouponEvaluator` (limite por cliente).
- **Resgate**: `CouponRedemptionService::redeem` (transação própria) e `redeem_coupon_on_connection` para o Ciclo 7; sem handler.
- **Erros refinados novos**: `422 item_not_purchasable`, `409 cart_line_limit_reached`, `422 coupon_not_applicable`.
- **Rate limit**: fica para o P2-42 (registrado no ADR-032); limite de corpo 16 KiB.

## Complexity Tracking

Sem violações da constituição.
