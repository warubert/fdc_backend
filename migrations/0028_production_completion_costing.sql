-- Conclusão da produção, custo real e encerramento (Ciclo 22, ADR-023/ADR-022/ADR-018):
-- entregas de peças boas com entrada de acabado no Inventory; conclusão automática ou declarada
-- (com motivo abaixo do planejado); encerramento; snapshot imutável do custo real no Costing.
--
-- Convenções da 0026/0027: FKs compostas por tenant; `ON DELETE CASCADE` só a partir de
-- `tenants` e, dentro de Production, da ordem para os seus filhos; referências a outros
-- contextos `NO ACTION`; `users` `RESTRICT`; exclusão direta recusada por gatilho.

-- Ordem: conclusão (in_progress → completed) e encerramento (completed → closed), gravados uma
-- única vez e imutáveis depois.
ALTER TABLE production_orders
    ADD COLUMN completed_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    ADD COLUMN completed_at TIMESTAMPTZ,
    ADD COLUMN good_quantity INTEGER,
    ADD COLUMN completion_reason TEXT CHECK (
        char_length(completion_reason) BETWEEN 1 AND 500
        AND btrim(completion_reason) = completion_reason
    ),
    ADD COLUMN closed_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    ADD COLUMN closed_at TIMESTAMPTZ,
    ADD COLUMN closing_note TEXT CHECK (
        char_length(closing_note) BETWEEN 1 AND 500 AND btrim(closing_note) = closing_note
    ),
    ADD CONSTRAINT production_orders_completed_fields_check CHECK (
        (completed_by_user_id IS NULL) = (completed_at IS NULL)
        AND (completed_at IS NULL) = (good_quantity IS NULL)
        AND (completed_at IS NOT NULL) = (status IN ('completed', 'closed'))
    ),
    ADD CONSTRAINT production_orders_good_quantity_check
        CHECK (good_quantity BETWEEN 0 AND quantity),
    -- Motivo obrigatório abaixo do planejado; ausente quando nada falta.
    ADD CONSTRAINT production_orders_completion_reason_required_check CHECK (
        (good_quantity IS NULL AND completion_reason IS NULL)
        OR (good_quantity < quantity) = (completion_reason IS NOT NULL)
    ),
    ADD CONSTRAINT production_orders_closed_fields_check CHECK (
        (closed_by_user_id IS NULL) = (closed_at IS NULL)
        AND (closed_at IS NOT NULL) = (status = 'closed')
        AND (closing_note IS NULL OR closed_at IS NOT NULL)
    );

CREATE OR REPLACE FUNCTION production_orders_guard_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF (NEW.id, NEW.tenant_id, NEW.number, NEW.idempotency_key, NEW.created_by_user_id,
        NEW.created_at)
       IS DISTINCT FROM
       (OLD.id, OLD.tenant_id, OLD.number, OLD.idempotency_key, OLD.created_by_user_id,
        OLD.created_at)
    THEN
        RAISE EXCEPTION 'production order identity is immutable'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    IF OLD.standard_cost_id IS NOT NULL
        AND NEW.standard_cost_id IS DISTINCT FROM OLD.standard_cost_id
    THEN
        RAISE EXCEPTION 'production order standard cost is frozen at release'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    IF OLD.status <> 'draft'
        AND (NEW.variant_id, NEW.quantity, NEW.due_date, NEW.note,
             NEW.specification_version_id, NEW.specification_version_number)
            IS DISTINCT FROM
            (OLD.variant_id, OLD.quantity, OLD.due_date, OLD.note,
             OLD.specification_version_id, OLD.specification_version_number)
    THEN
        RAISE EXCEPTION 'production order specification is immutable outside draft'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    IF (NEW.started_by_user_id, NEW.started_at)
        IS DISTINCT FROM (OLD.started_by_user_id, OLD.started_at)
        AND NOT (OLD.started_at IS NULL AND OLD.status = 'released'
                 AND NEW.status = 'in_progress')
    THEN
        RAISE EXCEPTION 'production order start is recorded once, at released -> in_progress'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    IF (NEW.completed_by_user_id, NEW.completed_at, NEW.good_quantity, NEW.completion_reason)
        IS DISTINCT FROM
        (OLD.completed_by_user_id, OLD.completed_at, OLD.good_quantity, OLD.completion_reason)
        AND NOT (OLD.completed_at IS NULL AND OLD.status = 'in_progress'
                 AND NEW.status = 'completed')
    THEN
        RAISE EXCEPTION 'production order completion is recorded once, at in_progress -> completed'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    IF (NEW.closed_by_user_id, NEW.closed_at, NEW.closing_note)
        IS DISTINCT FROM (OLD.closed_by_user_id, OLD.closed_at, OLD.closing_note)
        AND NOT (OLD.closed_at IS NULL AND OLD.status = 'completed' AND NEW.status = 'closed')
    THEN
        RAISE EXCEPTION 'production order closing is recorded once, at completed -> closed'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    IF NEW.status <> OLD.status
        AND (OLD.status, NEW.status) NOT IN (
            ('draft', 'planned'), ('draft', 'cancelled'),
            ('planned', 'released'), ('planned', 'cancelled'),
            ('released', 'in_progress'), ('released', 'cancelled'),
            ('in_progress', 'paused'), ('paused', 'in_progress'),
            ('in_progress', 'completed'), ('completed', 'closed')
        )
    THEN
        RAISE EXCEPTION 'production order transition % -> % is not allowed',
            OLD.status, NEW.status
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    RETURN NEW;
END;
$$;

-- Entrega de peças boas: entrada de acabado valorizada no Inventory; estorno único com a saída
-- de devolução.
CREATE TABLE production_outputs (
    id UUID NOT NULL,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    order_id UUID NOT NULL,
    idempotency_key UUID NOT NULL,
    variant_id UUID NOT NULL,
    quantity INTEGER NOT NULL CHECK (quantity BETWEEN 1 AND 1000000),
    movement_id UUID NOT NULL,
    return_movement_id UUID,
    recorded_by_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    reversed_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    reversed_at TIMESTAMPTZ,
    reversal_reason TEXT CHECK (
        char_length(reversal_reason) BETWEEN 1 AND 500 AND btrim(reversal_reason) = reversal_reason
    ),
    reversal_idempotency_key UUID,
    PRIMARY KEY (tenant_id, id),
    CONSTRAINT production_outputs_reversal_check CHECK (
        (reversed_by_user_id IS NULL) = (reversed_at IS NULL)
        AND (reversed_at IS NULL) = (reversal_reason IS NULL)
        AND (reversal_reason IS NULL) = (reversal_idempotency_key IS NULL)
        AND (reversal_idempotency_key IS NULL) = (return_movement_id IS NULL)
    ),
    CONSTRAINT production_outputs_idempotency_unique UNIQUE (tenant_id, idempotency_key),
    CONSTRAINT production_outputs_reversal_idempotency_unique
        UNIQUE (tenant_id, reversal_idempotency_key),
    FOREIGN KEY (tenant_id, order_id)
        REFERENCES production_orders (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, variant_id)
        REFERENCES catalog_variants (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, movement_id)
        REFERENCES inventory_stock_movements (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, return_movement_id)
        REFERENCES inventory_stock_movements (tenant_id, id) ON DELETE NO ACTION
);

CREATE INDEX production_outputs_order_idx
    ON production_outputs (tenant_id, order_id, recorded_at, id);

CREATE INDEX production_outputs_recorded_idx
    ON production_outputs (tenant_id, recorded_at);

CREATE INDEX production_outputs_variant_idx
    ON production_outputs (tenant_id, variant_id, recorded_at);

CREATE TRIGGER production_outputs_guard_update
BEFORE UPDATE ON production_outputs
FOR EACH ROW EXECUTE FUNCTION production_entries_guard_update();

CREATE TRIGGER production_outputs_guard_delete
BEFORE DELETE ON production_outputs
FOR EACH ROW EXECUTE FUNCTION production_guard_delete();

-- Relatório de produção por período.
CREATE INDEX production_scrap_entries_recorded_idx
    ON production_scrap_entries (tenant_id, recorded_at);

-- Motivos de movimento de variante gravados só pela porta de produção do Inventory.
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
            'other',
            'production_output',
            'production_output_reversal'
        )
    );

-- Snapshot do custo real da ordem, congelado no encerramento. Sem FK para a ordem (D5): o
-- Costing copia número, variante e quantidades. Componente `NULL` = indisponível (pendência).
CREATE TABLE costing_actual_costs (
    id UUID NOT NULL,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    order_id UUID NOT NULL,
    order_number INTEGER NOT NULL CHECK (order_number > 0),
    variant_id UUID NOT NULL,
    standard_cost_id UUID NOT NULL,
    planned_quantity INTEGER NOT NULL CHECK (planned_quantity > 0),
    good_quantity INTEGER NOT NULL CHECK (good_quantity >= 0),
    scrap_quantity INTEGER NOT NULL CHECK (scrap_quantity >= 0),
    completed_at TIMESTAMPTZ NOT NULL,
    closed_at TIMESTAMPTZ NOT NULL,
    direct_material_cost NUMERIC(21, 6) CHECK (direct_material_cost >= 0),
    packaging_cost NUMERIC(21, 6) CHECK (packaging_cost >= 0),
    material_loss_cost NUMERIC(21, 6) CHECK (material_loss_cost >= 0),
    labor_cost NUMERIC(21, 6) CHECK (labor_cost >= 0),
    machine_cost NUMERIC(21, 6) CHECK (machine_cost >= 0),
    overhead_cost NUMERIC(21, 6) CHECK (overhead_cost >= 0),
    total_cost NUMERIC(21, 6),
    unit_cost NUMERIC(21, 6) CHECK (unit_cost >= 0),
    is_complete BOOLEAN NOT NULL,
    rework_cost NUMERIC(21, 6) CHECK (rework_cost >= 0),
    planned_setup_minutes NUMERIC NOT NULL
        CHECK (planned_setup_minutes >= 0 AND scale(planned_setup_minutes) <= 6),
    standard_unit_direct_material_cost NUMERIC(21, 6) NOT NULL
        CHECK (standard_unit_direct_material_cost >= 0),
    standard_unit_packaging_cost NUMERIC(21, 6) NOT NULL
        CHECK (standard_unit_packaging_cost >= 0),
    standard_unit_labor_cost NUMERIC(21, 6) NOT NULL CHECK (standard_unit_labor_cost >= 0),
    standard_unit_machine_cost NUMERIC(21, 6) NOT NULL CHECK (standard_unit_machine_cost >= 0),
    standard_unit_overhead_cost NUMERIC(21, 6) NOT NULL
        CHECK (standard_unit_overhead_cost >= 0),
    standard_unit_total NUMERIC(21, 6) NOT NULL,
    frozen_by_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    frozen_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (tenant_id, id),
    CONSTRAINT costing_actual_costs_order_unique UNIQUE (tenant_id, order_id),
    -- Total = soma dos componentes; `NULL` quando algum componente é `NULL`.
    CONSTRAINT costing_actual_costs_total_check CHECK (
        total_cost IS NOT DISTINCT FROM (
            direct_material_cost + packaging_cost + material_loss_cost + labor_cost
                + machine_cost + overhead_cost
        )
    ),
    CONSTRAINT costing_actual_costs_complete_check
        CHECK (is_complete = (total_cost IS NOT NULL)),
    CONSTRAINT costing_actual_costs_unit_cost_presence_check
        CHECK ((unit_cost IS NULL) = (total_cost IS NULL OR good_quantity = 0)),
    CONSTRAINT costing_actual_costs_good_within_planned_check
        CHECK (good_quantity <= planned_quantity),
    CONSTRAINT costing_actual_costs_standard_total_check CHECK (
        standard_unit_total = standard_unit_direct_material_cost + standard_unit_packaging_cost
            + standard_unit_labor_cost + standard_unit_machine_cost + standard_unit_overhead_cost
    ),
    FOREIGN KEY (tenant_id, variant_id)
        REFERENCES catalog_variants (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, variant_id, standard_cost_id)
        REFERENCES costing_standard_costs (tenant_id, variant_id, id) ON DELETE NO ACTION
);

CREATE INDEX costing_actual_costs_closed_idx
    ON costing_actual_costs (tenant_id, closed_at DESC, id);

CREATE INDEX costing_actual_costs_variant_idx
    ON costing_actual_costs (tenant_id, variant_id, closed_at);

-- Linhas do custo real: uma por apontamento (e uma de overhead por apontamento de mão de obra).
CREATE TABLE costing_actual_cost_lines (
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    actual_cost_id UUID NOT NULL,
    position INTEGER NOT NULL CHECK (position > 0),
    component TEXT NOT NULL CHECK (
        component IN (
            'direct_material', 'packaging', 'material_loss', 'labor', 'machine', 'overhead'
        )
    ),
    source_kind TEXT NOT NULL CHECK (
        source_kind IN ('material_consumption', 'material_loss', 'labor_entry', 'machine_entry')
    ),
    source_id UUID NOT NULL,
    material_id UUID,
    movement_id UUID,
    base_quantity NUMERIC CHECK (base_quantity > 0 AND scale(base_quantity) <= 6),
    over_planned_quantity NUMERIC
        CHECK (over_planned_quantity >= 0 AND scale(over_planned_quantity) <= 6),
    employee_id UUID,
    machine_id UUID,
    hours NUMERIC CHECK (hours > 0 AND hours <= 24 AND scale(hours) <= 4),
    work_date DATE,
    rate_id UUID,
    rate NUMERIC CHECK (rate >= 0 AND scale(rate) <= 6),
    is_rework BOOLEAN NOT NULL DEFAULT FALSE,
    value NUMERIC(21, 6) CHECK (value >= 0),
    PRIMARY KEY (tenant_id, actual_cost_id, position),
    CONSTRAINT costing_actual_cost_lines_source_check CHECK (
        (source_kind = 'material_consumption' AND component IN ('direct_material', 'packaging'))
        OR (source_kind = 'material_loss' AND component = 'material_loss')
        OR (source_kind = 'labor_entry' AND component IN ('labor', 'overhead'))
        OR (source_kind = 'machine_entry' AND component = 'machine')
    ),
    CONSTRAINT costing_actual_cost_lines_material_check CHECK (
        (source_kind IN ('material_consumption', 'material_loss'))
            = (material_id IS NOT NULL AND movement_id IS NOT NULL AND base_quantity IS NOT NULL)
    ),
    CONSTRAINT costing_actual_cost_lines_time_check CHECK (
        (source_kind IN ('labor_entry', 'machine_entry'))
            = (hours IS NOT NULL AND work_date IS NOT NULL)
    ),
    CONSTRAINT costing_actual_cost_lines_employee_check
        CHECK ((source_kind = 'labor_entry') = (employee_id IS NOT NULL)),
    CONSTRAINT costing_actual_cost_lines_machine_check
        CHECK ((source_kind = 'machine_entry') = (machine_id IS NOT NULL)),
    CONSTRAINT costing_actual_cost_lines_rate_pair_check CHECK ((rate_id IS NULL) OR (rate IS NOT NULL)),
    FOREIGN KEY (tenant_id, actual_cost_id)
        REFERENCES costing_actual_costs (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, material_id)
        REFERENCES materials (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, movement_id)
        REFERENCES inventory_material_stock_movements (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, employee_id)
        REFERENCES resources_employees (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, machine_id)
        REFERENCES resources_machines (tenant_id, id) ON DELETE NO ACTION
);

-- Pendências que tornam o custo real incompleto.
CREATE TABLE costing_actual_cost_issues (
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    actual_cost_id UUID NOT NULL,
    position INTEGER NOT NULL CHECK (position > 0),
    code TEXT NOT NULL CHECK (
        code IN (
            'material_without_cost',
            'labor_rate_missing',
            'machine_rate_missing',
            'overhead_rate_missing'
        )
    ),
    source_id UUID NOT NULL,
    reference_id UUID,
    work_date DATE,
    PRIMARY KEY (tenant_id, actual_cost_id, position),
    FOREIGN KEY (tenant_id, actual_cost_id)
        REFERENCES costing_actual_costs (tenant_id, id) ON DELETE CASCADE
);

CREATE TRIGGER costing_actual_costs_guard_update
BEFORE UPDATE ON costing_actual_costs
FOR EACH ROW EXECUTE FUNCTION costing_snapshots_guard_update();

CREATE TRIGGER costing_actual_costs_guard_delete
BEFORE DELETE ON costing_actual_costs
FOR EACH ROW EXECUTE FUNCTION costing_guard_delete();

CREATE TRIGGER costing_actual_cost_lines_guard_update
BEFORE UPDATE ON costing_actual_cost_lines
FOR EACH ROW EXECUTE FUNCTION costing_snapshots_guard_update();

CREATE TRIGGER costing_actual_cost_lines_guard_delete
BEFORE DELETE ON costing_actual_cost_lines
FOR EACH ROW EXECUTE FUNCTION costing_guard_delete();

CREATE TRIGGER costing_actual_cost_issues_guard_update
BEFORE UPDATE ON costing_actual_cost_issues
FOR EACH ROW EXECUTE FUNCTION costing_snapshots_guard_update();

CREATE TRIGGER costing_actual_cost_issues_guard_delete
BEFORE DELETE ON costing_actual_cost_issues
FOR EACH ROW EXECUTE FUNCTION costing_guard_delete();

-- Auditoria (lista vigente da 0027 + ações e tipo da conclusão).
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
            'inventory.material_stock.revalued',
            'resources.work_center.created',
            'resources.work_center.updated',
            'resources.work_center.status_changed',
            'resources.machine.created',
            'resources.machine.updated',
            'resources.machine.status_changed',
            'resources.job_function.created',
            'resources.job_function.updated',
            'resources.job_function.status_changed',
            'resources.employee.created',
            'resources.employee.updated',
            'resources.employee.status_changed',
            'resources.labor_rate.created',
            'resources.labor_rate.cancelled',
            'resources.machine_rate.created',
            'resources.machine_rate.cancelled',
            'engineering.specification_version.created',
            'engineering.specification_version.revised',
            'engineering.specification_version.copied',
            'engineering.specification_version.updated',
            'engineering.specification_version.deleted',
            'engineering.specification_version.approved',
            'engineering.specification_version.obsoleted',
            'costing.overhead_rate.created',
            'costing.overhead_rate.cancelled',
            'costing.standard_cost.fixed',
            'production.order.created',
            'production.order.updated',
            'production.order.specification_refreshed',
            'production.order.planned',
            'production.order.released',
            'production.order.cancelled',
            'production.order.started',
            'production.order.paused',
            'production.order.resumed',
            'production.operation.started',
            'production.operation.paused',
            'production.operation.resumed',
            'production.operation.completed',
            'production.material_consumption.recorded',
            'production.material_consumption.reversed',
            'production.material_loss.recorded',
            'production.material_loss.reversed',
            'production.labor_entry.recorded',
            'production.labor_entry.reversed',
            'production.machine_entry.recorded',
            'production.machine_entry.reversed',
            'production.scrap_entry.recorded',
            'production.scrap_entry.reversed',
            'production.output.recorded',
            'production.output.reversed',
            'production.order.completed',
            'production.order.closed'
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
            'material_stock_revaluation',
            'work_center',
            'machine',
            'job_function',
            'employee',
            'labor_rate',
            'machine_rate',
            'specification_version',
            'overhead_rate',
            'standard_cost',
            'production_order',
            'production_operation',
            'production_material_consumption',
            'production_material_loss',
            'production_labor_entry',
            'production_machine_entry',
            'production_scrap_entry',
            'production_output'
        )
    );
