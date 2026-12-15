use super::{Coupon, CouponDiscount, CouponError, CouponStatus};
use crate::identity::{
    Permission, TenantId,
    application::{AuthenticatedSession, IdentityError, IdentityService},
};
use async_trait::async_trait;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum PromotionsApplicationError {
    #[error("coupon input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("promotion permission is required")]
    Forbidden,
    #[error("coupon was not found")]
    NotFound,
    #[error("coupon code conflicts with existing tenant data")]
    Conflict,
    #[error("promotion storage is unavailable")]
    Storage,
}

#[derive(Clone, Debug)]
pub struct CouponInput {
    pub code: String,
    pub discount: CouponDiscount,
    pub starts_at: Option<i64>,
    pub expires_at: Option<i64>,
    pub usage_limit: Option<u32>,
    pub per_customer_limit: Option<u32>,
    pub priority: i32,
    pub status: CouponStatus,
}

#[async_trait]
pub trait PromotionsRepository: Send + Sync {
    async fn list_coupons(
        &self,
        tenant_id: TenantId,
        status: Option<CouponStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Coupon>, PromotionsRepositoryError>;

    async fn get_coupon(
        &self,
        tenant_id: TenantId,
        coupon_id: Uuid,
    ) -> Result<Coupon, PromotionsRepositoryError>;

    async fn create_coupon(
        &self,
        actor: &AuthenticatedSession,
        coupon: Coupon,
    ) -> Result<(), PromotionsRepositoryError>;

    async fn update_coupon(
        &self,
        actor: &AuthenticatedSession,
        coupon: Coupon,
    ) -> Result<(), PromotionsRepositoryError>;

    async fn archive_coupon(
        &self,
        actor: &AuthenticatedSession,
        tenant_id: TenantId,
        coupon_id: Uuid,
    ) -> Result<Coupon, PromotionsRepositoryError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum PromotionsRepositoryError {
    #[error("promotions repository operation failed")]
    Storage,
    #[error("coupon was not found")]
    NotFound,
    #[error("coupon code conflicts with existing tenant data")]
    Conflict,
}

#[derive(Clone)]
pub struct PromotionsService {
    identity: IdentityService,
    repository: Arc<dyn PromotionsRepository>,
}

impl PromotionsService {
    pub fn new(identity: IdentityService, repository: Arc<dyn PromotionsRepository>) -> Self {
        Self {
            identity,
            repository,
        }
    }

    pub async fn list_coupons(
        &self,
        actor: &AuthenticatedSession,
        status: Option<CouponStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Coupon>, PromotionsApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        if !crate::application::is_valid_page(limit, offset) {
            return Err(PromotionsApplicationError::Validation);
        }
        self.repository
            .list_coupons(tenant_id, status, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_coupon(
        &self,
        actor: &AuthenticatedSession,
        coupon_id: Uuid,
    ) -> Result<Coupon, PromotionsApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        self.repository
            .get_coupon(tenant_id, coupon_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn create_coupon(
        &self,
        actor: &AuthenticatedSession,
        input: CouponInput,
    ) -> Result<Coupon, PromotionsApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let coupon = build_coupon(Uuid::new_v4(), tenant_id, input)?;
        self.repository
            .create_coupon(actor, coupon.clone())
            .await
            .map_err(map_repository_error)?;
        Ok(coupon)
    }

    pub async fn update_coupon(
        &self,
        actor: &AuthenticatedSession,
        coupon_id: Uuid,
        input: CouponInput,
    ) -> Result<Coupon, PromotionsApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let coupon = build_coupon(coupon_id, tenant_id, input)?;
        self.repository
            .update_coupon(actor, coupon.clone())
            .await
            .map_err(map_repository_error)?;
        Ok(coupon)
    }

    pub async fn archive_coupon(
        &self,
        actor: &AuthenticatedSession,
        coupon_id: Uuid,
    ) -> Result<Coupon, PromotionsApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        self.repository
            .archive_coupon(actor, tenant_id, coupon_id)
            .await
            .map_err(map_repository_error)
    }

    async fn require_read(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, PromotionsApplicationError> {
        self.identity
            .require_permission(actor, Permission::PromotionsRead)
            .await
            .map_err(map_identity_error)
    }

    async fn require_manage(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, PromotionsApplicationError> {
        self.identity
            .require_permission(actor, Permission::PromotionsManage)
            .await
            .map_err(map_identity_error)
    }
}

fn build_coupon(
    id: Uuid,
    tenant_id: TenantId,
    input: CouponInput,
) -> Result<Coupon, PromotionsApplicationError> {
    if input.status == CouponStatus::Archived {
        return Err(PromotionsApplicationError::Validation);
    }

    Coupon::new(
        id,
        tenant_id,
        &input.code,
        input.discount,
        input.starts_at,
        input.expires_at,
        input.usage_limit,
        input.per_customer_limit,
        input.priority,
        input.status,
    )
    .map_err(map_coupon_error)
}

fn map_identity_error(error: IdentityError) -> PromotionsApplicationError {
    match error {
        IdentityError::Unauthenticated => PromotionsApplicationError::Unauthenticated,
        IdentityError::Forbidden => PromotionsApplicationError::Forbidden,
        IdentityError::Validation => PromotionsApplicationError::Validation,
        IdentityError::Conflict => PromotionsApplicationError::Conflict,
        IdentityError::Unavailable | IdentityError::Internal => PromotionsApplicationError::Storage,
    }
}

fn map_coupon_error(_: CouponError) -> PromotionsApplicationError {
    PromotionsApplicationError::Validation
}

fn map_repository_error(error: PromotionsRepositoryError) -> PromotionsApplicationError {
    match error {
        PromotionsRepositoryError::Storage => PromotionsApplicationError::Storage,
        PromotionsRepositoryError::NotFound => PromotionsApplicationError::NotFound,
        PromotionsRepositoryError::Conflict => PromotionsApplicationError::Conflict,
    }
}
