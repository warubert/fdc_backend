-- Publicação de produto na vitrine e catálogo público (Parte 2, Ciclo 3; ADR-030).
-- A linha existe só enquanto o produto está publicado; o histórico fica em audit_events.
-- Nenhum produto existente nasce publicado.

-- Busca pública sem acentos. A extensão fica em `public` para valer em qualquer search_path,
-- e o código chama `public.unaccent`. Se ela já existe em outro schema, `IF NOT EXISTS` não a
-- moveria e a busca falharia só em produção: a migration recusa.
DO $$
DECLARE
    installed_schema name;
BEGIN
    SELECT n.nspname INTO installed_schema
    FROM pg_extension e JOIN pg_namespace n ON n.oid = e.extnamespace
    WHERE e.extname = 'unaccent';
    IF installed_schema IS NOT NULL AND installed_schema <> 'public' THEN
        RAISE EXCEPTION 'extension unaccent is installed in schema %, but schema public is required',
            installed_schema
            USING HINT = 'Run ALTER EXTENSION unaccent SET SCHEMA public before this migration.';
    END IF;
END
$$;
CREATE EXTENSION IF NOT EXISTS unaccent WITH SCHEMA public;

CREATE TABLE storefront_product_publications (
    tenant_id UUID NOT NULL,
    product_id UUID NOT NULL,
    published_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    published_by_user_id UUID NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
    PRIMARY KEY (tenant_id, product_id),
    FOREIGN KEY (tenant_id, product_id)
        REFERENCES catalog_products (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX storefront_product_publications_tenant_published_index
    ON storefront_product_publications (tenant_id, published_at DESC, product_id DESC);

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
            'storefront.product.unpublished'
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
            'product'
        )
    );
