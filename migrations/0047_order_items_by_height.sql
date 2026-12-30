-- Peças iguais para alturas diferentes (ADR-037): a variante pode repetir no pedido, uma linha por
-- altura. Sem altura continua no máximo uma linha. A reserva segue única por pedido e variante.

ALTER TABLE sales_order_items
    DROP CONSTRAINT sales_order_items_tenant_id_order_id_variant_id_key,
    ADD CONSTRAINT sales_order_items_variant_height_key
        UNIQUE (tenant_id, order_id, variant_id, height_cm);

CREATE UNIQUE INDEX sales_order_items_variant_without_height_idx
    ON sales_order_items (tenant_id, order_id, variant_id)
    WHERE height_cm IS NULL;
