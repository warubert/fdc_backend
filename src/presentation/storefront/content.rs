use super::{Items, default_limit};
use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    content::{
        AddressInput, AnnouncementInput, Banner, BannerContent, BannerPlacement, ContentError,
        ContentImageMetadata, ContentPage, PageContent, PublicationStatus, SocialLinksInput,
        StoreInformation, StoreInformationInput, StoreInformationRecord,
        application::{BannerInput, ContentApplicationError, PageInput},
    },
    media::{PHOTO_MAX_BYTES, PhotoContent, PhotoError},
    presentation::{api_error::ApiError, identity::authenticated_session},
};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{
        DefaultBodyLimit, Path, Query, State,
        rejection::{BytesRejection, JsonRejection, PathRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/storefront/store-information",
            get(get_store_information).put(save_store_information),
        )
        .route(
            "/api/v1/admin/storefront/store-information/publish",
            post(publish_store_information),
        )
        .route(
            "/api/v1/admin/storefront/store-information/logo",
            get(store_logo_content)
                .put(set_store_logo)
                .layer(DefaultBodyLimit::max(PHOTO_MAX_BYTES))
                .delete(delete_store_logo),
        )
        .route(
            "/api/v1/admin/storefront/banners/{banner_id}/image",
            get(banner_image_content)
                .put(set_banner_image)
                .layer(DefaultBodyLimit::max(PHOTO_MAX_BYTES))
                .delete(delete_banner_image),
        )
        .route(
            "/api/v1/admin/storefront/pages",
            get(list_pages).post(create_page),
        )
        .route(
            "/api/v1/admin/storefront/pages/{page_id}",
            get(get_page).put(update_page).delete(delete_page),
        )
        .route(
            "/api/v1/admin/storefront/pages/{page_id}/publish",
            post(publish_page),
        )
        .route(
            "/api/v1/admin/storefront/pages/{page_id}/schedule",
            post(schedule_page),
        )
        .route(
            "/api/v1/admin/storefront/pages/{page_id}/unpublish",
            post(unpublish_page),
        )
        .route(
            "/api/v1/admin/storefront/banners",
            get(list_banners).post(create_banner),
        )
        .route(
            "/api/v1/admin/storefront/banners/{banner_id}",
            get(get_banner).put(update_banner).delete(delete_banner),
        )
        .route(
            "/api/v1/admin/storefront/banners/{banner_id}/publish",
            post(publish_banner),
        )
        .route(
            "/api/v1/admin/storefront/banners/{banner_id}/schedule",
            post(schedule_banner),
        )
        .route(
            "/api/v1/admin/storefront/banners/{banner_id}/unpublish",
            post(unpublish_banner),
        )
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct AddressBody {
    street: Option<String>,
    number: Option<String>,
    complement: Option<String>,
    district: Option<String>,
    city: Option<String>,
    state: Option<String>,
    postal_code: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct SocialLinksBody {
    instagram_url: Option<String>,
    facebook_url: Option<String>,
    tiktok_url: Option<String>,
    whatsapp_url: Option<String>,
    youtube_url: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct SeoBody {
    title: Option<String>,
    description: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct AnnouncementBody {
    text: Option<String>,
    target_url: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct StoreInformationBody {
    display_name: String,
    description: Option<String>,
    legal_name: Option<String>,
    cnpj: Option<String>,
    contact_email: Option<String>,
    contact_phone: Option<String>,
    address: Option<AddressBody>,
    #[serde(default)]
    social_links: SocialLinksBody,
    #[serde(default)]
    seo: SeoBody,
    announcement: Option<AnnouncementBody>,
    /// Só de saída: o logo é enviado pela própria rota.
    #[serde(skip_deserializing)]
    logo: Option<ContentImageResponse>,
}

#[derive(Serialize)]
struct ContentImageResponse {
    id: Uuid,
    content_type: &'static str,
    size_bytes: u32,
    uploaded_at: i64,
}

impl From<ContentImageMetadata> for ContentImageResponse {
    fn from(image: ContentImageMetadata) -> Self {
        Self {
            id: image.id.0,
            content_type: image.format.content_type(),
            size_bytes: image.size_bytes,
            uploaded_at: image.uploaded_at,
        }
    }
}

#[derive(Serialize)]
struct StoreInformationView {
    draft: Option<StoreInformationBody>,
    published: Option<StoreInformationBody>,
    published_at: Option<i64>,
    published_by_user_id: Option<Uuid>,
}

impl From<StoreInformationBody> for StoreInformationInput {
    fn from(body: StoreInformationBody) -> Self {
        let links = body.social_links;
        Self {
            display_name: body.display_name,
            description: body.description,
            legal_name: body.legal_name,
            cnpj: body.cnpj,
            contact_email: body.contact_email,
            contact_phone: body.contact_phone,
            address: body.address.map(|address| AddressInput {
                street: address.street,
                number: address.number,
                complement: address.complement,
                district: address.district,
                city: address.city,
                state: address.state,
                postal_code: address.postal_code,
            }),
            social_links: SocialLinksInput {
                instagram_url: links.instagram_url,
                facebook_url: links.facebook_url,
                tiktok_url: links.tiktok_url,
                whatsapp_url: links.whatsapp_url,
                youtube_url: links.youtube_url,
            },
            seo_title: body.seo.title,
            seo_description: body.seo.description,
            announcement: body.announcement.map(|value| AnnouncementInput {
                text: value.text,
                target_url: value.target_url,
            }),
        }
    }
}

fn information_body(value: &StoreInformation) -> StoreInformationBody {
    let links = value.social_links().clone();
    StoreInformationBody {
        display_name: value.display_name().to_owned(),
        description: value.description().map(str::to_owned),
        legal_name: value.legal_name().map(str::to_owned),
        cnpj: value.cnpj().map(str::to_owned),
        contact_email: value.contact_email().map(str::to_owned),
        contact_phone: value.contact_phone().map(str::to_owned),
        address: value.address().cloned().map(|address| AddressBody {
            street: address.street,
            number: address.number,
            complement: address.complement,
            district: address.district,
            city: address.city,
            state: address.state,
            postal_code: address.postal_code,
        }),
        social_links: SocialLinksBody {
            instagram_url: links.instagram_url,
            facebook_url: links.facebook_url,
            tiktok_url: links.tiktok_url,
            whatsapp_url: links.whatsapp_url,
            youtube_url: links.youtube_url,
        },
        seo: SeoBody {
            title: value.seo_title().map(str::to_owned),
            description: value.seo_description().map(str::to_owned),
        },
        announcement: value.announcement().map(|value| AnnouncementBody {
            text: Some(value.text().to_owned()),
            target_url: value.target_url().map(str::to_owned),
        }),
        logo: value.logo().map(Into::into),
    }
}

fn information_view(record: StoreInformationRecord) -> Json<StoreInformationView> {
    Json(StoreInformationView {
        draft: record.draft.as_ref().map(information_body),
        published: record.published.as_ref().map(information_body),
        published_at: record.published_at,
        published_by_user_id: record.published_by,
    })
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StatusParam {
    Draft,
    Published,
    Scheduled,
}

impl From<StatusParam> for PublicationStatus {
    fn from(value: StatusParam) -> Self {
        match value {
            StatusParam::Draft => Self::Draft,
            StatusParam::Published => Self::Published,
            StatusParam::Scheduled => Self::Scheduled,
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PlacementParam {
    HomeHero,
    HomeSecondary,
    StoreHeader,
}

impl From<PlacementParam> for BannerPlacement {
    fn from(value: PlacementParam) -> Self {
        match value {
            PlacementParam::HomeHero => Self::HomeHero,
            PlacementParam::HomeSecondary => Self::HomeSecondary,
            PlacementParam::StoreHeader => Self::StoreHeader,
        }
    }
}

#[derive(Deserialize)]
struct PageQuery {
    status: Option<StatusParam>,
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

#[derive(Deserialize)]
struct BannerQuery {
    status: Option<StatusParam>,
    placement: Option<PlacementParam>,
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

#[derive(Deserialize)]
struct PageRequest {
    slug: String,
    title: String,
    body: String,
    #[serde(default)]
    seo: SeoBody,
    show_in_menu: Option<bool>,
}

impl From<PageRequest> for PageInput {
    fn from(body: PageRequest) -> Self {
        Self {
            slug: body.slug,
            title: body.title,
            body: body.body,
            seo_title: body.seo.title,
            seo_description: body.seo.description,
            show_in_menu: body.show_in_menu,
        }
    }
}

#[derive(Deserialize)]
struct BannerRequest {
    placement: PlacementParam,
    sort_order: i32,
    title: String,
    subtitle: Option<String>,
    target_url: Option<String>,
}

impl From<BannerRequest> for BannerInput {
    fn from(body: BannerRequest) -> Self {
        Self {
            placement: body.placement.into(),
            sort_order: body.sort_order,
            title: body.title,
            subtitle: body.subtitle,
            target_url: body.target_url,
        }
    }
}

#[derive(Deserialize)]
struct ScheduleRequest {
    starts_at: i64,
    ends_at: Option<i64>,
}

#[derive(Serialize)]
struct PageContentResponse {
    title: String,
    body: String,
    seo: SeoBody,
    show_in_menu: bool,
}

#[derive(Serialize)]
struct BannerContentResponse {
    title: String,
    subtitle: Option<String>,
    target_url: Option<String>,
    image: Option<ContentImageResponse>,
}

#[derive(Serialize)]
struct PublicationResponse {
    status: &'static str,
    scheduled_start_at: Option<i64>,
    scheduled_end_at: Option<i64>,
    is_live: bool,
    published_at: Option<i64>,
    published_by_user_id: Option<Uuid>,
    unpublished_at: Option<i64>,
    unpublished_by_user_id: Option<Uuid>,
    created_at: i64,
    updated_at: i64,
}

#[derive(Serialize)]
struct PageResponse {
    id: Uuid,
    slug: String,
    draft: PageContentResponse,
    published: Option<PageContentResponse>,
    #[serde(flatten)]
    publication: PublicationResponse,
}

#[derive(Serialize)]
struct BannerResponse {
    id: Uuid,
    placement: &'static str,
    sort_order: i32,
    has_image: bool,
    draft: BannerContentResponse,
    published: Option<BannerContentResponse>,
    #[serde(flatten)]
    publication: PublicationResponse,
}

fn publication_response(
    state: &crate::content::PublicationState,
    created_at: i64,
    updated_at: i64,
    now: i64,
) -> PublicationResponse {
    PublicationResponse {
        status: state.status().key(),
        scheduled_start_at: state.scheduled_start_at(),
        scheduled_end_at: state.scheduled_end_at(),
        is_live: state.is_live(now),
        published_at: state.published_at(),
        published_by_user_id: state.published_by(),
        unpublished_at: state.unpublished_at(),
        unpublished_by_user_id: state.unpublished_by(),
        created_at,
        updated_at,
    }
}

fn page_content_response(content: &PageContent) -> PageContentResponse {
    PageContentResponse {
        title: content.title().to_owned(),
        body: content.body().to_owned(),
        seo: SeoBody {
            title: content.seo_title().map(str::to_owned),
            description: content.seo_description().map(str::to_owned),
        },
        show_in_menu: content.show_in_menu(),
    }
}

fn page_response(page: &ContentPage, now: i64) -> PageResponse {
    PageResponse {
        id: page.id(),
        slug: page.slug().to_owned(),
        draft: page_content_response(page.draft()),
        published: page.published().map(page_content_response),
        publication: publication_response(page.state(), page.created_at(), page.updated_at(), now),
    }
}

fn banner_content_response(content: &BannerContent) -> BannerContentResponse {
    BannerContentResponse {
        title: content.title().to_owned(),
        subtitle: content.subtitle().map(str::to_owned),
        target_url: content.target_url().map(str::to_owned),
        image: content.image().map(Into::into),
    }
}

fn banner_response(banner: &Banner, now: i64) -> BannerResponse {
    BannerResponse {
        id: banner.id(),
        placement: banner.placement().key(),
        sort_order: banner.sort_order(),
        has_image: banner.has_image(),
        draft: banner_content_response(banner.draft()),
        published: banner.published().map(banner_content_response),
        publication: publication_response(
            banner.state(),
            banner.created_at(),
            banner.updated_at(),
            now,
        ),
    }
}

fn map_content_error(error: ContentApplicationError) -> ApiError {
    let conflict = |code, message| ApiError::refined(ApplicationError::Conflict, code, message);
    match error {
        ContentApplicationError::Validation => ApplicationError::Validation.into(),
        ContentApplicationError::Unauthenticated => ApplicationError::Unauthenticated.into(),
        ContentApplicationError::Forbidden => ApplicationError::Forbidden.into(),
        ContentApplicationError::NotFound => ApplicationError::NotFound.into(),
        ContentApplicationError::Storage => ApplicationError::Unavailable.into(),
        ContentApplicationError::SlugTaken => {
            conflict("page_slug_taken", "The page slug is already in use.")
        }
        ContentApplicationError::Image(error) => match error {
            PhotoError::Empty => ApplicationError::Validation.into(),
            PhotoError::TooLarge => ApiError::refined(
                ApplicationError::Validation,
                "photo_too_large",
                "The photo exceeds the maximum size of 5 MiB.",
            ),
            PhotoError::UnsupportedType => ApiError::refined(
                ApplicationError::Validation,
                "unsupported_photo_type",
                "The photo must be a JPEG, PNG or WebP image.",
            ),
        },
        ContentApplicationError::Rule(rule) => match rule {
            ContentError::Validation => ApplicationError::Validation.into(),
            ContentError::ImageMissing => ApplicationError::NotFound.into(),
            ContentError::InvalidTransition => conflict(
                "invalid_transition",
                "The operation is not allowed in the current state.",
            ),
            ContentError::SlugLocked => conflict(
                "page_slug_locked",
                "The page slug can only change while the page is a draft.",
            ),
            ContentError::Published => conflict(
                "content_published",
                "Withdraw the content before deleting it.",
            ),
            ContentError::BannerImageRequired => conflict(
                "banner_image_required",
                "The banner needs an image before it can be published.",
            ),
            ContentError::DraftMissing => conflict(
                "store_information_draft_missing",
                "Save a draft of the store information before publishing.",
            ),
        },
    }
}

async fn get_store_information(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<StoreInformationView>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let record = state
        .content
        .store_information(&actor)
        .await
        .map_err(map_content_error)?;
    Ok(information_view(record))
}

async fn save_store_information(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<StoreInformationBody>, JsonRejection>,
) -> Result<Json<StoreInformationView>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let record = state
        .content
        .save_store_information(&actor, payload.into())
        .await
        .map_err(map_content_error)?;
    Ok(information_view(record))
}

async fn publish_store_information(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<StoreInformationView>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let record = state
        .content
        .publish_store_information(&actor)
        .await
        .map_err(map_content_error)?;
    Ok(information_view(record))
}

async fn list_pages(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Items<PageResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Query(query) = query.map_err(|_| ApplicationError::Validation)?;
    let pages = state
        .content
        .list_pages(
            &actor,
            query.status.map(Into::into),
            query.limit,
            query.offset,
        )
        .await
        .map_err(map_content_error)?;
    let now = state.content.now();
    Ok(Json(Items {
        items: pages.iter().map(|page| page_response(page, now)).collect(),
    }))
}

fn page_json(state: &AppState, page: &ContentPage) -> Json<PageResponse> {
    Json(page_response(page, state.content.now()))
}

async fn get_page(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<PageResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(page_id) = path.map_err(|_| ApplicationError::Validation)?;
    let page = state
        .content
        .get_page(&actor, page_id)
        .await
        .map_err(map_content_error)?;
    Ok(page_json(&state, &page))
}

async fn create_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<PageRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<PageResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let page = state
        .content
        .create_page(&actor, payload.into())
        .await
        .map_err(map_content_error)?;
    Ok((StatusCode::CREATED, page_json(&state, &page)))
}

async fn update_page(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<PageRequest>, JsonRejection>,
) -> Result<Json<PageResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(page_id) = path.map_err(|_| ApplicationError::Validation)?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let page = state
        .content
        .update_page(&actor, page_id, payload.into())
        .await
        .map_err(map_content_error)?;
    Ok(page_json(&state, &page))
}

async fn delete_page(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(page_id) = path.map_err(|_| ApplicationError::Validation)?;
    state
        .content
        .delete_page(&actor, page_id)
        .await
        .map_err(map_content_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn publish_page(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<PageResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(page_id) = path.map_err(|_| ApplicationError::Validation)?;
    let page = state
        .content
        .publish_page(&actor, page_id)
        .await
        .map_err(map_content_error)?;
    Ok(page_json(&state, &page))
}

async fn schedule_page(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<ScheduleRequest>, JsonRejection>,
) -> Result<Json<PageResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(page_id) = path.map_err(|_| ApplicationError::Validation)?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let page = state
        .content
        .schedule_page(&actor, page_id, payload.starts_at, payload.ends_at)
        .await
        .map_err(map_content_error)?;
    Ok(page_json(&state, &page))
}

async fn unpublish_page(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<PageResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(page_id) = path.map_err(|_| ApplicationError::Validation)?;
    let page = state
        .content
        .unpublish_page(&actor, page_id)
        .await
        .map_err(map_content_error)?;
    Ok(page_json(&state, &page))
}

fn banner_json(state: &AppState, banner: &Banner) -> Json<BannerResponse> {
    Json(banner_response(banner, state.content.now()))
}

async fn list_banners(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<BannerQuery>, QueryRejection>,
) -> Result<Json<Items<BannerResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Query(query) = query.map_err(|_| ApplicationError::Validation)?;
    let banners = state
        .content
        .list_banners(
            &actor,
            query.status.map(Into::into),
            query.placement.map(Into::into),
            query.limit,
            query.offset,
        )
        .await
        .map_err(map_content_error)?;
    let now = state.content.now();
    Ok(Json(Items {
        items: banners
            .iter()
            .map(|banner| banner_response(banner, now))
            .collect(),
    }))
}

async fn get_banner(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<BannerResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(banner_id) = path.map_err(|_| ApplicationError::Validation)?;
    let banner = state
        .content
        .get_banner(&actor, banner_id)
        .await
        .map_err(map_content_error)?;
    Ok(banner_json(&state, &banner))
}

async fn create_banner(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<BannerRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<BannerResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let banner = state
        .content
        .create_banner(&actor, payload.into())
        .await
        .map_err(map_content_error)?;
    Ok((StatusCode::CREATED, banner_json(&state, &banner)))
}

async fn update_banner(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<BannerRequest>, JsonRejection>,
) -> Result<Json<BannerResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(banner_id) = path.map_err(|_| ApplicationError::Validation)?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let banner = state
        .content
        .update_banner(&actor, banner_id, payload.into())
        .await
        .map_err(map_content_error)?;
    Ok(banner_json(&state, &banner))
}

async fn delete_banner(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(banner_id) = path.map_err(|_| ApplicationError::Validation)?;
    state
        .content
        .delete_banner(&actor, banner_id)
        .await
        .map_err(map_content_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn publish_banner(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<BannerResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(banner_id) = path.map_err(|_| ApplicationError::Validation)?;
    let banner = state
        .content
        .publish_banner(&actor, banner_id)
        .await
        .map_err(map_content_error)?;
    Ok(banner_json(&state, &banner))
}

async fn schedule_banner(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<ScheduleRequest>, JsonRejection>,
) -> Result<Json<BannerResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(banner_id) = path.map_err(|_| ApplicationError::Validation)?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let banner = state
        .content
        .schedule_banner(&actor, banner_id, payload.starts_at, payload.ends_at)
        .await
        .map_err(map_content_error)?;
    Ok(banner_json(&state, &banner))
}

async fn unpublish_banner(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<BannerResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(banner_id) = path.map_err(|_| ApplicationError::Validation)?;
    let banner = state
        .content
        .unpublish_banner(&actor, banner_id)
        .await
        .map_err(map_content_error)?;
    Ok(banner_json(&state, &banner))
}

/// Corpo binário cru, como as fotos do catálogo; o limite do transporte é o da imagem.
fn image_bytes(payload: Result<Bytes, BytesRejection>) -> Result<Vec<u8>, ApiError> {
    payload.map(Vec::from).map_err(|rejection| {
        if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
            map_content_error(ContentApplicationError::Image(PhotoError::TooLarge))
        } else {
            ApiError::from(ApplicationError::Validation)
        }
    })
}

fn image_response(content: PhotoContent) -> Response {
    (
        [
            (header::CONTENT_TYPE, content.format.content_type()),
            // A URL é fixa e a imagem pode ser trocada: não reusar a cópia sem revalidar.
            (header::CACHE_CONTROL, "private, no-cache"),
        ],
        content.bytes,
    )
        .into_response()
}

async fn set_banner_image(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Bytes, BytesRejection>,
) -> Result<Json<ContentImageResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(banner_id) = path.map_err(|_| ApplicationError::Validation)?;
    let image = state
        .content
        .set_banner_image(&actor, banner_id, image_bytes(payload)?)
        .await
        .map_err(map_content_error)?;
    Ok(Json(image.into()))
}

async fn banner_image_content(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(banner_id) = path.map_err(|_| ApplicationError::Validation)?;
    let content = state
        .content
        .banner_image_content(&actor, banner_id)
        .await
        .map_err(map_content_error)?;
    Ok(image_response(content))
}

async fn delete_banner_image(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(banner_id) = path.map_err(|_| ApplicationError::Validation)?;
    state
        .content
        .delete_banner_image(&actor, banner_id)
        .await
        .map_err(map_content_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_store_logo(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Bytes, BytesRejection>,
) -> Result<Json<ContentImageResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let image = state
        .content
        .set_store_logo(&actor, image_bytes(payload)?)
        .await
        .map_err(map_content_error)?;
    Ok(Json(image.into()))
}

async fn store_logo_content(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let content = state
        .content
        .store_logo_content(&actor)
        .await
        .map_err(map_content_error)?;
    Ok(image_response(content))
}

async fn delete_store_logo(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    state
        .content
        .delete_store_logo(&actor)
        .await
        .map_err(map_content_error)?;
    Ok(StatusCode::NO_CONTENT)
}
