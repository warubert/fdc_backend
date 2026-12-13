ALTER TABLE inventory_material_stock_movements
    DROP CONSTRAINT inventory_material_stock_movements_reason_key_check,
    ADD CONSTRAINT inventory_material_stock_movements_reason_key_check CHECK (
        reason_key IN (
            'opening_stock',
            'inventory_count',
            'damage',
            'loss',
            'internal_use',
            'return',
            'other',
            'purchase_receipt'
        )
    ),
    ADD CONSTRAINT inventory_material_stock_movements_tenant_id_id_unique
        UNIQUE (tenant_id, id);

CREATE TABLE procurement_suppliers (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (btrim(name) <> '' AND char_length(name) <= 200),
    contact_name TEXT CHECK (
        contact_name IS NULL OR (btrim(contact_name) <> '' AND char_length(contact_name) <= 200)
    ),
    email TEXT CHECK (email IS NULL OR (btrim(email) <> '' AND char_length(email) <= 254)),
    phone TEXT CHECK (phone IS NULL OR (btrim(phone) <> '' AND char_length(phone) <= 50)),
    notes TEXT CHECK (notes IS NULL OR (btrim(notes) <> '' AND char_length(notes) <= 1000)),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'inactive')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id)
);

CREATE INDEX procurement_suppliers_tenant_status_name_idx
    ON procurement_suppliers (tenant_id, status, lower(name), id);

CREATE TABLE procurement_purchase_orders (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL,
    supplier_id UUID NOT NULL,
    status TEXT NOT NULL DEFAULT 'draft' CHECK (
        status IN ('draft', 'approved', 'partially_received', 'received', 'cancelled')
    ),
    currency TEXT NOT NULL DEFAULT 'BRL' CHECK (currency = 'BRL'),
    subtotal NUMERIC NOT NULL CHECK (subtotal >= 0 AND scale(subtotal) <= 8),
    freight NUMERIC NOT NULL CHECK (freight >= 0 AND scale(freight) <= 2),
    discount NUMERIC NOT NULL CHECK (discount >= 0 AND scale(discount) <= 2),
    additional_costs NUMERIC NOT NULL CHECK (
        additional_costs >= 0 AND scale(additional_costs) <= 2
    ),
    total NUMERIC NOT NULL CHECK (total >= 0 AND scale(total) <= 8),
    created_by UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    approved_by UUID REFERENCES users(id) ON DELETE RESTRICT,
    approved_at TIMESTAMPTZ,
    cancelled_by UUID REFERENCES users(id) ON DELETE RESTRICT,
    cancelled_at TIMESTAMPTZ,
    cancellation_reason TEXT CHECK (
        cancellation_reason IS NULL OR
        (btrim(cancellation_reason) <> '' AND char_length(cancellation_reason) <= 500)
    ),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, supplier_id)
        REFERENCES procurement_suppliers (tenant_id, id) ON DELETE RESTRICT,
    CHECK (discount <= subtotal + freight + additional_costs),
    CHECK (total = subtotal + freight + additional_costs - discount),
    CHECK ((approved_by IS NULL) = (approved_at IS NULL)),
    CHECK (
        (status = 'cancelled') =
        (cancelled_by IS NOT NULL AND cancelled_at IS NOT NULL AND cancellation_reason IS NOT NULL)
    ),
    CHECK ((cancelled_by IS NULL) = (cancelled_at IS NULL)),
    CHECK ((cancelled_by IS NULL) = (cancellation_reason IS NULL))
);

CREATE INDEX procurement_orders_tenant_status_time_idx
    ON procurement_purchase_orders (tenant_id, status, created_at DESC, id);

CREATE TABLE procurement_purchase_order_items (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL,
    purchase_order_id UUID NOT NULL,
    material_id UUID NOT NULL,
    unit_code TEXT NOT NULL,
    ordered_quantity NUMERIC NOT NULL CHECK (
        ordered_quantity > 0 AND scale(ordered_quantity) <= 6
    ),
    received_quantity NUMERIC NOT NULL DEFAULT 0 CHECK (
        received_quantity >= 0 AND scale(received_quantity) <= 6 AND
        received_quantity <= ordered_quantity
    ),
    unit_cost NUMERIC NOT NULL CHECK (unit_cost >= 0 AND scale(unit_cost) <= 2),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, purchase_order_id, material_id),
    FOREIGN KEY (tenant_id, purchase_order_id)
        REFERENCES procurement_purchase_orders (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, material_id)
        REFERENCES materials (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, material_id, unit_code)
        REFERENCES materials_unit_conversions (tenant_id, material_id, unit_code)
        ON DELETE RESTRICT
);

CREATE INDEX procurement_order_items_tenant_material_idx
    ON procurement_purchase_order_items (tenant_id, material_id, purchase_order_id);

CREATE TABLE procurement_receipts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL,
    purchase_order_id UUID NOT NULL,
    idempotency_key UUID NOT NULL,
    order_status_after TEXT NOT NULL CHECK (
        order_status_after IN ('partially_received', 'received')
    ),
    actor_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    received_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, idempotency_key),
    FOREIGN KEY (tenant_id, purchase_order_id)
        REFERENCES procurement_purchase_orders (tenant_id, id) ON DELETE RESTRICT
);

CREATE INDEX procurement_receipts_tenant_order_time_idx
    ON procurement_receipts (tenant_id, purchase_order_id, received_at DESC, id);

CREATE TABLE procurement_receipt_items (
    tenant_id UUID NOT NULL,
    receipt_id UUID NOT NULL,
    purchase_order_item_id UUID NOT NULL,
    quantity NUMERIC NOT NULL CHECK (quantity > 0 AND scale(quantity) <= 6),
    inventory_movement_id UUID NOT NULL,
    PRIMARY KEY (tenant_id, receipt_id, purchase_order_item_id),
    FOREIGN KEY (tenant_id, receipt_id)
        REFERENCES procurement_receipts (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, purchase_order_item_id)
        REFERENCES procurement_purchase_order_items (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, inventory_movement_id)
        REFERENCES inventory_material_stock_movements (tenant_id, id) ON DELETE RESTRICT
);

CREATE INDEX procurement_receipt_items_tenant_order_item_idx
    ON procurement_receipt_items (tenant_id, purchase_order_item_id, receipt_id);
