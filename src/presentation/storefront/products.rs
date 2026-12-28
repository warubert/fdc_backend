//! Publicação de produtos na vitrine (ADR-030): distinta do cadastro no Catalog.

use super::{Items, layout::map_storefront_error};
use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    catalog::ProductStatus,
    presentation::{api_error::ApiError, identity::authenticated_session},
    storefront::application::{ProductPublicationState, ProductPublicationView},
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::HeaderMap,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/storefront/products", get(list_products))
        .route(
            "/api/v1/admin/storefront/products/{product_id}",
            get(get_product),
        )
        .route(
            "/api/v1/admin/storefront/products/{product_id}/publish",
            post(publish_product),
        )
        .route(
            "/api/v1/admin/storefront/products/{product_id}/unpublish",
            post(unpublish_product),
        )
}

const fn default_limit() -> u32 {
    25
}

#[derive(Deserialize)]
struct ProductQuery {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

const fn status_key(status: ProductStatus) -> &'static str {
    match status {
        ProductStatus::Draft => "draft",
        ProductStatus::Active => "active",
        ProductStatus::Archived => "archived",
    }
}

#[derive(Serialize)]
struct PublicationStateResponse {
    product_id: Uuid,
    published: bool,
    published_at: Option<i64>,
    catalog_status: &'static str,
    visible: bool,
}

impl From<ProductPublicationState> for PublicationStateResponse {
    fn from(state: ProductPublicationState) -> Self {
        Self {
            product_id: state.product_id,
            published: state.published(),
            published_at: state.published_at,
            catalog_status: status_key(state.status),
            visible: state.visible(),
        }
    }
}

#[derive(Serialize)]
struct PublicationViewResponse {
    product_id: Uuid,
    name: String,
    slug: String,
    catalog_status: &'static str,
    published_at: i64,
    visible: bool,
}

impl From<ProductPublicationView> for PublicationViewResponse {
    fn from(view: ProductPublicationView) -> Self {
        let visible = view.visible();
        Self {
            product_id: view.product_id,
            name: view.name,
            slug: view.slug,
            catalog_status: status_key(view.status),
            published_at: view.published_at,
            visible,
        }
    }
}

#[derive(Serialize)]
struct PublicationListResponse {
    #[serde(flatten)]
    items: Items<PublicationViewResponse>,
    total: u64,
}

async fn list_products(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<ProductQuery>, QueryRejection>,
) -> Result<Json<PublicationListResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Query(query) = query.map_err(|_| ApplicationError::Validation)?;
    let page = state
        .storefront
        .list_product_publications(&actor, query.limit, query.offset)
        .await
        .map_err(map_storefront_error)?;
    Ok(Json(PublicationListResponse {
        items: Items {
            items: page.items.into_iter().map(Into::into).collect(),
        },
        total: page.total,
    }))
}

async fn get_product(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<PublicationStateResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(product_id) = path.map_err(|_| ApplicationError::Validation)?;
    let publication = state
        .storefront
        .product_publication(&actor, product_id)
        .await
        .map_err(map_storefront_error)?;
    Ok(Json(publication.into()))
}

async fn publish_product(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<PublicationStateResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(product_id) = path.map_err(|_| ApplicationError::Validation)?;
    let publication = state
        .storefront
        .publish_product(&actor, product_id)
        .await
        .map_err(map_storefront_error)?;
    Ok(Json(publication.into()))
}

async fn unpublish_product(
    State(state): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<Json<PublicationStateResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Path(product_id) = path.map_err(|_| ApplicationError::Validation)?;
    let publication = state
        .storefront
        .unpublish_product(&actor, product_id)
        .await
        .map_err(map_storefront_error)?;
    Ok(Json(publication.into()))
}
