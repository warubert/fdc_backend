ALTER TABLE memberships
    ADD COLUMN role_key TEXT NOT NULL DEFAULT 'auditor';

UPDATE memberships SET role_key = 'owner' WHERE is_owner;

ALTER TABLE memberships
    ADD CONSTRAINT memberships_role_key_check CHECK (
        role_key IN (
            'owner',
            'administrator',
            'catalog_manager',
            'inventory_manager',
            'procurement_manager',
            'customer_manager',
            'auditor'
        )
    ),
    ADD CONSTRAINT memberships_owner_role_check CHECK (
        (is_owner AND role_key = 'owner') OR (NOT is_owner AND role_key <> 'owner')
    );

CREATE TABLE team_invitations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    email TEXT NOT NULL,
    role_key TEXT NOT NULL CHECK (
        role_key IN (
            'administrator',
            'catalog_manager',
            'inventory_manager',
            'procurement_manager',
            'customer_manager',
            'auditor'
        )
    ),
    token_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    created_by_user_id UUID NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    accepted_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (created_by_user_id, tenant_id)
        REFERENCES memberships (user_id, tenant_id) ON DELETE CASCADE,
    CHECK (expires_at > created_at),
    CHECK (accepted_at IS NULL OR revoked_at IS NULL)
);

CREATE UNIQUE INDEX team_invitations_pending_email_unique
    ON team_invitations (tenant_id, lower(email))
    WHERE accepted_at IS NULL AND revoked_at IS NULL;

CREATE INDEX team_invitations_tenant_created_idx
    ON team_invitations (tenant_id, created_at DESC);

CREATE TABLE audit_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    actor_user_id UUID NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    action TEXT NOT NULL CHECK (
        action IN (
            'team.invitation.created',
            'team.invitation.accepted',
            'team.invitation.delivery_failed',
            'team.member.role_changed'
        )
    ),
    entity_type TEXT NOT NULL CHECK (entity_type IN ('invitation', 'membership')),
    entity_id UUID NOT NULL,
    reason TEXT,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX audit_events_tenant_occurred_idx
    ON audit_events (tenant_id, occurred_at DESC, id);