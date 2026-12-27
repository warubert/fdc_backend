use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    materials::{
        MaterialCategoryId, MaterialId, MaterialStatus, MaterialUnitCost, UnitConversion,
        UnitDimension, UnitOfMeasure,
        application::{
            MaterialCategorySummary, MaterialDetails, MaterialSummary, MaterialUnitSummary,
            MaterialsApplicationError,
        },
    },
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
    routing::get,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/materials/units", get(list_units))
        .route(
            "/api/v1/admin/materials/categories",
            get(list_categories).post(create_category),
        )
        .route(
            "/api/v1/admin/materials/categories/{category_id}",
            axum::routing::put(update_category).delete(delete_category),
        )
        .route(
            "/api/v1/admin/materials",
            get(list_materials).post(create_material),
        )
        .route(
            "/api/v1/admin/materials/{material_id}",
            get(get_material).put(update_material),
        )
        .route(
            "/api/v1/admin/materials/{material_id}/status",
            axum::routing::put(set_material_status),
        )
        .route(
            "/api/v1/admin/materials/{material_id}/unit-cost",
            axum::routing::put(set_material_unit_cost),
        )
        .route(
            "/api/v1/admin/materials/{material_id}/photo",
            get(material_photo_content)
                .put(set_material_photo)
                .layer(DefaultBodyLimit::max(PHOTO_MAX_BYTES))
                .delete(delete_material_photo),
        )
        .route(
            "/api/v1/admin/materials/{material_id}/conversions",
            get(list_conversions).post(create_conversion),
        )
        .route(
            "/api/v1/admin/materials/{material_id}/conversions/{unit_code}",
            axum::routing::delete(delete_conversion),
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
struct MaterialListQuery {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
    status: Option<MaterialStatusRequestValue>,
}

#[derive(Deserialize)]
struct CategoryRequest {
    name: String,
}

#[derive(Deserialize)]
struct MaterialCreateRequest {
    name: String,
    category_id: Uuid,
    base_unit: String,
}

#[derive(Deserialize)]
struct MaterialUpdateRequest {
    name: String,
    category_id: Uuid,
}

#[derive(Deserialize)]
struct MaterialStatusRequest {
    status: MaterialStatusRequestValue,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum MaterialStatusRequestValue {
    Active,
    Inactive,
}

#[derive(Deserialize)]
struct ConversionRequest {
    unit_code: String,
}

#[derive(Serialize)]
struct CategoryResponse {
    id: Uuid,
    name: String,
}

#[derive(Serialize)]
struct UnitResponse {
    code: &'static str,
    name: &'static str,
    dimension: &'static str,
    factor_to_reference: String,
}

#[derive(Serialize)]
struct MaterialResponse {
    id: Uuid,
    name: String,
    category_id: Uuid,
    category_name: String,
    base_unit: &'static str,
    status: &'static str,
    /// BRL por unidade-base, sempre com seis casas; `null` sem custo (ADR-027).
    unit_cost: Option<String>,
    unit_cost_updated_at: Option<String>,
    /// Foto opcional (ciclo R8); `null` sem foto. O conteúdo fica em `GET .../photo`.
    photo: Option<MaterialPhotoResponse>,
}

#[derive(Serialize)]
struct MaterialPhotoResponse {
    content_type: &'static str,
    size_bytes: u32,
    updated_at: String,
}

impl From<PhotoMetadata> for MaterialPhotoResponse {
    fn from(photo: PhotoMetadata) -> Self {
        Self {
            content_type: photo.format.content_type(),
            size_bytes: photo.size_bytes,
            updated_at: photo.updated_at,
        }
    }
}

/// `unit_cost` é obrigatório: string decimal ou `null` explícito para limpar.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MaterialUnitCostRequest {
    #[serde(deserialize_with = "required_nullable")]
    unit_cost: Option<String>,
}

/// Sem `default`, o serde exige a chave presente mesmo para `Option` com `deserialize_with`.
fn required_nullable<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer)
}

#[derive(Serialize)]
struct MaterialDetailsResponse {
    material: MaterialResponse,
    conversions: Vec<ConversionResponse>,
}

#[derive(Serialize)]
struct ConversionResponse {
    unit_code: &'static str,
    base_unit: &'static str,
    factor_to_base: String,
}

async fn list_units(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<UnitResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let units = state
        .materials
        .list_units(&actor)
        .await
        .map_err(map_materials_error)?;
    Ok(Json(
        units
            .into_iter()
            .map(|unit| {
                let summary = MaterialUnitSummary::from(unit);
                unit_response(summary)
            })
            .collect(),
    ))
}

async fn list_categories(
    State(state): State<AppState>,
    headers: HeaderMap,
    pagination: Result<Query<Pagination>, QueryRejection>,
) -> Result<Json<Vec<CategoryResponse>>, ApiError> {
    let Query(pagination) = pagination.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let categories = state
        .materials
        .list_categories(&actor, pagination.limit, pagination.offset)
        .await
        .map_err(map_materials_error)?;
    Ok(Json(
        categories.into_iter().map(category_response).collect(),
    ))
}

async fn create_category(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<CategoryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<CategoryResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let category = state
        .materials
        .create_category(&actor, &payload.name)
        .await
        .map_err(map_materials_error)?;
    Ok((StatusCode::CREATED, Json(category_response(category))))
}

async fn update_category(
    State(state): State<AppState>,
    Path(category_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<CategoryRequest>, JsonRejection>,
) -> Result<Json<CategoryResponse>, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let category_id = MaterialCategoryId(category_id);
    state
        .materials
        .update_category(&actor, category_id, &payload.name)
        .await
        .map_err(map_materials_error)?;
    Ok(Json(CategoryResponse {
        id: category_id.0,
        name: payload.name.trim().to_owned(),
    }))
}

async fn delete_category(
    State(state): State<AppState>,
    Path(category_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    state
        .materials
        .delete_category(&actor, MaterialCategoryId(category_id))
        .await
        .map_err(map_materials_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_materials(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<MaterialListQuery>, QueryRejection>,
) -> Result<Json<Vec<MaterialResponse>>, ApiError> {
    let Query(query) = query.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let materials = state
        .materials
        .list_materials(
            &actor,
            query.status.map(|status| match status {
                MaterialStatusRequestValue::Active => MaterialStatus::Active,
                MaterialStatusRequestValue::Inactive => MaterialStatus::Inactive,
            }),
            query.limit,
            query.offset,
        )
        .await
        .map_err(map_materials_error)?;
    Ok(Json(
        materials
            .into_iter()
            .map(material_summary_response)
            .collect(),
    ))
}

async fn get_material(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<MaterialDetailsResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let details = state
        .materials
        .get_material(&actor, MaterialId(material_id))
        .await
        .map_err(map_materials_error)?;
    Ok(Json(material_details_response(details)))
}

async fn create_material(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<MaterialCreateRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<MaterialDetailsResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let base_unit =
        UnitOfMeasure::from_code(&payload.base_unit).ok_or(ApplicationError::Validation)?;
    let id = state
        .materials
        .create_material(
            &actor,
            payload.name,
            MaterialCategoryId(payload.category_id),
            base_unit,
        )
        .await
        .map_err(map_materials_error)?;
    let details = state
        .materials
        .get_material(&actor, id)
        .await
        .map_err(map_materials_error)?;
    Ok((
        StatusCode::CREATED,
        Json(material_details_response(details)),
    ))
}

async fn update_material(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<MaterialUpdateRequest>, JsonRejection>,
) -> Result<Json<MaterialDetailsResponse>, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let material_id = MaterialId(material_id);
    state
        .materials
        .update_material(
            &actor,
            material_id,
            &payload.name,
            MaterialCategoryId(payload.category_id),
        )
        .await
        .map_err(map_materials_error)?;
    let details = state
        .materials
        .get_material(&actor, material_id)
        .await
        .map_err(map_materials_error)?;
    Ok(Json(material_details_response(details)))
}

/// Edição manual do custo unitário do material (ADR-027): `null` limpa o custo.
async fn set_material_unit_cost(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<MaterialUnitCostRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let unit_cost = payload
        .unit_cost
        .as_deref()
        .map(rust_decimal::Decimal::from_str_exact)
        .transpose()
        .map_err(|_| ApplicationError::Validation)?;
    state
        .materials
        .set_material_unit_cost(&actor, MaterialId(material_id), unit_cost)
        .await
        .map_err(map_materials_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Envia ou substitui a foto do material (ciclo R8). O corpo é o próprio arquivo; o formato é
/// reconhecido pela assinatura, não pelo `Content-Type`.
async fn set_material_photo(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Bytes, BytesRejection>,
) -> Result<Json<MaterialPhotoResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let bytes = payload.map_err(|rejection| {
        if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
            map_materials_error(MaterialsApplicationError::PhotoTooLarge)
        } else {
            ApiError::from(ApplicationError::Validation)
        }
    })?;
    let photo = state
        .materials
        .set_material_photo(&actor, MaterialId(material_id), Vec::from(bytes))
        .await
        .map_err(map_materials_error)?;
    Ok(Json(photo.into()))
}

async fn material_photo_content(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let content = state
        .materials
        .material_photo_content(&actor, MaterialId(material_id))
        .await
        .map_err(map_materials_error)?;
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

async fn delete_material_photo(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    state
        .materials
        .delete_material_photo(&actor, MaterialId(material_id))
        .await
        .map_err(map_materials_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_material_status(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<MaterialStatusRequest>, JsonRejection>,
) -> Result<Json<MaterialDetailsResponse>, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let status = match payload.status {
        MaterialStatusRequestValue::Active => MaterialStatus::Active,
        MaterialStatusRequestValue::Inactive => MaterialStatus::Inactive,
    };
    let material_id = MaterialId(material_id);
    state
        .materials
        .set_material_status(&actor, material_id, status)
        .await
        .map_err(map_materials_error)?;
    let details = state
        .materials
        .get_material(&actor, material_id)
        .await
        .map_err(map_materials_error)?;
    Ok(Json(material_details_response(details)))
}

async fn list_conversions(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Vec<ConversionResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let conversions = state
        .materials
        .list_conversions(&actor, MaterialId(material_id))
        .await
        .map_err(map_materials_error)?;
    Ok(Json(
        conversions.into_iter().map(conversion_response).collect(),
    ))
}

async fn create_conversion(
    State(state): State<AppState>,
    Path(material_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<ConversionRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<ConversionResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let unit = UnitOfMeasure::from_code(&payload.unit_code).ok_or(ApplicationError::Validation)?;
    let conversion = state
        .materials
        .add_conversion(&actor, MaterialId(material_id), unit)
        .await
        .map_err(map_materials_error)?;
    Ok((StatusCode::CREATED, Json(conversion_response(conversion))))
}

async fn delete_conversion(
    State(state): State<AppState>,
    Path((material_id, unit_code)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let unit = UnitOfMeasure::from_code(&unit_code).ok_or(ApplicationError::Validation)?;
    state
        .materials
        .delete_conversion(&actor, MaterialId(material_id), unit)
        .await
        .map_err(map_materials_error)?;
    Ok(StatusCode::NO_CONTENT)
}

fn category_response(category: MaterialCategorySummary) -> CategoryResponse {
    CategoryResponse {
        id: category.id.0,
        name: category.name,
    }
}

fn unit_response(summary: MaterialUnitSummary) -> UnitResponse {
    UnitResponse {
        code: summary.unit.code(),
        name: summary.unit.name(),
        dimension: dimension_key(summary.dimension),
        factor_to_reference: summary.factor_to_reference.to_string(),
    }
}

fn material_summary_response(material: MaterialSummary) -> MaterialResponse {
    MaterialResponse {
        id: material.id.0,
        name: material.name,
        category_id: material.category_id.0,
        category_name: material.category_name,
        base_unit: material.base_unit.code(),
        status: status_key(material.status),
        unit_cost: material.unit_cost.map(|cost| {
            let mut amount = cost.amount();
            amount.rescale(MaterialUnitCost::SCALE);
            amount.to_string()
        }),
        unit_cost_updated_at: material.unit_cost_updated_at,
        photo: material.photo.map(Into::into),
    }
}

fn material_details_response(details: MaterialDetails) -> MaterialDetailsResponse {
    MaterialDetailsResponse {
        material: material_summary_response(details.material),
        conversions: details
            .conversions
            .into_iter()
            .map(conversion_response)
            .collect(),
    }
}

fn conversion_response(conversion: UnitConversion) -> ConversionResponse {
    ConversionResponse {
        unit_code: conversion.unit().code(),
        base_unit: conversion.base_unit().code(),
        factor_to_base: conversion.factor().to_string(),
    }
}

fn dimension_key(dimension: UnitDimension) -> &'static str {
    dimension.key()
}

fn status_key(status: MaterialStatus) -> &'static str {
    match status {
        MaterialStatus::Active => "active",
        MaterialStatus::Inactive => "inactive",
    }
}

fn default_limit() -> u32 {
    25
}

fn map_materials_error(error: MaterialsApplicationError) -> ApiError {
    let error = match error {
        MaterialsApplicationError::PhotoTooLarge => {
            return ApiError::refined(
                ApplicationError::Validation,
                "photo_too_large",
                "The photo exceeds the maximum size of 5 MiB.",
            );
        }
        MaterialsApplicationError::UnsupportedPhotoType => {
            return ApiError::refined(
                ApplicationError::Validation,
                "unsupported_photo_type",
                "The photo must be a JPEG, PNG or WebP image.",
            );
        }
        MaterialsApplicationError::Validation => ApplicationError::Validation,
        MaterialsApplicationError::Unauthenticated => ApplicationError::Unauthenticated,
        MaterialsApplicationError::Forbidden => ApplicationError::Forbidden,
        MaterialsApplicationError::NotFound => ApplicationError::NotFound,
        MaterialsApplicationError::Conflict => ApplicationError::Conflict,
        MaterialsApplicationError::Storage => ApplicationError::Unavailable,
    };
    error.into()
}
