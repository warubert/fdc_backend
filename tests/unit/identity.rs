use super::{Membership, Permission, Role, TenantId, UserId, can_select_tenant};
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
        role: Role::Owner,
    }];

    assert!(can_select_tenant(user_id, tenant_id, &memberships));
    assert!(!can_select_tenant(user_id, other_tenant_id, &memberships));
    assert!(!can_select_tenant(other_user_id, tenant_id, &memberships));
}

#[test]
fn role_permissions_follow_least_privilege_matrix() {
    assert!(Role::Owner.allows(Permission::TeamManage));
    assert!(Role::Administrator.allows(Permission::CatalogWrite));
    assert!(!Role::Administrator.allows(Permission::TeamManage));
    assert!(Role::InventoryManager.allows(Permission::InventoryAdjust));
    assert!(!Role::InventoryManager.allows(Permission::ProcurementManage));
    assert!(Role::Auditor.allows(Permission::AuditRead));
    assert!(!Role::Auditor.allows(Permission::CustomersManage));
}

#[test]
fn role_keys_are_stable_and_unknown_roles_are_rejected() {
    assert_eq!(Role::from_key("owner"), Some(Role::Owner));
    assert_eq!(
        Role::from_key("catalog_manager"),
        Some(Role::CatalogManager)
    );
    assert_eq!(
        Role::from_key("materials_manager"),
        Some(Role::MaterialsManager)
    );
    assert_eq!(Role::from_key("owner_admin"), None);
    assert_eq!(Permission::CatalogWrite.key(), "catalog.products.write");
    assert_eq!(Permission::MaterialsManage.key(), "materials.manage");
}

#[test]
fn materials_permissions_are_separate_from_inventory_permissions() {
    assert!(Role::MaterialsManager.allows(Permission::MaterialsManage));
    assert!(Role::MaterialsManager.allows(Permission::MaterialsRead));
    assert!(!Role::MaterialsManager.allows(Permission::InventoryAdjust));
    assert!(Role::InventoryManager.allows(Permission::InventoryAdjust));
    assert!(Role::InventoryManager.allows(Permission::MaterialsRead));
    assert!(!Role::InventoryManager.allows(Permission::MaterialsManage));
    assert!(Role::Auditor.allows(Permission::MaterialsRead));
    assert!(!Role::Auditor.allows(Permission::MaterialsManage));
}

#[test]
fn procurement_manager_can_select_materials_and_receive_stock() {
    assert!(Role::ProcurementManager.allows(Permission::ProcurementManage));
    assert!(Role::ProcurementManager.allows(Permission::MaterialsRead));
    assert!(Role::ProcurementManager.allows(Permission::InventoryAdjust));
    assert!(!Role::ProcurementManager.allows(Permission::MaterialsManage));
}

#[test]
fn inventory_cost_permission_is_granted_only_to_cost_roles() {
    assert_eq!(Permission::InventoryCostsRead.key(), "inventory.costs.read");
    for role in [
        Role::Owner,
        Role::Administrator,
        Role::Auditor,
        Role::InventoryManager,
        Role::ProcurementManager,
    ] {
        assert!(role.allows(Permission::InventoryCostsRead), "{role:?}");
    }
    for role in [
        Role::CatalogManager,
        Role::MaterialsManager,
        Role::CustomerManager,
    ] {
        assert!(!role.allows(Permission::InventoryCostsRead), "{role:?}");
    }
    assert!(!Role::ProcurementManager.allows(Permission::InventoryRead));
}
