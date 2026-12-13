CREATE TABLE customers (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (btrim(name) <> '' AND char_length(name) <= 160),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'anonymized')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    anonymized_at TIMESTAMPTZ,
    UNIQUE (tenant_id, id),
    CHECK ((status = 'anonymized') = (anonymized_at IS NOT NULL))
);

CREATE INDEX customers_tenant_name_idx
    ON customers (tenant_id, lower(name), id)
    WHERE status = 'active';

CREATE INDEX customers_tenant_status_name_idx
    ON customers (tenant_id, status, lower(name), id);

CREATE TABLE customers_contacts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL,
    customer_id UUID NOT NULL,
    contact_kind TEXT NOT NULL CHECK (contact_kind IN ('email', 'phone')),
    value TEXT NOT NULL CHECK (
        btrim(value) <> '' AND
        ((contact_kind = 'email' AND char_length(value) <= 254) OR
         (contact_kind = 'phone' AND char_length(value) <= 50))
    ),
    is_primary BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, customer_id)
        REFERENCES customers (tenant_id, id) ON DELETE CASCADE,
    UNIQUE (tenant_id, customer_id, contact_kind, value)
);

CREATE UNIQUE INDEX customers_contacts_tenant_email_unique
    ON customers_contacts (tenant_id, lower(value))
    WHERE contact_kind = 'email';

CREATE UNIQUE INDEX customers_contacts_primary_unique
    ON customers_contacts (tenant_id, customer_id, contact_kind)
    WHERE is_primary;

CREATE INDEX customers_contacts_tenant_customer_idx
    ON customers_contacts (tenant_id, customer_id, contact_kind, id);

CREATE TABLE customers_addresses (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL,
    customer_id UUID NOT NULL,
    label TEXT NOT NULL CHECK (btrim(label) <> '' AND char_length(label) <= 40),
    street TEXT NOT NULL CHECK (btrim(street) <> '' AND char_length(street) <= 200),
    complement TEXT CHECK (
        complement IS NULL OR (btrim(complement) <> '' AND char_length(complement) <= 200)
    ),
    city TEXT NOT NULL CHECK (btrim(city) <> '' AND char_length(city) <= 120),
    region TEXT NOT NULL CHECK (btrim(region) <> '' AND char_length(region) <= 120),
    postal_code TEXT NOT NULL CHECK (
        btrim(postal_code) <> '' AND char_length(postal_code) <= 16
    ),
    country_code TEXT NOT NULL CHECK (country_code ~ '^[A-Z]{2}$'),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, customer_id)
        REFERENCES customers (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX customers_addresses_tenant_customer_idx
    ON customers_addresses (tenant_id, customer_id, id);
