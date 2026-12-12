use super::{Membership, TenantId, UserId, can_select_tenant};
use uuid::Uuid;

#[test]
fn tenant_selection_requires_membership_for_authenticated_user() {
    let user_id = UserId(Uuid::new_v4());
    let other_user_id = UserId(Uuid::new_v4());
    let tenant_id = TenantId(Uuid::new_v4());
    let other_tenant_id = TenantId(Uuid::new_v4());
    let memberships = [Membership {
        user_id,
        tenant_id,
        is_owner: true,
    }];

    assert!(can_select_tenant(user_id, tenant_id, &memberships));
    assert!(!can_select_tenant(user_id, other_tenant_id, &memberships));
    assert!(!can_select_tenant(other_user_id, tenant_id, &memberships));
}
