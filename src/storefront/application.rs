use super::{
    CollectionDetails, CollectionStatus, CollectionSummary, DomainStatus, Homepage,
    HomepageSection, Hostname, SectionContent, SectionInput, StoreCollection, StoreDomain,
    StorefrontError, StorefrontSettings, Transition, is_visible,
};
use crate::{
    application::{Clock, is_valid_page},
    catalog::ProductStatus,
    identity::{
        Permission, TenantId, UserId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
};
use async_trait::async_trait;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

mod catalog;
mod public;
pub use catalog::*;
pub use public::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum StorefrontApplicationError {
    #[error("storefront input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("storefront permission is required")]
    Forbidden,
    #[error("storefront item was not found")]
    NotFound,
    #[error("collection slug is already in use")]
    SlugTaken,
    #[error("domain is already registered")]
    DomainTaken,
    #[error("collection is referenced by the homepage")]
    CollectionInUse,
    #[error("storefront rule was violated: {0}")]
    Rule(StorefrontError),
    #[error("storefront storage is unavailable")]
    Storage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum StorefrontRepositoryError {
    #[error("storefront repository operation failed")]
    Storage,
    #[error("storefront item was not found")]
    NotFound,
    #[error("collection slug is already in use")]
    SlugTaken,
    #[error("domain is already registered")]
    DomainTaken,
    #[error("collection is referenced by the homepage")]
    CollectionInUse,
    #[error(transparent)]
    Rule(#[from] StorefrontError),
}

/// O que o repositório deve fazer depois de aplicar uma mudança sobre o item bloqueado.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mutation {
    Unchanged,
    Saved,
    Audited(&'static str),
}

impl Mutation {
    fn audited(transition: Transition, action: &'static str) -> Self {
        match transition {
            Transition::Unchanged => Self::Unchanged,
            Transition::Changed => Self::Audited(action),
        }
    }
}

pub type CollectionChange =
    Box<dyn FnOnce(&mut StoreCollection) -> Result<Mutation, StorefrontError> + Send>;
pub type CollectionGuard = Box<dyn FnOnce(&StoreCollection) -> Result<(), StorefrontError> + Send>;
pub type HomepageChange =
    Box<dyn FnOnce(&mut Homepage) -> Result<Mutation, StorefrontError> + Send>;
pub type SettingsChange =
    Box<dyn FnOnce(&mut StorefrontSettings) -> Result<Mutation, StorefrontError> + Send>;

/// Referências que uma mudança da homepage introduz e que precisam existir na loja.
#[derive(Clone, Debug, Default)]
pub struct HomepageReferences {
    pub collection_id: Option<Uuid>,
    pub product_ids: Vec<Uuid>,
}

/// Estado de publicação de um produto da loja (ADR-030).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProductPublicationState {
    pub product_id: Uuid,
    pub status: ProductStatus,
    /// Instante da publicação em segundos Unix; `None` se não publicado.
    pub published_at: Option<i64>,
}

impl ProductPublicationState {
    pub fn published(&self) -> bool {
        self.published_at.is_some()
    }

    pub fn visible(&self) -> bool {
        is_visible(self.published(), self.status)
    }
}

/// Item da lista administrativa de produtos publicados.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductPublicationView {
    pub product_id: Uuid,
    pub name: String,
    pub slug: String,
    pub status: ProductStatus,
    pub published_at: i64,
}

impl ProductPublicationView {
    pub fn visible(&self) -> bool {
        is_visible(true, self.status)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductPublicationPage {
    pub items: Vec<ProductPublicationView>,
    pub total: u64,
}

#[async_trait]
pub trait StorefrontRepository: Send + Sync {
    /// Publica um produto `active` e audita só a mudança efetiva.
    async fn publish_product(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        product_id: Uuid,
    ) -> Result<ProductPublicationState, StorefrontRepositoryError>;

    /// Remove a publicação e audita; recusa produto não publicado.
    async fn unpublish_product(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        product_id: Uuid,
    ) -> Result<ProductPublicationState, StorefrontRepositoryError>;

    async fn product_publication(
        &self,
        tenant_id: TenantId,
        product_id: Uuid,
    ) -> Result<ProductPublicationState, StorefrontRepositoryError>;

    /// Publicados mais recentes primeiro.
    async fn list_product_publications(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<ProductPublicationPage, StorefrontRepositoryError>;

    async fn list_collections(
        &self,
        tenant_id: TenantId,
        status: Option<CollectionStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CollectionSummary>, StorefrontRepositoryError>;

    async fn get_collection(
        &self,
        tenant_id: TenantId,
        collection_id: Uuid,
    ) -> Result<StoreCollection, StorefrontRepositoryError>;

    async fn create_collection(
        &self,
        tenant_id: TenantId,
        collection: &StoreCollection,
    ) -> Result<(), StorefrontRepositoryError>;

    /// `required_products` precisam existir no Catalog da loja, senão `NotFound`.
    async fn change_collection(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        collection_id: Uuid,
        required_products: Vec<Uuid>,
        change: CollectionChange,
    ) -> Result<StoreCollection, StorefrontRepositoryError>;

    async fn delete_collection(
        &self,
        tenant_id: TenantId,
        collection_id: Uuid,
        guard: CollectionGuard,
    ) -> Result<(), StorefrontRepositoryError>;

    async fn homepage(&self, tenant_id: TenantId) -> Result<Homepage, StorefrontRepositoryError>;

    async fn change_homepage(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        references: HomepageReferences,
        change: HomepageChange,
    ) -> Result<Homepage, StorefrontRepositoryError>;

    /// Configurações gravadas ou o padrão (vitrine fechada).
    async fn settings(
        &self,
        tenant_id: TenantId,
    ) -> Result<StorefrontSettings, StorefrontRepositoryError>;

    async fn public_slug(&self, tenant_id: TenantId) -> Result<String, StorefrontRepositoryError>;

    async fn change_settings(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        change: SettingsChange,
    ) -> Result<StorefrontSettings, StorefrontRepositoryError>;

    async fn domains(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<StoreDomain>, StorefrontRepositoryError>;

    /// Aplica o limite por loja e a unicidade global na mesma transação.
    async fn register_domain(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        domain: &StoreDomain,
    ) -> Result<(), StorefrontRepositoryError>;

    async fn remove_domain(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        domain_id: Uuid,
    ) -> Result<(), StorefrontRepositoryError>;

    async fn tenant_by_verified_domain(
        &self,
        hostname: &Hostname,
    ) -> Result<Option<TenantId>, StorefrontRepositoryError>;

    async fn tenant_by_slug(
        &self,
        slug: &str,
    ) -> Result<Option<TenantId>, StorefrontRepositoryError>;
}

#[derive(Clone, Debug)]
pub struct CollectionInput {
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
}

impl CollectionInput {
    fn details(&self) -> Result<CollectionDetails, StorefrontApplicationError> {
        CollectionDetails::new(&self.name, &self.slug, self.description.clone())
            .map_err(map_storefront_error)
    }
}

#[derive(Clone, Debug)]
pub struct SettingsInput {
    pub is_open: bool,
    pub timezone: String,
    pub currency: Option<String>,
}

#[derive(Clone, Debug)]
pub struct SettingsView {
    pub settings: StorefrontSettings,
    pub public_slug: String,
}

#[derive(Clone)]
pub struct StorefrontService {
    identity: IdentityService,
    repository: Arc<dyn StorefrontRepository>,
    clock: Arc<dyn Clock>,
}

impl StorefrontService {
    pub fn new(
        identity: IdentityService,
        repository: Arc<dyn StorefrontRepository>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            identity,
            repository,
            clock,
        }
    }

    pub async fn list_collections(
        &self,
        actor: &AuthenticatedSession,
        status: Option<CollectionStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CollectionSummary>, StorefrontApplicationError> {
        let tenant_id = self
            .require(actor, Permission::StorefrontContentRead)
            .await?;
        if !is_valid_page(limit, offset) {
            return Err(StorefrontApplicationError::Validation);
        }
        self.repository
            .list_collections(tenant_id, status, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_collection(
        &self,
        actor: &AuthenticatedSession,
        collection_id: Uuid,
    ) -> Result<StoreCollection, StorefrontApplicationError> {
        let tenant_id = self
            .require(actor, Permission::StorefrontContentRead)
            .await?;
        self.repository
            .get_collection(tenant_id, collection_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn create_collection(
        &self,
        actor: &AuthenticatedSession,
        input: CollectionInput,
    ) -> Result<StoreCollection, StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let collection =
            StoreCollection::new(Uuid::new_v4(), input.details()?, self.clock.now_unix());
        self.repository
            .create_collection(tenant_id, &collection)
            .await
            .map_err(map_repository_error)?;
        Ok(collection)
    }

    pub async fn update_collection(
        &self,
        actor: &AuthenticatedSession,
        collection_id: Uuid,
        input: CollectionInput,
    ) -> Result<StoreCollection, StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let details = input.details()?;
        let now = self.clock.now_unix();
        self.change_collection(
            tenant_id,
            actor,
            collection_id,
            Vec::new(),
            Box::new(move |collection| {
                collection.edit(details, now)?;
                Ok(Mutation::Saved)
            }),
        )
        .await
    }

    pub async fn delete_collection(
        &self,
        actor: &AuthenticatedSession,
        collection_id: Uuid,
    ) -> Result<(), StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        self.repository
            .delete_collection(tenant_id, collection_id, Box::new(|_| Ok(())))
            .await
            .map_err(map_repository_error)
    }

    pub async fn publish_collection(
        &self,
        actor: &AuthenticatedSession,
        collection_id: Uuid,
    ) -> Result<StoreCollection, StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let (now, user) = (self.clock.now_unix(), actor.user_id.0);
        self.change_collection(
            tenant_id,
            actor,
            collection_id,
            Vec::new(),
            Box::new(move |collection| {
                Ok(Mutation::audited(
                    collection.publish(now, user),
                    "storefront.collection.published",
                ))
            }),
        )
        .await
    }

    pub async fn unpublish_collection(
        &self,
        actor: &AuthenticatedSession,
        collection_id: Uuid,
    ) -> Result<StoreCollection, StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let (now, user) = (self.clock.now_unix(), actor.user_id.0);
        self.change_collection(
            tenant_id,
            actor,
            collection_id,
            Vec::new(),
            Box::new(move |collection| {
                Ok(Mutation::audited(
                    collection.unpublish(now, user)?,
                    "storefront.collection.unpublished",
                ))
            }),
        )
        .await
    }

    pub async fn add_product(
        &self,
        actor: &AuthenticatedSession,
        collection_id: Uuid,
        product_id: Uuid,
    ) -> Result<StoreCollection, StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let now = self.clock.now_unix();
        self.change_collection(
            tenant_id,
            actor,
            collection_id,
            vec![product_id],
            Box::new(move |collection| {
                collection.add_product(product_id, now)?;
                Ok(Mutation::Saved)
            }),
        )
        .await
    }

    pub async fn remove_product(
        &self,
        actor: &AuthenticatedSession,
        collection_id: Uuid,
        product_id: Uuid,
    ) -> Result<StoreCollection, StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let now = self.clock.now_unix();
        self.change_collection(
            tenant_id,
            actor,
            collection_id,
            Vec::new(),
            Box::new(move |collection| {
                collection.remove_product(product_id, now)?;
                Ok(Mutation::Saved)
            }),
        )
        .await
    }

    pub async fn reorder_products(
        &self,
        actor: &AuthenticatedSession,
        collection_id: Uuid,
        product_ids: Vec<Uuid>,
    ) -> Result<StoreCollection, StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let now = self.clock.now_unix();
        self.change_collection(
            tenant_id,
            actor,
            collection_id,
            Vec::new(),
            Box::new(move |collection| {
                collection.reorder(product_ids, now)?;
                Ok(Mutation::Saved)
            }),
        )
        .await
    }

    pub async fn homepage(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<Homepage, StorefrontApplicationError> {
        let tenant_id = self
            .require(actor, Permission::StorefrontContentRead)
            .await?;
        self.repository
            .homepage(tenant_id)
            .await
            .map_err(map_repository_error)
    }

    /// Cria a seção ao fim do rascunho e devolve a posição gravada.
    pub async fn add_section(
        &self,
        actor: &AuthenticatedSession,
        input: SectionInput,
    ) -> Result<PositionedSection, StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let section = HomepageSection {
            id: Uuid::new_v4(),
            content: SectionContent::new(input).map_err(map_storefront_error)?,
        };
        let added = section.clone();
        let homepage = self
            .change_homepage(
                tenant_id,
                actor,
                references(&section.content),
                Box::new(move |homepage| {
                    homepage.add_section(added)?;
                    Ok(Mutation::Saved)
                }),
            )
            .await?;
        positioned(homepage, section.id)
    }

    pub async fn update_section(
        &self,
        actor: &AuthenticatedSession,
        section_id: Uuid,
        input: SectionInput,
    ) -> Result<PositionedSection, StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let content = SectionContent::new(input).map_err(map_storefront_error)?;
        let homepage = self
            .change_homepage(
                tenant_id,
                actor,
                references(&content),
                Box::new(move |homepage| {
                    homepage.replace_section(section_id, content)?;
                    Ok(Mutation::Saved)
                }),
            )
            .await?;
        positioned(homepage, section_id)
    }

    pub async fn remove_section(
        &self,
        actor: &AuthenticatedSession,
        section_id: Uuid,
    ) -> Result<(), StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        self.change_homepage(
            tenant_id,
            actor,
            HomepageReferences::default(),
            Box::new(move |homepage| {
                homepage.remove_section(section_id)?;
                Ok(Mutation::Saved)
            }),
        )
        .await?;
        Ok(())
    }

    pub async fn reorder_sections(
        &self,
        actor: &AuthenticatedSession,
        section_ids: Vec<Uuid>,
    ) -> Result<Homepage, StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        self.change_homepage(
            tenant_id,
            actor,
            HomepageReferences::default(),
            Box::new(move |homepage| {
                homepage.reorder_sections(&section_ids)?;
                Ok(Mutation::Saved)
            }),
        )
        .await
    }

    pub async fn publish_homepage(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<Homepage, StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let (now, user) = (self.clock.now_unix(), actor.user_id.0);
        self.change_homepage(
            tenant_id,
            actor,
            HomepageReferences::default(),
            Box::new(move |homepage| {
                Ok(Mutation::audited(
                    homepage.publish(now, user, Uuid::new_v4)?,
                    "storefront.homepage.published",
                ))
            }),
        )
        .await
    }

    pub async fn unpublish_homepage(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<Homepage, StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let (now, user) = (self.clock.now_unix(), actor.user_id.0);
        self.change_homepage(
            tenant_id,
            actor,
            HomepageReferences::default(),
            Box::new(move |homepage| {
                Ok(Mutation::audited(
                    homepage.unpublish(now, user)?,
                    "storefront.homepage.unpublished",
                ))
            }),
        )
        .await
    }

    pub async fn settings(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<SettingsView, StorefrontApplicationError> {
        let tenant_id = self
            .require(actor, Permission::StorefrontContentRead)
            .await?;
        let settings = self
            .repository
            .settings(tenant_id)
            .await
            .map_err(map_repository_error)?;
        self.settings_view(tenant_id, settings).await
    }

    pub async fn update_settings(
        &self,
        actor: &AuthenticatedSession,
        input: SettingsInput,
    ) -> Result<SettingsView, StorefrontApplicationError> {
        let tenant_id = self
            .require(actor, Permission::StorefrontSettingsManage)
            .await?;
        let mut wanted =
            StorefrontSettings::new(input.is_open, &input.timezone, input.currency.as_deref())
                .map_err(map_storefront_error)?;
        wanted.updated_at = Some(self.clock.now_unix());
        let settings = self
            .repository
            .change_settings(
                tenant_id,
                actor.user_id,
                Box::new(move |current| {
                    if current.is_open == wanted.is_open && current.timezone == wanted.timezone {
                        return Ok(Mutation::Unchanged);
                    }
                    *current = wanted;
                    Ok(Mutation::Audited("storefront.settings.updated"))
                }),
            )
            .await
            .map_err(map_repository_error)?;
        self.settings_view(tenant_id, settings).await
    }

    async fn settings_view(
        &self,
        tenant_id: TenantId,
        settings: StorefrontSettings,
    ) -> Result<SettingsView, StorefrontApplicationError> {
        let public_slug = self
            .repository
            .public_slug(tenant_id)
            .await
            .map_err(map_repository_error)?;
        Ok(SettingsView {
            settings,
            public_slug,
        })
    }

    pub async fn domains(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<Vec<StoreDomain>, StorefrontApplicationError> {
        let tenant_id = self
            .require(actor, Permission::StorefrontContentRead)
            .await?;
        self.repository
            .domains(tenant_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn register_domain(
        &self,
        actor: &AuthenticatedSession,
        hostname: &str,
    ) -> Result<StoreDomain, StorefrontApplicationError> {
        let tenant_id = self
            .require(actor, Permission::StorefrontSettingsManage)
            .await?;
        let domain = StoreDomain {
            id: Uuid::new_v4(),
            hostname: Hostname::parse(hostname).map_err(map_storefront_error)?,
            status: DomainStatus::Pending,
            created_at: self.clock.now_unix(),
        };
        self.repository
            .register_domain(tenant_id, actor.user_id, &domain)
            .await
            .map_err(map_repository_error)?;
        Ok(domain)
    }

    pub async fn remove_domain(
        &self,
        actor: &AuthenticatedSession,
        domain_id: Uuid,
    ) -> Result<(), StorefrontApplicationError> {
        let tenant_id = self
            .require(actor, Permission::StorefrontSettingsManage)
            .await?;
        self.repository
            .remove_domain(tenant_id, actor.user_id, domain_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn publish_product(
        &self,
        actor: &AuthenticatedSession,
        product_id: Uuid,
    ) -> Result<ProductPublicationState, StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        self.repository
            .publish_product(tenant_id, actor.user_id, product_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn unpublish_product(
        &self,
        actor: &AuthenticatedSession,
        product_id: Uuid,
    ) -> Result<ProductPublicationState, StorefrontApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        self.repository
            .unpublish_product(tenant_id, actor.user_id, product_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn product_publication(
        &self,
        actor: &AuthenticatedSession,
        product_id: Uuid,
    ) -> Result<ProductPublicationState, StorefrontApplicationError> {
        let tenant_id = self
            .require(actor, Permission::StorefrontContentRead)
            .await?;
        self.repository
            .product_publication(tenant_id, product_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_product_publications(
        &self,
        actor: &AuthenticatedSession,
        limit: u32,
        offset: u32,
    ) -> Result<ProductPublicationPage, StorefrontApplicationError> {
        let tenant_id = self
            .require(actor, Permission::StorefrontContentRead)
            .await?;
        if !is_valid_page(limit, offset) {
            return Err(StorefrontApplicationError::Validation);
        }
        self.repository
            .list_product_publications(tenant_id, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    async fn change_collection(
        &self,
        tenant_id: TenantId,
        actor: &AuthenticatedSession,
        collection_id: Uuid,
        required_products: Vec<Uuid>,
        change: CollectionChange,
    ) -> Result<StoreCollection, StorefrontApplicationError> {
        self.repository
            .change_collection(
                tenant_id,
                actor.user_id,
                collection_id,
                required_products,
                change,
            )
            .await
            .map_err(map_repository_error)
    }

    async fn change_homepage(
        &self,
        tenant_id: TenantId,
        actor: &AuthenticatedSession,
        references: HomepageReferences,
        change: HomepageChange,
    ) -> Result<Homepage, StorefrontApplicationError> {
        self.repository
            .change_homepage(tenant_id, actor.user_id, references, change)
            .await
            .map_err(map_repository_error)
    }

    async fn require(
        &self,
        actor: &AuthenticatedSession,
        permission: Permission,
    ) -> Result<TenantId, StorefrontApplicationError> {
        self.identity
            .require_permission(actor, permission)
            .await
            .map_err(map_identity_error)
    }

    async fn require_manage(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, StorefrontApplicationError> {
        self.require(actor, Permission::StorefrontContentManage)
            .await
    }
}

fn references(content: &SectionContent) -> HomepageReferences {
    HomepageReferences {
        collection_id: content.collection_id(),
        product_ids: content.product_ids().to_vec(),
    }
}

/// Seção do rascunho com a posição que ocupa na composição.
#[derive(Clone, Debug)]
pub struct PositionedSection {
    pub position: usize,
    pub section: HomepageSection,
}

fn positioned(
    homepage: Homepage,
    section_id: Uuid,
) -> Result<PositionedSection, StorefrontApplicationError> {
    homepage
        .draft_sections
        .into_iter()
        .enumerate()
        .find(|(_, section)| section.id == section_id)
        .map(|(position, section)| PositionedSection { position, section })
        .ok_or(StorefrontApplicationError::NotFound)
}

/// Maior slug de loja aceito na resolução pública, em bytes.
const MAX_PUBLIC_STORE_SLUG_BYTES: usize = 255;

/// Endereço pelo qual o público chega à loja; nunca um identificador interno de tenant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PublicStoreAddress {
    Slug(String),
    Host(String),
}

/// Resolução pública da loja (ADR-028), usada pelas rotas públicas (ADR-029).
#[derive(Clone)]
pub struct StorefrontResolver {
    repository: Arc<dyn StorefrontRepository>,
}

impl StorefrontResolver {
    pub fn new(repository: Arc<dyn StorefrontRepository>) -> Self {
        Self { repository }
    }

    /// Só domínio verificado ou slug de uma vitrine aberta resolvem; ausente, fechada e
    /// pendente são indistinguíveis.
    pub async fn resolve(
        &self,
        address: PublicStoreAddress,
    ) -> Result<Option<TenantId>, StorefrontApplicationError> {
        let tenant_id = match address {
            PublicStoreAddress::Host(host) => match Hostname::parse(&host) {
                Ok(hostname) => self.repository.tenant_by_verified_domain(&hostname).await,
                Err(_) => return Ok(None),
            },
            PublicStoreAddress::Slug(slug) => {
                let slug = slug.trim().to_ascii_lowercase();
                // Slug que não pode existir (vazio, longo ou com caractere de controle, como o
                // byte nulo que o PostgreSQL recusa) não resolve, em vez de virar erro de banco.
                if slug.is_empty()
                    || slug.len() > MAX_PUBLIC_STORE_SLUG_BYTES
                    || slug.chars().any(char::is_control)
                {
                    return Ok(None);
                }
                self.repository.tenant_by_slug(&slug).await
            }
        }
        .map_err(map_repository_error)?;
        let Some(tenant_id) = tenant_id else {
            return Ok(None);
        };
        let settings = self
            .repository
            .settings(tenant_id)
            .await
            .map_err(map_repository_error)?;
        Ok(settings.is_open.then_some(tenant_id))
    }
}

fn map_identity_error(error: IdentityError) -> StorefrontApplicationError {
    match error {
        IdentityError::Unauthenticated => StorefrontApplicationError::Unauthenticated,
        IdentityError::Forbidden => StorefrontApplicationError::Forbidden,
        IdentityError::Validation => StorefrontApplicationError::Validation,
        IdentityError::Conflict | IdentityError::Unavailable | IdentityError::Internal => {
            StorefrontApplicationError::Storage
        }
    }
}

fn map_storefront_error(error: StorefrontError) -> StorefrontApplicationError {
    match error {
        StorefrontError::Validation => StorefrontApplicationError::Validation,
        StorefrontError::NotFound => StorefrontApplicationError::NotFound,
        rule => StorefrontApplicationError::Rule(rule),
    }
}

fn map_repository_error(error: StorefrontRepositoryError) -> StorefrontApplicationError {
    match error {
        StorefrontRepositoryError::Storage => StorefrontApplicationError::Storage,
        StorefrontRepositoryError::NotFound => StorefrontApplicationError::NotFound,
        StorefrontRepositoryError::SlugTaken => StorefrontApplicationError::SlugTaken,
        StorefrontRepositoryError::DomainTaken => StorefrontApplicationError::DomainTaken,
        StorefrontRepositoryError::CollectionInUse => StorefrontApplicationError::CollectionInUse,
        StorefrontRepositoryError::Rule(rule) => map_storefront_error(rule),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/storefront/application.rs"]
mod tests;
