-- Parte 2, Ciclo 5 (ADR-032): carrinho por loja (Sales) e registro de uso de cupom (Promotions).
-- O carrinho não guarda preço, desconto nem total: tudo é recalculado a cada leitura.

CREATE TABLE sales_carts (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- SHA-256 do token opaco do convidado; o token em claro nunca é guardado.
    token_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    consumer_account_id UUID,
    coupon_code TEXT CHECK (
        coupon_code IS NULL
        OR (coupon_code = upper(btrim(coupon_code))
            AND char_length(coupon_code) BETWEEN 1 AND 64)
    ),
    merged_into_cart_id UUID,
    merged_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_activity_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, consumer_account_id)
        REFERENCES consumer_accounts (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, merged_into_cart_id)
        REFERENCES sales_carts (tenant_id, id) ON DELETE CASCADE,
    CHECK (merged_into_cart_id <> id),
    CHECK ((merged_into_cart_id IS NULL) = (merged_at IS NULL)),
    CHECK (merged_into_cart_id IS NULL OR consumer_account_id IS NULL),
    CHECK (expires_at > created_at)
);

CREATE UNIQUE INDEX sales_carts_one_active_per_account
    ON sales_carts (tenant_id, consumer_account_id)
    WHERE consumer_account_id IS NOT NULL AND merged_into_cart_id IS NULL;

-- Apoia a cascata do carrinho de destino sobre os carrinhos mesclados nele.
CREATE INDEX sales_carts_merged_into_idx
    ON sales_carts (tenant_id, merged_into_cart_id)
    WHERE merged_into_cart_id IS NOT NULL;

CREATE TABLE sales_cart_items (
    tenant_id UUID NOT NULL,
    cart_id UUID NOT NULL,
    product_id UUID NOT NULL,
    variant_id UUID NOT NULL,
    quantity INTEGER NOT NULL CHECK (quantity BETWEEN 1 AND 99),
    added_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (tenant_id, cart_id, variant_id),
    FOREIGN KEY (tenant_id, cart_id)
        REFERENCES sales_carts (tenant_id, id) ON DELETE CASCADE,
    -- A variante pertence ao produto e ao tenant do carrinho.
    FOREIGN KEY (tenant_id, product_id, variant_id)
        REFERENCES catalog_variants (tenant_id, product_id, id) ON DELETE CASCADE
);

CREATE INDEX sales_cart_items_variant_idx
    ON sales_cart_items (tenant_id, product_id, variant_id);

-- As FKs para cupom e cliente são NO ACTION (verificadas no fim do comando): apagar um cupom ou
-- cliente com uso continua recusado, mas a remoção do tenant inteiro apaga as duas pontas.
CREATE TABLE promotions_coupon_redemptions (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    coupon_id UUID NOT NULL,
    coupon_code TEXT NOT NULL,
    customer_id UUID,
    idempotency_key TEXT NOT NULL CHECK (idempotency_key ~ '^[A-Za-z0-9_-]{1,128}$'),
    subtotal_amount NUMERIC(12,2) NOT NULL CHECK (subtotal_amount >= 0),
    discount_amount NUMERIC(12,2) NOT NULL,
    discount_type TEXT NOT NULL CHECK (discount_type IN ('percentage', 'fixed_brl')),
    discount_value NUMERIC NOT NULL CHECK (
        discount_value > 0 AND scale(discount_value) <= 2
        AND (discount_type <> 'percentage' OR discount_value <= 100)
    ),
    currency TEXT NOT NULL DEFAULT 'BRL' CHECK (currency = 'BRL'),
    redeemed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, idempotency_key),
    FOREIGN KEY (tenant_id, coupon_id)
        REFERENCES promotions_coupons (tenant_id, id),
    FOREIGN KEY (tenant_id, customer_id)
        REFERENCES customers (tenant_id, id),
    CHECK (discount_amount >= 0 AND discount_amount <= subtotal_amount)
);

CREATE INDEX promotions_coupon_redemptions_coupon_idx
    ON promotions_coupon_redemptions (tenant_id, coupon_id, customer_id);
