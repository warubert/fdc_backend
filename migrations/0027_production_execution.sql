-- Execução da produção (Ciclo 21, ADR-023): início, pausa e retomada da ordem e das
-- operações; consumo real e perda de material com saída valorizada no Inventory; apontamentos
-- de mão de obra e de máquina com snapshot da taxa; refugo; estorno único de cada apontamento.
--
-- Convenções da 0026: FKs compostas por tenant; `ON DELETE CASCADE` só a partir de `tenants`
-- e, dentro de Production, da ordem para os seus filhos; referências a outros contextos
-- `NO ACTION` (remoção isolada recusada, remoção do tenant aceita); `users` `RESTRICT`;
-- exclusão direta recusada por `production_guard_delete()`.

-- Ordem: autor e instante do início (released → in_progress), obrigatórios da execução em
-- diante e imutáveis depois de gravados.
ALTER TABLE production_orders
    ADD COLUMN started_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    ADD COLUMN started_at TIMESTAMPTZ,
    ADD CONSTRAINT production_orders_started_pair_check
        CHECK ((started_by_user_id IS NULL) = (started_at IS NULL)),
    ADD CONSTRAINT production_orders_started_check CHECK (
        started_at IS NOT NULL
        OR status NOT IN ('in_progress', 'paused', 'completed', 'closed')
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

-- Operação: primeiro início, conclusão e última mudança de estado, com autor.
ALTER TABLE production_order_operations
    ADD COLUMN started_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    ADD COLUMN started_at TIMESTAMPTZ,
    ADD COLUMN completed_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    ADD COLUMN completed_at TIMESTAMPTZ,
    ADD COLUMN status_changed_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    ADD COLUMN status_changed_at TIMESTAMPTZ,
    ADD CONSTRAINT production_order_operations_started_check CHECK (
        (started_by_user_id IS NULL) = (started_at IS NULL)
        AND (status = 'pending') = (started_at IS NULL)
    ),
    ADD CONSTRAINT production_order_operations_completed_check CHECK (
        (completed_by_user_id IS NULL) = (completed_at IS NULL)
        AND (status = 'completed') = (completed_at IS NOT NULL)
    ),
    ADD CONSTRAINT production_order_operations_status_changed_pair_check
        CHECK ((status_changed_by_user_id IS NULL) = (status_changed_at IS NULL)),
    -- Alvos das FKs que garantem operação da mesma ordem (e o centro da operação).
    ADD CONSTRAINT production_order_operations_order_id_unique UNIQUE (tenant_id, order_id, id),
    ADD CONSTRAINT production_order_operations_order_center_unique
        UNIQUE (tenant_id, order_id, id, work_center_id);

CREATE OR REPLACE FUNCTION production_order_operations_guard_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF (NEW.id, NEW.tenant_id, NEW.order_id, NEW.sequence, NEW.name, NEW.work_center_id,
        NEW.machine_id, NEW.setup_minutes, NEW.per_unit_minutes, NEW.planned_minutes)
       IS DISTINCT FROM
       (OLD.id, OLD.tenant_id, OLD.order_id, OLD.sequence, OLD.name, OLD.work_center_id,
        OLD.machine_id, OLD.setup_minutes, OLD.per_unit_minutes, OLD.planned_minutes)
    THEN
        RAISE EXCEPTION 'production_order_operations rows are immutable except execution data'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    IF OLD.started_at IS NOT NULL
        AND (NEW.started_by_user_id, NEW.started_at)
            IS DISTINCT FROM (OLD.started_by_user_id, OLD.started_at)
    THEN
        RAISE EXCEPTION 'production operation start is recorded once'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    IF NEW.status = OLD.status
        AND (NEW.started_by_user_id, NEW.started_at, NEW.completed_by_user_id,
             NEW.completed_at, NEW.status_changed_by_user_id, NEW.status_changed_at)
            IS DISTINCT FROM
            (OLD.started_by_user_id, OLD.started_at, OLD.completed_by_user_id,
             OLD.completed_at, OLD.status_changed_by_user_id, OLD.status_changed_at)
    THEN
        RAISE EXCEPTION 'production operation execution data only changes with a transition'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    IF NEW.status <> OLD.status
        AND (OLD.status, NEW.status) NOT IN (
            ('pending', 'in_progress'), ('in_progress', 'paused'),
            ('paused', 'in_progress'), ('in_progress', 'completed')
        )
    THEN
        RAISE EXCEPTION 'production operation transition % -> % is not allowed',
            OLD.status, NEW.status
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    RETURN NEW;
END;
$$;

-- Reserva (Inventory): quantidade já consumida pela origem. Restante = quantity −
-- consumed_quantity; a disponibilidade soma só o restante das reservas ativas.
ALTER TABLE inventory_material_reservations
    ADD COLUMN consumed_quantity NUMERIC NOT NULL DEFAULT 0,
    ADD CONSTRAINT inventory_material_reservations_consumed_check CHECK (
        consumed_quantity >= 0 AND consumed_quantity <= quantity
        AND scale(consumed_quantity) <= 6
    );

-- Reserva: `active → released` (sem mudar o consumido) ou, numa reserva ativa, só
-- `consumed_quantity` (consumo e estorno). Uma reserva liberada não muda mais.
CREATE OR REPLACE FUNCTION inventory_material_reservations_guard_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF OLD.status = 'active'
        AND (NEW.id, NEW.tenant_id, NEW.material_id, NEW.origin_kind, NEW.origin_id,
             NEW.quantity, NEW.created_by_user_id, NEW.created_at)
            IS NOT DISTINCT FROM
            (OLD.id, OLD.tenant_id, OLD.material_id, OLD.origin_kind, OLD.origin_id,
             OLD.quantity, OLD.created_by_user_id, OLD.created_at)
        AND (
            (NEW.status = 'released' AND NEW.consumed_quantity = OLD.consumed_quantity)
            OR (NEW.status = 'active'
                AND (NEW.released_by_user_id, NEW.released_at, NEW.release_reason)
                    IS NOT DISTINCT FROM
                    (OLD.released_by_user_id, OLD.released_at, OLD.release_reason))
        )
    THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'inventory_material_reservations only change from active to released or in the consumed quantity'
        USING ERRCODE = 'integrity_constraint_violation';
END;
$$;

-- Motivos de movimento gravados só pela porta de produção do Inventory.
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
            'purchase_receipt',
            'production_consumption',
            'production_loss',
            'production_return'
        )
    );

-- Histórico de pausas da ordem: no máximo uma aberta; a retomada é preenchida uma vez.
CREATE TABLE production_order_pauses (
    id UUID NOT NULL,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    order_id UUID NOT NULL,
    paused_by_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    paused_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    reason TEXT NOT NULL CHECK (char_length(reason) BETWEEN 1 AND 500 AND btrim(reason) = reason),
    resumed_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    resumed_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, id),
    CONSTRAINT production_order_pauses_resumed_pair_check
        CHECK ((resumed_by_user_id IS NULL) = (resumed_at IS NULL)),
    FOREIGN KEY (tenant_id, order_id)
        REFERENCES production_orders (tenant_id, id) ON DELETE CASCADE
);

CREATE UNIQUE INDEX production_order_pauses_open_unique
    ON production_order_pauses (tenant_id, order_id) WHERE resumed_at IS NULL;

CREATE INDEX production_order_pauses_order_idx
    ON production_order_pauses (tenant_id, order_id, paused_at, id);

CREATE FUNCTION production_order_pauses_guard_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF OLD.resumed_at IS NOT NULL
        OR NEW.resumed_at IS NULL
        OR (NEW.id, NEW.tenant_id, NEW.order_id, NEW.paused_by_user_id, NEW.paused_at,
            NEW.reason)
           IS DISTINCT FROM
           (OLD.id, OLD.tenant_id, OLD.order_id, OLD.paused_by_user_id, OLD.paused_at,
            OLD.reason)
    THEN
        RAISE EXCEPTION 'production_order_pauses only record the resume once'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER production_order_pauses_guard_update
BEFORE UPDATE ON production_order_pauses
FOR EACH ROW
EXECUTE FUNCTION production_order_pauses_guard_update();

CREATE TRIGGER production_order_pauses_guard_delete
BEFORE DELETE ON production_order_pauses
FOR EACH ROW
EXECUTE FUNCTION production_guard_delete();

-- Apontamentos: imutáveis, exceto preencher uma única vez o bloco de estorno (e, em consumo
-- e perda, o movimento de devolução). Comparação genérica por `jsonb` das demais colunas.
CREATE FUNCTION production_entries_guard_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
DECLARE
    reversal_columns CONSTANT TEXT[] := ARRAY[
        'reversed_by_user_id', 'reversed_at', 'reversal_reason', 'reversal_idempotency_key',
        'return_movement_id'
    ];
BEGIN
    IF OLD.reversed_at IS NOT NULL
        OR NEW.reversed_at IS NULL
        OR (to_jsonb(NEW) - reversal_columns) IS DISTINCT FROM (to_jsonb(OLD) - reversal_columns)
    THEN
        RAISE EXCEPTION '% rows are immutable except a one-time reversal', TG_TABLE_NAME
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    RETURN NEW;
END;
$$;

-- Consumo real de material: saída valorizada no Inventory; parte da reserva da ordem e parte
-- acima do planejado (com motivo).
CREATE TABLE production_material_consumptions (
    id UUID NOT NULL,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    order_id UUID NOT NULL,
    idempotency_key UUID NOT NULL,
    material_id UUID NOT NULL,
    input_quantity NUMERIC NOT NULL CHECK (input_quantity > 0 AND scale(input_quantity) <= 6),
    unit_code TEXT NOT NULL CHECK (char_length(unit_code) >= 1),
    base_quantity NUMERIC NOT NULL CHECK (base_quantity > 0 AND scale(base_quantity) <= 6),
    from_reservation_quantity NUMERIC NOT NULL
        CHECK (from_reservation_quantity >= 0 AND scale(from_reservation_quantity) <= 6),
    over_planned_quantity NUMERIC NOT NULL
        CHECK (over_planned_quantity >= 0 AND scale(over_planned_quantity) <= 6),
    reason TEXT CHECK (char_length(reason) BETWEEN 1 AND 500 AND btrim(reason) = reason),
    is_rework BOOLEAN NOT NULL DEFAULT FALSE,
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
    CONSTRAINT production_material_consumptions_split_check
        CHECK (from_reservation_quantity + over_planned_quantity = base_quantity),
    CONSTRAINT production_material_consumptions_over_planned_reason_check
        CHECK (over_planned_quantity = 0 OR reason IS NOT NULL),
    CONSTRAINT production_material_consumptions_reversal_check CHECK (
        (reversed_by_user_id IS NULL) = (reversed_at IS NULL)
        AND (reversed_at IS NULL) = (reversal_reason IS NULL)
        AND (reversal_reason IS NULL) = (reversal_idempotency_key IS NULL)
        AND (reversal_idempotency_key IS NULL) = (return_movement_id IS NULL)
    ),
    CONSTRAINT production_material_consumptions_idempotency_unique
        UNIQUE (tenant_id, idempotency_key),
    CONSTRAINT production_material_consumptions_reversal_idempotency_unique
        UNIQUE (tenant_id, reversal_idempotency_key),
    FOREIGN KEY (tenant_id, order_id)
        REFERENCES production_orders (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, material_id)
        REFERENCES materials (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, material_id, unit_code)
        REFERENCES materials_unit_conversions (tenant_id, material_id, unit_code)
        ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, movement_id)
        REFERENCES inventory_material_stock_movements (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, return_movement_id)
        REFERENCES inventory_material_stock_movements (tenant_id, id) ON DELETE NO ACTION
);

CREATE INDEX production_material_consumptions_order_idx
    ON production_material_consumptions (tenant_id, order_id, recorded_at, id);

CREATE INDEX production_material_consumptions_material_idx
    ON production_material_consumptions (tenant_id, material_id);

-- Perda de material além do planejado: saída valorizada que não baixa a reserva.
CREATE TABLE production_material_losses (
    id UUID NOT NULL,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    order_id UUID NOT NULL,
    idempotency_key UUID NOT NULL,
    material_id UUID NOT NULL,
    input_quantity NUMERIC NOT NULL CHECK (input_quantity > 0 AND scale(input_quantity) <= 6),
    unit_code TEXT NOT NULL CHECK (char_length(unit_code) >= 1),
    base_quantity NUMERIC NOT NULL CHECK (base_quantity > 0 AND scale(base_quantity) <= 6),
    reason TEXT NOT NULL CHECK (char_length(reason) BETWEEN 1 AND 500 AND btrim(reason) = reason),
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
    CONSTRAINT production_material_losses_reversal_check CHECK (
        (reversed_by_user_id IS NULL) = (reversed_at IS NULL)
        AND (reversed_at IS NULL) = (reversal_reason IS NULL)
        AND (reversal_reason IS NULL) = (reversal_idempotency_key IS NULL)
        AND (reversal_idempotency_key IS NULL) = (return_movement_id IS NULL)
    ),
    CONSTRAINT production_material_losses_idempotency_unique UNIQUE (tenant_id, idempotency_key),
    CONSTRAINT production_material_losses_reversal_idempotency_unique
        UNIQUE (tenant_id, reversal_idempotency_key),
    FOREIGN KEY (tenant_id, order_id)
        REFERENCES production_orders (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, material_id)
        REFERENCES materials (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, material_id, unit_code)
        REFERENCES materials_unit_conversions (tenant_id, material_id, unit_code)
        ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, movement_id)
        REFERENCES inventory_material_stock_movements (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, return_movement_id)
        REFERENCES inventory_material_stock_movements (tenant_id, id) ON DELETE NO ACTION
);

CREATE INDEX production_material_losses_order_idx
    ON production_material_losses (tenant_id, order_id, recorded_at, id);

CREATE INDEX production_material_losses_material_idx
    ON production_material_losses (tenant_id, material_id);

-- Mão de obra: horas de um colaborador numa operação da ordem, no centro da operação, com o
-- snapshot da taxa vigente na data de trabalho (ou sem taxa).
CREATE TABLE production_labor_entries (
    id UUID NOT NULL,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    order_id UUID NOT NULL,
    idempotency_key UUID NOT NULL,
    operation_id UUID NOT NULL,
    employee_id UUID NOT NULL,
    work_center_id UUID NOT NULL,
    hours NUMERIC NOT NULL CHECK (hours > 0 AND hours <= 24 AND scale(hours) <= 4),
    work_date DATE NOT NULL CHECK (work_date BETWEEN DATE '2000-01-01' AND DATE '9999-12-31'),
    is_rework BOOLEAN NOT NULL DEFAULT FALSE,
    labor_rate_id UUID,
    hourly_rate NUMERIC CHECK (hourly_rate >= 0 AND scale(hourly_rate) <= 6),
    recorded_by_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    reversed_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    reversed_at TIMESTAMPTZ,
    reversal_reason TEXT CHECK (
        char_length(reversal_reason) BETWEEN 1 AND 500 AND btrim(reversal_reason) = reversal_reason
    ),
    reversal_idempotency_key UUID,
    PRIMARY KEY (tenant_id, id),
    CONSTRAINT production_labor_entries_rate_check
        CHECK ((labor_rate_id IS NULL) = (hourly_rate IS NULL)),
    CONSTRAINT production_labor_entries_reversal_check CHECK (
        (reversed_by_user_id IS NULL) = (reversed_at IS NULL)
        AND (reversed_at IS NULL) = (reversal_reason IS NULL)
        AND (reversal_reason IS NULL) = (reversal_idempotency_key IS NULL)
    ),
    CONSTRAINT production_labor_entries_idempotency_unique UNIQUE (tenant_id, idempotency_key),
    CONSTRAINT production_labor_entries_reversal_idempotency_unique
        UNIQUE (tenant_id, reversal_idempotency_key),
    FOREIGN KEY (tenant_id, order_id)
        REFERENCES production_orders (tenant_id, id) ON DELETE CASCADE,
    -- Operação da própria ordem e centro igual ao da operação.
    FOREIGN KEY (tenant_id, order_id, operation_id, work_center_id)
        REFERENCES production_order_operations (tenant_id, order_id, id, work_center_id)
        ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, work_center_id)
        REFERENCES resources_work_centers (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, employee_id)
        REFERENCES resources_employees (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, labor_rate_id)
        REFERENCES resources_labor_rates (tenant_id, id) ON DELETE NO ACTION
);

CREATE INDEX production_labor_entries_order_idx
    ON production_labor_entries (tenant_id, order_id, recorded_at, id);

CREATE INDEX production_labor_entries_employee_idx
    ON production_labor_entries (tenant_id, employee_id);

-- Máquina: horas de uma máquina numa operação da ordem, com o snapshot da taxa e dos
-- componentes vigentes na data de trabalho (ou sem taxa).
CREATE TABLE production_machine_entries (
    id UUID NOT NULL,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    order_id UUID NOT NULL,
    idempotency_key UUID NOT NULL,
    operation_id UUID NOT NULL,
    machine_id UUID NOT NULL,
    work_center_id UUID NOT NULL,
    hours NUMERIC NOT NULL CHECK (hours > 0 AND hours <= 24 AND scale(hours) <= 4),
    work_date DATE NOT NULL CHECK (work_date BETWEEN DATE '2000-01-01' AND DATE '9999-12-31'),
    is_rework BOOLEAN NOT NULL DEFAULT FALSE,
    machine_rate_id UUID,
    hourly_rate NUMERIC CHECK (hourly_rate >= 0 AND scale(hourly_rate) <= 6),
    depreciation_rate NUMERIC CHECK (depreciation_rate >= 0 AND scale(depreciation_rate) <= 6),
    energy_rate NUMERIC CHECK (energy_rate >= 0 AND scale(energy_rate) <= 6),
    maintenance_rate NUMERIC CHECK (maintenance_rate >= 0 AND scale(maintenance_rate) <= 6),
    recorded_by_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    reversed_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    reversed_at TIMESTAMPTZ,
    reversal_reason TEXT CHECK (
        char_length(reversal_reason) BETWEEN 1 AND 500 AND btrim(reversal_reason) = reversal_reason
    ),
    reversal_idempotency_key UUID,
    PRIMARY KEY (tenant_id, id),
    CONSTRAINT production_machine_entries_rate_check CHECK (
        (machine_rate_id IS NULL) = (hourly_rate IS NULL)
        AND (hourly_rate IS NULL) = (depreciation_rate IS NULL)
        AND (depreciation_rate IS NULL) = (energy_rate IS NULL)
        AND (energy_rate IS NULL) = (maintenance_rate IS NULL)
        AND (hourly_rate IS NULL
             OR hourly_rate = depreciation_rate + energy_rate + maintenance_rate)
    ),
    CONSTRAINT production_machine_entries_reversal_check CHECK (
        (reversed_by_user_id IS NULL) = (reversed_at IS NULL)
        AND (reversed_at IS NULL) = (reversal_reason IS NULL)
        AND (reversal_reason IS NULL) = (reversal_idempotency_key IS NULL)
    ),
    CONSTRAINT production_machine_entries_idempotency_unique UNIQUE (tenant_id, idempotency_key),
    CONSTRAINT production_machine_entries_reversal_idempotency_unique
        UNIQUE (tenant_id, reversal_idempotency_key),
    FOREIGN KEY (tenant_id, order_id)
        REFERENCES production_orders (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, order_id, operation_id, work_center_id)
        REFERENCES production_order_operations (tenant_id, order_id, id, work_center_id)
        ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, machine_id)
        REFERENCES resources_machines (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, machine_rate_id)
        REFERENCES resources_machine_rates (tenant_id, id) ON DELETE NO ACTION
);

CREATE INDEX production_machine_entries_order_idx
    ON production_machine_entries (tenant_id, order_id, recorded_at, id);

CREATE INDEX production_machine_entries_machine_idx
    ON production_machine_entries (tenant_id, machine_id);

-- Refugo de peças: quantidade inteira e motivo; não altera estoque.
CREATE TABLE production_scrap_entries (
    id UUID NOT NULL,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    order_id UUID NOT NULL,
    idempotency_key UUID NOT NULL,
    operation_id UUID,
    quantity INTEGER NOT NULL CHECK (quantity BETWEEN 1 AND 1000000),
    reason TEXT NOT NULL CHECK (char_length(reason) BETWEEN 1 AND 500 AND btrim(reason) = reason),
    recorded_by_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    reversed_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    reversed_at TIMESTAMPTZ,
    reversal_reason TEXT CHECK (
        char_length(reversal_reason) BETWEEN 1 AND 500 AND btrim(reversal_reason) = reversal_reason
    ),
    reversal_idempotency_key UUID,
    PRIMARY KEY (tenant_id, id),
    CONSTRAINT production_scrap_entries_reversal_check CHECK (
        (reversed_by_user_id IS NULL) = (reversed_at IS NULL)
        AND (reversed_at IS NULL) = (reversal_reason IS NULL)
        AND (reversal_reason IS NULL) = (reversal_idempotency_key IS NULL)
    ),
    CONSTRAINT production_scrap_entries_idempotency_unique UNIQUE (tenant_id, idempotency_key),
    CONSTRAINT production_scrap_entries_reversal_idempotency_unique
        UNIQUE (tenant_id, reversal_idempotency_key),
    FOREIGN KEY (tenant_id, order_id)
        REFERENCES production_orders (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, order_id, operation_id)
        REFERENCES production_order_operations (tenant_id, order_id, id) ON DELETE CASCADE
);

CREATE INDEX production_scrap_entries_order_idx
    ON production_scrap_entries (tenant_id, order_id, recorded_at, id);

CREATE TRIGGER production_material_consumptions_guard_update
BEFORE UPDATE ON production_material_consumptions
FOR EACH ROW EXECUTE FUNCTION production_entries_guard_update();

CREATE TRIGGER production_material_consumptions_guard_delete
BEFORE DELETE ON production_material_consumptions
FOR EACH ROW EXECUTE FUNCTION production_guard_delete();

CREATE TRIGGER production_material_losses_guard_update
BEFORE UPDATE ON production_material_losses
FOR EACH ROW EXECUTE FUNCTION production_entries_guard_update();

CREATE TRIGGER production_material_losses_guard_delete
BEFORE DELETE ON production_material_losses
FOR EACH ROW EXECUTE FUNCTION production_guard_delete();

CREATE TRIGGER production_labor_entries_guard_update
BEFORE UPDATE ON production_labor_entries
FOR EACH ROW EXECUTE FUNCTION production_entries_guard_update();

CREATE TRIGGER production_labor_entries_guard_delete
BEFORE DELETE ON production_labor_entries
FOR EACH ROW EXECUTE FUNCTION production_guard_delete();

CREATE TRIGGER production_machine_entries_guard_update
BEFORE UPDATE ON production_machine_entries
FOR EACH ROW EXECUTE FUNCTION production_entries_guard_update();

CREATE TRIGGER production_machine_entries_guard_delete
BEFORE DELETE ON production_machine_entries
FOR EACH ROW EXECUTE FUNCTION production_guard_delete();

CREATE TRIGGER production_scrap_entries_guard_update
BEFORE UPDATE ON production_scrap_entries
FOR EACH ROW EXECUTE FUNCTION production_entries_guard_update();

CREATE TRIGGER production_scrap_entries_guard_delete
BEFORE DELETE ON production_scrap_entries
FOR EACH ROW EXECUTE FUNCTION production_guard_delete();

-- Auditoria (lista vigente da 0026 + ações e tipos da execução).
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
            'production.scrap_entry.reversed'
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
            'production_scrap_entry'
        )
    );
