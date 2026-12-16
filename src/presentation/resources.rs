//! Rotas administrativas de Resources em `/api/v1/admin/resources` (ADR-019). Os handlers só
//! traduzem HTTP: autenticam (401), delegam a autorização (403), a validação (422) e as
//! regras (404/409) ao `ResourcesService`.

use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    identity::application::AuthenticatedSession,
    presentation::{api_error::ApiError, identity::authenticated_session},
    resources::{
        EmployeeId, HourlyRate, JobFunctionId, LaborRateId, MachineId, MachineRateId,
        ResourceStatus, WorkCenterId,
        application::{
            ConflictKind, EffectiveRate, EmployeeRecord, JobFunctionRecord, LaborRateRecord,
            MachineRateRecord, MachineRecord, ResourcesApplicationError, ResourcesOperation,
            WorkCenterRecord,
        },
    },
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
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/resources/work-centers",
            get(list_work_centers).post(create_work_center),
        )
        .route(
            "/api/v1/admin/resources/work-centers/{work_center_id}",
            get(get_work_center).put(update_work_center),
        )
        .route(
            "/api/v1/admin/resources/work-centers/{work_center_id}/status",
            put(set_work_center_status),
        )
        .route(
            "/api/v1/admin/resources/machines",
            get(list_machines).post(create_machine),
        )
        .route(
            "/api/v1/admin/resources/machines/{machine_id}",
            get(get_machine).put(update_machine),
        )
        .route(
            "/api/v1/admin/resources/machines/{machine_id}/status",
            put(set_machine_status),
        )
        .route(
            "/api/v1/admin/resources/job-functions",
            get(list_job_functions).post(create_job_function),
        )
        .route(
            "/api/v1/admin/resources/job-functions/{job_function_id}",
            get(get_job_function).put(update_job_function),
        )
        .route(
            "/api/v1/admin/resources/job-functions/{job_function_id}/status",
            put(set_job_function_status),
        )
        .route(
            "/api/v1/admin/resources/employees",
            get(list_employees).post(create_employee),
        )
        .route(
            "/api/v1/admin/resources/employees/{employee_id}",
            get(get_employee).put(update_employee),
        )
        .route(
            "/api/v1/admin/resources/employees/{employee_id}/status",
            put(set_employee_status),
        )
        .route(
            "/api/v1/admin/resources/work-centers/{work_center_id}/labor-rates",
            get(list_labor_rates).post(add_labor_rate),
        )
        .route(
            "/api/v1/admin/resources/work-centers/{work_center_id}/labor-rates/effective",
            get(effective_labor_rate),
        )
        .route(
            "/api/v1/admin/resources/work-centers/{work_center_id}/labor-rates/{rate_id}/cancel",
            post(cancel_labor_rate),
        )
        .route(
            "/api/v1/admin/resources/machines/{machine_id}/rates",
            get(list_machine_rates).post(add_machine_rate),
        )
        .route(
            "/api/v1/admin/resources/machines/{machine_id}/rates/effective",
            get(effective_machine_rate),
        )
        .route(
            "/api/v1/admin/resources/machines/{machine_id}/rates/{rate_id}/cancel",
            post(cancel_machine_rate),
        )
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StatusValue {
    Active,
    Inactive,
}

impl From<StatusValue> for ResourceStatus {
    fn from(value: StatusValue) -> Self {
        match value {
            StatusValue::Active => Self::Active,
            StatusValue::Inactive => Self::Inactive,
        }
    }
}

#[derive(Deserialize)]
struct StatusRequest {
    status: StatusValue,
}

#[derive(Deserialize)]
struct ListQuery {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
    status: Option<StatusValue>,
}

#[derive(Deserialize)]
struct MachineListQuery {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
    status: Option<StatusValue>,
    work_center_id: Option<Uuid>,
}

#[derive(Deserialize)]
struct WorkCenterRequest {
    name: String,
    code: String,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Deserialize)]
struct MachineRequest {
    name: String,
    code: String,
    work_center_id: Uuid,
}

#[derive(Deserialize)]
struct JobFunctionRequest {
    name: String,
}

/// Só nome, função e matrícula opcional; campos extras do corpo são ignorados.
#[derive(Deserialize)]
struct EmployeeRequest {
    name: String,
    job_function_id: Uuid,
    #[serde(default)]
    registration_code: Option<String>,
}

#[derive(Serialize)]
struct JobFunctionResponse {
    id: Uuid,
    name: String,
    status: &'static str,
    created_at: String,
    updated_at: String,
}

#[derive(Serialize)]
struct EmployeeResponse {
    id: Uuid,
    name: String,
    job_function_id: Uuid,
    job_function_name: String,
    registration_code: Option<String>,
    status: &'static str,
    created_at: String,
    updated_at: String,
}

#[derive(Serialize)]
struct WorkCenterResponse {
    id: Uuid,
    name: String,
    code: String,
    description: Option<String>,
    status: &'static str,
    created_at: String,
    updated_at: String,
}

#[derive(Serialize)]
struct MachineResponse {
    id: Uuid,
    name: String,
    code: String,
    work_center_id: Uuid,
    work_center_code: String,
    status: &'static str,
    created_at: String,
    updated_at: String,
}

#[derive(Deserialize)]
struct PageQuery {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

#[derive(Deserialize)]
struct EffectiveQuery {
    date: Option<String>,
}

/// Valores como texto decimal exato (no máximo 6 casas), nunca número JSON.
#[derive(Deserialize)]
struct LaborRateRequest {
    hourly_rate: String,
    effective_from: String,
}

/// `hourly_rate` não é aceito do cliente: é a soma dos componentes (campo extra ignorado).
#[derive(Deserialize)]
struct MachineRateRequest {
    depreciation_per_hour: String,
    energy_per_hour: String,
    maintenance_per_hour: String,
    effective_from: String,
}

#[derive(Serialize)]
struct LaborRateResponse {
    id: Uuid,
    work_center_id: Uuid,
    hourly_rate: String,
    currency: &'static str,
    time_unit: &'static str,
    effective_from: String,
    status: &'static str,
    created_at: String,
    cancelled_at: Option<String>,
}

#[derive(Serialize)]
struct MachineRateResponse {
    id: Uuid,
    machine_id: Uuid,
    depreciation_per_hour: String,
    energy_per_hour: String,
    maintenance_per_hour: String,
    hourly_rate: String,
    currency: &'static str,
    time_unit: &'static str,
    effective_from: String,
    status: &'static str,
    created_at: String,
    cancelled_at: Option<String>,
}

#[derive(Serialize)]
struct EffectiveRateResponse<T> {
    date: String,
    rate: Option<T>,
}

fn default_limit() -> u32 {
    25
}

/// Corpo ou consulta malformados: responde `403` quando falta permissão e `422` caso
/// contrário, preservando a ordem 401 → 403 → 422.
async fn rejected(
    state: &AppState,
    actor: &AuthenticatedSession,
    operation: ResourcesOperation,
) -> ApiError {
    match state.resources.authorize(actor, operation).await {
        Ok(_) => ApplicationError::Validation.into(),
        Err(error) => map_resources_error(error),
    }
}

async fn list_work_centers(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<Vec<WorkCenterResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(query)) = query else {
        return Err(rejected(&state, &actor, ResourcesOperation::ReadResources).await);
    };
    let records = state
        .resources
        .list_work_centers(
            &actor,
            query.status.map(ResourceStatus::from),
            query.limit,
            query.offset,
        )
        .await
        .map_err(map_resources_error)?;
    Ok(Json(
        records.into_iter().map(work_center_response).collect(),
    ))
}

async fn get_work_center(
    State(state): State<AppState>,
    Path(work_center_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<WorkCenterResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let record = state
        .resources
        .get_work_center(&actor, WorkCenterId(work_center_id))
        .await
        .map_err(map_resources_error)?;
    Ok(Json(work_center_response(record)))
}

async fn create_work_center(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<WorkCenterRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<WorkCenterResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ResourcesOperation::ManageResources).await);
    };
    let record = state
        .resources
        .create_work_center(
            &actor,
            &payload.name,
            &payload.code,
            payload.description.as_deref(),
        )
        .await
        .map_err(map_resources_error)?;
    Ok((StatusCode::CREATED, Json(work_center_response(record))))
}

async fn update_work_center(
    State(state): State<AppState>,
    Path(work_center_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<WorkCenterRequest>, JsonRejection>,
) -> Result<Json<WorkCenterResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ResourcesOperation::ManageResources).await);
    };
    let record = state
        .resources
        .update_work_center(
            &actor,
            WorkCenterId(work_center_id),
            &payload.name,
            &payload.code,
            payload.description.as_deref(),
        )
        .await
        .map_err(map_resources_error)?;
    Ok(Json(work_center_response(record)))
}

async fn set_work_center_status(
    State(state): State<AppState>,
    Path(work_center_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<StatusRequest>, JsonRejection>,
) -> Result<Json<WorkCenterResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ResourcesOperation::ManageResources).await);
    };
    let record = state
        .resources
        .set_work_center_status(&actor, WorkCenterId(work_center_id), payload.status.into())
        .await
        .map_err(map_resources_error)?;
    Ok(Json(work_center_response(record)))
}

async fn list_machines(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<MachineListQuery>, QueryRejection>,
) -> Result<Json<Vec<MachineResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(query)) = query else {
        return Err(rejected(&state, &actor, ResourcesOperation::ReadResources).await);
    };
    let records = state
        .resources
        .list_machines(
            &actor,
            query.status.map(ResourceStatus::from),
            query.work_center_id.map(WorkCenterId),
            query.limit,
            query.offset,
        )
        .await
        .map_err(map_resources_error)?;
    Ok(Json(records.into_iter().map(machine_response).collect()))
}

async fn get_machine(
    State(state): State<AppState>,
    Path(machine_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<MachineResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let record = state
        .resources
        .get_machine(&actor, MachineId(machine_id))
        .await
        .map_err(map_resources_error)?;
    Ok(Json(machine_response(record)))
}

async fn create_machine(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<MachineRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<MachineResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ResourcesOperation::ManageResources).await);
    };
    let record = state
        .resources
        .create_machine(
            &actor,
            &payload.name,
            &payload.code,
            WorkCenterId(payload.work_center_id),
        )
        .await
        .map_err(map_resources_error)?;
    Ok((StatusCode::CREATED, Json(machine_response(record))))
}

async fn update_machine(
    State(state): State<AppState>,
    Path(machine_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<MachineRequest>, JsonRejection>,
) -> Result<Json<MachineResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ResourcesOperation::ManageResources).await);
    };
    let record = state
        .resources
        .update_machine(
            &actor,
            MachineId(machine_id),
            &payload.name,
            &payload.code,
            WorkCenterId(payload.work_center_id),
        )
        .await
        .map_err(map_resources_error)?;
    Ok(Json(machine_response(record)))
}

async fn set_machine_status(
    State(state): State<AppState>,
    Path(machine_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<StatusRequest>, JsonRejection>,
) -> Result<Json<MachineResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ResourcesOperation::ManageResources).await);
    };
    let record = state
        .resources
        .set_machine_status(&actor, MachineId(machine_id), payload.status.into())
        .await
        .map_err(map_resources_error)?;
    Ok(Json(machine_response(record)))
}

async fn list_job_functions(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<Vec<JobFunctionResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(query)) = query else {
        return Err(rejected(&state, &actor, ResourcesOperation::ReadResources).await);
    };
    let records = state
        .resources
        .list_job_functions(
            &actor,
            query.status.map(ResourceStatus::from),
            query.limit,
            query.offset,
        )
        .await
        .map_err(map_resources_error)?;
    Ok(Json(
        records.into_iter().map(job_function_response).collect(),
    ))
}

async fn get_job_function(
    State(state): State<AppState>,
    Path(job_function_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<JobFunctionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let record = state
        .resources
        .get_job_function(&actor, JobFunctionId(job_function_id))
        .await
        .map_err(map_resources_error)?;
    Ok(Json(job_function_response(record)))
}

async fn create_job_function(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<JobFunctionRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<JobFunctionResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ResourcesOperation::ManageResources).await);
    };
    let record = state
        .resources
        .create_job_function(&actor, &payload.name)
        .await
        .map_err(map_resources_error)?;
    Ok((StatusCode::CREATED, Json(job_function_response(record))))
}

async fn update_job_function(
    State(state): State<AppState>,
    Path(job_function_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<JobFunctionRequest>, JsonRejection>,
) -> Result<Json<JobFunctionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ResourcesOperation::ManageResources).await);
    };
    let record = state
        .resources
        .update_job_function(&actor, JobFunctionId(job_function_id), &payload.name)
        .await
        .map_err(map_resources_error)?;
    Ok(Json(job_function_response(record)))
}

async fn set_job_function_status(
    State(state): State<AppState>,
    Path(job_function_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<StatusRequest>, JsonRejection>,
) -> Result<Json<JobFunctionResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ResourcesOperation::ManageResources).await);
    };
    let record = state
        .resources
        .set_job_function_status(
            &actor,
            JobFunctionId(job_function_id),
            payload.status.into(),
        )
        .await
        .map_err(map_resources_error)?;
    Ok(Json(job_function_response(record)))
}

async fn list_employees(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<Vec<EmployeeResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(query)) = query else {
        return Err(rejected(&state, &actor, ResourcesOperation::ReadEmployees).await);
    };
    let records = state
        .resources
        .list_employees(
            &actor,
            query.status.map(ResourceStatus::from),
            query.limit,
            query.offset,
        )
        .await
        .map_err(map_resources_error)?;
    Ok(Json(records.into_iter().map(employee_response).collect()))
}

async fn get_employee(
    State(state): State<AppState>,
    Path(employee_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<EmployeeResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let record = state
        .resources
        .get_employee(&actor, EmployeeId(employee_id))
        .await
        .map_err(map_resources_error)?;
    Ok(Json(employee_response(record)))
}

async fn create_employee(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<EmployeeRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<EmployeeResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ResourcesOperation::ManageEmployees).await);
    };
    let record = state
        .resources
        .create_employee(
            &actor,
            &payload.name,
            payload.registration_code.as_deref(),
            JobFunctionId(payload.job_function_id),
        )
        .await
        .map_err(map_resources_error)?;
    Ok((StatusCode::CREATED, Json(employee_response(record))))
}

async fn update_employee(
    State(state): State<AppState>,
    Path(employee_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<EmployeeRequest>, JsonRejection>,
) -> Result<Json<EmployeeResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ResourcesOperation::ManageEmployees).await);
    };
    let record = state
        .resources
        .update_employee(
            &actor,
            EmployeeId(employee_id),
            &payload.name,
            payload.registration_code.as_deref(),
            JobFunctionId(payload.job_function_id),
        )
        .await
        .map_err(map_resources_error)?;
    Ok(Json(employee_response(record)))
}

async fn set_employee_status(
    State(state): State<AppState>,
    Path(employee_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<StatusRequest>, JsonRejection>,
) -> Result<Json<EmployeeResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ResourcesOperation::ManageEmployees).await);
    };
    let record = state
        .resources
        .set_employee_status(&actor, EmployeeId(employee_id), payload.status.into())
        .await
        .map_err(map_resources_error)?;
    Ok(Json(employee_response(record)))
}

fn job_function_response(record: JobFunctionRecord) -> JobFunctionResponse {
    let function = record.job_function;
    JobFunctionResponse {
        id: function.id().0,
        name: function.name().to_owned(),
        status: function.status().key(),
        created_at: record.created_at,
        updated_at: record.updated_at,
    }
}

fn employee_response(record: EmployeeRecord) -> EmployeeResponse {
    let employee = record.employee;
    EmployeeResponse {
        id: employee.id().0,
        name: employee.name().to_owned(),
        job_function_id: employee.job_function_id().0,
        job_function_name: record.job_function_name,
        registration_code: employee
            .registration_code()
            .map(|code| code.as_str().to_owned()),
        status: employee.status().key(),
        created_at: record.created_at,
        updated_at: record.updated_at,
    }
}

fn work_center_response(record: WorkCenterRecord) -> WorkCenterResponse {
    let center = record.work_center;
    WorkCenterResponse {
        id: center.id().0,
        name: center.name().to_owned(),
        code: center.code().as_str().to_owned(),
        description: center.description().map(str::to_owned),
        status: center.status().key(),
        created_at: record.created_at,
        updated_at: record.updated_at,
    }
}

fn machine_response(record: MachineRecord) -> MachineResponse {
    let machine = record.machine;
    MachineResponse {
        id: machine.id().0,
        name: machine.name().to_owned(),
        code: machine.code().as_str().to_owned(),
        work_center_id: machine.work_center_id().0,
        work_center_code: record.work_center_code,
        status: machine.status().key(),
        created_at: record.created_at,
        updated_at: record.updated_at,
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

fn format_rate(rate: HourlyRate) -> String {
    rate.value().normalize().to_string()
}

const fn rate_status(cancelled_at: Option<&String>) -> &'static str {
    if cancelled_at.is_some() {
        "cancelled"
    } else {
        "active"
    }
}

fn labor_rate_response(record: LaborRateRecord) -> LaborRateResponse {
    LaborRateResponse {
        id: record.id.0,
        work_center_id: record.work_center_id.0,
        hourly_rate: format_rate(record.hourly_rate),
        currency: "BRL",
        time_unit: "hour",
        effective_from: record.effective_from.to_string(),
        status: rate_status(record.cancelled_at.as_ref()),
        created_at: record.created_at,
        cancelled_at: record.cancelled_at,
    }
}

fn machine_rate_response(record: MachineRateRecord) -> MachineRateResponse {
    MachineRateResponse {
        id: record.id.0,
        machine_id: record.machine_id.0,
        depreciation_per_hour: format_rate(record.composition.depreciation()),
        energy_per_hour: format_rate(record.composition.energy()),
        maintenance_per_hour: format_rate(record.composition.maintenance()),
        hourly_rate: format_rate(record.composition.total()),
        currency: "BRL",
        time_unit: "hour",
        effective_from: record.effective_from.to_string(),
        status: rate_status(record.cancelled_at.as_ref()),
        created_at: record.created_at,
        cancelled_at: record.cancelled_at,
    }
}

fn effective_response<T, R>(
    effective: EffectiveRate<T>,
    map: impl FnOnce(T) -> R,
) -> EffectiveRateResponse<R> {
    EffectiveRateResponse {
        date: effective.date.to_string(),
        rate: effective.rate.map(map),
    }
}

async fn list_labor_rates(
    State(state): State<AppState>,
    Path(work_center_id): Path<Uuid>,
    headers: HeaderMap,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Vec<LaborRateResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(query)) = query else {
        return Err(rejected(&state, &actor, ResourcesOperation::ReadRates).await);
    };
    let records = state
        .resources
        .list_labor_rates(
            &actor,
            WorkCenterId(work_center_id),
            query.limit,
            query.offset,
        )
        .await
        .map_err(map_resources_error)?;
    Ok(Json(records.into_iter().map(labor_rate_response).collect()))
}

async fn add_labor_rate(
    State(state): State<AppState>,
    Path(work_center_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<LaborRateRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<LaborRateResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ResourcesOperation::ManageRates).await);
    };
    let record = state
        .resources
        .add_labor_rate(
            &actor,
            WorkCenterId(work_center_id),
            idempotency_key(&headers),
            &payload.hourly_rate,
            &payload.effective_from,
        )
        .await
        .map_err(map_resources_error)?;
    Ok((StatusCode::CREATED, Json(labor_rate_response(record))))
}

async fn effective_labor_rate(
    State(state): State<AppState>,
    Path(work_center_id): Path<Uuid>,
    headers: HeaderMap,
    query: Result<Query<EffectiveQuery>, QueryRejection>,
) -> Result<Json<EffectiveRateResponse<LaborRateResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(query)) = query else {
        return Err(rejected(&state, &actor, ResourcesOperation::ReadRates).await);
    };
    let effective = state
        .resources
        .effective_labor_rate(&actor, WorkCenterId(work_center_id), query.date.as_deref())
        .await
        .map_err(map_resources_error)?;
    Ok(Json(effective_response(effective, labor_rate_response)))
}

async fn cancel_labor_rate(
    State(state): State<AppState>,
    Path((work_center_id, rate_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<LaborRateResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let record = state
        .resources
        .cancel_labor_rate(&actor, WorkCenterId(work_center_id), LaborRateId(rate_id))
        .await
        .map_err(map_resources_error)?;
    Ok(Json(labor_rate_response(record)))
}

async fn list_machine_rates(
    State(state): State<AppState>,
    Path(machine_id): Path<Uuid>,
    headers: HeaderMap,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Vec<MachineRateResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(query)) = query else {
        return Err(rejected(&state, &actor, ResourcesOperation::ReadRates).await);
    };
    let records = state
        .resources
        .list_machine_rates(&actor, MachineId(machine_id), query.limit, query.offset)
        .await
        .map_err(map_resources_error)?;
    Ok(Json(
        records.into_iter().map(machine_rate_response).collect(),
    ))
}

async fn add_machine_rate(
    State(state): State<AppState>,
    Path(machine_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<MachineRateRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<MachineRateResponse>), ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Json(payload)) = payload else {
        return Err(rejected(&state, &actor, ResourcesOperation::ManageRates).await);
    };
    let record = state
        .resources
        .add_machine_rate(
            &actor,
            MachineId(machine_id),
            idempotency_key(&headers),
            &payload.depreciation_per_hour,
            &payload.energy_per_hour,
            &payload.maintenance_per_hour,
            &payload.effective_from,
        )
        .await
        .map_err(map_resources_error)?;
    Ok((StatusCode::CREATED, Json(machine_rate_response(record))))
}

async fn effective_machine_rate(
    State(state): State<AppState>,
    Path(machine_id): Path<Uuid>,
    headers: HeaderMap,
    query: Result<Query<EffectiveQuery>, QueryRejection>,
) -> Result<Json<EffectiveRateResponse<MachineRateResponse>>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let Ok(Query(query)) = query else {
        return Err(rejected(&state, &actor, ResourcesOperation::ReadRates).await);
    };
    let effective = state
        .resources
        .effective_machine_rate(&actor, MachineId(machine_id), query.date.as_deref())
        .await
        .map_err(map_resources_error)?;
    Ok(Json(effective_response(effective, machine_rate_response)))
}

async fn cancel_machine_rate(
    State(state): State<AppState>,
    Path((machine_id, rate_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<MachineRateResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let record = state
        .resources
        .cancel_machine_rate(&actor, MachineId(machine_id), MachineRateId(rate_id))
        .await
        .map_err(map_resources_error)?;
    Ok(Json(machine_rate_response(record)))
}

fn map_resources_error(error: ResourcesApplicationError) -> ApiError {
    let error = match error {
        ResourcesApplicationError::Validation => ApplicationError::Validation,
        ResourcesApplicationError::Unauthenticated => ApplicationError::Unauthenticated,
        ResourcesApplicationError::Forbidden => ApplicationError::Forbidden,
        ResourcesApplicationError::NotFound => ApplicationError::NotFound,
        ResourcesApplicationError::Storage => ApplicationError::Unavailable,
        ResourcesApplicationError::Conflict(kind) => {
            let (code, message) = conflict_detail(kind);
            return ApiError::refined(ApplicationError::Conflict, code, message);
        }
    };
    error.into()
}

const fn conflict_detail(kind: ConflictKind) -> (&'static str, &'static str) {
    match kind {
        ConflictKind::DuplicateCode => (
            "duplicate_code",
            "A resource with this code already exists.",
        ),
        ConflictKind::DuplicateName => (
            "duplicate_name",
            "A job function with this name already exists.",
        ),
        ConflictKind::DuplicateRegistrationCode => (
            "duplicate_registration_code",
            "An employee with this registration code already exists.",
        ),
        ConflictKind::InactiveReference => {
            ("inactive_reference", "The referenced resource is inactive.")
        }
        ConflictKind::InactiveResource => (
            "inactive_resource",
            "Rates cannot be added to an inactive resource.",
        ),
        ConflictKind::RateNotAfterLatest => (
            "rate_not_after_latest",
            "The rate must start after the latest non-cancelled rate.",
        ),
        ConflictKind::RateBeforeToday => (
            "rate_before_today",
            "A rate adjustment cannot start before today (UTC).",
        ),
        ConflictKind::RateAlreadyEffective => (
            "rate_already_effective",
            "A rate that is already in effect cannot be cancelled.",
        ),
        ConflictKind::IdempotencyKeyReused => (
            "idempotency_key_reused",
            "This Idempotency-Key was already used with different data.",
        ),
    }
}
