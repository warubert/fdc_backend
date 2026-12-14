use super::{PricingApplicationError, PricingRepository, PricingRepositoryError, PricingService};
use crate::identity::{
    Membership, Role, SessionId, Tenant, TenantId, User, UserId,
    application::{
        AuthenticatedSession, IdentityRepository, IdentityService, IdentitySnapshot,
        RepositoryError, TenantMembership, UserRecord,
    },
};
use crate::pricing::{Currency, ProductPrice};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const JWT_SECRET: &[u8] = b"test-jwt-signing-secret-that-is-long-enough";

#[derive(Default)]
struct FakePricingRepository {
    price: Mutex<Option<(TenantId, ProductPrice)>>,
}

#[async_trait]
impl PricingRepository for FakePricingRepository {
    async fn get_price(
        &self,
        tenant_id: TenantId,
        variant_id: crate::catalog::VariantId,
    ) -> Result<ProductPrice, PricingRepositoryError> {
        self.price
            .lock()
            .map_err(|_| PricingRepositoryError::Storage)?
            .as_ref()
            .filter(|(saved_tenant, saved_price)| {
                *saved_tenant == tenant_id && saved_price.variant_id() == variant_id
            })
            .map(|(_, price)| price.clone())
            .ok_or(PricingRepositoryError::NotFound)
    }

    async fn set_price(
        &self,
        tenant_id: TenantId,
        price: ProductPrice,
    ) -> Result<(), PricingRepositoryError> {
        *self
            .price
            .lock()
            .map_err(|_| PricingRepositoryError::Storage)? = Some((tenant_id, price));
        Ok(())
    }
}

struct FakeIdentityRepository {
    snapshot: IdentitySnapshot,
}

#[async_trait]
impl IdentityRepository for FakeIdentityRepository {
    async fn user_by_email(&self, _email: &str) -> Result<Option<UserRecord>, RepositoryError> {
        Ok(None)
    }

    async fn create_session(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
        _expires_at_unix: i64,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn session_is_active(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
    ) -> Result<bool, RepositoryError> {
        Ok(true)
    }

    async fn revoke_session(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn identity_snapshot(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
    ) -> Result<Option<IdentitySnapshot>, RepositoryError> {
        Ok(Some(self.snapshot.clone()))
    }

    async fn select_tenant(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
        _tenant_id: TenantId,
    ) -> Result<bool, RepositoryError> {
        Ok(false)
    }

    async fn bootstrap_owner(
        &self,
        _user: &User,
        _password_hash: &str,
        _tenant: &Tenant,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn list_audit_events(
        &self,
        _tenant_id: TenantId,
        _filter: crate::identity::application::AuditEventFilter,
    ) -> Result<Vec<crate::identity::application::AuditEventSummary>, RepositoryError> {
        Ok(Vec::new())
    }
}

fn service() -> (
    PricingService,
    AuthenticatedSession,
    TenantId,
    Arc<FakePricingRepository>,
) {
    let user_id = UserId(Uuid::new_v4());
    let tenant_id = TenantId(Uuid::new_v4());
    let session_id = SessionId(Uuid::new_v4());
    let identity = IdentityService::new(
        Arc::new(FakeIdentityRepository {
            snapshot: IdentitySnapshot {
                user: User {
                    id: user_id,
                    email: "admin@example.test".to_owned(),
                },
                memberships: vec![TenantMembership {
                    tenant: Tenant {
                        id: tenant_id,
                        name: "Shop".to_owned(),
                        slug: "shop".to_owned(),
                    },
                    membership: Membership {
                        user_id,
                        tenant_id,
                        is_owner: false,
                        role: Role::CatalogManager,
                    },
                }],
                active_tenant_id: Some(tenant_id),
            },
        }),
        JWT_SECRET,
    )
    .unwrap_or_else(|error| panic!("test identity must be valid: {error}"));
    let repository = Arc::new(FakePricingRepository::default());
    (
        PricingService::new(identity, repository.clone()),
        AuthenticatedSession {
            user_id,
            session_id,
        },
        tenant_id,
        repository,
    )
}

#[tokio::test]
async fn setting_price_uses_authorized_tenant_and_exact_brl_amount() {
    let (service, actor, tenant_id, repository) = service();
    let variant_id = crate::catalog::VariantId(Uuid::new_v4());

    service
        .set_price(&actor, variant_id, Decimal::new(1099, 2), Currency::Brl)
        .await
        .unwrap_or_else(|error| panic!("valid price should be saved: {error}"));

    let (saved_tenant, saved_price) = repository
        .price
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
        .clone()
        .unwrap_or_else(|| panic!("price must be persisted"));
    assert_eq!(saved_tenant, tenant_id);
    assert_eq!(saved_price.variant_id(), variant_id);
    assert_eq!(saved_price.amount(), Decimal::new(1099, 2));
    assert_eq!(saved_price.currency(), Currency::Brl);
}

#[tokio::test]
async fn invalid_price_is_rejected_before_repository_call() {
    let (service, actor, _, repository) = service();

    assert_eq!(
        service
            .set_price(
                &actor,
                crate::catalog::VariantId(Uuid::new_v4()),
                Decimal::new(-1, 0),
                Currency::Brl,
            )
            .await,
        Err(PricingApplicationError::Validation)
    );
    assert!(
        repository
            .price
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
            .is_none()
    );
}

#[tokio::test]
async fn reading_price_uses_authorized_tenant() {
    let (service, actor, tenant_id, repository) = service();
    let variant_id = crate::catalog::VariantId(Uuid::new_v4());
    let price = ProductPrice::new(variant_id, Decimal::new(1099, 2), Currency::Brl)
        .unwrap_or_else(|error| panic!("valid test price must be created: {error}"));
    *repository
        .price
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")) =
        Some((tenant_id, price.clone()));

    let saved_price = service
        .get_price(&actor, variant_id)
        .await
        .unwrap_or_else(|error| panic!("authorized price read must succeed: {error}"));

    assert_eq!(saved_price, price);
}
