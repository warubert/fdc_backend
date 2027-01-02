-- Tom de uma opção do produto, como a cor "Azul" (ADR-040).
-- Um por par opção + valor: todas as variantes do produto com o mesmo par mostram o mesmo tom.

CREATE TABLE catalog_option_colors (
    tenant_id UUID NOT NULL,
    product_id UUID NOT NULL,
    option_name_key TEXT NOT NULL CHECK (
        option_name_key <> '' AND option_name_key = lower(btrim(option_name_key))
    ),
    option_value_key TEXT NOT NULL CHECK (
        option_value_key <> '' AND option_value_key = lower(btrim(option_value_key))
    ),
    color TEXT NOT NULL CHECK (color ~ '^#[0-9a-f]{6}$'),
    PRIMARY KEY (tenant_id, product_id, option_name_key, option_value_key),
    FOREIGN KEY (tenant_id, product_id)
        REFERENCES catalog_products (tenant_id, id) ON DELETE CASCADE
);
