//! Rotas do catálogo público (ADR-030). Nenhuma resposta traz custo, estoque ou chave de storage.

use super::{IMAGE_CACHE_CONTROL, Items, map_storefront_error, not_found};
use crate::{
    bootstrap::AppState,
    catalog::application::{
        PublicCategory, PublicCategoryRef, PublicListPhoto, PublicVariantPhoto,
    },
    media::{PhotoContent, PhotoFormat},
    presentation::api_error::ApiError,
    storefront::application::{
        Money, PublicProductDetail, PublicProductItem, PublicVariant, PurchaseState,
        RawCatalogQuery, StorefrontApplicationError,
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

/// A URL da foto do produto é fixa e o conteúdo pode ser trocado.
const PRODUCT_PHOTO_CACHE_CONTROL: &str = "public, max-age=60";

/// Teto das respostas JSON do catálogo, igual ao do conteúdo (ADR-029).
const CATALOG_CACHE_CONTROL: &str = "public, max-age=60";

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/public/stores/{store_slug}/categories",
            get(categories),
        )
        .route("/api/v1/public/stores/{store_slug}/products", get(products))
        .route(
            "/api/v1/public/stores/{store_slug}/products/{product_slug}",
            get(product),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/products/{product_slug}/photo",
            get(product_photo),
        )
        .route(
            "/api/v1/public/stores/{store_slug}/variant-photos/{photo_id}",
            get(variant_photo),
        )
}

/// Resposta sem disponibilidade confirmada não pode ficar em cache.
fn catalog_response<T: Serialize>(body: T, cacheable: bool) -> Response {
    let cache_control = if cacheable {
        CATALOG_CACHE_CONTROL
    } else {
        "no-store"
    };
    ([(header::CACHE_CONTROL, cache_control)], Json(body)).into_response()
}

/// O slug já resolveu uma loja; normalizado como no resolvedor para compor a URL.
fn store_base(store_slug: &str) -> String {
    format!(
        "/api/v1/public/stores/{}",
        store_slug.trim().to_ascii_lowercase()
    )
}

#[derive(Serialize)]
struct MoneyView {
    amount: String,
    currency: &'static str,
}

impl From<Money> for MoneyView {
    fn from(money: Money) -> Self {
        Self {
            amount: money.amount.to_string(),
            currency: money.currency,
        }
    }
}

#[derive(Serialize)]
struct PriceRange {
    min: MoneyView,
    max: MoneyView,
}

#[derive(Serialize)]
struct PhotoView {
    /// Só fotos de variante têm ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<Uuid>,
    content_type: &'static str,
    url: String,
}

fn product_photo_view(store_slug: &str, product_slug: &str, format: PhotoFormat) -> PhotoView {
    PhotoView {
        id: None,
        content_type: format.content_type(),
        url: format!("{}/products/{product_slug}/photo", store_base(store_slug)),
    }
}

fn variant_photo_view(store_slug: &str, photo_id: Uuid, format: PhotoFormat) -> PhotoView {
    PhotoView {
        id: Some(photo_id),
        content_type: format.content_type(),
        url: format!("{}/variant-photos/{photo_id}", store_base(store_slug)),
    }
}

const fn purchase_key(state: PurchaseState) -> &'static str {
    match state {
        PurchaseState::Purchasable => "purchasable",
        PurchaseState::Unavailable => "unavailable",
    }
}

#[derive(Serialize)]
struct CategoryView {
    name: String,
    slug: String,
    parent_slug: Option<String>,
}

impl From<PublicCategory> for CategoryView {
    fn from(category: PublicCategory) -> Self {
        Self {
            name: category.name,
            slug: category.slug,
            parent_slug: category.parent_slug,
        }
    }
}

#[derive(Serialize)]
pub(super) struct ProductItemView {
    id: Uuid,
    name: String,
    slug: String,
    price_range: PriceRange,
    photo: Option<PhotoView>,
    purchase_state: &'static str,
    requires_height: bool,
}

pub(super) fn item_view(store_slug: &str, item: PublicProductItem) -> ProductItemView {
    let photo = item.photo.map(|photo| match photo {
        PublicListPhoto::Product { format } => product_photo_view(store_slug, &item.slug, format),
        PublicListPhoto::Variant { photo_id, format } => {
            variant_photo_view(store_slug, photo_id, format)
        }
    });
    ProductItemView {
        id: item.id,
        name: item.name,
        slug: item.slug,
        price_range: PriceRange {
            min: item.price_min.into(),
            max: item.price_max.into(),
        },
        photo,
        purchase_state: purchase_key(item.purchase_state),
        requires_height: item.requires_height,
    }
}

#[derive(Serialize)]
struct ProductPageView {
    items: Vec<ProductItemView>,
    total: u64,
    limit: u32,
    offset: u32,
}

#[derive(Deserialize)]
struct CatalogQuery {
    q: Option<String>,
    category: Option<String>,
    min_price: Option<String>,
    max_price: Option<String>,
    available_only: Option<String>,
    sort: Option<String>,
    limit: Option<String>,
    offset: Option<String>,
}

impl From<CatalogQuery> for RawCatalogQuery {
    fn from(query: CatalogQuery) -> Self {
        Self {
            q: query.q,
            category: query.category,
            min_price: query.min_price,
            max_price: query.max_price,
            available_only: query.available_only,
            sort: query.sort,
            limit: query.limit,
            offset: query.offset,
        }
    }
}

fn store_slug_of(path: Result<Path<String>, PathRejection>) -> Result<String, ApiError> {
    path.map(|Path(slug)| slug).map_err(|_| not_found())
}

async fn categories(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let store_slug = store_slug_of(path)?;
    let categories = state
        .public_catalog
        .categories(&store_slug)
        .await
        .map_err(map_storefront_error)?
        .ok_or_else(not_found)?;
    Ok(catalog_response(
        Items {
            items: categories.into_iter().map(CategoryView::from).collect(),
        },
        true,
    ))
}

async fn products(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<CatalogQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let store_slug = store_slug_of(path)?;
    let Query(query) = query
        .map_err(|_| StorefrontApplicationError::Validation)
        .map_err(map_storefront_error)?;
    let read = state
        .public_catalog
        .products(&store_slug, &query.into())
        .await
        .map_err(map_storefront_error)?
        .ok_or_else(not_found)?;
    let page = read.value;
    Ok(catalog_response(
        ProductPageView {
            items: page
                .items
                .into_iter()
                .map(|item| item_view(&store_slug, item))
                .collect(),
            total: page.total,
            limit: page.limit,
            offset: page.offset,
        },
        read.cacheable,
    ))
}

#[derive(Serialize)]
struct CategoryRefView {
    name: String,
    slug: String,
}

impl From<PublicCategoryRef> for CategoryRefView {
    fn from(category: PublicCategoryRef) -> Self {
        Self {
            name: category.name,
            slug: category.slug,
        }
    }
}

#[derive(Serialize)]
struct OptionView {
    name: String,
    value: String,
    /// Tom `#rrggbb` para a loja desenhar; `null` sem tom (ADR-040).
    color: Option<String>,
}

#[derive(Serialize)]
struct VariantView {
    id: Uuid,
    name: String,
    sku: String,
    options: Vec<OptionView>,
    price: MoneyView,
    photos: Vec<PhotoView>,
    purchase_state: &'static str,
}

fn variant_view(store_slug: &str, variant: PublicVariant) -> VariantView {
    VariantView {
        id: variant.id,
        name: variant.name,
        sku: variant.sku,
        options: variant
            .options
            .iter()
            .map(|option| OptionView {
                name: option.name().to_owned(),
                value: option.value().to_owned(),
                color: option.color().map(|color| color.as_str().to_owned()),
            })
            .collect(),
        price: variant.price.into(),
        photos: variant
            .photos
            .into_iter()
            .map(|PublicVariantPhoto { id, format }| variant_photo_view(store_slug, id, format))
            .collect(),
        purchase_state: purchase_key(variant.purchase_state),
    }
}

#[derive(Serialize)]
struct ProductDetailView {
    id: Uuid,
    name: String,
    slug: String,
    description: Option<String>,
    categories: Vec<CategoryRefView>,
    photo: Option<PhotoView>,
    purchase_state: &'static str,
    requires_height: bool,
    variants: Vec<VariantView>,
}

fn detail_view(store_slug: &str, product: PublicProductDetail) -> ProductDetailView {
    let photo = product
        .photo
        .map(|format| product_photo_view(store_slug, &product.slug, format));
    ProductDetailView {
        id: product.id,
        name: product.name,
        slug: product.slug,
        description: product.description,
        categories: product.categories.into_iter().map(Into::into).collect(),
        photo,
        purchase_state: purchase_key(product.purchase_state),
        requires_height: product.requires_height,
        variants: product
            .variants
            .into_iter()
            .map(|variant| variant_view(store_slug, variant))
            .collect(),
    }
}

async fn product(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path((store_slug, product_slug)) = path.map_err(|_| not_found())?;
    let read = state
        .public_catalog
        .product(&store_slug, &product_slug)
        .await
        .map_err(map_storefront_error)?
        .ok_or_else(not_found)?;
    Ok(catalog_response(
        detail_view(&store_slug, read.value),
        read.cacheable,
    ))
}

fn photo_response(content: PhotoContent, cache_control: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, content.format.content_type()),
            (header::CACHE_CONTROL, cache_control),
        ],
        content.bytes,
    )
        .into_response()
}

async fn product_photo(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path((store_slug, product_slug)) = path.map_err(|_| not_found())?;
    let content = state
        .public_catalog
        .product_photo(&store_slug, &product_slug)
        .await
        .map_err(map_storefront_error)?
        .ok_or_else(not_found)?;
    Ok(photo_response(content, PRODUCT_PHOTO_CACHE_CONTROL))
}

async fn variant_photo(
    State(state): State<AppState>,
    path: Result<Path<(String, Uuid)>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path((store_slug, photo_id)) = path.map_err(|_| not_found())?;
    let content = state
        .public_catalog
        .variant_photo(&store_slug, photo_id)
        .await
        .map_err(map_storefront_error)?
        .ok_or_else(not_found)?;
    Ok(photo_response(content, IMAGE_CACHE_CONTROL))
}
