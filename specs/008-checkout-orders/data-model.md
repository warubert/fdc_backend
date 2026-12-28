# Data Model — Checkout e pedidos (Ciclo 7)

Migration única: `migrations/0043_sales_orders_reservations.sql`. Dinheiro `NUMERIC(12,2)` BRL; instantes `timestamptz` UTC; IDs UUID. Todas as tabelas novas levam `tenant_id` com `ON DELETE CASCADE` para `tenants` (remoção da loja apaga tudo).

## Sales (dono)

### `sales_order_counters`

| Coluna | Tipo | Regras |
|---|---|---|
| tenant_id | UUID PK | FK `tenants` cascade |
| last_number | BIGINT | `>= 1` |

### `sales_orders`

| Coluna | Tipo | Regras |
|---|---|---|
| id | UUID PK | público |
| tenant_id | UUID | FK `tenants` cascade; `UNIQUE (tenant_id, id)` |
| number | BIGINT | `>= 1`; `UNIQUE (tenant_id, number)` |
| status | TEXT | `awaiting_payment` \| `cancelled` \| `expired` |
| payment_status | TEXT | `pending` \| `cancelled`; CHECK: `status = 'awaiting_payment'` ⇔ `payment_status = 'pending'` |
| customer_id | UUID NULL | FK `(tenant_id, customer_id)` → `customers` (NO ACTION; cliente com pedido não é apagado, só anonimizado) |
| consumer_account_id | UUID NULL | sem FK (a conta é apagada na anonimização; o pedido permanece); CHECK `(customer_id IS NULL) = (consumer_account_id IS NULL)` |
| guest_cart_token_hash | BYTEA NULL | 32 bytes; preenchido só no convidado (repetição idempotente) |
| guest_access_token_hash | BYTEA NULL | 32 bytes; `UNIQUE`; CHECK: convidado ⇔ `customer_id IS NULL` ⇔ ambos os hashes presentes |
| idempotency_key | TEXT | `^[A-Za-z0-9_-]{1,128}$`; `UNIQUE (tenant_id, idempotency_key)` |
| request_fingerprint | BYTEA | 32 bytes |
| contact_name | TEXT | 1..200 |
| contact_email | TEXT | 3..254, contém `@` |
| contact_phone | TEXT NULL | ≤ 40 |
| ship_recipient_name, ship_street, ship_number, ship_complement NULL, ship_district, ship_city, ship_state, ship_postal_code, ship_country | TEXT | UF de 2 letras maiúsculas; CEP `^[0-9]{8}$`; país `BR` |
| delivery_method_name | TEXT | snapshot |
| delivery_fee | NUMERIC(12,2) | `>= 0` |
| delivery_earliest_date, delivery_latest_date | DATE | `earliest <= latest` |
| delivery_estimate_only | BOOLEAN | sempre `true` |
| delivery_quote_id | UUID | referência sem FK (cotações são apagadas com o carrinho) |
| coupon_code | TEXT NULL | snapshot; com `coupon_discount_type`, `coupon_discount_value` preenchidos juntos |
| coupon_discount_type | TEXT NULL | `percentage` \| `fixed_brl` |
| coupon_discount_value | NUMERIC NULL | |
| currency | TEXT | `BRL` |
| subtotal | NUMERIC(12,2) | `>= 0` |
| discount | NUMERIC(12,2) | `0 <= discount <= subtotal`; sem cupom ⇒ 0 |
| total | NUMERIC(12,2) | CHECK `total = subtotal - discount + delivery_fee` |
| created_at | TIMESTAMPTZ | |
| expires_at | TIMESTAMPTZ | `= created_at + 72h` (gravado pela aplicação; CHECK `expires_at > created_at`) |
| cancelled_at | TIMESTAMPTZ NULL | CHECK: preenchido ⇔ `status <> 'awaiting_payment'` |
| cancel_reason | TEXT NULL | `consumer_requested` \| `expired`; preenchido junto com `cancelled_at`; `expired` ⇔ `status = 'expired'` |

Índices: `(tenant_id, customer_id, created_at DESC, id DESC)` para a lista do consumidor; `(tenant_id, expires_at) WHERE status = 'awaiting_payment'` para a materialização da expiração.

### `sales_order_items`

| Coluna | Tipo | Regras |
|---|---|---|
| tenant_id, order_id | UUID | FK `(tenant_id, order_id)` → `sales_orders (tenant_id, id)` cascade |
| position | SMALLINT | 1..50, ordem do carrinho; PK `(tenant_id, order_id, position)` |
| product_id, variant_id | UUID NULL | FK `(tenant_id, product_id, variant_id)` → `catalog_variants (tenant_id, product_id, id)` `ON DELETE SET NULL (product_id, variant_id)`; CHECK ambos nulos ou ambos preenchidos; `UNIQUE (tenant_id, order_id, variant_id)` |
| quantity | INTEGER | 1..99 |
| product_name, variant_name, sku | TEXT | snapshot |
| options | JSONB | lista `[{name, value}]` snapshot |
| unit_price | NUMERIC(12,2) | `>= 0` |
| line_subtotal | NUMERIC(12,2) | `= unit_price * quantity` |
| line_discount | NUMERIC(12,2) | `0 <= line_discount <= line_subtotal` |
| line_total | NUMERIC(12,2) | `= line_subtotal - line_discount` |
| requires_height | BOOLEAN | snapshot da marca do produto |
| height_cm | SMALLINT NULL | 50..250; CHECK `requires_height = (height_cm IS NOT NULL)` |

Nota (FK da variante): a FK composta garante no banco que, na criação, a variante pertence ao produto e ao tenant (FR-014). Se o lojista apagar depois a variante ou o produto, o PostgreSQL 17 anula só `product_id`/`variant_id` (`SET NULL` com lista de colunas), preservando o snapshot e sem impedir a remoção no Catalog. A remoção do tenant apaga os pedidos em cascata.

### `sales_carts` (alteração)

- `checked_out_at TIMESTAMPTZ NULL`, `checked_out_order_id UUID NULL`, CHECK preenchidos juntos e `checked_out_at IS NULL OR merged_into_cart_id IS NULL`.
- Índice `sales_carts_one_active_per_account` recriado com `AND checked_out_at IS NULL`.
- Todas as leituras/mutações de carrinho ativo passam a exigir `checked_out_at IS NULL`.

## Inventory (dono)

### `inventory_stock_reservations`

| Coluna | Tipo | Regras |
|---|---|---|
| id | UUID PK | |
| tenant_id | UUID | FK `tenants` cascade |
| variant_id | UUID | FK `(tenant_id, variant_id)` → `catalog_variants (tenant_id, id)` `ON DELETE CASCADE` (como os saldos) |
| reference_type | TEXT | `sales_order` |
| reference_id | UUID | ID do pedido (sem FK); `UNIQUE (tenant_id, reference_type, reference_id, variant_id)` |
| quantity | INTEGER | 1..99 |
| created_at | TIMESTAMPTZ | |
| expires_at | TIMESTAMPTZ | `> created_at` |
| released_at | TIMESTAMPTZ NULL | |
| release_reason | TEXT NULL | `cancelled` \| `expired`; preenchido ⇔ `released_at` preenchido |

Índice: `(tenant_id, variant_id) WHERE released_at IS NULL` (soma das ativas; o filtro `expires_at > $now` usa o parâmetro da aplicação).

Disponível(variante, t) = `max(0, Σ inventory_stock_balances.quantity − Σ quantity das reservas com released_at IS NULL AND expires_at > t)`.

## Promotions (dono) — alteração

- `promotions_coupon_redemptions.released_at TIMESTAMPTZ NULL`.
- Contagens de uso (limite global, limite por cliente, `redemption_count`) passam a considerar só `released_at IS NULL`. Índice de apoio recriado parcial `WHERE released_at IS NULL`.

## Customers (dono) — alteração

- `customers.height_cm SMALLINT NULL CHECK (height_cm BETWEEN 50 AND 250)`; apagada na anonimização.

## Catalog (dono) — alteração

- `catalog_products.requires_height BOOLEAN NOT NULL DEFAULT true`.

## Domínio (Rust, sem I/O) — `src/sales/order.rs`

- `OrderStatus { AwaitingPayment, Cancelled, Expired }`, `PaymentStatus { Pending, Cancelled }`, `CancelReason { ConsumerRequested, Expired }`.
- Transições: `AwaitingPayment → Cancelled` (consumidor, antes de `expires_at`); `AwaitingPayment → Expired` (sistema, em `expires_at` ou depois). Estados finais não mudam; `cancel` em `Cancelled` é repetição idempotente (sem efeito); `cancel` em `Expired` ou vencido é `NotCancellable`. Qualquer outra transição é recusada.
- `effective_status(now)`: `AwaitingPayment` com `now >= expires_at` ⇒ `Expired` (e pagamento `Cancelled`).
- `ORDER_TTL_HOURS = 72`.
- `HeightCm` (50..=250), `OrderContact` (nome 1..200 após trim, e-mail com `@` 3..254 normalizado em minúsculas, telefone opcional ≤ 40), `ShippingAddress` (mesmas regras do endereço do consumidor, ADR-031).
- `build_order_lines(priced_cart, heights)` → linhas com snapshot, desconto por linha (reuso de `allocate_discount`), altura validada (ausente em item que exige ⇒ erro; variante fora do carrinho ou repetida ⇒ erro; altura em item que não exige ⇒ ignorada).
- `OrderTotals { subtotal, discount, delivery_fee, total }` com a regra de R14.
- `checkout_fingerprint_input(...)` texto canônico para a impressão da requisição.
