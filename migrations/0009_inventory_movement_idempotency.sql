ALTER TABLE inventory_stock_movements
    ADD COLUMN idempotency_key UUID NOT NULL DEFAULT gen_random_uuid();

ALTER TABLE inventory_stock_movements
    ALTER COLUMN idempotency_key DROP DEFAULT;

CREATE UNIQUE INDEX inventory_stock_movements_tenant_idempotency_unique
    ON inventory_stock_movements (tenant_id, idempotency_key);
