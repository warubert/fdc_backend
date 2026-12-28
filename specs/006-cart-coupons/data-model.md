# Data Model — Carrinho, promoções e cupons (Parte 2, Ciclo 5)

Migration única: `migrations/0041_sales_carts_coupon_redemptions.sql`.

## Tabelas novas

### `sales_carts` (Sales)

| Coluna | Tipo | Regras |
|---|---|---|
| `id` | `UUID` PK | interno, nunca exposto |
| `tenant_id` | `UUID NOT NULL` | FK `tenants(id) ON DELETE CASCADE` |
| `token_hash` | `BYTEA NOT NULL UNIQUE` | `CHECK (octet_length(token_hash) = 32)`; SHA-256 do token opaco |
| `consumer_account_id` | `UUID NULL` | FK composta `(tenant_id, consumer_account_id) → consumer_accounts(tenant_id, id) ON DELETE CASCADE` |
| `coupon_code` | `TEXT NULL` | `CHECK (coupon_code IS NULL OR (coupon_code = upper(btrim(coupon_code)) AND char_length(coupon_code) BETWEEN 1 AND 64))`; código normalizado, reavaliado a cada leitura |
| `merged_into_cart_id` | `UUID NULL` | FK composta `(tenant_id, merged_into_cart_id) → sales_carts(tenant_id, id) ON DELETE CASCADE`; `CHECK (merged_into_cart_id <> id)` |
| `merged_at` | `TIMESTAMPTZ NULL` | `CHECK ((merged_into_cart_id IS NULL) = (merged_at IS NULL))` |
| `created_at` | `TIMESTAMPTZ NOT NULL DEFAULT now()` | |
| `last_activity_at` | `TIMESTAMPTZ NOT NULL DEFAULT now()` | |
| `expires_at` | `TIMESTAMPTZ NOT NULL` | `CHECK (expires_at > created_at)` |

- `UNIQUE (tenant_id, id)`.
- Índice único parcial `sales_carts_one_active_per_account ON (tenant_id, consumer_account_id) WHERE consumer_account_id IS NOT NULL AND merged_into_cart_id IS NULL`.
- Carrinho mesclado nunca tem conta: `CHECK (merged_into_cart_id IS NULL OR consumer_account_id IS NULL)`.

### `sales_cart_items` (Sales)

| Coluna | Tipo | Regras |
|---|---|---|
| `tenant_id` | `UUID NOT NULL` | |
| `cart_id` | `UUID NOT NULL` | FK `(tenant_id, cart_id) → sales_carts(tenant_id, id) ON DELETE CASCADE` |
| `product_id` | `UUID NOT NULL` | |
| `variant_id` | `UUID NOT NULL` | FK `(tenant_id, product_id, variant_id) → catalog_variants(tenant_id, product_id, id) ON DELETE CASCADE` — garante no banco que a variante pertence ao produto e ao tenant do carrinho |
| `quantity` | `INTEGER NOT NULL` | `CHECK (quantity BETWEEN 1 AND 99)` |
| `added_at` | `TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()` | ordem de inclusão (desempate da distribuição e da junção) |

- `PRIMARY KEY (tenant_id, cart_id, variant_id)` — uma linha por variante.
- O limite de 50 linhas é verificado sob o lock do carrinho (não há constraint de contagem).
- Não há coluna de preço, desconto ou total.

### `promotions_coupon_redemptions` (Promotions)

| Coluna | Tipo | Regras |
|---|---|---|
| `id` | `UUID` PK | |
| `tenant_id` | `UUID NOT NULL` | |
| `coupon_id` | `UUID NOT NULL` | FK `(tenant_id, coupon_id) → promotions_coupons(tenant_id, id)` (`NO ACTION`, D14) |
| `coupon_code` | `TEXT NOT NULL` | snapshot do código normalizado (comparação de idempotência) |
| `customer_id` | `UUID NULL` | FK `(tenant_id, customer_id) → customers(tenant_id, id)` (`NO ACTION`, D14) |
| `idempotency_key` | `TEXT NOT NULL` | `CHECK (idempotency_key ~ '^[A-Za-z0-9_-]{1,128}$')` |
| `subtotal_amount` | `NUMERIC(12,2) NOT NULL` | `CHECK (subtotal_amount >= 0)` |
| `discount_amount` | `NUMERIC(12,2) NOT NULL` | `CHECK (discount_amount >= 0 AND discount_amount <= subtotal_amount)` |
| `discount_type` | `TEXT NOT NULL` | `CHECK (discount_type IN ('percentage', 'fixed_brl'))` (snapshot) |
| `discount_value` | `NUMERIC NOT NULL` | `CHECK (discount_value > 0 AND scale(discount_value) <= 2 AND (discount_type <> 'percentage' OR discount_value <= 100))` (snapshot, mesma regra de `promotions_coupons`) |
| `currency` | `TEXT NOT NULL DEFAULT 'BRL'` | `CHECK (currency = 'BRL')` |
| `redeemed_at` | `TIMESTAMPTZ NOT NULL DEFAULT now()` | |

- `UNIQUE (tenant_id, idempotency_key)`.
- Índices `(tenant_id, coupon_id)` e `(tenant_id, coupon_id, customer_id)` para contagem.
- Confirmar, na implementação, que `customers` tem `UNIQUE (tenant_id, id)`; se não tiver, a migration a adiciona.

## Entidades de domínio

### Sales (`src/sales.rs`)

- `CartToken` — 64 hex minúsculos; `parse` aceita maiúsculas e normaliza; nunca `Debug` em claro.
- `Quantity` — inteiro 1..=99 (`MAX_LINE_QUANTITY`); `checked_add` respeita o máximo.
- `MAX_CART_LINES = 50`; `CART_TTL = 30 dias`.
- `CartLine { product_id, variant_id, quantity, added_at }`.
- `LineState = Purchasable | Unavailable | NotPurchasable`.
- `PricedLine` — linha + dados públicos da variante (quando comprável) + `unit_price`, `line_total`, `discount`, `total_after_discount`, `state`.
- `CartSummary { lines, subtotal, discount, total, coupon: Option<CouponState>, ready_for_checkout, availability_degraded, expires_at }`.
- `CouponState = Applied { code, discount } | NotApplicable { code }`.
- Funções puras: `price_cart(lines, variants, sufficient, coupon_discount_fn) -> CartSummary`; `allocate_discount(discount, &[(line_index, line_total)]) -> Vec<Decimal>` (maior resto, desempate por ordem); `merge_lines(account_lines, guest_lines) -> MergeOutcome { lines, capped, dropped }`.
- Erros: `SalesError::{Validation, LineLimit}`.

### Promotions (`src/promotions.rs`, acréscimos)

- `normalize_code(raw) -> Option<String>` — reaproveitada por `Coupon::new` e pela avaliação.
- `CouponDiscount::amount_for(subtotal) -> Decimal` (R7).
- `NotApplicableReason = InvalidCode | NotFound | Status | NotStarted | Expired | UsageLimitReached | RequiresCustomer | CustomerLimitReached`.
- `Coupon::applicability(now_unix, total_uses, customer_uses: Option<u32>) -> Result<(), NotApplicableReason>` — início inclusivo, fim exclusivo.
- `RedemptionKey` — 1..=128 `[A-Za-z0-9_-]`.
- `CouponRedemption { id, coupon_id, coupon_code, customer_id, idempotency_key, subtotal, discount, discount_type, discount_value, redeemed_at, replayed }`.

## Transições

- Carrinho: `ativo` → (`expirado` por tempo) | (`mesclado` por junção, terminal). Ativo de convidado → ativo da conta (junção sem carrinho da conta).
- Cupom no carrinho: `nenhum` ↔ `aplicado` (aplicar/remover); `aplicado` → exibido como `not_applicable` na leitura quando a avaliação falha (o código continua gravado até o consumidor remover ou trocar).
- Resgate: imutável depois de inserido.
