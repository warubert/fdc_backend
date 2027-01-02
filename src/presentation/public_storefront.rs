//! API pública da vitrine (ADR-029): sem autenticação; a loja vem só do slug. Erros saem com
//! `Cache-Control: no-store`, aplicado pelos cabeçalhos de segurança.

use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    content::{
        BannerPlacement, ContentImageId, StoreInformation,
        application::{ContentApplicationError, PublicBanner, PublicImage, PublicPageSummary},
        public_max_age,
    },
    presentation::api_error::ApiError,
    storefront::application::{
        PublicCollection, PublicProductItem, PublicSection, StorefrontApplicationError,
    },
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::header,
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

mod catalog;

use catalog::{ProductItemView, item_view};

const IMAGE_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/public/stores/{store_slug}/store-information",
            get(store_information),
        )
        .route("/api/v1/public/stores/{store_slug}/pages", get(pages))
        .route(
            "/api/v1/public/stores/{store_slug}/pages/{page_slug}",
            get(page),
        )
        .route("/api/v1/public/stores/{store_slug}/banners", get(banners))
        .route("/api/v1/public/stores/{store_slug}/homepage", get(homepage))
        .route(
            "/api/v1/public/stores/{store_slug}/collections/{collection_slug}",
            get(collection),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/images/{image_id}",
            get(image),
        )
        .merge(catalog::router())
}

#[derive(Serialize)]
struct Items<T> {
    items: Vec<T>,
}

#[derive(Serialize)]
struct Seo {
    title: Option<String>,
    description: Option<String>,
}

#[derive(Serialize)]
struct Image {
    id: Uuid,
    content_type: &'static str,
    url: String,
}

/// O slug já resolveu uma loja; normalizado como no resolvedor para compor a URL.
fn image_view(store_slug: &str, image: PublicImage) -> Image {
    Image {
        id: image.id.0,
        content_type: image.format.content_type(),
        url: format!(
            "/api/v1/public/stores/{}/images/{}",
            store_slug.trim().to_ascii_lowercase(),
            image.id.0
        ),
    }
}

#[derive(Serialize)]
struct Address {
    street: Option<String>,
    number: Option<String>,
    complement: Option<String>,
    district: Option<String>,
    city: Option<String>,
    state: Option<String>,
    postal_code: Option<String>,
}

#[derive(Serialize)]
struct SocialLinks {
    instagram_url: Option<String>,
    facebook_url: Option<String>,
    tiktok_url: Option<String>,
    whatsapp_url: Option<String>,
    youtube_url: Option<String>,
}

#[derive(Serialize)]
struct AnnouncementView {
    text: String,
    target_url: Option<String>,
}

#[derive(Serialize)]
struct StoreInformationView {
    display_name: String,
    description: Option<String>,
    legal_name: Option<String>,
    cnpj: Option<String>,
    contact_email: Option<String>,
    contact_phone: Option<String>,
    address: Option<Address>,
    social_links: SocialLinks,
    seo: Seo,
    announcement: Option<AnnouncementView>,
    logo: Option<Image>,
}

fn information_view(store_slug: &str, value: &StoreInformation) -> StoreInformationView {
    let links = value.social_links().clone();
    StoreInformationView {
        display_name: value.display_name().to_owned(),
        description: value.description().map(str::to_owned),
        legal_name: value.legal_name().map(str::to_owned),
        cnpj: value.cnpj().map(str::to_owned),
        contact_email: value.contact_email().map(str::to_owned),
        contact_phone: value.contact_phone().map(str::to_owned),
        address: value.address().cloned().map(|address| Address {
            street: address.street,
            number: address.number,
            complement: address.complement,
            district: address.district,
            city: address.city,
            state: address.state,
            postal_code: address.postal_code,
        }),
        social_links: SocialLinks {
            instagram_url: links.instagram_url,
            facebook_url: links.facebook_url,
            tiktok_url: links.tiktok_url,
            whatsapp_url: links.whatsapp_url,
            youtube_url: links.youtube_url,
        },
        seo: Seo {
            title: value.seo_title().map(str::to_owned),
            description: value.seo_description().map(str::to_owned),
        },
        announcement: value.announcement().map(|value| AnnouncementView {
            text: value.text().to_owned(),
            target_url: value.target_url().map(str::to_owned),
        }),
        logo: value.logo().map(|logo| image_view(store_slug, logo.into())),
    }
}

#[derive(Serialize)]
struct PageSummaryView {
    slug: String,
    title: String,
    seo: Seo,
    show_in_menu: bool,
}

impl From<PublicPageSummary> for PageSummaryView {
    fn from(page: PublicPageSummary) -> Self {
        Self {
            slug: page.slug,
            title: page.title,
            seo: Seo {
                title: page.seo_title,
                description: page.seo_description,
            },
            show_in_menu: page.show_in_menu,
        }
    }
}

#[derive(Serialize)]
struct PageView {
    slug: String,
    title: String,
    body: String,
    seo: Seo,
}

#[derive(Serialize)]
struct BannerView {
    id: Uuid,
    placement: &'static str,
    sort_order: i32,
    title: String,
    subtitle: Option<String>,
    target_url: Option<String>,
    image: Image,
}

fn banner_view(store_slug: &str, banner: PublicBanner) -> BannerView {
    BannerView {
        id: banner.id,
        placement: banner.placement.key(),
        sort_order: banner.sort_order,
        title: banner.title,
        subtitle: banner.subtitle,
        target_url: banner.target_url,
        image: image_view(store_slug, banner.image),
    }
}

#[derive(Serialize)]
struct CollectionView {
    slug: String,
    name: String,
    description: Option<String>,
    products: Vec<ProductItemView>,
}

/// Os mesmos itens da listagem do catálogo.
fn product_views(store_slug: &str, products: Vec<PublicProductItem>) -> Vec<ProductItemView> {
    products
        .into_iter()
        .map(|product| item_view(store_slug, product))
        .collect()
}

fn collection_view(store_slug: &str, collection: PublicCollection) -> CollectionView {
    CollectionView {
        slug: collection.slug,
        name: collection.name,
        description: collection.description,
        products: product_views(store_slug, collection.products),
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SectionView {
    HeroBanners {
        placement: &'static str,
        banners: Vec<BannerView>,
    },
    FeaturedCollection {
        title: Option<String>,
        collection: CollectionView,
    },
    FeaturedProducts {
        title: Option<String>,
        products: Vec<ProductItemView>,
    },
    Text {
        title: Option<String>,
        body: String,
    },
}

fn section_view(store_slug: &str, section: PublicSection) -> SectionView {
    match section {
        PublicSection::HeroBanners { placement, banners } => SectionView::HeroBanners {
            placement,
            banners: banners
                .into_iter()
                .map(|banner| banner_view(store_slug, banner))
                .collect(),
        },
        PublicSection::FeaturedCollection { title, collection } => {
            SectionView::FeaturedCollection {
                title,
                collection: collection_view(store_slug, collection),
            }
        }
        PublicSection::FeaturedProducts { title, products } => SectionView::FeaturedProducts {
            title,
            products: product_views(store_slug, products),
        },
        PublicSection::Text { title, body } => SectionView::Text { title, body },
    }
}

#[derive(Serialize)]
struct HomepageView {
    sections: Vec<SectionView>,
}

/// Nunca passa de 60 segundos nem do próximo início ou fim de agendamento.
fn cached<T: Serialize>(body: T, now: i64, next_change_at: Option<i64>) -> Response {
    let cache_control = match public_max_age(now, next_change_at) {
        0 => "no-cache".to_owned(),
        max_age => format!("public, max-age={max_age}"),
    };
    ([(header::CACHE_CONTROL, cache_control)], Json(body)).into_response()
}

/// Como [`cached`], mas sem cache quando a disponibilidade não foi confirmada (ADR-030).
fn storefront_response<T: Serialize>(
    body: T,
    now: i64,
    next_change_at: Option<i64>,
    cacheable: bool,
) -> Response {
    if cacheable {
        cached(body, now, next_change_at)
    } else {
        ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
    }
}

fn not_found() -> ApiError {
    ApplicationError::NotFound.into()
}

fn invalid() -> ApiError {
    ApplicationError::Validation.into()
}

fn map_content_error(error: ContentApplicationError) -> ApiError {
    match error {
        ContentApplicationError::Validation => invalid(),
        ContentApplicationError::NotFound => not_found(),
        ContentApplicationError::Storage => ApplicationError::Unavailable.into(),
        _ => ApplicationError::Internal.into(),
    }
}

fn map_storefront_error(error: StorefrontApplicationError) -> ApiError {
    match error {
        StorefrontApplicationError::Validation => invalid(),
        StorefrontApplicationError::NotFound => not_found(),
        StorefrontApplicationError::Storage => ApplicationError::Unavailable.into(),
        _ => ApplicationError::Internal.into(),
    }
}

async fn store_information(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(store_slug) = path.map_err(|_| invalid())?;
    let read = state
        .public_content
        .store_information(&store_slug)
        .await
        .map_err(map_content_error)?
        .ok_or_else(not_found)?;
    Ok(cached(
        information_view(&store_slug, &read.value),
        state.public_content.now(),
        read.next_change_at,
    ))
}

#[derive(Deserialize)]
struct PageQuery {
    #[serde(default = "default_page_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

const fn default_page_limit() -> u32 {
    50
}

async fn pages(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Path(store_slug) = path.map_err(|_| invalid())?;
    let Query(query) = query.map_err(|_| invalid())?;
    let read = state
        .public_content
        .pages(&store_slug, query.limit, query.offset)
        .await
        .map_err(map_content_error)?
        .ok_or_else(not_found)?;
    let items = Items {
        items: read
            .value
            .into_iter()
            .map(PageSummaryView::from)
            .collect::<Vec<_>>(),
    };
    Ok(cached(
        items,
        state.public_content.now(),
        read.next_change_at,
    ))
}

async fn page(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path((store_slug, page_slug)) = path.map_err(|_| invalid())?;
    let read = state
        .public_content
        .page(&store_slug, &page_slug)
        .await
        .map_err(map_content_error)?
        .ok_or_else(not_found)?;
    let content = read.value.content;
    let view = PageView {
        slug: read.value.slug,
        title: content.title().to_owned(),
        body: content.body().to_owned(),
        seo: Seo {
            title: content.seo_title().map(str::to_owned),
            description: content.seo_description().map(str::to_owned),
        },
    };
    Ok(cached(
        view,
        state.public_content.now(),
        read.next_change_at,
    ))
}

#[derive(Deserialize)]
struct BannerQuery {
    placement: Option<String>,
}

async fn banners(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<BannerQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Path(store_slug) = path.map_err(|_| invalid())?;
    let Query(query) = query.map_err(|_| invalid())?;
    let placement = query
        .placement
        .map(|key| BannerPlacement::from_key(&key).ok_or_else(invalid))
        .transpose()?;
    let read = state
        .public_content
        .banners(&store_slug, placement)
        .await
        .map_err(map_content_error)?
        .ok_or_else(not_found)?;
    let items = Items {
        items: read
            .value
            .into_iter()
            .map(|banner| banner_view(&store_slug, banner))
            .collect::<Vec<_>>(),
    };
    Ok(cached(
        items,
        state.public_content.now(),
        read.next_change_at,
    ))
}

async fn homepage(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(store_slug) = path.map_err(|_| invalid())?;
    let read = state
        .public_storefront
        .homepage(&store_slug)
        .await
        .map_err(map_storefront_error)?
        .ok_or_else(not_found)?;
    let cacheable = read.cacheable;
    let read = read.value;
    let view = HomepageView {
        sections: read
            .value
            .into_iter()
            .map(|section| section_view(&store_slug, section))
            .collect(),
    };
    Ok(storefront_response(
        view,
        state.public_storefront.now(),
        read.next_change_at,
        cacheable,
    ))
}

async fn collection(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path((store_slug, collection_slug)) = path.map_err(|_| invalid())?;
    let read = state
        .public_storefront
        .collection(&store_slug, &collection_slug)
        .await
        .map_err(map_storefront_error)?
        .ok_or_else(not_found)?;
    Ok(storefront_response(
        collection_view(&store_slug, read.value),
        state.public_storefront.now(),
        None,
        read.cacheable,
    ))
}

async fn image(
    State(state): State<AppState>,
    path: Result<Path<(String, Uuid)>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path((store_slug, image_id)) = path.map_err(|_| invalid())?;
    let content = state
        .public_content
        .image(&store_slug, ContentImageId(image_id))
        .await
        .map_err(map_content_error)?
        .ok_or_else(not_found)?;
    Ok((
        [
            (header::CONTENT_TYPE, content.format.content_type()),
            (header::CACHE_CONTROL, IMAGE_CACHE_CONTROL),
        ],
        content.bytes,
    )
        .into_response())
}
