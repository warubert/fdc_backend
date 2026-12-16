use super::{
    Clock, ConflictKind, EmployeeRecord, JobFunctionRecord, LaborRateRecord, MachineRateRecord,
    MachineRecord, NewLaborRate, NewMachineRate, ResourcesApplicationError, ResourcesOperation,
    ResourcesRepository, ResourcesRepositoryError, ResourcesService, WorkCenterRecord,
    required_permissions,
};
use crate::{
    identity::{
        Membership, Permission, Role, SessionId, Tenant, TenantId, User, UserId,
        application::{
            AuditEventFilter, AuditEventSummary, AuthenticatedSession, IdentityRepository,
            IdentityService, IdentitySnapshot, RepositoryError, TenantMembership, UserRecord,
        },
    },
    resources::{
        CivilDate, Employee, EmployeeId, JobFunction, JobFunctionFields, JobFunctionId,
        LaborRateId, Machine, MachineId, MachineRateId, RateSchedule, ResourceStatus,
        ResourcesError, WorkCenter, WorkCenterFields, WorkCenterId,
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::str::FromStr;
use std::sync::{Arc, Mutex, MutexGuard};
use uuid::Uuid;

const JWT_SECRET: &[u8] = b"test-jwt-signing-secret-that-is-long-enough";
const TIMESTAMP: &str = "2026-12-16T12:00:00.000000Z";

struct FakeIdentityRepository {
    snapshot: IdentitySnapshot,
}

#[async_trait]
impl IdentityRepository for FakeIdentityRepository {
    async fn user_by_email(&self, _email: &str) -> Result<Option<UserRecord>, RepositoryError> {
        Ok(None)
    }

    async fn create_session(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
        _expires_at_unix: i64,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn session_is_active(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
    ) -> Result<bool, RepositoryError> {
        Ok(true)
    }

    async fn revoke_session(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn identity_snapshot(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
    ) -> Result<Option<IdentitySnapshot>, RepositoryError> {
        Ok(Some(self.snapshot.clone()))
    }

    async fn select_tenant(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
        _tenant_id: TenantId,
    ) -> Result<bool, RepositoryError> {
        Ok(false)
    }

    async fn bootstrap_owner(
        &self,
        _user: &User,
        _password_hash: &str,
        _tenant: &Tenant,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn list_audit_events(
        &self,
        _tenant_id: TenantId,
        _filter: AuditEventFilter,
    ) -> Result<Vec<AuditEventSummary>, RepositoryError> {
        Ok(Vec::new())
    }
}

struct FixedClock(CivilDate);

impl Clock for FixedClock {
    fn today_utc(&self) -> CivilDate {
        self.0
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|error| panic!("fake lock must succeed: {error}"))
}

fn same_code(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

/// Repositório em memória com as regras de unicidade, escopo por tenant e auditoria que o
/// PostgreSQL garante.
#[derive(Default)]
struct FakeResources {
    work_centers: Mutex<Vec<WorkCenterRecord>>,
    machines: Mutex<Vec<MachineRecord>>,
    job_functions: Mutex<Vec<JobFunctionRecord>>,
    employees: Mutex<Vec<EmployeeRecord>>,
    labor_rates: Mutex<Vec<(TenantId, Uuid, LaborRateRecord)>>,
    machine_rates: Mutex<Vec<(TenantId, Uuid, MachineRateRecord)>>,
    /// Data que o fake recebeu como "hoje" na última inclusão ou cancelamento.
    received_today: Mutex<Option<CivilDate>>,
    /// Simula um cancelamento concorrente logo depois da leitura das vigências.
    cancel_after_rate_read: Mutex<bool>,
    audit: Mutex<Vec<(String, Uuid)>>,
}

impl FakeResources {
    fn audit_actions(&self) -> Vec<String> {
        lock(&self.audit)
            .iter()
            .map(|(action, _)| action.clone())
            .collect()
    }

    fn audit(&self, action: &str, entity_id: Uuid) {
        lock(&self.audit).push((action.to_owned(), entity_id));
    }

    fn seed_work_center(&self, work_center: WorkCenter) {
        lock(&self.work_centers).push(WorkCenterRecord {
            work_center,
            created_at: TIMESTAMP.to_owned(),
            updated_at: TIMESTAMP.to_owned(),
        });
    }

    fn work_center_record(
        &self,
        tenant_id: TenantId,
        id: WorkCenterId,
    ) -> Result<WorkCenterRecord, ResourcesRepositoryError> {
        lock(&self.work_centers)
            .iter()
            .find(|record| {
                record.work_center.id() == id && record.work_center.tenant_id() == tenant_id
            })
            .cloned()
            .ok_or(ResourcesRepositoryError::NotFound)
    }

    fn machine_record(
        &self,
        tenant_id: TenantId,
        id: MachineId,
    ) -> Result<MachineRecord, ResourcesRepositoryError> {
        lock(&self.machines)
            .iter()
            .find(|record| record.machine.id() == id && record.machine.tenant_id() == tenant_id)
            .cloned()
            .ok_or(ResourcesRepositoryError::NotFound)
    }

    fn audit_entity_ids(&self) -> Vec<Uuid> {
        lock(&self.audit).iter().map(|(_, id)| *id).collect()
    }

    fn seed_job_function(&self, job_function: JobFunction) {
        lock(&self.job_functions).push(JobFunctionRecord {
            job_function,
            created_at: TIMESTAMP.to_owned(),
            updated_at: TIMESTAMP.to_owned(),
        });
    }

    fn job_function_record(
        &self,
        tenant_id: TenantId,
        id: JobFunctionId,
    ) -> Result<JobFunctionRecord, ResourcesRepositoryError> {
        lock(&self.job_functions)
            .iter()
            .find(|record| {
                record.job_function.id() == id && record.job_function.tenant_id() == tenant_id
            })
            .cloned()
            .ok_or(ResourcesRepositoryError::NotFound)
    }

    fn employee_record(
        &self,
        tenant_id: TenantId,
        id: EmployeeId,
    ) -> Result<EmployeeRecord, ResourcesRepositoryError> {
        lock(&self.employees)
            .iter()
            .find(|record| record.employee.id() == id && record.employee.tenant_id() == tenant_id)
            .cloned()
            .ok_or(ResourcesRepositoryError::NotFound)
    }

    fn duplicate_job_function(&self, job_function: &JobFunction) -> bool {
        lock(&self.job_functions).iter().any(|record| {
            record.job_function.tenant_id() == job_function.tenant_id()
                && record.job_function.id() != job_function.id()
                && same_code(record.job_function.name(), job_function.name())
        })
    }

    fn duplicate_registration(&self, employee: &Employee) -> bool {
        let Some(code) = employee.registration_code() else {
            return false;
        };
        lock(&self.employees).iter().any(|record| {
            record.employee.tenant_id() == employee.tenant_id()
                && record.employee.id() != employee.id()
                && record
                    .employee
                    .registration_code()
                    .is_some_and(|other| same_code(other.as_str(), code.as_str()))
        })
    }

    fn cancel_after_read(&self) {
        if *lock(&self.cancel_after_rate_read) {
            for (_, _, record) in lock(&self.labor_rates).iter_mut() {
                record.cancelled_at = Some(TIMESTAMP.to_owned());
            }
        }
    }

    fn received_today(&self) -> Option<CivilDate> {
        *lock(&self.received_today)
    }

    fn machine_center_code(
        &self,
        machine: &Machine,
    ) -> Result<(String, ResourceStatus), ResourcesRepositoryError> {
        let center = self.work_center_record(machine.tenant_id(), machine.work_center_id())?;
        Ok((
            center.work_center.code().as_str().to_owned(),
            center.work_center.status(),
        ))
    }
}

fn page<T: Clone>(items: Vec<T>, limit: u32, offset: u32) -> Vec<T> {
    items
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize)
        .collect()
}

#[async_trait]
impl ResourcesRepository for FakeResources {
    async fn list_work_centers(
        &self,
        tenant_id: TenantId,
        status: Option<ResourceStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<WorkCenterRecord>, ResourcesRepositoryError> {
        let items = lock(&self.work_centers)
            .iter()
            .filter(|record| record.work_center.tenant_id() == tenant_id)
            .filter(|record| status.is_none_or(|status| record.work_center.status() == status))
            .cloned()
            .collect();
        Ok(page(items, limit, offset))
    }

    async fn get_work_center(
        &self,
        tenant_id: TenantId,
        id: WorkCenterId,
    ) -> Result<WorkCenterRecord, ResourcesRepositoryError> {
        self.work_center_record(tenant_id, id)
    }

    async fn create_work_center(
        &self,
        work_center: &WorkCenter,
        _actor_user_id: UserId,
    ) -> Result<WorkCenterRecord, ResourcesRepositoryError> {
        {
            let mut centers = lock(&self.work_centers);
            if centers.iter().any(|record| {
                record.work_center.tenant_id() == work_center.tenant_id()
                    && same_code(
                        record.work_center.code().as_str(),
                        work_center.code().as_str(),
                    )
            }) {
                return Err(ResourcesRepositoryError::Conflict(
                    ConflictKind::DuplicateCode,
                ));
            }
            centers.push(WorkCenterRecord {
                work_center: work_center.clone(),
                created_at: TIMESTAMP.to_owned(),
                updated_at: TIMESTAMP.to_owned(),
            });
        }
        self.audit("resources.work_center.created", work_center.id().0);
        self.work_center_record(work_center.tenant_id(), work_center.id())
    }

    async fn update_work_center(
        &self,
        work_center: &WorkCenter,
        _actor_user_id: UserId,
    ) -> Result<WorkCenterRecord, ResourcesRepositoryError> {
        {
            let mut centers = lock(&self.work_centers);
            if centers.iter().any(|record| {
                record.work_center.tenant_id() == work_center.tenant_id()
                    && record.work_center.id() != work_center.id()
                    && same_code(
                        record.work_center.code().as_str(),
                        work_center.code().as_str(),
                    )
            }) {
                return Err(ResourcesRepositoryError::Conflict(
                    ConflictKind::DuplicateCode,
                ));
            }
            let record = centers
                .iter_mut()
                .find(|record| {
                    record.work_center.id() == work_center.id()
                        && record.work_center.tenant_id() == work_center.tenant_id()
                })
                .ok_or(ResourcesRepositoryError::NotFound)?;
            record.work_center = work_center.clone();
        }
        self.audit("resources.work_center.updated", work_center.id().0);
        self.work_center_record(work_center.tenant_id(), work_center.id())
    }

    async fn set_work_center_status(
        &self,
        tenant_id: TenantId,
        id: WorkCenterId,
        status: ResourceStatus,
        _actor_user_id: UserId,
    ) -> Result<WorkCenterRecord, ResourcesRepositoryError> {
        let changed = {
            let mut centers = lock(&self.work_centers);
            let record = centers
                .iter_mut()
                .find(|record| {
                    record.work_center.id() == id && record.work_center.tenant_id() == tenant_id
                })
                .ok_or(ResourcesRepositoryError::NotFound)?;
            record.work_center.set_status(status)
        };
        if changed {
            self.audit("resources.work_center.status_changed", id.0);
        }
        self.work_center_record(tenant_id, id)
    }

    async fn list_machines(
        &self,
        tenant_id: TenantId,
        status: Option<ResourceStatus>,
        work_center_id: Option<WorkCenterId>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MachineRecord>, ResourcesRepositoryError> {
        let items = lock(&self.machines)
            .iter()
            .filter(|record| record.machine.tenant_id() == tenant_id)
            .filter(|record| status.is_none_or(|status| record.machine.status() == status))
            .filter(|record| work_center_id.is_none_or(|id| record.machine.work_center_id() == id))
            .cloned()
            .collect();
        Ok(page(items, limit, offset))
    }

    async fn get_machine(
        &self,
        tenant_id: TenantId,
        id: MachineId,
    ) -> Result<MachineRecord, ResourcesRepositoryError> {
        self.machine_record(tenant_id, id)
    }

    async fn create_machine(
        &self,
        machine: &Machine,
        _actor_user_id: UserId,
    ) -> Result<MachineRecord, ResourcesRepositoryError> {
        let (work_center_code, center_status) = self.machine_center_code(machine)?;
        if center_status != ResourceStatus::Active {
            return Err(ResourcesRepositoryError::Conflict(
                ConflictKind::InactiveReference,
            ));
        }
        {
            let mut machines = lock(&self.machines);
            if machines.iter().any(|record| {
                record.machine.tenant_id() == machine.tenant_id()
                    && same_code(record.machine.code().as_str(), machine.code().as_str())
            }) {
                return Err(ResourcesRepositoryError::Conflict(
                    ConflictKind::DuplicateCode,
                ));
            }
            machines.push(MachineRecord {
                machine: machine.clone(),
                work_center_code,
                created_at: TIMESTAMP.to_owned(),
                updated_at: TIMESTAMP.to_owned(),
            });
        }
        self.audit("resources.machine.created", machine.id().0);
        self.machine_record(machine.tenant_id(), machine.id())
    }

    async fn update_machine(
        &self,
        machine: &Machine,
        _actor_user_id: UserId,
    ) -> Result<MachineRecord, ResourcesRepositoryError> {
        let (work_center_code, _) = self.machine_center_code(machine)?;
        {
            let mut machines = lock(&self.machines);
            if machines.iter().any(|record| {
                record.machine.tenant_id() == machine.tenant_id()
                    && record.machine.id() != machine.id()
                    && same_code(record.machine.code().as_str(), machine.code().as_str())
            }) {
                return Err(ResourcesRepositoryError::Conflict(
                    ConflictKind::DuplicateCode,
                ));
            }
            let record = machines
                .iter_mut()
                .find(|record| {
                    record.machine.id() == machine.id()
                        && record.machine.tenant_id() == machine.tenant_id()
                })
                .ok_or(ResourcesRepositoryError::NotFound)?;
            record.machine = machine.clone();
            record.work_center_code = work_center_code;
        }
        self.audit("resources.machine.updated", machine.id().0);
        self.machine_record(machine.tenant_id(), machine.id())
    }

    async fn set_machine_status(
        &self,
        tenant_id: TenantId,
        id: MachineId,
        status: ResourceStatus,
        _actor_user_id: UserId,
    ) -> Result<MachineRecord, ResourcesRepositoryError> {
        let changed = {
            let mut machines = lock(&self.machines);
            let record = machines
                .iter_mut()
                .find(|record| record.machine.id() == id && record.machine.tenant_id() == tenant_id)
                .ok_or(ResourcesRepositoryError::NotFound)?;
            record.machine.set_status(status)
        };
        if changed {
            self.audit("resources.machine.status_changed", id.0);
        }
        self.machine_record(tenant_id, id)
    }

    async fn list_job_functions(
        &self,
        tenant_id: TenantId,
        status: Option<ResourceStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<JobFunctionRecord>, ResourcesRepositoryError> {
        let items = lock(&self.job_functions)
            .iter()
            .filter(|record| record.job_function.tenant_id() == tenant_id)
            .filter(|record| status.is_none_or(|status| record.job_function.status() == status))
            .cloned()
            .collect();
        Ok(page(items, limit, offset))
    }

    async fn get_job_function(
        &self,
        tenant_id: TenantId,
        id: JobFunctionId,
    ) -> Result<JobFunctionRecord, ResourcesRepositoryError> {
        self.job_function_record(tenant_id, id)
    }

    async fn create_job_function(
        &self,
        job_function: &JobFunction,
        _actor_user_id: UserId,
    ) -> Result<JobFunctionRecord, ResourcesRepositoryError> {
        if self.duplicate_job_function(job_function) {
            return Err(ResourcesRepositoryError::Conflict(
                ConflictKind::DuplicateName,
            ));
        }
        self.seed_job_function(job_function.clone());
        self.audit("resources.job_function.created", job_function.id().0);
        self.job_function_record(job_function.tenant_id(), job_function.id())
    }

    async fn update_job_function(
        &self,
        job_function: &JobFunction,
        _actor_user_id: UserId,
    ) -> Result<JobFunctionRecord, ResourcesRepositoryError> {
        if self.duplicate_job_function(job_function) {
            return Err(ResourcesRepositoryError::Conflict(
                ConflictKind::DuplicateName,
            ));
        }
        {
            let mut functions = lock(&self.job_functions);
            let record = functions
                .iter_mut()
                .find(|record| {
                    record.job_function.id() == job_function.id()
                        && record.job_function.tenant_id() == job_function.tenant_id()
                })
                .ok_or(ResourcesRepositoryError::NotFound)?;
            record.job_function = job_function.clone();
        }
        self.audit("resources.job_function.updated", job_function.id().0);
        self.job_function_record(job_function.tenant_id(), job_function.id())
    }

    async fn set_job_function_status(
        &self,
        tenant_id: TenantId,
        id: JobFunctionId,
        status: ResourceStatus,
        _actor_user_id: UserId,
    ) -> Result<JobFunctionRecord, ResourcesRepositoryError> {
        let changed = {
            let mut functions = lock(&self.job_functions);
            let record = functions
                .iter_mut()
                .find(|record| {
                    record.job_function.id() == id && record.job_function.tenant_id() == tenant_id
                })
                .ok_or(ResourcesRepositoryError::NotFound)?;
            record.job_function.set_status(status)
        };
        if changed {
            self.audit("resources.job_function.status_changed", id.0);
        }
        self.job_function_record(tenant_id, id)
    }

    async fn list_employees(
        &self,
        tenant_id: TenantId,
        status: Option<ResourceStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<EmployeeRecord>, ResourcesRepositoryError> {
        let items = lock(&self.employees)
            .iter()
            .filter(|record| record.employee.tenant_id() == tenant_id)
            .filter(|record| status.is_none_or(|status| record.employee.status() == status))
            .cloned()
            .collect();
        Ok(page(items, limit, offset))
    }

    async fn get_employee(
        &self,
        tenant_id: TenantId,
        id: EmployeeId,
    ) -> Result<EmployeeRecord, ResourcesRepositoryError> {
        self.employee_record(tenant_id, id)
    }

    async fn create_employee(
        &self,
        employee: &Employee,
        _actor_user_id: UserId,
    ) -> Result<EmployeeRecord, ResourcesRepositoryError> {
        let function =
            self.job_function_record(employee.tenant_id(), employee.job_function_id())?;
        if function.job_function.status() != ResourceStatus::Active {
            return Err(ResourcesRepositoryError::Conflict(
                ConflictKind::InactiveReference,
            ));
        }
        if self.duplicate_registration(employee) {
            return Err(ResourcesRepositoryError::Conflict(
                ConflictKind::DuplicateRegistrationCode,
            ));
        }
        lock(&self.employees).push(EmployeeRecord {
            employee: employee.clone(),
            job_function_name: function.job_function.name().to_owned(),
            created_at: TIMESTAMP.to_owned(),
            updated_at: TIMESTAMP.to_owned(),
        });
        self.audit("resources.employee.created", employee.id().0);
        self.employee_record(employee.tenant_id(), employee.id())
    }

    async fn update_employee(
        &self,
        employee: &Employee,
        _actor_user_id: UserId,
    ) -> Result<EmployeeRecord, ResourcesRepositoryError> {
        let function =
            self.job_function_record(employee.tenant_id(), employee.job_function_id())?;
        if self.duplicate_registration(employee) {
            return Err(ResourcesRepositoryError::Conflict(
                ConflictKind::DuplicateRegistrationCode,
            ));
        }
        {
            let mut employees = lock(&self.employees);
            let record = employees
                .iter_mut()
                .find(|record| {
                    record.employee.id() == employee.id()
                        && record.employee.tenant_id() == employee.tenant_id()
                })
                .ok_or(ResourcesRepositoryError::NotFound)?;
            record.employee = employee.clone();
            record.job_function_name = function.job_function.name().to_owned();
        }
        self.audit("resources.employee.updated", employee.id().0);
        self.employee_record(employee.tenant_id(), employee.id())
    }

    async fn set_employee_status(
        &self,
        tenant_id: TenantId,
        id: EmployeeId,
        status: ResourceStatus,
        _actor_user_id: UserId,
    ) -> Result<EmployeeRecord, ResourcesRepositoryError> {
        let changed = {
            let mut employees = lock(&self.employees);
            let record = employees
                .iter_mut()
                .find(|record| {
                    record.employee.id() == id && record.employee.tenant_id() == tenant_id
                })
                .ok_or(ResourcesRepositoryError::NotFound)?;
            record.employee.set_status(status)
        };
        if changed {
            self.audit("resources.employee.status_changed", id.0);
        }
        self.employee_record(tenant_id, id)
    }

    async fn append_labor_rate(
        &self,
        tenant_id: TenantId,
        rate: &NewLaborRate,
        today: CivilDate,
        _actor_user_id: UserId,
    ) -> Result<LaborRateRecord, ResourcesRepositoryError> {
        *lock(&self.received_today) = Some(today);
        let center = self.work_center_record(tenant_id, rate.work_center_id)?;
        let mut rates = lock(&self.labor_rates);
        if let Some((_, _, existing)) = rates
            .iter()
            .find(|(tenant, key, _)| *tenant == tenant_id && *key == rate.idempotency_key)
        {
            return if rate.matches(existing) {
                Ok(existing.clone())
            } else {
                Err(ResourcesRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                ))
            };
        }
        if center.work_center.status() != ResourceStatus::Active {
            return Err(ResourcesRepositoryError::Domain(
                ResourcesError::InactiveResource,
            ));
        }
        let starts: Vec<CivilDate> = rates
            .iter()
            .filter(|(tenant, _, record)| {
                *tenant == tenant_id
                    && record.work_center_id == rate.work_center_id
                    && record.cancelled_at.is_none()
            })
            .map(|(_, _, record)| record.effective_from)
            .collect();
        RateSchedule::validate_new_rate(&starts, rate.effective_from, today)
            .map_err(ResourcesRepositoryError::Domain)?;
        let record = LaborRateRecord {
            id: rate.id,
            work_center_id: rate.work_center_id,
            hourly_rate: rate.hourly_rate,
            effective_from: rate.effective_from,
            created_at: TIMESTAMP.to_owned(),
            cancelled_at: None,
        };
        rates.push((tenant_id, rate.idempotency_key, record.clone()));
        drop(rates);
        self.audit("resources.labor_rate.created", rate.id.0);
        Ok(record)
    }

    async fn cancel_labor_rate(
        &self,
        tenant_id: TenantId,
        work_center_id: WorkCenterId,
        rate_id: LaborRateId,
        today: CivilDate,
        _actor_user_id: UserId,
    ) -> Result<LaborRateRecord, ResourcesRepositoryError> {
        *lock(&self.received_today) = Some(today);
        let mut rates = lock(&self.labor_rates);
        let (_, _, record) = rates
            .iter_mut()
            .find(|(tenant, _, record)| {
                *tenant == tenant_id
                    && record.work_center_id == work_center_id
                    && record.id == rate_id
            })
            .ok_or(ResourcesRepositoryError::NotFound)?;
        if record.cancelled_at.is_some() {
            return Ok(record.clone());
        }
        RateSchedule::ensure_cancellable(record.effective_from, today)
            .map_err(ResourcesRepositoryError::Domain)?;
        record.cancelled_at = Some(TIMESTAMP.to_owned());
        let cancelled = record.clone();
        drop(rates);
        self.audit("resources.labor_rate.cancelled", rate_id.0);
        Ok(cancelled)
    }

    async fn list_labor_rates(
        &self,
        tenant_id: TenantId,
        work_center_id: WorkCenterId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<LaborRateRecord>, ResourcesRepositoryError> {
        self.work_center_record(tenant_id, work_center_id)?;
        let mut items: Vec<LaborRateRecord> = lock(&self.labor_rates)
            .iter()
            .filter(|(tenant, _, record)| {
                *tenant == tenant_id && record.work_center_id == work_center_id
            })
            .map(|(_, _, record)| record.clone())
            .collect();
        items.sort_by_key(|record| record.effective_from);
        Ok(page(items, limit, offset))
    }

    async fn labor_rate_history(
        &self,
        tenant_id: TenantId,
        work_center_id: WorkCenterId,
    ) -> Result<Vec<LaborRateRecord>, ResourcesRepositoryError> {
        self.work_center_record(tenant_id, work_center_id)?;
        let history = lock(&self.labor_rates)
            .iter()
            .filter(|(tenant, _, record)| {
                *tenant == tenant_id && record.work_center_id == work_center_id
            })
            .map(|(_, _, record)| record.clone())
            .collect();
        self.cancel_after_read();
        Ok(history)
    }

    async fn append_machine_rate(
        &self,
        tenant_id: TenantId,
        rate: &NewMachineRate,
        today: CivilDate,
        _actor_user_id: UserId,
    ) -> Result<MachineRateRecord, ResourcesRepositoryError> {
        *lock(&self.received_today) = Some(today);
        let machine = self.machine_record(tenant_id, rate.machine_id)?;
        let mut rates = lock(&self.machine_rates);
        if let Some((_, _, existing)) = rates
            .iter()
            .find(|(tenant, key, _)| *tenant == tenant_id && *key == rate.idempotency_key)
        {
            return if rate.matches(existing) {
                Ok(existing.clone())
            } else {
                Err(ResourcesRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                ))
            };
        }
        if machine.machine.status() != ResourceStatus::Active {
            return Err(ResourcesRepositoryError::Domain(
                ResourcesError::InactiveResource,
            ));
        }
        let starts: Vec<CivilDate> = rates
            .iter()
            .filter(|(tenant, _, record)| {
                *tenant == tenant_id
                    && record.machine_id == rate.machine_id
                    && record.cancelled_at.is_none()
            })
            .map(|(_, _, record)| record.effective_from)
            .collect();
        RateSchedule::validate_new_rate(&starts, rate.effective_from, today)
            .map_err(ResourcesRepositoryError::Domain)?;
        let record = MachineRateRecord {
            id: rate.id,
            machine_id: rate.machine_id,
            composition: rate.composition,
            effective_from: rate.effective_from,
            created_at: TIMESTAMP.to_owned(),
            cancelled_at: None,
        };
        rates.push((tenant_id, rate.idempotency_key, record.clone()));
        drop(rates);
        self.audit("resources.machine_rate.created", rate.id.0);
        Ok(record)
    }

    async fn cancel_machine_rate(
        &self,
        tenant_id: TenantId,
        machine_id: MachineId,
        rate_id: MachineRateId,
        today: CivilDate,
        _actor_user_id: UserId,
    ) -> Result<MachineRateRecord, ResourcesRepositoryError> {
        *lock(&self.received_today) = Some(today);
        let mut rates = lock(&self.machine_rates);
        let (_, _, record) = rates
            .iter_mut()
            .find(|(tenant, _, record)| {
                *tenant == tenant_id && record.machine_id == machine_id && record.id == rate_id
            })
            .ok_or(ResourcesRepositoryError::NotFound)?;
        if record.cancelled_at.is_some() {
            return Ok(record.clone());
        }
        RateSchedule::ensure_cancellable(record.effective_from, today)
            .map_err(ResourcesRepositoryError::Domain)?;
        record.cancelled_at = Some(TIMESTAMP.to_owned());
        let cancelled = record.clone();
        drop(rates);
        self.audit("resources.machine_rate.cancelled", rate_id.0);
        Ok(cancelled)
    }

    async fn list_machine_rates(
        &self,
        tenant_id: TenantId,
        machine_id: MachineId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MachineRateRecord>, ResourcesRepositoryError> {
        self.machine_record(tenant_id, machine_id)?;
        let mut items: Vec<MachineRateRecord> = lock(&self.machine_rates)
            .iter()
            .filter(|(tenant, _, record)| *tenant == tenant_id && record.machine_id == machine_id)
            .map(|(_, _, record)| record.clone())
            .collect();
        items.sort_by_key(|record| record.effective_from);
        Ok(page(items, limit, offset))
    }

    async fn machine_rate_history(
        &self,
        tenant_id: TenantId,
        machine_id: MachineId,
    ) -> Result<Vec<MachineRateRecord>, ResourcesRepositoryError> {
        self.machine_record(tenant_id, machine_id)?;
        Ok(lock(&self.machine_rates)
            .iter()
            .filter(|(tenant, _, record)| *tenant == tenant_id && record.machine_id == machine_id)
            .map(|(_, _, record)| record.clone())
            .collect())
    }
}

struct Context {
    service: ResourcesService,
    actor: AuthenticatedSession,
    repository: Arc<FakeResources>,
    tenant_id: TenantId,
}

fn today() -> CivilDate {
    date("2026-12-16")
}

fn date(text: &str) -> CivilDate {
    CivilDate::parse(text).unwrap_or_else(|error| panic!("{text} must be valid: {error}"))
}

fn context(role: Role) -> Context {
    let tenant_id = TenantId(Uuid::new_v4());
    let user_id = UserId(Uuid::new_v4());
    let identity = IdentityService::new(
        Arc::new(FakeIdentityRepository {
            snapshot: IdentitySnapshot {
                user: User {
                    id: user_id,
                    email: "resources@example.test".to_owned(),
                },
                memberships: vec![TenantMembership {
                    tenant: Tenant {
                        id: tenant_id,
                        name: "Fábrica".to_owned(),
                        slug: "fabrica".to_owned(),
                    },
                    membership: Membership {
                        user_id,
                        tenant_id,
                        is_owner: role == Role::Owner,
                        role,
                    },
                }],
                active_tenant_id: Some(tenant_id),
            },
        }),
        JWT_SECRET,
    )
    .unwrap_or_else(|error| panic!("identity service must be valid: {error}"));
    let repository = Arc::new(FakeResources::default());
    let service =
        ResourcesService::new(identity, repository.clone(), Arc::new(FixedClock(today())));
    Context {
        service,
        actor: AuthenticatedSession {
            user_id,
            session_id: SessionId(Uuid::new_v4()),
        },
        repository,
        tenant_id,
    }
}

fn foreign_work_center(context: &Context, status: ResourceStatus) -> WorkCenter {
    let mut center = WorkCenter::new(
        WorkCenterId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        WorkCenterFields::parse("Costura", "COST", None).unwrap_or_else(|error| panic!("{error}")),
    );
    center.set_status(status);
    context.repository.seed_work_center(center.clone());
    center
}

async fn create_center(context: &Context, code: &str) -> WorkCenterRecord {
    context
        .service
        .create_work_center(&context.actor, "Costura", code, None)
        .await
        .unwrap_or_else(|error| panic!("work center must be created: {error}"))
}

async fn create_machine(context: &Context, center: WorkCenterId, code: &str) -> MachineRecord {
    context
        .service
        .create_machine(&context.actor, "Reta industrial", code, center)
        .await
        .unwrap_or_else(|error| panic!("machine must be created: {error}"))
}

#[test]
fn required_permissions_declare_each_operation() {
    assert_eq!(
        required_permissions(ResourcesOperation::ReadResources),
        &[Permission::ResourcesRead]
    );
    assert_eq!(
        required_permissions(ResourcesOperation::ManageResources),
        &[Permission::ResourcesManage]
    );
    assert_eq!(
        required_permissions(ResourcesOperation::ReadEmployees),
        &[Permission::ResourcesEmployeesRead]
    );
    assert_eq!(
        required_permissions(ResourcesOperation::ManageEmployees),
        &[Permission::ResourcesEmployeesManage]
    );
}

#[tokio::test]
async fn production_manager_maintains_work_centers_and_machines() {
    let context = context(Role::ProductionManager);
    let center = create_center(&context, "COST").await;
    assert_eq!(center.work_center.code().as_str(), "COST");
    assert_eq!(center.work_center.tenant_id(), context.tenant_id);
    assert_eq!(center.work_center.status(), ResourceStatus::Active);

    let machine = create_machine(&context, center.work_center.id(), "RETA-01").await;
    assert_eq!(machine.machine.work_center_id(), center.work_center.id());
    assert_eq!(machine.work_center_code, "COST");

    let updated = context
        .service
        .update_work_center(
            &context.actor,
            center.work_center.id(),
            "Costura fina",
            "COST",
            Some("Linha 2"),
        )
        .await
        .unwrap_or_else(|error| panic!("work center must be updated: {error}"));
    assert_eq!(updated.work_center.name(), "Costura fina");
    assert_eq!(updated.work_center.description(), Some("Linha 2"));

    let other_center = create_center(&context, "CORT").await;
    let moved = context
        .service
        .update_machine(
            &context.actor,
            machine.machine.id(),
            "Reta 01",
            "RETA-01",
            other_center.work_center.id(),
        )
        .await
        .unwrap_or_else(|error| panic!("machine must be updated: {error}"));
    assert_eq!(
        moved.machine.work_center_id(),
        other_center.work_center.id()
    );
    assert_eq!(moved.work_center_code, "CORT");

    let inactive = context
        .service
        .set_machine_status(
            &context.actor,
            machine.machine.id(),
            ResourceStatus::Inactive,
        )
        .await
        .unwrap_or_else(|error| panic!("machine must be inactivated: {error}"));
    assert_eq!(inactive.machine.status(), ResourceStatus::Inactive);
    let repeated = context
        .service
        .set_machine_status(
            &context.actor,
            machine.machine.id(),
            ResourceStatus::Inactive,
        )
        .await
        .unwrap_or_else(|error| panic!("repeated inactivation must succeed: {error}"));
    assert_eq!(repeated.machine.status(), ResourceStatus::Inactive);

    let found = context
        .service
        .get_machine(&context.actor, machine.machine.id())
        .await
        .unwrap_or_else(|error| panic!("inactive machine stays readable: {error}"));
    assert_eq!(found.machine.status(), ResourceStatus::Inactive);
    let active_machines = context
        .service
        .list_machines(&context.actor, Some(ResourceStatus::Active), None, 25, 0)
        .await
        .unwrap_or_else(|error| panic!("machines must be listed: {error}"));
    assert!(active_machines.is_empty());
    let centers = context
        .service
        .list_work_centers(&context.actor, None, 25, 0)
        .await
        .unwrap_or_else(|error| panic!("work centers must be listed: {error}"));
    assert_eq!(centers.len(), 2);

    assert_eq!(
        context.repository.audit_actions(),
        [
            "resources.work_center.created",
            "resources.machine.created",
            "resources.work_center.updated",
            "resources.work_center.created",
            "resources.machine.updated",
            "resources.machine.status_changed",
        ]
    );
}

#[tokio::test]
async fn auditor_reads_work_centers_and_machines_but_cannot_change_them() {
    let manager = context(Role::ProductionManager);
    let center = create_center(&manager, "COST").await;
    let machine = create_machine(&manager, center.work_center.id(), "RETA-01").await;
    let auditor = context(Role::Auditor);
    auditor.repository.seed_work_center(WorkCenter::new(
        WorkCenterId(Uuid::new_v4()),
        auditor.tenant_id,
        WorkCenterFields::parse("Costura", "COST", None).unwrap_or_else(|error| panic!("{error}")),
    ));
    assert!(
        auditor
            .service
            .list_work_centers(&auditor.actor, None, 25, 0)
            .await
            .is_ok()
    );
    assert!(
        auditor
            .service
            .list_machines(&auditor.actor, None, None, 25, 0)
            .await
            .is_ok()
    );
    assert_eq!(
        auditor
            .service
            .create_work_center(&auditor.actor, "Corte", "CORT", None)
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
    assert_eq!(
        auditor
            .service
            .create_machine(&auditor.actor, "Reta", "RETA-02", center.work_center.id())
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
    assert_eq!(
        auditor
            .service
            .update_work_center(&auditor.actor, center.work_center.id(), "X", "Y", None)
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
    assert_eq!(
        auditor
            .service
            .set_machine_status(
                &auditor.actor,
                machine.machine.id(),
                ResourceStatus::Inactive
            )
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
}

#[tokio::test]
async fn catalog_manager_cannot_read_or_change_work_centers_and_machines() {
    let context = context(Role::CatalogManager);
    assert_eq!(
        context
            .service
            .list_work_centers(&context.actor, None, 25, 0)
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
    assert_eq!(
        context
            .service
            .get_machine(&context.actor, MachineId(Uuid::new_v4()))
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
    assert_eq!(
        context
            .service
            .create_work_center(&context.actor, "Corte", "CORT", None)
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
}

#[tokio::test]
async fn foreign_or_missing_work_centers_and_machines_respond_not_found() {
    let context = context(Role::ProductionManager);
    let foreign = foreign_work_center(&context, ResourceStatus::Active);
    assert_eq!(
        context
            .service
            .get_work_center(&context.actor, foreign.id())
            .await
            .err(),
        Some(ResourcesApplicationError::NotFound)
    );
    assert_eq!(
        context
            .service
            .update_work_center(&context.actor, foreign.id(), "Corte", "CORT", None)
            .await
            .err(),
        Some(ResourcesApplicationError::NotFound)
    );
    assert_eq!(
        context
            .service
            .set_work_center_status(&context.actor, foreign.id(), ResourceStatus::Inactive)
            .await
            .err(),
        Some(ResourcesApplicationError::NotFound)
    );
    assert_eq!(
        context
            .service
            .create_machine(&context.actor, "Reta", "RETA-01", foreign.id())
            .await
            .err(),
        Some(ResourcesApplicationError::NotFound)
    );
    assert_eq!(
        context
            .service
            .create_machine(
                &context.actor,
                "Reta",
                "RETA-01",
                WorkCenterId(Uuid::new_v4())
            )
            .await
            .err(),
        Some(ResourcesApplicationError::NotFound)
    );
    let center = create_center(&context, "COST").await;
    let machine = create_machine(&context, center.work_center.id(), "RETA-01").await;
    assert_eq!(
        context
            .service
            .update_machine(
                &context.actor,
                machine.machine.id(),
                "Reta",
                "RETA-01",
                foreign.id()
            )
            .await
            .err(),
        Some(ResourcesApplicationError::NotFound)
    );
    assert_eq!(
        context
            .service
            .get_machine(&context.actor, MachineId(Uuid::new_v4()))
            .await
            .err(),
        Some(ResourcesApplicationError::NotFound)
    );
}

#[tokio::test]
async fn duplicate_codes_and_inactive_work_centers_conflict() {
    let context = context(Role::ProductionManager);
    let center = create_center(&context, "COST").await;
    assert_eq!(
        context
            .service
            .create_work_center(&context.actor, "Outra", " cost ", None)
            .await
            .err(),
        Some(ResourcesApplicationError::Conflict(
            ConflictKind::DuplicateCode
        ))
    );
    create_machine(&context, center.work_center.id(), "RETA-01").await;
    assert_eq!(
        context
            .service
            .create_machine(&context.actor, "Reta", "reta-01", center.work_center.id())
            .await
            .err(),
        Some(ResourcesApplicationError::Conflict(
            ConflictKind::DuplicateCode
        ))
    );

    let inactive = create_center(&context, "CORT").await;
    context
        .service
        .set_work_center_status(
            &context.actor,
            inactive.work_center.id(),
            ResourceStatus::Inactive,
        )
        .await
        .unwrap_or_else(|error| panic!("work center must be inactivated: {error}"));
    assert_eq!(
        context
            .service
            .create_machine(&context.actor, "Reta", "RETA-02", inactive.work_center.id())
            .await
            .err(),
        Some(ResourcesApplicationError::Conflict(
            ConflictKind::InactiveReference
        ))
    );
}

#[tokio::test]
async fn invalid_pages_and_fields_are_rejected_before_lookups() {
    let context = context(Role::ProductionManager);
    for (limit, offset) in [(101, 0), (0, 0), (25, 10_001)] {
        assert_eq!(
            context
                .service
                .list_work_centers(&context.actor, None, limit, offset)
                .await
                .err(),
            Some(ResourcesApplicationError::Validation),
            "{limit} {offset}"
        );
        assert_eq!(
            context
                .service
                .list_machines(&context.actor, None, None, limit, offset)
                .await
                .err(),
            Some(ResourcesApplicationError::Validation),
            "{limit} {offset}"
        );
    }
    assert_eq!(
        context
            .service
            .create_machine(&context.actor, "", "RETA-01", WorkCenterId(Uuid::new_v4()))
            .await
            .err(),
        Some(ResourcesApplicationError::Validation)
    );
    assert_eq!(
        context
            .service
            .update_work_center(
                &context.actor,
                WorkCenterId(Uuid::new_v4()),
                "Corte",
                "",
                None
            )
            .await
            .err(),
        Some(ResourcesApplicationError::Validation)
    );
    let unauthorized = self::context(Role::CatalogManager);
    assert_eq!(
        unauthorized
            .service
            .list_work_centers(&unauthorized.actor, None, 500, 0)
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
}

async fn create_function(context: &Context, name: &str) -> JobFunctionRecord {
    context
        .service
        .create_job_function(&context.actor, name)
        .await
        .unwrap_or_else(|error| panic!("job function must be created: {error}"))
}

#[test]
fn employee_operations_never_depend_on_resource_permissions() {
    for operation in [
        ResourcesOperation::ReadEmployees,
        ResourcesOperation::ManageEmployees,
    ] {
        let permissions = required_permissions(operation);
        assert!(!permissions.contains(&Permission::ResourcesRead));
        assert!(!permissions.contains(&Permission::ResourcesManage));
    }
}

#[tokio::test]
async fn production_manager_maintains_job_functions_and_employees() {
    let context = context(Role::ProductionManager);
    let function = create_function(&context, "Costureira").await;
    assert_eq!(function.job_function.name(), "Costureira");
    let employee = context
        .service
        .create_employee(
            &context.actor,
            "Ana Souza",
            Some("M-001"),
            function.job_function.id(),
        )
        .await
        .unwrap_or_else(|error| panic!("employee must be created: {error}"));
    assert_eq!(employee.job_function_name, "Costureira");
    assert_eq!(employee.employee.status(), ResourceStatus::Active);

    let renamed = context
        .service
        .update_job_function(&context.actor, function.job_function.id(), "Costureira II")
        .await
        .unwrap_or_else(|error| panic!("job function must be renamed: {error}"));
    assert_eq!(renamed.job_function.name(), "Costureira II");
    let updated = context
        .service
        .update_employee(
            &context.actor,
            employee.employee.id(),
            "Ana S.",
            None,
            function.job_function.id(),
        )
        .await
        .unwrap_or_else(|error| panic!("employee must be updated: {error}"));
    assert_eq!(updated.employee.registration_code(), None);
    let inactive = context
        .service
        .set_employee_status(
            &context.actor,
            employee.employee.id(),
            ResourceStatus::Inactive,
        )
        .await
        .unwrap_or_else(|error| panic!("employee must be inactivated: {error}"));
    assert_eq!(inactive.employee.status(), ResourceStatus::Inactive);
    let read = context
        .service
        .get_employee(&context.actor, employee.employee.id())
        .await
        .unwrap_or_else(|error| panic!("inactive employee stays readable: {error}"));
    assert_eq!(read.employee.status(), ResourceStatus::Inactive);

    context
        .service
        .set_job_function_status(
            &context.actor,
            function.job_function.id(),
            ResourceStatus::Inactive,
        )
        .await
        .unwrap_or_else(|error| panic!("job function must be inactivated: {error}"));
    let unchanged = context
        .service
        .get_employee(&context.actor, employee.employee.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        unchanged.employee.job_function_id(),
        function.job_function.id()
    );
    assert_eq!(
        context
            .service
            .create_employee(&context.actor, "Bia", None, function.job_function.id())
            .await
            .err(),
        Some(ResourcesApplicationError::Conflict(
            ConflictKind::InactiveReference
        ))
    );
    assert_eq!(
        context
            .service
            .list_employees(&context.actor, Some(ResourceStatus::Inactive), 25, 0)
            .await
            .map(|employees| employees.len()),
        Ok(1)
    );
    assert_eq!(
        context
            .service
            .list_job_functions(&context.actor, None, 25, 0)
            .await
            .map(|functions| functions.len()),
        Ok(1)
    );
    assert_eq!(
        context.repository.audit_actions(),
        [
            "resources.job_function.created",
            "resources.employee.created",
            "resources.job_function.updated",
            "resources.employee.updated",
            "resources.employee.status_changed",
            "resources.job_function.status_changed",
        ]
    );
    assert!(
        context
            .repository
            .audit_entity_ids()
            .iter()
            .all(|id| *id == employee.employee.id().0 || *id == function.job_function.id().0)
    );
}

#[tokio::test]
async fn employees_require_their_own_permissions() {
    let auditor = context(Role::Auditor);
    assert!(
        auditor
            .service
            .list_job_functions(&auditor.actor, None, 25, 0)
            .await
            .is_ok()
    );
    assert_eq!(
        auditor
            .service
            .create_job_function(&auditor.actor, "Cortador")
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
    assert_eq!(
        auditor
            .service
            .list_employees(&auditor.actor, None, 25, 0)
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
    assert_eq!(
        auditor
            .service
            .get_employee(&auditor.actor, EmployeeId(Uuid::new_v4()))
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
    assert_eq!(
        auditor
            .service
            .create_employee(&auditor.actor, "Ana", None, JobFunctionId(Uuid::new_v4()))
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
    assert_eq!(
        auditor
            .service
            .set_employee_status(
                &auditor.actor,
                EmployeeId(Uuid::new_v4()),
                ResourceStatus::Inactive
            )
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
    let catalog = context(Role::CatalogManager);
    assert_eq!(
        catalog
            .service
            .list_job_functions(&catalog.actor, None, 25, 0)
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
    assert_eq!(
        catalog
            .service
            .list_employees(&catalog.actor, None, 25, 0)
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
}

#[tokio::test]
async fn duplicate_names_registrations_and_foreign_functions_are_rejected() {
    let context = context(Role::ProductionManager);
    let function = create_function(&context, "Costureira").await;
    assert_eq!(
        context
            .service
            .create_job_function(&context.actor, " costureira ")
            .await
            .err(),
        Some(ResourcesApplicationError::Conflict(
            ConflictKind::DuplicateName
        ))
    );
    context
        .service
        .create_employee(
            &context.actor,
            "Ana",
            Some("M-001"),
            function.job_function.id(),
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        context
            .service
            .create_employee(
                &context.actor,
                "Bia",
                Some("m-001"),
                function.job_function.id()
            )
            .await
            .err(),
        Some(ResourcesApplicationError::Conflict(
            ConflictKind::DuplicateRegistrationCode
        ))
    );
    for _ in 0..2 {
        context
            .service
            .create_employee(
                &context.actor,
                "Sem matrícula",
                None,
                function.job_function.id(),
            )
            .await
            .unwrap_or_else(|error| panic!("employees without registration are allowed: {error}"));
    }
    let foreign = JobFunction::new(
        JobFunctionId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        JobFunctionFields::parse("Cortador").unwrap_or_else(|error| panic!("{error}")),
    );
    context.repository.seed_job_function(foreign.clone());
    assert_eq!(
        context
            .service
            .create_employee(&context.actor, "Caio", None, foreign.id())
            .await
            .err(),
        Some(ResourcesApplicationError::NotFound)
    );
    assert_eq!(
        context
            .service
            .get_job_function(&context.actor, foreign.id())
            .await
            .err(),
        Some(ResourcesApplicationError::NotFound)
    );
    assert_eq!(
        context
            .service
            .create_employee(&context.actor, "", None, foreign.id())
            .await
            .err(),
        Some(ResourcesApplicationError::Validation)
    );
}

fn decimal(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap_or_else(|error| panic!("{text}: {error}"))
}

#[test]
fn rate_operations_require_resource_and_cost_permissions() {
    assert_eq!(
        required_permissions(ResourcesOperation::ReadRates),
        &[Permission::ResourcesRead, Permission::InventoryCostsRead]
    );
    assert_eq!(
        required_permissions(ResourcesOperation::ManageRates),
        &[Permission::ResourcesManage, Permission::InventoryCostsRead]
    );
}

async fn add_machine_rate(
    context: &Context,
    machine_id: MachineId,
    key: Uuid,
    components: (&str, &str, &str),
    effective_from: &str,
) -> Result<MachineRateRecord, ResourcesApplicationError> {
    context
        .service
        .add_machine_rate(
            &context.actor,
            machine_id,
            Some(key),
            components.0,
            components.1,
            components.2,
            effective_from,
        )
        .await
}

#[tokio::test]
async fn machine_rates_follow_effective_dates_and_keep_history() {
    let context = context(Role::ProductionManager);
    let center = create_center(&context, "COST").await;
    let machine = create_machine(&context, center.work_center.id(), "RETA-01").await;
    let machine_id = machine.machine.id();
    let first = add_machine_rate(
        &context,
        machine_id,
        Uuid::new_v4(),
        ("5", "4", "3"),
        "2026-01-01",
    )
    .await
    .unwrap_or_else(|error| panic!("first rate may start in the past: {error}"));
    assert_eq!(first.composition.total().value(), decimal("12"));
    assert_eq!(context.repository.received_today(), Some(today()));
    let adjustment = add_machine_rate(
        &context,
        machine_id,
        Uuid::new_v4(),
        ("6", "5", "4"),
        "2027-03-01",
    )
    .await
    .unwrap_or_else(|error| panic!("future adjustment must be accepted: {error}"));
    assert_eq!(adjustment.composition.total().value(), decimal("15"));

    for (day, expected) in [
        ("2025-12-31", None),
        ("2027-02-15", Some(first.id)),
        ("2027-03-01", Some(adjustment.id)),
        ("2027-03-10", Some(adjustment.id)),
    ] {
        let effective = context
            .service
            .effective_machine_rate(&context.actor, machine_id, Some(day))
            .await
            .unwrap_or_else(|error| panic!("effective rate must be readable: {error}"));
        assert_eq!(effective.date, date(day));
        assert_eq!(effective.rate.map(|rate| rate.id), expected, "{day}");
    }

    for (start, expected) in [
        ("2027-03-01", ConflictKind::RateNotAfterLatest),
        ("2027-02-01", ConflictKind::RateNotAfterLatest),
    ] {
        assert_eq!(
            add_machine_rate(&context, machine_id, Uuid::new_v4(), ("1", "1", "1"), start)
                .await
                .err(),
            Some(ResourcesApplicationError::Conflict(expected)),
            "{start}"
        );
    }

    let cancelled = context
        .service
        .cancel_machine_rate(&context.actor, machine_id, adjustment.id)
        .await
        .unwrap_or_else(|error| panic!("future rate must be cancellable: {error}"));
    assert!(cancelled.cancelled_at.is_some());
    let repeated = context
        .service
        .cancel_machine_rate(&context.actor, machine_id, adjustment.id)
        .await
        .unwrap_or_else(|error| panic!("repeated cancellation must succeed: {error}"));
    assert_eq!(repeated, cancelled);
    assert_eq!(
        context
            .service
            .cancel_machine_rate(&context.actor, machine_id, first.id)
            .await
            .err(),
        Some(ResourcesApplicationError::Conflict(
            ConflictKind::RateAlreadyEffective
        ))
    );
    let after_cancel = context
        .service
        .effective_machine_rate(&context.actor, machine_id, Some("2027-03-10"))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(after_cancel.rate.map(|rate| rate.id), Some(first.id));
    assert_eq!(
        add_machine_rate(
            &context,
            machine_id,
            Uuid::new_v4(),
            ("1", "1", "1"),
            "2026-12-15"
        )
        .await
        .err(),
        Some(ResourcesApplicationError::Conflict(
            ConflictKind::RateBeforeToday
        ))
    );
    add_machine_rate(
        &context,
        machine_id,
        Uuid::new_v4(),
        ("7", "0", "0"),
        "2027-03-01",
    )
    .await
    .unwrap_or_else(|error| panic!("a cancelled start can be reused: {error}"));

    let history = context
        .service
        .list_machine_rates(&context.actor, machine_id, 25, 0)
        .await
        .unwrap_or_else(|error| panic!("history must be readable: {error}"));
    assert_eq!(history.len(), 3);
    assert_eq!(history[0], first);
    assert_eq!(
        context
            .repository
            .audit_actions()
            .iter()
            .filter(|action| action.starts_with("resources.machine_rate."))
            .count(),
        4
    );
}

#[tokio::test]
async fn labor_rates_belong_to_work_centers() {
    let context = context(Role::ProductionManager);
    let center = create_center(&context, "COST").await;
    let center_id = center.work_center.id();
    let rate = context
        .service
        .add_labor_rate(
            &context.actor,
            center_id,
            Some(Uuid::new_v4()),
            "18.50",
            "2027-02-01",
        )
        .await
        .unwrap_or_else(|error| panic!("labor rate must be added: {error}"));
    assert_eq!(rate.hourly_rate.value(), decimal("18.5"));
    assert_eq!(rate.work_center_id, center_id);
    let effective = context
        .service
        .effective_labor_rate(&context.actor, center_id, Some("2027-02-01"))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(effective.rate.map(|found| found.id), Some(rate.id));
    let none = context
        .service
        .effective_labor_rate(&context.actor, center_id, Some("2026-12-10"))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(none.rate, None);
    assert_eq!(
        context
            .service
            .list_labor_rates(&context.actor, center_id, 25, 0)
            .await
            .map(|rates| rates.len()),
        Ok(1)
    );
    let cancelled = context
        .service
        .cancel_labor_rate(&context.actor, center_id, rate.id)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(cancelled.cancelled_at.is_some());
    assert_eq!(
        context
            .service
            .cancel_labor_rate(&context.actor, center_id, LaborRateId(Uuid::new_v4()))
            .await
            .err(),
        Some(ResourcesApplicationError::NotFound)
    );
}

#[tokio::test]
async fn rates_require_cost_permission_and_respect_roles() {
    let manager = context(Role::ProductionManager);
    let center = create_center(&manager, "COST").await;
    let center_id = center.work_center.id();
    assert!(
        manager
            .service
            .list_labor_rates(&manager.actor, center_id, 25, 0)
            .await
            .is_ok()
    );

    let auditor = context(Role::Auditor);
    auditor.repository.seed_work_center(WorkCenter::new(
        center_id,
        auditor.tenant_id,
        WorkCenterFields::parse("Costura", "COST", None).unwrap_or_else(|error| panic!("{error}")),
    ));
    assert!(
        auditor
            .service
            .list_labor_rates(&auditor.actor, center_id, 25, 0)
            .await
            .is_ok()
    );
    assert!(
        auditor
            .service
            .effective_labor_rate(&auditor.actor, center_id, Some("2027-01-01"))
            .await
            .is_ok()
    );
    assert_eq!(
        auditor
            .service
            .add_labor_rate(
                &auditor.actor,
                center_id,
                Some(Uuid::new_v4()),
                "1",
                "2027-01-01"
            )
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );
    assert_eq!(
        auditor
            .service
            .cancel_labor_rate(&auditor.actor, center_id, LaborRateId(Uuid::new_v4()))
            .await
            .err(),
        Some(ResourcesApplicationError::Forbidden)
    );

    for role in [Role::InventoryManager, Role::CatalogManager] {
        let context = context(role);
        assert_eq!(
            context
                .service
                .list_machine_rates(&context.actor, MachineId(Uuid::new_v4()), 25, 0)
                .await
                .err(),
            Some(ResourcesApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(
            context
                .service
                .effective_machine_rate(&context.actor, MachineId(Uuid::new_v4()), None)
                .await
                .err(),
            Some(ResourcesApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(
            context
                .service
                .add_machine_rate(
                    &context.actor,
                    MachineId(Uuid::new_v4()),
                    None,
                    "x",
                    "1",
                    "1",
                    "bad"
                )
                .await
                .err(),
            Some(ResourcesApplicationError::Forbidden),
            "{role:?}"
        );
    }
}

#[tokio::test]
async fn rate_inputs_tenancy_status_and_idempotency_are_enforced() {
    let context = context(Role::ProductionManager);
    let center = create_center(&context, "COST").await;
    let machine = create_machine(&context, center.work_center.id(), "RETA-01").await;
    let machine_id = machine.machine.id();

    for (key, components, start) in [
        (None, ("1", "1", "1"), "2027-01-01"),
        (Some(Uuid::new_v4()), ("1.0000001", "1", "1"), "2027-01-01"),
        (Some(Uuid::new_v4()), ("-1", "1", "1"), "2027-01-01"),
        (Some(Uuid::new_v4()), ("1", "1", "1"), "2027-02-30"),
        (Some(Uuid::new_v4()), ("1", "1", "1"), "1999-12-31"),
    ] {
        assert_eq!(
            context
                .service
                .add_machine_rate(
                    &context.actor,
                    MachineId(Uuid::new_v4()),
                    key,
                    components.0,
                    components.1,
                    components.2,
                    start
                )
                .await
                .err(),
            Some(ResourcesApplicationError::Validation),
            "{key:?} {components:?} {start}"
        );
    }
    for query in [None, Some("2027-13-01"), Some("2027/01/01")] {
        assert_eq!(
            context
                .service
                .effective_machine_rate(&context.actor, machine_id, query)
                .await
                .err(),
            Some(ResourcesApplicationError::Validation),
            "{query:?}"
        );
    }
    assert_eq!(
        add_machine_rate(
            &context,
            MachineId(Uuid::new_v4()),
            Uuid::new_v4(),
            ("1", "1", "1"),
            "2027-01-01"
        )
        .await
        .err(),
        Some(ResourcesApplicationError::NotFound)
    );
    let foreign = foreign_work_center(&context, ResourceStatus::Active);
    assert_eq!(
        context
            .service
            .add_labor_rate(
                &context.actor,
                foreign.id(),
                Some(Uuid::new_v4()),
                "1",
                "2027-01-01"
            )
            .await
            .err(),
        Some(ResourcesApplicationError::NotFound)
    );
    assert_eq!(
        context
            .service
            .list_labor_rates(&context.actor, foreign.id(), 25, 0)
            .await
            .err(),
        Some(ResourcesApplicationError::NotFound)
    );
    assert_eq!(
        context
            .service
            .effective_labor_rate(&context.actor, foreign.id(), Some("2027-01-01"))
            .await
            .err(),
        Some(ResourcesApplicationError::NotFound)
    );

    let key = Uuid::new_v4();
    let original = add_machine_rate(&context, machine_id, key, ("5", "4", "3"), "2026-01-01")
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    add_machine_rate(
        &context,
        machine_id,
        Uuid::new_v4(),
        ("6", "5", "4"),
        "2027-03-01",
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));
    let replay = add_machine_rate(&context, machine_id, key, ("5.0", "4", "3"), "2026-01-01")
        .await
        .unwrap_or_else(|error| panic!("replay must return the original rate: {error}"));
    assert_eq!(replay, original);
    assert_eq!(
        add_machine_rate(&context, machine_id, key, ("5", "4", "3.5"), "2026-01-01")
            .await
            .err(),
        Some(ResourcesApplicationError::Conflict(
            ConflictKind::IdempotencyKeyReused
        ))
    );

    context
        .service
        .set_machine_status(&context.actor, machine_id, ResourceStatus::Inactive)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        add_machine_rate(
            &context,
            machine_id,
            Uuid::new_v4(),
            ("1", "1", "1"),
            "2027-06-01"
        )
        .await
        .err(),
        Some(ResourcesApplicationError::Conflict(
            ConflictKind::InactiveResource
        ))
    );
    assert_eq!(
        context
            .service
            .list_machine_rates(&context.actor, machine_id, 101, 0)
            .await
            .err(),
        Some(ResourcesApplicationError::Validation)
    );
}

#[tokio::test]
async fn effective_rate_comes_from_a_single_consistent_read() {
    let context = context(Role::ProductionManager);
    let center = create_center(&context, "COST").await;
    let center_id = center.work_center.id();
    let rate = context
        .service
        .add_labor_rate(
            &context.actor,
            center_id,
            Some(Uuid::new_v4()),
            "18.50",
            "2027-02-01",
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    *lock(&context.repository.cancel_after_rate_read) = true;
    let effective = context
        .service
        .effective_labor_rate(&context.actor, center_id, Some("2027-02-01"))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        effective.rate,
        Some(rate),
        "the effective rate must come from the same read that chose it"
    );
}
