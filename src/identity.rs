use uuid::Uuid;

pub mod application;
pub mod infrastructure;
pub mod recovery;
pub mod session_refresh;
pub mod staff_access;
pub mod team;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct UserId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TenantId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SessionId(pub Uuid);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct User {
    pub id: UserId,
    pub email: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tenant {
    pub id: TenantId,
    pub name: String,
    pub slug: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Membership {
    pub user_id: UserId,
    pub tenant_id: TenantId,
    pub is_owner: bool,
    pub role: Role,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Owner,
    Administrator,
    CatalogManager,
    MaterialsManager,
    InventoryManager,
    ProcurementManager,
    CustomerManager,
    Auditor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Permission {
    TeamRead,
    TeamManage,
    CatalogRead,
    CatalogWrite,
    MaterialsRead,
    MaterialsManage,
    InventoryRead,
    InventoryAdjust,
    ProcurementRead,
    ProcurementManage,
    CustomersRead,
    CustomersManage,
    PromotionsRead,
    PromotionsManage,
    NotificationsRead,
    AuditRead,
    StorefrontContentRead,
    StorefrontContentManage,
    StorefrontSettingsManage,
    ShippingRead,
    ShippingManage,
    SalesOrdersRead,
    SalesOrdersManage,
}

const OWNER_PERMISSIONS: &[Permission] = &[
    Permission::TeamRead,
    Permission::TeamManage,
    Permission::CatalogRead,
    Permission::CatalogWrite,
    Permission::MaterialsRead,
    Permission::MaterialsManage,
    Permission::InventoryRead,
    Permission::InventoryAdjust,
    Permission::ProcurementRead,
    Permission::ProcurementManage,
    Permission::CustomersRead,
    Permission::CustomersManage,
    Permission::PromotionsRead,
    Permission::PromotionsManage,
    Permission::NotificationsRead,
    Permission::AuditRead,
    Permission::StorefrontContentRead,
    Permission::StorefrontContentManage,
    Permission::StorefrontSettingsManage,
    Permission::ShippingRead,
    Permission::ShippingManage,
    Permission::SalesOrdersRead,
    Permission::SalesOrdersManage,
];

const ADMINISTRATOR_PERMISSIONS: &[Permission] = &[
    Permission::TeamRead,
    Permission::CatalogRead,
    Permission::CatalogWrite,
    Permission::MaterialsRead,
    Permission::MaterialsManage,
    Permission::InventoryRead,
    Permission::InventoryAdjust,
    Permission::ProcurementRead,
    Permission::ProcurementManage,
    Permission::CustomersRead,
    Permission::CustomersManage,
    Permission::PromotionsRead,
    Permission::PromotionsManage,
    Permission::NotificationsRead,
    Permission::AuditRead,
    Permission::StorefrontContentRead,
    Permission::StorefrontContentManage,
    Permission::StorefrontSettingsManage,
    Permission::ShippingRead,
    Permission::ShippingManage,
    Permission::SalesOrdersRead,
    Permission::SalesOrdersManage,
];

const AUDITOR_PERMISSIONS: &[Permission] = &[
    Permission::TeamRead,
    Permission::CatalogRead,
    Permission::MaterialsRead,
    Permission::InventoryRead,
    Permission::ProcurementRead,
    Permission::CustomersRead,
    Permission::PromotionsRead,
    Permission::NotificationsRead,
    Permission::AuditRead,
    Permission::StorefrontContentRead,
    Permission::ShippingRead,
    Permission::SalesOrdersRead,
];

impl Permission {
    pub const fn key(self) -> &'static str {
        match self {
            Self::TeamRead => "team.read",
            Self::TeamManage => "team.manage",
            Self::CatalogRead => "catalog.products.read",
            Self::CatalogWrite => "catalog.products.write",
            Self::MaterialsRead => "materials.read",
            Self::MaterialsManage => "materials.manage",
            Self::InventoryRead => "inventory.stock.read",
            Self::InventoryAdjust => "inventory.stock.adjust",
            Self::ProcurementRead => "procurement.orders.read",
            Self::ProcurementManage => "procurement.orders.manage",
            Self::CustomersRead => "customers.read",
            Self::CustomersManage => "customers.manage",
            Self::PromotionsRead => "promotions.read",
            Self::PromotionsManage => "promotions.manage",
            Self::NotificationsRead => "notifications.read",
            Self::AuditRead => "audit.read",
            Self::StorefrontContentRead => "storefront.content.read",
            Self::StorefrontContentManage => "storefront.content.manage",
            Self::StorefrontSettingsManage => "storefront.settings.manage",
            Self::ShippingRead => "shipping.read",
            Self::ShippingManage => "shipping.manage",
            Self::SalesOrdersRead => "sales.orders.read",
            Self::SalesOrdersManage => "sales.orders.manage",
        }
    }
}

impl Role {
    pub const ALL: [Self; 8] = [
        Self::Owner,
        Self::Administrator,
        Self::CatalogManager,
        Self::MaterialsManager,
        Self::InventoryManager,
        Self::ProcurementManager,
        Self::CustomerManager,
        Self::Auditor,
    ];

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.key() == key)
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Administrator => "administrator",
            Self::CatalogManager => "catalog_manager",
            Self::MaterialsManager => "materials_manager",
            Self::InventoryManager => "inventory_manager",
            Self::ProcurementManager => "procurement_manager",
            Self::CustomerManager => "customer_manager",
            Self::Auditor => "auditor",
        }
    }

    pub const fn permissions(self) -> &'static [Permission] {
        match self {
            Self::Owner => OWNER_PERMISSIONS,
            Self::Administrator => ADMINISTRATOR_PERMISSIONS,
            Self::CatalogManager => &[
                Permission::CatalogRead,
                Permission::CatalogWrite,
                Permission::NotificationsRead,
                Permission::StorefrontContentRead,
                Permission::StorefrontContentManage,
            ],
            Self::MaterialsManager => &[
                Permission::MaterialsRead,
                Permission::MaterialsManage,
                Permission::NotificationsRead,
            ],
            Self::InventoryManager => &[
                Permission::MaterialsRead,
                Permission::InventoryRead,
                Permission::InventoryAdjust,
                Permission::NotificationsRead,
                Permission::CatalogRead,
            ],
            Self::ProcurementManager => &[
                Permission::MaterialsRead,
                Permission::InventoryAdjust,
                Permission::ProcurementRead,
                Permission::ProcurementManage,
                Permission::NotificationsRead,
            ],
            Self::CustomerManager => &[
                Permission::CustomersRead,
                Permission::CustomersManage,
                Permission::NotificationsRead,
                Permission::SalesOrdersRead,
                Permission::SalesOrdersManage,
            ],
            Self::Auditor => AUDITOR_PERMISSIONS,
        }
    }

    pub fn allows(self, permission: Permission) -> bool {
        self.permissions().contains(&permission)
    }
}

pub fn can_select_tenant(user_id: UserId, tenant_id: TenantId, memberships: &[Membership]) -> bool {
    memberships
        .iter()
        .any(|membership| membership.user_id == user_id && membership.tenant_id == tenant_id)
}

#[cfg(test)]
#[path = "../tests/unit/identity.rs"]
mod tests;
