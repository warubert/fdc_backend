ALTER TABLE catalog_product_categories
    DROP CONSTRAINT catalog_product_categories_tenant_id_category_id_fkey,
    ADD CONSTRAINT catalog_product_categories_tenant_id_category_id_fkey
        FOREIGN KEY (tenant_id, category_id)
        REFERENCES catalog_categories (tenant_id, id) ON DELETE RESTRICT;