-- Production (ADR-023): ordens de produção com snapshot da ficha técnica e do roteiro e
-- reservas de materiais no Inventory.
--
-- FKs compostas por tenant. `ON DELETE CASCADE` só a partir de `tenants` (e, dentro de
-- Production, da ordem para o snapshot); as referências a variante, versão da ficha, custo
-- padrão, material, centro e máquina são `NO ACTION`: a remoção isolada de uma referência
-- usada é recusada e a remoção do tenant inteiro, que apaga as duas pontas no mesmo comando,
-- é aceita (técnica da 0024). FKs para `users` são `RESTRICT`.

-- Contador por loja do número sequencial das ordens (linha travada na criação).
CREATE TABLE production_order_counters (
    tenant_id UUID PRIMARY KEY REFERENCES tenants(id) ON DELETE CASCADE,
    next_number INTEGER NOT NULL CHECK (next_number >= 1)
);

-- Ordem de produção de uma variante.
CREATE TABLE production_orders (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    number INTEGER NOT NULL CHECK (number >= 1),
    variant_id UUID NOT NULL,
    specification_version_id UUID NOT NULL,
    -- Copiado da versão na criação e na atualização da especificação.
    specification_version_number INTEGER NOT NULL CHECK (specification_version_number >= 1),
    quantity INTEGER NOT NULL CHECK (quantity BETWEEN 1 AND 1000000),
    due_date DATE CHECK (due_date BETWEEN DATE '2000-01-01' AND DATE '9999-12-31'),
    note TEXT CHECK (char_length(note) BETWEEN 1 AND 1000 AND btrim(note) = note),
    status TEXT NOT NULL CHECK (
        status IN ('draft', 'planned', 'released', 'in_progress', 'paused', 'completed',
                   'closed', 'cancelled')
    ),
    revision INTEGER NOT NULL CHECK (revision >= 1),
    -- Custo padrão vigente congelado na liberação (ADR-022/ADR-023).
    standard_cost_id UUID,
    idempotency_key UUID NOT NULL,
    created_by_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    planned_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    planned_at TIMESTAMPTZ,
    released_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    released_at TIMESTAMPTZ,
    cancelled_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    cancelled_at TIMESTAMPTZ,
    cancellation_reason TEXT CHECK (
        char_length(cancellation_reason) BETWEEN 1 AND 500
        AND btrim(cancellation_reason) = cancellation_reason
    ),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    -- Autoria de cada etapa: autor e instante presentes juntos.
    CONSTRAINT production_orders_planned_pair_check
        CHECK ((planned_by_user_id IS NULL) = (planned_at IS NULL)),
    CONSTRAINT production_orders_released_pair_check
        CHECK ((released_by_user_id IS NULL) = (released_at IS NULL)),
    -- Dados do cancelamento presentes juntos e somente em ordem cancelada.
    CONSTRAINT production_orders_cancellation_check CHECK (
        (status = 'cancelled') = (cancelled_by_user_id IS NOT NULL)
        AND (cancelled_by_user_id IS NULL) = (cancelled_at IS NULL)
        AND (cancelled_at IS NULL) = (cancellation_reason IS NULL)
    ),
    -- Custo padrão congelado obrigatório da liberação em diante (cancelada de `draft` ou
    -- `planned` não tem padrão; cancelada de `released` mantém o seu).
    CONSTRAINT production_orders_standard_cost_check CHECK (
        standard_cost_id IS NOT NULL
        OR status NOT IN ('released', 'in_progress', 'paused', 'completed', 'closed')
    ),
    CONSTRAINT production_orders_tenant_id_unique UNIQUE (tenant_id, id),
    CONSTRAINT production_orders_tenant_number_unique UNIQUE (tenant_id, number),
    CONSTRAINT production_orders_tenant_idempotency_unique UNIQUE (tenant_id, idempotency_key),
    FOREIGN KEY (tenant_id, variant_id)
        REFERENCES catalog_variants (tenant_id, id) ON DELETE NO ACTION,
    -- A versão apontada é da própria variante.
    FOREIGN KEY (tenant_id, variant_id, specification_version_id)
        REFERENCES engineering_specification_versions (tenant_id, variant_id, id)
        ON DELETE NO ACTION,
    -- O custo padrão congelado é da própria variante.
    FOREIGN KEY (tenant_id, variant_id, standard_cost_id)
        REFERENCES costing_standard_costs (tenant_id, variant_id, id) ON DELETE NO ACTION
);

CREATE INDEX production_orders_tenant_status_idx
    ON production_orders (tenant_id, status, number DESC);

CREATE INDEX production_orders_tenant_variant_idx
    ON production_orders (tenant_id, variant_id, number DESC);

CREATE INDEX production_orders_tenant_due_date_idx
    ON production_orders (tenant_id, due_date);

CREATE INDEX production_orders_tenant_version_idx
    ON production_orders (tenant_id, specification_version_id);

CREATE INDEX production_orders_tenant_standard_cost_idx
    ON production_orders (tenant_id, standard_cost_id)
    WHERE standard_cost_id IS NOT NULL;

-- Materiais do snapshot congelado no planejamento.
CREATE TABLE production_order_materials (
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    order_id UUID NOT NULL,
    -- A mesma posição do item na versão da ficha (ADR-021).
    position INTEGER NOT NULL CHECK (position BETWEEN 1 AND 200),
    material_id UUID NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('direct_material', 'packaging')),
    base_quantity NUMERIC NOT NULL CHECK (base_quantity > 0 AND scale(base_quantity) <= 6),
    base_unit_code TEXT NOT NULL CHECK (char_length(base_unit_code) >= 1),
    planned_loss_percent NUMERIC NOT NULL CHECK (
        planned_loss_percent >= 0 AND planned_loss_percent < 100
        AND scale(planned_loss_percent) <= 4
    ),
    -- base × (100 + perda) × quantidade / 100, arredondada para cima a 6 casas (D9).
    required_quantity NUMERIC NOT NULL
        CHECK (required_quantity > 0 AND scale(required_quantity) <= 6),
    PRIMARY KEY (tenant_id, order_id, position),
    CONSTRAINT production_order_materials_material_unique
        UNIQUE (tenant_id, order_id, material_id),
    FOREIGN KEY (tenant_id, order_id)
        REFERENCES production_orders (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, material_id)
        REFERENCES materials (tenant_id, id) ON DELETE NO ACTION
);

CREATE INDEX production_order_materials_tenant_material_idx
    ON production_order_materials (tenant_id, material_id);

-- Operações do snapshot do roteiro, com estado próprio.
CREATE TABLE production_order_operations (
    id UUID NOT NULL,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    order_id UUID NOT NULL,
    sequence INTEGER NOT NULL CHECK (sequence BETWEEN 1 AND 9999),
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100 AND btrim(name) = name),
    work_center_id UUID NOT NULL,
    machine_id UUID,
    setup_minutes NUMERIC NOT NULL CHECK (setup_minutes >= 0 AND scale(setup_minutes) <= 6),
    per_unit_minutes NUMERIC NOT NULL
        CHECK (per_unit_minutes >= 0 AND scale(per_unit_minutes) <= 6),
    -- preparação + tempo por unidade × quantidade da ordem (calculado no domínio).
    planned_minutes NUMERIC NOT NULL
        CHECK (planned_minutes >= 0 AND scale(planned_minutes) <= 6),
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'in_progress', 'paused', 'completed')),
    PRIMARY KEY (tenant_id, order_id, sequence),
    CONSTRAINT production_order_operations_tenant_id_unique UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, order_id)
        REFERENCES production_orders (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, work_center_id)
        REFERENCES resources_work_centers (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, machine_id)
        REFERENCES resources_machines (tenant_id, id) ON DELETE NO ACTION
);

CREATE INDEX production_order_operations_tenant_center_idx
    ON production_order_operations (tenant_id, work_center_id);

CREATE INDEX production_order_operations_tenant_machine_idx
    ON production_order_operations (tenant_id, machine_id)
    WHERE machine_id IS NOT NULL;

-- Exclusão direta recusada nas tabelas de Production e nas reservas. A exclusão em cascata
-- disparada pela remoção do tenant (gatilho de FK, profundidade > 1) continua permitida.
CREATE FUNCTION production_guard_delete()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF pg_trigger_depth() > 1 THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION '% rows cannot be deleted', TG_TABLE_NAME
        USING ERRCODE = 'integrity_constraint_violation';
END;
$$;

-- Ordem: identidade imutável; campos de especificação só mudam em `draft`; estado só pelas
-- transições do ADR-023 (research R3/R4).
CREATE FUNCTION production_orders_guard_update()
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

CREATE TRIGGER production_orders_guard_update
BEFORE UPDATE ON production_orders
FOR EACH ROW
EXECUTE FUNCTION production_orders_guard_update();

CREATE TRIGGER production_orders_guard_delete
BEFORE DELETE ON production_orders
FOR EACH ROW
EXECUTE FUNCTION production_guard_delete();

-- Snapshot de materiais imutável.
CREATE FUNCTION production_order_materials_guard_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION 'production_order_materials rows are immutable'
        USING ERRCODE = 'integrity_constraint_violation';
END;
$$;

CREATE TRIGGER production_order_materials_guard_update
BEFORE UPDATE ON production_order_materials
FOR EACH ROW
EXECUTE FUNCTION production_order_materials_guard_update();

CREATE TRIGGER production_order_materials_guard_delete
BEFORE DELETE ON production_order_materials
FOR EACH ROW
EXECUTE FUNCTION production_guard_delete();

-- Operação: só a coluna `status` muda, por uma transição válida da operação (Ciclo 21).
CREATE FUNCTION production_order_operations_guard_update()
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
        RAISE EXCEPTION 'production_order_operations rows are immutable except status'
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

CREATE TRIGGER production_order_operations_guard_update
BEFORE UPDATE ON production_order_operations
FOR EACH ROW
EXECUTE FUNCTION production_order_operations_guard_update();

CREATE TRIGGER production_order_operations_guard_delete
BEFORE DELETE ON production_order_operations
FOR EACH ROW
EXECUTE FUNCTION production_guard_delete();

-- Reservas de materiais (Inventory). Sem FK para a origem (D5): o Inventory não depende do
-- esquema de Production; a unicidade é por origem e material.
CREATE TABLE inventory_material_reservations (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    material_id UUID NOT NULL,
    origin_kind TEXT NOT NULL CHECK (origin_kind IN ('production_order')),
    origin_id UUID NOT NULL,
    -- Quantidade na unidade-base do material.
    quantity NUMERIC NOT NULL CHECK (quantity > 0 AND scale(quantity) <= 6),
    status TEXT NOT NULL CHECK (status IN ('active', 'released')),
    created_by_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    released_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    released_at TIMESTAMPTZ,
    release_reason TEXT CHECK (
        char_length(release_reason) BETWEEN 1 AND 500 AND btrim(release_reason) = release_reason
    ),
    -- Dados da liberação presentes juntos e somente em reserva liberada.
    CONSTRAINT inventory_material_reservations_release_check CHECK (
        (status = 'released') = (released_by_user_id IS NOT NULL)
        AND (released_by_user_id IS NULL) = (released_at IS NULL)
        AND (released_at IS NULL) = (release_reason IS NULL)
    ),
    CONSTRAINT inventory_material_reservations_origin_material_unique
        UNIQUE (tenant_id, origin_kind, origin_id, material_id),
    FOREIGN KEY (tenant_id, material_id)
        REFERENCES materials (tenant_id, id) ON DELETE NO ACTION
);

-- Soma das reservas ativas por material (disponibilidade).
CREATE INDEX inventory_material_reservations_active_idx
    ON inventory_material_reservations (tenant_id, material_id)
    WHERE status = 'active';

-- Reservas por material (FK e listagem por criação).
CREATE INDEX inventory_material_reservations_tenant_material_idx
    ON inventory_material_reservations (tenant_id, material_id, created_at, id);

-- Reserva: a única alteração é `active → released`, preenchendo os dados da liberação; uma
-- reserva liberada não muda mais. Exclusão só em cascata da remoção do tenant.
CREATE FUNCTION inventory_material_reservations_guard_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF OLD.status <> 'active'
        OR NEW.status <> 'released'
        OR (NEW.id, NEW.tenant_id, NEW.material_id, NEW.origin_kind, NEW.origin_id,
            NEW.quantity, NEW.created_by_user_id, NEW.created_at)
           IS DISTINCT FROM
           (OLD.id, OLD.tenant_id, OLD.material_id, OLD.origin_kind, OLD.origin_id,
            OLD.quantity, OLD.created_by_user_id, OLD.created_at)
    THEN
        RAISE EXCEPTION 'inventory_material_reservations only change from active to released'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER inventory_material_reservations_guard_update
BEFORE UPDATE ON inventory_material_reservations
FOR EACH ROW
EXECUTE FUNCTION inventory_material_reservations_guard_update();

CREATE TRIGGER inventory_material_reservations_guard_delete
BEFORE DELETE ON inventory_material_reservations
FOR EACH ROW
EXECUTE FUNCTION production_guard_delete();

-- Auditoria de Production (lista vigente da 0025 + ações e tipo do ADR-023).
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
            'production.order.cancelled'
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
            'production_order'
        )
    );
