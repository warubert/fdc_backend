use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    catalog::{
        CategoryId, ProductId, ProductStatus, VariantId, VariantOption, VariantReference,
        VariantStatus,
        application::{
            CatalogApplicationError, CatalogCategorySummary, CatalogProductSummary,
            CatalogVariantSummary,
        },
    },
    presentation::{api_error::ApiError, identity::authenticated_session},
    pricing::{Currency, application::PricingApplicationError},
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    routing::{get, post, put},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Identificação da variante nas linhas de listas de outros contextos (ADR-025), achatada na
/// linha com `#[serde(flatten)]`: `variant_id`, `sku`, `product_id` e `product_name`.
#[derive(Serialize)]
pub(crate) struct VariantReferenceResponse {
    variant_id: Uuid,
    sku: String,
    product_id: Uuid,
    product_name: String,
}

impl From<&VariantReference> for VariantReferenceResponse {
    fn from(reference: &VariantReference) -> Self {
        Self {
            variant_id: reference.variant_id.0,
            sku: reference.sku.clone(),
            product_id: reference.product_id.0,
            product_name: reference.product_name.clone(),
        }
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/catalog/products",
            get(list_products).post(create_product),
        )
        .route(
            "/api/v1/admin/catalog/products/{product_id}",
            get(get_product).put(update_product),
        )
        .route(
            "/api/v1/admin/catalog/products/{product_id}/activate",
            post(activate_product),
        )
        .route(
            "/api/v1/admin/catalog/products/{product_id}/archive",
            post(archive_product),
        )
        .route(
            "/api/v1/admin/catalog/products/{product_id}/categories",
            get(list_product_categories).put(assign_categories),
        )
        .route(
            "/api/v1/admin/catalog/products/{product_id}/variants",
            get(list_variants).post(create_variant),
        )
        .route(
            "/api/v1/admin/catalog/products/{product_id}/variants/{variant_id}",
            put(update_variant),
        )
        .route(
            "/api/v1/admin/catalog/categories",
            get(list_categories).post(create_category),
        )
        .route(
            "/api/v1/admin/catalog/categories/{category_id}",
            put(update_category).delete(delete_category),
        )
        .route(
            "/api/v1/admin/catalog/variants/{variant_id}/archive",
            post(archive_variant),
        )
        .route(
            "/api/v1/admin/catalog/variants/{variant_id}/price",
            get(get_price).put(set_price),
        )
}

#[derive(Deserialize)]
struct Pagination {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

#[derive(Deserialize)]
struct ProductListQuery {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
    status: Option<ProductStatusQuery>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ProductStatusQuery {
    Draft,
    Active,
    Archived,
}

#[derive(Deserialize)]
struct ProductRequest {
    name: String,
    slug: Option<String>,
}

#[derive(Deserialize)]
struct CategoryRequest {
    name: String,
    slug: Option<String>,
    parent_category_id: Option<Uuid>,
}

#[derive(Deserialize)]
struct CategoryUpdateRequest {
    name: String,
    slug: Option<String>,
    #[serde(deserialize_with = "deserialize_nullable_uuid")]
    parent_category_id: Option<Uuid>,
}

#[derive(Deserialize)]
struct CategoryAssignmentRequest {
    category_ids: Vec<Uuid>,
}

#[derive(Deserialize)]
struct VariantRequest {
    sku: String,
    options: Vec<VariantOptionRequest>,
}

#[derive(Deserialize)]
struct VariantOptionRequest {
    name: String,
    value: String,
}

#[derive(Deserialize)]
struct PriceRequest {
    amount: Decimal,
}

#[derive(Serialize)]
struct IdResponse {
    id: Uuid,
}

#[derive(Serialize)]
struct ProductResponse {
    id: Uuid,
    name: String,
    slug: String,
    status: &'static str,
    variant_count: u64,
}

#[derive(Serialize)]
struct CategoryResponse {
    id: Uuid,
    name: String,
    slug: String,
    parent_category_id: Option<Uuid>,
}

#[derive(Serialize)]
struct VariantOptionResponse {
    name: String,
    value: String,
}

#[derive(Serialize)]
struct VariantResponse {
    id: Uuid,
    product_id: Uuid,
    sku: String,
    status: &'static str,
    options: Vec<VariantOptionResponse>,
}

#[derive(Serialize)]
struct PriceResponse {
    variant_id: Uuid,
    amount: Decimal,
    currency: &'static str,
}

async fn list_products(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<ProductListQuery>, QueryRejection>,
) -> Result<Json<Vec<ProductResponse>>, ApiError> {
    let Query(query) = query.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let products = state
        .catalog
        .list_products(
            &actor,
            query.status.map(|status| match status {
                ProductStatusQuery::Draft => ProductStatus::Draft,
                ProductStatusQuery::Active => ProductStatus::Active,
                ProductStatusQuery::Archived => ProductStatus::Archived,
            }),
            query.limit,
            query.offset,
        )
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(products.into_iter().map(product_response).collect()))
}

async fn create_product(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<ProductRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<IdResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let id = state
        .catalog
        .create_product(&actor, &payload.name, payload.slug.as_deref())
        .await
        .map_err(map_catalog_error)?;
    Ok((StatusCode::CREATED, Json(IdResponse { id: id.0 })))
}

async fn list_categories(
    State(state): State<AppState>,
    headers: HeaderMap,
    pagination: Result<Query<Pagination>, QueryRejection>,
) -> Result<Json<Vec<CategoryResponse>>, ApiError> {
    let Query(pagination) = pagination.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let categories = state
        .catalog
        .list_categories(&actor, pagination.limit, pagination.offset)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(
        categories.into_iter().map(category_response).collect(),
    ))
}

async fn get_product(
    State(state): State<AppState>,
    Path(product_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<ProductResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let product = state
        .catalog
        .get_product(&actor, ProductId(product_id))
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(product_response(product)))
}

async fn update_product(
    State(state): State<AppState>,
    Path(product_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<ProductRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    state
        .catalog
        .update_product(
            &actor,
            ProductId(product_id),
            &payload.name,
            payload.slug.as_deref(),
        )
        .await
        .map_err(map_catalog_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn activate_product(
    State(state): State<AppState>,
    Path(product_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    state
        .catalog
        .activate_product(&actor, ProductId(product_id))
        .await
        .map_err(map_catalog_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn archive_product(
    State(state): State<AppState>,
    Path(product_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    state
        .catalog
        .archive_product(&actor, ProductId(product_id))
        .await
        .map_err(map_catalog_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_product_categories(
    State(state): State<AppState>,
    Path(product_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Vec<CategoryResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let categories = state
        .catalog
        .list_product_categories(&actor, ProductId(product_id))
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(
        categories.into_iter().map(category_response).collect(),
    ))
}

async fn assign_categories(
    State(state): State<AppState>,
    Path(product_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<CategoryAssignmentRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    state
        .catalog
        .assign_categories(
            &actor,
            ProductId(product_id),
            payload.category_ids.into_iter().map(CategoryId).collect(),
        )
        .await
        .map_err(map_catalog_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn create_variant(
    State(state): State<AppState>,
    Path(product_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<VariantRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<IdResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let options = payload
        .options
        .into_iter()
        .map(|option| VariantOption::new(&option.name, &option.value))
        .collect();
    let id = state
        .catalog
        .create_variant(&actor, ProductId(product_id), &payload.sku, options)
        .await
        .map_err(map_catalog_error)?;
    Ok((StatusCode::CREATED, Json(IdResponse { id: id.0 })))
}

async fn list_variants(
    State(state): State<AppState>,
    Path(product_id): Path<Uuid>,
    headers: HeaderMap,
    pagination: Result<Query<Pagination>, QueryRejection>,
) -> Result<Json<Vec<VariantResponse>>, ApiError> {
    let Query(pagination) = pagination.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let variants = state
        .catalog
        .list_variants(
            &actor,
            ProductId(product_id),
            pagination.limit,
            pagination.offset,
        )
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(variants.into_iter().map(variant_response).collect()))
}

async fn update_variant(
    State(state): State<AppState>,
    Path((product_id, variant_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    payload: Result<Json<VariantRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let options = payload
        .options
        .into_iter()
        .map(|option| VariantOption::new(&option.name, &option.value))
        .collect();
    state
        .catalog
        .update_variant(
            &actor,
            ProductId(product_id),
            VariantId(variant_id),
            &payload.sku,
            options,
        )
        .await
        .map_err(map_catalog_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn archive_variant(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    state
        .catalog
        .archive_variant(&actor, VariantId(variant_id))
        .await
        .map_err(map_catalog_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn create_category(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<CategoryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<IdResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let id = state
        .catalog
        .create_category(
            &actor,
            &payload.name,
            payload.slug.as_deref(),
            payload.parent_category_id.map(CategoryId),
        )
        .await
        .map_err(map_catalog_error)?;
    Ok((StatusCode::CREATED, Json(IdResponse { id: id.0 })))
}

async fn update_category(
    State(state): State<AppState>,
    Path(category_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<CategoryUpdateRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    state
        .catalog
        .update_category(
            &actor,
            CategoryId(category_id),
            &payload.name,
            payload.slug.as_deref(),
            payload.parent_category_id.map(CategoryId),
        )
        .await
        .map_err(map_catalog_error)?;
    Ok(StatusCode::NO_CONTENT)
}

fn deserialize_nullable_uuid<'de, D>(deserializer: D) -> Result<Option<Uuid>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<Uuid>::deserialize(deserializer)
}

async fn delete_category(
    State(state): State<AppState>,
    Path(category_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    state
        .catalog
        .delete_category(&actor, CategoryId(category_id))
        .await
        .map_err(map_catalog_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_price(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<PriceRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    state
        .pricing
        .set_price(&actor, VariantId(variant_id), payload.amount, Currency::Brl)
        .await
        .map_err(map_pricing_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_price(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<PriceResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let price = state
        .pricing
        .get_price(&actor, VariantId(variant_id))
        .await
        .map_err(map_pricing_error)?;
    Ok(Json(PriceResponse {
        variant_id: price.variant_id().0,
        amount: price.amount(),
        currency: price.currency().code(),
    }))
}

fn product_response(product: CatalogProductSummary) -> ProductResponse {
    ProductResponse {
        id: product.id.0,
        name: product.name,
        slug: product.slug,
        status: match product.status {
            ProductStatus::Draft => "draft",
            ProductStatus::Active => "active",
            ProductStatus::Archived => "archived",
        },
        variant_count: product.variant_count,
    }
}

fn category_response(category: CatalogCategorySummary) -> CategoryResponse {
    CategoryResponse {
        id: category.id.0,
        name: category.name,
        slug: category.slug,
        parent_category_id: category.parent_category_id.map(|id| id.0),
    }
}

fn variant_response(variant: CatalogVariantSummary) -> VariantResponse {
    VariantResponse {
        id: variant.id.0,
        product_id: variant.product_id.0,
        sku: variant.sku,
        status: match variant.status {
            VariantStatus::Active => "active",
            VariantStatus::Archived => "archived",
        },
        options: variant
            .options
            .into_iter()
            .map(|option| VariantOptionResponse {
                name: option.name().to_owned(),
                value: option.value().to_owned(),
            })
            .collect(),
    }
}

fn default_limit() -> u32 {
    25
}

fn map_catalog_error(error: CatalogApplicationError) -> ApiError {
    let error = match error {
        CatalogApplicationError::Validation => ApplicationError::Validation,
        CatalogApplicationError::Unauthenticated => ApplicationError::Unauthenticated,
        CatalogApplicationError::Forbidden => ApplicationError::Forbidden,
        CatalogApplicationError::NotFound => ApplicationError::NotFound,
        CatalogApplicationError::Conflict => ApplicationError::Conflict,
        CatalogApplicationError::DuplicateSku => {
            return ApiError::refined(
                ApplicationError::Conflict,
                "duplicate_sku",
                "A variant with this SKU already exists.",
            );
        }
        CatalogApplicationError::DuplicateVariantCombination => {
            return ApiError::refined(
                ApplicationError::Conflict,
                "duplicate_variant_combination",
                "Another variant of this product already has these options.",
            );
        }
        CatalogApplicationError::Storage => ApplicationError::Unavailable,
    };
    error.into()
}

fn map_pricing_error(error: PricingApplicationError) -> ApiError {
    let error = match error {
        PricingApplicationError::Validation => ApplicationError::Validation,
        PricingApplicationError::Unauthenticated => ApplicationError::Unauthenticated,
        PricingApplicationError::Forbidden => ApplicationError::Forbidden,
        PricingApplicationError::NotFound => ApplicationError::NotFound,
        PricingApplicationError::Conflict => ApplicationError::Conflict,
        PricingApplicationError::Storage => ApplicationError::Unavailable,
    };
    error.into()
}
