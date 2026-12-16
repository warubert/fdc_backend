//! Rotas administrativas de Product Engineering em `/api/v1/admin/engineering` (ADR-021). Os
//! handlers só traduzem HTTP: autenticam (401), delegam a autorização (403), a validação (422)
//! e as regras (404/409) ao `EngineeringService`.

use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    catalog::VariantId,
    engineering::{
        RoutingOperation, SpecificationItem, SpecificationVersionId, VersionNotes,
        application::{
            ConflictKind, ContentInput, EngineeringApplicationError, EngineeringOperation,
            ItemInput, OperationInput, ValidationKind, VersionRecord, VersionSummaryRecord,
        },
    },
    identity::application::AuthenticatedSession,
    presentation::{api_error::ApiError, identity::authenticated_session},
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/engineering/variants/{variant_id}/specification-versions",
            get(list_versions).post(create_version),
        )
        .route(
            "/api/v1/admin/engineering/variants/{variant_id}/specification-versions/current",
            get(current_version),
        )
        .route(
            "/api/v1/admin/engineering/specification-versions/{version_id}",
            get(get_version).put(replace_content).delete(delete_version),
        )
        .route(
            "/api/v1/admin/engineering/specification-versions/{version_id}/approve",
            post(approve_version),
        )
        .route(
            "/api/v1/admin/engineering/specification-versions/{version_id}/obsolete",
            post(make_obsolete),
        )
}

#[derive(Deserialize)]
struct CreateVersionRequest {
    #[serde(default)]
    source_version_id: Option<Uuid>,
    #[serde(default)]
    notes: Option<String>,
}

#[derive(Deserialize)]
struct RevisionRequest {
    revision: i64,
}

#[derive(Deserialize)]
struct ReplaceContentRequest {
    revision: i64,
    #[serde(default)]
    notes: Option<String>,
    items: Vec<ItemRequest>,
    operations: Vec<OperationRequest>,
}

#[derive(Deserialize)]
struct ItemRequest {
    material_id: Uuid,
    kind: String,
    quantity: String,
    unit: String,
    planned_loss_percent: String,
}

#[derive(Deserialize)]
struct OperationRequest {
    sequence: i64,
    name: String,
    work_center_id: Uuid,
    #[serde(default)]
    machine_id: Option<Uuid>,
    setup_minutes: String,
    run_minutes_per_unit: String,
}

#[derive(Serialize)]
struct VersionResponse {
    id: Uuid,
    variant_id: Uuid,
    version_number: u32,
    status: &'static str,
    revision: u32,
    origin: &'static str,
    source_version_id: Option<Uuid>,
    notes: Option<String>,
    created_by: Uuid,
    created_at: String,
    approved_by: Option<Uuid>,
    approved_at: Option<String>,
    obsoleted_by: Option<Uuid>,
    obsoleted_at: Option<String>,
    items: Vec<ItemResponse>,
    operations: Vec<OperationResponse>,
}

#[derive(Serialize)]
struct VersionSummaryResponse {
    id: Uuid,
    variant_id: Uuid,
    version_number: u32,
    status: &'static str,
    revision: u32,
    origin: &'static str,
    source_version_id: Option<Uuid>,
    notes: Option<String>,
    created_by: Uuid,
    created_at: String,
    approved_by: Option<Uuid>,
    approved_at: Option<String>,
    obsoleted_by: Option<Uuid>,
    obsoleted_at: Option<String>,
}

#[derive(Serialize)]
struct CurrentVersionResponse {
    version: Option<VersionResponse>,
}

#[derive(Serialize)]
struct ItemResponse {
    position: usize,
    material_id: Uuid,
    kind: &'static str,
    quantity: String,
    unit: &'static str,
    base_unit: &'static str,
    base_quantity: String,
    planned_loss_percent: String,
    gross_base_quantity: String,
}

#[derive(Serialize)]
struct OperationResponse {
    sequence: u16,
    name: String,
    work_center_id: Uuid,
    machine_id: Option<Uuid>,
    setup_minutes: String,
    run_minutes_per_unit: String,
}

/// Decimal exato como string, sem zeros à direita e sem arredondar.
fn decimal(value: Decimal) -> String {
    value.normalize().to_string()
}

fn item_response(position: usize, item: &SpecificationItem) -> ItemResponse {
    ItemResponse {
        position,
        material_id: item.material_id().0,
        kind: item.kind().key(),
        quantity: decimal(item.quantity().value()),
        unit: item.unit().code(),
        base_unit: item.base_unit().code(),
        base_quantity: decimal(item.base_quantity()),
        planned_loss_percent: decimal(item.planned_loss().value()),
        gross_base_quantity: decimal(item.gross_base_quantity()),
    }
}

fn operation_response(operation: &RoutingOperation) -> OperationResponse {
    OperationResponse {
        sequence: operation.sequence().value(),
        name: operation.name().as_str().to_owned(),
        work_center_id: operation.work_center_id().0,
        machine_id: operation.machine_id().map(|machine| machine.0),
        setup_minutes: decimal(operation.setup_minutes().value()),
        run_minutes_per_unit: decimal(operation.run_minutes_per_unit().value()),
    }
}

fn version_response(record: VersionRecord) -> VersionResponse {
    let header = record.version.header();
    let content = record.version.content();
    VersionResponse {
        id: header.id.0,
        variant_id: header.variant_id.0,
        version_number: header.number.value(),
        status: header.status.key(),
        revision: header.revision.value(),
        origin: header.origin.key(),
        source_version_id: header.source_version_id.map(|source| source.0),
        notes: content.notes().map(VersionNotes::as_str).map(str::to_owned),
        created_by: header.created_by.0,
        created_at: record.timestamps.created_at,
        approved_by: header.approved_by.map(|user| user.0),
        approved_at: record.timestamps.approved_at,
        obsoleted_by: header.obsoleted_by.map(|user| user.0),
        obsoleted_at: record.timestamps.obsoleted_at,
        items: content
            .items()
            .iter()
            .enumerate()
            .map(|(index, item)| item_response(index + 1, item))
            .collect(),
        operations: content
            .operations()
            .iter()
            .map(operation_response)
            .collect(),
    }
}

fn summary_response(record: VersionSummaryRecord) -> VersionSummaryResponse {
    let header = record.header;
    VersionSummaryResponse {
        id: header.id.0,
        variant_id: header.variant_id.0,
        version_number: header.number.value(),
        status: header.status.key(),
        revision: header.revision.value(),
        origin: header.origin.key(),
        source_version_id: header.source_version_id.map(|source| source.0),
        notes: record
            .notes
            .as_ref()
            .map(VersionNotes::as_str)
            .map(str::to_owned),
        created_by: header.created_by.0,
        created_at: record.timestamps.created_at,
        approved_by: header.approved_by.map(|user| user.0),
        approved_at: record.timestamps.approved_at,
        obsoleted_by: header.obsoleted_by.map(|user| user.0),
        obsoleted_at: record.timestamps.obsoleted_at,
    }
}

/// Corpo ou consulta malformados: primeiro a autorização (401/403), depois `422`.
async fn rejected(
    state: &AppState,
    actor: &AuthenticatedSession,
    operation: EngineeringOperation,
) -> ApiError {
    match state.engineering.authorize(actor, operation).await {
        Ok(_) => ApplicationError::Validation.into(),
        Err(error) => map_engineering_error(error),
    }
}

/// `Idempotency-Key` ausente ou que não é UUID vira `None`; o caso de uso responde `422`
/// depois da autorização.
fn idempotency_key(headers: &HeaderMap) -> Option<Uuid> {
    headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value).ok())
}

async fn list_versions(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Vec<VersionSummaryResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(query)) = query else {
        return Err(rejected(&state, &actor, EngineeringOperation::Read).await);
    };
    let records = state
        .engineering
        .list_versions(&actor, VariantId(variant_id), query.limit, query.offset)
        .await
        .map_err(map_engineering_error)?;
    Ok(Json(records.into_iter().map(summary_response).collect()))
}

async fn current_version(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<CurrentVersionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let record = state
        .engineering
        .current_version(&actor, VariantId(variant_id))
        .await
        .map_err(map_engineering_error)?;
    Ok(Json(CurrentVersionResponse {
        version: record.map(version_response),
    }))
}

async fn create_version(
    State(state): State<AppState>,
    Path(variant_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<CreateVersionRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<VersionResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, EngineeringOperation::Manage).await);
    };
    let record = state
        .engineering
        .create_version(
            &actor,
            VariantId(variant_id),
            idempotency_key(&headers),
            payload.source_version_id,
            payload.notes.as_deref(),
        )
        .await
        .map_err(map_engineering_error)?;
    Ok((StatusCode::CREATED, Json(version_response(record))))
}

async fn get_version(
    State(state): State<AppState>,
    Path(version_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<VersionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let record = state
        .engineering
        .get_version(&actor, SpecificationVersionId(version_id))
        .await
        .map_err(map_engineering_error)?;
    Ok(Json(version_response(record)))
}

async fn replace_content(
    State(state): State<AppState>,
    Path(version_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<ReplaceContentRequest>, JsonRejection>,
) -> Result<Json<VersionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, EngineeringOperation::Manage).await);
    };
    let input = ContentInput {
        revision: payload.revision,
        notes: payload.notes,
        items: payload
            .items
            .into_iter()
            .map(|item| ItemInput {
                material_id: item.material_id,
                kind: item.kind,
                quantity: item.quantity,
                unit: item.unit,
                planned_loss_percent: item.planned_loss_percent,
            })
            .collect(),
        operations: payload
            .operations
            .into_iter()
            .map(|operation| OperationInput {
                sequence: operation.sequence,
                name: operation.name,
                work_center_id: operation.work_center_id,
                machine_id: operation.machine_id,
                setup_minutes: operation.setup_minutes,
                run_minutes_per_unit: operation.run_minutes_per_unit,
            })
            .collect(),
    };
    let record = state
        .engineering
        .replace_content(&actor, SpecificationVersionId(version_id), input)
        .await
        .map_err(map_engineering_error)?;
    Ok(Json(version_response(record)))
}

async fn approve_version(
    State(state): State<AppState>,
    Path(version_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<RevisionRequest>, JsonRejection>,
) -> Result<Json<VersionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, EngineeringOperation::Manage).await);
    };
    let record = state
        .engineering
        .approve(&actor, SpecificationVersionId(version_id), payload.revision)
        .await
        .map_err(map_engineering_error)?;
    Ok(Json(version_response(record)))
}

async fn make_obsolete(
    State(state): State<AppState>,
    Path(version_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<VersionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let record = state
        .engineering
        .make_obsolete(&actor, SpecificationVersionId(version_id))
        .await
        .map_err(map_engineering_error)?;
    Ok(Json(version_response(record)))
}

async fn delete_version(
    State(state): State<AppState>,
    Path(version_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    state
        .engineering
        .delete_draft(&actor, SpecificationVersionId(version_id))
        .await
        .map_err(map_engineering_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct PageQuery {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

fn default_limit() -> u32 {
    25
}

fn map_engineering_error(error: EngineeringApplicationError) -> ApiError {
    let error = match error {
        EngineeringApplicationError::Validation(ValidationKind::General) => {
            ApplicationError::Validation
        }
        EngineeringApplicationError::Validation(kind) => {
            let (code, message) = validation_detail(kind);
            return ApiError::refined(ApplicationError::Validation, code, message);
        }
        EngineeringApplicationError::Unauthenticated => ApplicationError::Unauthenticated,
        EngineeringApplicationError::Forbidden => ApplicationError::Forbidden,
        EngineeringApplicationError::NotFound => ApplicationError::NotFound,
        EngineeringApplicationError::Storage => ApplicationError::Unavailable,
        EngineeringApplicationError::Conflict(kind) => {
            let (code, message) = conflict_detail(kind);
            return ApiError::refined(ApplicationError::Conflict, code, message);
        }
    };
    error.into()
}

const fn validation_detail(kind: ValidationKind) -> (&'static str, &'static str) {
    match kind {
        ValidationKind::General => ("validation_error", "The request is invalid."),
        ValidationKind::DuplicateMaterial => (
            "duplicate_material",
            "A material appears more than once in the version.",
        ),
        ValidationKind::DuplicateSequence => (
            "duplicate_sequence",
            "An operation sequence appears more than once in the version.",
        ),
        ValidationKind::QuantityPrecision => (
            "quantity_precision",
            "The quantity or its conversion to the base unit needs more than 6 decimal places.",
        ),
        ValidationKind::TooManyEntries => (
            "too_many_entries",
            "A version accepts at most 200 items and 100 operations.",
        ),
    }
}

const fn conflict_detail(kind: ConflictKind) -> (&'static str, &'static str) {
    match kind {
        ConflictKind::DraftAlreadyExists => (
            "draft_already_exists",
            "The variant already has an open draft.",
        ),
        ConflictKind::InvalidTransition => (
            "invalid_transition",
            "The version state does not allow this operation.",
        ),
        ConflictKind::StaleRevision => (
            "stale_revision",
            "The draft was changed; read it again before retrying.",
        ),
        ConflictKind::InactiveReference => (
            "inactive_reference",
            "A referenced material, work center or machine is inactive.",
        ),
        ConflictKind::ArchivedVariant => ("archived_variant", "The variant is archived."),
        ConflictKind::UnitNotAllowed => (
            "unit_not_allowed",
            "The unit is not allowed for the material.",
        ),
        ConflictKind::MachineWorkCenterMismatch => (
            "machine_work_center_mismatch",
            "The machine does not belong to the operation work center.",
        ),
        ConflictKind::IncompleteSpecification => (
            "incomplete_specification",
            "A version needs at least one item and one operation to be approved.",
        ),
        ConflictKind::IdempotencyKeyReused => (
            "idempotency_key_reused",
            "This Idempotency-Key was already used with a different request.",
        ),
    }
}
