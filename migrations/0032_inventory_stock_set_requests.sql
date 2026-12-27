-- Simplificação (ADR-027, ciclo R4): o estoque da variante é editado informando a quantidade
-- desejada. Cada pedido fica registrado pela chave de idempotência, com o saldo anterior, o alvo
-- e o ajuste gerado (nulo quando o saldo já estava no alvo). A repetição devolve esse registro
-- mesmo que o saldo tenha mudado depois.

CREATE UNIQUE INDEX inventory_stock_movements_tenant_id_unique
    ON inventory_stock_movements (tenant_id, id);

CREATE TABLE inventory_stock_set_requests (
    tenant_id UUID NOT NULL,
    idempotency_key UUID NOT NULL,
    variant_id UUID NOT NULL,
    target_quantity BIGINT NOT NULL CHECK (target_quantity >= 0),
    previous_quantity BIGINT NOT NULL CHECK (previous_quantity >= 0),
    note TEXT CHECK (note IS NULL OR (btrim(note) <> '' AND char_length(note) <= 500)),
    movement_id UUID,
    actor_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, idempotency_key),
    FOREIGN KEY (tenant_id, variant_id)
        REFERENCES catalog_variants (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, movement_id)
        REFERENCES inventory_stock_movements (tenant_id, id) ON DELETE CASCADE,
    CHECK ((movement_id IS NULL) = (target_quantity = previous_quantity))
);

CREATE INDEX inventory_stock_set_requests_tenant_variant_idx
    ON inventory_stock_set_requests (tenant_id, variant_id);
