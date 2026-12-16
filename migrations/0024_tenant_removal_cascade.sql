-- Remoção de um tenant com insumos (ADR-007, ADR-008, ADR-018, ADR-021).
--
-- Antes desta migration, remover um tenant que tinha insumos falhava: `materials`,
-- `materials_unit_conversions` e as tabelas de estoque de insumos e de compras não
-- referenciavam `tenants` diretamente, e as FKs entre elas eram `RESTRICT`, verificadas
-- no momento em que a linha referenciada é apagada pela cascata, antes de a cascata
-- chegar às linhas que a referenciam.
--
-- 1. Cada tabela da cadeia passa a referenciar `tenants(id) ON DELETE CASCADE`.
-- 2. As FKs internas da cadeia passam de `RESTRICT` para `NO ACTION`: a verificação
--    acontece no fim do comando. A remoção isolada de um insumo, categoria, conversão,
--    local, fornecedor, pedido, item ou movimento em uso continua recusada, porque as
--    linhas que o referenciam ainda existem no fim do comando; só a remoção do tenant
--    inteiro, que apaga as duas pontas no mesmo comando, é aceita.
-- FKs para `users` não mudam.

ALTER TABLE materials
    ADD CONSTRAINT materials_tenant_id_fkey
    FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE;

ALTER TABLE materials_unit_conversions
    ADD CONSTRAINT materials_unit_conversions_tenant_id_fkey
    FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE;

ALTER TABLE inventory_material_stock_balances
    ADD CONSTRAINT inventory_material_stock_balances_tenant_id_fkey
    FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE;

ALTER TABLE inventory_material_stock_movements
    ADD CONSTRAINT inventory_material_stock_movements_tenant_id_fkey
    FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE;

ALTER TABLE inventory_material_stock_opening_valuations
    ADD CONSTRAINT inventory_material_stock_opening_valuations_tenant_id_fkey
    FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE;

ALTER TABLE inventory_material_stock_revaluations
    ADD CONSTRAINT inventory_material_stock_revaluations_tenant_id_fkey
    FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE;

ALTER TABLE inventory_material_low_stock_thresholds
    ADD CONSTRAINT inventory_material_low_stock_thresholds_tenant_id_fkey
    FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE;

ALTER TABLE procurement_purchase_orders
    ADD CONSTRAINT procurement_purchase_orders_tenant_id_fkey
    FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE;

ALTER TABLE procurement_purchase_order_items
    ADD CONSTRAINT procurement_purchase_order_items_tenant_id_fkey
    FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE;

ALTER TABLE procurement_receipts
    ADD CONSTRAINT procurement_receipts_tenant_id_fkey
    FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE;

ALTER TABLE procurement_receipt_items
    ADD CONSTRAINT procurement_receipt_items_tenant_id_fkey
    FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE;

ALTER TABLE engineering_specification_items
    DROP CONSTRAINT engineering_specification_ite_tenant_id_material_id_base_u_fkey,
    ADD CONSTRAINT engineering_specification_ite_tenant_id_material_id_base_u_fkey
    FOREIGN KEY (tenant_id, material_id, base_unit_code) REFERENCES materials_unit_conversions(tenant_id, material_id, unit_code) ON DELETE NO ACTION;

ALTER TABLE engineering_specification_items
    DROP CONSTRAINT engineering_specification_ite_tenant_id_material_id_unit_c_fkey,
    ADD CONSTRAINT engineering_specification_ite_tenant_id_material_id_unit_c_fkey
    FOREIGN KEY (tenant_id, material_id, unit_code) REFERENCES materials_unit_conversions(tenant_id, material_id, unit_code) ON DELETE NO ACTION;

ALTER TABLE engineering_specification_items
    DROP CONSTRAINT engineering_specification_items_tenant_id_material_id_fkey,
    ADD CONSTRAINT engineering_specification_items_tenant_id_material_id_fkey
    FOREIGN KEY (tenant_id, material_id) REFERENCES materials(tenant_id, id) ON DELETE NO ACTION;

ALTER TABLE inventory_material_stock_balances
    DROP CONSTRAINT inventory_material_stock_balances_tenant_id_location_id_fkey,
    ADD CONSTRAINT inventory_material_stock_balances_tenant_id_location_id_fkey
    FOREIGN KEY (tenant_id, location_id) REFERENCES inventory_locations(tenant_id, id) ON DELETE NO ACTION;

ALTER TABLE inventory_material_stock_balances
    DROP CONSTRAINT inventory_material_stock_balances_tenant_id_material_id_fkey,
    ADD CONSTRAINT inventory_material_stock_balances_tenant_id_material_id_fkey
    FOREIGN KEY (tenant_id, material_id) REFERENCES materials(tenant_id, id) ON DELETE NO ACTION;

ALTER TABLE inventory_material_stock_movements
    DROP CONSTRAINT inventory_material_stock_move_tenant_id_material_id_unit_c_fkey,
    ADD CONSTRAINT inventory_material_stock_move_tenant_id_material_id_unit_c_fkey
    FOREIGN KEY (tenant_id, material_id, unit_code) REFERENCES materials_unit_conversions(tenant_id, material_id, unit_code) ON DELETE NO ACTION;

ALTER TABLE inventory_material_stock_movements
    DROP CONSTRAINT inventory_material_stock_movements_tenant_id_location_id_fkey,
    ADD CONSTRAINT inventory_material_stock_movements_tenant_id_location_id_fkey
    FOREIGN KEY (tenant_id, location_id) REFERENCES inventory_locations(tenant_id, id) ON DELETE NO ACTION;

ALTER TABLE inventory_material_stock_movements
    DROP CONSTRAINT inventory_material_stock_movements_tenant_id_material_id_fkey,
    ADD CONSTRAINT inventory_material_stock_movements_tenant_id_material_id_fkey
    FOREIGN KEY (tenant_id, material_id) REFERENCES materials(tenant_id, id) ON DELETE NO ACTION;

ALTER TABLE materials
    DROP CONSTRAINT materials_tenant_id_category_id_fkey,
    ADD CONSTRAINT materials_tenant_id_category_id_fkey
    FOREIGN KEY (tenant_id, category_id) REFERENCES materials_categories(tenant_id, id) ON DELETE NO ACTION;

ALTER TABLE materials_unit_conversions
    DROP CONSTRAINT materials_unit_conversions_tenant_id_material_id_base_unit_fkey,
    ADD CONSTRAINT materials_unit_conversions_tenant_id_material_id_base_unit_fkey
    FOREIGN KEY (tenant_id, material_id, base_unit_code, unit_dimension) REFERENCES materials(tenant_id, id, base_unit_code, unit_dimension) ON DELETE NO ACTION;

ALTER TABLE procurement_purchase_order_items
    DROP CONSTRAINT procurement_purchase_order_it_tenant_id_material_id_unit_c_fkey,
    ADD CONSTRAINT procurement_purchase_order_it_tenant_id_material_id_unit_c_fkey
    FOREIGN KEY (tenant_id, material_id, unit_code) REFERENCES materials_unit_conversions(tenant_id, material_id, unit_code) ON DELETE NO ACTION;

ALTER TABLE procurement_purchase_order_items
    DROP CONSTRAINT procurement_purchase_order_items_tenant_id_material_id_fkey,
    ADD CONSTRAINT procurement_purchase_order_items_tenant_id_material_id_fkey
    FOREIGN KEY (tenant_id, material_id) REFERENCES materials(tenant_id, id) ON DELETE NO ACTION;

ALTER TABLE procurement_purchase_orders
    DROP CONSTRAINT procurement_purchase_orders_tenant_id_supplier_id_fkey,
    ADD CONSTRAINT procurement_purchase_orders_tenant_id_supplier_id_fkey
    FOREIGN KEY (tenant_id, supplier_id) REFERENCES procurement_suppliers(tenant_id, id) ON DELETE NO ACTION;

ALTER TABLE procurement_receipt_items
    DROP CONSTRAINT procurement_receipt_items_tenant_id_inventory_movement_id_fkey,
    ADD CONSTRAINT procurement_receipt_items_tenant_id_inventory_movement_id_fkey
    FOREIGN KEY (tenant_id, inventory_movement_id) REFERENCES inventory_material_stock_movements(tenant_id, id) ON DELETE NO ACTION;

ALTER TABLE procurement_receipt_items
    DROP CONSTRAINT procurement_receipt_items_tenant_id_purchase_order_item_id_fkey,
    ADD CONSTRAINT procurement_receipt_items_tenant_id_purchase_order_item_id_fkey
    FOREIGN KEY (tenant_id, purchase_order_item_id) REFERENCES procurement_purchase_order_items(tenant_id, id) ON DELETE NO ACTION;

ALTER TABLE procurement_receipts
    DROP CONSTRAINT procurement_receipts_tenant_id_purchase_order_id_fkey,
    ADD CONSTRAINT procurement_receipts_tenant_id_purchase_order_id_fkey
    FOREIGN KEY (tenant_id, purchase_order_id) REFERENCES procurement_purchase_orders(tenant_id, id) ON DELETE NO ACTION;

