use super::{
    CouponEvaluation, CouponEvaluationService, CouponInput, CouponRedemptionRepository,
    CouponRedemptionService, CouponUsage, CouponUsageRepository, PromotionsApplicationError,
    PromotionsRepository, PromotionsRepositoryError, PromotionsService, RedeemCoupon,
    RedemptionError, ValidRedemption,
};
use crate::{
    fake_identity,
    identity::{Role, TenantId, application::AuthenticatedSession},
    promotions::{Coupon, CouponDiscount, CouponRedemption, CouponStatus, NotApplicableReason},
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};
use uuid::Uuid;

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|_| panic!("test double must not be poisoned"))
}

/// Um cupom `OFF` de 10% com as contagens informadas.
struct FakeCoupons {
    coupon: Coupon,
    total: u32,
    by_customer: u32,
    lookups: Mutex<Vec<String>>,
}

#[async_trait]
impl CouponUsageRepository for FakeCoupons {
    async fn coupon_by_code(
        &self,
        _tenant_id: TenantId,
        code: &str,
    ) -> Result<Option<Coupon>, PromotionsRepositoryError> {
        locked(&self.lookups).push(code.to_owned());
        Ok((code == self.coupon.code()).then(|| self.coupon.clone()))
    }

    async fn coupon_usage(
        &self,
        _tenant_id: TenantId,
        _coupon_id: Uuid,
        customer_id: Option<Uuid>,
    ) -> Result<CouponUsage, PromotionsRepositoryError> {
        Ok(CouponUsage {
            total: self.total,
            by_customer: customer_id.map(|_| self.by_customer),
        })
    }
}

fn evaluation(
    total: u32,
    by_customer: u32,
    usage_limit: Option<u32>,
    per_customer_limit: Option<u32>,
) -> (Arc<FakeCoupons>, CouponEvaluationService) {
    let coupon = Coupon::new(
        Uuid::new_v4(),
        TenantId(Uuid::new_v4()),
        "OFF",
        CouponDiscount::Percentage(Decimal::TEN),
        Some(100),
        Some(200),
        usage_limit,
        per_customer_limit,
        0,
        CouponStatus::Active,
    )
    .unwrap_or_else(|error| panic!("coupon should be valid: {error}"));
    let repository = Arc::new(FakeCoupons {
        coupon,
        total,
        by_customer,
        lookups: Mutex::default(),
    });
    (repository.clone(), CouponEvaluationService::new(repository))
}

async fn evaluate(
    service: &CouponEvaluationService,
    code: &str,
    customer: Option<Uuid>,
    now: i64,
) -> CouponEvaluation {
    service
        .evaluate(
            TenantId(Uuid::new_v4()),
            code,
            customer,
            Decimal::new(11980, 2),
            now,
        )
        .await
        .unwrap_or_else(|error| panic!("evaluation should succeed: {error}"))
}

fn refused(reason: NotApplicableReason) -> CouponEvaluation {
    CouponEvaluation::NotApplicable(reason)
}

#[tokio::test]
async fn invalid_codes_are_refused_without_a_lookup() {
    let (repository, service) = evaluation(0, 0, None, None);
    for code in ["", "bad code", &"A".repeat(65)] {
        assert_eq!(
            evaluate(&service, code, None, 150).await,
            refused(NotApplicableReason::InvalidCode)
        );
    }
    assert!(locked(&repository.lookups).is_empty());
    assert_eq!(
        evaluate(&service, "other", None, 150).await,
        refused(NotApplicableReason::NotFound)
    );
}

#[tokio::test]
async fn an_applicable_coupon_returns_the_normalized_code_and_amount() {
    let (repository, service) = evaluation(4, 0, Some(5), None);
    assert_eq!(
        evaluate(&service, "  off ", None, 150).await,
        CouponEvaluation::Applicable {
            code: "OFF".to_owned(),
            discount: CouponDiscount::Percentage(Decimal::TEN),
            discount_amount: Decimal::new(1198, 2),
        }
    );
    assert_eq!(*locked(&repository.lookups), ["OFF"]);
}

#[tokio::test]
async fn window_and_usage_counts_decide_applicability() {
    let customer = Some(Uuid::new_v4());
    for (service, customer, now, reason) in [
        (
            evaluation(0, 0, None, None).1,
            None,
            99,
            NotApplicableReason::NotStarted,
        ),
        (
            evaluation(0, 0, None, None).1,
            None,
            200,
            NotApplicableReason::Expired,
        ),
        (
            evaluation(5, 0, Some(5), None).1,
            None,
            150,
            NotApplicableReason::UsageLimitReached,
        ),
        (
            evaluation(0, 0, None, Some(1)).1,
            None,
            150,
            NotApplicableReason::RequiresCustomer,
        ),
        (
            evaluation(1, 1, None, Some(1)).1,
            customer,
            150,
            NotApplicableReason::CustomerLimitReached,
        ),
    ] {
        assert_eq!(
            evaluate(&service, "OFF", customer, now).await,
            refused(reason)
        );
    }
}

/// Devolve sempre o resultado configurado e guarda o que recebeu.
struct FakeRedemptions {
    outcome: Result<bool, RedemptionError>,
    received: Mutex<Vec<(String, String)>>,
}

#[async_trait]
impl CouponRedemptionRepository for FakeRedemptions {
    async fn redeem(
        &self,
        redemption: &ValidRedemption,
    ) -> Result<CouponRedemption, RedemptionError> {
        locked(&self.received).push((
            redemption.code().to_owned(),
            redemption.idempotency_key().to_owned(),
        ));
        self.outcome.map(|replayed| CouponRedemption {
            id: Uuid::new_v4(),
            coupon_id: Uuid::new_v4(),
            coupon_code: redemption.code().to_owned(),
            customer_id: redemption.customer_id(),
            idempotency_key: redemption.idempotency_key().to_owned(),
            subtotal: redemption.subtotal(),
            discount_amount: Decimal::ONE,
            discount: CouponDiscount::Percentage(Decimal::TEN),
            redeemed_at: redemption.now_unix(),
            replayed,
        })
    }
}

fn redemptions(
    outcome: Result<bool, RedemptionError>,
) -> (Arc<FakeRedemptions>, CouponRedemptionService) {
    let repository = Arc::new(FakeRedemptions {
        outcome,
        received: Mutex::default(),
    });
    (repository.clone(), CouponRedemptionService::new(repository))
}

fn command(code: &str, key: &str, subtotal: Decimal) -> RedeemCoupon {
    RedeemCoupon {
        tenant_id: TenantId(Uuid::new_v4()),
        code: code.to_owned(),
        customer_id: None,
        subtotal,
        idempotency_key: key.to_owned(),
        now_unix: 150,
    }
}

#[tokio::test]
async fn invalid_redemption_commands_never_reach_the_repository() {
    let (repository, service) = redemptions(Ok(false));
    let ten = Decimal::TEN;
    for invalid in [
        command("OFF", "", ten),
        command("OFF", "a b", ten),
        command("OFF", &"k".repeat(129), ten),
        command("OFF", "key", Decimal::NEGATIVE_ONE),
        command("OFF", "key", Decimal::new(1, 3)),
        command("OFF", "key", Decimal::new(10_000_000_000, 0)),
    ] {
        assert_eq!(
            service.redeem(invalid).await,
            Err(RedemptionError::Validation)
        );
    }
    assert_eq!(
        service.redeem(command("bad code", "key", ten)).await,
        Err(RedemptionError::NotApplicable)
    );
    assert!(locked(&repository.received).is_empty());
}

#[tokio::test]
async fn redemption_passes_the_normalized_code_and_propagates_the_outcome() {
    for replayed in [false, true] {
        let (repository, service) = redemptions(Ok(replayed));
        let redemption = service
            .redeem(command(" off ", "key-1", Decimal::TEN))
            .await
            .unwrap_or_else(|error| panic!("redemption should succeed: {error}"));
        assert_eq!(redemption.replayed, replayed);
        assert_eq!(
            *locked(&repository.received),
            [("OFF".to_owned(), "key-1".to_owned())]
        );
    }
    for error in [
        RedemptionError::NotApplicable,
        RedemptionError::IdempotencyConflict,
        RedemptionError::Storage,
    ] {
        let (_, service) = redemptions(Err(error));
        assert_eq!(
            service.redeem(command("OFF", "key", Decimal::TEN)).await,
            Err(error)
        );
    }
}

/// A contagem de usos sempre falha; as escritas são registradas.
struct FailingCounts {
    writes: Mutex<Vec<&'static str>>,
}

#[async_trait]
impl PromotionsRepository for FailingCounts {
    async fn redemption_counts(
        &self,
        _tenant_id: TenantId,
        _coupon_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, u64>, PromotionsRepositoryError> {
        Err(PromotionsRepositoryError::Storage)
    }

    async fn list_coupons(
        &self,
        _tenant_id: TenantId,
        _status: Option<CouponStatus>,
        _limit: u32,
        _offset: u32,
    ) -> Result<Vec<Coupon>, PromotionsRepositoryError> {
        Ok(Vec::new())
    }

    async fn get_coupon(
        &self,
        _tenant_id: TenantId,
        _coupon_id: Uuid,
    ) -> Result<Coupon, PromotionsRepositoryError> {
        Err(PromotionsRepositoryError::NotFound)
    }

    async fn create_coupon(
        &self,
        _actor: &AuthenticatedSession,
        _coupon: Coupon,
    ) -> Result<(), PromotionsRepositoryError> {
        locked(&self.writes).push("create");
        Ok(())
    }

    async fn update_coupon(
        &self,
        _actor: &AuthenticatedSession,
        _coupon: Coupon,
    ) -> Result<(), PromotionsRepositoryError> {
        locked(&self.writes).push("update");
        Ok(())
    }

    async fn archive_coupon(
        &self,
        _actor: &AuthenticatedSession,
        _tenant_id: TenantId,
        _coupon_id: Uuid,
    ) -> Result<Coupon, PromotionsRepositoryError> {
        locked(&self.writes).push("archive");
        Err(PromotionsRepositoryError::NotFound)
    }
}

/// Sem a contagem, o comando falha antes de gravar: nunca responde erro após o commit.
#[tokio::test]
async fn coupon_changes_fail_before_writing_when_usage_cannot_be_counted() {
    let tenant_id = TenantId(Uuid::new_v4());
    let (identity, actor) = fake_identity::identity(tenant_id, Role::Owner);
    let repository = Arc::new(FailingCounts {
        writes: Mutex::default(),
    });
    let service = PromotionsService::new(identity, repository.clone());
    let input = CouponInput {
        code: "OFF".to_owned(),
        discount: CouponDiscount::Percentage(Decimal::TEN),
        starts_at: None,
        expires_at: None,
        usage_limit: None,
        per_customer_limit: None,
        priority: 0,
        status: CouponStatus::Active,
    };
    assert_eq!(
        service
            .update_coupon(&actor, Uuid::new_v4(), input)
            .await
            .err(),
        Some(PromotionsApplicationError::Storage)
    );
    assert_eq!(
        service.archive_coupon(&actor, Uuid::new_v4()).await.err(),
        Some(PromotionsApplicationError::Storage)
    );
    assert!(locked(&repository.writes).is_empty());
}
