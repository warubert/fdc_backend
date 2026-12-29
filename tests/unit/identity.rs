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

/// Simplificação (ADR-027): o papel `production_manager` e as permissões de recursos, ficha
/// técnica, custeio, produção e valorização do estoque (`inventory.costs.read`) deixaram de
/// existir.
#[test]
fn simplification_removes_production_manager_and_keeps_previous_matrix() {
    assert_eq!(Role::from_key("production_manager"), None);
    assert_eq!(Role::ALL.len(), 8);
    let counts = [
        (Role::Owner, 23),
        (Role::Administrator, 22),
        (Role::CatalogManager, 5),
        (Role::MaterialsManager, 3),
        (Role::InventoryManager, 5),
        (Role::ProcurementManager, 5),
        (Role::CustomerManager, 5),
        (Role::Auditor, 12),
    ];
    for (role, expected) in counts {
        assert_eq!(role.permissions().len(), expected, "{role:?}");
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

/// Parte 2, Ciclo 1 (ADR-028): permissões da vitrine separadas das do catálogo.
#[test]
fn storefront_permissions_follow_the_clarified_matrix() {
    assert_eq!(
        Permission::StorefrontContentRead.key(),
        "storefront.content.read"
    );
    assert_eq!(
        Permission::StorefrontContentManage.key(),
        "storefront.content.manage"
    );
    assert_eq!(
        Permission::StorefrontSettingsManage.key(),
        "storefront.settings.manage"
    );
    for role in Role::ALL {
        let expected = match role {
            Role::Owner | Role::Administrator => (true, true, true),
            Role::CatalogManager => (true, true, false),
            Role::Auditor => (true, false, false),
            Role::MaterialsManager
            | Role::InventoryManager
            | Role::ProcurementManager
            | Role::CustomerManager => (false, false, false),
        };
        let granted = (
            role.allows(Permission::StorefrontContentRead),
            role.allows(Permission::StorefrontContentManage),
            role.allows(Permission::StorefrontSettingsManage),
        );
        assert_eq!(granted, expected, "{role:?}");
    }
}

/// Parte 2, Ciclo 6 (ADR-033): só Owner e Administrator gerenciam a entrega; Auditor lê.
#[test]
fn shipping_permissions_are_limited_to_owner_administrator_and_auditor_reading() {
    assert_eq!(Permission::ShippingRead.key(), "shipping.read");
    assert_eq!(Permission::ShippingManage.key(), "shipping.manage");
    for role in Role::ALL {
        let expected = match role {
            Role::Owner | Role::Administrator => (true, true),
            Role::Auditor => (true, false),
            Role::CatalogManager
            | Role::MaterialsManager
            | Role::InventoryManager
            | Role::ProcurementManager
            | Role::CustomerManager => (false, false),
        };
        let granted = (
            role.allows(Permission::ShippingRead),
            role.allows(Permission::ShippingManage),
        );
        assert_eq!(granted, expected, "{role:?}");
    }
}

/// Ciclo 8 (ADR-035, FR-005): quem consulta e quem opera pedidos.
#[test]
fn order_permissions_follow_the_role_matrix() {
    for role in Role::ALL {
        let read = matches!(
            role,
            Role::Owner | Role::Administrator | Role::CustomerManager | Role::Auditor
        );
        let manage = matches!(
            role,
            Role::Owner | Role::Administrator | Role::CustomerManager
        );
        assert_eq!(role.allows(Permission::SalesOrdersRead), read, "{role:?}");
        assert_eq!(
            role.allows(Permission::SalesOrdersManage),
            manage,
            "{role:?}"
        );
    }
    assert_eq!(Permission::SalesOrdersRead.key(), "sales.orders.read");
    assert_eq!(Permission::SalesOrdersManage.key(), "sales.orders.manage");
}
