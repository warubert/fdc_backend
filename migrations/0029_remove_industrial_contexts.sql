-- Simplificação (ADR-027, ciclo R1): recursos produtivos, ficha técnica e roteiro, custeio,
-- ordens de produção e reservas de insumo deixam de existir. Os dados desses contextos são
-- descartados sem conversão (decisão do produto: só havia dados de desenvolvimento).

-- 1. Tabelas, da folha para a raiz. CASCADE remove triggers e FKs entre elas.
DROP TABLE IF EXISTS
    costing_actual_cost_issues,
    costing_actual_cost_lines,
    costing_actual_costs,
    production_outputs,
    production_scrap_entries,
    production_machine_entries,
    production_labor_entries,
    production_material_losses,
    production_material_consumptions,
    production_order_pauses,
    inventory_material_reservations,
    production_order_operations,
    production_order_materials,
    production_orders,
    production_order_counters,
    costing_standard_cost_operations,
    costing_standard_cost_items,
    costing_standard_costs,
    costing_variant_cost_headers,
    costing_overhead_rates,
    costing_overhead_schedules,
    engineering_specification_operations,
    engineering_specification_items,
    engineering_creation_requests,
    engineering_specification_versions,
    engineering_variant_specifications,
    resources_machine_rates,
    resources_labor_rates,
    resources_employees,
    resources_job_functions,
    resources_machines,
    resources_work_centers
CASCADE;

-- 2. Funções de guarda que só existiam para essas tabelas.
DROP FUNCTION IF EXISTS
    costing_guard_delete(),
    costing_overhead_rates_guard_update(),
    costing_snapshots_guard_update(),
    engineering_content_guard(),
    engineering_versions_guard(),
    inventory_material_reservations_guard_update(),
    production_entries_guard_update(),
    production_guard_delete(),
    production_order_materials_guard_update(),
    production_order_operations_guard_update(),
    production_order_pauses_guard_update(),
    production_orders_guard_update(),
    resources_labor_rates_guard_update(),
    resources_machine_rates_guard_update(),
    resources_rates_guard_delete();

-- 3. Movimentos gravados pela produção: o histórico de estoque desses movimentos é descartado
-- junto (o saldo atual permanece, pois `balance_after` de cada linha é só informativo).
DELETE FROM inventory_stock_movements
WHERE reason_key IN ('production_output', 'production_output_reversal');

DELETE FROM inventory_material_stock_movements
WHERE reason_key IN ('production_consumption', 'production_loss', 'production_return');

ALTER TABLE inventory_stock_movements
    DROP CONSTRAINT inventory_stock_movements_reason_key_check,
    ADD CONSTRAINT inventory_stock_movements_reason_key_check CHECK (
        reason_key IN (
            'opening_stock',
            'inventory_count',
            'damage',
            'loss',
            'internal_use',
            'return',
            'other'
        )
    );

ALTER TABLE inventory_material_stock_movements
    DROP CONSTRAINT inventory_material_stock_movements_reason_key_check,
    ADD CONSTRAINT inventory_material_stock_movements_reason_key_check CHECK (
        reason_key IN (
            'opening_stock',
            'inventory_count',
            'damage',
            'loss',
            'internal_use',
            'return',
            'other',
            'purchase_receipt'
        )
    );

-- 4. Papel production_manager: memberships passam a `auditor` (só leitura, menor
-- privilégio entre os papéis restantes); convites pendentes com o papel são descartados.
UPDATE memberships SET role_key = 'auditor' WHERE role_key = 'production_manager';
DELETE FROM team_invitations WHERE role_key = 'production_manager';

ALTER TABLE memberships
    DROP CONSTRAINT memberships_role_key_check,
    ADD CONSTRAINT memberships_role_key_check CHECK (
        role_key IN (
            'owner',
            'administrator',
            'catalog_manager',
            'materials_manager',
            'inventory_manager',
            'procurement_manager',
            'customer_manager',
            'auditor'
        )
    );

ALTER TABLE team_invitations
    DROP CONSTRAINT team_invitations_role_key_check,
    ADD CONSTRAINT team_invitations_role_key_check CHECK (
        role_key IN (
            'administrator',
            'catalog_manager',
            'materials_manager',
            'inventory_manager',
            'procurement_manager',
            'customer_manager',
            'auditor'
        )
    );

-- 5. Auditoria: eventos dos contextos removidos são descartados e as ações/entidades saem
-- da lista permitida. A valorização de estoque continua até o ciclo R2.
DELETE FROM audit_events
WHERE action ~ '^(resources|engineering|costing|production)\.';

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
