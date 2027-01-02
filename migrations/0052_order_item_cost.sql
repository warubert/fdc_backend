-- ADR-042: cada item guarda o custo unitário da peça no dia da venda. Nulo é "sem custo
-- cadastrado", nunca zero; os pedidos anteriores ficam assim.
ALTER TABLE sales_order_items
    ADD COLUMN unit_cost NUMERIC CHECK (unit_cost > 0 AND scale(unit_cost) <= 2);
