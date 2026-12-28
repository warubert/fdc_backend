-- Conteúdo e edição da vitrine (Parte 2, Ciclo 1; ADR-028).
-- FKs entre tabelas que não são de cascata usam NO ACTION para que a remoção do tenant em
-- cascata continue funcionando (migration 0024).

CREATE TABLE content_store_information (
    tenant_id UUID PRIMARY KEY REFERENCES tenants (id) ON DELETE CASCADE,
    published_at TIMESTAMPTZ,
    published_by_user_id UUID REFERENCES users (id) ON DELETE RESTRICT,
    CHECK ((published_at IS NULL) = (published_by_user_id IS NULL))
);

CREATE TABLE content_store_information_versions (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    version_kind TEXT NOT NULL CHECK (version_kind IN ('draft', 'published')),
    display_name TEXT NOT NULL CHECK (char_length(display_name) BETWEEN 1 AND 120),
    description TEXT CHECK (char_length(description) <= 500),
    contact_email TEXT CHECK (
        char_length(contact_email) <= 254 AND contact_email = lower(contact_email)
    ),
    contact_phone TEXT CHECK (contact_phone ~ '^[0-9 +()-]{8,20}$'),
    address_street TEXT CHECK (char_length(address_street) <= 120),
    address_number TEXT CHECK (char_length(address_number) <= 120),
    address_complement TEXT CHECK (char_length(address_complement) <= 120),
    address_district TEXT CHECK (char_length(address_district) <= 120),
    address_city TEXT CHECK (char_length(address_city) <= 120),
    address_state TEXT CHECK (address_state IN ('AC', 'AL', 'AP', 'AM', 'BA', 'CE', 'DF', 'ES', 'GO', 'MA', 'MT', 'MS', 'MG', 'PA', 'PB', 'PR', 'PE', 'PI', 'RJ', 'RN', 'RS', 'RO', 'RR', 'SC', 'SP', 'SE', 'TO')),
    address_postal_code TEXT CHECK (address_postal_code ~ '^[0-9]{8}$'),
    instagram_url TEXT CHECK (instagram_url LIKE 'https://%' AND char_length(instagram_url) <= 2048),
    facebook_url TEXT CHECK (facebook_url LIKE 'https://%' AND char_length(facebook_url) <= 2048),
    tiktok_url TEXT CHECK (tiktok_url LIKE 'https://%' AND char_length(tiktok_url) <= 2048),
    whatsapp_url TEXT CHECK (whatsapp_url LIKE 'https://%' AND char_length(whatsapp_url) <= 2048),
    youtube_url TEXT CHECK (youtube_url LIKE 'https://%' AND char_length(youtube_url) <= 2048),
    seo_title TEXT CHECK (char_length(seo_title) <= 70),
    seo_description TEXT CHECK (char_length(seo_description) <= 160),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by_user_id UUID NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
    PRIMARY KEY (tenant_id, version_kind),
    CHECK ((address_city IS NULL) = (address_state IS NULL))
);

CREATE TABLE content_pages (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    slug TEXT NOT NULL CHECK (char_length(slug) <= 80 AND slug ~ '^[a-z0-9-]+$'),
    status TEXT NOT NULL CHECK (status IN ('draft', 'published', 'scheduled')),
    scheduled_start_at TIMESTAMPTZ,
    scheduled_end_at TIMESTAMPTZ,
    published_at TIMESTAMPTZ,
    published_by_user_id UUID REFERENCES users (id) ON DELETE RESTRICT,
    unpublished_at TIMESTAMPTZ,
    unpublished_by_user_id UUID REFERENCES users (id) ON DELETE RESTRICT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, slug),
    CONSTRAINT content_pages_schedule_start_check CHECK (
        (status = 'scheduled') = (scheduled_start_at IS NOT NULL)
    ),
    CONSTRAINT content_pages_schedule_end_check CHECK (
        scheduled_end_at IS NULL
        OR (status = 'scheduled' AND scheduled_end_at > scheduled_start_at)
    ),
    CONSTRAINT content_pages_publisher_check CHECK (
        status = 'draft' OR (published_at IS NOT NULL AND published_by_user_id IS NOT NULL)
    )
);

CREATE TABLE content_page_versions (
    page_id UUID NOT NULL,
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    version_kind TEXT NOT NULL CHECK (version_kind IN ('draft', 'published')),
    title TEXT NOT NULL CHECK (char_length(title) BETWEEN 1 AND 120),
    body TEXT NOT NULL CHECK (char_length(body) BETWEEN 1 AND 20000),
    seo_title TEXT CHECK (char_length(seo_title) <= 70),
    seo_description TEXT CHECK (char_length(seo_description) <= 160),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (page_id, version_kind),
    FOREIGN KEY (tenant_id, page_id) REFERENCES content_pages (tenant_id, id) ON DELETE CASCADE
);

CREATE TABLE content_banners (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    placement TEXT NOT NULL CHECK (placement IN ('home_hero', 'home_secondary')),
    sort_order INTEGER NOT NULL CHECK (sort_order BETWEEN 0 AND 1000),
    status TEXT NOT NULL CHECK (status IN ('draft', 'published', 'scheduled')),
    scheduled_start_at TIMESTAMPTZ,
    scheduled_end_at TIMESTAMPTZ,
    published_at TIMESTAMPTZ,
    published_by_user_id UUID REFERENCES users (id) ON DELETE RESTRICT,
    unpublished_at TIMESTAMPTZ,
    unpublished_by_user_id UUID REFERENCES users (id) ON DELETE RESTRICT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    CONSTRAINT content_banners_schedule_start_check CHECK (
        (status = 'scheduled') = (scheduled_start_at IS NOT NULL)
    ),
    CONSTRAINT content_banners_schedule_end_check CHECK (
        scheduled_end_at IS NULL
        OR (status = 'scheduled' AND scheduled_end_at > scheduled_start_at)
    ),
    CONSTRAINT content_banners_publisher_check CHECK (
        status = 'draft' OR (published_at IS NOT NULL AND published_by_user_id IS NOT NULL)
    )
);

CREATE TABLE content_banner_versions (
    banner_id UUID NOT NULL,
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    version_kind TEXT NOT NULL CHECK (version_kind IN ('draft', 'published')),
    title TEXT NOT NULL CHECK (char_length(title) BETWEEN 1 AND 120),
    subtitle TEXT CHECK (char_length(subtitle) <= 500),
    target_url TEXT CHECK (char_length(target_url) <= 2048),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (banner_id, version_kind),
    FOREIGN KEY (tenant_id, banner_id)
        REFERENCES content_banners (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX content_pages_tenant_created_index ON content_pages (tenant_id, created_at DESC, id);
CREATE INDEX content_banners_tenant_order_index
    ON content_banners (tenant_id, placement, sort_order, created_at, id);
CREATE INDEX content_page_versions_tenant_index ON content_page_versions (tenant_id, page_id);
CREATE INDEX content_banner_versions_tenant_index
    ON content_banner_versions (tenant_id, banner_id);

CREATE TABLE storefront_settings (
    tenant_id UUID PRIMARY KEY REFERENCES tenants (id) ON DELETE CASCADE,
    is_open BOOLEAN NOT NULL DEFAULT FALSE,
    currency TEXT NOT NULL DEFAULT 'BRL' CHECK (currency = 'BRL'),
    timezone TEXT NOT NULL DEFAULT 'America/Sao_Paulo',
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by_user_id UUID NOT NULL REFERENCES users (id) ON DELETE RESTRICT
);

CREATE TABLE storefront_domains (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    hostname TEXT NOT NULL UNIQUE CHECK (
        hostname = lower(hostname) AND char_length(hostname) BETWEEN 4 AND 253
    ),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'verified')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by_user_id UUID NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
    UNIQUE (tenant_id, id)
);

CREATE TABLE storefront_collections (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 120),
    slug TEXT NOT NULL CHECK (char_length(slug) <= 80 AND slug ~ '^[a-z0-9-]+$'),
    description TEXT CHECK (char_length(description) <= 500),
    status TEXT NOT NULL CHECK (status IN ('draft', 'published')),
    published_at TIMESTAMPTZ,
    published_by_user_id UUID REFERENCES users (id) ON DELETE RESTRICT,
    unpublished_at TIMESTAMPTZ,
    unpublished_by_user_id UUID REFERENCES users (id) ON DELETE RESTRICT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, slug),
    CHECK (
        status = 'draft' OR (published_at IS NOT NULL AND published_by_user_id IS NOT NULL)
    )
);

CREATE TABLE storefront_collection_products (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    collection_id UUID NOT NULL,
    product_id UUID NOT NULL,
    position INTEGER NOT NULL CHECK (position >= 0),
    added_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (collection_id, product_id),
    UNIQUE (collection_id, position) DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY (tenant_id, collection_id)
        REFERENCES storefront_collections (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, product_id)
        REFERENCES catalog_products (tenant_id, id) ON DELETE NO ACTION
);

CREATE TABLE storefront_homepages (
    tenant_id UUID PRIMARY KEY REFERENCES tenants (id) ON DELETE CASCADE,
    status TEXT NOT NULL CHECK (status IN ('draft', 'published')),
    published_at TIMESTAMPTZ,
    published_by_user_id UUID REFERENCES users (id) ON DELETE RESTRICT,
    unpublished_at TIMESTAMPTZ,
    unpublished_by_user_id UUID REFERENCES users (id) ON DELETE RESTRICT,
    CHECK (
        status = 'draft' OR (published_at IS NOT NULL AND published_by_user_id IS NOT NULL)
    )
);

CREATE TABLE storefront_homepage_sections (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    version_kind TEXT NOT NULL CHECK (version_kind IN ('draft', 'published')),
    position INTEGER NOT NULL CHECK (position >= 0),
    kind TEXT NOT NULL CHECK (
        kind IN ('hero_banners', 'featured_collection', 'featured_products', 'text')
    ),
    banner_placement TEXT CHECK (banner_placement IN ('home_hero', 'home_secondary')),
    collection_id UUID,
    title TEXT CHECK (char_length(title) <= 120),
    body TEXT CHECK (char_length(body) BETWEEN 1 AND 20000),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, version_kind, position) DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY (tenant_id, collection_id)
        REFERENCES storefront_collections (tenant_id, id) ON DELETE NO ACTION,
    CHECK ((kind = 'hero_banners') = (banner_placement IS NOT NULL)),
    CHECK ((kind = 'featured_collection') = (collection_id IS NOT NULL)),
    CHECK ((kind = 'text') = (body IS NOT NULL)),
    CHECK (kind <> 'hero_banners' OR title IS NULL)
);

CREATE TABLE storefront_homepage_section_products (
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    section_id UUID NOT NULL,
    product_id UUID NOT NULL,
    position INTEGER NOT NULL CHECK (position >= 0),
    PRIMARY KEY (section_id, product_id),
    UNIQUE (section_id, position) DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY (tenant_id, section_id)
        REFERENCES storefront_homepage_sections (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, product_id)
        REFERENCES catalog_products (tenant_id, id) ON DELETE NO ACTION
);

CREATE INDEX storefront_domains_tenant_index ON storefront_domains (tenant_id, created_at, id);
CREATE INDEX storefront_collections_tenant_created_index
    ON storefront_collections (tenant_id, created_at DESC, id);
CREATE INDEX storefront_collection_products_tenant_product_index
    ON storefront_collection_products (tenant_id, product_id);
CREATE INDEX storefront_homepage_sections_tenant_collection_index
    ON storefront_homepage_sections (tenant_id, collection_id);
CREATE INDEX storefront_homepage_section_products_tenant_product_index
    ON storefront_homepage_section_products (tenant_id, product_id);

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
            'storefront.domain.removed'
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
            'store_domain'
        )
    );
