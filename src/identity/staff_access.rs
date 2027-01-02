//! Autorização das operações de pedido para o Sales (ADR-035): a loja é a ativa da sessão.

use super::{
    Permission,
    application::{AuthenticatedSession, IdentityError, IdentityService},
};
use crate::sales::admin::{OrderPermission, StaffAccess, StaffError, StaffScope};
use async_trait::async_trait;

/// A sessão de uma requisição administrativa.
pub struct SessionStaffAccess {
    identity: IdentityService,
    session: AuthenticatedSession,
}

impl SessionStaffAccess {
    pub fn new(identity: IdentityService, session: AuthenticatedSession) -> Self {
        Self { identity, session }
    }
}

#[async_trait]
impl StaffAccess for SessionStaffAccess {
    async fn require(&self, permission: OrderPermission) -> Result<StaffScope, StaffError> {
        let permission = match permission {
            OrderPermission::Read => Permission::SalesOrdersRead,
            OrderPermission::Manage => Permission::SalesOrdersManage,
            // Os custos são do catálogo: quem não os vê lá não os vê nas vendas.
            OrderPermission::ReadCosts => Permission::CatalogRead,
        };
        let tenant_id = self
            .identity
            .require_permission(&self.session, permission)
            .await
            .map_err(|error| match error {
                IdentityError::Unauthenticated => StaffError::Unauthenticated,
                IdentityError::Forbidden => StaffError::Forbidden,
                IdentityError::Unavailable => StaffError::Unavailable,
                IdentityError::Validation | IdentityError::Conflict | IdentityError::Internal => {
                    StaffError::Internal
                }
            })?;
        Ok(StaffScope {
            tenant_id,
            user_id: self.session.user_id,
        })
    }
}
