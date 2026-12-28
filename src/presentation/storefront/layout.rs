//! Coleções, homepage, configurações e domínios (contexto Storefront).

use super::{Items, default_limit};
use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    presentation::{api_error::ApiError, identity::authenticated_session},
    storefront::{
        CURRENCY, CollectionDetails, CollectionStatus, CollectionSummary, Homepage,
        HomepageSection, Publication, SectionContent, SectionInput, SectionKind, StoreCollection,
        StoreDomain, StorefrontError,
        application::{CollectionInput, SettingsInput, SettingsView, StorefrontApplicationError},
    },
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post, put},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/storefront/collections",
            get(list_collections).post(create_collection),
        )
        .route(
            "/api/v1/admin/storefront/collections/{collection_id}",
            get(get_collection)
                .put(update_collection)
                .delete(delete_collection),
        )
        .route(
            "/api/v1/admin/storefront/collections/{collection_id}/publish",
            post(publish_collection),
        )
        .route(
            "/api/v1/admin/storefront/collections/{collection_id}/unpublish",
            post(unpublish_collection),
        )
        .route(
            "/api/v1/admin/storefront/collections/{collection_id}/products",
            post(add_product),
        )
        .route(
            "/api/v1/admin/storefront/collections/{collection_id}/products/order",
            put(reorder_products),
        )
        .route(
            "/api/v1/admin/storefront/collections/{collection_id}/products/{product_id}",
            delete(remove_product),
        )
        .route("/api/v1/admin/storefront/homepage", get(get_homepage))
        .route(
            "/api/v1/admin/storefront/homepage/sections",
            post(add_section),
        )
        .route(
            "/api/v1/admin/storefront/homepage/sections/order",
            put(reorder_sections),
        )
        .route(
            "/api/v1/admin/storefront/homepage/sections/{section_id}",
            put(update_section).delete(remove_section),
        )
        .route(
            "/api/v1/admin/storefront/homepage/publish",
            post(publish_homepage),
        )
        .route(
            "/api/v1/admin/storefront/homepage/unpublish",
            post(unpublish_homepage),
        )
        .route(
            "/api/v1/admin/storefront/settings",
            get(get_settings).put(update_settings),
        )
        .route(
            "/api/v1/admin/storefront/domains",
            get(list_domains).post(register_domain),
        )
        .route(
            "/api/v1/admin/storefront/domains/{domain_id}",
            delete(remove_domain),
        )
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StatusParam {
    Draft,
    Published,
}

impl From<StatusParam> for CollectionStatus {
    fn from(value: StatusParam) -> Self {
        match value {
            StatusParam::Draft => Self::Draft,
            StatusParam::Published => Self::Published,
        }
    }
}

#[derive(Deserialize)]
struct CollectionQuery {
    status: Option<StatusParam>,
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

#[derive(Deserialize)]
struct CollectionRequest {
    name: String,
    slug: String,
    description: Option<String>,
}

impl From<CollectionRequest> for CollectionInput {
    fn from(body: CollectionRequest) -> Self {
        Self {
            name: body.name,
            slug: body.slug,
            description: body.description,
        }
    }
}

#[derive(Deserialize)]
struct AddProductRequest {
    product_id: Uuid,
}

#[derive(Deserialize)]
struct ProductOrderRequest {
    product_ids: Vec<Uuid>,
}

#[derive(Serialize)]
struct PublicationResponse {
    status: &'static str,
    published_at: Option<i64>,
    published_by_user_id: Option<Uuid>,
    unpublished_at: Option<i64>,
    unpublished_by_user_id: Option<Uuid>,
}

impl From<&Publication> for PublicationResponse {
    fn from(publication: &Publication) -> Self {
        Self {
            status: publication.status.key(),
            published_at: publication.published_at,
            published_by_user_id: publication.published_by,
            unpublished_at: publication.unpublished_at,
            unpublished_by_user_id: publication.unpublished_by,
        }
    }
}

#[derive(Serialize)]
struct CollectionFields {
    id: Uuid,
    name: String,
    slug: String,
    description: Option<String>,
    #[serde(flatten)]
    publication: PublicationResponse,
    created_at: i64,
    updated_at: i64,
}

fn collection_fields(
    id: Uuid,
    details: &CollectionDetails,
    publication: &Publication,
    created_at: i64,
    updated_at: i64,
) -> CollectionFields {
    CollectionFields {
        id,
        name: details.name().to_owned(),
        slug: details.slug().to_owned(),
        description: details.description().map(str::to_owned),
        publication: publication.into(),
        created_at,
        updated_at,
    }
}

#[derive(Serialize)]
struct CollectionResponse {
    #[serde(flatten)]
    fields: CollectionFields,
    product_ids: Vec<Uuid>,
}

#[derive(Serialize)]
struct CollectionSummaryResponse {
    #[serde(flatten)]
    fields: CollectionFields,
    product_count: u32,
}

fn collection_response(collection: &StoreCollection) -> Json<CollectionResponse> {
    Json(CollectionResponse {
        fields: collection_fields(
            collection.id(),
            collection.details(),
            collection.publication(),
            collection.created_at(),
            collection.updated_at(),
        ),
        product_ids: collection.product_ids().to_vec(),
    })
}

fn summary_response(summary: &CollectionSummary) -> CollectionSummaryResponse {
    CollectionSummaryResponse {
        fields: collection_fields(
            summary.id,
            &summary.details,
            &summary.publication,
            summary.created_at,
            summary.updated_at,
        ),
        product_count: summary.product_count,
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SectionKindParam {
    HeroBanners,
    FeaturedCollection,
    FeaturedProducts,
    Text,
}

#[derive(Deserialize)]
struct SectionRequest {
    kind: SectionKindParam,
    banner_placement: Option<String>,
    collection_id: Option<Uuid>,
    product_ids: Option<Vec<Uuid>>,
    title: Option<String>,
    body: Option<String>,
}

impl From<SectionRequest> for SectionInput {
    fn from(body: SectionRequest) -> Self {
        Self {
            kind: match body.kind {
                SectionKindParam::HeroBanners => SectionKind::HeroBanners,
                SectionKindParam::FeaturedCollection => SectionKind::FeaturedCollection,
                SectionKindParam::FeaturedProducts => SectionKind::FeaturedProducts,
                SectionKindParam::Text => SectionKind::Text,
            },
            banner_placement: body.banner_placement,
            collection_id: body.collection_id,
            product_ids: body.product_ids,
            title: body.title,
            body: body.body,
        }
    }
}

#[derive(Deserialize)]
struct SectionOrderRequest {
    section_ids: Vec<Uuid>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SectionContentResponse {
    HeroBanners {
        banner_placement: &'static str,
    },
    FeaturedCollection {
        collection_id: Uuid,
        title: Option<String>,
    },
    FeaturedProducts {
        product_ids: Vec<Uuid>,
        title: Option<String>,
    },
    Text {
        title: Option<String>,
        body: String,
    },
}

#[derive(Serialize)]
struct SectionResponse {
    id: Uuid,
    position: usize,
    #[serde(flatten)]
    content: SectionContentResponse,
}

#[derive(Serialize)]
struct HomepageResponse {
    draft_sections: Vec<SectionResponse>,
    published_sections: Vec<SectionResponse>,
    #[serde(flatten)]
    publication: PublicationResponse,
}

fn section_response(position: usize, section: &HomepageSection) -> SectionResponse {
    let title = section.content.title().map(str::to_owned);
    let content = match &section.content {
        SectionContent::HeroBanners { placement } => SectionContentResponse::HeroBanners {
            banner_placement: placement,
        },
        SectionContent::FeaturedCollection { collection_id, .. } => {
            SectionContentResponse::FeaturedCollection {
                collection_id: *collection_id,
                title,
            }
        }
        SectionContent::FeaturedProducts { product_ids, .. } => {
            SectionContentResponse::FeaturedProducts {
                product_ids: product_ids.clone(),
                title,
            }
        }
        SectionContent::Text { body, .. } => SectionContentResponse::Text {
            title,
            body: body.clone(),
        },
    };
    SectionResponse {
        id: section.id,
        position,
        content,
    }
}

fn sections_response(sections: &[HomepageSection]) -> Vec<SectionResponse> {
    sections
        .iter()
        .enumerate()
        .map(|(position, section)| section_response(position, section))
        .collect()
}

fn homepage_response(homepage: &Homepage) -> Json<HomepageResponse> {
    Json(HomepageResponse {
        draft_sections: sections_response(&homepage.draft_sections),
        published_sections: sections_response(&homepage.published_sections),
        publication: (&homepage.publication).into(),
    })
}

#[derive(Deserialize)]
struct SettingsRequest {
    is_open: bool,
    timezone: String,
    currency: Option<String>,
}

#[derive(Serialize)]
struct SettingsResponse {
    public_slug: String,
    is_open: bool,
    currency: &'static str,
    timezone: String,
    updated_at: Option<i64>,
}

fn settings_response(view: SettingsView) -> Json<SettingsResponse> {
    Json(SettingsResponse {
        public_slug: view.public_slug,
        is_open: view.settings.is_open,
        currency: CURRENCY,
        timezone: view.settings.timezone,
        updated_at: view.settings.updated_at,
    })
}

#[derive(Deserialize)]
struct DomainRequest {
    hostname: String,
}

#[derive(Serialize)]
struct DomainResponse {
    id: Uuid,
    hostname: String,
    status: &'static str,
    created_at: i64,
}

fn domain_response(domain: &StoreDomain) -> DomainResponse {
    DomainResponse {
        id: domain.id,
        hostname: domain.hostname.as_str().to_owned(),
        status: domain.status.key(),
        created_at: domain.created_at,
    }
}

pub(super) fn map_storefront_error(error: StorefrontApplicationError) -> ApiError {
    let conflict = |code, message| ApiError::refined(ApplicationError::Conflict, code, message);
    match error {
        StorefrontApplicationError::Validation => ApplicationError::Validation.into(),
        StorefrontApplicationError::Unauthenticated => ApplicationError::Unauthenticated.into(),
        StorefrontApplicationError::Forbidden => ApplicationError::Forbidden.into(),
        StorefrontApplicationError::NotFound => ApplicationError::NotFound.into(),
        StorefrontApplicationError::Storage => ApplicationError::Unavailable.into(),
        StorefrontApplicationError::SlugTaken => conflict(
            "collection_slug_taken",
            "The collection slug is already in use.",
        ),
        StorefrontApplicationError::DomainTaken => {
            conflict("domain_taken", "The domain is already registered.")
        }
        StorefrontApplicationError::CollectionInUse => conflict(
            "collection_in_use",
            "Remove the homepage sections that use the collection first.",
        ),
        StorefrontApplicationError::Rule(rule) => match rule {
            StorefrontError::Validation => ApplicationError::Validation.into(),
            StorefrontError::NotFound => ApplicationError::NotFound.into(),
            StorefrontError::InvalidTransition => conflict(
                "invalid_transition",
                "The operation is not allowed in the current state.",
            ),
            StorefrontError::SlugLocked => conflict(
                "collection_slug_locked",
                "The collection slug can only change while the collection is a draft.",
            ),
            StorefrontError::DuplicateProduct => conflict(
                "collection_product_duplicate",
                "The product is already in the collection.",
            ),
            StorefrontError::ProductNotPublishable => conflict(
                "product_not_publishable",
                "Only an active product can be published.",
            ),
            StorefrontError::HomepageEmpty => conflict(
                "homepage_empty",
                "Add a section before publishing the homepage.",
            ),
        },
    }
}

async fn list_collections(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<CollectionQuery>, QueryRejection>,
) -> Result<Json<Items<CollectionSummaryResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Query(query) = query.map_err(|_| ApplicationError::Validation)?;
    let collections = state
        .storefront
        .list_collections(
            &actor,
            query.status.map(Into::into),
            query.limit,
            query.offset,
        )
        .await
        .map_err(map_storefront_error)?;
    Ok(Json(Items {
        items: collections.iter().map(summary_response).collect(),
    }))
}

async fn get_collection(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<CollectionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(collection_id) = path.map_err(|_| ApplicationError::Validation)?;
    let collection = state
        .storefront
        .get_collection(&actor, collection_id)
        .await
        .map_err(map_storefront_error)?;
    Ok(collection_response(&collection))
}

async fn create_collection(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<CollectionRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<CollectionResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let collection = state
        .storefront
        .create_collection(&actor, payload.into())
        .await
        .map_err(map_storefront_error)?;
    Ok((StatusCode::CREATED, collection_response(&collection)))
}

async fn update_collection(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<CollectionRequest>, JsonRejection>,
) -> Result<Json<CollectionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(collection_id) = path.map_err(|_| ApplicationError::Validation)?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let collection = state
        .storefront
        .update_collection(&actor, collection_id, payload.into())
        .await
        .map_err(map_storefront_error)?;
    Ok(collection_response(&collection))
}

async fn delete_collection(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(collection_id) = path.map_err(|_| ApplicationError::Validation)?;
    state
        .storefront
        .delete_collection(&actor, collection_id)
        .await
        .map_err(map_storefront_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn publish_collection(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<CollectionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(collection_id) = path.map_err(|_| ApplicationError::Validation)?;
    let collection = state
        .storefront
        .publish_collection(&actor, collection_id)
        .await
        .map_err(map_storefront_error)?;
    Ok(collection_response(&collection))
}

async fn unpublish_collection(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<CollectionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(collection_id) = path.map_err(|_| ApplicationError::Validation)?;
    let collection = state
        .storefront
        .unpublish_collection(&actor, collection_id)
        .await
        .map_err(map_storefront_error)?;
    Ok(collection_response(&collection))
}

async fn add_product(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<AddProductRequest>, JsonRejection>,
) -> Result<Json<CollectionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(collection_id) = path.map_err(|_| ApplicationError::Validation)?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let collection = state
        .storefront
        .add_product(&actor, collection_id, payload.product_id)
        .await
        .map_err(map_storefront_error)?;
    Ok(collection_response(&collection))
}

async fn remove_product(
    State(state): State<AppState>,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<CollectionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path((collection_id, product_id)) = path.map_err(|_| ApplicationError::Validation)?;
    let collection = state
        .storefront
        .remove_product(&actor, collection_id, product_id)
        .await
        .map_err(map_storefront_error)?;
    Ok(collection_response(&collection))
}

async fn reorder_products(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<ProductOrderRequest>, JsonRejection>,
) -> Result<Json<CollectionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(collection_id) = path.map_err(|_| ApplicationError::Validation)?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let collection = state
        .storefront
        .reorder_products(&actor, collection_id, payload.product_ids)
        .await
        .map_err(map_storefront_error)?;
    Ok(collection_response(&collection))
}

async fn get_homepage(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<HomepageResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let homepage = state
        .storefront
        .homepage(&actor)
        .await
        .map_err(map_storefront_error)?;
    Ok(homepage_response(&homepage))
}

async fn add_section(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<SectionRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<SectionResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let section = state
        .storefront
        .add_section(&actor, payload.into())
        .await
        .map_err(map_storefront_error)?;
    Ok((
        StatusCode::CREATED,
        Json(section_response(section.position, &section.section)),
    ))
}

async fn update_section(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
    payload: Result<Json<SectionRequest>, JsonRejection>,
) -> Result<Json<SectionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(section_id) = path.map_err(|_| ApplicationError::Validation)?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let section = state
        .storefront
        .update_section(&actor, section_id, payload.into())
        .await
        .map_err(map_storefront_error)?;
    Ok(Json(section_response(section.position, &section.section)))
}

async fn remove_section(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(section_id) = path.map_err(|_| ApplicationError::Validation)?;
    state
        .storefront
        .remove_section(&actor, section_id)
        .await
        .map_err(map_storefront_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reorder_sections(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<SectionOrderRequest>, JsonRejection>,
) -> Result<Json<HomepageResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let homepage = state
        .storefront
        .reorder_sections(&actor, payload.section_ids)
        .await
        .map_err(map_storefront_error)?;
    Ok(homepage_response(&homepage))
}

async fn publish_homepage(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<HomepageResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let homepage = state
        .storefront
        .publish_homepage(&actor)
        .await
        .map_err(map_storefront_error)?;
    Ok(homepage_response(&homepage))
}

async fn unpublish_homepage(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<HomepageResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let homepage = state
        .storefront
        .unpublish_homepage(&actor)
        .await
        .map_err(map_storefront_error)?;
    Ok(homepage_response(&homepage))
}

async fn get_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<SettingsResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let view = state
        .storefront
        .settings(&actor)
        .await
        .map_err(map_storefront_error)?;
    Ok(settings_response(view))
}

async fn update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<SettingsRequest>, JsonRejection>,
) -> Result<Json<SettingsResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let view = state
        .storefront
        .update_settings(
            &actor,
            SettingsInput {
                is_open: payload.is_open,
                timezone: payload.timezone,
                currency: payload.currency,
            },
        )
        .await
        .map_err(map_storefront_error)?;
    Ok(settings_response(view))
}

async fn list_domains(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Items<DomainResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let domains = state
        .storefront
        .domains(&actor)
        .await
        .map_err(map_storefront_error)?;
    Ok(Json(Items {
        items: domains.iter().map(domain_response).collect(),
    }))
}

async fn register_domain(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<DomainRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<DomainResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let domain = state
        .storefront
        .register_domain(&actor, &payload.hostname)
        .await
        .map_err(map_storefront_error)?;
    Ok((StatusCode::CREATED, Json(domain_response(&domain))))
}

async fn remove_domain(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(domain_id) = path.map_err(|_| ApplicationError::Validation)?;
    state
        .storefront
        .remove_domain(&actor, domain_id)
        .await
        .map_err(map_storefront_error)?;
    Ok(StatusCode::NO_CONTENT)
}
