ALTER TABLE memberships
    DROP CONSTRAINT memberships_role_key_check,
    ADD CONSTRAINT memberships_role_key_check CHECK (
        role_key IN (
            'owner',
            'administrator',
            'catalog_manager',
            'materials_manager',
            'inventory_manager',
            'procurement_manager',
            'customer_manager',
            'auditor'
        )
    );

ALTER TABLE team_invitations
    DROP CONSTRAINT team_invitations_role_key_check,
    ADD CONSTRAINT team_invitations_role_key_check CHECK (
        role_key IN (
            'administrator',
            'catalog_manager',
            'materials_manager',
            'inventory_manager',
            'procurement_manager',
            'customer_manager',
            'auditor'
        )
    );

CREATE TABLE materials_units (
    code TEXT PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    dimension TEXT NOT NULL CHECK (dimension IN ('count', 'mass', 'length', 'volume')),
    UNIQUE (code, dimension)
);

INSERT INTO materials_units (code, name, dimension) VALUES
    ('unit', 'unidade', 'count'),
    ('g', 'grama', 'mass'),
    ('kg', 'quilograma', 'mass'),
    ('cm', 'centímetro', 'length'),
    ('m', 'metro', 'length'),
    ('ml', 'mililitro', 'volume'),
    ('l', 'litro', 'volume');

CREATE TABLE materials_categories (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (btrim(name) <> '' AND char_length(name) <= 100),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id)
);

CREATE UNIQUE INDEX materials_categories_tenant_name_unique
    ON materials_categories (tenant_id, lower(btrim(name)));

CREATE TABLE materials (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL,
    category_id UUID NOT NULL,
    name TEXT NOT NULL CHECK (btrim(name) <> '' AND char_length(name) <= 200),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'inactive')),
    base_unit_code TEXT NOT NULL,
    unit_dimension TEXT NOT NULL CHECK (
        unit_dimension IN ('count', 'mass', 'length', 'volume')
    ),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, id, base_unit_code, unit_dimension),
    FOREIGN KEY (tenant_id, category_id)
        REFERENCES materials_categories (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (base_unit_code, unit_dimension)
        REFERENCES materials_units (code, dimension)
);

CREATE INDEX materials_tenant_category_idx
    ON materials (tenant_id, category_id, id);

CREATE INDEX materials_tenant_status_name_idx
    ON materials (tenant_id, status, lower(name), id);

CREATE TABLE materials_unit_conversions (
    tenant_id UUID NOT NULL,
    material_id UUID NOT NULL,
    unit_code TEXT NOT NULL,
    unit_dimension TEXT NOT NULL CHECK (
        unit_dimension IN ('count', 'mass', 'length', 'volume')
    ),
    base_unit_code TEXT NOT NULL,
    is_base BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, material_id, unit_code),
    CHECK (
        (is_base AND unit_code = base_unit_code) OR
        (NOT is_base AND unit_code <> base_unit_code)
    ),
    FOREIGN KEY (tenant_id, material_id, base_unit_code, unit_dimension)
        REFERENCES materials (tenant_id, id, base_unit_code, unit_dimension)
        ON DELETE RESTRICT,
    FOREIGN KEY (unit_code, unit_dimension)
        REFERENCES materials_units (code, dimension)
);

CREATE FUNCTION materials_create_base_conversion()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    INSERT INTO materials_unit_conversions (
        tenant_id,
        material_id,
        unit_code,
        unit_dimension,
        base_unit_code,
        is_base
    ) VALUES (
        NEW.tenant_id,
        NEW.id,
        NEW.base_unit_code,
        NEW.unit_dimension,
        NEW.base_unit_code,
        TRUE
    );
    RETURN NEW;
END;
$$;

CREATE TRIGGER materials_create_base_conversion
AFTER INSERT ON materials
FOR EACH ROW
EXECUTE FUNCTION materials_create_base_conversion();

CREATE INDEX materials_unit_conversions_tenant_material_idx
    ON materials_unit_conversions (tenant_id, material_id, unit_code);

CREATE TABLE inventory_material_stock_balances (
    tenant_id UUID NOT NULL,
    location_id UUID NOT NULL,
    material_id UUID NOT NULL,
    quantity NUMERIC NOT NULL DEFAULT 0 CHECK (
        quantity >= 0 AND scale(quantity) <= 6
    ),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, location_id, material_id),
    FOREIGN KEY (tenant_id, location_id)
        REFERENCES inventory_locations (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, material_id)
        REFERENCES materials (tenant_id, id) ON DELETE RESTRICT
);

CREATE INDEX inventory_material_stock_balances_tenant_material_idx
    ON inventory_material_stock_balances (tenant_id, material_id, location_id);

CREATE TABLE inventory_material_stock_movements (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    movement_sequence BIGINT GENERATED ALWAYS AS IDENTITY UNIQUE,
    tenant_id UUID NOT NULL,
    location_id UUID NOT NULL,
    material_id UUID NOT NULL,
    movement_type TEXT NOT NULL CHECK (
        movement_type IN ('inbound', 'outbound', 'adjustment')
    ),
    quantity_delta NUMERIC NOT NULL CHECK (
        quantity_delta <> 0 AND scale(quantity_delta) <= 6 AND
        ((movement_type = 'inbound' AND quantity_delta > 0) OR
         (movement_type = 'outbound' AND quantity_delta < 0) OR
         movement_type = 'adjustment')
    ),
    input_quantity NUMERIC NOT NULL CHECK (
        input_quantity <> 0 AND scale(input_quantity) <= 6 AND
        ((movement_type = 'inbound' AND input_quantity > 0) OR
         (movement_type = 'outbound' AND input_quantity < 0) OR
         movement_type = 'adjustment')
    ),
    unit_code TEXT NOT NULL,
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
    idempotency_key UUID NOT NULL,
    note TEXT CHECK (
        note IS NULL OR (btrim(note) <> '' AND char_length(note) <= 500)
    ),
    balance_after NUMERIC NOT NULL CHECK (
        balance_after >= 0 AND scale(balance_after) <= 6
    ),
    actor_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (tenant_id, location_id)
        REFERENCES inventory_locations (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, material_id)
        REFERENCES materials (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, material_id, unit_code)
        REFERENCES materials_unit_conversions (tenant_id, material_id, unit_code)
        ON DELETE RESTRICT,
    UNIQUE (tenant_id, idempotency_key),
    CHECK (reason_key <> 'other' OR note IS NOT NULL)
);

CREATE INDEX inventory_material_stock_movements_tenant_material_sequence_idx
    ON inventory_material_stock_movements (tenant_id, material_id, movement_sequence DESC);

CREATE INDEX inventory_material_stock_movements_tenant_location_material_idx
    ON inventory_material_stock_movements (
        tenant_id,
        location_id,
        material_id,
        movement_sequence DESC
    );
