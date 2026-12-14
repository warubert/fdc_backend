CREATE INDEX inventory_variant_low_stock_tenant_idx
    ON inventory_variant_low_stock_thresholds (tenant_id, variant_id)
    WHERE is_low_stock;

CREATE INDEX inventory_material_low_stock_tenant_idx
    ON inventory_material_low_stock_thresholds (tenant_id, material_id)
    WHERE is_low_stock;
