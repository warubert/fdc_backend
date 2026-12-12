use uuid::Uuid;

pub mod application;
pub mod infrastructure;
pub mod recovery;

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
}

pub fn can_select_tenant(user_id: UserId, tenant_id: TenantId, memberships: &[Membership]) -> bool {
    memberships
        .iter()
        .any(|membership| membership.user_id == user_id && membership.tenant_id == tenant_id)
}

#[cfg(test)]
#[path = "../tests/unit/identity.rs"]
mod tests;
