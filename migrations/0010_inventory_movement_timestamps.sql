ALTER TABLE inventory_stock_movements
    ALTER COLUMN occurred_at SET DEFAULT clock_timestamp();
