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

const RESOURCES_PERMISSIONS: [Permission; 4] = [
    Permission::ResourcesRead,
    Permission::ResourcesManage,
    Permission::ResourcesEmployeesRead,
    Permission::ResourcesEmployeesManage,
];

#[test]
fn resources_permission_keys_are_stable() {
    assert_eq!(Permission::ResourcesRead.key(), "resources.read");
    assert_eq!(Permission::ResourcesManage.key(), "resources.manage");
    assert_eq!(
        Permission::ResourcesEmployeesRead.key(),
        "resources.employees.read"
    );
    assert_eq!(
        Permission::ResourcesEmployeesManage.key(),
        "resources.employees.manage"
    );
}

#[test]
fn production_manager_has_exactly_the_permissions_granted_by_the_adrs() {
    assert_eq!(
        Role::from_key("production_manager"),
        Some(Role::ProductionManager)
    );
    assert_eq!(Role::ProductionManager.key(), "production_manager");
    assert!(Role::ALL.contains(&Role::ProductionManager));
    let expected = [
        Permission::ResourcesRead,
        Permission::ResourcesManage,
        Permission::ResourcesEmployeesRead,
        Permission::ResourcesEmployeesManage,
        Permission::InventoryCostsRead,
        Permission::NotificationsRead,
        Permission::EngineeringRead,
        Permission::EngineeringManage,
        Permission::CostingRead,
        Permission::CostingManage,
        Permission::ProductionRead,
        Permission::ProductionManage,
        Permission::CatalogRead,
        Permission::MaterialsRead,
        Permission::InventoryRead,
    ];
    let granted = Role::ProductionManager.permissions();
    assert_eq!(granted.len(), expected.len());
    for permission in expected {
        assert!(granted.contains(&permission), "{permission:?}");
    }
}

#[test]
fn resources_permissions_follow_the_adr_019_matrix() {
    for role in [Role::Owner, Role::Administrator] {
        for permission in RESOURCES_PERMISSIONS {
            assert!(role.allows(permission), "{role:?} {permission:?}");
        }
    }
    assert!(Role::Auditor.allows(Permission::ResourcesRead));
    assert!(!Role::Auditor.allows(Permission::ResourcesManage));
    assert!(!Role::Auditor.allows(Permission::ResourcesEmployeesRead));
    assert!(!Role::Auditor.allows(Permission::ResourcesEmployeesManage));
    for role in [
        Role::CatalogManager,
        Role::MaterialsManager,
        Role::InventoryManager,
        Role::ProcurementManager,
        Role::CustomerManager,
    ] {
        for permission in RESOURCES_PERMISSIONS {
            assert!(!role.allows(permission), "{role:?} {permission:?}");
        }
    }
}

const ENGINEERING_PERMISSIONS: [Permission; 2] =
    [Permission::EngineeringRead, Permission::EngineeringManage];

#[test]
fn engineering_permission_keys_are_stable() {
    assert_eq!(Permission::EngineeringRead.key(), "engineering.read");
    assert_eq!(Permission::EngineeringManage.key(), "engineering.manage");
}

#[test]
fn engineering_permissions_follow_the_adr_021_matrix() {
    for role in [Role::Owner, Role::Administrator, Role::ProductionManager] {
        for permission in ENGINEERING_PERMISSIONS {
            assert!(role.allows(permission), "{role:?} {permission:?}");
        }
    }
    assert!(Role::Auditor.allows(Permission::EngineeringRead));
    assert!(!Role::Auditor.allows(Permission::EngineeringManage));
    for role in [
        Role::CatalogManager,
        Role::MaterialsManager,
        Role::InventoryManager,
        Role::ProcurementManager,
        Role::CustomerManager,
    ] {
        for permission in ENGINEERING_PERMISSIONS {
            assert!(!role.allows(permission), "{role:?} {permission:?}");
        }
    }
}

#[test]
fn engineering_permissions_do_not_change_previous_role_permissions() {
    let previous_counts = [
        (Role::Owner, 21),
        (Role::Administrator, 20),
        (Role::CatalogManager, 3),
        (Role::MaterialsManager, 3),
        (Role::InventoryManager, 6),
        (Role::ProcurementManager, 6),
        (Role::CustomerManager, 3),
        (Role::Auditor, 11),
        (Role::ProductionManager, 9),
    ];
    for (role, previous) in previous_counts {
        let non_engineering = role
            .permissions()
            .iter()
            .filter(|permission| {
                !ENGINEERING_PERMISSIONS.contains(permission)
                    && !COSTING_PERMISSIONS.contains(permission)
                    && !PRODUCTION_PERMISSIONS.contains(permission)
            })
            .count();
        assert_eq!(non_engineering, previous, "{role:?}");
    }
}

const COSTING_PERMISSIONS: [Permission; 2] = [Permission::CostingRead, Permission::CostingManage];

#[test]
fn costing_permission_keys_are_stable() {
    assert_eq!(Permission::CostingRead.key(), "costing.read");
    assert_eq!(Permission::CostingManage.key(), "costing.manage");
}

#[test]
fn costing_permissions_follow_the_adr_022_matrix() {
    for role in [Role::Owner, Role::Administrator, Role::ProductionManager] {
        for permission in COSTING_PERMISSIONS {
            assert!(role.allows(permission), "{role:?} {permission:?}");
        }
    }
    assert!(Role::Auditor.allows(Permission::CostingRead));
    assert!(!Role::Auditor.allows(Permission::CostingManage));
    for role in [
        Role::CatalogManager,
        Role::MaterialsManager,
        Role::InventoryManager,
        Role::ProcurementManager,
        Role::CustomerManager,
    ] {
        for permission in COSTING_PERMISSIONS {
            assert!(!role.allows(permission), "{role:?} {permission:?}");
        }
    }
}

#[test]
fn costing_permissions_do_not_change_previous_role_permissions() {
    let previous_counts = [
        (Role::Owner, 23),
        (Role::Administrator, 22),
        (Role::CatalogManager, 3),
        (Role::MaterialsManager, 3),
        (Role::InventoryManager, 6),
        (Role::ProcurementManager, 6),
        (Role::CustomerManager, 3),
        (Role::Auditor, 12),
        (Role::ProductionManager, 11),
    ];
    for (role, previous) in previous_counts {
        let non_costing = role
            .permissions()
            .iter()
            .filter(|permission| {
                !COSTING_PERMISSIONS.contains(permission)
                    && !PRODUCTION_PERMISSIONS.contains(permission)
            })
            .count();
        assert_eq!(non_costing, previous, "{role:?}");
    }
}

/// Invariante do ADR-022 (research R9, D9): as rotas de Costing mostram custos médios e taxas,
/// então todo papel com `costing.read` também pode ver custos de estoque e recursos.
#[test]
fn every_role_with_costing_read_also_reads_inventory_costs_and_resources() {
    for role in Role::ALL {
        if role.allows(Permission::CostingRead) {
            assert!(role.allows(Permission::InventoryCostsRead), "{role:?}");
            assert!(role.allows(Permission::ResourcesRead), "{role:?}");
        }
        if role.allows(Permission::CostingManage) {
            assert!(role.allows(Permission::CostingRead), "{role:?}");
        }
    }
}

const PRODUCTION_PERMISSIONS: [Permission; 2] =
    [Permission::ProductionRead, Permission::ProductionManage];

#[test]
fn production_permission_keys_are_stable() {
    assert_eq!(Permission::ProductionRead.key(), "production.read");
    assert_eq!(Permission::ProductionManage.key(), "production.manage");
}

/// Matriz do ADR-023 (clarify Q3): `owner`, `administrator` e `production_manager` recebem
/// ambas; `auditor` só a leitura; nenhum outro papel recebe.
#[test]
fn production_permissions_follow_the_adr_023_matrix() {
    for role in [Role::Owner, Role::Administrator, Role::ProductionManager] {
        for permission in PRODUCTION_PERMISSIONS {
            assert!(role.allows(permission), "{role:?} {permission:?}");
        }
    }
    assert!(Role::Auditor.allows(Permission::ProductionRead));
    assert!(!Role::Auditor.allows(Permission::ProductionManage));
    for role in [
        Role::CatalogManager,
        Role::MaterialsManager,
        Role::InventoryManager,
        Role::ProcurementManager,
        Role::CustomerManager,
    ] {
        for permission in PRODUCTION_PERMISSIONS {
            assert!(!role.allows(permission), "{role:?} {permission:?}");
        }
    }
}

#[test]
fn production_permissions_do_not_change_previous_role_permissions() {
    let previous_counts = [
        (Role::Owner, 25),
        (Role::Administrator, 24),
        (Role::CatalogManager, 3),
        (Role::MaterialsManager, 3),
        (Role::InventoryManager, 6),
        (Role::ProcurementManager, 6),
        (Role::CustomerManager, 3),
        (Role::Auditor, 13),
        (Role::ProductionManager, 13),
    ];
    for (role, previous) in previous_counts {
        let non_production = role
            .permissions()
            .iter()
            .filter(|permission| !PRODUCTION_PERMISSIONS.contains(permission))
            .count();
        assert_eq!(non_production, previous, "{role:?}");
    }
}

/// P1-111: `production_manager` lê catálogo, materiais e estoque para selecionar variantes e
/// materiais nas telas industriais, sem receber escrita nesses contextos.
#[test]
fn production_manager_reads_catalog_materials_and_inventory_without_writing_them() {
    for permission in [
        Permission::CatalogRead,
        Permission::MaterialsRead,
        Permission::InventoryRead,
    ] {
        assert!(Role::ProductionManager.allows(permission), "{permission:?}");
    }
    for permission in [
        Permission::CatalogWrite,
        Permission::MaterialsManage,
        Permission::InventoryAdjust,
    ] {
        assert!(
            !Role::ProductionManager.allows(permission),
            "{permission:?}"
        );
    }
}

/// P1-112: `inventory_manager` lê o catálogo para localizar e identificar a variante cujo saldo
/// consulta ou movimenta, porque Inventory responde apenas com IDs; não recebe escrita no Catalog.
#[test]
fn inventory_manager_reads_catalog_to_locate_variants_without_writing_it() {
    let expected = [
        Permission::MaterialsRead,
        Permission::InventoryRead,
        Permission::InventoryAdjust,
        Permission::InventoryCostsRead,
        Permission::NotificationsRead,
        Permission::CatalogRead,
    ];
    let granted = Role::InventoryManager.permissions();
    assert_eq!(granted.len(), expected.len());
    for permission in expected {
        assert!(granted.contains(&permission), "{permission:?}");
    }
    assert!(!Role::InventoryManager.allows(Permission::CatalogWrite));
}

/// P1-112: `procurement_manager` compra somente materiais (ADR-008); `inventory.stock.adjust`
/// existe para o recebimento e não justifica conceder leitura de catálogo ou de saldos.
#[test]
fn procurement_manager_does_not_gain_catalog_or_stock_reads() {
    for permission in [
        Permission::CatalogRead,
        Permission::CatalogWrite,
        Permission::InventoryRead,
    ] {
        assert!(
            !Role::ProcurementManager.allows(permission),
            "{permission:?}"
        );
    }
}
