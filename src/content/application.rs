use super::{
    Banner, BannerContent, BannerPlacement, ContentError, ContentPage, PageContent,
    PublicationStatus, StoreInformation, StoreInformationInput, StoreInformationRecord, Transition,
};
use crate::{
    application::{Clock, is_valid_page},
    identity::{
        Permission, TenantId, UserId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
};
use async_trait::async_trait;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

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
        change: StoreInformationChange,
    ) -> Result<StoreInformationRecord, ContentRepositoryError>;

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
        change: BannerChange,
    ) -> Result<Banner, ContentRepositoryError>;

    async fn delete_banner(
        &self,
        tenant_id: TenantId,
        banner_id: Uuid,
        guard: BannerGuard,
    ) -> Result<(), ContentRepositoryError>;
}

#[derive(Clone, Debug)]
pub struct PageInput {
    pub slug: String,
    pub title: String,
    pub body: String,
    pub seo_title: Option<String>,
    pub seo_description: Option<String>,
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
    clock: Arc<dyn Clock>,
}

impl ContentService {
    pub fn new(
        identity: IdentityService,
        repository: Arc<dyn ContentRepository>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            identity,
            repository,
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
        self.repository
            .change_store_information(
                tenant_id,
                actor.user_id,
                Box::new(move |record| {
                    record.save_draft(draft);
                    Ok(Mutation::Saved)
                }),
            )
            .await
            .map_err(map_repository_error)
    }

    pub async fn publish_store_information(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<StoreInformationRecord, ContentApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let (now, user) = (self.now(), actor.user_id.0);
        self.repository
            .change_store_information(
                tenant_id,
                actor.user_id,
                Box::new(move |record| {
                    Ok(Mutation::audited(
                        record.publish(now, user)?,
                        "content.store_information.published",
                    ))
                }),
            )
            .await
            .map_err(map_repository_error)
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
        let page = ContentPage::new(Uuid::new_v4(), &input.slug, input.content()?, self.now())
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
                page.edit(&input.slug, content, now)?;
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
        self.repository
            .delete_banner(tenant_id, banner_id, Box::new(Banner::ensure_deletable))
            .await
            .map_err(map_repository_error)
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
        self.repository
            .change_banner(tenant_id, actor.user_id, banner_id, change)
            .await
            .map_err(map_repository_error)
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
