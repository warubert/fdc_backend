//! Contexto Resources (ADR-019): centros de trabalho, máquinas, funções, colaboradores e
//! taxas por hora com vigência. Domínio puro, sem SQLx, Axum nem I/O.

use crate::identity::TenantId;
use rust_decimal::Decimal;
use std::fmt;
use thiserror::Error;
use uuid::Uuid;

pub mod application;
pub mod infrastructure;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct WorkCenterId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MachineId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct JobFunctionId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct EmployeeId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct LaborRateId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MachineRateId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ResourcesError {
    #[error("resources input is invalid")]
    Validation,
    #[error("rate exceeds the supported decimal precision")]
    Precision,
    #[error("referenced resource is inactive")]
    InactiveReference,
    #[error("resource is inactive")]
    InactiveResource,
    #[error("referenced resource belongs to another tenant")]
    CrossTenantReference,
    #[error("rate must start after the latest non-cancelled rate")]
    RateNotAfterLatest,
    #[error("rate adjustment cannot start before today")]
    RateBeforeToday,
    #[error("rate is already in effect")]
    RateAlreadyEffective,
}

/// Estado de um recurso; as transições `active ⇄ inactive` são idempotentes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResourceStatus {
    Active,
    Inactive,
}

impl ResourceStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Inactive => "inactive",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "active" => Some(Self::Active),
            "inactive" => Some(Self::Inactive),
            _ => None,
        }
    }
}

const MAX_CODE_CHARS: usize = 30;

/// Código de negócio de centro, máquina ou matrícula de colaborador: sem espaços nas pontas,
/// 1–30 caracteres e sem caracteres de controle. A unicidade sem distinção de maiúsculas e
/// minúsculas é garantida pelo banco.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourceCode(String);

impl ResourceCode {
    pub fn parse(value: &str) -> Result<Self, ResourcesError> {
        let value = value.trim();
        let length = value.chars().count();
        if length == 0 || length > MAX_CODE_CHARS || value.chars().any(char::is_control) {
            return Err(ResourcesError::Validation);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Data civil do calendário gregoriano, sem hora nem fuso. Datas informadas pelo cliente
/// (`parse`) ficam entre 2000-01-01 e 9999-12-31; a conversão a partir de dias desde a
/// época Unix aceita qualquer data entre os anos 0 e 9999.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CivilDate {
    year: u16,
    month: u8,
    day: u8,
}

const MIN_INPUT_YEAR: u16 = 2000;
const MAX_YEAR: u16 = 9999;

impl CivilDate {
    /// Interpreta estritamente `AAAA-MM-DD`.
    pub fn parse(text: &str) -> Result<Self, ResourcesError> {
        let bytes = text.as_bytes();
        let well_formed = bytes.len() == 10
            && bytes[4] == b'-'
            && bytes[7] == b'-'
            && bytes
                .iter()
                .enumerate()
                .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit());
        if !well_formed {
            return Err(ResourcesError::Validation);
        }
        let year = digits(&bytes[0..4]);
        let month = digits(&bytes[5..7]);
        let day = digits(&bytes[8..10]);
        if year < u32::from(MIN_INPUT_YEAR) {
            return Err(ResourcesError::Validation);
        }
        Self::from_parts(year, month, day)
    }

    /// Converte dias desde 1970-01-01 (algoritmo `civil_from_days` de Howard Hinnant).
    pub fn from_days_since_unix_epoch(days: i64) -> Result<Self, ResourcesError> {
        let shifted = days
            .checked_add(719_468)
            .ok_or(ResourcesError::Validation)?;
        let era = shifted.div_euclid(146_097);
        let day_of_era = shifted.rem_euclid(146_097);
        let year_of_era =
            (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_index = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month_index + 2) / 5 + 1;
        let month = if month_index < 10 {
            month_index + 3
        } else {
            month_index - 9
        };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        let year = u32::try_from(year).map_err(|_| ResourcesError::Validation)?;
        let month = u32::try_from(month).map_err(|_| ResourcesError::Validation)?;
        let day = u32::try_from(day).map_err(|_| ResourcesError::Validation)?;
        Self::from_parts(year, month, day)
    }

    fn from_parts(year: u32, month: u32, day: u32) -> Result<Self, ResourcesError> {
        let year = u16::try_from(year).map_err(|_| ResourcesError::Validation)?;
        let month = u8::try_from(month).map_err(|_| ResourcesError::Validation)?;
        let day = u8::try_from(day).map_err(|_| ResourcesError::Validation)?;
        if year > MAX_YEAR || !(1..=12).contains(&month) {
            return Err(ResourcesError::Validation);
        }
        if day == 0 || day > days_in_month(year, month) {
            return Err(ResourcesError::Validation);
        }
        Ok(Self { year, month, day })
    }

    pub const fn year(self) -> u16 {
        self.year
    }

    pub const fn month(self) -> u8 {
        self.month
    }

    pub const fn day(self) -> u8 {
        self.day
    }

    /// Dias desde 1970-01-01 (algoritmo `days_from_civil` de Howard Hinnant).
    pub fn days_since_unix_epoch(self) -> i64 {
        let month = i64::from(self.month);
        let year = i64::from(self.year) - i64::from(month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year - era * 400;
        let shifted_month = if month > 2 { month - 3 } else { month + 9 };
        let day_of_year = (153 * shifted_month + 2) / 5 + i64::from(self.day) - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146_097 + day_of_era - 719_468
    }
}

/// Período de relatório: datas civis com início ≤ fim e no máximo 366 dias (inclusive).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReportPeriod {
    from: CivilDate,
    to: CivilDate,
}

/// Máximo de dias de um período de relatório.
pub const MAX_REPORT_DAYS: i64 = 366;

impl ReportPeriod {
    pub fn new(from: CivilDate, to: CivilDate) -> Result<Self, ResourcesError> {
        let days = to.days_since_unix_epoch() - from.days_since_unix_epoch() + 1;
        if !(1..=MAX_REPORT_DAYS).contains(&days) {
            return Err(ResourcesError::Validation);
        }
        Ok(Self { from, to })
    }

    pub const fn from(self) -> CivilDate {
        self.from
    }

    pub const fn to(self) -> CivilDate {
        self.to
    }
}

impl fmt::Display for CivilDate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{:04}-{:02}-{:02}",
            self.year, self.month, self.day
        )
    }
}

fn digits(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0, |value, byte| value * 10 + u32::from(byte - b'0'))
}

const fn is_leap_year(year: u16) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

const fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

const WORK_CENTER_NAME_MAX_CHARS: usize = 100;
const WORK_CENTER_DESCRIPTION_MAX_CHARS: usize = 500;
const MACHINE_NAME_MAX_CHARS: usize = 100;
const JOB_FUNCTION_NAME_MAX_CHARS: usize = 100;
const EMPLOYEE_NAME_MAX_CHARS: usize = 200;

/// Nome sem espaços nas pontas, com 1 a `max_chars` caracteres.
fn parse_name(value: &str, max_chars: usize) -> Result<String, ResourcesError> {
    let value = value.trim();
    let length = value.chars().count();
    if length == 0 || length > max_chars {
        return Err(ResourcesError::Validation);
    }
    Ok(value.to_owned())
}

/// Campos editáveis de um centro de trabalho, já validados.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkCenterFields {
    name: String,
    code: ResourceCode,
    description: Option<String>,
}

impl WorkCenterFields {
    pub fn parse(
        name: &str,
        code: &str,
        description: Option<&str>,
    ) -> Result<Self, ResourcesError> {
        let name = parse_name(name, WORK_CENTER_NAME_MAX_CHARS)?;
        let code = ResourceCode::parse(code)?;
        let description = match description.map(str::trim) {
            None | Some("") => None,
            Some(text) if text.chars().count() > WORK_CENTER_DESCRIPTION_MAX_CHARS => {
                return Err(ResourcesError::Validation);
            }
            Some(text) => Some(text.to_owned()),
        };
        Ok(Self {
            name,
            code,
            description,
        })
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }
}

/// Setor ou etapa da fábrica onde operações acontecem.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkCenter {
    id: WorkCenterId,
    tenant_id: TenantId,
    name: String,
    code: ResourceCode,
    description: Option<String>,
    status: ResourceStatus,
}

impl WorkCenter {
    /// Novo centro de trabalho, sempre ativo.
    pub fn new(id: WorkCenterId, tenant_id: TenantId, fields: WorkCenterFields) -> Self {
        Self {
            id,
            tenant_id,
            name: fields.name,
            code: fields.code,
            description: fields.description,
            status: ResourceStatus::Active,
        }
    }

    /// Reconstitui um centro persistido.
    pub fn restore(
        id: WorkCenterId,
        tenant_id: TenantId,
        fields: WorkCenterFields,
        status: ResourceStatus,
    ) -> Self {
        Self {
            status,
            ..Self::new(id, tenant_id, fields)
        }
    }

    pub fn update(&mut self, fields: WorkCenterFields) {
        self.name = fields.name;
        self.code = fields.code;
        self.description = fields.description;
    }

    /// Muda o estado; devolve `false` quando o recurso já estava nesse estado.
    pub fn set_status(&mut self, status: ResourceStatus) -> bool {
        let changed = self.status != status;
        self.status = status;
        changed
    }

    pub fn id(&self) -> WorkCenterId {
        self.id
    }

    pub fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn code(&self) -> &ResourceCode {
        &self.code
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    pub fn status(&self) -> ResourceStatus {
        self.status
    }
}

/// Campos editáveis de uma máquina, já validados.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MachineFields {
    name: String,
    code: ResourceCode,
}

impl MachineFields {
    pub fn parse(name: &str, code: &str) -> Result<Self, ResourcesError> {
        Ok(Self {
            name: parse_name(name, MACHINE_NAME_MAX_CHARS)?,
            code: ResourceCode::parse(code)?,
        })
    }
}

/// Equipamento produtivo de um centro de trabalho.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Machine {
    id: MachineId,
    tenant_id: TenantId,
    name: String,
    code: ResourceCode,
    work_center_id: WorkCenterId,
    status: ResourceStatus,
}

impl Machine {
    /// Nova máquina, ativa, num centro ativo do mesmo tenant.
    pub fn new(
        id: MachineId,
        tenant_id: TenantId,
        fields: MachineFields,
        work_center: &WorkCenter,
    ) -> Result<Self, ResourcesError> {
        ensure_active_reference(tenant_id, work_center.tenant_id, work_center.status)?;
        Ok(Self {
            id,
            tenant_id,
            name: fields.name,
            code: fields.code,
            work_center_id: work_center.id,
            status: ResourceStatus::Active,
        })
    }

    /// Reconstitui uma máquina persistida.
    pub fn restore(
        id: MachineId,
        tenant_id: TenantId,
        fields: MachineFields,
        work_center_id: WorkCenterId,
        status: ResourceStatus,
    ) -> Self {
        Self {
            id,
            tenant_id,
            name: fields.name,
            code: fields.code,
            work_center_id,
            status,
        }
    }

    /// Substitui os campos editáveis. Trocar de centro exige centro ativo do mesmo tenant;
    /// manter o centro atual é permitido mesmo que ele esteja inativo (decisão D6).
    pub fn update(
        &mut self,
        fields: MachineFields,
        work_center: &WorkCenter,
    ) -> Result<(), ResourcesError> {
        if work_center.tenant_id != self.tenant_id {
            return Err(ResourcesError::CrossTenantReference);
        }
        if work_center.id != self.work_center_id {
            ensure_active_reference(self.tenant_id, work_center.tenant_id, work_center.status)?;
        }
        self.name = fields.name;
        self.code = fields.code;
        self.work_center_id = work_center.id;
        Ok(())
    }

    /// Muda o estado; devolve `false` quando o recurso já estava nesse estado.
    pub fn set_status(&mut self, status: ResourceStatus) -> bool {
        let changed = self.status != status;
        self.status = status;
        changed
    }

    pub fn id(&self) -> MachineId {
        self.id
    }

    pub fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn code(&self) -> &ResourceCode {
        &self.code
    }

    pub fn work_center_id(&self) -> WorkCenterId {
        self.work_center_id
    }

    pub fn status(&self) -> ResourceStatus {
        self.status
    }
}

/// Campos editáveis de uma função, já validados.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JobFunctionFields {
    name: String,
}

impl JobFunctionFields {
    pub fn parse(name: &str) -> Result<Self, ResourcesError> {
        Ok(Self {
            name: parse_name(name, JOB_FUNCTION_NAME_MAX_CHARS)?,
        })
    }
}

/// Papel produtivo de um colaborador (por exemplo costureira).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JobFunction {
    id: JobFunctionId,
    tenant_id: TenantId,
    name: String,
    status: ResourceStatus,
}

impl JobFunction {
    /// Nova função, sempre ativa.
    pub fn new(id: JobFunctionId, tenant_id: TenantId, fields: JobFunctionFields) -> Self {
        Self {
            id,
            tenant_id,
            name: fields.name,
            status: ResourceStatus::Active,
        }
    }

    /// Reconstitui uma função persistida.
    pub fn restore(
        id: JobFunctionId,
        tenant_id: TenantId,
        fields: JobFunctionFields,
        status: ResourceStatus,
    ) -> Self {
        Self {
            status,
            ..Self::new(id, tenant_id, fields)
        }
    }

    pub fn update(&mut self, fields: JobFunctionFields) {
        self.name = fields.name;
    }

    /// Muda o estado; devolve `false` quando o recurso já estava nesse estado.
    pub fn set_status(&mut self, status: ResourceStatus) -> bool {
        let changed = self.status != status;
        self.status = status;
        changed
    }

    pub fn id(&self) -> JobFunctionId {
        self.id
    }

    pub fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn status(&self) -> ResourceStatus {
        self.status
    }
}

/// Dados mínimos de um colaborador (ADR-019): nome e matrícula interna opcional. Não há CPF,
/// contato, endereço, nascimento nem remuneração.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EmployeeFields {
    name: String,
    registration_code: Option<ResourceCode>,
}

impl EmployeeFields {
    /// Matrícula vazia ou só com espaços significa ausente.
    pub fn parse(name: &str, registration_code: Option<&str>) -> Result<Self, ResourcesError> {
        let name = parse_name(name, EMPLOYEE_NAME_MAX_CHARS)?;
        let registration_code = match registration_code.map(str::trim) {
            None | Some("") => None,
            Some(code) => Some(ResourceCode::parse(code)?),
        };
        Ok(Self {
            name,
            registration_code,
        })
    }

    pub fn registration_code(&self) -> Option<&ResourceCode> {
        self.registration_code.as_ref()
    }
}

/// Pessoa que trabalha na produção, com ou sem usuário do sistema.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Employee {
    id: EmployeeId,
    tenant_id: TenantId,
    name: String,
    registration_code: Option<ResourceCode>,
    job_function_id: JobFunctionId,
    status: ResourceStatus,
}

impl Employee {
    /// Novo colaborador, ativo, numa função ativa do mesmo tenant.
    pub fn new(
        id: EmployeeId,
        tenant_id: TenantId,
        fields: EmployeeFields,
        job_function: &JobFunction,
    ) -> Result<Self, ResourcesError> {
        ensure_active_reference(tenant_id, job_function.tenant_id, job_function.status)?;
        Ok(Self {
            id,
            tenant_id,
            name: fields.name,
            registration_code: fields.registration_code,
            job_function_id: job_function.id,
            status: ResourceStatus::Active,
        })
    }

    /// Reconstitui um colaborador persistido.
    pub fn restore(
        id: EmployeeId,
        tenant_id: TenantId,
        fields: EmployeeFields,
        job_function_id: JobFunctionId,
        status: ResourceStatus,
    ) -> Self {
        Self {
            id,
            tenant_id,
            name: fields.name,
            registration_code: fields.registration_code,
            job_function_id,
            status,
        }
    }

    /// Substitui os campos editáveis. Trocar de função exige função ativa do mesmo tenant;
    /// manter a função atual é permitido mesmo que ela esteja inativa (decisão D6).
    pub fn update(
        &mut self,
        fields: EmployeeFields,
        job_function: &JobFunction,
    ) -> Result<(), ResourcesError> {
        if job_function.tenant_id != self.tenant_id {
            return Err(ResourcesError::CrossTenantReference);
        }
        if job_function.id != self.job_function_id {
            ensure_active_reference(self.tenant_id, job_function.tenant_id, job_function.status)?;
        }
        self.name = fields.name;
        self.registration_code = fields.registration_code;
        self.job_function_id = job_function.id;
        Ok(())
    }

    /// Muda o estado; devolve `false` quando o recurso já estava nesse estado.
    pub fn set_status(&mut self, status: ResourceStatus) -> bool {
        let changed = self.status != status;
        self.status = status;
        changed
    }

    pub fn id(&self) -> EmployeeId {
        self.id
    }

    pub fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn registration_code(&self) -> Option<&ResourceCode> {
        self.registration_code.as_ref()
    }

    pub fn job_function_id(&self) -> JobFunctionId {
        self.job_function_id
    }

    pub fn status(&self) -> ResourceStatus {
        self.status
    }
}

/// Uma referência nova precisa ser do mesmo tenant e estar ativa.
fn ensure_active_reference(
    tenant_id: TenantId,
    reference_tenant_id: TenantId,
    reference_status: ResourceStatus,
) -> Result<(), ResourcesError> {
    if reference_tenant_id != tenant_id {
        return Err(ResourcesError::CrossTenantReference);
    }
    if reference_status != ResourceStatus::Active {
        return Err(ResourcesError::InactiveReference);
    }
    Ok(())
}

/// Casas decimais aceitas numa taxa horária (BRL por hora).
pub const RATE_SCALE: u32 = 6;

/// Maior valor representável em `NUMERIC(15, 6)`: 9 dígitos inteiros e 6 decimais.
const MAX_RATE: Decimal = Decimal::from_parts(2_764_472_319, 232_830, 0, false, RATE_SCALE);

/// Valor exato de uma taxa em BRL por hora: não negativo, no máximo 6 casas decimais e
/// nunca arredondado.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HourlyRate(Decimal);

impl HourlyRate {
    pub fn new(value: Decimal) -> Result<Self, ResourcesError> {
        if value.scale() > RATE_SCALE {
            return Err(ResourcesError::Precision);
        }
        if value.is_sign_negative() && !value.is_zero() {
            return Err(ResourcesError::Validation);
        }
        if value > MAX_RATE {
            return Err(ResourcesError::Validation);
        }
        Ok(Self(value))
    }

    /// Aceita somente dígitos, com um ponto opcional (`^[0-9]{1,9}(\.[0-9]+)?$`); mais de
    /// 6 casas decimais é erro de precisão, nunca arredondamento.
    pub fn parse(text: &str) -> Result<Self, ResourcesError> {
        let (integer, fraction) = match text.split_once('.') {
            Some((integer, fraction)) => (integer, Some(fraction)),
            None => (text, None),
        };
        let digits =
            |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        if !digits(integer) || integer.len() > 9 || fraction.is_some_and(|part| !digits(part)) {
            return Err(ResourcesError::Validation);
        }
        if fraction.is_some_and(|part| part.len() > RATE_SCALE as usize) {
            return Err(ResourcesError::Precision);
        }
        let value: Decimal = text.parse().map_err(|_| ResourcesError::Validation)?;
        Self::new(value)
    }

    pub const fn value(self) -> Decimal {
        self.0
    }
}

/// Composição da taxa de máquina; o total é a soma exata dos componentes (ADR-019).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MachineRateComposition {
    depreciation: HourlyRate,
    energy: HourlyRate,
    maintenance: HourlyRate,
    total: HourlyRate,
}

impl MachineRateComposition {
    pub fn new(
        depreciation: HourlyRate,
        energy: HourlyRate,
        maintenance: HourlyRate,
    ) -> Result<Self, ResourcesError> {
        let total = depreciation
            .value()
            .checked_add(energy.value())
            .and_then(|partial| partial.checked_add(maintenance.value()))
            .ok_or(ResourcesError::Validation)?;
        Ok(Self {
            depreciation,
            energy,
            maintenance,
            total: HourlyRate::new(total)?,
        })
    }

    pub const fn depreciation(&self) -> HourlyRate {
        self.depreciation
    }

    pub const fn energy(&self) -> HourlyRate {
        self.energy
    }

    pub const fn maintenance(&self) -> HourlyRate {
        self.maintenance
    }

    pub const fn total(&self) -> HourlyRate {
        self.total
    }
}

/// Uma taxa do histórico de um recurso, vista apenas pela vigência.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RateEntry {
    pub id: Uuid,
    pub effective_from: CivilDate,
    pub cancelled: bool,
}

/// Regras de vigência compartilhadas pelas taxas de mão de obra e de máquina.
pub struct RateSchedule;

impl RateSchedule {
    /// R4: a nova taxa começa depois do início mais recente não cancelado e, se o recurso
    /// já tem taxa não cancelada, não antes de hoje (UTC). A primeira taxa pode ser passada.
    pub fn validate_new_rate(
        active_starts: &[CivilDate],
        effective_from: CivilDate,
        today: CivilDate,
    ) -> Result<(), ResourcesError> {
        let Some(latest) = active_starts.iter().max() else {
            return Ok(());
        };
        if effective_from <= *latest {
            return Err(ResourcesError::RateNotAfterLatest);
        }
        if effective_from < today {
            return Err(ResourcesError::RateBeforeToday);
        }
        Ok(())
    }

    /// A taxa vigente na data: a de maior início não cancelado até a data, inclusive.
    pub fn effective_on(entries: &[RateEntry], date: CivilDate) -> Option<Uuid> {
        entries
            .iter()
            .filter(|entry| !entry.cancelled && entry.effective_from <= date)
            .max_by_key(|entry| entry.effective_from)
            .map(|entry| entry.id)
    }

    /// Somente uma taxa que começa depois de hoje (UTC) pode ser cancelada.
    pub fn ensure_cancellable(
        effective_from: CivilDate,
        today: CivilDate,
    ) -> Result<(), ResourcesError> {
        if effective_from > today {
            Ok(())
        } else {
            Err(ResourcesError::RateAlreadyEffective)
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/resources.rs"]
mod tests;
