-- Simplificação (ADR-027, ciclo R2): a valorização do estoque (ADR-018) sai do sistema e o
-- material ganha um custo unitário opcional. Os dados de valorização são descartados.

-- 1. Tabelas de valorização do saldo existente e de reavaliação.
DROP TABLE IF EXISTS
    inventory_stock_opening_valuations,
    inventory_material_stock_opening_valuations,
    inventory_stock_revaluations,
    inventory_material_stock_revaluations
CASCADE;

-- 2. Colunas de valor nos saldos e nos movimentos (as constraints caem junto).
ALTER TABLE inventory_stock_balances
    DROP COLUMN stock_value,
    DROP COLUMN average_unit_cost;

ALTER TABLE inventory_material_stock_balances
    DROP COLUMN stock_value,
    DROP COLUMN average_unit_cost;

ALTER TABLE inventory_stock_movements
    DROP COLUMN unit_cost,
    DROP COLUMN value_delta,
    DROP COLUMN stock_value_after,
    DROP COLUMN average_unit_cost_after,
    DROP COLUMN input_unit_cost;

ALTER TABLE inventory_material_stock_movements
    DROP COLUMN unit_cost,
    DROP COLUMN value_delta,
    DROP COLUMN stock_value_after,
    DROP COLUMN average_unit_cost_after,
    DROP COLUMN input_unit_cost;

-- 3. Auditoria: eventos de valorização descartados e fora da lista permitida.
DELETE FROM audit_events
WHERE action IN (
    'inventory.variant_stock.valued',
    'inventory.variant_stock.revalued',
    'inventory.material_stock.valued',
    'inventory.material_stock.revalued'
);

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
            'inventory.material_threshold.deleted'
        )
    ),
    DROP CONSTRAINT audit_events_entity_type_check,
    ADD CONSTRAINT audit_events_entity_type_check CHECK (
        entity_type IN (
            'invitation',
            'membership',
            'coupon',
            'variant_stock_threshold',
            'material_stock_threshold'
        )
    );

-- 4. Custo unitário do material em BRL por unidade-base, até 6 casas. Atualizado pelo último
-- recebimento de compra ou editado à mão; NULL enquanto não houver custo.
ALTER TABLE materials
    ADD COLUMN unit_cost NUMERIC,
    ADD COLUMN unit_cost_updated_at TIMESTAMPTZ,
    ADD CONSTRAINT materials_unit_cost_check CHECK (
        unit_cost IS NULL OR (unit_cost >= 0 AND scale(unit_cost) <= 6)
    ),
    ADD CONSTRAINT materials_unit_cost_updated_at_check CHECK (
        (unit_cost IS NULL) = (unit_cost_updated_at IS NULL)
    );
