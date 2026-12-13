CREATE TABLE inventory_locations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL UNIQUE REFERENCES tenants(id) ON DELETE CASCADE,
    name TEXT NOT NULL DEFAULT 'Principal' CHECK (btrim(name) <> ''),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id)
);

INSERT INTO inventory_locations (tenant_id)
SELECT id FROM tenants
ON CONFLICT (tenant_id) DO NOTHING;

CREATE FUNCTION inventory_create_default_location()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    INSERT INTO inventory_locations (tenant_id) VALUES (NEW.id);
    RETURN NEW;
END;
$$;

CREATE TRIGGER tenants_create_default_inventory_location
AFTER INSERT ON tenants
FOR EACH ROW
EXECUTE FUNCTION inventory_create_default_location();

CREATE TABLE inventory_stock_balances (
    tenant_id UUID NOT NULL,
    location_id UUID NOT NULL,
    variant_id UUID NOT NULL,
    quantity BIGINT NOT NULL DEFAULT 0 CHECK (quantity >= 0),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, location_id, variant_id),
    FOREIGN KEY (tenant_id, location_id)
        REFERENCES inventory_locations (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, variant_id)
        REFERENCES catalog_variants (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX inventory_stock_balances_tenant_variant_idx
    ON inventory_stock_balances (tenant_id, variant_id, location_id);

CREATE TABLE inventory_stock_movements (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL,
    location_id UUID NOT NULL,
    variant_id UUID NOT NULL,
    movement_type TEXT NOT NULL CHECK (
        movement_type IN ('inbound', 'outbound', 'adjustment')
    ),
    quantity_delta BIGINT NOT NULL CHECK (
        quantity_delta <> 0 AND
        ((movement_type = 'inbound' AND quantity_delta > 0) OR
         (movement_type = 'outbound' AND quantity_delta < 0) OR
         movement_type = 'adjustment')
    ),
    reason_key TEXT NOT NULL CHECK (
        reason_key IN (
            'opening_stock',
            'inventory_count',
            'damage',
            'loss',
            'internal_use',
            'return',
            'other'
        )
    ),
    note TEXT CHECK (
        note IS NULL OR (btrim(note) <> '' AND char_length(note) <= 500)
    ),
    balance_after BIGINT NOT NULL CHECK (balance_after >= 0),
    actor_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (tenant_id, location_id)
        REFERENCES inventory_locations (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, variant_id)
        REFERENCES catalog_variants (tenant_id, id) ON DELETE CASCADE,
    CHECK (reason_key <> 'other' OR note IS NOT NULL)
);

CREATE INDEX inventory_stock_movements_tenant_variant_time_idx
    ON inventory_stock_movements (tenant_id, variant_id, occurred_at DESC, id DESC);

CREATE INDEX inventory_stock_movements_tenant_location_variant_time_idx
    ON inventory_stock_movements (
        tenant_id,
        location_id,
        variant_id,
        occurred_at DESC,
        id DESC
    );
