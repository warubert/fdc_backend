-- Valorização do estoque por custo médio ponderado móvel (ADR-018).
-- Valores em BRL com até 2 casas; custo unitário e custo médio com até 6 casas.
-- NULL em valor/custo médio significa "sem custo". Movimentos anteriores ficam sem valor.

ALTER TABLE inventory_stock_balances
    ADD COLUMN stock_value NUMERIC,
    ADD COLUMN average_unit_cost NUMERIC,
    ADD CONSTRAINT inventory_stock_balances_stock_value_check CHECK (
        stock_value IS NULL OR (stock_value >= 0 AND scale(stock_value) <= 2)
    ),
    ADD CONSTRAINT inventory_stock_balances_average_unit_cost_check CHECK (
        average_unit_cost IS NULL
        OR (average_unit_cost >= 0 AND scale(average_unit_cost) <= 6)
    ),
    ADD CONSTRAINT inventory_stock_balances_cost_pair_check CHECK (
        (stock_value IS NULL) = (average_unit_cost IS NULL)
    ),
    ADD CONSTRAINT inventory_stock_balances_zero_value_check CHECK (
        quantity <> 0 OR stock_value IS NULL OR stock_value = 0
    );

ALTER TABLE inventory_material_stock_balances
    ADD COLUMN stock_value NUMERIC,
    ADD COLUMN average_unit_cost NUMERIC,
    ADD CONSTRAINT inventory_material_stock_balances_stock_value_check CHECK (
        stock_value IS NULL OR (stock_value >= 0 AND scale(stock_value) <= 2)
    ),
    ADD CONSTRAINT inventory_material_stock_balances_average_unit_cost_check CHECK (
        average_unit_cost IS NULL
        OR (average_unit_cost >= 0 AND scale(average_unit_cost) <= 6)
    ),
    ADD CONSTRAINT inventory_material_stock_balances_cost_pair_check CHECK (
        (stock_value IS NULL) = (average_unit_cost IS NULL)
    ),
    ADD CONSTRAINT inventory_material_stock_balances_zero_value_check CHECK (
        quantity <> 0 OR stock_value IS NULL OR stock_value = 0
    );

ALTER TABLE inventory_stock_movements
    ADD COLUMN unit_cost NUMERIC,
    ADD COLUMN value_delta NUMERIC,
    ADD COLUMN stock_value_after NUMERIC,
    ADD COLUMN average_unit_cost_after NUMERIC,
    -- Custo unitário como informado na requisição (unidade da quantidade informada), usado
    -- para comparar repetições idempotentes; NULL quando o custo não foi informado.
    ADD COLUMN input_unit_cost NUMERIC,
    ADD CONSTRAINT inventory_stock_movements_input_unit_cost_check CHECK (
        input_unit_cost IS NULL OR (
            input_unit_cost >= 0 AND scale(input_unit_cost) <= 6 AND unit_cost IS NOT NULL
        )
    ),
    ADD CONSTRAINT inventory_stock_movements_unit_cost_check CHECK (
        unit_cost IS NULL OR (unit_cost >= 0 AND scale(unit_cost) <= 6)
    ),
    ADD CONSTRAINT inventory_stock_movements_value_delta_check CHECK (
        value_delta IS NULL OR (
            scale(value_delta) <= 2
            AND (value_delta = 0 OR sign(value_delta) = sign(quantity_delta))
        )
    ),
    ADD CONSTRAINT inventory_stock_movements_stock_value_after_check CHECK (
        stock_value_after IS NULL
        OR (stock_value_after >= 0 AND scale(stock_value_after) <= 2)
    ),
    ADD CONSTRAINT inventory_stock_movements_average_unit_cost_after_check CHECK (
        average_unit_cost_after IS NULL
        OR (average_unit_cost_after >= 0 AND scale(average_unit_cost_after) <= 6)
    ),
    ADD CONSTRAINT inventory_stock_movements_cost_pair_check CHECK (
        (unit_cost IS NULL) = (value_delta IS NULL)
    ),
    ADD CONSTRAINT inventory_stock_movements_after_pair_check CHECK (
        (stock_value_after IS NULL) = (average_unit_cost_after IS NULL)
    ),
    ADD CONSTRAINT inventory_stock_movements_valued_after_check CHECK (
        (value_delta IS NULL) = (stock_value_after IS NULL)
    ),
    ADD CONSTRAINT inventory_stock_movements_tenant_id_id_unique UNIQUE (tenant_id, id);

-- Como a 0010 fez para variantes: o instante do movimento de material passa a ser tomado
-- depois do lock do saldo, para que o histórico valorizado (ordenado por occurred_at) siga a
-- ordem de serialização por item (ADR-018, research R7).
ALTER TABLE inventory_material_stock_movements
    ALTER COLUMN occurred_at SET DEFAULT clock_timestamp();

ALTER TABLE inventory_material_stock_movements
    ADD COLUMN unit_cost NUMERIC,
    ADD COLUMN value_delta NUMERIC,
    ADD COLUMN stock_value_after NUMERIC,
    ADD COLUMN average_unit_cost_after NUMERIC,
    -- Custo unitário como informado na requisição (unidade da quantidade informada), usado
    -- para comparar repetições idempotentes; NULL quando o custo não foi informado.
    ADD COLUMN input_unit_cost NUMERIC,
    ADD CONSTRAINT inventory_material_stock_movements_input_unit_cost_check CHECK (
        input_unit_cost IS NULL OR (
            input_unit_cost >= 0 AND scale(input_unit_cost) <= 6 AND unit_cost IS NOT NULL
        )
    ),
    ADD CONSTRAINT inventory_material_stock_movements_unit_cost_check CHECK (
        unit_cost IS NULL OR (unit_cost >= 0 AND scale(unit_cost) <= 6)
    ),
    ADD CONSTRAINT inventory_material_stock_movements_value_delta_check CHECK (
        value_delta IS NULL OR (
            scale(value_delta) <= 2
            AND (value_delta = 0 OR sign(value_delta) = sign(quantity_delta))
        )
    ),
    ADD CONSTRAINT inventory_material_stock_movements_stock_value_after_check CHECK (
        stock_value_after IS NULL
        OR (stock_value_after >= 0 AND scale(stock_value_after) <= 2)
    ),
    ADD CONSTRAINT inventory_material_stock_movements_average_unit_cost_after_check CHECK (
        average_unit_cost_after IS NULL
        OR (average_unit_cost_after >= 0 AND scale(average_unit_cost_after) <= 6)
    ),
    ADD CONSTRAINT inventory_material_stock_movements_cost_pair_check CHECK (
        (unit_cost IS NULL) = (value_delta IS NULL)
    ),
    ADD CONSTRAINT inventory_material_stock_movements_after_pair_check CHECK (
        (stock_value_after IS NULL) = (average_unit_cost_after IS NULL)
    ),
    ADD CONSTRAINT inventory_material_stock_movements_valued_after_check CHECK (
        (value_delta IS NULL) = (stock_value_after IS NULL)
    );

-- Valorização do saldo existente de um item sem custo: manual (com chave de idempotência)
-- ou automática (originada por uma entrada com custo). Uma por item.
CREATE TABLE inventory_stock_opening_valuations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL,
    location_id UUID NOT NULL,
    variant_id UUID NOT NULL,
    source TEXT NOT NULL CHECK (source IN ('manual', 'automatic')),
    quantity BIGINT NOT NULL CHECK (quantity > 0),
    unit_cost NUMERIC NOT NULL CHECK (unit_cost >= 0 AND scale(unit_cost) <= 6),
    value NUMERIC NOT NULL CHECK (value >= 0 AND scale(value) <= 2),
    idempotency_key UUID,
    -- Custo unitário como informado na valorização manual, para comparar repetições.
    input_unit_cost NUMERIC CHECK (
        input_unit_cost IS NULL OR (input_unit_cost >= 0 AND scale(input_unit_cost) <= 6)
    ),
    origin_movement_id UUID UNIQUE,
    actor_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, location_id, variant_id),
    UNIQUE (tenant_id, idempotency_key),
    CHECK ((source = 'manual') = (idempotency_key IS NOT NULL)),
    CHECK ((source = 'manual') = (input_unit_cost IS NOT NULL)),
    CHECK ((source = 'automatic') = (origin_movement_id IS NOT NULL)),
    FOREIGN KEY (tenant_id, location_id, variant_id)
        REFERENCES inventory_stock_balances (tenant_id, location_id, variant_id)
        ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, origin_movement_id)
        REFERENCES inventory_stock_movements (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX inventory_stock_opening_valuations_tenant_variant_idx
    ON inventory_stock_opening_valuations (tenant_id, variant_id, occurred_at, id);

CREATE TABLE inventory_material_stock_opening_valuations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL,
    location_id UUID NOT NULL,
    material_id UUID NOT NULL,
    source TEXT NOT NULL CHECK (source IN ('manual', 'automatic')),
    quantity NUMERIC NOT NULL CHECK (quantity > 0 AND scale(quantity) <= 6),
    unit_cost NUMERIC NOT NULL CHECK (unit_cost >= 0 AND scale(unit_cost) <= 6),
    value NUMERIC NOT NULL CHECK (value >= 0 AND scale(value) <= 2),
    idempotency_key UUID,
    -- Custo unitário e unidade como informados na valorização manual, para comparar
    -- repetições; o custo gravado em unit_cost é sempre por unidade-base.
    input_unit_cost NUMERIC CHECK (
        input_unit_cost IS NULL OR (input_unit_cost >= 0 AND scale(input_unit_cost) <= 6)
    ),
    input_unit_code TEXT,
    origin_movement_id UUID UNIQUE,
    actor_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, location_id, material_id),
    UNIQUE (tenant_id, idempotency_key),
    CHECK ((source = 'manual') = (idempotency_key IS NOT NULL)),
    CHECK ((source = 'manual') = (input_unit_cost IS NOT NULL)),
    CHECK ((source = 'manual') = (input_unit_code IS NOT NULL)),
    CHECK ((source = 'automatic') = (origin_movement_id IS NOT NULL)),
    FOREIGN KEY (tenant_id, location_id, material_id)
        REFERENCES inventory_material_stock_balances (tenant_id, location_id, material_id)
        ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, origin_movement_id)
        REFERENCES inventory_material_stock_movements (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX inventory_material_stock_opening_valuations_tenant_material_idx
    ON inventory_material_stock_opening_valuations (tenant_id, material_id, occurred_at, id);

-- Reavaliação: altera só o valor em estoque de um item valorizado com saldo.
CREATE TABLE inventory_stock_revaluations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL,
    location_id UUID NOT NULL,
    variant_id UUID NOT NULL,
    quantity BIGINT NOT NULL CHECK (quantity > 0),
    value_before NUMERIC NOT NULL CHECK (value_before >= 0 AND scale(value_before) <= 2),
    value_after NUMERIC NOT NULL CHECK (value_after >= 0 AND scale(value_after) <= 2),
    value_delta NUMERIC NOT NULL CHECK (
        value_delta <> 0 AND value_delta = value_after - value_before
    ),
    average_unit_cost_after NUMERIC NOT NULL CHECK (
        average_unit_cost_after >= 0 AND scale(average_unit_cost_after) <= 6
    ),
    reason TEXT NOT NULL CHECK (btrim(reason) <> '' AND char_length(reason) <= 500),
    idempotency_key UUID NOT NULL,
    actor_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, idempotency_key),
    FOREIGN KEY (tenant_id, location_id, variant_id)
        REFERENCES inventory_stock_balances (tenant_id, location_id, variant_id)
        ON DELETE CASCADE
);

CREATE INDEX inventory_stock_revaluations_tenant_variant_idx
    ON inventory_stock_revaluations (tenant_id, variant_id, occurred_at, id);

CREATE TABLE inventory_material_stock_revaluations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL,
    location_id UUID NOT NULL,
    material_id UUID NOT NULL,
    quantity NUMERIC NOT NULL CHECK (quantity > 0 AND scale(quantity) <= 6),
    value_before NUMERIC NOT NULL CHECK (value_before >= 0 AND scale(value_before) <= 2),
    value_after NUMERIC NOT NULL CHECK (value_after >= 0 AND scale(value_after) <= 2),
    value_delta NUMERIC NOT NULL CHECK (
        value_delta <> 0 AND value_delta = value_after - value_before
    ),
    average_unit_cost_after NUMERIC NOT NULL CHECK (
        average_unit_cost_after >= 0 AND scale(average_unit_cost_after) <= 6
    ),
    reason TEXT NOT NULL CHECK (btrim(reason) <> '' AND char_length(reason) <= 500),
    idempotency_key UUID NOT NULL,
    actor_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, idempotency_key),
    FOREIGN KEY (tenant_id, location_id, material_id)
        REFERENCES inventory_material_stock_balances (tenant_id, location_id, material_id)
        ON DELETE CASCADE
);

CREATE INDEX inventory_material_stock_revaluations_tenant_material_idx
    ON inventory_material_stock_revaluations (tenant_id, material_id, occurred_at, id);

-- Auditoria das operações manuais de valorização e reavaliação.
ALTER TABLE audit_events
    DROP CONSTRAINT audit_events_action_check,
    ADD CONSTRAINT audit_events_action_check CHECK (
        action IN (
            'team.invitation.created',
            'team.invitation.accepted',
            'team.invitation.delivery_failed',
            'team.member.role_changed',
            'team.member.removed',
            'promotions.coupon.created',
            'promotions.coupon.updated',
            'promotions.coupon.archived',
            'inventory.variant_threshold.updated',
            'inventory.variant_threshold.deleted',
            'inventory.material_threshold.updated',
            'inventory.material_threshold.deleted',
            'inventory.variant_stock.valued',
            'inventory.variant_stock.revalued',
            'inventory.material_stock.valued',
            'inventory.material_stock.revalued'
        )
    ),
    DROP CONSTRAINT audit_events_entity_type_check,
    ADD CONSTRAINT audit_events_entity_type_check CHECK (
        entity_type IN (
            'invitation',
            'membership',
            'coupon',
            'variant_stock_threshold',
            'material_stock_threshold',
            'variant_stock_valuation',
            'variant_stock_revaluation',
            'material_stock_valuation',
            'material_stock_revaluation'
        )
    );
