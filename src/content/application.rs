use super::{
    Banner, BannerContent, BannerPlacement, ContentError, ContentImageId, ContentImageMetadata,
    ContentPage, PageContent, PublicationState, PublicationStatus, StoreInformation,
    StoreInformationInput, StoreInformationRecord, Transition,
};
use crate::{
    application::{Clock, is_valid_page},
    identity::{
        Permission, TenantId, UserId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
    media::{PhotoContent, PhotoError, PhotoStorage, StoredPhoto, validate_photo},
};
use async_trait::async_trait;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

mod public;
pub use public::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ContentApplicationError {
    #[error("content input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("storefront content permission is required")]
    Forbidden,
    #[error("content was not found")]
    NotFound,
    #[error("page slug is already in use")]
    SlugTaken,
    #[error("content rule was violated: {0}")]
    Rule(ContentError),
    #[error("content storage is unavailable")]
    Storage,
    #[error("the image is invalid")]
    Image(PhotoError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ContentRepositoryError {
    #[error("content repository operation failed")]
    Storage,
    #[error("content was not found")]
    NotFound,
    #[error("page slug is already in use")]
    SlugTaken,
    #[error(transparent)]
    Rule(#[from] ContentError),
}

/// O que o repositório deve fazer depois de aplicar uma mudança sobre o item bloqueado.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mutation {
    /// Nada mudou: nada é gravado.
    Unchanged,
    /// Gravar sem evento de auditoria (edição de rascunho).
    Saved,
    /// Gravar e registrar o evento na mesma transação.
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

pub type StoreInformationChange =
    Box<dyn FnOnce(&mut StoreInformationRecord) -> Result<Mutation, ContentError> + Send>;
pub type PageChange = Box<dyn FnOnce(&mut ContentPage) -> Result<Mutation, ContentError> + Send>;
pub type PageGuard = Box<dyn FnOnce(&ContentPage) -> Result<(), ContentError> + Send>;
pub type BannerChange = Box<dyn FnOnce(&mut Banner) -> Result<Mutation, ContentError> + Send>;
pub type BannerGuard = Box<dyn FnOnce(&Banner) -> Result<(), ContentError> + Send>;

/// Imagem já enviada ao storage, cujo registro é gravado na mesma transação que a referencia.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewContentImage {
    pub metadata: ContentImageMetadata,
    pub storage_key: String,
}

/// Resultado de uma mudança que pode deixar imagens sem referência. Os registros já foram
/// removidos; os objetos devem ser apagados do storage depois do commit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Changed<T> {
    pub item: T,
    pub orphaned_keys: Vec<String>,
}

/// Página com versão publicada, sem o corpo, e o estado que decide a vigência.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublishedPageSummary {
    pub slug: String,
    pub title: String,
    pub seo_title: Option<String>,
    pub seo_description: Option<String>,
    pub show_in_menu: bool,
    pub state: PublicationState,
}

/// Versão publicada de uma página.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublishedPage {
    pub slug: String,
    pub content: PageContent,
    pub state: PublicationState,
}

/// Onde uma imagem aparece em versões publicadas: o estado de cada banner publicado que a usa
/// e se é o logo publicado da loja.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublishedImageReferences {
    pub banner_states: Vec<PublicationState>,
    pub is_published_logo: bool,
}

/// Versão publicada de um banner.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublishedBanner {
    pub id: Uuid,
    pub placement: BannerPlacement,
    pub sort_order: i32,
    pub content: BannerContent,
    pub state: PublicationState,
}

/// Porta de persistência. Os métodos `change_*` e `delete_*` bloqueiam o item, aplicam a regra
/// recebida e gravam o resultado e a auditoria na mesma transação.
#[async_trait]
pub trait ContentRepository: Send + Sync {
    async fn store_information(
        &self,
        tenant_id: TenantId,
    ) -> Result<StoreInformationRecord, ContentRepositoryError>;

    async fn change_store_information(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        new_image: Option<NewContentImage>,
        change: StoreInformationChange,
    ) -> Result<Changed<StoreInformationRecord>, ContentRepositoryError>;

    async fn image_object(
        &self,
        tenant_id: TenantId,
        image_id: ContentImageId,
    ) -> Result<Option<StoredPhoto>, ContentRepositoryError>;

    /// Páginas com versão publicada (inclusive agendadas fora da janela), por título e ID.
    async fn published_pages(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<PublishedPageSummary>, ContentRepositoryError>;

    async fn published_page(
        &self,
        tenant_id: TenantId,
        slug: &str,
    ) -> Result<Option<PublishedPage>, ContentRepositoryError>;

    /// Versões publicadas que referenciam a imagem, sem carregar os demais banners.
    async fn published_image_references(
        &self,
        tenant_id: TenantId,
        image_id: ContentImageId,
    ) -> Result<PublishedImageReferences, ContentRepositoryError>;

    /// Banners com versão publicada (inclusive agendados fora da janela), em ordem de exibição.
    async fn published_banners(
        &self,
        tenant_id: TenantId,
        placement: Option<BannerPlacement>,
    ) -> Result<Vec<PublishedBanner>, ContentRepositoryError>;

    async fn list_pages(
        &self,
        tenant_id: TenantId,
        status: Option<PublicationStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<ContentPage>, ContentRepositoryError>;

    async fn get_page(
        &self,
        tenant_id: TenantId,
        page_id: Uuid,
    ) -> Result<ContentPage, ContentRepositoryError>;

    async fn create_page(
        &self,
        tenant_id: TenantId,
        page: &ContentPage,
    ) -> Result<(), ContentRepositoryError>;

    async fn change_page(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        page_id: Uuid,
        change: PageChange,
    ) -> Result<ContentPage, ContentRepositoryError>;

    async fn delete_page(
        &self,
        tenant_id: TenantId,
        page_id: Uuid,
        guard: PageGuard,
    ) -> Result<(), ContentRepositoryError>;

    async fn list_banners(
        &self,
        tenant_id: TenantId,
        status: Option<PublicationStatus>,
        placement: Option<BannerPlacement>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Banner>, ContentRepositoryError>;

    async fn get_banner(
        &self,
        tenant_id: TenantId,
        banner_id: Uuid,
    ) -> Result<Banner, ContentRepositoryError>;

    async fn create_banner(
        &self,
        tenant_id: TenantId,
        banner: &Banner,
    ) -> Result<(), ContentRepositoryError>;

    async fn change_banner(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        banner_id: Uuid,
        new_image: Option<NewContentImage>,
        change: BannerChange,
    ) -> Result<Changed<Banner>, ContentRepositoryError>;

    /// Devolve as chaves das imagens que o banner excluído deixou sem referência.
    async fn delete_banner(
        &self,
        tenant_id: TenantId,
        banner_id: Uuid,
        guard: BannerGuard,
    ) -> Result<Vec<String>, ContentRepositoryError>;
}

#[derive(Clone, Debug)]
pub struct PageInput {
    pub slug: String,
    pub title: String,
    pub body: String,
    pub seo_title: Option<String>,
    pub seo_description: Option<String>,
    /// Ausente mantém a escolha atual; em página nova, fora do menu.
    pub show_in_menu: Option<bool>,
}

impl PageInput {
    fn content(&self) -> Result<PageContent, ContentApplicationError> {
        PageContent::new(
            &self.title,
            &self.body,
            self.seo_title.clone(),
            self.seo_description.clone(),
        )
        .map_err(map_content_error)
    }
}

#[derive(Clone, Debug)]
pub struct BannerInput {
    pub placement: BannerPlacement,
    pub sort_order: i32,
    pub title: String,
    pub subtitle: Option<String>,
    pub target_url: Option<String>,
}

impl BannerInput {
    fn content(&self) -> Result<BannerContent, ContentApplicationError> {
        BannerContent::new(&self.title, self.subtitle.clone(), self.target_url.clone())
            .map_err(map_content_error)
    }
}

#[derive(Clone)]
pub struct ContentService {
    identity: IdentityService,
    repository: Arc<dyn ContentRepository>,
    storage: Arc<dyn PhotoStorage>,
    clock: Arc<dyn Clock>,
}

impl ContentService {
    pub fn new(
        identity: IdentityService,
        repository: Arc<dyn ContentRepository>,
        storage: Arc<dyn PhotoStorage>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            identity,
            repository,
            storage,
            clock,
        }
    }

    /// Instante usado para calcular a vigência nas respostas.
    pub fn now(&self) -> i64 {
        self.clock.now_unix()
    }

    pub async fn store_information(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<StoreInformationRecord, ContentApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        self.repository
            .store_information(tenant_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn save_store_information(
        &self,
        actor: &AuthenticatedSession,
        input: StoreInformationInput,
    ) -> Result<StoreInformationRecord, ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let draft = StoreInformation::new(input).map_err(map_content_error)?;
        self.change_store_information(
            tenant_id,
            actor,
            None,
            Box::new(move |record| {
                record.save_draft(draft);
                Ok(Mutation::Saved)
            }),
        )
        .await
    }

    pub async fn publish_store_information(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<StoreInformationRecord, ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let (now, user) = (self.now(), actor.user_id.0);
        self.change_store_information(
            tenant_id,
            actor,
            None,
            Box::new(move |record| {
                Ok(Mutation::audited(
                    record.publish(now, user)?,
                    "content.store_information.published",
                ))
            }),
        )
        .await
    }

    pub async fn list_pages(
        &self,
        actor: &AuthenticatedSession,
        status: Option<PublicationStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<ContentPage>, ContentApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        if !is_valid_page(limit, offset) {
            return Err(ContentApplicationError::Validation);
        }
        self.repository
            .list_pages(tenant_id, status, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_page(
        &self,
        actor: &AuthenticatedSession,
        page_id: Uuid,
    ) -> Result<ContentPage, ContentApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        self.repository
            .get_page(tenant_id, page_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn create_page(
        &self,
        actor: &AuthenticatedSession,
        input: PageInput,
    ) -> Result<ContentPage, ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let page = ContentPage::new(
            Uuid::new_v4(),
            &input.slug,
            input
                .content()?
                .in_menu(input.show_in_menu.unwrap_or(false)),
            self.now(),
        )
        .map_err(map_content_error)?;
        self.repository
            .create_page(tenant_id, &page)
            .await
            .map_err(map_repository_error)?;
        Ok(page)
    }

    pub async fn update_page(
        &self,
        actor: &AuthenticatedSession,
        page_id: Uuid,
        input: PageInput,
    ) -> Result<ContentPage, ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let content = input.content()?;
        let now = self.now();
        self.change_page(
            tenant_id,
            actor,
            page_id,
            Box::new(move |page| {
                let in_menu = input
                    .show_in_menu
                    .unwrap_or_else(|| page.draft().show_in_menu());
                page.edit(&input.slug, content.in_menu(in_menu), now)?;
                Ok(Mutation::Saved)
            }),
        )
        .await
    }

    pub async fn delete_page(
        &self,
        actor: &AuthenticatedSession,
        page_id: Uuid,
    ) -> Result<(), ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        self.repository
            .delete_page(tenant_id, page_id, Box::new(ContentPage::ensure_deletable))
            .await
            .map_err(map_repository_error)
    }

    pub async fn publish_page(
        &self,
        actor: &AuthenticatedSession,
        page_id: Uuid,
    ) -> Result<ContentPage, ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let (now, user) = (self.now(), actor.user_id.0);
        self.change_page(
            tenant_id,
            actor,
            page_id,
            Box::new(move |page| {
                Ok(Mutation::audited(
                    page.publish(now, user)?,
                    "content.page.published",
                ))
            }),
        )
        .await
    }

    pub async fn schedule_page(
        &self,
        actor: &AuthenticatedSession,
        page_id: Uuid,
        starts_at: i64,
        ends_at: Option<i64>,
    ) -> Result<ContentPage, ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let (now, user) = (self.now(), actor.user_id.0);
        self.change_page(
            tenant_id,
            actor,
            page_id,
            Box::new(move |page| {
                Ok(Mutation::audited(
                    page.schedule(starts_at, ends_at, now, user)?,
                    "content.page.scheduled",
                ))
            }),
        )
        .await
    }

    pub async fn unpublish_page(
        &self,
        actor: &AuthenticatedSession,
        page_id: Uuid,
    ) -> Result<ContentPage, ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let (now, user) = (self.now(), actor.user_id.0);
        self.change_page(
            tenant_id,
            actor,
            page_id,
            Box::new(move |page| {
                Ok(Mutation::audited(
                    page.unpublish(now, user)?,
                    "content.page.unpublished",
                ))
            }),
        )
        .await
    }

    pub async fn list_banners(
        &self,
        actor: &AuthenticatedSession,
        status: Option<PublicationStatus>,
        placement: Option<BannerPlacement>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Banner>, ContentApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        if !is_valid_page(limit, offset) {
            return Err(ContentApplicationError::Validation);
        }
        self.repository
            .list_banners(tenant_id, status, placement, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_banner(
        &self,
        actor: &AuthenticatedSession,
        banner_id: Uuid,
    ) -> Result<Banner, ContentApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        self.repository
            .get_banner(tenant_id, banner_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn create_banner(
        &self,
        actor: &AuthenticatedSession,
        input: BannerInput,
    ) -> Result<Banner, ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let banner = Banner::new(
            Uuid::new_v4(),
            input.placement,
            input.sort_order,
            input.content()?,
            self.now(),
        )
        .map_err(map_content_error)?;
        self.repository
            .create_banner(tenant_id, &banner)
            .await
            .map_err(map_repository_error)?;
        Ok(banner)
    }

    pub async fn update_banner(
        &self,
        actor: &AuthenticatedSession,
        banner_id: Uuid,
        input: BannerInput,
    ) -> Result<Banner, ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let content = input.content()?;
        let now = self.now();
        self.change_banner(
            tenant_id,
            actor,
            banner_id,
            Box::new(move |banner| {
                banner.edit(input.placement, input.sort_order, content, now)?;
                Ok(Mutation::Saved)
            }),
        )
        .await
    }

    pub async fn delete_banner(
        &self,
        actor: &AuthenticatedSession,
        banner_id: Uuid,
    ) -> Result<(), ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let orphaned = self
            .repository
            .delete_banner(tenant_id, banner_id, Box::new(Banner::ensure_deletable))
            .await
            .map_err(map_repository_error)?;
        self.remove_objects(&orphaned).await;
        Ok(())
    }

    pub async fn publish_banner(
        &self,
        actor: &AuthenticatedSession,
        banner_id: Uuid,
    ) -> Result<Banner, ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let (now, user) = (self.now(), actor.user_id.0);
        self.change_banner(
            tenant_id,
            actor,
            banner_id,
            Box::new(move |banner| {
                Ok(Mutation::audited(
                    banner.publish(now, user)?,
                    "content.banner.published",
                ))
            }),
        )
        .await
    }

    pub async fn schedule_banner(
        &self,
        actor: &AuthenticatedSession,
        banner_id: Uuid,
        starts_at: i64,
        ends_at: Option<i64>,
    ) -> Result<Banner, ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let (now, user) = (self.now(), actor.user_id.0);
        self.change_banner(
            tenant_id,
            actor,
            banner_id,
            Box::new(move |banner| {
                Ok(Mutation::audited(
                    banner.schedule(starts_at, ends_at, now, user)?,
                    "content.banner.scheduled",
                ))
            }),
        )
        .await
    }

    pub async fn unpublish_banner(
        &self,
        actor: &AuthenticatedSession,
        banner_id: Uuid,
    ) -> Result<Banner, ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let (now, user) = (self.now(), actor.user_id.0);
        self.change_banner(
            tenant_id,
            actor,
            banner_id,
            Box::new(move |banner| {
                Ok(Mutation::audited(
                    banner.unpublish(now, user)?,
                    "content.banner.unpublished",
                ))
            }),
        )
        .await
    }

    async fn change_page(
        &self,
        tenant_id: TenantId,
        actor: &AuthenticatedSession,
        page_id: Uuid,
        change: PageChange,
    ) -> Result<ContentPage, ContentApplicationError> {
        self.repository
            .change_page(tenant_id, actor.user_id, page_id, change)
            .await
            .map_err(map_repository_error)
    }

    async fn change_banner(
        &self,
        tenant_id: TenantId,
        actor: &AuthenticatedSession,
        banner_id: Uuid,
        change: BannerChange,
    ) -> Result<Banner, ContentApplicationError> {
        let changed = self
            .repository
            .change_banner(tenant_id, actor.user_id, banner_id, None, change)
            .await
            .map_err(map_repository_error)?;
        self.remove_objects(&changed.orphaned_keys).await;
        Ok(changed.item)
    }

    async fn change_store_information(
        &self,
        tenant_id: TenantId,
        actor: &AuthenticatedSession,
        new_image: Option<NewContentImage>,
        change: StoreInformationChange,
    ) -> Result<StoreInformationRecord, ContentApplicationError> {
        let changed = self
            .repository
            .change_store_information(tenant_id, actor.user_id, new_image, change)
            .await
            .map_err(map_repository_error)?;
        self.remove_objects(&changed.orphaned_keys).await;
        Ok(changed.item)
    }

    /// Envia a imagem e a grava no rascunho do banner, substituindo a anterior.
    pub async fn set_banner_image(
        &self,
        actor: &AuthenticatedSession,
        banner_id: Uuid,
        bytes: Vec<u8>,
    ) -> Result<ContentImageMetadata, ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let (metadata, content_type) = self.new_image_metadata(&bytes)?;
        // Confere o banner antes de enviar ao storage; a transação confere de novo.
        self.repository
            .get_banner(tenant_id, banner_id)
            .await
            .map_err(map_repository_error)?;
        let new_image = self
            .upload(tenant_id, metadata, content_type, bytes)
            .await?;
        let storage_key = new_image.storage_key.clone();
        let now = self.now();
        let result = self
            .repository
            .change_banner(
                tenant_id,
                actor.user_id,
                banner_id,
                Some(new_image),
                Box::new(move |banner| {
                    banner.set_image(Some(metadata), now);
                    Ok(Mutation::Saved)
                }),
            )
            .await;
        match result {
            Ok(changed) => {
                self.remove_objects(&changed.orphaned_keys).await;
                Ok(metadata)
            }
            Err(error) => {
                self.settle_failed_write(tenant_id, metadata.id, &storage_key, error)
                    .await?;
                Ok(metadata)
            }
        }
    }

    /// Conteúdo da imagem do rascunho do banner; `NotFound` se ele não tiver imagem.
    pub async fn banner_image_content(
        &self,
        actor: &AuthenticatedSession,
        banner_id: Uuid,
    ) -> Result<PhotoContent, ContentApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        let banner = self
            .repository
            .get_banner(tenant_id, banner_id)
            .await
            .map_err(map_repository_error)?;
        self.image_content(tenant_id, banner.draft().image()).await
    }

    pub async fn delete_banner_image(
        &self,
        actor: &AuthenticatedSession,
        banner_id: Uuid,
    ) -> Result<(), ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let now = self.now();
        self.change_banner(
            tenant_id,
            actor,
            banner_id,
            Box::new(move |banner| {
                if !banner.has_image() {
                    return Err(ContentError::ImageMissing);
                }
                banner.set_image(None, now);
                Ok(Mutation::Saved)
            }),
        )
        .await?;
        Ok(())
    }

    /// Envia o logo e o grava no rascunho das informações, que precisa existir.
    pub async fn set_store_logo(
        &self,
        actor: &AuthenticatedSession,
        bytes: Vec<u8>,
    ) -> Result<ContentImageMetadata, ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let (metadata, content_type) = self.new_image_metadata(&bytes)?;
        let record = self
            .repository
            .store_information(tenant_id)
            .await
            .map_err(map_repository_error)?;
        if record.draft.is_none() {
            return Err(ContentApplicationError::Rule(ContentError::DraftMissing));
        }
        let new_image = self
            .upload(tenant_id, metadata, content_type, bytes)
            .await?;
        let storage_key = new_image.storage_key.clone();
        let result = self
            .repository
            .change_store_information(
                tenant_id,
                actor.user_id,
                Some(new_image),
                Box::new(move |record| {
                    record.set_logo(Some(metadata))?;
                    Ok(Mutation::Saved)
                }),
            )
            .await;
        match result {
            Ok(changed) => {
                self.remove_objects(&changed.orphaned_keys).await;
                Ok(metadata)
            }
            Err(error) => {
                self.settle_failed_write(tenant_id, metadata.id, &storage_key, error)
                    .await?;
                Ok(metadata)
            }
        }
    }

    pub async fn store_logo_content(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<PhotoContent, ContentApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        let record = self
            .repository
            .store_information(tenant_id)
            .await
            .map_err(map_repository_error)?;
        let logo = record.draft.as_ref().and_then(StoreInformation::logo);
        self.image_content(tenant_id, logo).await
    }

    pub async fn delete_store_logo(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<(), ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        // Sem rascunho não há logo a remover.
        let record = self
            .repository
            .store_information(tenant_id)
            .await
            .map_err(map_repository_error)?;
        if record.draft.is_none() {
            return Err(ContentApplicationError::NotFound);
        }
        self.change_store_information(
            tenant_id,
            actor,
            None,
            Box::new(|record| {
                record.set_logo(None)?;
                Ok(Mutation::Saved)
            }),
        )
        .await?;
        Ok(())
    }

    /// Valida o arquivo antes de qualquer chamada ao storage.
    fn new_image_metadata(
        &self,
        bytes: &[u8],
    ) -> Result<(ContentImageMetadata, &'static str), ContentApplicationError> {
        let format = validate_photo(bytes).map_err(ContentApplicationError::Image)?;
        let size_bytes = u32::try_from(bytes.len())
            .map_err(|_| ContentApplicationError::Image(PhotoError::TooLarge))?;
        let metadata = ContentImageMetadata {
            id: ContentImageId(Uuid::new_v4()),
            format,
            size_bytes,
            uploaded_at: self.now(),
        };
        Ok((metadata, format.content_type()))
    }

    /// Envia o objeto fora de qualquer transação, com chave nova a cada envio.
    async fn upload(
        &self,
        tenant_id: TenantId,
        metadata: ContentImageMetadata,
        content_type: &'static str,
        bytes: Vec<u8>,
    ) -> Result<NewContentImage, ContentApplicationError> {
        let storage_key = format!("tenants/{}/content/images/{}", tenant_id.0, metadata.id.0);
        self.storage
            .put_photo(&storage_key, content_type, bytes)
            .await
            .map_err(|_| ContentApplicationError::Storage)?;
        Ok(NewContentImage {
            metadata,
            storage_key,
        })
    }

    async fn image_content(
        &self,
        tenant_id: TenantId,
        image: Option<ContentImageMetadata>,
    ) -> Result<PhotoContent, ContentApplicationError> {
        let image = image.ok_or(ContentApplicationError::NotFound)?;
        let object = self
            .repository
            .image_object(tenant_id, image.id)
            .await
            .map_err(map_repository_error)?
            .ok_or(ContentApplicationError::NotFound)?;
        let bytes = self
            .storage
            .get_photo(&object.storage_key)
            .await
            .map_err(|_| ContentApplicationError::Storage)?;
        Ok(PhotoContent {
            format: object.format,
            bytes,
        })
    }

    /// Apaga objetos que nenhum registro referencia mais. A falha não desfaz a operação: o
    /// objeto fica órfão no bucket, sem aparecer na API.
    /// Decide o destino do objeto enviado quando a gravação da referência falhou. Um erro no
    /// commit é ambíguo: o banco pode ter efetivado a transação. Se a imagem está gravada, a
    /// operação teve sucesso e o objeto fica; se não está, o objeto é apagado; se não dá para
    /// saber, o objeto fica (órfão no pior caso, nunca uma referência quebrada).
    async fn settle_failed_write(
        &self,
        tenant_id: TenantId,
        image_id: ContentImageId,
        storage_key: &str,
        error: ContentRepositoryError,
    ) -> Result<(), ContentApplicationError> {
        match self.repository.image_object(tenant_id, image_id).await {
            Ok(Some(_)) => {
                tracing::warn!(
                    "content image write reported an error after commit; previous objects may stay orphaned"
                );
                Ok(())
            }
            Ok(None) => {
                self.remove_objects(&[storage_key.to_owned()]).await;
                Err(map_repository_error(error))
            }
            Err(_) => {
                tracing::warn!(
                    storage_key,
                    "content image write outcome is unknown; the uploaded object is kept"
                );
                Err(map_repository_error(error))
            }
        }
    }

    async fn remove_objects(&self, storage_keys: &[String]) {
        for storage_key in storage_keys {
            if self.storage.delete_photo(storage_key).await.is_err() {
                tracing::warn!(
                    storage_key,
                    "content image object could not be removed from storage"
                );
            }
        }
    }

    async fn require_read(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, ContentApplicationError> {
        self.identity
            .require_permission(actor, Permission::StorefrontContentRead)
            .await
            .map_err(map_identity_error)
    }

    async fn require_manage(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, ContentApplicationError> {
        self.identity
            .require_permission(actor, Permission::StorefrontContentManage)
            .await
            .map_err(map_identity_error)
    }
}

fn map_identity_error(error: IdentityError) -> ContentApplicationError {
    match error {
        IdentityError::Unauthenticated => ContentApplicationError::Unauthenticated,
        IdentityError::Forbidden => ContentApplicationError::Forbidden,
        IdentityError::Validation => ContentApplicationError::Validation,
        IdentityError::Conflict | IdentityError::Unavailable | IdentityError::Internal => {
            ContentApplicationError::Storage
        }
    }
}

fn map_content_error(error: ContentError) -> ContentApplicationError {
    match error {
        ContentError::Validation => ContentApplicationError::Validation,
        ContentError::ImageMissing => ContentApplicationError::NotFound,
        rule => ContentApplicationError::Rule(rule),
    }
}

fn map_repository_error(error: ContentRepositoryError) -> ContentApplicationError {
    match error {
        ContentRepositoryError::Storage => ContentApplicationError::Storage,
        ContentRepositoryError::NotFound => ContentApplicationError::NotFound,
        ContentRepositoryError::SlugTaken => ContentApplicationError::SlugTaken,
        ContentRepositoryError::Rule(rule) => map_content_error(rule),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/content/application.rs"]
mod tests;
