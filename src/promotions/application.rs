use super::{
    Coupon, CouponDiscount, CouponError, CouponRedemption, CouponStatus, NotApplicableReason,
    RedemptionKey, normalize_code,
};
use crate::{
    identity::{
        Permission, TenantId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
    sales::application::{CouponEvaluator, CouponOutcome, SalesStorageError},
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{collections::HashMap, sync::Arc};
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

/// Cupom como o Admin o lê, com os usos registrados.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminCoupon {
    pub coupon: Coupon,
    pub redemption_count: u64,
}

#[async_trait]
pub trait PromotionsRepository: Send + Sync {
    /// Usos por cupom desta loja; cupom sem uso fica de fora.
    async fn redemption_counts(
        &self,
        tenant_id: TenantId,
        coupon_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, u64>, PromotionsRepositoryError>;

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
    ) -> Result<Vec<AdminCoupon>, PromotionsApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        if !crate::application::is_valid_page(limit, offset) {
            return Err(PromotionsApplicationError::Validation);
        }
        let coupons = self
            .repository
            .list_coupons(tenant_id, status, limit, offset)
            .await
            .map_err(map_repository_error)?;
        self.with_usage(tenant_id, coupons).await
    }

    pub async fn get_coupon(
        &self,
        actor: &AuthenticatedSession,
        coupon_id: Uuid,
    ) -> Result<AdminCoupon, PromotionsApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        let coupon = self
            .repository
            .get_coupon(tenant_id, coupon_id)
            .await
            .map_err(map_repository_error)?;
        let redemption_count = self.usage_of(tenant_id, coupon_id).await?;
        Ok(AdminCoupon {
            coupon,
            redemption_count,
        })
    }

    pub async fn create_coupon(
        &self,
        actor: &AuthenticatedSession,
        input: CouponInput,
    ) -> Result<AdminCoupon, PromotionsApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let coupon = build_coupon(Uuid::new_v4(), tenant_id, input)?;
        self.repository
            .create_coupon(actor, coupon.clone())
            .await
            .map_err(map_repository_error)?;
        Ok(AdminCoupon {
            coupon,
            redemption_count: 0,
        })
    }

    pub async fn update_coupon(
        &self,
        actor: &AuthenticatedSession,
        coupon_id: Uuid,
        input: CouponInput,
    ) -> Result<AdminCoupon, PromotionsApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let coupon = build_coupon(coupon_id, tenant_id, input)?;
        // Contagem lida antes da escrita: uma falha depois do commit viraria erro após gravar.
        let redemption_count = self.usage_of(tenant_id, coupon_id).await?;
        self.repository
            .update_coupon(actor, coupon.clone())
            .await
            .map_err(map_repository_error)?;
        Ok(AdminCoupon {
            coupon,
            redemption_count,
        })
    }

    pub async fn archive_coupon(
        &self,
        actor: &AuthenticatedSession,
        coupon_id: Uuid,
    ) -> Result<AdminCoupon, PromotionsApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let redemption_count = self.usage_of(tenant_id, coupon_id).await?;
        let coupon = self
            .repository
            .archive_coupon(actor, tenant_id, coupon_id)
            .await
            .map_err(map_repository_error)?;
        Ok(AdminCoupon {
            coupon,
            redemption_count,
        })
    }

    async fn usage_of(
        &self,
        tenant_id: TenantId,
        coupon_id: Uuid,
    ) -> Result<u64, PromotionsApplicationError> {
        let counts = self
            .repository
            .redemption_counts(tenant_id, &[coupon_id])
            .await
            .map_err(map_repository_error)?;
        Ok(counts.get(&coupon_id).copied().unwrap_or_default())
    }

    async fn with_usage(
        &self,
        tenant_id: TenantId,
        coupons: Vec<Coupon>,
    ) -> Result<Vec<AdminCoupon>, PromotionsApplicationError> {
        let ids: Vec<Uuid> = coupons.iter().map(Coupon::id).collect();
        let counts = self
            .repository
            .redemption_counts(tenant_id, &ids)
            .await
            .map_err(map_repository_error)?;
        Ok(coupons
            .into_iter()
            .map(|coupon| AdminCoupon {
                redemption_count: counts.get(&coupon.id()).copied().unwrap_or_default(),
                coupon,
            })
            .collect())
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

/// Usos registrados de um cupom.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CouponUsage {
    pub total: u32,
    /// `None` quando não há consumidor identificado.
    pub by_customer: Option<u32>,
}

/// Leitura, sem lock, do cupom e dos seus usos. A contagem é informativa: a autoritativa é a do
/// resgate.
#[async_trait]
pub trait CouponUsageRepository: Send + Sync {
    /// `code` já normalizado.
    async fn coupon_by_code(
        &self,
        tenant_id: TenantId,
        code: &str,
    ) -> Result<Option<Coupon>, PromotionsRepositoryError>;

    async fn coupon_usage(
        &self,
        tenant_id: TenantId,
        coupon_id: Uuid,
        customer_id: Option<Uuid>,
    ) -> Result<CouponUsage, PromotionsRepositoryError>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CouponEvaluation {
    Applicable {
        code: String,
        discount: CouponDiscount,
        discount_amount: Decimal,
    },
    NotApplicable(NotApplicableReason),
}

/// Avalia um código para um subtotal (ADR-032). Não consome uso.
#[derive(Clone)]
pub struct CouponEvaluationService {
    repository: Arc<dyn CouponUsageRepository>,
}

impl CouponEvaluationService {
    pub fn new(repository: Arc<dyn CouponUsageRepository>) -> Self {
        Self { repository }
    }

    pub async fn evaluate(
        &self,
        tenant_id: TenantId,
        raw_code: &str,
        customer_id: Option<Uuid>,
        subtotal: Decimal,
        now_unix: i64,
    ) -> Result<CouponEvaluation, PromotionsRepositoryError> {
        use CouponEvaluation::NotApplicable;

        let Some(code) = normalize_code(raw_code) else {
            return Ok(NotApplicable(NotApplicableReason::InvalidCode));
        };
        let Some(coupon) = self.repository.coupon_by_code(tenant_id, &code).await? else {
            return Ok(NotApplicable(NotApplicableReason::NotFound));
        };
        let usage = self
            .repository
            .coupon_usage(tenant_id, coupon.id(), customer_id)
            .await?;
        Ok(
            match coupon.applicability(now_unix, usage.total, usage.by_customer) {
                Ok(()) => CouponEvaluation::Applicable {
                    code,
                    discount: coupon.discount(),
                    discount_amount: coupon.discount().amount_for(subtotal),
                },
                Err(reason) => NotApplicable(reason),
            },
        )
    }
}

/// Porta do carrinho: o motivo da recusa fica só no log, sem o código nem o consumidor.
#[async_trait]
impl CouponEvaluator for CouponEvaluationService {
    async fn evaluate(
        &self,
        tenant_id: TenantId,
        code: &str,
        customer_id: Option<Uuid>,
        subtotal: Decimal,
        now_unix: i64,
    ) -> Result<CouponOutcome, SalesStorageError> {
        let evaluation = CouponEvaluationService::evaluate(
            self,
            tenant_id,
            code,
            customer_id,
            subtotal,
            now_unix,
        )
        .await
        .map_err(|_| SalesStorageError)?;
        Ok(match evaluation {
            CouponEvaluation::Applicable {
                code,
                discount_amount,
                ..
            } => CouponOutcome::Applicable {
                code,
                discount: discount_amount,
            },
            CouponEvaluation::NotApplicable(reason) => {
                tracing::info!(reason = ?reason, "coupon not applicable");
                CouponOutcome::NotApplicable
            }
        })
    }
}

/// Pedido de resgate, como o checkout o enviará.
#[derive(Clone, Debug)]
pub struct RedeemCoupon {
    pub tenant_id: TenantId,
    pub code: String,
    pub customer_id: Option<Uuid>,
    /// Subtotal dos itens sobre o qual o desconto é calculado.
    pub subtotal: Decimal,
    pub idempotency_key: String,
    pub now_unix: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum RedemptionError {
    #[error("redemption input is invalid")]
    Validation,
    #[error("coupon is not applicable")]
    NotApplicable,
    #[error("idempotency key was used with different data")]
    IdempotencyConflict,
    #[error("promotion storage is unavailable")]
    Storage,
}

/// Resgate já validado: código normalizado, chave e subtotal aceitáveis.
#[derive(Clone, Debug)]
pub struct ValidRedemption {
    tenant_id: TenantId,
    code: String,
    customer_id: Option<Uuid>,
    subtotal: Decimal,
    idempotency_key: RedemptionKey,
    now_unix: i64,
}

/// Maior valor de uma coluna `NUMERIC(12,2)`.
fn max_subtotal() -> Decimal {
    Decimal::new(999_999_999_999, 2)
}

impl RedeemCoupon {
    pub fn validate(self) -> Result<ValidRedemption, RedemptionError> {
        let idempotency_key =
            RedemptionKey::parse(&self.idempotency_key).ok_or(RedemptionError::Validation)?;
        if self.subtotal < Decimal::ZERO
            || self.subtotal > max_subtotal()
            || self.subtotal.normalize().scale() > 2
        {
            return Err(RedemptionError::Validation);
        }
        let code = normalize_code(&self.code).ok_or(RedemptionError::NotApplicable)?;
        Ok(ValidRedemption {
            tenant_id: self.tenant_id,
            code,
            customer_id: self.customer_id,
            subtotal: self.subtotal,
            idempotency_key,
            now_unix: self.now_unix,
        })
    }
}

impl ValidRedemption {
    pub const fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub const fn customer_id(&self) -> Option<Uuid> {
        self.customer_id
    }

    pub const fn subtotal(&self) -> Decimal {
        self.subtotal
    }

    pub fn idempotency_key(&self) -> &str {
        self.idempotency_key.as_str()
    }

    pub const fn now_unix(&self) -> i64 {
        self.now_unix
    }
}

#[async_trait]
pub trait CouponRedemptionRepository: Send + Sync {
    /// Numa única transação curta: devolve o original da mesma chave ou reavalia o cupom sob
    /// lock e registra o uso.
    async fn redeem(
        &self,
        redemption: &ValidRedemption,
    ) -> Result<CouponRedemption, RedemptionError>;
}

/// Resgate interno de cupom (ADR-032), sem rota pública.
#[derive(Clone)]
pub struct CouponRedemptionService {
    repository: Arc<dyn CouponRedemptionRepository>,
}

impl CouponRedemptionService {
    pub fn new(repository: Arc<dyn CouponRedemptionRepository>) -> Self {
        Self { repository }
    }

    pub async fn redeem(&self, command: RedeemCoupon) -> Result<CouponRedemption, RedemptionError> {
        self.repository.redeem(&command.validate()?).await
    }
}

#[cfg(test)]
#[path = "../../tests/unit/promotions/application.rs"]
mod tests;
