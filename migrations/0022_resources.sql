-- Recursos produtivos (ADR-019): centros de trabalho, máquinas, funções, colaboradores e
-- taxas por hora com vigência. Taxas em BRL/hora, NUMERIC(15,6), sem arredondamento (a
-- aplicação recusa mais de 6 casas). Vigência por data civil; fim derivado do início da
-- próxima taxa não cancelada do mesmo recurso.

-- Papel production_manager (lista vigente da 0012 + o novo papel).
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
            'auditor',
            'production_manager'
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
            'auditor',
            'production_manager'
        )
    );

CREATE TABLE resources_work_centers (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 100),
    code TEXT NOT NULL CHECK (char_length(code) BETWEEN 1 AND 30 AND code = btrim(code)),
    description TEXT CHECK (char_length(description) <= 500),
    status TEXT NOT NULL CHECK (status IN ('active', 'inactive')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT resources_work_centers_tenant_id_id_unique UNIQUE (tenant_id, id)
);

CREATE UNIQUE INDEX resources_work_centers_tenant_code_unique
    ON resources_work_centers (tenant_id, lower(code));

CREATE INDEX resources_work_centers_tenant_status_code_idx
    ON resources_work_centers (tenant_id, status, lower(code), id);

CREATE TABLE resources_machines (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    work_center_id UUID NOT NULL,
    name TEXT NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 100),
    code TEXT NOT NULL CHECK (char_length(code) BETWEEN 1 AND 30 AND code = btrim(code)),
    status TEXT NOT NULL CHECK (status IN ('active', 'inactive')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT resources_machines_tenant_id_id_unique UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, work_center_id)
        REFERENCES resources_work_centers (tenant_id, id) ON DELETE RESTRICT
);

CREATE UNIQUE INDEX resources_machines_tenant_code_unique
    ON resources_machines (tenant_id, lower(code));

CREATE INDEX resources_machines_tenant_work_center_idx
    ON resources_machines (tenant_id, work_center_id);

CREATE INDEX resources_machines_tenant_status_code_idx
    ON resources_machines (tenant_id, status, lower(code), id);

CREATE TABLE resources_job_functions (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 100),
    status TEXT NOT NULL CHECK (status IN ('active', 'inactive')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT resources_job_functions_tenant_id_id_unique UNIQUE (tenant_id, id)
);

CREATE UNIQUE INDEX resources_job_functions_tenant_name_unique
    ON resources_job_functions (tenant_id, lower(name));

CREATE INDEX resources_job_functions_tenant_status_name_idx
    ON resources_job_functions (tenant_id, status, lower(name), id);

-- Dados mínimos do colaborador (ADR-019): sem CPF, contato, endereço, nascimento ou
-- remuneração.
CREATE TABLE resources_employees (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    job_function_id UUID NOT NULL,
    name TEXT NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 200),
    registration_code TEXT CHECK (
        registration_code IS NULL OR (
            char_length(registration_code) BETWEEN 1 AND 30
            AND registration_code = btrim(registration_code)
        )
    ),
    status TEXT NOT NULL CHECK (status IN ('active', 'inactive')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT resources_employees_tenant_id_id_unique UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, job_function_id)
        REFERENCES resources_job_functions (tenant_id, id) ON DELETE RESTRICT
);

CREATE UNIQUE INDEX resources_employees_tenant_registration_unique
    ON resources_employees (tenant_id, lower(registration_code))
    WHERE registration_code IS NOT NULL;

CREATE INDEX resources_employees_tenant_job_function_idx
    ON resources_employees (tenant_id, job_function_id);

CREATE INDEX resources_employees_tenant_status_name_idx
    ON resources_employees (tenant_id, status, lower(name), id);

CREATE TABLE resources_labor_rates (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    work_center_id UUID NOT NULL,
    hourly_rate NUMERIC(15, 6) NOT NULL CHECK (hourly_rate >= 0),
    effective_from DATE NOT NULL,
    idempotency_key UUID NOT NULL,
    created_by_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    cancelled_at TIMESTAMPTZ,
    cancelled_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    CONSTRAINT resources_labor_rates_tenant_id_id_unique UNIQUE (tenant_id, id),
    CONSTRAINT resources_labor_rates_tenant_idempotency_unique
        UNIQUE (tenant_id, idempotency_key),
    CONSTRAINT resources_labor_rates_cancellation_pair_check CHECK (
        (cancelled_at IS NULL) = (cancelled_by_user_id IS NULL)
    ),
    FOREIGN KEY (tenant_id, work_center_id)
        REFERENCES resources_work_centers (tenant_id, id) ON DELETE RESTRICT
);

CREATE UNIQUE INDEX resources_labor_rates_active_start_unique
    ON resources_labor_rates (tenant_id, work_center_id, effective_from)
    WHERE cancelled_at IS NULL;

CREATE INDEX resources_labor_rates_tenant_work_center_start_idx
    ON resources_labor_rates (tenant_id, work_center_id, effective_from, id);

CREATE TABLE resources_machine_rates (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    machine_id UUID NOT NULL,
    depreciation_per_hour NUMERIC(15, 6) NOT NULL CHECK (depreciation_per_hour >= 0),
    energy_per_hour NUMERIC(15, 6) NOT NULL CHECK (energy_per_hour >= 0),
    maintenance_per_hour NUMERIC(15, 6) NOT NULL CHECK (maintenance_per_hour >= 0),
    hourly_rate NUMERIC(15, 6) NOT NULL CHECK (hourly_rate >= 0),
    effective_from DATE NOT NULL,
    idempotency_key UUID NOT NULL,
    created_by_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    cancelled_at TIMESTAMPTZ,
    cancelled_by_user_id UUID REFERENCES users(id) ON DELETE RESTRICT,
    CONSTRAINT resources_machine_rates_tenant_id_id_unique UNIQUE (tenant_id, id),
    CONSTRAINT resources_machine_rates_tenant_idempotency_unique
        UNIQUE (tenant_id, idempotency_key),
    CONSTRAINT resources_machine_rates_total_check CHECK (
        hourly_rate = depreciation_per_hour + energy_per_hour + maintenance_per_hour
    ),
    CONSTRAINT resources_machine_rates_cancellation_pair_check CHECK (
        (cancelled_at IS NULL) = (cancelled_by_user_id IS NULL)
    ),
    FOREIGN KEY (tenant_id, machine_id)
        REFERENCES resources_machines (tenant_id, id) ON DELETE RESTRICT
);

CREATE UNIQUE INDEX resources_machine_rates_active_start_unique
    ON resources_machine_rates (tenant_id, machine_id, effective_from)
    WHERE cancelled_at IS NULL;

CREATE INDEX resources_machine_rates_tenant_machine_start_idx
    ON resources_machine_rates (tenant_id, machine_id, effective_from, id);

-- Imutabilidade das taxas: a única alteração permitida é o cancelamento (cancelled_at e
-- cancelled_by_user_id de NULL para valor), e uma taxa cancelada não muda mais.
CREATE FUNCTION resources_labor_rates_guard_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF OLD.cancelled_at IS NOT NULL
        OR (NEW.id, NEW.tenant_id, NEW.work_center_id, NEW.hourly_rate, NEW.effective_from,
            NEW.idempotency_key, NEW.created_by_user_id, NEW.created_at)
           IS DISTINCT FROM
           (OLD.id, OLD.tenant_id, OLD.work_center_id, OLD.hourly_rate, OLD.effective_from,
            OLD.idempotency_key, OLD.created_by_user_id, OLD.created_at)
    THEN
        RAISE EXCEPTION 'resources_labor_rates rows are immutable'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER resources_labor_rates_guard_update
BEFORE UPDATE ON resources_labor_rates
FOR EACH ROW
EXECUTE FUNCTION resources_labor_rates_guard_update();

CREATE FUNCTION resources_machine_rates_guard_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF OLD.cancelled_at IS NOT NULL
        OR (NEW.id, NEW.tenant_id, NEW.machine_id, NEW.depreciation_per_hour,
            NEW.energy_per_hour, NEW.maintenance_per_hour, NEW.hourly_rate,
            NEW.effective_from, NEW.idempotency_key, NEW.created_by_user_id, NEW.created_at)
           IS DISTINCT FROM
           (OLD.id, OLD.tenant_id, OLD.machine_id, OLD.depreciation_per_hour,
            OLD.energy_per_hour, OLD.maintenance_per_hour, OLD.hourly_rate,
            OLD.effective_from, OLD.idempotency_key, OLD.created_by_user_id, OLD.created_at)
    THEN
        RAISE EXCEPTION 'resources_machine_rates rows are immutable'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER resources_machine_rates_guard_update
BEFORE UPDATE ON resources_machine_rates
FOR EACH ROW
EXECUTE FUNCTION resources_machine_rates_guard_update();

-- Exclusão direta de taxa é recusada. A exclusão em cascata disparada pela remoção do
-- tenant (gatilho de FK, profundidade > 1) continua permitida.
CREATE FUNCTION resources_rates_guard_delete()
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

CREATE TRIGGER resources_labor_rates_guard_delete
BEFORE DELETE ON resources_labor_rates
FOR EACH ROW
EXECUTE FUNCTION resources_rates_guard_delete();

CREATE TRIGGER resources_machine_rates_guard_delete
BEFORE DELETE ON resources_machine_rates
FOR EACH ROW
EXECUTE FUNCTION resources_rates_guard_delete();

-- Auditoria de Resources (lista vigente da 0021 + ações e tipos do ADR-019).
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
            'resources.machine_rate.cancelled'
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
            'machine_rate'
        )
    );
