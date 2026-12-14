CREATE TABLE promotions_coupons (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    code TEXT NOT NULL CHECK (
        code = upper(btrim(code)) AND char_length(code) BETWEEN 1 AND 64
    ),
    discount_type TEXT NOT NULL CHECK (discount_type IN ('percentage', 'fixed_brl')),
    discount_value NUMERIC NOT NULL CHECK (
        discount_value > 0 AND scale(discount_value) <= 2 AND
        (discount_type <> 'percentage' OR discount_value <= 100)
    ),
    starts_at TIMESTAMPTZ,
    expires_at TIMESTAMPTZ,
    usage_limit INTEGER CHECK (usage_limit IS NULL OR usage_limit > 0),
    per_customer_limit INTEGER CHECK (
        per_customer_limit IS NULL OR per_customer_limit > 0
    ),
    priority INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL CHECK (
        status IN ('draft', 'active', 'inactive', 'archived')
    ),
    created_by_user_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, code),
    FOREIGN KEY (created_by_user_id, tenant_id)
        REFERENCES memberships (user_id, tenant_id) ON DELETE RESTRICT,
    CHECK (starts_at IS NULL OR expires_at IS NULL OR expires_at > starts_at)
);

CREATE INDEX promotions_coupons_tenant_status_priority_idx
    ON promotions_coupons (tenant_id, status, priority DESC, created_at DESC, id);

ALTER TABLE audit_events
    DROP CONSTRAINT audit_events_action_check,
    ADD CONSTRAINT audit_events_action_check CHECK (
        action IN (
            'team.invitation.created',
            'team.invitation.accepted',
            'team.invitation.delivery_failed',
            'team.member.role_changed',
            'promotions.coupon.created',
            'promotions.coupon.updated',
            'promotions.coupon.archived',
            'inventory.variant_threshold.updated',
            'inventory.variant_threshold.deleted',
            'inventory.material_threshold.updated',
            'inventory.material_threshold.deleted'
        )
    ),
    DROP CONSTRAINT audit_events_entity_type_check,
    ADD CONSTRAINT audit_events_entity_type_check CHECK (
        entity_type IN (
            'invitation',
            'membership',
            'coupon',
            'variant_stock_threshold',
            'material_stock_threshold'
        )
    );

CREATE TABLE inventory_variant_low_stock_thresholds (
    tenant_id UUID NOT NULL,
    variant_id UUID NOT NULL,
    threshold_quantity BIGINT NOT NULL CHECK (threshold_quantity >= 0),
    is_low_stock BOOLEAN NOT NULL DEFAULT FALSE,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, variant_id),
    FOREIGN KEY (tenant_id, variant_id)
        REFERENCES catalog_variants (tenant_id, id) ON DELETE CASCADE
);

CREATE TABLE inventory_material_low_stock_thresholds (
    tenant_id UUID NOT NULL,
    material_id UUID NOT NULL,
    threshold_quantity NUMERIC NOT NULL CHECK (
        threshold_quantity >= 0 AND scale(threshold_quantity) <= 6
    ),
    is_low_stock BOOLEAN NOT NULL DEFAULT FALSE,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, material_id),
    FOREIGN KEY (tenant_id, material_id)
        REFERENCES materials (tenant_id, id) ON DELETE CASCADE
);

CREATE TABLE admin_notification_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    event_key TEXT NOT NULL CHECK (
        btrim(event_key) <> '' AND char_length(event_key) <= 200
    ),
    event_type TEXT NOT NULL CHECK (
        event_type IN ('inventory.low_stock', 'procurement.receipt_recorded')
    ),
    resource_type TEXT NOT NULL CHECK (
        resource_type IN ('variant', 'material', 'purchase_receipt')
    ),
    resource_id UUID NOT NULL,
    title TEXT NOT NULL CHECK (btrim(title) <> '' AND char_length(title) <= 120),
    body TEXT NOT NULL CHECK (btrim(body) <> '' AND char_length(body) <= 500),
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, event_key)
);

CREATE TABLE admin_notifications (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL,
    event_id UUID NOT NULL,
    recipient_user_id UUID NOT NULL,
    read_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (tenant_id, event_id)
        REFERENCES admin_notification_events (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (recipient_user_id, tenant_id)
        REFERENCES memberships (user_id, tenant_id) ON DELETE CASCADE,
    UNIQUE (tenant_id, event_id, recipient_user_id)
);

CREATE INDEX admin_notifications_inbox_idx
    ON admin_notifications (tenant_id, recipient_user_id, created_at DESC, id);
