//! Persistência PostgreSQL do contexto Resources. A auditoria usa o adapter explícito do
//! Identity (`record_audit_event_on_connection`) na mesma transação da mutação. Mensagens de
//! erro e logs nunca incluem nome ou matrícula de colaborador.

use super::{
    CivilDate, Employee, EmployeeFields, EmployeeId, HourlyRate, JobFunction, JobFunctionFields,
    JobFunctionId, LaborRateId, Machine, MachineFields, MachineId, MachineRateComposition,
    MachineRateId, RateSchedule, ResourceStatus, WorkCenter, WorkCenterFields, WorkCenterId,
    application::{
        ConflictKind, EmployeeRecord, JobFunctionRecord, LaborRateRecord, MachineRateRecord,
        MachineRecord, NewLaborRate, NewMachineRate, ResourcesRepository, ResourcesRepositoryError,
        WorkCenterRecord,
    },
};
use crate::identity::{TenantId, UserId, infrastructure::record_audit_event_on_connection};
use async_trait::async_trait;
use rust_decimal::Decimal;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use uuid::Uuid;

#[derive(Clone)]
pub struct PgResourcesRepository {
    pool: PgPool,
}

impl PgResourcesRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Registra um evento de auditoria só com IDs (nunca nome ou matrícula de colaborador).
async fn insert_resources_audit_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor_user_id: UserId,
    action: &str,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), ResourcesRepositoryError> {
    record_audit_event_on_connection(
        connection,
        tenant_id,
        actor_user_id,
        action,
        entity_type,
        entity_id,
    )
    .await
    .map_err(map_database_error)
}

/// Traduz violações de constraint para os conflitos do contrato; qualquer outra falha vira
/// `Storage`, sem expor SQL nem valores.
fn map_database_error(error: sqlx::Error) -> ResourcesRepositoryError {
    let Some(database_error) = error.as_database_error() else {
        return ResourcesRepositoryError::Storage;
    };
    match (
        database_error.code().as_deref(),
        database_error.constraint(),
    ) {
        (
            Some("23505"),
            Some(
                "resources_work_centers_tenant_code_unique"
                | "resources_machines_tenant_code_unique",
            ),
        ) => ResourcesRepositoryError::Conflict(ConflictKind::DuplicateCode),
        (Some("23505"), Some("resources_job_functions_tenant_name_unique")) => {
            ResourcesRepositoryError::Conflict(ConflictKind::DuplicateName)
        }
        (Some("23505"), Some("resources_employees_tenant_registration_unique")) => {
            ResourcesRepositoryError::Conflict(ConflictKind::DuplicateRegistrationCode)
        }
        (
            Some("23505"),
            Some(
                "resources_labor_rates_active_start_unique"
                | "resources_machine_rates_active_start_unique",
            ),
        ) => ResourcesRepositoryError::Conflict(ConflictKind::RateNotAfterLatest),
        (
            Some("23505"),
            Some(
                "resources_labor_rates_tenant_idempotency_unique"
                | "resources_machine_rates_tenant_idempotency_unique",
            ),
        ) => ResourcesRepositoryError::Conflict(ConflictKind::IdempotencyKeyReused),
        (Some("23503"), _) => ResourcesRepositoryError::NotFound,
        _ => ResourcesRepositoryError::Storage,
    }
}

fn parse_status(value: &str) -> Result<ResourceStatus, ResourcesRepositoryError> {
    ResourceStatus::from_key(value).ok_or(ResourcesRepositoryError::Storage)
}

macro_rules! timestamp_columns {
    ($alias:literal) => {
        concat!(
            "to_char(",
            $alias,
            ".created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, ",
            "to_char(",
            $alias,
            ".updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS updated_at"
        )
    };
}

macro_rules! work_center_select {
    () => {
        concat!(
            "SELECT w.id, w.tenant_id, w.name, w.code, w.description, w.status, ",
            timestamp_columns!("w"),
            " FROM resources_work_centers w"
        )
    };
}

macro_rules! machine_select {
    () => {
        concat!(
            "SELECT m.id, m.tenant_id, m.work_center_id, m.name, m.code, m.status, ",
            "w.code AS work_center_code, ",
            timestamp_columns!("m"),
            " FROM resources_machines m JOIN resources_work_centers w \
             ON w.tenant_id = m.tenant_id AND w.id = m.work_center_id"
        )
    };
}

fn work_center_record(row: &PgRow) -> Result<WorkCenterRecord, ResourcesRepositoryError> {
    let fields = WorkCenterFields::parse(
        row.try_get("name").map_err(map_database_error)?,
        row.try_get("code").map_err(map_database_error)?,
        row.try_get::<Option<&str>, _>("description")
            .map_err(map_database_error)?,
    )
    .map_err(|_| ResourcesRepositoryError::Storage)?;
    let status = parse_status(row.try_get("status").map_err(map_database_error)?)?;
    Ok(WorkCenterRecord {
        work_center: WorkCenter::restore(
            WorkCenterId(row.try_get("id").map_err(map_database_error)?),
            TenantId(row.try_get("tenant_id").map_err(map_database_error)?),
            fields,
            status,
        ),
        created_at: row.try_get("created_at").map_err(map_database_error)?,
        updated_at: row.try_get("updated_at").map_err(map_database_error)?,
    })
}

fn machine_record(row: &PgRow) -> Result<MachineRecord, ResourcesRepositoryError> {
    let fields = MachineFields::parse(
        row.try_get("name").map_err(map_database_error)?,
        row.try_get("code").map_err(map_database_error)?,
    )
    .map_err(|_| ResourcesRepositoryError::Storage)?;
    let status = parse_status(row.try_get("status").map_err(map_database_error)?)?;
    Ok(MachineRecord {
        machine: Machine::restore(
            MachineId(row.try_get("id").map_err(map_database_error)?),
            TenantId(row.try_get("tenant_id").map_err(map_database_error)?),
            fields,
            WorkCenterId(row.try_get("work_center_id").map_err(map_database_error)?),
            status,
        ),
        work_center_code: row
            .try_get("work_center_code")
            .map_err(map_database_error)?,
        created_at: row.try_get("created_at").map_err(map_database_error)?,
        updated_at: row.try_get("updated_at").map_err(map_database_error)?,
    })
}

async fn fetch_work_center(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    id: WorkCenterId,
) -> Result<WorkCenterRecord, ResourcesRepositoryError> {
    let row = sqlx::query(concat!(
        work_center_select!(),
        " WHERE w.tenant_id = $1 AND w.id = $2"
    ))
    .bind(tenant_id.0)
    .bind(id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    .ok_or(ResourcesRepositoryError::NotFound)?;
    work_center_record(&row)
}

/// Trava a linha do centro de trabalho e devolve seu estado atual.
async fn lock_work_center(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    id: WorkCenterId,
) -> Result<WorkCenterRecord, ResourcesRepositoryError> {
    let row = sqlx::query(concat!(
        work_center_select!(),
        " WHERE w.tenant_id = $1 AND w.id = $2 FOR UPDATE"
    ))
    .bind(tenant_id.0)
    .bind(id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    .ok_or(ResourcesRepositoryError::NotFound)?;
    work_center_record(&row)
}

/// Trava um centro que vai ser referenciado e exige que esteja ativo.
async fn lock_active_work_center(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    id: WorkCenterId,
) -> Result<(), ResourcesRepositoryError> {
    let center = lock_work_center(connection, tenant_id, id).await?;
    if center.work_center.status() != ResourceStatus::Active {
        return Err(ResourcesRepositoryError::Conflict(
            ConflictKind::InactiveReference,
        ));
    }
    Ok(())
}

async fn fetch_machine(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    id: MachineId,
) -> Result<MachineRecord, ResourcesRepositoryError> {
    let row = sqlx::query(concat!(
        machine_select!(),
        " WHERE m.tenant_id = $1 AND m.id = $2"
    ))
    .bind(tenant_id.0)
    .bind(id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    .ok_or(ResourcesRepositoryError::NotFound)?;
    machine_record(&row)
}

/// Trava a linha da máquina e devolve seu estado atual.
async fn lock_machine(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    id: MachineId,
) -> Result<MachineRecord, ResourcesRepositoryError> {
    let row = sqlx::query(concat!(
        machine_select!(),
        " WHERE m.tenant_id = $1 AND m.id = $2 FOR UPDATE OF m"
    ))
    .bind(tenant_id.0)
    .bind(id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    .ok_or(ResourcesRepositoryError::NotFound)?;
    machine_record(&row)
}

macro_rules! job_function_select {
    () => {
        concat!(
            "SELECT f.id, f.tenant_id, f.name, f.status, ",
            timestamp_columns!("f"),
            " FROM resources_job_functions f"
        )
    };
}

macro_rules! employee_select {
    () => {
        concat!(
            "SELECT e.id, e.tenant_id, e.job_function_id, e.name, e.registration_code, e.status, ",
            "f.name AS job_function_name, ",
            timestamp_columns!("e"),
            " FROM resources_employees e JOIN resources_job_functions f \
             ON f.tenant_id = e.tenant_id AND f.id = e.job_function_id"
        )
    };
}

fn job_function_record(row: &PgRow) -> Result<JobFunctionRecord, ResourcesRepositoryError> {
    let fields = JobFunctionFields::parse(row.try_get("name").map_err(map_database_error)?)
        .map_err(|_| ResourcesRepositoryError::Storage)?;
    let status = parse_status(row.try_get("status").map_err(map_database_error)?)?;
    Ok(JobFunctionRecord {
        job_function: JobFunction::restore(
            JobFunctionId(row.try_get("id").map_err(map_database_error)?),
            TenantId(row.try_get("tenant_id").map_err(map_database_error)?),
            fields,
            status,
        ),
        created_at: row.try_get("created_at").map_err(map_database_error)?,
        updated_at: row.try_get("updated_at").map_err(map_database_error)?,
    })
}

fn employee_record(row: &PgRow) -> Result<EmployeeRecord, ResourcesRepositoryError> {
    let fields = EmployeeFields::parse(
        row.try_get("name").map_err(map_database_error)?,
        row.try_get::<Option<&str>, _>("registration_code")
            .map_err(map_database_error)?,
    )
    .map_err(|_| ResourcesRepositoryError::Storage)?;
    let status = parse_status(row.try_get("status").map_err(map_database_error)?)?;
    Ok(EmployeeRecord {
        employee: Employee::restore(
            EmployeeId(row.try_get("id").map_err(map_database_error)?),
            TenantId(row.try_get("tenant_id").map_err(map_database_error)?),
            fields,
            JobFunctionId(row.try_get("job_function_id").map_err(map_database_error)?),
            status,
        ),
        job_function_name: row
            .try_get("job_function_name")
            .map_err(map_database_error)?,
        created_at: row.try_get("created_at").map_err(map_database_error)?,
        updated_at: row.try_get("updated_at").map_err(map_database_error)?,
    })
}

async fn fetch_job_function(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    id: JobFunctionId,
) -> Result<JobFunctionRecord, ResourcesRepositoryError> {
    let row = sqlx::query(concat!(
        job_function_select!(),
        " WHERE f.tenant_id = $1 AND f.id = $2"
    ))
    .bind(tenant_id.0)
    .bind(id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    .ok_or(ResourcesRepositoryError::NotFound)?;
    job_function_record(&row)
}

/// Trava a linha da função e devolve seu estado atual.
async fn lock_job_function(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    id: JobFunctionId,
) -> Result<JobFunctionRecord, ResourcesRepositoryError> {
    let row = sqlx::query(concat!(
        job_function_select!(),
        " WHERE f.tenant_id = $1 AND f.id = $2 FOR UPDATE"
    ))
    .bind(tenant_id.0)
    .bind(id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    .ok_or(ResourcesRepositoryError::NotFound)?;
    job_function_record(&row)
}

/// Trava uma função que vai ser referenciada e exige que esteja ativa.
async fn lock_active_job_function(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    id: JobFunctionId,
) -> Result<(), ResourcesRepositoryError> {
    let function = lock_job_function(connection, tenant_id, id).await?;
    if function.job_function.status() != ResourceStatus::Active {
        return Err(ResourcesRepositoryError::Conflict(
            ConflictKind::InactiveReference,
        ));
    }
    Ok(())
}

async fn fetch_employee(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    id: EmployeeId,
) -> Result<EmployeeRecord, ResourcesRepositoryError> {
    let row = sqlx::query(concat!(
        employee_select!(),
        " WHERE e.tenant_id = $1 AND e.id = $2"
    ))
    .bind(tenant_id.0)
    .bind(id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    .ok_or(ResourcesRepositoryError::NotFound)?;
    employee_record(&row)
}

/// Trava a linha do colaborador e devolve seu estado atual.
async fn lock_employee(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    id: EmployeeId,
) -> Result<EmployeeRecord, ResourcesRepositoryError> {
    let row = sqlx::query(concat!(
        employee_select!(),
        " WHERE e.tenant_id = $1 AND e.id = $2 FOR UPDATE OF e"
    ))
    .bind(tenant_id.0)
    .bind(id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_database_error)?
    .ok_or(ResourcesRepositoryError::NotFound)?;
    employee_record(&row)
}

/// Colunas comuns das taxas: datas civis como `AAAA-MM-DD` e instantes em UTC (ISO 8601).
macro_rules! rate_columns {
    () => {
        concat!(
            "to_char(r.effective_from, 'YYYY-MM-DD') AS effective_from, ",
            "to_char(r.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, ",
            "to_char(r.cancelled_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS cancelled_at"
        )
    };
}

macro_rules! labor_rate_select {
    () => {
        concat!(
            "SELECT r.id, r.work_center_id, r.hourly_rate, ",
            rate_columns!(),
            " FROM resources_labor_rates r"
        )
    };
}

macro_rules! machine_rate_select {
    () => {
        concat!(
            "SELECT r.id, r.machine_id, r.depreciation_per_hour, r.energy_per_hour, ",
            "r.maintenance_per_hour, ",
            rate_columns!(),
            " FROM resources_machine_rates r"
        )
    };
}

fn stored_date(value: &str) -> Result<CivilDate, ResourcesRepositoryError> {
    CivilDate::parse(value).map_err(|_| ResourcesRepositoryError::Storage)
}

fn stored_rate(row: &PgRow, column: &str) -> Result<HourlyRate, ResourcesRepositoryError> {
    let value: Decimal = row.try_get(column).map_err(map_database_error)?;
    HourlyRate::new(value).map_err(|_| ResourcesRepositoryError::Storage)
}

fn labor_rate_record(row: &PgRow) -> Result<LaborRateRecord, ResourcesRepositoryError> {
    Ok(LaborRateRecord {
        id: LaborRateId(row.try_get("id").map_err(map_database_error)?),
        work_center_id: WorkCenterId(row.try_get("work_center_id").map_err(map_database_error)?),
        hourly_rate: stored_rate(row, "hourly_rate")?,
        effective_from: stored_date(row.try_get("effective_from").map_err(map_database_error)?)?,
        created_at: row.try_get("created_at").map_err(map_database_error)?,
        cancelled_at: row.try_get("cancelled_at").map_err(map_database_error)?,
    })
}

fn machine_rate_record(row: &PgRow) -> Result<MachineRateRecord, ResourcesRepositoryError> {
    let composition = MachineRateComposition::new(
        stored_rate(row, "depreciation_per_hour")?,
        stored_rate(row, "energy_per_hour")?,
        stored_rate(row, "maintenance_per_hour")?,
    )
    .map_err(|_| ResourcesRepositoryError::Storage)?;
    Ok(MachineRateRecord {
        id: MachineRateId(row.try_get("id").map_err(map_database_error)?),
        machine_id: MachineId(row.try_get("machine_id").map_err(map_database_error)?),
        composition,
        effective_from: stored_date(row.try_get("effective_from").map_err(map_database_error)?)?,
        created_at: row.try_get("created_at").map_err(map_database_error)?,
        cancelled_at: row.try_get("cancelled_at").map_err(map_database_error)?,
    })
}

/// Inícios das taxas não canceladas de um recurso (SQL fixo por tabela).
async fn active_starts(
    connection: &mut PgConnection,
    statement: &'static str,
    tenant_id: TenantId,
    resource_id: Uuid,
) -> Result<Vec<CivilDate>, ResourcesRepositoryError> {
    let starts: Vec<String> = sqlx::query_scalar(statement)
        .bind(tenant_id.0)
        .bind(resource_id)
        .fetch_all(&mut *connection)
        .await
        .map_err(map_database_error)?;
    starts.iter().map(|start| stored_date(start)).collect()
}

async fn fetch_labor_rate(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    work_center_id: WorkCenterId,
    rate_id: LaborRateId,
    lock: bool,
) -> Result<LaborRateRecord, ResourcesRepositoryError> {
    let statement = if lock {
        concat!(
            labor_rate_select!(),
            " WHERE r.tenant_id = $1 AND r.work_center_id = $2 AND r.id = $3 FOR UPDATE"
        )
    } else {
        concat!(
            labor_rate_select!(),
            " WHERE r.tenant_id = $1 AND r.work_center_id = $2 AND r.id = $3"
        )
    };
    let row = sqlx::query(statement)
        .bind(tenant_id.0)
        .bind(work_center_id.0)
        .bind(rate_id.0)
        .fetch_optional(&mut *connection)
        .await
        .map_err(map_database_error)?
        .ok_or(ResourcesRepositoryError::NotFound)?;
    labor_rate_record(&row)
}

async fn fetch_machine_rate(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    machine_id: MachineId,
    rate_id: MachineRateId,
    lock: bool,
) -> Result<MachineRateRecord, ResourcesRepositoryError> {
    let statement = if lock {
        concat!(
            machine_rate_select!(),
            " WHERE r.tenant_id = $1 AND r.machine_id = $2 AND r.id = $3 FOR UPDATE"
        )
    } else {
        concat!(
            machine_rate_select!(),
            " WHERE r.tenant_id = $1 AND r.machine_id = $2 AND r.id = $3"
        )
    };
    let row = sqlx::query(statement)
        .bind(tenant_id.0)
        .bind(machine_id.0)
        .bind(rate_id.0)
        .fetch_optional(&mut *connection)
        .await
        .map_err(map_database_error)?
        .ok_or(ResourcesRepositoryError::NotFound)?;
    machine_rate_record(&row)
}

/// Estado de um centro de trabalho do tenant, travado com `FOR SHARE` até o fim da transação
/// (porta de leitura para Product Engineering, ADR-021).
/// Taxa de mão de obra vigente de um centro (porta de leitura para Costing, ADR-022).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EffectiveLaborRate {
    pub rate_id: LaborRateId,
    pub hourly_rate: Decimal,
    pub effective_from: CivilDate,
}

/// Taxa de máquina vigente com a composição (porta de leitura para Costing, ADR-022).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EffectiveMachineRate {
    pub rate_id: MachineRateId,
    pub hourly_rate: Decimal,
    pub depreciation_per_hour: Decimal,
    pub energy_per_hour: Decimal,
    pub maintenance_per_hour: Decimal,
    pub effective_from: CivilDate,
}

fn adapter_date(row: &PgRow) -> Result<CivilDate, sqlx::Error> {
    let text: String = row.try_get("effective_from")?;
    CivilDate::parse(&text).map_err(|_| sqlx::Error::Protocol("invalid rate date".to_owned()))
}

/// Taxas de mão de obra vigentes na data para os centros do tenant: a não cancelada de maior
/// início até a data (como `RateSchedule::effective_on`). Centro sem taxa vigente não aparece.
pub(crate) async fn labor_rates_effective_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    work_center_ids: &[WorkCenterId],
    date: CivilDate,
) -> Result<std::collections::HashMap<WorkCenterId, EffectiveLaborRate>, sqlx::Error> {
    let ids: Vec<Uuid> = work_center_ids.iter().map(|id| id.0).collect();
    let rows = sqlx::query(
        "SELECT DISTINCT ON (work_center_id) id, work_center_id, hourly_rate, \
         to_char(effective_from, 'YYYY-MM-DD') AS effective_from \
         FROM resources_labor_rates \
         WHERE tenant_id = $1 AND work_center_id = ANY($2) AND cancelled_at IS NULL \
           AND effective_from <= $3::date \
         ORDER BY work_center_id, effective_from DESC",
    )
    .bind(tenant_id.0)
    .bind(&ids)
    .bind(date.to_string())
    .fetch_all(&mut *connection)
    .await?;
    rows.iter()
        .map(|row| {
            Ok((
                WorkCenterId(row.try_get("work_center_id")?),
                EffectiveLaborRate {
                    rate_id: LaborRateId(row.try_get("id")?),
                    hourly_rate: row.try_get("hourly_rate")?,
                    effective_from: adapter_date(row)?,
                },
            ))
        })
        .collect()
}

/// Taxas de máquina vigentes na data para as máquinas do tenant (mesma regra de vigência).
pub(crate) async fn machine_rates_effective_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    machine_ids: &[MachineId],
    date: CivilDate,
) -> Result<std::collections::HashMap<MachineId, EffectiveMachineRate>, sqlx::Error> {
    let ids: Vec<Uuid> = machine_ids.iter().map(|id| id.0).collect();
    let rows = sqlx::query(
        "SELECT DISTINCT ON (machine_id) id, machine_id, hourly_rate, depreciation_per_hour, \
         energy_per_hour, maintenance_per_hour, \
         to_char(effective_from, 'YYYY-MM-DD') AS effective_from \
         FROM resources_machine_rates \
         WHERE tenant_id = $1 AND machine_id = ANY($2) AND cancelled_at IS NULL \
           AND effective_from <= $3::date \
         ORDER BY machine_id, effective_from DESC",
    )
    .bind(tenant_id.0)
    .bind(&ids)
    .bind(date.to_string())
    .fetch_all(&mut *connection)
    .await?;
    rows.iter()
        .map(|row| {
            Ok((
                MachineId(row.try_get("machine_id")?),
                EffectiveMachineRate {
                    rate_id: MachineRateId(row.try_get("id")?),
                    hourly_rate: row.try_get("hourly_rate")?,
                    depreciation_per_hour: row.try_get("depreciation_per_hour")?,
                    energy_per_hour: row.try_get("energy_per_hour")?,
                    maintenance_per_hour: row.try_get("maintenance_per_hour")?,
                    effective_from: adapter_date(row)?,
                },
            ))
        })
        .collect()
}

pub(crate) async fn work_center_status_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    work_center_id: WorkCenterId,
) -> Result<Option<ResourceStatus>, sqlx::Error> {
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM resources_work_centers WHERE tenant_id = $1 AND id = $2 FOR SHARE",
    )
    .bind(tenant_id.0)
    .bind(work_center_id.0)
    .fetch_optional(&mut *connection)
    .await?;
    status
        .map(|status| {
            ResourceStatus::from_key(&status)
                .ok_or_else(|| sqlx::Error::Protocol("unknown work center status".to_owned()))
        })
        .transpose()
}

/// Estado e centro de trabalho atual de uma máquina.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MachineProfile {
    pub status: ResourceStatus,
    pub work_center_id: WorkCenterId,
}

/// Perfil de uma máquina do tenant, travada com `FOR SHARE` até o fim da transação (porta de
/// leitura para Product Engineering, ADR-021).
pub(crate) async fn machine_profile_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    machine_id: MachineId,
) -> Result<Option<MachineProfile>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT status, work_center_id FROM resources_machines \
         WHERE tenant_id = $1 AND id = $2 FOR SHARE",
    )
    .bind(tenant_id.0)
    .bind(machine_id.0)
    .fetch_optional(&mut *connection)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let status: String = row.try_get("status")?;
    Ok(Some(MachineProfile {
        status: ResourceStatus::from_key(&status)
            .ok_or_else(|| sqlx::Error::Protocol("unknown machine status".to_owned()))?,
        work_center_id: WorkCenterId(row.try_get("work_center_id")?),
    }))
}

/// Estado de um colaborador e da sua função.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EmployeeProfile {
    pub status: ResourceStatus,
    pub job_function_status: ResourceStatus,
}

impl EmployeeProfile {
    /// Só colaborador ativo com função ativa pode ser referenciado em novos registros (ADR-019).
    pub const fn is_active(self) -> bool {
        matches!(
            (self.status, self.job_function_status),
            (ResourceStatus::Active, ResourceStatus::Active)
        )
    }
}

/// Perfil de um colaborador do tenant, com colaborador e função travados com `FOR SHARE` até o
/// fim da transação (porta de leitura para Production, Ciclo 21 research R9). Não expõe nome
/// nem matrícula.
pub(crate) async fn employee_profile_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    employee_id: EmployeeId,
) -> Result<Option<EmployeeProfile>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT e.status, f.status AS job_function_status \
         FROM resources_employees e \
         JOIN resources_job_functions f \
           ON f.tenant_id = e.tenant_id AND f.id = e.job_function_id \
         WHERE e.tenant_id = $1 AND e.id = $2 FOR SHARE OF e, f",
    )
    .bind(tenant_id.0)
    .bind(employee_id.0)
    .fetch_optional(&mut *connection)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let parse = |column: &str| -> Result<ResourceStatus, sqlx::Error> {
        let status: String = row.try_get(column)?;
        ResourceStatus::from_key(&status)
            .ok_or_else(|| sqlx::Error::Protocol("unknown employee status".to_owned()))
    };
    Ok(Some(EmployeeProfile {
        status: parse("status")?,
        job_function_status: parse("job_function_status")?,
    }))
}

#[async_trait]
impl ResourcesRepository for PgResourcesRepository {
    async fn list_work_centers(
        &self,
        tenant_id: TenantId,
        status: Option<ResourceStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<WorkCenterRecord>, ResourcesRepositoryError> {
        let rows = sqlx::query(concat!(
            work_center_select!(),
            " WHERE w.tenant_id = $1 AND ($2::text IS NULL OR w.status = $2) \
             ORDER BY lower(w.code), w.id LIMIT $3 OFFSET $4"
        ))
        .bind(tenant_id.0)
        .bind(status.map(ResourceStatus::key))
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_database_error)?;
        rows.iter().map(work_center_record).collect()
    }

    async fn get_work_center(
        &self,
        tenant_id: TenantId,
        id: WorkCenterId,
    ) -> Result<WorkCenterRecord, ResourcesRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        fetch_work_center(&mut connection, tenant_id, id).await
    }

    async fn create_work_center(
        &self,
        work_center: &WorkCenter,
        actor_user_id: UserId,
    ) -> Result<WorkCenterRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        sqlx::query(
            "INSERT INTO resources_work_centers (id, tenant_id, name, code, description, status) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(work_center.id().0)
        .bind(work_center.tenant_id().0)
        .bind(work_center.name())
        .bind(work_center.code().as_str())
        .bind(work_center.description())
        .bind(work_center.status().key())
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_resources_audit_on_connection(
            &mut transaction,
            work_center.tenant_id(),
            actor_user_id,
            "resources.work_center.created",
            "work_center",
            work_center.id().0,
        )
        .await?;
        let record =
            fetch_work_center(&mut transaction, work_center.tenant_id(), work_center.id()).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn update_work_center(
        &self,
        work_center: &WorkCenter,
        actor_user_id: UserId,
    ) -> Result<WorkCenterRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let updated = sqlx::query(
            "UPDATE resources_work_centers \
             SET name = $3, code = $4, description = $5, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(work_center.tenant_id().0)
        .bind(work_center.id().0)
        .bind(work_center.name())
        .bind(work_center.code().as_str())
        .bind(work_center.description())
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        if updated.rows_affected() == 0 {
            return Err(ResourcesRepositoryError::NotFound);
        }
        insert_resources_audit_on_connection(
            &mut transaction,
            work_center.tenant_id(),
            actor_user_id,
            "resources.work_center.updated",
            "work_center",
            work_center.id().0,
        )
        .await?;
        let record =
            fetch_work_center(&mut transaction, work_center.tenant_id(), work_center.id()).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn set_work_center_status(
        &self,
        tenant_id: TenantId,
        id: WorkCenterId,
        status: ResourceStatus,
        actor_user_id: UserId,
    ) -> Result<WorkCenterRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let mut record = lock_work_center(&mut transaction, tenant_id, id).await?;
        if !record.work_center.set_status(status) {
            transaction.commit().await.map_err(map_database_error)?;
            return Ok(record);
        }
        sqlx::query(
            "UPDATE resources_work_centers SET status = $3, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(id.0)
        .bind(status.key())
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_resources_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            "resources.work_center.status_changed",
            "work_center",
            id.0,
        )
        .await?;
        let record = fetch_work_center(&mut transaction, tenant_id, id).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn list_machines(
        &self,
        tenant_id: TenantId,
        status: Option<ResourceStatus>,
        work_center_id: Option<WorkCenterId>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MachineRecord>, ResourcesRepositoryError> {
        let rows = sqlx::query(concat!(
            machine_select!(),
            " WHERE m.tenant_id = $1 AND ($2::text IS NULL OR m.status = $2) \
             AND ($3::uuid IS NULL OR m.work_center_id = $3) \
             ORDER BY lower(m.code), m.id LIMIT $4 OFFSET $5"
        ))
        .bind(tenant_id.0)
        .bind(status.map(ResourceStatus::key))
        .bind(work_center_id.map(|id| id.0))
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_database_error)?;
        rows.iter().map(machine_record).collect()
    }

    async fn get_machine(
        &self,
        tenant_id: TenantId,
        id: MachineId,
    ) -> Result<MachineRecord, ResourcesRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        fetch_machine(&mut connection, tenant_id, id).await
    }

    async fn create_machine(
        &self,
        machine: &Machine,
        actor_user_id: UserId,
    ) -> Result<MachineRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        lock_active_work_center(
            &mut transaction,
            machine.tenant_id(),
            machine.work_center_id(),
        )
        .await?;
        sqlx::query(
            "INSERT INTO resources_machines (id, tenant_id, work_center_id, name, code, status) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(machine.id().0)
        .bind(machine.tenant_id().0)
        .bind(machine.work_center_id().0)
        .bind(machine.name())
        .bind(machine.code().as_str())
        .bind(machine.status().key())
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_resources_audit_on_connection(
            &mut transaction,
            machine.tenant_id(),
            actor_user_id,
            "resources.machine.created",
            "machine",
            machine.id().0,
        )
        .await?;
        let record = fetch_machine(&mut transaction, machine.tenant_id(), machine.id()).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn update_machine(
        &self,
        machine: &Machine,
        actor_user_id: UserId,
    ) -> Result<MachineRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let current = lock_machine(&mut transaction, machine.tenant_id(), machine.id()).await?;
        if current.machine.work_center_id() != machine.work_center_id() {
            lock_active_work_center(
                &mut transaction,
                machine.tenant_id(),
                machine.work_center_id(),
            )
            .await?;
        }
        sqlx::query(
            "UPDATE resources_machines \
             SET name = $3, code = $4, work_center_id = $5, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(machine.tenant_id().0)
        .bind(machine.id().0)
        .bind(machine.name())
        .bind(machine.code().as_str())
        .bind(machine.work_center_id().0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_resources_audit_on_connection(
            &mut transaction,
            machine.tenant_id(),
            actor_user_id,
            "resources.machine.updated",
            "machine",
            machine.id().0,
        )
        .await?;
        let record = fetch_machine(&mut transaction, machine.tenant_id(), machine.id()).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn set_machine_status(
        &self,
        tenant_id: TenantId,
        id: MachineId,
        status: ResourceStatus,
        actor_user_id: UserId,
    ) -> Result<MachineRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let mut record = lock_machine(&mut transaction, tenant_id, id).await?;
        if !record.machine.set_status(status) {
            transaction.commit().await.map_err(map_database_error)?;
            return Ok(record);
        }
        sqlx::query(
            "UPDATE resources_machines SET status = $3, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(id.0)
        .bind(status.key())
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_resources_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            "resources.machine.status_changed",
            "machine",
            id.0,
        )
        .await?;
        let record = fetch_machine(&mut transaction, tenant_id, id).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn list_job_functions(
        &self,
        tenant_id: TenantId,
        status: Option<ResourceStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<JobFunctionRecord>, ResourcesRepositoryError> {
        let rows = sqlx::query(concat!(
            job_function_select!(),
            " WHERE f.tenant_id = $1 AND ($2::text IS NULL OR f.status = $2) \
             ORDER BY lower(f.name), f.id LIMIT $3 OFFSET $4"
        ))
        .bind(tenant_id.0)
        .bind(status.map(ResourceStatus::key))
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_database_error)?;
        rows.iter().map(job_function_record).collect()
    }

    async fn get_job_function(
        &self,
        tenant_id: TenantId,
        id: JobFunctionId,
    ) -> Result<JobFunctionRecord, ResourcesRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        fetch_job_function(&mut connection, tenant_id, id).await
    }

    async fn create_job_function(
        &self,
        job_function: &JobFunction,
        actor_user_id: UserId,
    ) -> Result<JobFunctionRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        sqlx::query(
            "INSERT INTO resources_job_functions (id, tenant_id, name, status) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(job_function.id().0)
        .bind(job_function.tenant_id().0)
        .bind(job_function.name())
        .bind(job_function.status().key())
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_resources_audit_on_connection(
            &mut transaction,
            job_function.tenant_id(),
            actor_user_id,
            "resources.job_function.created",
            "job_function",
            job_function.id().0,
        )
        .await?;
        let record = fetch_job_function(
            &mut transaction,
            job_function.tenant_id(),
            job_function.id(),
        )
        .await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn update_job_function(
        &self,
        job_function: &JobFunction,
        actor_user_id: UserId,
    ) -> Result<JobFunctionRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let updated = sqlx::query(
            "UPDATE resources_job_functions SET name = $3, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(job_function.tenant_id().0)
        .bind(job_function.id().0)
        .bind(job_function.name())
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        if updated.rows_affected() == 0 {
            return Err(ResourcesRepositoryError::NotFound);
        }
        insert_resources_audit_on_connection(
            &mut transaction,
            job_function.tenant_id(),
            actor_user_id,
            "resources.job_function.updated",
            "job_function",
            job_function.id().0,
        )
        .await?;
        let record = fetch_job_function(
            &mut transaction,
            job_function.tenant_id(),
            job_function.id(),
        )
        .await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn set_job_function_status(
        &self,
        tenant_id: TenantId,
        id: JobFunctionId,
        status: ResourceStatus,
        actor_user_id: UserId,
    ) -> Result<JobFunctionRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let mut record = lock_job_function(&mut transaction, tenant_id, id).await?;
        if !record.job_function.set_status(status) {
            transaction.commit().await.map_err(map_database_error)?;
            return Ok(record);
        }
        sqlx::query(
            "UPDATE resources_job_functions SET status = $3, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(id.0)
        .bind(status.key())
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_resources_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            "resources.job_function.status_changed",
            "job_function",
            id.0,
        )
        .await?;
        let record = fetch_job_function(&mut transaction, tenant_id, id).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn list_employees(
        &self,
        tenant_id: TenantId,
        status: Option<ResourceStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<EmployeeRecord>, ResourcesRepositoryError> {
        let rows = sqlx::query(concat!(
            employee_select!(),
            " WHERE e.tenant_id = $1 AND ($2::text IS NULL OR e.status = $2) \
             ORDER BY lower(e.name), e.id LIMIT $3 OFFSET $4"
        ))
        .bind(tenant_id.0)
        .bind(status.map(ResourceStatus::key))
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_database_error)?;
        rows.iter().map(employee_record).collect()
    }

    async fn get_employee(
        &self,
        tenant_id: TenantId,
        id: EmployeeId,
    ) -> Result<EmployeeRecord, ResourcesRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        fetch_employee(&mut connection, tenant_id, id).await
    }

    async fn create_employee(
        &self,
        employee: &Employee,
        actor_user_id: UserId,
    ) -> Result<EmployeeRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        lock_active_job_function(
            &mut transaction,
            employee.tenant_id(),
            employee.job_function_id(),
        )
        .await?;
        sqlx::query(
            "INSERT INTO resources_employees \
             (id, tenant_id, job_function_id, name, registration_code, status) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(employee.id().0)
        .bind(employee.tenant_id().0)
        .bind(employee.job_function_id().0)
        .bind(employee.name())
        .bind(employee.registration_code().map(|code| code.as_str()))
        .bind(employee.status().key())
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_resources_audit_on_connection(
            &mut transaction,
            employee.tenant_id(),
            actor_user_id,
            "resources.employee.created",
            "employee",
            employee.id().0,
        )
        .await?;
        let record = fetch_employee(&mut transaction, employee.tenant_id(), employee.id()).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn update_employee(
        &self,
        employee: &Employee,
        actor_user_id: UserId,
    ) -> Result<EmployeeRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let current = lock_employee(&mut transaction, employee.tenant_id(), employee.id()).await?;
        if current.employee.job_function_id() != employee.job_function_id() {
            lock_active_job_function(
                &mut transaction,
                employee.tenant_id(),
                employee.job_function_id(),
            )
            .await?;
        }
        sqlx::query(
            "UPDATE resources_employees \
             SET name = $3, registration_code = $4, job_function_id = $5, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(employee.tenant_id().0)
        .bind(employee.id().0)
        .bind(employee.name())
        .bind(employee.registration_code().map(|code| code.as_str()))
        .bind(employee.job_function_id().0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_resources_audit_on_connection(
            &mut transaction,
            employee.tenant_id(),
            actor_user_id,
            "resources.employee.updated",
            "employee",
            employee.id().0,
        )
        .await?;
        let record = fetch_employee(&mut transaction, employee.tenant_id(), employee.id()).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn set_employee_status(
        &self,
        tenant_id: TenantId,
        id: EmployeeId,
        status: ResourceStatus,
        actor_user_id: UserId,
    ) -> Result<EmployeeRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        let mut record = lock_employee(&mut transaction, tenant_id, id).await?;
        if !record.employee.set_status(status) {
            transaction.commit().await.map_err(map_database_error)?;
            return Ok(record);
        }
        sqlx::query(
            "UPDATE resources_employees SET status = $3, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(id.0)
        .bind(status.key())
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_resources_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            "resources.employee.status_changed",
            "employee",
            id.0,
        )
        .await?;
        let record = fetch_employee(&mut transaction, tenant_id, id).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn append_labor_rate(
        &self,
        tenant_id: TenantId,
        rate: &NewLaborRate,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<LaborRateRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        // A trava no centro serializa as inclusões do mesmo recurso (SC-003).
        let center = lock_work_center(&mut transaction, tenant_id, rate.work_center_id).await?;
        let original = sqlx::query(concat!(
            labor_rate_select!(),
            " WHERE r.tenant_id = $1 AND r.idempotency_key = $2"
        ))
        .bind(tenant_id.0)
        .bind(rate.idempotency_key)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        if let Some(row) = original {
            let original = labor_rate_record(&row)?;
            return if rate.matches(&original) {
                Ok(original)
            } else {
                Err(ResourcesRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                ))
            };
        }
        if center.work_center.status() != ResourceStatus::Active {
            return Err(ResourcesRepositoryError::Domain(
                super::ResourcesError::InactiveResource,
            ));
        }
        let starts = active_starts(
            &mut transaction,
            "SELECT to_char(effective_from, 'YYYY-MM-DD') FROM resources_labor_rates \
             WHERE tenant_id = $1 AND work_center_id = $2 AND cancelled_at IS NULL",
            tenant_id,
            rate.work_center_id.0,
        )
        .await?;
        RateSchedule::validate_new_rate(&starts, rate.effective_from, today)
            .map_err(ResourcesRepositoryError::Domain)?;
        sqlx::query(
            "INSERT INTO resources_labor_rates \
             (id, tenant_id, work_center_id, hourly_rate, effective_from, idempotency_key, \
              created_by_user_id) \
             VALUES ($1, $2, $3, $4, $5::date, $6, $7)",
        )
        .bind(rate.id.0)
        .bind(tenant_id.0)
        .bind(rate.work_center_id.0)
        .bind(rate.hourly_rate.value())
        .bind(rate.effective_from.to_string())
        .bind(rate.idempotency_key)
        .bind(actor_user_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_resources_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            "resources.labor_rate.created",
            "labor_rate",
            rate.id.0,
        )
        .await?;
        let record = fetch_labor_rate(
            &mut transaction,
            tenant_id,
            rate.work_center_id,
            rate.id,
            false,
        )
        .await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn cancel_labor_rate(
        &self,
        tenant_id: TenantId,
        work_center_id: WorkCenterId,
        rate_id: LaborRateId,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<LaborRateRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        lock_work_center(&mut transaction, tenant_id, work_center_id).await?;
        let record =
            fetch_labor_rate(&mut transaction, tenant_id, work_center_id, rate_id, true).await?;
        if record.cancelled_at.is_some() {
            return Ok(record);
        }
        RateSchedule::ensure_cancellable(record.effective_from, today)
            .map_err(ResourcesRepositoryError::Domain)?;
        sqlx::query(
            "UPDATE resources_labor_rates SET cancelled_at = now(), cancelled_by_user_id = $4 \
             WHERE tenant_id = $1 AND work_center_id = $2 AND id = $3",
        )
        .bind(tenant_id.0)
        .bind(work_center_id.0)
        .bind(rate_id.0)
        .bind(actor_user_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_resources_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            "resources.labor_rate.cancelled",
            "labor_rate",
            rate_id.0,
        )
        .await?;
        let record =
            fetch_labor_rate(&mut transaction, tenant_id, work_center_id, rate_id, false).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn list_labor_rates(
        &self,
        tenant_id: TenantId,
        work_center_id: WorkCenterId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<LaborRateRecord>, ResourcesRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        fetch_work_center(&mut connection, tenant_id, work_center_id).await?;
        let rows = sqlx::query(concat!(
            labor_rate_select!(),
            " WHERE r.tenant_id = $1 AND r.work_center_id = $2 \
             ORDER BY r.effective_from, r.created_at, r.id LIMIT $3 OFFSET $4"
        ))
        .bind(tenant_id.0)
        .bind(work_center_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&mut *connection)
        .await
        .map_err(map_database_error)?;
        rows.iter().map(labor_rate_record).collect()
    }

    async fn labor_rate_history(
        &self,
        tenant_id: TenantId,
        work_center_id: WorkCenterId,
    ) -> Result<Vec<LaborRateRecord>, ResourcesRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        fetch_work_center(&mut connection, tenant_id, work_center_id).await?;
        let rows = sqlx::query(concat!(
            labor_rate_select!(),
            " WHERE r.tenant_id = $1 AND r.work_center_id = $2 ORDER BY r.effective_from, r.id"
        ))
        .bind(tenant_id.0)
        .bind(work_center_id.0)
        .fetch_all(&mut *connection)
        .await
        .map_err(map_database_error)?;
        rows.iter().map(labor_rate_record).collect()
    }

    async fn append_machine_rate(
        &self,
        tenant_id: TenantId,
        rate: &NewMachineRate,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<MachineRateRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        // A trava na máquina serializa as inclusões do mesmo recurso (SC-003).
        let machine = lock_machine(&mut transaction, tenant_id, rate.machine_id).await?;
        let original = sqlx::query(concat!(
            machine_rate_select!(),
            " WHERE r.tenant_id = $1 AND r.idempotency_key = $2"
        ))
        .bind(tenant_id.0)
        .bind(rate.idempotency_key)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        if let Some(row) = original {
            let original = machine_rate_record(&row)?;
            return if rate.matches(&original) {
                Ok(original)
            } else {
                Err(ResourcesRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                ))
            };
        }
        if machine.machine.status() != ResourceStatus::Active {
            return Err(ResourcesRepositoryError::Domain(
                super::ResourcesError::InactiveResource,
            ));
        }
        let starts = active_starts(
            &mut transaction,
            "SELECT to_char(effective_from, 'YYYY-MM-DD') FROM resources_machine_rates \
             WHERE tenant_id = $1 AND machine_id = $2 AND cancelled_at IS NULL",
            tenant_id,
            rate.machine_id.0,
        )
        .await?;
        RateSchedule::validate_new_rate(&starts, rate.effective_from, today)
            .map_err(ResourcesRepositoryError::Domain)?;
        sqlx::query(
            "INSERT INTO resources_machine_rates \
             (id, tenant_id, machine_id, depreciation_per_hour, energy_per_hour, \
              maintenance_per_hour, hourly_rate, effective_from, idempotency_key, \
              created_by_user_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8::date, $9, $10)",
        )
        .bind(rate.id.0)
        .bind(tenant_id.0)
        .bind(rate.machine_id.0)
        .bind(rate.composition.depreciation().value())
        .bind(rate.composition.energy().value())
        .bind(rate.composition.maintenance().value())
        .bind(rate.composition.total().value())
        .bind(rate.effective_from.to_string())
        .bind(rate.idempotency_key)
        .bind(actor_user_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_resources_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            "resources.machine_rate.created",
            "machine_rate",
            rate.id.0,
        )
        .await?;
        let record =
            fetch_machine_rate(&mut transaction, tenant_id, rate.machine_id, rate.id, false)
                .await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn cancel_machine_rate(
        &self,
        tenant_id: TenantId,
        machine_id: MachineId,
        rate_id: MachineRateId,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<MachineRateRecord, ResourcesRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_database_error)?;
        lock_machine(&mut transaction, tenant_id, machine_id).await?;
        let record =
            fetch_machine_rate(&mut transaction, tenant_id, machine_id, rate_id, true).await?;
        if record.cancelled_at.is_some() {
            return Ok(record);
        }
        RateSchedule::ensure_cancellable(record.effective_from, today)
            .map_err(ResourcesRepositoryError::Domain)?;
        sqlx::query(
            "UPDATE resources_machine_rates SET cancelled_at = now(), cancelled_by_user_id = $4 \
             WHERE tenant_id = $1 AND machine_id = $2 AND id = $3",
        )
        .bind(tenant_id.0)
        .bind(machine_id.0)
        .bind(rate_id.0)
        .bind(actor_user_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_database_error)?;
        insert_resources_audit_on_connection(
            &mut transaction,
            tenant_id,
            actor_user_id,
            "resources.machine_rate.cancelled",
            "machine_rate",
            rate_id.0,
        )
        .await?;
        let record =
            fetch_machine_rate(&mut transaction, tenant_id, machine_id, rate_id, false).await?;
        transaction.commit().await.map_err(map_database_error)?;
        Ok(record)
    }

    async fn list_machine_rates(
        &self,
        tenant_id: TenantId,
        machine_id: MachineId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MachineRateRecord>, ResourcesRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        fetch_machine(&mut connection, tenant_id, machine_id).await?;
        let rows = sqlx::query(concat!(
            machine_rate_select!(),
            " WHERE r.tenant_id = $1 AND r.machine_id = $2 \
             ORDER BY r.effective_from, r.created_at, r.id LIMIT $3 OFFSET $4"
        ))
        .bind(tenant_id.0)
        .bind(machine_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&mut *connection)
        .await
        .map_err(map_database_error)?;
        rows.iter().map(machine_rate_record).collect()
    }

    async fn machine_rate_history(
        &self,
        tenant_id: TenantId,
        machine_id: MachineId,
    ) -> Result<Vec<MachineRateRecord>, ResourcesRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(map_database_error)?;
        fetch_machine(&mut connection, tenant_id, machine_id).await?;
        let rows = sqlx::query(concat!(
            machine_rate_select!(),
            " WHERE r.tenant_id = $1 AND r.machine_id = $2 ORDER BY r.effective_from, r.id"
        ))
        .bind(tenant_id.0)
        .bind(machine_id.0)
        .fetch_all(&mut *connection)
        .await
        .map_err(map_database_error)?;
        rows.iter().map(machine_rate_record).collect()
    }
}
