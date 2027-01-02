//! Leituras públicas do conteúdo (ADR-029): só a versão publicada e vigente, sem autenticação.

use super::{ContentApplicationError, ContentRepository, PublishedBanner, map_repository_error};
use crate::{
    application::Clock,
    content::{
        BannerPlacement, ContentImageId, ContentImageMetadata, PageContent, StoreInformation,
    },
    identity::TenantId,
    media::{PhotoContent, PhotoFormat, PhotoStorage},
};
use async_trait::async_trait;
use std::sync::Arc;
use uuid::Uuid;

/// Máximo de banners devolvidos por posição da homepage.
pub const MAX_PUBLIC_BANNERS_PER_PLACEMENT: usize = 50;
const MAX_PUBLIC_PAGE_LIMIT: u32 = 100;
const MAX_PUBLIC_PAGE_OFFSET: u32 = 10_000;

/// Resolve o endereço público na loja aberta. Loja ausente e fechada são indistinguíveis.
#[async_trait]
pub trait PublicStoreResolution: Send + Sync {
    async fn resolve_store(&self, slug: &str) -> Result<Option<TenantId>, ContentApplicationError>;
}

/// Conteúdo público e o próximo instante em que um agendamento o altera.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicRead<T> {
    pub value: T,
    pub next_change_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublicImage {
    pub id: ContentImageId,
    pub format: PhotoFormat,
}

impl From<ContentImageMetadata> for PublicImage {
    fn from(image: ContentImageMetadata) -> Self {
        Self {
            id: image.id,
            format: image.format,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicPageSummary {
    pub slug: String,
    pub title: String,
    pub seo_title: Option<String>,
    pub seo_description: Option<String>,
    pub show_in_menu: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicPage {
    pub slug: String,
    pub content: PageContent,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicBanner {
    pub id: Uuid,
    pub placement: BannerPlacement,
    pub sort_order: i32,
    pub title: String,
    pub subtitle: Option<String>,
    pub target_url: Option<String>,
    pub image: PublicImage,
}

/// O cabeçalho mostra uma imagem só: a primeira vigente na ordem dos banners (ADR-038).
const fn public_limit(placement: BannerPlacement) -> usize {
    match placement {
        BannerPlacement::StoreHeader => 1,
        BannerPlacement::HomeHero | BannerPlacement::HomeSecondary => {
            MAX_PUBLIC_BANNERS_PER_PLACEMENT
        }
    }
}

fn earliest(current: Option<i64>, candidate: Option<i64>) -> Option<i64> {
    match (current, candidate) {
        (Some(current), Some(candidate)) => Some(current.min(candidate)),
        (current, candidate) => current.or(candidate),
    }
}

/// Filtra os banners vigentes, mantendo a ordem recebida. Os ainda não vigentes entram no
/// cálculo da próxima mudança, para que o cache nunca passe do início deles.
pub fn live_banners(published: Vec<PublishedBanner>, now: i64) -> PublicRead<Vec<PublicBanner>> {
    let mut next_change_at = None;
    let mut value: Vec<PublicBanner> = Vec::new();
    for banner in published {
        next_change_at = earliest(next_change_at, banner.state.next_change_after(now));
        let Some(image) = banner.content.image() else {
            continue;
        };
        let in_placement = value
            .iter()
            .filter(|other| other.placement == banner.placement)
            .count();
        if !banner.state.is_live(now) || in_placement >= public_limit(banner.placement) {
            continue;
        }
        value.push(PublicBanner {
            id: banner.id,
            placement: banner.placement,
            sort_order: banner.sort_order,
            title: banner.content.title().to_owned(),
            subtitle: banner.content.subtitle().map(str::to_owned),
            target_url: banner.content.target_url().map(str::to_owned),
            image: image.into(),
        });
    }
    PublicRead {
        value,
        next_change_at,
    }
}

/// Formato de slug de página e de coleção (`^[a-z0-9-]{1,80}$`, como no banco). Fora dele, o item
/// não existe e não há consulta: um byte nulo, por exemplo, viraria erro do PostgreSQL.
fn is_item_slug(value: &str) -> bool {
    (1..=80).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

#[derive(Clone)]
pub struct PublicContentService {
    resolution: Arc<dyn PublicStoreResolution>,
    repository: Arc<dyn ContentRepository>,
    storage: Arc<dyn PhotoStorage>,
    clock: Arc<dyn Clock>,
}

impl PublicContentService {
    pub fn new(
        resolution: Arc<dyn PublicStoreResolution>,
        repository: Arc<dyn ContentRepository>,
        storage: Arc<dyn PhotoStorage>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            resolution,
            repository,
            storage,
            clock,
        }
    }

    pub fn now(&self) -> i64 {
        self.clock.now_unix()
    }

    pub async fn store_information(
        &self,
        slug: &str,
    ) -> Result<Option<PublicRead<StoreInformation>>, ContentApplicationError> {
        let Some(tenant_id) = self.resolution.resolve_store(slug).await? else {
            return Ok(None);
        };
        let record = self
            .repository
            .store_information(tenant_id)
            .await
            .map_err(map_repository_error)?;
        Ok(record.published.map(|value| PublicRead {
            value,
            next_change_at: None,
        }))
    }

    pub async fn pages(
        &self,
        slug: &str,
        limit: u32,
        offset: u32,
    ) -> Result<Option<PublicRead<Vec<PublicPageSummary>>>, ContentApplicationError> {
        if !(1..=MAX_PUBLIC_PAGE_LIMIT).contains(&limit) || offset > MAX_PUBLIC_PAGE_OFFSET {
            return Err(ContentApplicationError::Validation);
        }
        let Some(tenant_id) = self.resolution.resolve_store(slug).await? else {
            return Ok(None);
        };
        let pages = self
            .repository
            .published_pages(tenant_id)
            .await
            .map_err(map_repository_error)?;
        let now = self.now();
        let next_change_at = pages.iter().fold(None, |next, page| {
            earliest(next, page.state.next_change_after(now))
        });
        let value = pages
            .into_iter()
            .filter(|page| page.state.is_live(now))
            .skip(offset as usize)
            .take(limit as usize)
            .map(|page| PublicPageSummary {
                slug: page.slug,
                title: page.title,
                seo_title: page.seo_title,
                seo_description: page.seo_description,
                show_in_menu: page.show_in_menu,
            })
            .collect();
        Ok(Some(PublicRead {
            value,
            next_change_at,
        }))
    }

    pub async fn page(
        &self,
        slug: &str,
        page_slug: &str,
    ) -> Result<Option<PublicRead<PublicPage>>, ContentApplicationError> {
        if !is_item_slug(page_slug) {
            return Ok(None);
        }
        let Some(tenant_id) = self.resolution.resolve_store(slug).await? else {
            return Ok(None);
        };
        let page = self
            .repository
            .published_page(tenant_id, page_slug)
            .await
            .map_err(map_repository_error)?;
        let now = self.now();
        Ok(page
            .filter(|page| page.state.is_live(now))
            .map(|page| PublicRead {
                next_change_at: page.state.next_change_after(now),
                value: PublicPage {
                    slug: page.slug,
                    content: page.content,
                },
            }))
    }

    /// Sem filtro, só as posições da homepage; a imagem do cabeçalho exige pedir a posição dela.
    pub async fn banners(
        &self,
        slug: &str,
        placement: Option<BannerPlacement>,
    ) -> Result<Option<PublicRead<Vec<PublicBanner>>>, ContentApplicationError> {
        let Some(tenant_id) = self.resolution.resolve_store(slug).await? else {
            return Ok(None);
        };
        let mut published = self
            .repository
            .published_banners(tenant_id, placement)
            .await
            .map_err(map_repository_error)?;
        if placement.is_none() {
            published.retain(|banner| banner.placement.is_on_homepage());
        }
        Ok(Some(live_banners(published, self.now())))
    }

    /// Só a imagem de um banner publicado e vigente ou do logo publicado é servida.
    pub async fn image(
        &self,
        slug: &str,
        image_id: ContentImageId,
    ) -> Result<Option<PhotoContent>, ContentApplicationError> {
        let Some(tenant_id) = self.resolution.resolve_store(slug).await? else {
            return Ok(None);
        };
        if !self.is_public_image(tenant_id, image_id).await? {
            return Ok(None);
        }
        let Some(object) = self
            .repository
            .image_object(tenant_id, image_id)
            .await
            .map_err(map_repository_error)?
        else {
            return Ok(None);
        };
        let bytes = self
            .storage
            .get_photo(&object.storage_key)
            .await
            .map_err(|_| ContentApplicationError::Storage)?;
        Ok(Some(PhotoContent {
            format: object.format,
            bytes,
        }))
    }

    async fn is_public_image(
        &self,
        tenant_id: TenantId,
        image_id: ContentImageId,
    ) -> Result<bool, ContentApplicationError> {
        let references = self
            .repository
            .published_image_references(tenant_id, image_id)
            .await
            .map_err(map_repository_error)?;
        let now = self.now();
        Ok(references.is_published_logo
            || references
                .banner_states
                .iter()
                .any(|state| state.is_live(now)))
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/content/application/public.rs"]
mod tests;
