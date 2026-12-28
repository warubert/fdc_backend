use super::{
    BannerChange, BannerGuard, BannerInput, ContentApplicationError, ContentRepository,
    ContentRepositoryError, ContentService, Mutation, PageChange, PageGuard, PageInput,
    StoreInformationChange,
};
use crate::{
    application::Clock,
    content::{
        Banner, BannerPlacement, ContentError, ContentPage, PublicationStatus,
        StoreInformationInput, StoreInformationRecord,
    },
    fake_identity,
    identity::{Role, TenantId, UserId, application::AuthenticatedSession},
};
use async_trait::async_trait;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicI64, Ordering},
    },
};
use uuid::Uuid;

const NOW: i64 = 1_800_000_000;

struct FakeClock(AtomicI64);

impl Clock for FakeClock {
    fn now_unix(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|error| panic!("test lock must succeed: {error}"))
}

#[derive(Default)]
struct FakeContent {
    information: Mutex<StoreInformationRecord>,
    pages: Mutex<HashMap<Uuid, ContentPage>>,
    banners: Mutex<HashMap<Uuid, Banner>>,
    audit: Mutex<Vec<(&'static str, UserId)>>,
}

impl FakeContent {
    fn record(&self, mutation: Mutation, actor: UserId) {
        if let Mutation::Audited(action) = mutation {
            locked(&self.audit).push((action, actor));
        }
    }

    fn actions(&self) -> Vec<&'static str> {
        locked(&self.audit)
            .iter()
            .map(|(action, _)| *action)
            .collect()
    }
}

#[async_trait]
impl ContentRepository for FakeContent {
    async fn store_information(
        &self,
        _tenant_id: TenantId,
    ) -> Result<StoreInformationRecord, ContentRepositoryError> {
        Ok(locked(&self.information).clone())
    }

    async fn change_store_information(
        &self,
        _tenant_id: TenantId,
        actor: UserId,
        change: StoreInformationChange,
    ) -> Result<StoreInformationRecord, ContentRepositoryError> {
        let mut record = locked(&self.information).clone();
        let mutation = change(&mut record)?;
        self.record(mutation, actor);
        *locked(&self.information) = record.clone();
        Ok(record)
    }

    async fn list_pages(
        &self,
        _tenant_id: TenantId,
        _status: Option<PublicationStatus>,
        _limit: u32,
        _offset: u32,
    ) -> Result<Vec<ContentPage>, ContentRepositoryError> {
        Ok(locked(&self.pages).values().cloned().collect())
    }

    async fn get_page(
        &self,
        _tenant_id: TenantId,
        page_id: Uuid,
    ) -> Result<ContentPage, ContentRepositoryError> {
        locked(&self.pages)
            .get(&page_id)
            .cloned()
            .ok_or(ContentRepositoryError::NotFound)
    }

    async fn create_page(
        &self,
        _tenant_id: TenantId,
        page: &ContentPage,
    ) -> Result<(), ContentRepositoryError> {
        let mut pages = locked(&self.pages);
        if pages.values().any(|other| other.slug() == page.slug()) {
            return Err(ContentRepositoryError::SlugTaken);
        }
        pages.insert(page.id(), page.clone());
        Ok(())
    }

    async fn change_page(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        page_id: Uuid,
        change: PageChange,
    ) -> Result<ContentPage, ContentRepositoryError> {
        let mut page = self.get_page(tenant_id, page_id).await?;
        let mutation = change(&mut page)?;
        self.record(mutation, actor);
        locked(&self.pages).insert(page_id, page.clone());
        Ok(page)
    }

    async fn delete_page(
        &self,
        tenant_id: TenantId,
        page_id: Uuid,
        guard: PageGuard,
    ) -> Result<(), ContentRepositoryError> {
        let page = self.get_page(tenant_id, page_id).await?;
        guard(&page)?;
        locked(&self.pages).remove(&page_id);
        Ok(())
    }

    async fn list_banners(
        &self,
        _tenant_id: TenantId,
        _status: Option<PublicationStatus>,
        _placement: Option<BannerPlacement>,
        _limit: u32,
        _offset: u32,
    ) -> Result<Vec<Banner>, ContentRepositoryError> {
        Ok(locked(&self.banners).values().cloned().collect())
    }

    async fn get_banner(
        &self,
        _tenant_id: TenantId,
        banner_id: Uuid,
    ) -> Result<Banner, ContentRepositoryError> {
        locked(&self.banners)
            .get(&banner_id)
            .cloned()
            .ok_or(ContentRepositoryError::NotFound)
    }

    async fn create_banner(
        &self,
        _tenant_id: TenantId,
        banner: &Banner,
    ) -> Result<(), ContentRepositoryError> {
        locked(&self.banners).insert(banner.id(), banner.clone());
        Ok(())
    }

    async fn change_banner(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        banner_id: Uuid,
        change: BannerChange,
    ) -> Result<Banner, ContentRepositoryError> {
        let mut banner = self.get_banner(tenant_id, banner_id).await?;
        let mutation = change(&mut banner)?;
        self.record(mutation, actor);
        locked(&self.banners).insert(banner_id, banner.clone());
        Ok(banner)
    }

    async fn delete_banner(
        &self,
        tenant_id: TenantId,
        banner_id: Uuid,
        guard: BannerGuard,
    ) -> Result<(), ContentRepositoryError> {
        let banner = self.get_banner(tenant_id, banner_id).await?;
        guard(&banner)?;
        locked(&self.banners).remove(&banner_id);
        Ok(())
    }
}

struct Harness {
    service: ContentService,
    repository: Arc<FakeContent>,
    clock: Arc<FakeClock>,
    actor: AuthenticatedSession,
}

fn harness(role: Role) -> Harness {
    let (identity, actor) = fake_identity::identity(TenantId(Uuid::new_v4()), role);
    let repository = Arc::new(FakeContent::default());
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW)));
    Harness {
        service: ContentService::new(identity, repository.clone(), clock.clone()),
        repository,
        clock,
        actor,
    }
}

fn information(name: &str) -> StoreInformationInput {
    StoreInformationInput {
        display_name: name.to_owned(),
        ..StoreInformationInput::default()
    }
}

fn page_input(slug: &str, title: &str) -> PageInput {
    PageInput {
        slug: slug.to_owned(),
        title: title.to_owned(),
        body: "Corpo".to_owned(),
        seo_title: None,
        seo_description: None,
    }
}

fn banner_input() -> BannerInput {
    BannerInput {
        placement: BannerPlacement::HomeHero,
        sort_order: 0,
        title: "Promo".to_owned(),
        subtitle: None,
        target_url: None,
    }
}

fn ok<T>(result: Result<T, ContentApplicationError>) -> T {
    result.unwrap_or_else(|error| panic!("expected success: {error:?}"))
}

#[tokio::test]
async fn content_permissions_separate_reading_from_managing() {
    let auditor = harness(Role::Auditor);
    let actor = &auditor.actor;
    assert!(auditor.service.store_information(actor).await.is_ok());
    assert!(auditor.service.list_pages(actor, None, 50, 0).await.is_ok());
    assert!(
        auditor
            .service
            .list_banners(actor, None, None, 50, 0)
            .await
            .is_ok()
    );
    let id = Uuid::new_v4();
    for result in [
        auditor
            .service
            .save_store_information(actor, information("x"))
            .await
            .map(drop),
        auditor
            .service
            .publish_store_information(actor)
            .await
            .map(drop),
        auditor
            .service
            .create_page(actor, page_input("a", "t"))
            .await
            .map(drop),
        auditor
            .service
            .update_page(actor, id, page_input("a", "t"))
            .await
            .map(drop),
        auditor.service.delete_page(actor, id).await,
        auditor.service.publish_page(actor, id).await.map(drop),
        auditor
            .service
            .schedule_page(actor, id, NOW, None)
            .await
            .map(drop),
        auditor.service.unpublish_page(actor, id).await.map(drop),
        auditor
            .service
            .create_banner(actor, banner_input())
            .await
            .map(drop),
        auditor
            .service
            .update_banner(actor, id, banner_input())
            .await
            .map(drop),
        auditor.service.delete_banner(actor, id).await,
        auditor.service.publish_banner(actor, id).await.map(drop),
        auditor
            .service
            .schedule_banner(actor, id, NOW, None)
            .await
            .map(drop),
        auditor.service.unpublish_banner(actor, id).await.map(drop),
    ] {
        assert_eq!(result, Err(ContentApplicationError::Forbidden));
    }

    let customer = harness(Role::CustomerManager);
    assert_eq!(
        customer
            .service
            .store_information(&customer.actor)
            .await
            .map(drop),
        Err(ContentApplicationError::Forbidden)
    );
    assert_eq!(
        customer
            .service
            .list_pages(&customer.actor, None, 50, 0)
            .await
            .map(drop),
        Err(ContentApplicationError::Forbidden)
    );
    let manager = harness(Role::CatalogManager);
    assert!(
        manager
            .service
            .save_store_information(&manager.actor, information("x"))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn publishing_store_information_needs_a_draft_and_is_idempotent() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    assert_eq!(
        harness
            .service
            .publish_store_information(actor)
            .await
            .map(drop),
        Err(ContentApplicationError::Rule(ContentError::DraftMissing))
    );
    ok(harness
        .service
        .save_store_information(actor, information("Loja"))
        .await);
    let published = ok(harness.service.publish_store_information(actor).await);
    assert_eq!(published.published_at, Some(NOW));
    assert_eq!(published.published_by, Some(actor.user_id.0));
    harness.clock.0.store(NOW + 60, Ordering::SeqCst);
    let again = ok(harness.service.publish_store_information(actor).await);
    assert_eq!(again.published_at, Some(NOW));
    assert_eq!(
        harness.repository.actions(),
        ["content.store_information.published"]
    );
}

#[tokio::test]
async fn pages_keep_the_published_version_and_audit_every_transition() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    let page = ok(harness
        .service
        .create_page(actor, page_input("sobre", "v1"))
        .await);
    assert_eq!(
        harness
            .service
            .create_page(actor, page_input("sobre", "x"))
            .await
            .map(drop),
        Err(ContentApplicationError::SlugTaken)
    );
    assert_eq!(
        harness
            .service
            .unpublish_page(actor, page.id())
            .await
            .map(drop),
        Err(ContentApplicationError::Rule(
            ContentError::InvalidTransition
        ))
    );
    ok(harness.service.publish_page(actor, page.id()).await);
    ok(harness.service.publish_page(actor, page.id()).await);
    let edited = ok(harness
        .service
        .update_page(actor, page.id(), page_input("sobre", "v2"))
        .await);
    assert_eq!(
        edited.published().map(|content| content.title()),
        Some("v1")
    );
    assert_eq!(edited.draft().title(), "v2");
    assert_eq!(
        harness.service.delete_page(actor, page.id()).await,
        Err(ContentApplicationError::Rule(ContentError::Published))
    );
    ok(harness
        .service
        .schedule_page(actor, page.id(), NOW + 10, None)
        .await);
    let withdrawn = ok(harness.service.unpublish_page(actor, page.id()).await);
    assert_eq!(withdrawn.state().unpublished_by(), Some(actor.user_id.0));
    assert_eq!(
        harness.repository.actions(),
        [
            "content.page.published",
            "content.page.scheduled",
            "content.page.unpublished"
        ]
    );
    assert!(
        locked(&harness.repository.audit)
            .iter()
            .all(|(_, user)| *user == actor.user_id)
    );
    assert_eq!(harness.service.delete_page(actor, page.id()).await, Ok(()));
    assert_eq!(
        harness.service.get_page(actor, page.id()).await.map(drop),
        Err(ContentApplicationError::NotFound)
    );
}

#[tokio::test]
async fn banners_cannot_be_published_without_an_image() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    let banner = ok(harness.service.create_banner(actor, banner_input()).await);
    for result in [
        harness.service.publish_banner(actor, banner.id()).await,
        harness
            .service
            .schedule_banner(actor, banner.id(), NOW + 1, None)
            .await,
    ] {
        assert_eq!(
            result.map(drop),
            Err(ContentApplicationError::Rule(
                ContentError::BannerImageRequired
            ))
        );
    }
    let stored = ok(harness.service.get_banner(actor, banner.id()).await);
    assert_eq!(stored.state().status(), PublicationStatus::Draft);
    assert!(harness.repository.actions().is_empty());
}

#[tokio::test]
async fn invalid_input_and_pagination_are_rejected() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    assert_eq!(
        harness
            .service
            .save_store_information(actor, information(" "))
            .await
            .map(drop),
        Err(ContentApplicationError::Validation)
    );
    assert_eq!(
        harness
            .service
            .create_page(actor, page_input("!!", "t"))
            .await
            .map(drop),
        Err(ContentApplicationError::Validation)
    );
    for (limit, offset) in [(0, 0), (101, 0), (10, 10_001)] {
        assert_eq!(
            harness
                .service
                .list_pages(actor, None, limit, offset)
                .await
                .map(drop),
            Err(ContentApplicationError::Validation)
        );
        assert_eq!(
            harness
                .service
                .list_banners(actor, None, None, limit, offset)
                .await
                .map(drop),
            Err(ContentApplicationError::Validation)
        );
    }
}
