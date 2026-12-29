-- Parte 2, Ciclo 8 (ADR-035): confirmação e cancelamento pela loja (Sales), expedição única e
-- rastreio append-only (Shipping), baixa de venda (Inventory), avisos e auditoria.

ALTER TABLE sales_orders
    ADD COLUMN confirmed_at TIMESTAMPTZ,
    ADD COLUMN cancel_note TEXT,
    -- Projeção de Sales sobre a expedição do Shipping.
    ADD COLUMN fulfillment_status TEXT NOT NULL DEFAULT 'unfulfilled',
    DROP CONSTRAINT sales_orders_status_check,
    DROP CONSTRAINT sales_orders_check,
    DROP CONSTRAINT sales_orders_check4,
    DROP CONSTRAINT sales_orders_cancel_reason_check,
    ADD CONSTRAINT sales_orders_status_check CHECK (
        status IN ('awaiting_payment', 'confirmed', 'cancelled', 'expired')
    ),
    ADD CONSTRAINT sales_orders_pending_payment_check CHECK (
        (status IN ('awaiting_payment', 'confirmed')) = (payment_status = 'pending')
    ),
    ADD CONSTRAINT sales_orders_cancelled_at_check CHECK (
        (status IN ('awaiting_payment', 'confirmed')) = (cancelled_at IS NULL)
    ),
    ADD CONSTRAINT sales_orders_cancel_reason_check CHECK (
        cancel_reason IN (
            'consumer_requested',
            'expired',
            'customer_request',
            'out_of_stock',
            'payment_not_received',
            'suspected_fraud',
            'other'
        )
    ),
    ADD CONSTRAINT sales_orders_confirmed_at_check CHECK (
        CASE status
            WHEN 'confirmed' THEN confirmed_at IS NOT NULL
            WHEN 'cancelled' THEN TRUE
            ELSE confirmed_at IS NULL
        END
    ),
    ADD CONSTRAINT sales_orders_cancel_note_check CHECK (
        cancel_note IS NULL
        OR (
            btrim(cancel_note) <> ''
            AND char_length(cancel_note) <= 500
            AND cancel_reason IS NOT NULL
            AND cancel_reason NOT IN ('consumer_requested', 'expired')
        )
    ),
    ADD CONSTRAINT sales_orders_other_reason_note_check CHECK (
        cancel_reason IS DISTINCT FROM 'other' OR cancel_note IS NOT NULL
    ),
    ADD CONSTRAINT sales_orders_fulfillment_status_check CHECK (
        fulfillment_status IN ('unfulfilled', 'shipped', 'delivered', 'returned')
    ),
    ADD CONSTRAINT sales_orders_fulfilled_confirmed_check CHECK (
        fulfillment_status = 'unfulfilled' OR status = 'confirmed'
    );

CREATE INDEX sales_orders_created_idx
    ON sales_orders (tenant_id, created_at DESC, id DESC);

CREATE TABLE shipping_shipments (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- Sem FK: Shipping não conhece as tabelas de Sales.
    order_id UUID NOT NULL,
    status TEXT NOT NULL CHECK (status IN (
        'shipped', 'in_transit', 'out_for_delivery', 'delivery_failed', 'delivered', 'returned'
    )),
    carrier TEXT CHECK (btrim(carrier) <> '' AND char_length(carrier) <= 100),
    tracking_code TEXT CHECK (btrim(tracking_code) <> '' AND char_length(tracking_code) <= 100),
    shipped_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, order_id)
);

CREATE TABLE shipping_tracking_events (
    tenant_id UUID NOT NULL,
    shipment_id UUID NOT NULL,
    position SMALLINT NOT NULL CHECK (position BETWEEN 1 AND 200),
    kind TEXT NOT NULL CHECK (kind IN (
        'shipped', 'in_transit', 'out_for_delivery', 'delivery_failed', 'delivered', 'returned',
        'info_corrected'
    )),
    occurred_at TIMESTAMPTZ NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL,
    -- Texto visível ao consumidor.
    description TEXT CHECK (btrim(description) <> '' AND char_length(description) <= 500),
    carrier TEXT CHECK (btrim(carrier) <> '' AND char_length(carrier) <= 100),
    tracking_code TEXT CHECK (btrim(tracking_code) <> '' AND char_length(tracking_code) <= 100),
    actor_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    idempotency_key TEXT NOT NULL CHECK (idempotency_key ~ '^[A-Za-z0-9_-]{1,128}$'),
    PRIMARY KEY (tenant_id, shipment_id, position),
    UNIQUE (tenant_id, idempotency_key),
    FOREIGN KEY (tenant_id, shipment_id)
        REFERENCES shipping_shipments (tenant_id, id) ON DELETE CASCADE,
    CHECK ((kind = 'shipped') = (position = 1)),
    CHECK (kind IN ('shipped', 'info_corrected')
        OR (carrier IS NULL AND tracking_code IS NULL)),
    CHECK (kind <> 'info_corrected' OR carrier IS NOT NULL OR tracking_code IS NOT NULL)
);

-- O histórico só cresce; a remoção é a cascata do tenant.
CREATE FUNCTION shipping_tracking_events_are_append_only() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'tracking events are append-only';
END;
$$;

CREATE TRIGGER shipping_tracking_events_no_update
    BEFORE UPDATE ON shipping_tracking_events
    FOR EACH ROW EXECUTE FUNCTION shipping_tracking_events_are_append_only();

-- Reserva de pedido confirmado não tem prazo.
ALTER TABLE inventory_stock_reservations
    ALTER COLUMN expires_at DROP NOT NULL,
    DROP CONSTRAINT inventory_stock_reservations_release_reason_check,
    ADD CONSTRAINT inventory_stock_reservations_release_reason_check CHECK (
        release_reason IN ('cancelled', 'expired', 'fulfilled')
    );

ALTER TABLE inventory_stock_movements
    ADD COLUMN reference_type TEXT CHECK (reference_type = 'sales_order'),
    ADD COLUMN reference_id UUID,
    DROP CONSTRAINT inventory_stock_movements_reason_key_check,
    ADD CONSTRAINT inventory_stock_movements_reason_key_check CHECK (
        reason_key IN (
            'opening_stock',
            'inventory_count',
            'damage',
            'loss',
            'internal_use',
            'return',
            'other',
            'sale'
        )
    ),
    ADD CONSTRAINT inventory_stock_movements_sale_outbound_check CHECK (
        reason_key <> 'sale' OR movement_type = 'outbound'
    ),
    ADD CONSTRAINT inventory_stock_movements_reference_together_check CHECK (
        (reference_type IS NULL) = (reference_id IS NULL)
    ),
    ADD CONSTRAINT inventory_stock_movements_sale_reference_check CHECK (
        (reason_key = 'sale') = (reference_id IS NOT NULL)
    );

CREATE UNIQUE INDEX inventory_stock_movements_reference_idx
    ON inventory_stock_movements (tenant_id, reference_type, reference_id, variant_id)
    WHERE reference_type IS NOT NULL;

ALTER TABLE admin_notification_events
    DROP CONSTRAINT admin_notification_events_event_type_check,
    DROP CONSTRAINT admin_notification_events_resource_type_check,
    ADD CONSTRAINT admin_notification_events_event_type_check CHECK (
        event_type IN (
            'inventory.low_stock',
            'procurement.receipt_recorded',
            'sales.order_placed',
            'sales.order_cancelled'
        )
    ),
    ADD CONSTRAINT admin_notification_events_resource_type_check CHECK (
        resource_type IN ('variant', 'material', 'purchase_receipt', 'order')
    );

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
