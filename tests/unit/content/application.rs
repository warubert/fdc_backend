use super::{
    BannerChange, BannerGuard, BannerInput, Changed, ContentApplicationError, ContentRepository,
    ContentRepositoryError, ContentService, Mutation, NewContentImage, PageChange, PageGuard,
    PageInput, PublishedBanner, PublishedImageReferences, PublishedPage, PublishedPageSummary,
    StoreInformationChange,
};
use crate::{
    application::Clock,
    content::{
        Banner, BannerContent, BannerPlacement, ContentError, ContentImageId, ContentPage,
        PublicationStatus, StoreInformation, StoreInformationInput, StoreInformationRecord,
    },
    fake_identity,
    identity::{Role, TenantId, UserId, application::AuthenticatedSession},
    media::{
        PHOTO_MAX_BYTES, PhotoError, PhotoFormat, PhotoStorage, PhotoStorageError, StoredPhoto,
    },
};
use async_trait::async_trait;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
};
use uuid::Uuid;

pub(super) const NOW: i64 = 1_800_000_000;

pub(super) struct FakeClock(pub(super) AtomicI64);

impl Clock for FakeClock {
    fn now_unix(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

pub(super) fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|error| panic!("test lock must succeed: {error}"))
}

#[derive(Default)]
pub(super) struct FakeContent {
    information: Mutex<StoreInformationRecord>,
    pages: Mutex<HashMap<Uuid, ContentPage>>,
    banners: Mutex<HashMap<Uuid, Banner>>,
    audit: Mutex<Vec<(&'static str, UserId)>>,
    pub(super) images: Mutex<HashMap<Uuid, NewContentImage>>,
    pub(super) fail_writes: AtomicBool,
    /// O banco efetiva a gravação, mas a confirmação não chega (commit ambíguo).
    pub(super) lose_commit_ack: AtomicBool,
    /// A consulta que confirma a gravação também falha.
    fail_image_lookup: AtomicBool,
    /// Recusa a leitura de todos os banners publicados da loja.
    pub(super) fail_banner_scan: AtomicBool,
    /// Item de outra loja: o repositório responde como inexistente.
    foreign: Mutex<Vec<TenantId>>,
}

impl FakeContent {
    fn record(&self, mutation: Mutation, actor: UserId) {
        if let Mutation::Audited(action) = mutation {
            locked(&self.audit).push((action, actor));
        }
    }

    fn referenced(&self) -> Vec<Uuid> {
        let mut ids: Vec<Uuid> = locked(&self.banners)
            .values()
            .flat_map(|banner| {
                [Some(banner.draft()), banner.published()]
                    .into_iter()
                    .flatten()
                    .filter_map(BannerContent::image)
                    .map(|image| image.id.0)
                    .collect::<Vec<_>>()
            })
            .collect();
        let record = locked(&self.information);
        ids.extend(
            [record.draft.as_ref(), record.published.as_ref()]
                .into_iter()
                .flatten()
                .filter_map(StoreInformation::logo)
                .map(|image| image.id.0),
        );
        ids
    }

    fn collect_orphans(&self) -> Vec<String> {
        let referenced = self.referenced();
        let mut images = locked(&self.images);
        let orphans: Vec<Uuid> = images
            .keys()
            .filter(|id| !referenced.contains(id))
            .copied()
            .collect();
        orphans
            .iter()
            .filter_map(|id| images.remove(id))
            .map(|image| image.storage_key)
            .collect()
    }

    fn published_banner(banner: &Banner) -> Option<PublishedBanner> {
        Some(PublishedBanner {
            id: banner.id(),
            placement: banner.placement(),
            sort_order: banner.sort_order(),
            content: banner.published()?.clone(),
            state: *banner.state(),
        })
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
        new_image: Option<NewContentImage>,
        change: StoreInformationChange,
    ) -> Result<Changed<StoreInformationRecord>, ContentRepositoryError> {
        let mut record = locked(&self.information).clone();
        let mutation = change(&mut record)?;
        if new_image.is_some() && self.fail_writes.load(Ordering::SeqCst) {
            return Err(ContentRepositoryError::Storage);
        }
        self.record(mutation, actor);
        *locked(&self.information) = record.clone();
        if let Some(image) = new_image {
            locked(&self.images).insert(image.metadata.id.0, image);
        }
        let orphaned_keys = self.collect_orphans();
        if self.lose_commit_ack.load(Ordering::SeqCst) {
            return Err(ContentRepositoryError::Storage);
        }
        Ok(Changed {
            item: record,
            orphaned_keys,
        })
    }

    async fn image_object(
        &self,
        _tenant_id: TenantId,
        image_id: ContentImageId,
    ) -> Result<Option<StoredPhoto>, ContentRepositoryError> {
        if self.fail_image_lookup.load(Ordering::SeqCst) {
            return Err(ContentRepositoryError::Storage);
        }
        Ok(locked(&self.images)
            .get(&image_id.0)
            .map(|image| StoredPhoto {
                storage_key: image.storage_key.clone(),
                format: image.metadata.format,
            }))
    }

    async fn published_image_references(
        &self,
        _tenant_id: TenantId,
        image_id: ContentImageId,
    ) -> Result<PublishedImageReferences, ContentRepositoryError> {
        let banner_states = locked(&self.banners)
            .values()
            .filter(|banner| {
                banner
                    .published()
                    .and_then(BannerContent::image)
                    .is_some_and(|image| image.id == image_id)
            })
            .map(|banner| *banner.state())
            .collect();
        let is_published_logo = locked(&self.information)
            .published
            .as_ref()
            .and_then(StoreInformation::logo)
            .is_some_and(|logo| logo.id == image_id);
        Ok(PublishedImageReferences {
            banner_states,
            is_published_logo,
        })
    }

    async fn published_pages(
        &self,
        _tenant_id: TenantId,
    ) -> Result<Vec<PublishedPageSummary>, ContentRepositoryError> {
        let mut pages: Vec<PublishedPageSummary> = locked(&self.pages)
            .values()
            .filter_map(|page| {
                let content = page.published()?;
                Some(PublishedPageSummary {
                    slug: page.slug().to_owned(),
                    title: content.title().to_owned(),
                    seo_title: None,
                    seo_description: None,
                    show_in_menu: content.show_in_menu(),
                    state: *page.state(),
                })
            })
            .collect();
        pages.sort_by(|left, right| left.title.cmp(&right.title));
        Ok(pages)
    }

    async fn published_page(
        &self,
        _tenant_id: TenantId,
        slug: &str,
    ) -> Result<Option<PublishedPage>, ContentRepositoryError> {
        // Como o PostgreSQL, que recusa texto com byte nulo.
        if slug.contains('\0') {
            return Err(ContentRepositoryError::Storage);
        }
        Ok(locked(&self.pages)
            .values()
            .find(|page| page.slug() == slug)
            .and_then(|page| {
                Some(PublishedPage {
                    slug: page.slug().to_owned(),
                    content: page.published()?.clone(),
                    state: *page.state(),
                })
            }))
    }

    async fn published_banners(
        &self,
        _tenant_id: TenantId,
        placement: Option<BannerPlacement>,
    ) -> Result<Vec<PublishedBanner>, ContentRepositoryError> {
        if self.fail_banner_scan.load(Ordering::SeqCst) {
            return Err(ContentRepositoryError::Storage);
        }
        let mut banners: Vec<PublishedBanner> = locked(&self.banners)
            .values()
            .filter(|banner| placement.is_none_or(|wanted| banner.placement() == wanted))
            .filter_map(Self::published_banner)
            .collect();
        banners.sort_by_key(|banner| (banner.placement.key(), banner.sort_order));
        Ok(banners)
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
        tenant_id: TenantId,
        banner_id: Uuid,
    ) -> Result<Banner, ContentRepositoryError> {
        if locked(&self.foreign).contains(&tenant_id) {
            return Err(ContentRepositoryError::NotFound);
        }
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
        new_image: Option<NewContentImage>,
        change: BannerChange,
    ) -> Result<Changed<Banner>, ContentRepositoryError> {
        let mut banner = self.get_banner(tenant_id, banner_id).await?;
        let mutation = change(&mut banner)?;
        if new_image.is_some() && self.fail_writes.load(Ordering::SeqCst) {
            return Err(ContentRepositoryError::Storage);
        }
        self.record(mutation, actor);
        locked(&self.banners).insert(banner_id, banner.clone());
        if let Some(image) = new_image {
            locked(&self.images).insert(image.metadata.id.0, image);
        }
        let orphaned_keys = self.collect_orphans();
        if self.lose_commit_ack.load(Ordering::SeqCst) {
            return Err(ContentRepositoryError::Storage);
        }
        Ok(Changed {
            item: banner,
            orphaned_keys,
        })
    }

    async fn delete_banner(
        &self,
        tenant_id: TenantId,
        banner_id: Uuid,
        guard: BannerGuard,
    ) -> Result<Vec<String>, ContentRepositoryError> {
        let banner = self.get_banner(tenant_id, banner_id).await?;
        guard(&banner)?;
        locked(&self.banners).remove(&banner_id);
        Ok(self.collect_orphans())
    }
}

#[derive(Default)]
pub(super) struct FakeStorage {
    objects: Mutex<HashMap<String, Vec<u8>>>,
    puts: Mutex<Vec<String>>,
    fail_put: AtomicBool,
    pub(super) fail_get: AtomicBool,
    fail_delete: AtomicBool,
}

impl FakeStorage {
    fn keys(&self) -> Vec<String> {
        locked(&self.objects).keys().cloned().collect()
    }
}

#[async_trait]
impl PhotoStorage for FakeStorage {
    async fn put_photo(
        &self,
        key: &str,
        _content_type: &'static str,
        bytes: Vec<u8>,
    ) -> Result<(), PhotoStorageError> {
        locked(&self.puts).push(key.to_owned());
        if self.fail_put.load(Ordering::SeqCst) {
            return Err(PhotoStorageError::Unavailable);
        }
        locked(&self.objects).insert(key.to_owned(), bytes);
        Ok(())
    }

    async fn get_photo(&self, key: &str) -> Result<Vec<u8>, PhotoStorageError> {
        if self.fail_get.load(Ordering::SeqCst) {
            return Err(PhotoStorageError::Unavailable);
        }
        locked(&self.objects)
            .get(key)
            .cloned()
            .ok_or(PhotoStorageError::Unavailable)
    }

    async fn delete_photo(&self, key: &str) -> Result<(), PhotoStorageError> {
        if self.fail_delete.load(Ordering::SeqCst) {
            return Err(PhotoStorageError::Unavailable);
        }
        locked(&self.objects).remove(key);
        Ok(())
    }
}

pub(super) struct Harness {
    pub(super) service: ContentService,
    pub(super) repository: Arc<FakeContent>,
    pub(super) clock: Arc<FakeClock>,
    pub(super) storage: Arc<FakeStorage>,
    pub(super) actor: AuthenticatedSession,
    pub(super) tenant: TenantId,
}

pub(super) fn harness(role: Role) -> Harness {
    let tenant = TenantId(Uuid::new_v4());
    let (identity, actor) = fake_identity::identity(tenant, role);
    let repository = Arc::new(FakeContent::default());
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW)));
    let storage = Arc::new(FakeStorage::default());
    Harness {
        service: ContentService::new(identity, repository.clone(), storage.clone(), clock.clone()),
        repository,
        clock,
        storage,
        actor,
        tenant,
    }
}

pub(super) fn information(name: &str) -> StoreInformationInput {
    StoreInformationInput {
        display_name: name.to_owned(),
        ..StoreInformationInput::default()
    }
}

pub(super) fn page_input(slug: &str, title: &str) -> PageInput {
    PageInput {
        slug: slug.to_owned(),
        title: title.to_owned(),
        body: "Corpo".to_owned(),
        seo_title: None,
        seo_description: None,
        show_in_menu: None,
    }
}

pub(super) fn banner_input() -> BannerInput {
    BannerInput {
        placement: BannerPlacement::HomeHero,
        sort_order: 0,
        title: "Promo".to_owned(),
        subtitle: None,
        target_url: None,
    }
}

pub(super) fn ok<T>(result: Result<T, ContentApplicationError>) -> T {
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
async fn the_menu_choice_is_published_with_the_page_and_kept_when_omitted() {
    let harness = harness(Role::Owner);
    let (actor, service) = (&harness.actor, &harness.service);
    let page = ok(service.create_page(actor, page_input("guia", "v1")).await);
    assert!(!page.draft().show_in_menu());
    ok(service.publish_page(actor, page.id()).await);
    let choose = |show_in_menu| PageInput {
        show_in_menu,
        ..page_input("guia", "v1")
    };
    let marked = ok(service
        .update_page(actor, page.id(), choose(Some(true)))
        .await);
    assert!(marked.draft().show_in_menu());
    assert_eq!(
        marked.published().map(|content| content.show_in_menu()),
        Some(false)
    );
    let kept = ok(service.update_page(actor, page.id(), choose(None)).await);
    assert!(kept.draft().show_in_menu());
    let published = ok(service.publish_page(actor, page.id()).await);
    assert_eq!(
        published.published().map(|content| content.show_in_menu()),
        Some(true),
        "only the menu choice changed, and it is still a change to publish"
    );
    let removed = ok(service
        .update_page(actor, page.id(), choose(Some(false)))
        .await);
    assert!(!removed.draft().show_in_menu());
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

pub(super) const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1];

pub(super) async fn published_banner(harness: &Harness) -> (Uuid, ContentImageId) {
    let banner = ok(harness
        .service
        .create_banner(&harness.actor, banner_input())
        .await);
    let image = ok(harness
        .service
        .set_banner_image(&harness.actor, banner.id(), PNG.to_vec())
        .await);
    ok(harness
        .service
        .publish_banner(&harness.actor, banner.id())
        .await);
    (banner.id(), image.id)
}

#[tokio::test]
async fn invalid_images_never_reach_the_storage() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    let banner = ok(harness.service.create_banner(actor, banner_input()).await);
    let mut too_large = PNG.to_vec();
    too_large.resize(PHOTO_MAX_BYTES + 1, 0);
    for (bytes, expected) in [
        (Vec::new(), PhotoError::Empty),
        (too_large, PhotoError::TooLarge),
        (b"GIF89a".to_vec(), PhotoError::UnsupportedType),
    ] {
        assert_eq!(
            harness
                .service
                .set_banner_image(actor, banner.id(), bytes)
                .await
                .map(drop),
            Err(ContentApplicationError::Image(expected))
        );
    }
    assert!(locked(&harness.storage.puts).is_empty());
    let stored = ok(harness.service.get_banner(actor, banner.id()).await);
    assert!(!stored.has_image());
}

#[tokio::test]
async fn each_upload_uses_a_new_tenant_key_and_drops_the_unreferenced_object() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    let (banner_id, published) = published_banner(&harness).await;
    let second = ok(harness
        .service
        .set_banner_image(actor, banner_id, PNG.to_vec())
        .await);
    let third = ok(harness
        .service
        .set_banner_image(actor, banner_id, PNG.to_vec())
        .await);
    let key = |id: ContentImageId| format!("tenants/{}/content/images/{}", harness.tenant.0, id.0);
    let mut kept = harness.storage.keys();
    kept.sort();
    let mut expected = vec![key(published), key(third.id)];
    expected.sort();
    assert_eq!(kept, expected, "published kept, replaced draft removed");
    assert_ne!(second.id, third.id);

    harness.storage.fail_delete.store(true, Ordering::SeqCst);
    assert_eq!(
        harness.service.delete_banner_image(actor, banner_id).await,
        Ok(()),
        "a failed object removal does not undo the change"
    );
    assert_eq!(
        harness.service.delete_banner_image(actor, banner_id).await,
        Err(ContentApplicationError::NotFound)
    );
    harness.storage.fail_delete.store(false, Ordering::SeqCst);
    assert_eq!(
        harness
            .service
            .publish_banner(actor, banner_id)
            .await
            .map(drop),
        Err(ContentApplicationError::Rule(
            ContentError::BannerImageRequired
        ))
    );
}

#[tokio::test]
async fn failed_upload_or_write_leaves_no_reference_nor_object() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    let banner = ok(harness.service.create_banner(actor, banner_input()).await);
    harness.storage.fail_put.store(true, Ordering::SeqCst);
    assert_eq!(
        harness
            .service
            .set_banner_image(actor, banner.id(), PNG.to_vec())
            .await
            .map(drop),
        Err(ContentApplicationError::Storage)
    );
    harness.storage.fail_put.store(false, Ordering::SeqCst);
    harness.repository.fail_writes.store(true, Ordering::SeqCst);
    assert_eq!(
        harness
            .service
            .set_banner_image(actor, banner.id(), PNG.to_vec())
            .await
            .map(drop),
        Err(ContentApplicationError::Storage)
    );
    assert!(harness.storage.keys().is_empty());
    assert!(locked(&harness.repository.images).is_empty());
    let stored = ok(harness.service.get_banner(actor, banner.id()).await);
    assert!(!stored.has_image());
}

#[tokio::test]
async fn an_ambiguous_commit_keeps_the_object_the_reference_points_to() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    let banner = ok(harness.service.create_banner(actor, banner_input()).await);
    ok(harness
        .service
        .save_store_information(actor, information("Loja"))
        .await);
    harness
        .repository
        .lose_commit_ack
        .store(true, Ordering::SeqCst);
    // A gravação foi efetivada: a operação teve sucesso e o objeto referenciado fica.
    let image = ok(harness
        .service
        .set_banner_image(actor, banner.id(), PNG.to_vec())
        .await);
    let logo = ok(harness.service.set_store_logo(actor, PNG.to_vec()).await);
    harness
        .repository
        .lose_commit_ack
        .store(false, Ordering::SeqCst);
    let stored = ok(harness.service.get_banner(actor, banner.id()).await);
    assert_eq!(stored.draft().image().map(|image| image.id), Some(image.id));
    assert_eq!(
        ok(harness
            .service
            .banner_image_content(actor, banner.id())
            .await)
        .bytes,
        PNG
    );
    assert_eq!(
        ok(harness.service.store_logo_content(actor).await).bytes,
        PNG
    );
    assert_ne!(image.id, logo.id);
}

#[tokio::test]
async fn an_unknown_write_outcome_keeps_the_uploaded_object() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    let banner = ok(harness.service.create_banner(actor, banner_input()).await);
    harness
        .repository
        .lose_commit_ack
        .store(true, Ordering::SeqCst);
    harness
        .repository
        .fail_image_lookup
        .store(true, Ordering::SeqCst);
    assert_eq!(
        harness
            .service
            .set_banner_image(actor, banner.id(), PNG.to_vec())
            .await
            .map(drop),
        Err(ContentApplicationError::Storage)
    );
    harness
        .repository
        .fail_image_lookup
        .store(false, Ordering::SeqCst);
    harness
        .repository
        .lose_commit_ack
        .store(false, Ordering::SeqCst);
    // A gravação foi efetivada: o objeto precisa continuar lá para a referência.
    assert_eq!(
        ok(harness
            .service
            .banner_image_content(actor, banner.id())
            .await)
        .bytes,
        PNG
    );
}

#[tokio::test]
async fn store_logo_needs_a_draft_and_is_removed_when_unreferenced() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    assert_eq!(
        harness
            .service
            .set_store_logo(actor, PNG.to_vec())
            .await
            .map(drop),
        Err(ContentApplicationError::Rule(ContentError::DraftMissing))
    );
    assert_eq!(
        harness.service.delete_store_logo(actor).await,
        Err(ContentApplicationError::NotFound)
    );
    assert!(locked(&harness.storage.puts).is_empty());
    ok(harness
        .service
        .save_store_information(actor, information("Loja"))
        .await);
    ok(harness.service.set_store_logo(actor, PNG.to_vec()).await);
    let content = ok(harness.service.store_logo_content(actor).await);
    assert_eq!(
        (content.format, content.bytes.as_slice()),
        (PhotoFormat::Png, PNG)
    );
    assert_eq!(harness.service.delete_store_logo(actor).await, Ok(()));
    assert!(harness.storage.keys().is_empty());
}

#[tokio::test]
async fn image_commands_check_session_permission_and_tenant() {
    let auditor = harness(Role::Auditor);
    let id = Uuid::new_v4();
    let actor = &auditor.actor;
    for result in [
        auditor
            .service
            .set_banner_image(actor, id, PNG.to_vec())
            .await
            .map(drop),
        auditor.service.delete_banner_image(actor, id).await,
        auditor
            .service
            .set_store_logo(actor, PNG.to_vec())
            .await
            .map(drop),
        auditor.service.delete_store_logo(actor).await,
    ] {
        assert_eq!(result, Err(ContentApplicationError::Forbidden));
    }
    // Ler é permitido: sem item ou imagem, o resultado é "não encontrado".
    assert_eq!(
        auditor.service.store_logo_content(actor).await.map(drop),
        Err(ContentApplicationError::NotFound)
    );
    // Sessão ausente (401) é coberta nos testes HTTP: o fake de identidade sempre autentica.

    let owner = harness(Role::Owner);
    let (banner_id, _) = published_banner(&owner).await;
    locked(&owner.repository.foreign).push(owner.tenant);
    for result in [
        owner
            .service
            .set_banner_image(&owner.actor, banner_id, PNG.to_vec())
            .await
            .map(drop),
        owner
            .service
            .banner_image_content(&owner.actor, banner_id)
            .await
            .map(drop),
        owner
            .service
            .delete_banner_image(&owner.actor, banner_id)
            .await,
    ] {
        assert_eq!(result, Err(ContentApplicationError::NotFound));
    }
}
