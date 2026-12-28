-- Parte 2, Ciclo 4 (ADR-031): identidade e sessão do consumidor, separadas da identidade
-- administrativa, e endereço de entrega no perfil do CRM.

CREATE TABLE consumer_accounts (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    customer_id UUID NOT NULL,
    email TEXT NOT NULL CHECK (char_length(email) <= 254 AND position('@' in email) > 0),
    password_hash TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, customer_id),
    FOREIGN KEY (tenant_id, customer_id)
        REFERENCES customers (tenant_id, id) ON DELETE CASCADE
);

CREATE UNIQUE INDEX consumer_accounts_tenant_email_unique
    ON consumer_accounts (tenant_id, lower(email));

CREATE TABLE consumer_sessions (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL,
    account_id UUID NOT NULL,
    token_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    expires_at TIMESTAMPTZ NOT NULL,
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (tenant_id, account_id)
        REFERENCES consumer_accounts (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX consumer_sessions_account_active_idx
    ON consumer_sessions (tenant_id, account_id)
    WHERE revoked_at IS NULL;

CREATE TABLE consumer_password_reset_tokens (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL,
    account_id UUID NOT NULL,
    token_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    expires_at TIMESTAMPTZ NOT NULL,
    used_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (tenant_id, account_id)
        REFERENCES consumer_accounts (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX consumer_password_reset_tokens_pending_idx
    ON consumer_password_reset_tokens (tenant_id, account_id)
    WHERE used_at IS NULL;

-- Campos de entrega opcionais: endereços gravados pelo lojista continuam válidos.
ALTER TABLE customers_addresses
    ADD COLUMN recipient_name TEXT CHECK (
        recipient_name IS NULL
        OR (btrim(recipient_name) <> '' AND char_length(recipient_name) <= 120)
    ),
    ADD COLUMN number TEXT CHECK (
        number IS NULL OR (btrim(number) <> '' AND char_length(number) <= 20)
    ),
    ADD COLUMN district TEXT CHECK (
        district IS NULL OR (btrim(district) <> '' AND char_length(district) <= 120)
    ),
    ADD COLUMN is_default BOOLEAN NOT NULL DEFAULT FALSE;

CREATE UNIQUE INDEX customers_addresses_one_default
    ON customers_addresses (tenant_id, customer_id)
    WHERE is_default;
