-- Product Engineering (ADR-021): versões por variante com a ficha técnica (itens) e o roteiro
-- (operações) juntos. Estados draft -> approved -> obsolete; uma vigente e um rascunho por
-- variante; versão aprovada ou obsoleta imutável. Quantidades e minutos NUMERIC com 6 casas e
-- perda planejada com 4 casas, sem arredondamento (a aplicação recusa casas a mais).

-- Cabeçalho por variante: guarda o próximo número de versão e é a linha travada para
-- serializar as transições da variante.
CREATE TABLE engineering_variant_specifications (
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    variant_id UUID NOT NULL,
    next_version_number INTEGER NOT NULL DEFAULT 1 CHECK (next_version_number >= 1),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, variant_id),
    FOREIGN KEY (tenant_id, variant_id)
        REFERENCES catalog_variants (tenant_id, id) ON DELETE RESTRICT
);

CREATE TABLE engineering_specification_versions (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    variant_id UUID NOT NULL,
    version_number INTEGER NOT NULL CHECK (version_number >= 1),
    status TEXT NOT NULL CHECK (status IN ('draft', 'approved', 'obsolete')),
    revision INTEGER NOT NULL DEFAULT 1 CHECK (revision >= 1),
    origin TEXT NOT NULL CHECK (origin IN ('empty', 'revision', 'copy')),
    source_version_id UUID,
    notes TEXT CHECK (
        notes IS NULL OR (char_length(notes) BETWEEN 1 AND 1000 AND notes = btrim(notes))
    ),
    creation_idempotency_key UUID NOT NULL,
    created_by UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    approved_by UUID REFERENCES users(id) ON DELETE RESTRICT,
    obsoleted_by UUID REFERENCES users(id) ON DELETE RESTRICT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    approved_at TIMESTAMPTZ,
    obsoleted_at TIMESTAMPTZ,
    CONSTRAINT engineering_versions_tenant_id_unique UNIQUE (tenant_id, id),
    CONSTRAINT engineering_versions_tenant_variant_id_unique UNIQUE (tenant_id, variant_id, id),
    CONSTRAINT engineering_versions_variant_number_unique
        UNIQUE (tenant_id, variant_id, version_number),
    CONSTRAINT engineering_versions_tenant_idempotency_unique
        UNIQUE (tenant_id, creation_idempotency_key),
    -- A origem de uma revisão ou cópia pode ficar nula quando o rascunho de origem é excluído.
    CONSTRAINT engineering_versions_origin_check CHECK (
        origin <> 'empty' OR source_version_id IS NULL
    ),
    CONSTRAINT engineering_versions_approval_check CHECK (
        (status = 'draft') = (approved_at IS NULL)
        AND (approved_at IS NULL) = (approved_by IS NULL)
    ),
    CONSTRAINT engineering_versions_obsolescence_check CHECK (
        (status = 'obsolete') = (obsoleted_at IS NOT NULL)
        AND (obsoleted_at IS NULL) = (obsoleted_by IS NULL)
    ),
    FOREIGN KEY (tenant_id, variant_id)
        REFERENCES engineering_variant_specifications (tenant_id, variant_id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, source_version_id)
        REFERENCES engineering_specification_versions (tenant_id, id)
        ON DELETE SET NULL (source_version_id)
);

-- No máximo uma versão vigente e um rascunho aberto por variante, mesmo sob concorrência.
CREATE UNIQUE INDEX engineering_versions_one_approved_per_variant
    ON engineering_specification_versions (tenant_id, variant_id)
    WHERE status = 'approved';

CREATE UNIQUE INDEX engineering_versions_one_draft_per_variant
    ON engineering_specification_versions (tenant_id, variant_id)
    WHERE status = 'draft';

CREATE INDEX engineering_versions_tenant_source_idx
    ON engineering_specification_versions (tenant_id, source_version_id)
    WHERE source_version_id IS NOT NULL;

-- Registro dos pedidos de criação por Idempotency-Key: a chave continua consumida mesmo
-- depois que o rascunho criado é excluído (version_id passa a nulo).
CREATE TABLE engineering_creation_requests (
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    idempotency_key UUID NOT NULL,
    variant_id UUID NOT NULL,
    source_version_id UUID,
    notes TEXT,
    version_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, idempotency_key),
    FOREIGN KEY (tenant_id, version_id)
        REFERENCES engineering_specification_versions (tenant_id, id)
        ON DELETE SET NULL (version_id)
);

CREATE INDEX engineering_creation_requests_tenant_version_idx
    ON engineering_creation_requests (tenant_id, version_id)
    WHERE version_id IS NOT NULL;

CREATE TABLE engineering_specification_items (
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    version_id UUID NOT NULL,
    material_id UUID NOT NULL,
    position SMALLINT NOT NULL CHECK (position BETWEEN 1 AND 200),
    kind TEXT NOT NULL CHECK (kind IN ('direct_material', 'packaging')),
    quantity NUMERIC(18, 6) NOT NULL CHECK (quantity > 0),
    unit_code TEXT NOT NULL,
    base_unit_code TEXT NOT NULL,
    base_quantity NUMERIC(18, 6) NOT NULL CHECK (base_quantity > 0),
    planned_loss_percent NUMERIC(7, 4) NOT NULL CHECK (
        planned_loss_percent >= 0 AND planned_loss_percent < 100
    ),
    PRIMARY KEY (tenant_id, version_id, material_id),
    CONSTRAINT engineering_items_version_position_unique UNIQUE (tenant_id, version_id, position),
    FOREIGN KEY (tenant_id, version_id)
        REFERENCES engineering_specification_versions (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, material_id)
        REFERENCES materials (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, material_id, unit_code)
        REFERENCES materials_unit_conversions (tenant_id, material_id, unit_code)
        ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, material_id, base_unit_code)
        REFERENCES materials_unit_conversions (tenant_id, material_id, unit_code)
        ON DELETE RESTRICT
);

CREATE INDEX engineering_items_tenant_material_idx
    ON engineering_specification_items (tenant_id, material_id);

CREATE INDEX engineering_items_tenant_material_unit_idx
    ON engineering_specification_items (tenant_id, material_id, unit_code);

CREATE TABLE engineering_specification_operations (
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    version_id UUID NOT NULL,
    sequence SMALLINT NOT NULL CHECK (sequence BETWEEN 1 AND 9999),
    name TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100 AND name = btrim(name)),
    work_center_id UUID NOT NULL,
    machine_id UUID,
    setup_minutes NUMERIC(12, 6) NOT NULL CHECK (setup_minutes >= 0),
    run_minutes_per_unit NUMERIC(12, 6) NOT NULL CHECK (run_minutes_per_unit >= 0),
    CONSTRAINT engineering_operations_time_check CHECK (
        setup_minutes > 0 OR run_minutes_per_unit > 0
    ),
    PRIMARY KEY (tenant_id, version_id, sequence),
    FOREIGN KEY (tenant_id, version_id)
        REFERENCES engineering_specification_versions (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, work_center_id)
        REFERENCES resources_work_centers (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, machine_id)
        REFERENCES resources_machines (tenant_id, id) ON DELETE RESTRICT
);

CREATE INDEX engineering_operations_tenant_work_center_idx
    ON engineering_specification_operations (tenant_id, work_center_id);

CREATE INDEX engineering_operations_tenant_machine_idx
    ON engineering_specification_operations (tenant_id, machine_id)
    WHERE machine_id IS NOT NULL;

-- Imutabilidade das versões (FR-006). Identidade, origem, chave e criação nunca mudam; a
-- única alteração da origem permitida é ficar nula (exclusão do rascunho de origem);
-- observação e número de edição só mudam em rascunho; só draft -> approved e
-- approved -> obsolete; dados de aprovação e obsolescência só mudam com a transição. Uma
-- versão fora de rascunho não pode ser excluída, exceto pela remoção em cascata do tenant
-- (gatilho de FK, profundidade > 1).
CREATE FUNCTION engineering_versions_guard()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF OLD.status = 'draft' OR pg_trigger_depth() > 1 THEN
            RETURN OLD;
        END IF;
        RAISE EXCEPTION 'engineering_specification_versions: only drafts can be deleted'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    IF (NEW.id, NEW.tenant_id, NEW.variant_id, NEW.version_number, NEW.origin,
        NEW.creation_idempotency_key, NEW.created_by, NEW.created_at)
       IS DISTINCT FROM
       (OLD.id, OLD.tenant_id, OLD.variant_id, OLD.version_number, OLD.origin,
        OLD.creation_idempotency_key, OLD.created_by, OLD.created_at)
       OR (NEW.source_version_id IS DISTINCT FROM OLD.source_version_id
           AND NEW.source_version_id IS NOT NULL)
    THEN
        RAISE EXCEPTION 'engineering_specification_versions: identity is immutable'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    IF OLD.status <> 'draft'
       AND (NEW.notes, NEW.revision) IS DISTINCT FROM (OLD.notes, OLD.revision)
    THEN
        RAISE EXCEPTION 'engineering_specification_versions: approved versions are immutable'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    IF NEW.status IS DISTINCT FROM OLD.status
       AND NOT ((OLD.status = 'draft' AND NEW.status = 'approved')
                OR (OLD.status = 'approved' AND NEW.status = 'obsolete'))
    THEN
        RAISE EXCEPTION 'engineering_specification_versions: invalid status transition'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    IF NEW.status = OLD.status
       AND (NEW.approved_by, NEW.approved_at, NEW.obsoleted_by, NEW.obsoleted_at)
           IS DISTINCT FROM
           (OLD.approved_by, OLD.approved_at, OLD.obsoleted_by, OLD.obsoleted_at)
    THEN
        RAISE EXCEPTION 'engineering_specification_versions: transition data is immutable'
            USING ERRCODE = 'integrity_constraint_violation';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER engineering_versions_guard
BEFORE UPDATE OR DELETE ON engineering_specification_versions
FOR EACH ROW
EXECUTE FUNCTION engineering_versions_guard();

-- Itens e operações só mudam enquanto a versão-mãe é rascunho. A exclusão em cascata (da
-- versão rascunho ou do tenant inteiro, profundidade > 1) continua permitida.
CREATE FUNCTION engineering_content_guard()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
DECLARE
    parent_status TEXT;
BEGIN
    IF TG_OP = 'DELETE' AND pg_trigger_depth() > 1 THEN
        RETURN OLD;
    END IF;
    IF TG_OP IN ('UPDATE', 'DELETE') THEN
        SELECT status INTO parent_status
        FROM engineering_specification_versions
        WHERE tenant_id = OLD.tenant_id AND id = OLD.version_id;
        IF parent_status IS NOT NULL AND parent_status <> 'draft' THEN
            RAISE EXCEPTION '%: content of approved versions is immutable', TG_TABLE_NAME
                USING ERRCODE = 'integrity_constraint_violation';
        END IF;
    END IF;
    IF TG_OP IN ('INSERT', 'UPDATE') THEN
        SELECT status INTO parent_status
        FROM engineering_specification_versions
        WHERE tenant_id = NEW.tenant_id AND id = NEW.version_id;
        IF parent_status IS NOT NULL AND parent_status <> 'draft' THEN
            RAISE EXCEPTION '%: content of approved versions is immutable', TG_TABLE_NAME
                USING ERRCODE = 'integrity_constraint_violation';
        END IF;
        RETURN NEW;
    END IF;
    RETURN OLD;
END;
$$;

CREATE TRIGGER engineering_items_guard
BEFORE INSERT OR UPDATE OR DELETE ON engineering_specification_items
FOR EACH ROW
EXECUTE FUNCTION engineering_content_guard();

CREATE TRIGGER engineering_operations_guard
BEFORE INSERT OR UPDATE OR DELETE ON engineering_specification_operations
FOR EACH ROW
EXECUTE FUNCTION engineering_content_guard();

-- Auditoria de Product Engineering (lista vigente da 0022 + ações e tipo do ADR-021).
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
            'engineering.specification_version.obsoleted'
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
            'specification_version'
        )
    );
