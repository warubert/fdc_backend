CREATE TABLE catalog_products (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    slug TEXT NOT NULL CHECK (btrim(slug) <> ''),
    status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'active', 'archived')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id)
);

CREATE UNIQUE INDEX catalog_products_tenant_slug_unique
    ON catalog_products (tenant_id, lower(btrim(slug)));

CREATE TABLE catalog_categories (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    slug TEXT NOT NULL CHECK (btrim(slug) <> ''),
    parent_category_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    CHECK (parent_category_id IS NULL OR parent_category_id <> id),
    FOREIGN KEY (tenant_id, parent_category_id)
        REFERENCES catalog_categories (tenant_id, id) ON DELETE RESTRICT
);

CREATE UNIQUE INDEX catalog_categories_tenant_slug_unique
    ON catalog_categories (tenant_id, lower(btrim(slug)));

CREATE INDEX catalog_categories_tenant_parent_idx
    ON catalog_categories (tenant_id, parent_category_id);

CREATE TABLE catalog_product_categories (
    tenant_id UUID NOT NULL,
    product_id UUID NOT NULL,
    category_id UUID NOT NULL,
    PRIMARY KEY (tenant_id, product_id, category_id),
    FOREIGN KEY (tenant_id, product_id)
        REFERENCES catalog_products (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, category_id)
        REFERENCES catalog_categories (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX catalog_product_categories_tenant_category_idx
    ON catalog_product_categories (tenant_id, category_id, product_id);

CREATE TABLE catalog_variants (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL,
    product_id UUID NOT NULL,
    sku TEXT NOT NULL CHECK (btrim(sku) <> ''),
    option_signature TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, product_id, id),
    FOREIGN KEY (tenant_id, product_id)
        REFERENCES catalog_products (tenant_id, id) ON DELETE CASCADE
);

CREATE UNIQUE INDEX catalog_variants_tenant_sku_unique
    ON catalog_variants (tenant_id, lower(btrim(sku)));

CREATE UNIQUE INDEX catalog_variants_product_options_unique
    ON catalog_variants (tenant_id, product_id, option_signature);

CREATE INDEX catalog_variants_tenant_product_idx
    ON catalog_variants (tenant_id, product_id, id);

CREATE TABLE catalog_variant_options (
    tenant_id UUID NOT NULL,
    product_id UUID NOT NULL,
    variant_id UUID NOT NULL,
    option_name TEXT NOT NULL CHECK (btrim(option_name) <> ''),
    option_value TEXT NOT NULL CHECK (btrim(option_value) <> ''),
    option_name_key TEXT NOT NULL CHECK (option_name_key = lower(btrim(option_name_key))),
    option_value_key TEXT NOT NULL CHECK (option_value_key = lower(btrim(option_value_key))),
    PRIMARY KEY (tenant_id, variant_id, option_name_key),
    FOREIGN KEY (tenant_id, product_id, variant_id)
        REFERENCES catalog_variants (tenant_id, product_id, id) ON DELETE CASCADE
);

CREATE INDEX catalog_variant_options_tenant_product_idx
    ON catalog_variant_options (tenant_id, product_id, variant_id);

CREATE TABLE pricing_product_prices (
    tenant_id UUID NOT NULL,
    variant_id UUID NOT NULL,
    amount NUMERIC NOT NULL CHECK (amount >= 0 AND scale(amount) <= 2),
    currency TEXT NOT NULL CHECK (currency = 'BRL'),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, variant_id),
    FOREIGN KEY (tenant_id, variant_id)
        REFERENCES catalog_variants (tenant_id, id) ON DELETE CASCADE
);