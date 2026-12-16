-- Costing (ADR-022): taxa de overhead da loja com vigência e custo padrão como snapshot
-- imutável de uma estimativa completa. O custo estimado não é persistido.
--
-- FKs compostas por tenant. `ON DELETE CASCADE` só a partir de `tenants` (e, dentro do
-- Costing, do cabeçalho para o snapshot e do snapshot para suas linhas); as referências a
-- variante, versão da ficha, material, centro, máquina e taxas são `NO ACTION`: a remoção
-- isolada de uma referência usada é recusada e a remoção do tenant inteiro, que apaga as duas
-- pontas no mesmo comando, é aceita (técnica da 0024).

-- Cabeçalho por loja: a linha travada para serializar inclusões de taxa de overhead.
CREATE TABLE costing_overhead_schedules (
    tenant_id UUID PRIMARY KEY REFERENCES tenants(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Taxa de overhead em BRL por hora de mão de obra direta, com vigência por data.
CREATE TABLE costing_overhead_rates (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL
        REFERENCES costing_overhead_schedules (tenant_id) ON DELETE CASCADE,
    -- Faixa 0..999.999.999,999999 garantida pelo tipo e pelo sinal; a recusa de mais de 6
    -- casas fica no domínio (NUMERIC arredondaria).
    hourly_rate NUMERIC(15, 6) NOT NULL CHECK (hourly_rate >= 0),
    effective_from DATE NOT NULL
        CHECK (effective_from BETWEEN DATE '2000-01-01' AND DATE '9999-12-31'),
    idempotency_key UUID NOT NULL,
    created_by_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    cancelled_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    cancelled_at TIMESTAMPTZ,
    CONSTRAINT costing_overhead_rates_tenant_id_unique UNIQUE (tenant_id, id),
    CONSTRAINT costing_overhead_rates_tenant_idempotency_unique
        UNIQUE (tenant_id, idempotency_key),
    CONSTRAINT costing_overhead_rates_cancellation_pair_check CHECK (
        (cancelled_at IS NULL) = (cancelled_by_user_id IS NULL)
    )
);

-- No máximo uma taxa não cancelada por início na loja.
CREATE UNIQUE INDEX costing_overhead_rates_active_start_unique
    ON costing_overhead_rates (tenant_id, effective_from)
    WHERE cancelled_at IS NULL;

CREATE INDEX costing_overhead_rates_tenant_start_idx
    ON costing_overhead_rates (tenant_id, effective_from, id);

-- Imutabilidade das taxas de overhead: a única alteração permitida é o cancelamento
-- (cancelled_at e cancelled_by_user_id de NULL para valor); uma taxa cancelada não muda mais.
CREATE FUNCTION costing_overhead_rates_guard_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF OLD.cancelled_at IS NOT NULL
        OR (NEW.id, NEW.tenant_id, NEW.hourly_rate, NEW.effective_from, NEW.idempotency_key,
            NEW.created_by_user_id, NEW.created_at)
           IS DISTINCT FROM
           (OLD.id, OLD.tenant_id, OLD.hourly_rate, OLD.effective_from, OLD.idempotency_key,
            OLD.created_by_user_id, OLD.created_at)
    THEN
        RAISE EXCEPTION 'costing_overhead_rates rows are immutable'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER costing_overhead_rates_guard_update
BEFORE UPDATE ON costing_overhead_rates
FOR EACH ROW
EXECUTE FUNCTION costing_overhead_rates_guard_update();

-- Exclusão direta recusada nas tabelas de Costing que a usam. A exclusão em cascata disparada
-- pela remoção do tenant (gatilho de FK, profundidade > 1) continua permitida.
CREATE FUNCTION costing_guard_delete()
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

CREATE TRIGGER costing_overhead_rates_guard_delete
BEFORE DELETE ON costing_overhead_rates
FOR EACH ROW
EXECUTE FUNCTION costing_guard_delete();

-- Padrão vigente por variante; a linha travada para serializar fixações da variante.
CREATE TABLE costing_variant_cost_headers (
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    variant_id UUID NOT NULL,
    current_standard_cost_id UUID,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, variant_id),
    FOREIGN KEY (tenant_id, variant_id)
        REFERENCES catalog_variants (tenant_id, id) ON DELETE NO ACTION
);

-- Snapshot do custo padrão de uma variante (imutável).
CREATE TABLE costing_standard_costs (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    variant_id UUID NOT NULL,
    specification_version_id UUID NOT NULL,
    specification_version_number INTEGER NOT NULL CHECK (specification_version_number > 0),
    reference_date DATE NOT NULL,
    overhead_rate_id UUID NOT NULL,
    overhead_hourly_rate NUMERIC(15, 6) NOT NULL CHECK (overhead_hourly_rate >= 0),
    overhead_effective_from DATE NOT NULL,
    direct_labor_minutes NUMERIC NOT NULL
        CHECK (direct_labor_minutes >= 0 AND scale(direct_labor_minutes) <= 6),
    direct_material_cost NUMERIC(21, 6) NOT NULL CHECK (direct_material_cost >= 0),
    packaging_cost NUMERIC(21, 6) NOT NULL CHECK (packaging_cost >= 0),
    labor_cost NUMERIC(21, 6) NOT NULL CHECK (labor_cost >= 0),
    machine_cost NUMERIC(21, 6) NOT NULL CHECK (machine_cost >= 0),
    overhead_cost NUMERIC(21, 6) NOT NULL CHECK (overhead_cost >= 0),
    total_cost NUMERIC(21, 6) NOT NULL,
    idempotency_key UUID NOT NULL,
    created_by_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT costing_standard_costs_tenant_id_unique UNIQUE (tenant_id, id),
    CONSTRAINT costing_standard_costs_tenant_variant_id_unique UNIQUE (tenant_id, variant_id, id),
    CONSTRAINT costing_standard_costs_tenant_idempotency_unique
        UNIQUE (tenant_id, idempotency_key),
    -- O total é a soma dos componentes (cada um já é soma de linhas arredondadas).
    CONSTRAINT costing_standard_costs_total_check CHECK (
        total_cost = direct_material_cost + packaging_cost + labor_cost + machine_cost
            + overhead_cost
    ),
    -- O cabeçalho existe antes do snapshot. A exclusão direta do cabeçalho é recusada por
    -- gatilho, então a cascata só ocorre na remoção do tenant.
    FOREIGN KEY (tenant_id, variant_id)
        REFERENCES costing_variant_cost_headers (tenant_id, variant_id) ON DELETE CASCADE,
    -- A versão usada é da própria variante.
    FOREIGN KEY (tenant_id, variant_id, specification_version_id)
        REFERENCES engineering_specification_versions (tenant_id, variant_id, id)
        ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, overhead_rate_id)
        REFERENCES costing_overhead_rates (tenant_id, id) ON DELETE NO ACTION
);

CREATE INDEX costing_standard_costs_history_idx
    ON costing_standard_costs (tenant_id, variant_id, created_at DESC, id DESC);

CREATE INDEX costing_standard_costs_tenant_version_idx
    ON costing_standard_costs (tenant_id, specification_version_id);

CREATE INDEX costing_standard_costs_tenant_overhead_rate_idx
    ON costing_standard_costs (tenant_id, overhead_rate_id);

-- O cabeçalho aponta para um snapshot da própria variante (FK circular: o snapshot é
-- inserido antes de o ponteiro mudar, na mesma transação).
ALTER TABLE costing_variant_cost_headers
    ADD CONSTRAINT costing_variant_cost_headers_current_fkey
    FOREIGN KEY (tenant_id, variant_id, current_standard_cost_id)
    REFERENCES costing_standard_costs (tenant_id, variant_id, id) ON DELETE NO ACTION;

-- Itens do snapshot (imutáveis).
CREATE TABLE costing_standard_cost_items (
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    standard_cost_id UUID NOT NULL,
    position INTEGER NOT NULL CHECK (position >= 1),
    material_id UUID NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('direct_material', 'packaging')),
    base_quantity NUMERIC NOT NULL CHECK (base_quantity > 0 AND scale(base_quantity) <= 6),
    -- Unidades do catálogo fixo (ADR-007).
    base_unit TEXT NOT NULL CHECK (base_unit IN ('unit', 'g', 'kg', 'cm', 'm', 'ml', 'l')),
    planned_loss_percent NUMERIC NOT NULL CHECK (
        planned_loss_percent >= 0 AND planned_loss_percent < 100
        AND scale(planned_loss_percent) <= 4
    ),
    -- Necessidade bruta exata: 6 casas da quantidade + 4 da perda.
    gross_quantity NUMERIC NOT NULL CHECK (gross_quantity > 0 AND scale(gross_quantity) <= 10),
    average_unit_cost NUMERIC NOT NULL
        CHECK (average_unit_cost >= 0 AND scale(average_unit_cost) <= 6),
    cost NUMERIC(21, 6) NOT NULL CHECK (cost >= 0),
    PRIMARY KEY (tenant_id, standard_cost_id, position),
    CONSTRAINT costing_standard_cost_items_material_unique
        UNIQUE (tenant_id, standard_cost_id, material_id),
    FOREIGN KEY (tenant_id, standard_cost_id)
        REFERENCES costing_standard_costs (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, material_id)
        REFERENCES materials (tenant_id, id) ON DELETE NO ACTION
);

CREATE INDEX costing_standard_cost_items_tenant_material_idx
    ON costing_standard_cost_items (tenant_id, material_id);

-- Operações do snapshot (imutáveis), com as taxas usadas.
CREATE TABLE costing_standard_cost_operations (
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    standard_cost_id UUID NOT NULL,
    sequence INTEGER NOT NULL CHECK (sequence BETWEEN 1 AND 9999),
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    work_center_id UUID NOT NULL,
    machine_id UUID,
    -- Informativo: a preparação nunca entra no custo (ADR-022).
    setup_minutes NUMERIC NOT NULL CHECK (setup_minutes >= 0 AND scale(setup_minutes) <= 6),
    per_unit_minutes NUMERIC NOT NULL
        CHECK (per_unit_minutes >= 0 AND scale(per_unit_minutes) <= 6),
    labor_rate_id UUID,
    labor_hourly_rate NUMERIC(15, 6) CHECK (labor_hourly_rate >= 0),
    labor_effective_from DATE,
    labor_cost NUMERIC(21, 6) NOT NULL CHECK (labor_cost >= 0),
    machine_rate_id UUID,
    machine_hourly_rate NUMERIC(15, 6) CHECK (machine_hourly_rate >= 0),
    machine_depreciation_per_hour NUMERIC(15, 6) CHECK (machine_depreciation_per_hour >= 0),
    machine_energy_per_hour NUMERIC(15, 6) CHECK (machine_energy_per_hour >= 0),
    machine_maintenance_per_hour NUMERIC(15, 6) CHECK (machine_maintenance_per_hour >= 0),
    machine_effective_from DATE,
    machine_cost NUMERIC(21, 6) CHECK (machine_cost >= 0),
    PRIMARY KEY (tenant_id, standard_cost_id, sequence),
    -- Dados da taxa de mão de obra presentes ou ausentes juntos; ausentes só sem tempo por
    -- unidade (D5).
    CONSTRAINT costing_standard_cost_operations_labor_rate_check CHECK (
        (labor_rate_id IS NULL) = (labor_hourly_rate IS NULL)
        AND (labor_rate_id IS NULL) = (labor_effective_from IS NULL)
        AND (labor_rate_id IS NOT NULL OR per_unit_minutes = 0)
    ),
    -- Dados da taxa de máquina presentes ou ausentes juntos; só com máquina; ausentes com
    -- máquina só sem tempo por unidade.
    CONSTRAINT costing_standard_cost_operations_machine_rate_check CHECK (
        (machine_rate_id IS NULL) = (machine_hourly_rate IS NULL)
        AND (machine_rate_id IS NULL) = (machine_depreciation_per_hour IS NULL)
        AND (machine_rate_id IS NULL) = (machine_energy_per_hour IS NULL)
        AND (machine_rate_id IS NULL) = (machine_maintenance_per_hour IS NULL)
        AND (machine_rate_id IS NULL) = (machine_effective_from IS NULL)
        AND (machine_rate_id IS NULL OR machine_id IS NOT NULL)
        AND (machine_rate_id IS NOT NULL OR machine_id IS NULL OR per_unit_minutes = 0)
    ),
    -- Custo de máquina existe exatamente quando a operação tem máquina.
    CONSTRAINT costing_standard_cost_operations_machine_cost_presence_check CHECK (
        (machine_cost IS NULL) = (machine_id IS NULL)
    ),
    FOREIGN KEY (tenant_id, standard_cost_id)
        REFERENCES costing_standard_costs (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, work_center_id)
        REFERENCES resources_work_centers (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, machine_id)
        REFERENCES resources_machines (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, labor_rate_id)
        REFERENCES resources_labor_rates (tenant_id, id) ON DELETE NO ACTION,
    FOREIGN KEY (tenant_id, machine_rate_id)
        REFERENCES resources_machine_rates (tenant_id, id) ON DELETE NO ACTION
);

CREATE INDEX costing_standard_cost_operations_tenant_center_idx
    ON costing_standard_cost_operations (tenant_id, work_center_id);

CREATE INDEX costing_standard_cost_operations_tenant_machine_idx
    ON costing_standard_cost_operations (tenant_id, machine_id)
    WHERE machine_id IS NOT NULL;

CREATE INDEX costing_standard_cost_operations_tenant_labor_rate_idx
    ON costing_standard_cost_operations (tenant_id, labor_rate_id)
    WHERE labor_rate_id IS NOT NULL;

CREATE INDEX costing_standard_cost_operations_tenant_machine_rate_idx
    ON costing_standard_cost_operations (tenant_id, machine_rate_id)
    WHERE machine_rate_id IS NOT NULL;

-- Snapshots imutáveis: nenhuma alteração; exclusão só em cascata da remoção do tenant.
CREATE FUNCTION costing_snapshots_guard_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION '% rows are immutable', TG_TABLE_NAME
        USING ERRCODE = 'integrity_constraint_violation';
END;
$$;

CREATE TRIGGER costing_standard_costs_guard_update
BEFORE UPDATE ON costing_standard_costs
FOR EACH ROW
EXECUTE FUNCTION costing_snapshots_guard_update();

CREATE TRIGGER costing_standard_costs_guard_delete
BEFORE DELETE ON costing_standard_costs
FOR EACH ROW
EXECUTE FUNCTION costing_guard_delete();

CREATE TRIGGER costing_standard_cost_items_guard_update
BEFORE UPDATE ON costing_standard_cost_items
FOR EACH ROW
EXECUTE FUNCTION costing_snapshots_guard_update();

CREATE TRIGGER costing_standard_cost_items_guard_delete
BEFORE DELETE ON costing_standard_cost_items
FOR EACH ROW
EXECUTE FUNCTION costing_guard_delete();

CREATE TRIGGER costing_standard_cost_operations_guard_update
BEFORE UPDATE ON costing_standard_cost_operations
FOR EACH ROW
EXECUTE FUNCTION costing_snapshots_guard_update();

CREATE TRIGGER costing_standard_cost_operations_guard_delete
BEFORE DELETE ON costing_standard_cost_operations
FOR EACH ROW
EXECUTE FUNCTION costing_guard_delete();

-- A exclusão direta do cabeçalho apagaria os snapshots em cascata: só a remoção do tenant.
CREATE TRIGGER costing_variant_cost_headers_guard_delete
BEFORE DELETE ON costing_variant_cost_headers
FOR EACH ROW
EXECUTE FUNCTION costing_guard_delete();

-- Auditoria de Costing (lista vigente da 0023 + ações e tipos do ADR-022).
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
            'costing.standard_cost.fixed'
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
            'standard_cost'
        )
    );
