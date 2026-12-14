CREATE INDEX catalog_products_tenant_status_created_idx
    ON catalog_products (tenant_id, status, created_at DESC, id DESC);
