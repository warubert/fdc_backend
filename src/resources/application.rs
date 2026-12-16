//! Casos de uso, autorização e portas do contexto Resources.

use super::{
    CivilDate, Employee, EmployeeFields, EmployeeId, HourlyRate, JobFunction, JobFunctionFields,
    JobFunctionId, LaborRateId, Machine, MachineFields, MachineId, MachineRateComposition,
    MachineRateId, RateEntry, RateSchedule, ResourceStatus, ResourcesError, WorkCenter,
    WorkCenterFields, WorkCenterId,
};
use crate::identity::{
    Permission, TenantId, UserId,
    application::{AuthenticatedSession, IdentityError, IdentityService},
};
use async_trait::async_trait;
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
use uuid::Uuid;

/// Fonte da data atual em UTC usada pelas regras de vigência (decisões D1 e D7).
pub trait Clock: Send + Sync {
    fn today_utc(&self) -> CivilDate;
}

/// Data UTC do relógio do sistema.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

const SECONDS_PER_DAY: u64 = 86_400;

impl Clock for SystemClock {
    fn today_utc(&self) -> CivilDate {
        let days = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs() / SECONDS_PER_DAY)
            .unwrap_or(0);
        let days = i64::try_from(days).unwrap_or(i64::MAX);
        CivilDate::from_days_since_unix_epoch(days).unwrap_or(UNIX_EPOCH_DATE)
    }
}

const UNIX_EPOCH_DATE: CivilDate = CivilDate {
    year: 1970,
    month: 1,
    day: 1,
};

/// Motivo de um conflito, refinado no contrato HTTP (ADR-016).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConflictKind {
    DuplicateCode,
    DuplicateName,
    DuplicateRegistrationCode,
    InactiveReference,
    InactiveResource,
    RateNotAfterLatest,
    RateBeforeToday,
    RateAlreadyEffective,
    IdempotencyKeyReused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ResourcesApplicationError {
    #[error("resources input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("resources permission is required")]
    Forbidden,
    #[error("resource was not found")]
    NotFound,
    #[error("resources operation conflicts with current state")]
    Conflict(ConflictKind),
    #[error("resources storage is unavailable")]
    Storage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ResourcesRepositoryError {
    #[error("resource was not found")]
    NotFound,
    #[error("resources operation conflicts with current state")]
    Conflict(ConflictKind),
    #[error("resources domain rule failed")]
    Domain(ResourcesError),
    #[error("resources repository operation failed")]
    Storage,
}

/// Operações do contexto, usadas para decidir as permissões exigidas (research R7).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResourcesOperation {
    /// Ler centros de trabalho, máquinas e funções.
    ReadResources,
    /// Alterar centros de trabalho, máquinas e funções.
    ManageResources,
    /// Ler colaboradores.
    ReadEmployees,
    /// Alterar colaboradores.
    ManageEmployees,
    /// Ler histórico e taxa vigente.
    ReadRates,
    /// Registrar e cancelar taxas.
    ManageRates,
}

/// Permissões exigidas por operação; todas precisam estar presentes.
pub const fn required_permissions(operation: ResourcesOperation) -> &'static [Permission] {
    match operation {
        ResourcesOperation::ReadResources => &[Permission::ResourcesRead],
        ResourcesOperation::ManageResources => &[Permission::ResourcesManage],
        ResourcesOperation::ReadEmployees => &[Permission::ResourcesEmployeesRead],
        ResourcesOperation::ManageEmployees => &[Permission::ResourcesEmployeesManage],
        ResourcesOperation::ReadRates => {
            &[Permission::ResourcesRead, Permission::InventoryCostsRead]
        }
        ResourcesOperation::ManageRates => {
            &[Permission::ResourcesManage, Permission::InventoryCostsRead]
        }
    }
}

/// Centro de trabalho com os instantes de criação e alteração (UTC, ISO 8601).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkCenterRecord {
    pub work_center: WorkCenter,
    pub created_at: String,
    pub updated_at: String,
}

/// Máquina com o código do seu centro de trabalho e os instantes de criação e alteração.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MachineRecord {
    pub machine: Machine,
    pub work_center_code: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Função com os instantes de criação e alteração.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JobFunctionRecord {
    pub job_function: JobFunction,
    pub created_at: String,
    pub updated_at: String,
}

/// Colaborador com o nome da sua função e os instantes de criação e alteração.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EmployeeRecord {
    pub employee: Employee,
    pub job_function_name: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Taxa de mão de obra a incluir, já validada; `id` só é usado se a chave for nova.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NewLaborRate {
    pub id: LaborRateId,
    pub work_center_id: WorkCenterId,
    pub idempotency_key: Uuid,
    pub hourly_rate: HourlyRate,
    pub effective_from: CivilDate,
}

impl NewLaborRate {
    /// Uma repetição da chave só devolve a taxa original quando os dados são os mesmos.
    pub fn matches(&self, existing: &LaborRateRecord) -> bool {
        existing.work_center_id == self.work_center_id
            && existing.hourly_rate.value() == self.hourly_rate.value()
            && existing.effective_from == self.effective_from
    }
}

/// Taxa de máquina a incluir, já validada; `id` só é usado se a chave for nova.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NewMachineRate {
    pub id: MachineRateId,
    pub machine_id: MachineId,
    pub idempotency_key: Uuid,
    pub composition: MachineRateComposition,
    pub effective_from: CivilDate,
}

impl NewMachineRate {
    /// Compara os valores numericamente (`5.0` é igual a `5.00`), além do recurso e da data.
    pub fn matches(&self, existing: &MachineRateRecord) -> bool {
        let same = |left: HourlyRate, right: HourlyRate| left.value() == right.value();
        existing.machine_id == self.machine_id
            && same(
                existing.composition.depreciation(),
                self.composition.depreciation(),
            )
            && same(existing.composition.energy(), self.composition.energy())
            && same(
                existing.composition.maintenance(),
                self.composition.maintenance(),
            )
            && existing.effective_from == self.effective_from
    }
}

/// Taxa de mão de obra gravada; `cancelled_at` presente indica taxa cancelada.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaborRateRecord {
    pub id: LaborRateId,
    pub work_center_id: WorkCenterId,
    pub hourly_rate: HourlyRate,
    pub effective_from: CivilDate,
    pub created_at: String,
    pub cancelled_at: Option<String>,
}

impl LaborRateRecord {
    pub fn entry(&self) -> RateEntry {
        RateEntry {
            id: self.id.0,
            effective_from: self.effective_from,
            cancelled: self.cancelled_at.is_some(),
        }
    }
}

/// Taxa de máquina gravada, com a composição e o total.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MachineRateRecord {
    pub id: MachineRateId,
    pub machine_id: MachineId,
    pub composition: MachineRateComposition,
    pub effective_from: CivilDate,
    pub created_at: String,
    pub cancelled_at: Option<String>,
}

impl MachineRateRecord {
    pub fn entry(&self) -> RateEntry {
        RateEntry {
            id: self.id.0,
            effective_from: self.effective_from,
            cancelled: self.cancelled_at.is_some(),
        }
    }
}

/// Resposta da consulta de vigência: `rate` ausente significa "sem taxa vigente", nunca zero.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EffectiveRate<T> {
    pub date: CivilDate,
    pub rate: Option<T>,
}

/// Persistência do contexto. Todo método recebe o tenant autorizado (direta ou
/// indiretamente pela entidade) e toda mutação grava auditoria na mesma transação.
#[async_trait]
pub trait ResourcesRepository: Send + Sync {
    async fn list_work_centers(
        &self,
        tenant_id: TenantId,
        status: Option<ResourceStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<WorkCenterRecord>, ResourcesRepositoryError>;
    async fn get_work_center(
        &self,
        tenant_id: TenantId,
        id: WorkCenterId,
    ) -> Result<WorkCenterRecord, ResourcesRepositoryError>;
    async fn create_work_center(
        &self,
        work_center: &WorkCenter,
        actor_user_id: UserId,
    ) -> Result<WorkCenterRecord, ResourcesRepositoryError>;
    async fn update_work_center(
        &self,
        work_center: &WorkCenter,
        actor_user_id: UserId,
    ) -> Result<WorkCenterRecord, ResourcesRepositoryError>;
    /// Muda o estado sob lock; sem alteração nem auditoria quando o estado já é o pedido.
    async fn set_work_center_status(
        &self,
        tenant_id: TenantId,
        id: WorkCenterId,
        status: ResourceStatus,
        actor_user_id: UserId,
    ) -> Result<WorkCenterRecord, ResourcesRepositoryError>;
    async fn list_machines(
        &self,
        tenant_id: TenantId,
        status: Option<ResourceStatus>,
        work_center_id: Option<WorkCenterId>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MachineRecord>, ResourcesRepositoryError>;
    async fn get_machine(
        &self,
        tenant_id: TenantId,
        id: MachineId,
    ) -> Result<MachineRecord, ResourcesRepositoryError>;
    /// Cria a máquina travando o centro e exigindo que continue ativo.
    async fn create_machine(
        &self,
        machine: &Machine,
        actor_user_id: UserId,
    ) -> Result<MachineRecord, ResourcesRepositoryError>;
    /// Atualiza a máquina; ao trocar de centro, trava o novo centro e exige que esteja ativo.
    async fn update_machine(
        &self,
        machine: &Machine,
        actor_user_id: UserId,
    ) -> Result<MachineRecord, ResourcesRepositoryError>;
    async fn set_machine_status(
        &self,
        tenant_id: TenantId,
        id: MachineId,
        status: ResourceStatus,
        actor_user_id: UserId,
    ) -> Result<MachineRecord, ResourcesRepositoryError>;
    async fn list_job_functions(
        &self,
        tenant_id: TenantId,
        status: Option<ResourceStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<JobFunctionRecord>, ResourcesRepositoryError>;
    async fn get_job_function(
        &self,
        tenant_id: TenantId,
        id: JobFunctionId,
    ) -> Result<JobFunctionRecord, ResourcesRepositoryError>;
    async fn create_job_function(
        &self,
        job_function: &JobFunction,
        actor_user_id: UserId,
    ) -> Result<JobFunctionRecord, ResourcesRepositoryError>;
    async fn update_job_function(
        &self,
        job_function: &JobFunction,
        actor_user_id: UserId,
    ) -> Result<JobFunctionRecord, ResourcesRepositoryError>;
    async fn set_job_function_status(
        &self,
        tenant_id: TenantId,
        id: JobFunctionId,
        status: ResourceStatus,
        actor_user_id: UserId,
    ) -> Result<JobFunctionRecord, ResourcesRepositoryError>;
    async fn list_employees(
        &self,
        tenant_id: TenantId,
        status: Option<ResourceStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<EmployeeRecord>, ResourcesRepositoryError>;
    async fn get_employee(
        &self,
        tenant_id: TenantId,
        id: EmployeeId,
    ) -> Result<EmployeeRecord, ResourcesRepositoryError>;
    /// Cria o colaborador travando a função e exigindo que continue ativa.
    async fn create_employee(
        &self,
        employee: &Employee,
        actor_user_id: UserId,
    ) -> Result<EmployeeRecord, ResourcesRepositoryError>;
    /// Atualiza o colaborador; ao trocar de função, trava a nova função e exige que esteja ativa.
    async fn update_employee(
        &self,
        employee: &Employee,
        actor_user_id: UserId,
    ) -> Result<EmployeeRecord, ResourcesRepositoryError>;
    async fn set_employee_status(
        &self,
        tenant_id: TenantId,
        id: EmployeeId,
        status: ResourceStatus,
        actor_user_id: UserId,
    ) -> Result<EmployeeRecord, ResourcesRepositoryError>;
    /// Inclui a taxa numa transação: trava o centro (404), resolve a chave de idempotência,
    /// exige centro ativo e aplica `RateSchedule::validate_new_rate` com os inícios não
    /// cancelados, gravando a auditoria.
    async fn append_labor_rate(
        &self,
        tenant_id: TenantId,
        rate: &NewLaborRate,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<LaborRateRecord, ResourcesRepositoryError>;
    /// Cancela sob lock; idempotente para taxa já cancelada; exige início depois de hoje.
    async fn cancel_labor_rate(
        &self,
        tenant_id: TenantId,
        work_center_id: WorkCenterId,
        rate_id: LaborRateId,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<LaborRateRecord, ResourcesRepositoryError>;
    /// Histórico por início crescente, com as canceladas; 404 se o centro não existe.
    async fn list_labor_rates(
        &self,
        tenant_id: TenantId,
        work_center_id: WorkCenterId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<LaborRateRecord>, ResourcesRepositoryError>;
    /// Todas as taxas do centro, inclusive canceladas, numa única leitura (a escolha da
    /// vigente usa esse mesmo resultado); 404 se o centro não existe.
    async fn labor_rate_history(
        &self,
        tenant_id: TenantId,
        work_center_id: WorkCenterId,
    ) -> Result<Vec<LaborRateRecord>, ResourcesRepositoryError>;
    /// Equivalente a `append_labor_rate`, travando a máquina.
    async fn append_machine_rate(
        &self,
        tenant_id: TenantId,
        rate: &NewMachineRate,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<MachineRateRecord, ResourcesRepositoryError>;
    async fn cancel_machine_rate(
        &self,
        tenant_id: TenantId,
        machine_id: MachineId,
        rate_id: MachineRateId,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<MachineRateRecord, ResourcesRepositoryError>;
    async fn list_machine_rates(
        &self,
        tenant_id: TenantId,
        machine_id: MachineId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MachineRateRecord>, ResourcesRepositoryError>;
    /// Equivalente a `labor_rate_history`, para a máquina.
    async fn machine_rate_history(
        &self,
        tenant_id: TenantId,
        machine_id: MachineId,
    ) -> Result<Vec<MachineRateRecord>, ResourcesRepositoryError>;
}

#[derive(Clone)]
pub struct ResourcesService {
    identity: IdentityService,
    repository: Arc<dyn ResourcesRepository>,
    clock: Arc<dyn Clock>,
}

impl ResourcesService {
    pub fn new(
        identity: IdentityService,
        repository: Arc<dyn ResourcesRepository>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            identity,
            repository,
            clock,
        }
    }

    /// Exige todas as permissões da operação no tenant ativo da sessão e devolve esse tenant.
    pub async fn authorize(
        &self,
        actor: &AuthenticatedSession,
        operation: ResourcesOperation,
    ) -> Result<TenantId, ResourcesApplicationError> {
        let mut tenant_id = None;
        for permission in required_permissions(operation) {
            let authorized = self
                .identity
                .require_permission(actor, *permission)
                .await
                .map_err(map_identity_error)?;
            tenant_id = Some(authorized);
        }
        tenant_id.ok_or(ResourcesApplicationError::Forbidden)
    }

    pub async fn list_work_centers(
        &self,
        actor: &AuthenticatedSession,
        status: Option<ResourceStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<WorkCenterRecord>, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ReadResources)
            .await?;
        validate_page(limit, offset)?;
        self.repository
            .list_work_centers(tenant_id, status, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_work_center(
        &self,
        actor: &AuthenticatedSession,
        id: WorkCenterId,
    ) -> Result<WorkCenterRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ReadResources)
            .await?;
        self.repository
            .get_work_center(tenant_id, id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn create_work_center(
        &self,
        actor: &AuthenticatedSession,
        name: &str,
        code: &str,
        description: Option<&str>,
    ) -> Result<WorkCenterRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageResources)
            .await?;
        let fields = WorkCenterFields::parse(name, code, description).map_err(map_domain_error)?;
        let work_center = WorkCenter::new(WorkCenterId(Uuid::new_v4()), tenant_id, fields);
        self.repository
            .create_work_center(&work_center, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn update_work_center(
        &self,
        actor: &AuthenticatedSession,
        id: WorkCenterId,
        name: &str,
        code: &str,
        description: Option<&str>,
    ) -> Result<WorkCenterRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageResources)
            .await?;
        let fields = WorkCenterFields::parse(name, code, description).map_err(map_domain_error)?;
        let mut work_center = self
            .repository
            .get_work_center(tenant_id, id)
            .await
            .map_err(map_repository_error)?
            .work_center;
        work_center.update(fields);
        self.repository
            .update_work_center(&work_center, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn set_work_center_status(
        &self,
        actor: &AuthenticatedSession,
        id: WorkCenterId,
        status: ResourceStatus,
    ) -> Result<WorkCenterRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageResources)
            .await?;
        self.repository
            .set_work_center_status(tenant_id, id, status, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_machines(
        &self,
        actor: &AuthenticatedSession,
        status: Option<ResourceStatus>,
        work_center_id: Option<WorkCenterId>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MachineRecord>, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ReadResources)
            .await?;
        validate_page(limit, offset)?;
        self.repository
            .list_machines(tenant_id, status, work_center_id, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_machine(
        &self,
        actor: &AuthenticatedSession,
        id: MachineId,
    ) -> Result<MachineRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ReadResources)
            .await?;
        self.repository
            .get_machine(tenant_id, id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn create_machine(
        &self,
        actor: &AuthenticatedSession,
        name: &str,
        code: &str,
        work_center_id: WorkCenterId,
    ) -> Result<MachineRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageResources)
            .await?;
        let fields = MachineFields::parse(name, code).map_err(map_domain_error)?;
        let work_center = self
            .repository
            .get_work_center(tenant_id, work_center_id)
            .await
            .map_err(map_repository_error)?
            .work_center;
        let machine = Machine::new(MachineId(Uuid::new_v4()), tenant_id, fields, &work_center)
            .map_err(map_domain_error)?;
        self.repository
            .create_machine(&machine, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn update_machine(
        &self,
        actor: &AuthenticatedSession,
        id: MachineId,
        name: &str,
        code: &str,
        work_center_id: WorkCenterId,
    ) -> Result<MachineRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageResources)
            .await?;
        let fields = MachineFields::parse(name, code).map_err(map_domain_error)?;
        let mut machine = self
            .repository
            .get_machine(tenant_id, id)
            .await
            .map_err(map_repository_error)?
            .machine;
        let work_center = self
            .repository
            .get_work_center(tenant_id, work_center_id)
            .await
            .map_err(map_repository_error)?
            .work_center;
        machine
            .update(fields, &work_center)
            .map_err(map_domain_error)?;
        self.repository
            .update_machine(&machine, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn set_machine_status(
        &self,
        actor: &AuthenticatedSession,
        id: MachineId,
        status: ResourceStatus,
    ) -> Result<MachineRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageResources)
            .await?;
        self.repository
            .set_machine_status(tenant_id, id, status, actor.user_id)
            .await
            .map_err(map_repository_error)
    }
}

impl ResourcesService {
    pub async fn list_job_functions(
        &self,
        actor: &AuthenticatedSession,
        status: Option<ResourceStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<JobFunctionRecord>, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ReadResources)
            .await?;
        validate_page(limit, offset)?;
        self.repository
            .list_job_functions(tenant_id, status, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_job_function(
        &self,
        actor: &AuthenticatedSession,
        id: JobFunctionId,
    ) -> Result<JobFunctionRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ReadResources)
            .await?;
        self.repository
            .get_job_function(tenant_id, id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn create_job_function(
        &self,
        actor: &AuthenticatedSession,
        name: &str,
    ) -> Result<JobFunctionRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageResources)
            .await?;
        let fields = JobFunctionFields::parse(name).map_err(map_domain_error)?;
        let job_function = JobFunction::new(JobFunctionId(Uuid::new_v4()), tenant_id, fields);
        self.repository
            .create_job_function(&job_function, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn update_job_function(
        &self,
        actor: &AuthenticatedSession,
        id: JobFunctionId,
        name: &str,
    ) -> Result<JobFunctionRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageResources)
            .await?;
        let fields = JobFunctionFields::parse(name).map_err(map_domain_error)?;
        let mut job_function = self
            .repository
            .get_job_function(tenant_id, id)
            .await
            .map_err(map_repository_error)?
            .job_function;
        job_function.update(fields);
        self.repository
            .update_job_function(&job_function, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn set_job_function_status(
        &self,
        actor: &AuthenticatedSession,
        id: JobFunctionId,
        status: ResourceStatus,
    ) -> Result<JobFunctionRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageResources)
            .await?;
        self.repository
            .set_job_function_status(tenant_id, id, status, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_employees(
        &self,
        actor: &AuthenticatedSession,
        status: Option<ResourceStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<EmployeeRecord>, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ReadEmployees)
            .await?;
        validate_page(limit, offset)?;
        self.repository
            .list_employees(tenant_id, status, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_employee(
        &self,
        actor: &AuthenticatedSession,
        id: EmployeeId,
    ) -> Result<EmployeeRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ReadEmployees)
            .await?;
        self.repository
            .get_employee(tenant_id, id)
            .await
            .map_err(map_repository_error)
    }

    /// A função é validada pela permissão de colaboradores, sem exigir `resources.read`
    /// (research R7): ela vem por ID e a resposta só traz o seu nome.
    pub async fn create_employee(
        &self,
        actor: &AuthenticatedSession,
        name: &str,
        registration_code: Option<&str>,
        job_function_id: JobFunctionId,
    ) -> Result<EmployeeRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageEmployees)
            .await?;
        let fields = EmployeeFields::parse(name, registration_code).map_err(map_domain_error)?;
        let job_function = self
            .repository
            .get_job_function(tenant_id, job_function_id)
            .await
            .map_err(map_repository_error)?
            .job_function;
        let employee = Employee::new(EmployeeId(Uuid::new_v4()), tenant_id, fields, &job_function)
            .map_err(map_domain_error)?;
        self.repository
            .create_employee(&employee, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn update_employee(
        &self,
        actor: &AuthenticatedSession,
        id: EmployeeId,
        name: &str,
        registration_code: Option<&str>,
        job_function_id: JobFunctionId,
    ) -> Result<EmployeeRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageEmployees)
            .await?;
        let fields = EmployeeFields::parse(name, registration_code).map_err(map_domain_error)?;
        let mut employee = self
            .repository
            .get_employee(tenant_id, id)
            .await
            .map_err(map_repository_error)?
            .employee;
        let job_function = self
            .repository
            .get_job_function(tenant_id, job_function_id)
            .await
            .map_err(map_repository_error)?
            .job_function;
        employee
            .update(fields, &job_function)
            .map_err(map_domain_error)?;
        self.repository
            .update_employee(&employee, actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn set_employee_status(
        &self,
        actor: &AuthenticatedSession,
        id: EmployeeId,
        status: ResourceStatus,
    ) -> Result<EmployeeRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageEmployees)
            .await?;
        self.repository
            .set_employee_status(tenant_id, id, status, actor.user_id)
            .await
            .map_err(map_repository_error)
    }
}

/// Taxas de mão de obra e de máquina (US4). Valores e datas chegam como texto para que a
/// validação aconteça depois da autorização (401 → 403 → 422 → 404 → 409).
impl ResourcesService {
    pub async fn add_labor_rate(
        &self,
        actor: &AuthenticatedSession,
        work_center_id: WorkCenterId,
        idempotency_key: Option<Uuid>,
        hourly_rate: &str,
        effective_from: &str,
    ) -> Result<LaborRateRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageRates)
            .await?;
        let idempotency_key = idempotency_key.ok_or(ResourcesApplicationError::Validation)?;
        let rate = NewLaborRate {
            id: LaborRateId(Uuid::new_v4()),
            work_center_id,
            idempotency_key,
            hourly_rate: HourlyRate::parse(hourly_rate).map_err(map_domain_error)?,
            effective_from: CivilDate::parse(effective_from).map_err(map_domain_error)?,
        };
        self.repository
            .append_labor_rate(tenant_id, &rate, self.clock.today_utc(), actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn cancel_labor_rate(
        &self,
        actor: &AuthenticatedSession,
        work_center_id: WorkCenterId,
        rate_id: LaborRateId,
    ) -> Result<LaborRateRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageRates)
            .await?;
        self.repository
            .cancel_labor_rate(
                tenant_id,
                work_center_id,
                rate_id,
                self.clock.today_utc(),
                actor.user_id,
            )
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_labor_rates(
        &self,
        actor: &AuthenticatedSession,
        work_center_id: WorkCenterId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<LaborRateRecord>, ResourcesApplicationError> {
        let tenant_id = self.authorize(actor, ResourcesOperation::ReadRates).await?;
        validate_page(limit, offset)?;
        self.repository
            .list_labor_rates(tenant_id, work_center_id, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn effective_labor_rate(
        &self,
        actor: &AuthenticatedSession,
        work_center_id: WorkCenterId,
        date: Option<&str>,
    ) -> Result<EffectiveRate<LaborRateRecord>, ResourcesApplicationError> {
        let tenant_id = self.authorize(actor, ResourcesOperation::ReadRates).await?;
        let date = parse_query_date(date)?;
        let history = self
            .repository
            .labor_rate_history(tenant_id, work_center_id)
            .await
            .map_err(map_repository_error)?;
        let entries: Vec<RateEntry> = history.iter().map(LaborRateRecord::entry).collect();
        let rate = RateSchedule::effective_on(&entries, date)
            .and_then(|id| history.into_iter().find(|record| record.id.0 == id));
        Ok(EffectiveRate { date, rate })
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn add_machine_rate(
        &self,
        actor: &AuthenticatedSession,
        machine_id: MachineId,
        idempotency_key: Option<Uuid>,
        depreciation_per_hour: &str,
        energy_per_hour: &str,
        maintenance_per_hour: &str,
        effective_from: &str,
    ) -> Result<MachineRateRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageRates)
            .await?;
        let idempotency_key = idempotency_key.ok_or(ResourcesApplicationError::Validation)?;
        let composition = MachineRateComposition::new(
            HourlyRate::parse(depreciation_per_hour).map_err(map_domain_error)?,
            HourlyRate::parse(energy_per_hour).map_err(map_domain_error)?,
            HourlyRate::parse(maintenance_per_hour).map_err(map_domain_error)?,
        )
        .map_err(map_domain_error)?;
        let rate = NewMachineRate {
            id: MachineRateId(Uuid::new_v4()),
            machine_id,
            idempotency_key,
            composition,
            effective_from: CivilDate::parse(effective_from).map_err(map_domain_error)?,
        };
        self.repository
            .append_machine_rate(tenant_id, &rate, self.clock.today_utc(), actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn cancel_machine_rate(
        &self,
        actor: &AuthenticatedSession,
        machine_id: MachineId,
        rate_id: MachineRateId,
    ) -> Result<MachineRateRecord, ResourcesApplicationError> {
        let tenant_id = self
            .authorize(actor, ResourcesOperation::ManageRates)
            .await?;
        self.repository
            .cancel_machine_rate(
                tenant_id,
                machine_id,
                rate_id,
                self.clock.today_utc(),
                actor.user_id,
            )
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_machine_rates(
        &self,
        actor: &AuthenticatedSession,
        machine_id: MachineId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MachineRateRecord>, ResourcesApplicationError> {
        let tenant_id = self.authorize(actor, ResourcesOperation::ReadRates).await?;
        validate_page(limit, offset)?;
        self.repository
            .list_machine_rates(tenant_id, machine_id, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn effective_machine_rate(
        &self,
        actor: &AuthenticatedSession,
        machine_id: MachineId,
        date: Option<&str>,
    ) -> Result<EffectiveRate<MachineRateRecord>, ResourcesApplicationError> {
        let tenant_id = self.authorize(actor, ResourcesOperation::ReadRates).await?;
        let date = parse_query_date(date)?;
        let history = self
            .repository
            .machine_rate_history(tenant_id, machine_id)
            .await
            .map_err(map_repository_error)?;
        let entries: Vec<RateEntry> = history.iter().map(MachineRateRecord::entry).collect();
        let rate = RateSchedule::effective_on(&entries, date)
            .and_then(|id| history.into_iter().find(|record| record.id.0 == id));
        Ok(EffectiveRate { date, rate })
    }
}

/// A data da consulta de vigência é obrigatória (`?date=AAAA-MM-DD`).
fn parse_query_date(date: Option<&str>) -> Result<CivilDate, ResourcesApplicationError> {
    let date = date.ok_or(ResourcesApplicationError::Validation)?;
    CivilDate::parse(date).map_err(map_domain_error)
}

fn validate_page(limit: u32, offset: u32) -> Result<(), ResourcesApplicationError> {
    if !crate::application::is_valid_page(limit, offset) {
        return Err(ResourcesApplicationError::Validation);
    }
    Ok(())
}

fn map_domain_error(error: ResourcesError) -> ResourcesApplicationError {
    match error {
        ResourcesError::Validation | ResourcesError::Precision => {
            ResourcesApplicationError::Validation
        }
        ResourcesError::CrossTenantReference => ResourcesApplicationError::NotFound,
        ResourcesError::InactiveReference => {
            ResourcesApplicationError::Conflict(ConflictKind::InactiveReference)
        }
        ResourcesError::InactiveResource => {
            ResourcesApplicationError::Conflict(ConflictKind::InactiveResource)
        }
        ResourcesError::RateNotAfterLatest => {
            ResourcesApplicationError::Conflict(ConflictKind::RateNotAfterLatest)
        }
        ResourcesError::RateBeforeToday => {
            ResourcesApplicationError::Conflict(ConflictKind::RateBeforeToday)
        }
        ResourcesError::RateAlreadyEffective => {
            ResourcesApplicationError::Conflict(ConflictKind::RateAlreadyEffective)
        }
    }
}

fn map_repository_error(error: ResourcesRepositoryError) -> ResourcesApplicationError {
    match error {
        ResourcesRepositoryError::NotFound => ResourcesApplicationError::NotFound,
        ResourcesRepositoryError::Conflict(kind) => ResourcesApplicationError::Conflict(kind),
        ResourcesRepositoryError::Domain(error) => map_domain_error(error),
        ResourcesRepositoryError::Storage => ResourcesApplicationError::Storage,
    }
}

fn map_identity_error(error: IdentityError) -> ResourcesApplicationError {
    match error {
        IdentityError::Unauthenticated => ResourcesApplicationError::Unauthenticated,
        IdentityError::Forbidden | IdentityError::Conflict => ResourcesApplicationError::Forbidden,
        IdentityError::Validation => ResourcesApplicationError::Validation,
        IdentityError::Unavailable | IdentityError::Internal => ResourcesApplicationError::Storage,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/resources/application.rs"]
mod tests;
