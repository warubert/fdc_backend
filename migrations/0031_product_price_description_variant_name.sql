-- Simplificação (ADR-027, ciclo R3): o produto ganha descrição e preço; a variante ganha nome e
-- preço próprio opcional, que substitui o do produto. O preço sai do contexto Pricing e passa a
-- ser do Catalog, em BRL com no máximo duas casas e nunca negativo.

-- 1. Produto: descrição opcional e preço opcional (exigido na ativação pelo domínio).
ALTER TABLE catalog_products
    ADD COLUMN description TEXT,
    ADD COLUMN price NUMERIC,
    ADD CONSTRAINT catalog_products_description_check CHECK (
        description IS NULL
        OR (char_length(description) BETWEEN 1 AND 2000 AND description = btrim(description))
    ),
    ADD CONSTRAINT catalog_products_price_check CHECK (
        price IS NULL OR (price >= 0 AND scale(price) <= 2)
    );

-- 2. Variante: nome obrigatório e preço próprio opcional. Variantes existentes recebem o SKU
-- como nome e levam o preço que tinham no Pricing.
ALTER TABLE catalog_variants
    ADD COLUMN name TEXT,
    ADD COLUMN price NUMERIC;

UPDATE catalog_variants SET name = sku;

UPDATE catalog_variants v
SET price = p.amount
FROM pricing_product_prices p
WHERE p.tenant_id = v.tenant_id AND p.variant_id = v.id;

ALTER TABLE catalog_variants
    ALTER COLUMN name SET NOT NULL,
    ADD CONSTRAINT catalog_variants_name_check CHECK (
        char_length(name) BETWEEN 1 AND 200 AND name = btrim(name)
    ),
    ADD CONSTRAINT catalog_variants_price_check CHECK (
        price IS NULL OR (price >= 0 AND scale(price) <= 2)
    );

-- 3. Produtos ativos com variante ativa sem preço efetivo voltam a rascunho, porque a ativação
-- passa a exigir preço.
UPDATE catalog_products p
SET status = 'draft', updated_at = now()
WHERE p.status = 'active'
  AND EXISTS (
      SELECT 1 FROM catalog_variants v
      WHERE v.tenant_id = p.tenant_id
        AND v.product_id = p.id
        AND v.status = 'active'
        AND COALESCE(v.price, p.price) IS NULL
  );

-- 4. O preço por variante do Pricing deixa de existir.
DROP TABLE pricing_product_prices;
