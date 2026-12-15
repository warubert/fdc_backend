-- Remoção de membro por desativação lógica (ADR-015): a linha permanece para preservar
-- cupons, convites e auditoria que referenciam a membership.
ALTER TABLE memberships ADD COLUMN removed_at TIMESTAMPTZ;

ALTER TABLE memberships
    ADD CONSTRAINT memberships_owner_not_removed_check
    CHECK (NOT is_owner OR removed_at IS NULL);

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
    );
