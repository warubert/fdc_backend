-- Parte 3, P3-34 (ADR-039): frete pelo SuperFrete, com a tabela por região de reserva.

-- Peso e medidas do produto embalado (Catalog): os quatro ou nenhum.
ALTER TABLE catalog_products
    ADD COLUMN package_weight_grams INTEGER CHECK (package_weight_grams BETWEEN 1 AND 30000),
    ADD COLUMN package_height_cm SMALLINT CHECK (package_height_cm BETWEEN 1 AND 200),
    ADD COLUMN package_width_cm SMALLINT CHECK (package_width_cm BETWEEN 1 AND 200),
    ADD COLUMN package_length_cm SMALLINT CHECK (package_length_cm BETWEEN 1 AND 200),
    ADD CONSTRAINT catalog_products_package_complete_check CHECK (
        num_nonnulls(
            package_weight_grams, package_height_cm, package_width_cm, package_length_cm
        ) IN (0, 4)
    );

-- Na mesma linha das regras: a versão delas também cobre estas colunas.
ALTER TABLE shipping_settings
    ADD COLUMN carrier_enabled BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN carrier_origin_postal_code CHAR(8)
        CHECK (carrier_origin_postal_code ~ '^[0-9]{8}$'),
    ADD COLUMN carrier_free_shipping_min_subtotal NUMERIC(12,2)
        CHECK (carrier_free_shipping_min_subtotal >= 0),
    ADD CONSTRAINT shipping_settings_carrier_origin_check
        CHECK (NOT carrier_enabled OR carrier_origin_postal_code IS NOT NULL);

-- Conta da loja no SuperFrete. O token só existe cifrado (AES-256-GCM, 16 bytes de tag).
CREATE TABLE shipping_carrier_connections (
    tenant_id UUID PRIMARY KEY REFERENCES tenants(id) ON DELETE CASCADE,
    id UUID NOT NULL UNIQUE,
    token_nonce BYTEA NOT NULL CHECK (octet_length(token_nonce) = 12),
    token_ciphertext BYTEA NOT NULL CHECK (octet_length(token_ciphertext) > 16),
    connected_at TIMESTAMPTZ NOT NULL,
    connected_by_user_id UUID NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
    -- Preenchido quando o SuperFrete recusa o token; a loja precisa reconectar.
    rejected_at TIMESTAMPTZ
);

-- Autorização em andamento: uma por usuário e loja, de uso único.
CREATE TABLE shipping_carrier_authorizations (
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    state_hash BYTEA NOT NULL CHECK (octet_length(state_hash) = 32),
    expires_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (tenant_id, user_id)
);

-- Cotação do SuperFrete não tem região: as três colunas ou nenhuma.
ALTER TABLE shipping_quotes
    ALTER COLUMN region_name DROP NOT NULL,
    ALTER COLUMN region_postal_code_start DROP NOT NULL,
    ALTER COLUMN region_postal_code_end DROP NOT NULL,
    ADD CONSTRAINT shipping_quotes_region_complete_check CHECK (
        num_nonnulls(region_name, region_postal_code_start, region_postal_code_end) IN (0, 3)
    );

ALTER TABLE shipping_quote_options
    DROP CONSTRAINT shipping_quote_options_code_check,
    ADD CONSTRAINT shipping_quote_options_code_check CHECK (code BETWEEN 1 AND 10);

-- Auditoria da integração.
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
            'shipping.settings.updated',
            'shipping.carrier_settings.updated',
            'shipping.carrier.connected',
            'shipping.carrier.disconnected',
            'sales.order.confirmed',
            'sales.order.cancelled',
            'sales.order.shipped',
            'sales.order.tracking_added'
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
            'shipping_settings',
            'order'
        )
    );
