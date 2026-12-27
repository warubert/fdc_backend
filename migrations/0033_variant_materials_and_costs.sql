-- Simplificação (ADR-027, ciclo R5): a variante ganha custo de mão de obra e de máquina em BRL
-- por peça, percentual de perda sobre os materiais e uma lista de materiais com a quantidade por
-- peça na unidade-base do material. O custo total e a margem são calculados na leitura.

ALTER TABLE catalog_variants
    ADD COLUMN labor_cost NUMERIC NOT NULL DEFAULT 0,
    ADD COLUMN machine_cost NUMERIC NOT NULL DEFAULT 0,
    ADD COLUMN loss_percent NUMERIC NOT NULL DEFAULT 0,
    ADD CONSTRAINT catalog_variants_labor_cost_check CHECK (
        labor_cost >= 0 AND scale(labor_cost) <= 2
    ),
    ADD CONSTRAINT catalog_variants_machine_cost_check CHECK (
        machine_cost >= 0 AND scale(machine_cost) <= 2
    ),
    ADD CONSTRAINT catalog_variants_loss_percent_check CHECK (
        loss_percent >= 0 AND loss_percent <= 100 AND scale(loss_percent) <= 2
    );

CREATE TABLE catalog_variant_materials (
    tenant_id UUID NOT NULL,
    variant_id UUID NOT NULL,
    material_id UUID NOT NULL,
    quantity NUMERIC NOT NULL CHECK (
        quantity > 0 AND quantity <= 1000000000 AND scale(quantity) <= 6
    ),
    position INTEGER NOT NULL CHECK (position >= 0),
    PRIMARY KEY (tenant_id, variant_id, material_id),
    UNIQUE (tenant_id, variant_id, position),
    FOREIGN KEY (tenant_id, variant_id)
        REFERENCES catalog_variants (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, material_id)
        REFERENCES materials (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX catalog_variant_materials_tenant_material_idx
    ON catalog_variant_materials (tenant_id, material_id);
