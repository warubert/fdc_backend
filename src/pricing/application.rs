use super::{Currency, PriceError, ProductPrice};
use crate::{
    catalog::VariantId,
    identity::{
        Permission, TenantId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::sync::Arc;
use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum PricingApplicationError {
    #[error("price input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("catalog permission is required")]
    Forbidden,
    #[error("variant was not found")]
    NotFound,
    #[error("price operation conflicts with current state")]
    Conflict,
    #[error("pricing storage is unavailable")]
    Storage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum PricingRepositoryError {
    #[error("pricing repository operation failed")]
    Storage,
    #[error("variant was not found")]
    NotFound,
    #[error("price operation conflicts with current state")]
    Conflict,
}

#[async_trait]
pub trait PricingRepository: Send + Sync {
    async fn get_price(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<ProductPrice, PricingRepositoryError>;
    async fn set_price(
        &self,
        tenant_id: TenantId,
        price: ProductPrice,
    ) -> Result<(), PricingRepositoryError>;
}

#[derive(Clone)]
pub struct PricingService {
    identity: IdentityService,
    repository: Arc<dyn PricingRepository>,
}

impl PricingService {
    pub fn new(identity: IdentityService, repository: Arc<dyn PricingRepository>) -> Self {
        Self {
            identity,
            repository,
        }
    }

    pub async fn set_price(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
        amount: Decimal,
        currency: Currency,
    ) -> Result<(), PricingApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogWrite)
            .await
            .map_err(map_identity_error)?;
        let price = ProductPrice::new(variant_id, amount, currency).map_err(map_price_error)?;
        self.repository
            .set_price(tenant_id, price)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_price(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
    ) -> Result<ProductPrice, PricingApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogRead)
            .await
            .map_err(map_identity_error)?;
        self.repository
            .get_price(tenant_id, variant_id)
            .await
            .map_err(map_repository_error)
    }
}

fn map_identity_error(error: IdentityError) -> PricingApplicationError {
    match error {
        IdentityError::Unauthenticated => PricingApplicationError::Unauthenticated,
        IdentityError::Forbidden => PricingApplicationError::Forbidden,
        IdentityError::Validation => PricingApplicationError::Validation,
        IdentityError::Conflict => PricingApplicationError::Conflict,
        IdentityError::Unavailable | IdentityError::Internal => PricingApplicationError::Storage,
    }
}

fn map_price_error(_: PriceError) -> PricingApplicationError {
    PricingApplicationError::Validation
}

fn map_repository_error(error: PricingRepositoryError) -> PricingApplicationError {
    match error {
        PricingRepositoryError::Storage => PricingApplicationError::Storage,
        PricingRepositoryError::NotFound => PricingApplicationError::NotFound,
        PricingRepositoryError::Conflict => PricingApplicationError::Conflict,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/pricing/application.rs"]
mod tests;
