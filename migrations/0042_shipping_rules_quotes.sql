-- Parte 2, Ciclo 6 (ADR-033): regras de entrega por loja e cotações de frete (Shipping).
-- As regras são substituídas por inteiro; a cotação é um snapshot imutável.

CREATE TABLE shipping_settings (
    tenant_id UUID PRIMARY KEY REFERENCES tenants(id) ON DELETE CASCADE,
    version BIGINT NOT NULL CHECK (version >= 1),
    preparation_days SMALLINT NOT NULL CHECK (preparation_days BETWEEN 0 AND 30),
    updated_at TIMESTAMPTZ NOT NULL,
    updated_by_user_id UUID NOT NULL REFERENCES users (id) ON DELETE RESTRICT
);

CREATE TABLE shipping_regions (
    tenant_id UUID NOT NULL REFERENCES shipping_settings (tenant_id) ON DELETE CASCADE,
    id UUID NOT NULL,
    position SMALLINT NOT NULL CHECK (position BETWEEN 0 AND 199),
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80 AND name = btrim(name)),
    postal_code_start CHAR(8) NOT NULL CHECK (postal_code_start ~ '^[0-9]{8}$'),
    postal_code_end CHAR(8) NOT NULL CHECK (postal_code_end ~ '^[0-9]{8}$'),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, position),
    UNIQUE (tenant_id, name),
    CHECK (postal_code_start <= postal_code_end)
);

CREATE INDEX shipping_regions_postal_code_idx
    ON shipping_regions (tenant_id, postal_code_start, postal_code_end);

CREATE TABLE shipping_methods (
    tenant_id UUID NOT NULL,
    region_id UUID NOT NULL,
    position SMALLINT NOT NULL CHECK (position BETWEEN 1 AND 5),
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 60 AND name = btrim(name)),
    fee NUMERIC(12,2) NOT NULL CHECK (fee >= 0),
    free_shipping_min_subtotal NUMERIC(12,2) CHECK (free_shipping_min_subtotal >= 0),
    transit_min_days SMALLINT NOT NULL,
    transit_max_days SMALLINT NOT NULL,
    PRIMARY KEY (tenant_id, region_id, position),
    UNIQUE (tenant_id, region_id, name),
    FOREIGN KEY (tenant_id, region_id)
        REFERENCES shipping_regions (tenant_id, id) ON DELETE CASCADE,
    CHECK (transit_min_days >= 0 AND transit_min_days <= transit_max_days
           AND transit_max_days <= 60)
);

-- Cotações só são inseridas e lidas; nunca atualizadas.
CREATE TABLE shipping_quotes (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    cart_id UUID NOT NULL,
    postal_code CHAR(8) NOT NULL CHECK (postal_code ~ '^[0-9]{8}$'),
    region_name TEXT NOT NULL,
    region_postal_code_start CHAR(8) NOT NULL,
    region_postal_code_end CHAR(8) NOT NULL,
    preparation_days SMALLINT NOT NULL CHECK (preparation_days BETWEEN 0 AND 30),
    rules_version BIGINT NOT NULL CHECK (rules_version >= 1),
    timezone TEXT NOT NULL,
    utc_offset_minutes SMALLINT NOT NULL,
    subtotal_after_discount NUMERIC(12,2) NOT NULL CHECK (subtotal_after_discount >= 0),
    cart_fingerprint BYTEA NOT NULL CHECK (octet_length(cart_fingerprint) = 32),
    issued_at TIMESTAMPTZ NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, cart_id)
        REFERENCES sales_carts (tenant_id, id) ON DELETE CASCADE,
    CHECK (expires_at > issued_at)
);

CREATE INDEX shipping_quotes_cart_idx
    ON shipping_quotes (tenant_id, cart_id, issued_at DESC);

CREATE TABLE shipping_quote_options (
    tenant_id UUID NOT NULL,
    quote_id UUID NOT NULL,
    code SMALLINT NOT NULL CHECK (code BETWEEN 1 AND 5),
    name TEXT NOT NULL,
    configured_fee NUMERIC(12,2) NOT NULL CHECK (configured_fee >= 0),
    free_shipping_min_subtotal NUMERIC(12,2) CHECK (free_shipping_min_subtotal >= 0),
    fee NUMERIC(12,2) NOT NULL CHECK (fee >= 0),
    free_shipping_applied BOOLEAN NOT NULL,
    transit_min_days SMALLINT NOT NULL,
    transit_max_days SMALLINT NOT NULL,
    min_days SMALLINT NOT NULL,
    max_days SMALLINT NOT NULL,
    earliest_date DATE NOT NULL,
    latest_date DATE NOT NULL,
    PRIMARY KEY (tenant_id, quote_id, code),
    FOREIGN KEY (tenant_id, quote_id)
        REFERENCES shipping_quotes (tenant_id, id) ON DELETE CASCADE,
    CHECK (fee = 0 OR NOT free_shipping_applied),
    CHECK (transit_min_days >= 0 AND transit_min_days <= transit_max_days
           AND transit_max_days <= 60),
    CHECK (min_days >= 0 AND min_days <= max_days AND max_days <= 90),
    CHECK (earliest_date <= latest_date)
);

-- Auditoria da configuração de entrega.
ALTER TABLE audit_events
    DROP CONSTRAINT audit_events_action_check,
    ADD CONSTRAINT audit_events_action_check CHECK (
        action IN (
            'team.invitation.created',
            'team.invitation.accepted',
            'team.invitation.delivery_failed',
            'team.member.role_changed',
            'team.member.removed',
            'promotions.coupon.created',
            'promotions.coupon.updated',
            'promotions.coupon.archived',
            'inventory.variant_threshold.updated',
            'inventory.variant_threshold.deleted',
            'inventory.material_threshold.updated',
            'inventory.material_threshold.deleted',
            'content.store_information.published',
            'content.page.published',
            'content.page.scheduled',
            'content.page.unpublished',
            'content.banner.published',
            'content.banner.scheduled',
            'content.banner.unpublished',
            'storefront.collection.published',
            'storefront.collection.unpublished',
            'storefront.homepage.published',
            'storefront.homepage.unpublished',
            'storefront.settings.updated',
            'storefront.domain.registered',
            'storefront.domain.removed',
            'storefront.product.published',
            'storefront.product.unpublished',
            'shipping.settings.updated'
        )
    ),
    DROP CONSTRAINT audit_events_entity_type_check,
    ADD CONSTRAINT audit_events_entity_type_check CHECK (
        entity_type IN (
            'invitation',
            'membership',
            'coupon',
            'variant_stock_threshold',
            'material_stock_threshold',
            'store_information',
            'content_page',
            'banner',
            'collection',
            'homepage',
            'storefront_settings',
            'store_domain',
            'product',
            'shipping_settings'
        )
    );
