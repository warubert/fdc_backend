use super::{
    CollectionChange, CollectionGuard, CollectionInput, HomepageChange, HomepageReferences,
    Mutation, ProductPublicationPage, ProductPublicationState, ProductPublicationView,
    PublicStoreAddress, SettingsChange, SettingsInput, StorefrontApplicationError,
    StorefrontRepository, StorefrontRepositoryError, StorefrontResolver, StorefrontService,
};
use crate::{
    application::Clock,
    catalog::ProductStatus,
    fake_identity,
    identity::{Role, TenantId, UserId, application::AuthenticatedSession},
    storefront::{
        CollectionStatus, CollectionSummary, DomainStatus, Homepage, Hostname, SectionInput,
        SectionKind, StoreCollection, StoreDomain, StorefrontError, StorefrontSettings, Transition,
        ensure_domain_capacity, publish_decision, unpublish_decision,
    },
};
use async_trait::async_trait;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};
use uuid::Uuid;

pub(super) const NOW: i64 = 1_800_000_000;

pub(super) struct FakeClock;

impl Clock for FakeClock {
    fn now_unix(&self) -> i64 {
        NOW
    }
}

pub(super) fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|error| panic!("test lock must succeed: {error}"))
}

/// Uma loja em memória; `products` são os produtos que o Catalog reconhece nela.
pub(super) struct FakeStorefront {
    tenant_id: TenantId,
    products: Vec<Uuid>,
    collections: Mutex<HashMap<Uuid, StoreCollection>>,
    homepage: Mutex<Homepage>,
    pub(super) settings: Mutex<StorefrontSettings>,
    domains: Mutex<Vec<StoreDomain>>,
    audit: Mutex<Vec<&'static str>>,
    /// Status no Catalog dos produtos que não são `active`.
    pub(super) statuses: Mutex<HashMap<Uuid, ProductStatus>>,
    publications: Mutex<HashMap<Uuid, i64>>,
}

impl FakeStorefront {
    fn new(tenant_id: TenantId) -> Self {
        Self {
            tenant_id,
            products: vec![Uuid::new_v4(), Uuid::new_v4()],
            collections: Mutex::default(),
            homepage: Mutex::default(),
            settings: Mutex::default(),
            domains: Mutex::default(),
            audit: Mutex::default(),
            statuses: Mutex::default(),
            publications: Mutex::default(),
        }
    }

    fn record(&self, mutation: Mutation) {
        if let Mutation::Audited(action) = mutation {
            locked(&self.audit).push(action);
        }
    }

    fn status(&self, product_id: Uuid) -> Result<ProductStatus, StorefrontRepositoryError> {
        self.require_products(&[product_id])?;
        Ok(locked(&self.statuses)
            .get(&product_id)
            .copied()
            .unwrap_or(ProductStatus::Active))
    }

    fn require_products(&self, products: &[Uuid]) -> Result<(), StorefrontRepositoryError> {
        if products.iter().all(|id| self.products.contains(id)) {
            Ok(())
        } else {
            Err(StorefrontRepositoryError::NotFound)
        }
    }
}

#[async_trait]
impl StorefrontRepository for FakeStorefront {
    async fn publish_product(
        &self,
        tenant_id: TenantId,
        _actor: UserId,
        product_id: Uuid,
    ) -> Result<ProductPublicationState, StorefrontRepositoryError> {
        let published = locked(&self.publications).contains_key(&product_id);
        if publish_decision(published, self.status(product_id)?)? == Transition::Changed {
            locked(&self.publications).insert(product_id, NOW);
            self.record(Mutation::Audited("storefront.product.published"));
        }
        self.product_publication(tenant_id, product_id).await
    }

    async fn unpublish_product(
        &self,
        tenant_id: TenantId,
        _actor: UserId,
        product_id: Uuid,
    ) -> Result<ProductPublicationState, StorefrontRepositoryError> {
        self.status(product_id)?;
        let removed = locked(&self.publications).remove(&product_id).is_some();
        unpublish_decision(removed)?;
        self.record(Mutation::Audited("storefront.product.unpublished"));
        self.product_publication(tenant_id, product_id).await
    }

    async fn product_publication(
        &self,
        _tenant_id: TenantId,
        product_id: Uuid,
    ) -> Result<ProductPublicationState, StorefrontRepositoryError> {
        Ok(ProductPublicationState {
            product_id,
            status: self.status(product_id)?,
            published_at: locked(&self.publications).get(&product_id).copied(),
        })
    }

    async fn list_product_publications(
        &self,
        _tenant_id: TenantId,
        _limit: u32,
        _offset: u32,
    ) -> Result<ProductPublicationPage, StorefrontRepositoryError> {
        let publications = locked(&self.publications).clone();
        let items = publications
            .into_iter()
            .map(|(product_id, published_at)| {
                Ok(ProductPublicationView {
                    product_id,
                    name: "Produto".to_owned(),
                    slug: "produto".to_owned(),
                    status: self.status(product_id)?,
                    published_at,
                })
            })
            .collect::<Result<Vec<_>, StorefrontRepositoryError>>()?;
        Ok(ProductPublicationPage {
            total: items.len() as u64,
            items,
        })
    }

    async fn list_collections(
        &self,
        _tenant_id: TenantId,
        _status: Option<CollectionStatus>,
        _limit: u32,
        _offset: u32,
    ) -> Result<Vec<CollectionSummary>, StorefrontRepositoryError> {
        Ok(Vec::new())
    }

    async fn get_collection(
        &self,
        _tenant_id: TenantId,
        collection_id: Uuid,
    ) -> Result<StoreCollection, StorefrontRepositoryError> {
        locked(&self.collections)
            .get(&collection_id)
            .cloned()
            .ok_or(StorefrontRepositoryError::NotFound)
    }

    async fn create_collection(
        &self,
        _tenant_id: TenantId,
        collection: &StoreCollection,
    ) -> Result<(), StorefrontRepositoryError> {
        locked(&self.collections).insert(collection.id(), collection.clone());
        Ok(())
    }

    async fn change_collection(
        &self,
        tenant_id: TenantId,
        _actor: UserId,
        collection_id: Uuid,
        required_products: Vec<Uuid>,
        change: CollectionChange,
    ) -> Result<StoreCollection, StorefrontRepositoryError> {
        let mut collection = self.get_collection(tenant_id, collection_id).await?;
        self.require_products(&required_products)?;
        let mutation = change(&mut collection)?;
        self.record(mutation);
        locked(&self.collections).insert(collection_id, collection.clone());
        Ok(collection)
    }

    async fn delete_collection(
        &self,
        tenant_id: TenantId,
        collection_id: Uuid,
        guard: CollectionGuard,
    ) -> Result<(), StorefrontRepositoryError> {
        let collection = self.get_collection(tenant_id, collection_id).await?;
        guard(&collection)?;
        let referenced = locked(&self.homepage)
            .draft_sections
            .iter()
            .any(|section| section.content.collection_id() == Some(collection_id));
        if referenced {
            return Err(StorefrontRepositoryError::CollectionInUse);
        }
        locked(&self.collections).remove(&collection_id);
        Ok(())
    }

    async fn homepage(&self, _tenant_id: TenantId) -> Result<Homepage, StorefrontRepositoryError> {
        Ok(locked(&self.homepage).clone())
    }

    async fn change_homepage(
        &self,
        tenant_id: TenantId,
        _actor: UserId,
        references: HomepageReferences,
        change: HomepageChange,
    ) -> Result<Homepage, StorefrontRepositoryError> {
        if let Some(collection_id) = references.collection_id {
            self.get_collection(tenant_id, collection_id).await?;
        }
        self.require_products(&references.product_ids)?;
        let mut homepage = locked(&self.homepage).clone();
        let mutation = change(&mut homepage)?;
        self.record(mutation);
        *locked(&self.homepage) = homepage.clone();
        Ok(homepage)
    }

    async fn settings(
        &self,
        _tenant_id: TenantId,
    ) -> Result<StorefrontSettings, StorefrontRepositoryError> {
        Ok(locked(&self.settings).clone())
    }

    async fn public_slug(&self, _tenant_id: TenantId) -> Result<String, StorefrontRepositoryError> {
        Ok("loja".to_owned())
    }

    async fn change_settings(
        &self,
        _tenant_id: TenantId,
        _actor: UserId,
        change: SettingsChange,
    ) -> Result<StorefrontSettings, StorefrontRepositoryError> {
        let mut settings = locked(&self.settings).clone();
        let mutation = change(&mut settings)?;
        self.record(mutation);
        *locked(&self.settings) = settings.clone();
        Ok(settings)
    }

    async fn domains(
        &self,
        _tenant_id: TenantId,
    ) -> Result<Vec<StoreDomain>, StorefrontRepositoryError> {
        Ok(locked(&self.domains).clone())
    }

    async fn register_domain(
        &self,
        _tenant_id: TenantId,
        _actor: UserId,
        domain: &StoreDomain,
    ) -> Result<(), StorefrontRepositoryError> {
        let mut domains = locked(&self.domains);
        ensure_domain_capacity(domains.len())?;
        if domains
            .iter()
            .any(|other| other.hostname == domain.hostname)
        {
            return Err(StorefrontRepositoryError::DomainTaken);
        }
        domains.push(domain.clone());
        Ok(())
    }

    async fn remove_domain(
        &self,
        _tenant_id: TenantId,
        _actor: UserId,
        domain_id: Uuid,
    ) -> Result<(), StorefrontRepositoryError> {
        let mut domains = locked(&self.domains);
        let before = domains.len();
        domains.retain(|domain| domain.id != domain_id);
        if domains.len() == before {
            return Err(StorefrontRepositoryError::NotFound);
        }
        Ok(())
    }

    async fn tenant_by_verified_domain(
        &self,
        hostname: &Hostname,
    ) -> Result<Option<TenantId>, StorefrontRepositoryError> {
        Ok(locked(&self.domains)
            .iter()
            .any(|domain| domain.status == DomainStatus::Verified && &domain.hostname == hostname)
            .then_some(self.tenant_id))
    }

    async fn tenant_by_slug(
        &self,
        slug: &str,
    ) -> Result<Option<TenantId>, StorefrontRepositoryError> {
        // Como o PostgreSQL, que recusa texto com byte nulo.
        if slug.contains('\0') {
            return Err(StorefrontRepositoryError::Storage);
        }
        Ok((slug == "loja").then_some(self.tenant_id))
    }
}

pub(super) struct Harness {
    service: StorefrontService,
    pub(super) repository: Arc<FakeStorefront>,
    actor: AuthenticatedSession,
}

pub(super) fn harness(role: Role) -> Harness {
    let tenant_id = TenantId(Uuid::new_v4());
    let (identity, actor) = fake_identity::identity(tenant_id, role);
    let repository = Arc::new(FakeStorefront::new(tenant_id));
    Harness {
        service: StorefrontService::new(identity, repository.clone(), Arc::new(FakeClock)),
        repository,
        actor,
    }
}

fn ok<T>(result: Result<T, StorefrontApplicationError>) -> T {
    result.unwrap_or_else(|error| panic!("expected success: {error:?}"))
}

fn collection_input(slug: &str) -> CollectionInput {
    CollectionInput {
        name: "Verão".to_owned(),
        slug: slug.to_owned(),
        description: None,
    }
}

fn section_input(kind: SectionKind) -> SectionInput {
    SectionInput {
        kind,
        banner_placement: None,
        collection_id: None,
        product_ids: None,
        title: None,
        body: (kind == SectionKind::Text).then(|| "Texto".to_owned()),
    }
}

fn settings_input(is_open: bool) -> SettingsInput {
    SettingsInput {
        is_open,
        timezone: "America/Sao_Paulo".to_owned(),
        currency: None,
    }
}

#[tokio::test]
async fn content_managers_cannot_change_settings_or_domains_and_auditors_only_read() {
    let manager = harness(Role::CatalogManager);
    let actor = &manager.actor;
    assert!(manager.service.settings(actor).await.is_ok());
    assert!(manager.service.domains(actor).await.is_ok());
    assert!(
        manager
            .service
            .create_collection(actor, collection_input("a"))
            .await
            .is_ok()
    );
    for result in [
        manager
            .service
            .update_settings(actor, settings_input(true))
            .await
            .map(drop),
        manager
            .service
            .register_domain(actor, "loja.example.com")
            .await
            .map(drop),
        manager.service.remove_domain(actor, Uuid::new_v4()).await,
    ] {
        assert_eq!(result, Err(StorefrontApplicationError::Forbidden));
    }

    let auditor = harness(Role::Auditor);
    let actor = &auditor.actor;
    assert!(auditor.service.homepage(actor).await.is_ok());
    assert!(
        auditor
            .service
            .list_collections(actor, None, 50, 0)
            .await
            .is_ok()
    );
    let id = Uuid::new_v4();
    for result in [
        auditor
            .service
            .create_collection(actor, collection_input("a"))
            .await
            .map(drop),
        auditor
            .service
            .update_collection(actor, id, collection_input("a"))
            .await
            .map(drop),
        auditor.service.delete_collection(actor, id).await,
        auditor
            .service
            .publish_collection(actor, id)
            .await
            .map(drop),
        auditor
            .service
            .unpublish_collection(actor, id)
            .await
            .map(drop),
        auditor.service.add_product(actor, id, id).await.map(drop),
        auditor
            .service
            .remove_product(actor, id, id)
            .await
            .map(drop),
        auditor
            .service
            .reorder_products(actor, id, Vec::new())
            .await
            .map(drop),
        auditor
            .service
            .add_section(actor, section_input(SectionKind::Text))
            .await
            .map(drop),
        auditor
            .service
            .update_section(actor, id, section_input(SectionKind::Text))
            .await
            .map(drop),
        auditor.service.remove_section(actor, id).await,
        auditor
            .service
            .reorder_sections(actor, Vec::new())
            .await
            .map(drop),
        auditor.service.publish_homepage(actor).await.map(drop),
        auditor.service.unpublish_homepage(actor).await.map(drop),
    ] {
        assert_eq!(result, Err(StorefrontApplicationError::Forbidden));
    }
}

#[tokio::test]
async fn unknown_products_are_not_found_and_duplicates_are_refused() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    let product = harness.repository.products[0];
    let collection = ok(harness
        .service
        .create_collection(actor, collection_input("a"))
        .await);
    assert_eq!(
        harness
            .service
            .add_product(actor, collection.id(), Uuid::new_v4())
            .await
            .map(drop),
        Err(StorefrontApplicationError::NotFound)
    );
    ok(harness
        .service
        .add_product(actor, collection.id(), product)
        .await);
    assert_eq!(
        harness
            .service
            .add_product(actor, collection.id(), product)
            .await
            .map(drop),
        Err(StorefrontApplicationError::Rule(
            StorefrontError::DuplicateProduct
        ))
    );
    let unknown_products = SectionInput {
        product_ids: Some(vec![Uuid::new_v4()]),
        ..section_input(SectionKind::FeaturedProducts)
    };
    assert_eq!(
        harness
            .service
            .add_section(actor, unknown_products)
            .await
            .map(drop),
        Err(StorefrontApplicationError::NotFound)
    );
}

#[tokio::test]
async fn collections_and_homepage_audit_publication_and_protect_references() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    let collection = ok(harness
        .service
        .create_collection(actor, collection_input("a"))
        .await);
    assert_eq!(
        harness
            .service
            .unpublish_collection(actor, collection.id())
            .await
            .map(drop),
        Err(StorefrontApplicationError::Rule(
            StorefrontError::InvalidTransition
        ))
    );
    ok(harness
        .service
        .publish_collection(actor, collection.id())
        .await);
    ok(harness
        .service
        .publish_collection(actor, collection.id())
        .await);
    ok(harness
        .service
        .unpublish_collection(actor, collection.id())
        .await);

    assert_eq!(
        harness.service.publish_homepage(actor).await.map(drop),
        Err(StorefrontApplicationError::Rule(
            StorefrontError::HomepageEmpty
        ))
    );
    assert_eq!(
        harness.service.unpublish_homepage(actor).await.map(drop),
        Err(StorefrontApplicationError::Rule(
            StorefrontError::InvalidTransition
        ))
    );
    let section = ok(harness
        .service
        .add_section(
            actor,
            SectionInput {
                collection_id: Some(collection.id()),
                ..section_input(SectionKind::FeaturedCollection)
            },
        )
        .await);
    assert_eq!(
        harness
            .service
            .delete_collection(actor, collection.id())
            .await,
        Err(StorefrontApplicationError::CollectionInUse)
    );
    ok(harness.service.publish_homepage(actor).await);
    ok(harness.service.publish_homepage(actor).await);
    ok(harness.service.unpublish_homepage(actor).await);
    ok(harness
        .service
        .remove_section(actor, section.section.id)
        .await);
    ok(harness
        .service
        .delete_collection(actor, collection.id())
        .await);
    assert_eq!(
        *locked(&harness.repository.audit),
        [
            "storefront.collection.published",
            "storefront.collection.unpublished",
            "storefront.homepage.published",
            "storefront.homepage.unpublished",
        ]
    );
}

#[tokio::test]
async fn settings_changes_are_audited_once_and_domains_start_pending() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    ok(harness
        .service
        .update_settings(actor, settings_input(false))
        .await);
    ok(harness
        .service
        .update_settings(actor, settings_input(true))
        .await);
    ok(harness
        .service
        .update_settings(actor, settings_input(true))
        .await);
    assert_eq!(
        *locked(&harness.repository.audit),
        ["storefront.settings.updated"]
    );
    let domain = ok(harness
        .service
        .register_domain(actor, " Loja.Example.com ")
        .await);
    assert_eq!(domain.status, DomainStatus::Pending);
    assert_eq!(domain.hostname.as_str(), "loja.example.com");
    assert_eq!(
        harness
            .service
            .register_domain(actor, "loja.example.com")
            .await
            .map(drop),
        Err(StorefrontApplicationError::DomainTaken)
    );
    assert_eq!(
        harness
            .service
            .register_domain(actor, "localhost")
            .await
            .map(drop),
        Err(StorefrontApplicationError::Validation)
    );
}

#[tokio::test]
async fn resolution_uses_slug_or_verified_domain_of_open_storefronts_only() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    let tenant = harness.repository.tenant_id;
    let resolver = StorefrontResolver::new(harness.repository.clone());
    let slug = |value: &str| PublicStoreAddress::Slug(value.to_owned());
    let host = |value: &str| PublicStoreAddress::Host(value.to_owned());
    let resolve = |address: PublicStoreAddress| {
        let resolver = &resolver;
        async move { ok(resolver.resolve(address).await) }
    };

    // Um slug que não pode existir não chega ao banco: a loja simplesmente não resolve.
    for invalid in ["lo\0ja", "\0", &"a".repeat(256)] {
        assert_eq!(resolve(slug(invalid)).await, None, "{invalid:?}");
    }

    assert_eq!(resolve(slug("loja")).await, None);
    ok(harness
        .service
        .update_settings(actor, settings_input(true))
        .await);
    assert_eq!(resolve(slug("loja")).await, Some(tenant));
    assert_eq!(resolve(slug("outra")).await, None);
    assert_eq!(resolve(slug(&tenant.0.to_string())).await, None);
    assert_eq!(resolve(host("loja.example.com")).await, None);
    ok(harness
        .service
        .register_domain(actor, "loja.example.com")
        .await);
    assert_eq!(resolve(host("loja.example.com")).await, None);
    assert_eq!(resolve(host("não é host")).await, None);

    // Verificação é futura; o domínio verificado só existe no fake.
    locked(&harness.repository.domains)[0].status = DomainStatus::Verified;
    assert_eq!(resolve(host("LOJA.example.com")).await, Some(tenant));
    ok(harness
        .service
        .update_settings(actor, settings_input(false))
        .await);
    assert_eq!(resolve(host("loja.example.com")).await, None);
}

#[tokio::test]
async fn publishing_a_product_is_audited_only_when_it_changes_something() {
    let harness = harness(Role::CatalogManager);
    let actor = &harness.actor;
    let product = harness.repository.products[0];
    let service = &harness.service;

    let published = ok(service.publish_product(actor, product).await);
    assert_eq!(published.published_at, Some(NOW));
    assert!(published.published() && published.visible());
    ok(service.publish_product(actor, product).await);
    assert_eq!(
        *locked(&harness.repository.audit),
        ["storefront.product.published"]
    );
    let page = ok(service.list_product_publications(actor, 25, 0).await);
    assert_eq!(page.total, 1);
    assert!(page.items[0].visible());

    let withdrawn = ok(service.unpublish_product(actor, product).await);
    assert!(!withdrawn.published() && !withdrawn.visible());
    assert_eq!(
        service.unpublish_product(actor, product).await.map(drop),
        Err(StorefrontApplicationError::Rule(
            StorefrontError::InvalidTransition
        ))
    );
    assert_eq!(
        *locked(&harness.repository.audit),
        [
            "storefront.product.published",
            "storefront.product.unpublished"
        ]
    );
}

#[tokio::test]
async fn only_existing_active_products_are_published() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    let product = harness.repository.products[0];
    for status in [ProductStatus::Draft, ProductStatus::Archived] {
        locked(&harness.repository.statuses).insert(product, status);
        assert_eq!(
            harness
                .service
                .publish_product(actor, product)
                .await
                .map(drop),
            Err(StorefrontApplicationError::Rule(
                StorefrontError::ProductNotPublishable
            ))
        );
    }
    for result in [
        harness.service.publish_product(actor, Uuid::new_v4()).await,
        harness
            .service
            .unpublish_product(actor, Uuid::new_v4())
            .await,
        harness
            .service
            .product_publication(actor, Uuid::new_v4())
            .await,
    ] {
        assert_eq!(result.map(drop), Err(StorefrontApplicationError::NotFound));
    }
    assert!(locked(&harness.repository.audit).is_empty());
}

#[tokio::test]
async fn product_publication_requires_storefront_permissions() {
    let auditor = harness(Role::Auditor);
    let product = auditor.repository.products[0];
    let actor = &auditor.actor;
    assert!(
        auditor
            .service
            .product_publication(actor, product)
            .await
            .is_ok()
    );
    assert!(
        auditor
            .service
            .list_product_publications(actor, 25, 0)
            .await
            .is_ok()
    );
    for result in [
        auditor.service.publish_product(actor, product).await,
        auditor.service.unpublish_product(actor, product).await,
    ] {
        assert_eq!(result.map(drop), Err(StorefrontApplicationError::Forbidden));
    }
    let outsider = harness(Role::CustomerManager);
    let actor = &outsider.actor;
    let product = outsider.repository.products[0];
    assert_eq!(
        outsider
            .service
            .product_publication(actor, product)
            .await
            .map(drop),
        Err(StorefrontApplicationError::Forbidden)
    );
    assert_eq!(
        outsider
            .service
            .list_product_publications(actor, 25, 0)
            .await
            .map(drop),
        Err(StorefrontApplicationError::Forbidden)
    );
}

#[tokio::test]
async fn product_publication_pages_are_bounded() {
    let harness = harness(Role::Owner);
    for (limit, offset) in [(0, 0), (101, 0), (25, 10_001)] {
        assert_eq!(
            harness
                .service
                .list_product_publications(&harness.actor, limit, offset)
                .await
                .map(drop),
            Err(StorefrontApplicationError::Validation)
        );
    }
}
