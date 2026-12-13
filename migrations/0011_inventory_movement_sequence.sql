CREATE SEQUENCE inventory_stock_movements_sequence;

ALTER TABLE inventory_stock_movements
    ADD COLUMN movement_sequence BIGINT;

WITH sequenced_movements AS (
    SELECT
        id,
        row_number() OVER (
            PARTITION BY tenant_id, variant_id
            ORDER BY occurred_at, id
        ) AS movement_sequence
    FROM inventory_stock_movements
)
UPDATE inventory_stock_movements AS movement
SET movement_sequence = sequenced_movements.movement_sequence
FROM sequenced_movements
WHERE movement.id = sequenced_movements.id;

SELECT setval(
    'inventory_stock_movements_sequence',
    COALESCE((SELECT max(movement_sequence) FROM inventory_stock_movements), 0) + 1,
    false
);

ALTER TABLE inventory_stock_movements
    ALTER COLUMN movement_sequence SET DEFAULT nextval('inventory_stock_movements_sequence'),
    ALTER COLUMN movement_sequence SET NOT NULL;

ALTER SEQUENCE inventory_stock_movements_sequence
    OWNED BY inventory_stock_movements.movement_sequence;

DROP INDEX inventory_stock_movements_tenant_variant_time_idx;

CREATE UNIQUE INDEX inventory_stock_movements_tenant_variant_sequence_unique
    ON inventory_stock_movements (tenant_id, variant_id, movement_sequence DESC);
