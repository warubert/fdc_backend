-- Parte 2, Ciclo 7 (ADR-034): pedidos (Sales), reservas de estoque (Inventory), devolução do uso
-- de cupom (Promotions), altura no perfil (Customers) e marca "exige altura" (Catalog).

ALTER TABLE catalog_products ADD COLUMN requires_height BOOLEAN NOT NULL DEFAULT TRUE;

ALTER TABLE customers ADD COLUMN height_cm SMALLINT CHECK (height_cm BETWEEN 50 AND 250);

ALTER TABLE promotions_coupon_redemptions ADD COLUMN released_at TIMESTAMPTZ;

-- As contagens de uso só enxergam os não devolvidos.
DROP INDEX promotions_coupon_redemptions_coupon_idx;
CREATE INDEX promotions_coupon_redemptions_coupon_idx
    ON promotions_coupon_redemptions (tenant_id, coupon_id, customer_id)
    WHERE released_at IS NULL;

-- Carrinho consumido pelo checkout deixa de existir para todas as operações.
ALTER TABLE sales_carts
    ADD COLUMN checked_out_at TIMESTAMPTZ,
    ADD COLUMN checked_out_order_id UUID,
    ADD CONSTRAINT sales_carts_checked_out_together
        CHECK ((checked_out_at IS NULL) = (checked_out_order_id IS NULL)),
    ADD CONSTRAINT sales_carts_checked_out_not_merged
        CHECK (checked_out_at IS NULL OR merged_into_cart_id IS NULL);

DROP INDEX sales_carts_one_active_per_account;
CREATE UNIQUE INDEX sales_carts_one_active_per_account
    ON sales_carts (tenant_id, consumer_account_id)
    WHERE consumer_account_id IS NOT NULL AND merged_into_cart_id IS NULL
        AND checked_out_at IS NULL;

CREATE TABLE sales_order_counters (
    tenant_id UUID PRIMARY KEY REFERENCES tenants(id) ON DELETE CASCADE,
    last_number BIGINT NOT NULL CHECK (last_number >= 1)
);

-- Contato, endereço, frete e cupom são cópias: nada aqui é reescrito por mudanças posteriores.
CREATE TABLE sales_orders (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    number BIGINT NOT NULL CHECK (number >= 1),
    status TEXT NOT NULL CHECK (status IN ('awaiting_payment', 'cancelled', 'expired')),
    payment_status TEXT NOT NULL CHECK (payment_status IN ('pending', 'cancelled')),
    customer_id UUID,
    -- Sem FK: a conta é apagada na anonimização e o pedido permanece.
    consumer_account_id UUID,
    guest_cart_token_hash BYTEA CHECK (octet_length(guest_cart_token_hash) = 32),
    guest_access_token_hash BYTEA UNIQUE CHECK (octet_length(guest_access_token_hash) = 32),
    idempotency_key TEXT NOT NULL CHECK (idempotency_key ~ '^[A-Za-z0-9_-]{1,128}$'),
    request_fingerprint BYTEA NOT NULL CHECK (octet_length(request_fingerprint) = 32),
    contact_name TEXT NOT NULL CHECK (char_length(contact_name) BETWEEN 1 AND 200),
    contact_email TEXT NOT NULL CHECK (
        char_length(contact_email) BETWEEN 3 AND 254 AND position('@' in contact_email) > 0
    ),
    contact_phone TEXT CHECK (char_length(contact_phone) <= 40),
    ship_recipient_name TEXT NOT NULL,
    ship_street TEXT NOT NULL,
    ship_number TEXT NOT NULL,
    ship_complement TEXT,
    ship_district TEXT NOT NULL,
    ship_city TEXT NOT NULL,
    ship_state TEXT NOT NULL CHECK (ship_state ~ '^[A-Z]{2}$'),
    ship_postal_code TEXT NOT NULL CHECK (ship_postal_code ~ '^[0-9]{8}$'),
    ship_country TEXT NOT NULL CHECK (ship_country = 'BR'),
    delivery_method_name TEXT NOT NULL,
    delivery_fee NUMERIC(12,2) NOT NULL CHECK (delivery_fee >= 0),
    delivery_earliest_date DATE NOT NULL,
    delivery_latest_date DATE NOT NULL,
    delivery_estimate_only BOOLEAN NOT NULL CHECK (delivery_estimate_only),
    -- Sem FK: as cotações são apagadas com o carrinho.
    delivery_quote_id UUID NOT NULL,
    coupon_code TEXT,
    coupon_discount_type TEXT CHECK (coupon_discount_type IN ('percentage', 'fixed_brl')),
    coupon_discount_value NUMERIC,
    currency TEXT NOT NULL CHECK (currency = 'BRL'),
    subtotal NUMERIC(12,2) NOT NULL CHECK (subtotal >= 0),
    discount NUMERIC(12,2) NOT NULL,
    total NUMERIC(12,2) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    cancelled_at TIMESTAMPTZ,
    cancel_reason TEXT CHECK (cancel_reason IN ('consumer_requested', 'expired')),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, number),
    UNIQUE (tenant_id, idempotency_key),
    -- NO ACTION: cliente com pedido não é apagado; a remoção do tenant apaga as duas pontas.
    FOREIGN KEY (tenant_id, customer_id) REFERENCES customers (tenant_id, id),
    CHECK ((status = 'awaiting_payment') = (payment_status = 'pending')),
    CHECK ((customer_id IS NULL) = (consumer_account_id IS NULL)),
    CHECK ((customer_id IS NULL) = (guest_cart_token_hash IS NOT NULL)),
    CHECK ((customer_id IS NULL) = (guest_access_token_hash IS NOT NULL)),
    CHECK ((status = 'awaiting_payment') = (cancelled_at IS NULL)),
    CHECK ((cancelled_at IS NULL) = (cancel_reason IS NULL)),
    CHECK ((status = 'expired') = (cancel_reason IS NOT DISTINCT FROM 'expired')),
    CHECK (delivery_earliest_date <= delivery_latest_date),
    CHECK ((coupon_code IS NULL) = (coupon_discount_type IS NULL)),
    CHECK ((coupon_code IS NULL) = (coupon_discount_value IS NULL)),
    CHECK (discount >= 0 AND discount <= subtotal),
    CHECK (coupon_code IS NOT NULL OR discount = 0),
    CHECK (total = subtotal - discount + delivery_fee),
    CHECK (expires_at > created_at)
);

CREATE INDEX sales_orders_customer_idx
    ON sales_orders (tenant_id, customer_id, created_at DESC, id DESC);
CREATE INDEX sales_orders_expiring_idx
    ON sales_orders (tenant_id, expires_at) WHERE status = 'awaiting_payment';

CREATE TABLE sales_order_items (
    tenant_id UUID NOT NULL,
    order_id UUID NOT NULL,
    position SMALLINT NOT NULL CHECK (position BETWEEN 1 AND 50),
    product_id UUID,
    variant_id UUID,
    quantity INTEGER NOT NULL CHECK (quantity BETWEEN 1 AND 99),
    product_name TEXT NOT NULL,
    variant_name TEXT NOT NULL,
    sku TEXT NOT NULL,
    options JSONB NOT NULL,
    unit_price NUMERIC(12,2) NOT NULL CHECK (unit_price >= 0),
    line_subtotal NUMERIC(12,2) NOT NULL,
    line_discount NUMERIC(12,2) NOT NULL,
    line_total NUMERIC(12,2) NOT NULL,
    requires_height BOOLEAN NOT NULL,
    height_cm SMALLINT CHECK (height_cm BETWEEN 50 AND 250),
    PRIMARY KEY (tenant_id, order_id, position),
    UNIQUE (tenant_id, order_id, variant_id),
    FOREIGN KEY (tenant_id, order_id)
        REFERENCES sales_orders (tenant_id, id) ON DELETE CASCADE,
    -- Na criação, a variante é do produto e do tenant; apagada depois, só a referência some.
    FOREIGN KEY (tenant_id, product_id, variant_id)
        REFERENCES catalog_variants (tenant_id, product_id, id)
        ON DELETE SET NULL (product_id, variant_id),
    CHECK ((product_id IS NULL) = (variant_id IS NULL)),
    CHECK (line_subtotal = unit_price * quantity),
    CHECK (line_discount >= 0 AND line_discount <= line_subtotal),
    CHECK (line_total = line_subtotal - line_discount),
    CHECK (requires_height = (height_cm IS NOT NULL))
);

CREATE INDEX sales_order_items_variant_idx
    ON sales_order_items (tenant_id, product_id, variant_id);

-- A reserva não é baixa física: o saldo e os movimentos não mudam.
CREATE TABLE inventory_stock_reservations (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    variant_id UUID NOT NULL,
    reference_type TEXT NOT NULL CHECK (reference_type = 'sales_order'),
    -- Sem FK: Inventory não conhece as tabelas de Sales.
    reference_id UUID NOT NULL,
    quantity INTEGER NOT NULL CHECK (quantity BETWEEN 1 AND 99),
    created_at TIMESTAMPTZ NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    released_at TIMESTAMPTZ,
    release_reason TEXT CHECK (release_reason IN ('cancelled', 'expired')),
    UNIQUE (tenant_id, reference_type, reference_id, variant_id),
    FOREIGN KEY (tenant_id, variant_id)
        REFERENCES catalog_variants (tenant_id, id) ON DELETE CASCADE,
    CHECK ((released_at IS NULL) = (release_reason IS NULL)),
    CHECK (expires_at > created_at)
);

CREATE INDEX inventory_stock_reservations_active_idx
    ON inventory_stock_reservations (tenant_id, variant_id) WHERE released_at IS NULL;
