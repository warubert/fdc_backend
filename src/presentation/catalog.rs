use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    catalog::{
        CATALOG_CURRENCY, CategoryId, Price, ProductId, ProductPackage, ProductStatus, VariantId,
        VariantOption, VariantStatus,
        application::{
            CatalogApplicationError, CatalogCategorySummary, CatalogProductSummary,
            CatalogVariantSummary, OptionColorInput, PackageInput, ProductInput, VariantCostInput,
            VariantCostReport, VariantInput, VariantPhotoRecord,
        },
        photos::VariantPhotoId,
    },
    materials::MaterialId,
    media::{PHOTO_MAX_BYTES, PhotoMetadata},
    presentation::{api_error::ApiError, identity::authenticated_session},
};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{
        DefaultBodyLimit, Path, Query, State,
        rejection::{BytesRejection, JsonRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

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
            "/api/v1/admin/catalog/variants/{variant_id}/costs",
            get(get_variant_costs).put(set_variant_costs),
        )
        .route(
            "/api/v1/admin/catalog/products/{product_id}/photo",
            get(product_photo_content)
                .put(set_product_photo)
                .layer(DefaultBodyLimit::max(PHOTO_MAX_BYTES))
                .delete(delete_product_photo),
        )
        .route(
            "/api/v1/admin/catalog/variants/{variant_id}/photos",
            get(list_variant_photos)
                .post(upload_variant_photo)
                .layer(DefaultBodyLimit::max(PHOTO_MAX_BYTES))
                .put(reorder_variant_photos),
        )
        .route(
            "/api/v1/admin/catalog/variants/{variant_id}/photos/{photo_id}",
            get(variant_photo_content).delete(delete_variant_photo),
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

/// Criação e substituição completa: `description` e `price` ausentes ou `null` ficam vazios.
#[derive(Deserialize)]
struct ProductRequest {
    name: String,
    slug: Option<String>,
    #[serde(default)]
    description: Option<String>,
    /// BRL como string decimal com até duas casas; números JSON são recusados.
    #[serde(default)]
    price: Option<String>,
    /// Ausente vale `true`.
    #[serde(default)]
    requires_height: Option<bool>,
    /// Ausente ou `null` apaga peso e medidas (ADR-039).
    #[serde(default)]
    package: Option<PackageBody>,
}

/// Peso e medidas de uma unidade embalada; os quatro campos são obrigatórios.
#[derive(Clone, Copy, Deserialize, Serialize)]
struct PackageBody {
    weight_grams: i64,
    height_cm: i64,
    width_cm: i64,
    length_cm: i64,
}

impl From<PackageBody> for PackageInput {
    fn from(package: PackageBody) -> Self {
        Self {
            weight_grams: package.weight_grams,
            height_cm: package.height_cm,
            width_cm: package.width_cm,
            length_cm: package.length_cm,
        }
    }
}

impl From<ProductPackage> for PackageBody {
    fn from(package: ProductPackage) -> Self {
        Self {
            weight_grams: package.weight_grams().into(),
            height_cm: package.height_cm().into(),
            width_cm: package.width_cm().into(),
            length_cm: package.length_cm().into(),
        }
    }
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
    name: String,
    sku: String,
    options: Vec<VariantOptionRequest>,
    /// Preço próprio opcional em BRL; ausente ou `null` usa o preço do produto.
    #[serde(default)]
    price: Option<String>,
}

#[derive(Deserialize)]
struct VariantOptionRequest {
    name: String,
    value: String,
    /// Ausente mantém o tom que o produto já tem; `null` apaga (ADR-040).
    #[serde(default, deserialize_with = "deserialize_present")]
    color: Option<Option<String>>,
}

/// Distingue o campo ausente (`None`) do enviado como `null` (`Some(None)`).
fn deserialize_present<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

fn variant_options(options: &[VariantOptionRequest]) -> Vec<VariantOption> {
    options
        .iter()
        .map(|option| VariantOption::new(&option.name, &option.value))
        .collect()
}

fn option_colors(options: &[VariantOptionRequest]) -> Vec<OptionColorInput<'_>> {
    options
        .iter()
        .filter_map(|option| {
            option.color.as_ref().map(|color| OptionColorInput {
                name: &option.name,
                value: &option.value,
                color: color.as_deref(),
            })
        })
        .collect()
}

/// Substituição completa da lista de materiais e dos custos (ADR-027, ciclo R5). Valores são
/// strings decimais; números JSON são recusados.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VariantCostRequest {
    materials: Vec<VariantMaterialRequest>,
    labor_cost: String,
    machine_cost: String,
    loss_percent: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VariantMaterialRequest {
    material_id: Uuid,
    quantity: String,
}

#[derive(Serialize)]
struct VariantCostResponse {
    variant_id: Uuid,
    currency: &'static str,
    materials: Vec<VariantCostLineResponse>,
    labor_cost: String,
    machine_cost: String,
    loss_percent: String,
    materials_cost: Option<String>,
    loss_cost: Option<String>,
    total_cost: Option<String>,
    effective_price: Option<String>,
    margin: Option<String>,
    margin_percent: Option<String>,
    materials_without_cost: Vec<Uuid>,
}

#[derive(Serialize)]
struct VariantCostLineResponse {
    material_id: Uuid,
    material_name: Option<String>,
    base_unit: Option<String>,
    quantity: String,
    /// BRL por unidade-base, com seis casas.
    unit_cost: Option<String>,
    cost: Option<String>,
}

/// Nova ordem das fotos da variante: todas as fotos atuais, cada uma uma vez (ciclo R6).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PhotoOrderRequest {
    photo_ids: Vec<Uuid>,
}

#[derive(Serialize)]
struct VariantPhotoResponse {
    id: Uuid,
    variant_id: Uuid,
    content_type: &'static str,
    size_bytes: u32,
    /// Posição na lista; a foto 0 é a principal.
    position: u32,
    created_at: String,
}

impl From<VariantPhotoRecord> for VariantPhotoResponse {
    fn from(photo: VariantPhotoRecord) -> Self {
        Self {
            id: photo.id.0,
            variant_id: photo.variant_id.0,
            content_type: photo.format.content_type(),
            size_bytes: photo.size_bytes,
            position: photo.position,
            created_at: photo.created_at,
        }
    }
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
    description: Option<String>,
    price: Option<String>,
    currency: &'static str,
    status: &'static str,
    variant_count: u64,
    /// Foto opcional (ciclo R8); `null` sem foto. O conteúdo fica em `GET .../photo`.
    photo: Option<ProductPhotoResponse>,
    requires_height: bool,
    package: Option<PackageBody>,
}

#[derive(Serialize)]
struct ProductPhotoResponse {
    content_type: &'static str,
    size_bytes: u32,
    updated_at: String,
}

impl From<PhotoMetadata> for ProductPhotoResponse {
    fn from(photo: PhotoMetadata) -> Self {
        Self {
            content_type: photo.format.content_type(),
            size_bytes: photo.size_bytes,
            updated_at: photo.updated_at,
        }
    }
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
    color: Option<String>,
}

#[derive(Serialize)]
struct VariantResponse {
    id: Uuid,
    product_id: Uuid,
    name: String,
    sku: String,
    status: &'static str,
    options: Vec<VariantOptionResponse>,
    price: Option<String>,
    effective_price: Option<String>,
    currency: &'static str,
    /// Saldo atual no Inventory (ADR-027, ciclo R4).
    stock_quantity: i64,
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
    let price = parse_price(payload.price.as_deref())?;
    let id = state
        .catalog
        .create_product(
            &actor,
            ProductInput {
                name: &payload.name,
                slug: payload.slug.as_deref(),
                description: payload.description.as_deref(),
                price,
                requires_height: payload.requires_height,
                package: payload.package.map(Into::into),
            },
        )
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
    let price = parse_price(payload.price.as_deref())?;
    state
        .catalog
        .update_product(
            &actor,
            ProductId(product_id),
            ProductInput {
                name: &payload.name,
                slug: payload.slug.as_deref(),
                description: payload.description.as_deref(),
                price,
                requires_height: payload.requires_height,
                package: payload.package.map(Into::into),
            },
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
    let price = parse_price(payload.price.as_deref())?;
    let id = state
        .catalog
        .create_variant(
            &actor,
            ProductId(product_id),
            VariantInput {
                name: &payload.name,
                sku: &payload.sku,
                options: variant_options(&payload.options),
                colors: option_colors(&payload.options),
                price,
            },
        )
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
    let price = parse_price(payload.price.as_deref())?;
    state
        .catalog
        .update_variant(
            &actor,
            ProductId(product_id),
            VariantId(variant_id),
            VariantInput {
                name: &payload.name,
                sku: &payload.sku,
                options: variant_options(&payload.options),
                colors: option_colors(&payload.options),
                price,
            },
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

async fn get_variant_costs(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<VariantCostResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let report = state
        .catalog
        .variant_costs(&actor, VariantId(variant_id))
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(variant_cost_response(report)))
}

async fn set_variant_costs(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<VariantCostRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let decimal = |value: &str| {
        Decimal::from_str_exact(value).map_err(|_| ApiError::from(ApplicationError::Validation))
    };
    let materials = payload
        .materials
        .iter()
        .map(|material| {
            Ok((
                MaterialId(material.material_id),
                decimal(&material.quantity)?,
            ))
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    let input = VariantCostInput {
        materials,
        labor_cost: decimal(&payload.labor_cost)?,
        machine_cost: decimal(&payload.machine_cost)?,
        loss_percent: decimal(&payload.loss_percent)?,
    };
    state
        .catalog
        .set_variant_costs(&actor, VariantId(variant_id), input)
        .await
        .map_err(map_catalog_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Envia ou substitui a foto do produto (ciclo R8). O corpo é o próprio arquivo; o formato é
/// reconhecido pela assinatura, não pelo `Content-Type`.
async fn set_product_photo(
    State(state): State<AppState>,
    Path(product_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Bytes, BytesRejection>,
) -> Result<Json<ProductPhotoResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let bytes = payload.map_err(|rejection| {
        if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
            map_catalog_error(CatalogApplicationError::PhotoTooLarge)
        } else {
            ApiError::from(ApplicationError::Validation)
        }
    })?;
    let photo = state
        .catalog
        .set_product_photo(&actor, ProductId(product_id), Vec::from(bytes))
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(photo.into()))
}

async fn product_photo_content(
    State(state): State<AppState>,
    Path(product_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let content = state
        .catalog
        .product_photo_content(&actor, ProductId(product_id))
        .await
        .map_err(map_catalog_error)?;
    Ok((
        [
            (header::CONTENT_TYPE, content.format.content_type()),
            // A URL é fixa e a foto pode ser trocada: o navegador não reusa a cópia sem revalidar.
            (header::CACHE_CONTROL, "private, no-cache"),
        ],
        content.bytes,
    )
        .into_response())
}

async fn delete_product_photo(
    State(state): State<AppState>,
    Path(product_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    state
        .catalog
        .delete_product_photo(&actor, ProductId(product_id))
        .await
        .map_err(map_catalog_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_variant_photos(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Vec<VariantPhotoResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let photos = state
        .catalog
        .list_variant_photos(&actor, VariantId(variant_id))
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(photos.into_iter().map(Into::into).collect()))
}

/// O corpo é o próprio arquivo; o formato é reconhecido pela assinatura, não pelo `Content-Type`.
async fn upload_variant_photo(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Bytes, BytesRejection>,
) -> Result<(StatusCode, Json<VariantPhotoResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let bytes = payload.map_err(|rejection| {
        if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
            map_catalog_error(CatalogApplicationError::PhotoTooLarge)
        } else {
            ApiError::from(ApplicationError::Validation)
        }
    })?;
    let photo = state
        .catalog
        .upload_variant_photo(&actor, VariantId(variant_id), Vec::from(bytes))
        .await
        .map_err(map_catalog_error)?;
    Ok((StatusCode::CREATED, Json(photo.into())))
}

async fn variant_photo_content(
    State(state): State<AppState>,
    Path((variant_id, photo_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let content = state
        .catalog
        .variant_photo_content(&actor, VariantId(variant_id), VariantPhotoId(photo_id))
        .await
        .map_err(map_catalog_error)?;
    Ok((
        [
            (header::CONTENT_TYPE, content.format.content_type()),
            (header::CACHE_CONTROL, "private, max-age=3600"),
        ],
        content.bytes,
    )
        .into_response())
}

async fn reorder_variant_photos(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<PhotoOrderRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    state
        .catalog
        .reorder_variant_photos(
            &actor,
            VariantId(variant_id),
            payload.photo_ids.into_iter().map(VariantPhotoId).collect(),
        )
        .await
        .map_err(map_catalog_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_variant_photo(
    State(state): State<AppState>,
    Path((variant_id, photo_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    state
        .catalog
        .delete_variant_photo(&actor, VariantId(variant_id), VariantPhotoId(photo_id))
        .await
        .map_err(map_catalog_error)?;
    Ok(StatusCode::NO_CONTENT)
}

fn variant_cost_response(report: VariantCostReport) -> VariantCostResponse {
    let breakdown = report.breakdown;
    let money = |amount: Decimal| amount.to_string();
    VariantCostResponse {
        variant_id: report.variant_id.0,
        currency: CATALOG_CURRENCY,
        materials: breakdown
            .lines
            .into_iter()
            .map(|line| {
                let info = report.materials.get(&line.material_id);
                VariantCostLineResponse {
                    material_id: line.material_id.0,
                    material_name: info.map(|info| info.name.clone()),
                    base_unit: info.map(|info| info.base_unit.clone()),
                    quantity: line.quantity.normalize().to_string(),
                    unit_cost: line.unit_cost.map(|cost| {
                        let mut cost = cost;
                        cost.rescale(6);
                        cost.to_string()
                    }),
                    cost: line.cost.map(money),
                }
            })
            .collect(),
        labor_cost: money(breakdown.labor_cost),
        machine_cost: money(breakdown.machine_cost),
        loss_percent: money(report.sheet.loss_percent().amount()),
        materials_cost: breakdown.materials_cost.map(money),
        loss_cost: breakdown.loss_cost.map(money),
        total_cost: breakdown.total_cost.map(money),
        effective_price: report.effective_price.map(price_text),
        margin: breakdown.margin.map(money),
        margin_percent: breakdown.margin_percent.map(money),
        materials_without_cost: breakdown
            .materials_without_cost
            .into_iter()
            .map(|id| id.0)
            .collect(),
    }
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

fn product_response(product: CatalogProductSummary) -> ProductResponse {
    ProductResponse {
        id: product.id.0,
        name: product.name,
        slug: product.slug,
        description: product.description,
        price: product.price.map(price_text),
        currency: CATALOG_CURRENCY,
        status: match product.status {
            ProductStatus::Draft => "draft",
            ProductStatus::Active => "active",
            ProductStatus::Archived => "archived",
        },
        variant_count: product.variant_count,
        photo: product.photo.map(Into::into),
        requires_height: product.requires_height,
        package: product.package.map(Into::into),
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
        name: variant.name,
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
                color: option.color().map(|color| color.as_str().to_owned()),
            })
            .collect(),
        price: variant.price.map(price_text),
        effective_price: variant.effective_price.map(price_text),
        currency: CATALOG_CURRENCY,
        stock_quantity: variant.stock_quantity,
    }
}

/// Converte a string decimal exata do contrato; a escala e o sinal são validados no domínio.
fn parse_price(value: Option<&str>) -> Result<Option<Decimal>, ApiError> {
    value
        .map(Decimal::from_str_exact)
        .transpose()
        .map_err(|_| ApplicationError::Validation.into())
}

/// BRL sempre com duas casas, por exemplo `"89.90"`.
fn price_text(price: Price) -> String {
    price.amount().to_string()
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
        CatalogApplicationError::ProductNeedsPrice => {
            return ApiError::refined(
                ApplicationError::Validation,
                "product_needs_price",
                "Every active variant needs a price, or the product needs a price, before activation.",
            );
        }
        CatalogApplicationError::PhotoTooLarge => {
            return ApiError::refined(
                ApplicationError::Validation,
                "photo_too_large",
                "The photo exceeds the maximum size of 5 MiB.",
            );
        }
        CatalogApplicationError::UnsupportedPhotoType => {
            return ApiError::refined(
                ApplicationError::Validation,
                "unsupported_photo_type",
                "The photo must be a JPEG, PNG or WebP image.",
            );
        }
        CatalogApplicationError::PhotoLimitReached => {
            return ApiError::refined(
                ApplicationError::Conflict,
                "photo_limit_reached",
                "The variant already has the maximum number of photos.",
            );
        }
        CatalogApplicationError::ActiveVariantNeedsPrice => {
            return ApiError::refined(
                ApplicationError::Conflict,
                "active_variant_needs_price",
                "An active product cannot have an active variant without a price.",
            );
        }
        CatalogApplicationError::Storage => ApplicationError::Unavailable,
    };
    error.into()
}
