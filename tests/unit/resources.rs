use super::{
    CivilDate, Employee, EmployeeFields, EmployeeId, HourlyRate, JobFunction, JobFunctionFields,
    JobFunctionId, Machine, MachineFields, MachineId, MachineRateComposition, RateEntry,
    RateSchedule, ReportPeriod, ResourceCode, ResourceStatus, ResourcesError, WorkCenter,
    WorkCenterFields, WorkCenterId,
};
use crate::identity::TenantId;
use rust_decimal::Decimal;
use std::str::FromStr;
use uuid::Uuid;

fn date(text: &str) -> CivilDate {
    CivilDate::parse(text).unwrap_or_else(|error| panic!("{text} must be valid: {error}"))
}

#[test]
fn civil_date_accepts_valid_calendar_dates_within_range() {
    for text in ["2028-02-29", "2000-01-01", "9999-12-31", "2026-04-30"] {
        assert_eq!(date(text).to_string(), text);
    }
}

#[test]
fn civil_date_rejects_invalid_or_out_of_range_dates() {
    for text in [
        "2027-02-29",
        "2026-13-01",
        "2026-04-31",
        "1999-12-31",
        "2026-1-01",
        " 2026-01-01",
        "2026-01-01 ",
        "2026-00-10",
        "2026-01-00",
        "2026/01/01",
        "",
        "+026-01-01",
        "10000-01-01",
    ] {
        assert_eq!(
            CivilDate::parse(text),
            Err(ResourcesError::Validation),
            "{text}"
        );
    }
}

#[test]
fn civil_dates_are_ordered_chronologically() {
    assert!(date("2026-01-31") < date("2026-02-01"));
    assert!(date("2025-12-31") < date("2026-01-01"));
    assert!(date("2026-03-01") > date("2026-02-28"));
    assert_eq!(date("2026-03-01"), date("2026-03-01"));
}

#[test]
fn days_since_unix_epoch_convert_to_known_dates() {
    for (days, expected) in [
        (0, "1970-01-01"),
        (19_723, "2024-01-01"),
        (20_819, "2027-01-01"),
        (19_782, "2024-02-29"),
        (10_956, "1999-12-31"),
    ] {
        let converted = CivilDate::from_days_since_unix_epoch(days)
            .unwrap_or_else(|error| panic!("{days} must convert: {error}"));
        assert_eq!(converted.to_string(), expected, "{days}");
    }
}

#[test]
fn civil_dates_convert_back_to_days_since_unix_epoch() {
    for (days, text) in [
        (0, "2000-01-01"),
        (19_723, "2024-01-01"),
        (19_782, "2024-02-29"),
        (20_819, "2027-01-01"),
    ] {
        let date = CivilDate::parse(text).unwrap_or_else(|error| panic!("{text}: {error}"));
        let expected = if text == "2000-01-01" { 10_957 } else { days };
        assert_eq!(date.days_since_unix_epoch(), expected, "{text}");
    }
}

#[test]
fn report_periods_are_ordered_and_at_most_366_days() {
    let date = |text: &str| CivilDate::parse(text).unwrap_or_else(|error| panic!("{error}"));
    assert!(ReportPeriod::new(date("2024-01-01"), date("2024-12-31")).is_ok());
    assert!(ReportPeriod::new(date("2026-12-17"), date("2026-12-17")).is_ok());
    assert_eq!(
        ReportPeriod::new(date("2024-01-01"), date("2025-01-01")).err(),
        Some(ResourcesError::Validation),
        "367 days"
    );
    assert_eq!(
        ReportPeriod::new(date("2026-12-18"), date("2026-12-17")).err(),
        Some(ResourcesError::Validation),
        "from after to"
    );
    let period = ReportPeriod::new(date("2026-01-01"), date("2026-01-31"))
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(period.from().to_string(), "2026-01-01");
    assert_eq!(period.to().to_string(), "2026-01-31");
}

#[test]
fn resource_code_is_trimmed_and_limited_to_thirty_characters() {
    let code = ResourceCode::parse("  RETA-01 ").unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(code.as_str(), "RETA-01");
    assert!(ResourceCode::parse(&"C".repeat(30)).is_ok());
    for invalid in [
        String::new(),
        "   ".to_owned(),
        "C".repeat(31),
        "RE\u{7}TA".to_owned(),
        "RE\nTA".to_owned(),
    ] {
        assert_eq!(
            ResourceCode::parse(&invalid),
            Err(ResourcesError::Validation),
            "{invalid:?}"
        );
    }
}

#[test]
fn resource_status_keys_are_stable() {
    assert_eq!(ResourceStatus::Active.key(), "active");
    assert_eq!(ResourceStatus::Inactive.key(), "inactive");
    assert_eq!(
        ResourceStatus::from_key("inactive"),
        Some(ResourceStatus::Inactive)
    );
    assert_eq!(ResourceStatus::from_key("archived"), None);
}

fn tenant() -> TenantId {
    TenantId(Uuid::from_u128(1))
}

fn work_center_fields(name: &str, code: &str, description: Option<&str>) -> WorkCenterFields {
    WorkCenterFields::parse(name, code, description)
        .unwrap_or_else(|error| panic!("work center fields must be valid: {error}"))
}

fn work_center(code: &str) -> WorkCenter {
    WorkCenter::new(
        WorkCenterId(Uuid::new_v4()),
        tenant(),
        work_center_fields("Costura", code, None),
    )
}

fn machine_fields(name: &str, code: &str) -> MachineFields {
    MachineFields::parse(name, code)
        .unwrap_or_else(|error| panic!("machine fields must be valid: {error}"))
}

#[test]
fn work_center_fields_are_trimmed_and_validated() {
    let fields = work_center_fields("  Costura ", " COST ", Some("  Linha principal  "));
    let center = WorkCenter::new(WorkCenterId(Uuid::new_v4()), tenant(), fields);
    assert_eq!(center.name(), "Costura");
    assert_eq!(center.code().as_str(), "COST");
    assert_eq!(center.description(), Some("Linha principal"));
    assert_eq!(center.status(), ResourceStatus::Active);
    assert_eq!(center.tenant_id(), tenant());

    let blank_description = work_center_fields("Costura", "COST", Some("   "));
    assert_eq!(blank_description.description(), None);
    assert!(WorkCenterFields::parse(&"N".repeat(100), "C", Some(&"d".repeat(500))).is_ok());

    for (name, code, description) in [
        ("", "COST", None),
        ("   ", "COST", None),
        (&*"N".repeat(101), "COST", None),
        ("Costura", "", None),
        ("Costura", &*"C".repeat(31), None),
        ("Costura", "COST", Some(&*"d".repeat(501))),
    ] {
        assert_eq!(
            WorkCenterFields::parse(name, code, description).err(),
            Some(ResourcesError::Validation),
            "{name:?} {code:?}"
        );
    }
}

#[test]
fn work_center_update_and_status_transitions_are_idempotent() {
    let mut center = work_center("COST");
    center.update(work_center_fields("Corte", "CORT", Some("Mesa")));
    assert_eq!(center.name(), "Corte");
    assert_eq!(center.code().as_str(), "CORT");
    assert_eq!(center.description(), Some("Mesa"));
    assert!(center.set_status(ResourceStatus::Inactive));
    assert!(!center.set_status(ResourceStatus::Inactive));
    assert_eq!(center.status(), ResourceStatus::Inactive);
    assert!(center.set_status(ResourceStatus::Active));
    assert!(!center.set_status(ResourceStatus::Active));
}

#[test]
fn machine_requires_valid_fields_and_an_active_work_center_of_the_same_tenant() {
    let center = work_center("COST");
    let machine = Machine::new(
        MachineId(Uuid::new_v4()),
        tenant(),
        machine_fields(" Reta industrial 01 ", " RETA-01 "),
        &center,
    )
    .unwrap_or_else(|error| panic!("machine must be valid: {error}"));
    assert_eq!(machine.name(), "Reta industrial 01");
    assert_eq!(machine.code().as_str(), "RETA-01");
    assert_eq!(machine.work_center_id(), center.id());
    assert_eq!(machine.status(), ResourceStatus::Active);

    for (name, code) in [
        ("", "RETA-01"),
        (&*"N".repeat(101), "RETA-01"),
        ("Reta", ""),
        ("Reta", "RE\tTA"),
    ] {
        assert_eq!(
            MachineFields::parse(name, code).err(),
            Some(ResourcesError::Validation),
            "{name:?} {code:?}"
        );
    }

    let mut inactive_center = work_center("CORT");
    inactive_center.set_status(ResourceStatus::Inactive);
    assert_eq!(
        Machine::new(
            MachineId(Uuid::new_v4()),
            tenant(),
            machine_fields("Reta", "RETA-02"),
            &inactive_center,
        )
        .err(),
        Some(ResourcesError::InactiveReference)
    );

    let foreign_center = WorkCenter::new(
        WorkCenterId(Uuid::new_v4()),
        TenantId(Uuid::from_u128(2)),
        work_center_fields("Costura", "COST", None),
    );
    assert_eq!(
        Machine::new(
            MachineId(Uuid::new_v4()),
            tenant(),
            machine_fields("Reta", "RETA-03"),
            &foreign_center,
        )
        .err(),
        Some(ResourcesError::CrossTenantReference)
    );
}

#[test]
fn machine_changes_work_center_only_to_an_active_one_and_keeps_an_inactive_current_one() {
    let mut current = work_center("COST");
    let mut machine = Machine::new(
        MachineId(Uuid::new_v4()),
        tenant(),
        machine_fields("Reta", "RETA-01"),
        &current,
    )
    .unwrap_or_else(|error| panic!("machine must be valid: {error}"));

    current.set_status(ResourceStatus::Inactive);
    machine
        .update(machine_fields("Reta 01", "RETA-01"), &current)
        .unwrap_or_else(|error| panic!("keeping the inactive current center is allowed: {error}"));
    assert_eq!(machine.name(), "Reta 01");

    let mut inactive_target = work_center("CORT");
    inactive_target.set_status(ResourceStatus::Inactive);
    assert_eq!(
        machine.update(machine_fields("Reta 01", "RETA-01"), &inactive_target),
        Err(ResourcesError::InactiveReference)
    );
    assert_eq!(machine.work_center_id(), current.id());

    let foreign_target = WorkCenter::new(
        WorkCenterId(Uuid::new_v4()),
        TenantId(Uuid::from_u128(2)),
        work_center_fields("Acabamento", "ACAB", None),
    );
    assert_eq!(
        machine.update(machine_fields("Reta 01", "RETA-01"), &foreign_target),
        Err(ResourcesError::CrossTenantReference)
    );

    let active_target = work_center("ACAB");
    machine
        .update(machine_fields("Reta 01", "RETA-01"), &active_target)
        .unwrap_or_else(|error| panic!("moving to an active center is allowed: {error}"));
    assert_eq!(machine.work_center_id(), active_target.id());

    assert!(machine.set_status(ResourceStatus::Inactive));
    assert!(!machine.set_status(ResourceStatus::Inactive));
}

fn job_function(tenant_id: TenantId, name: &str) -> JobFunction {
    JobFunction::new(
        JobFunctionId(Uuid::new_v4()),
        tenant_id,
        JobFunctionFields::parse(name).unwrap_or_else(|error| panic!("{error}")),
    )
}

fn employee_fields(name: &str, registration_code: Option<&str>) -> EmployeeFields {
    EmployeeFields::parse(name, registration_code)
        .unwrap_or_else(|error| panic!("employee fields must be valid: {error}"))
}

#[test]
fn job_function_name_is_trimmed_and_limited() {
    let function = job_function(tenant(), "  Costureira ");
    assert_eq!(function.name(), "Costureira");
    assert_eq!(function.status(), ResourceStatus::Active);
    assert!(JobFunctionFields::parse(&"N".repeat(100)).is_ok());
    for invalid in [String::new(), "  ".to_owned(), "N".repeat(101)] {
        assert_eq!(
            JobFunctionFields::parse(&invalid).err(),
            Some(ResourcesError::Validation),
            "{invalid:?}"
        );
    }
    let mut function = function;
    function.update(JobFunctionFields::parse("Cortador").unwrap_or_else(|error| panic!("{error}")));
    assert_eq!(function.name(), "Cortador");
    assert!(function.set_status(ResourceStatus::Inactive));
    assert!(!function.set_status(ResourceStatus::Inactive));
}

#[test]
fn employee_keeps_only_name_function_and_optional_registration_code() {
    let function = job_function(tenant(), "Costureira");
    let employee = Employee::new(
        EmployeeId(Uuid::new_v4()),
        tenant(),
        employee_fields(" Ana Souza ", Some(" M-001 ")),
        &function,
    )
    .unwrap_or_else(|error| panic!("employee must be valid: {error}"));
    assert_eq!(employee.name(), "Ana Souza");
    assert_eq!(
        employee.registration_code().map(ResourceCode::as_str),
        Some("M-001")
    );
    assert_eq!(employee.job_function_id(), function.id());
    assert_eq!(employee.status(), ResourceStatus::Active);

    assert_eq!(
        employee_fields("Bia", Some("   ")).registration_code(),
        None
    );
    assert_eq!(employee_fields("Bia", None).registration_code(), None);
    assert!(EmployeeFields::parse(&"N".repeat(200), None).is_ok());
    for (name, registration_code) in [
        ("", None),
        (&*"N".repeat(201), None),
        ("Bia", Some(&*"M".repeat(31))),
        ("Bia", Some("M\u{1}01")),
    ] {
        assert_eq!(
            EmployeeFields::parse(name, registration_code).err(),
            Some(ResourcesError::Validation),
            "{name:?} {registration_code:?}"
        );
    }
}

#[test]
fn employee_requires_an_active_job_function_of_the_same_tenant() {
    let mut inactive = job_function(tenant(), "Costureira");
    inactive.set_status(ResourceStatus::Inactive);
    assert_eq!(
        Employee::new(
            EmployeeId(Uuid::new_v4()),
            tenant(),
            employee_fields("Ana", None),
            &inactive,
        )
        .err(),
        Some(ResourcesError::InactiveReference)
    );
    let foreign = job_function(TenantId(Uuid::from_u128(2)), "Costureira");
    assert_eq!(
        Employee::new(
            EmployeeId(Uuid::new_v4()),
            tenant(),
            employee_fields("Ana", None),
            &foreign,
        )
        .err(),
        Some(ResourcesError::CrossTenantReference)
    );
}

#[test]
fn employee_changes_job_function_only_to_an_active_one_and_keeps_an_inactive_current_one() {
    let mut current = job_function(tenant(), "Costureira");
    let mut employee = Employee::new(
        EmployeeId(Uuid::new_v4()),
        tenant(),
        employee_fields("Ana", Some("M-001")),
        &current,
    )
    .unwrap_or_else(|error| panic!("employee must be valid: {error}"));
    current.set_status(ResourceStatus::Inactive);
    employee
        .update(employee_fields("Ana Souza", None), &current)
        .unwrap_or_else(|error| {
            panic!("keeping the inactive current function is allowed: {error}")
        });
    assert_eq!(employee.name(), "Ana Souza");
    assert_eq!(employee.registration_code(), None);

    let mut inactive_target = job_function(tenant(), "Cortador");
    inactive_target.set_status(ResourceStatus::Inactive);
    assert_eq!(
        employee.update(employee_fields("Ana Souza", None), &inactive_target),
        Err(ResourcesError::InactiveReference)
    );
    assert_eq!(employee.job_function_id(), current.id());
    let foreign_target = job_function(TenantId(Uuid::from_u128(2)), "Cortador");
    assert_eq!(
        employee.update(employee_fields("Ana Souza", None), &foreign_target),
        Err(ResourcesError::CrossTenantReference)
    );
    let active_target = job_function(tenant(), "Arremate");
    employee
        .update(employee_fields("Ana Souza", Some("M-002")), &active_target)
        .unwrap_or_else(|error| panic!("moving to an active function is allowed: {error}"));
    assert_eq!(employee.job_function_id(), active_target.id());
    assert!(employee.set_status(ResourceStatus::Inactive));
    assert!(!employee.set_status(ResourceStatus::Inactive));
}

fn rate(text: &str) -> HourlyRate {
    HourlyRate::parse(text).unwrap_or_else(|error| panic!("{text} must be a valid rate: {error}"))
}

fn decimal(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap_or_else(|error| panic!("{text}: {error}"))
}

#[test]
fn hourly_rate_is_exact_non_negative_and_limited_to_six_decimals() {
    assert_eq!(rate("0").value(), Decimal::ZERO);
    assert_eq!(
        rate("999999999.999999").value(),
        decimal("999999999.999999")
    );
    assert_eq!(rate("18.50").value(), decimal("18.5"));
    assert_eq!(
        HourlyRate::new(decimal("-0.01")).err(),
        Some(ResourcesError::Validation)
    );
    assert_eq!(
        HourlyRate::parse("1.0000001").err(),
        Some(ResourcesError::Precision)
    );
    assert_eq!(
        HourlyRate::new(decimal("12.0000000")).err(),
        Some(ResourcesError::Precision)
    );
    for invalid in ["1000000000", "-1", "", "abc", "1e3", " 1", "1,5", "+1"] {
        assert!(
            matches!(
                HourlyRate::parse(invalid),
                Err(ResourcesError::Validation | ResourcesError::Precision)
            ),
            "{invalid:?}"
        );
    }
}

#[test]
fn machine_rate_total_is_the_exact_sum_of_its_components() {
    let composition = MachineRateComposition::new(rate("5"), rate("4"), rate("3"))
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(composition.total().value(), decimal("12"));
    assert_eq!(composition.depreciation().value(), decimal("5"));
    assert_eq!(composition.energy().value(), decimal("4"));
    assert_eq!(composition.maintenance().value(), decimal("3"));
    let fractional = MachineRateComposition::new(rate("0.000001"), rate("0.1"), rate("0"))
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(fractional.total().value(), decimal("0.100001"));
    assert_eq!(
        MachineRateComposition::new(rate("999999999.999999"), rate("1"), rate("0")).err(),
        Some(ResourcesError::Validation)
    );
}

#[test]
fn new_rates_must_start_after_the_latest_and_adjustments_not_before_today() {
    let today = date("2026-12-16");
    assert_eq!(
        RateSchedule::validate_new_rate(&[], date("2026-01-01"), today),
        Ok(())
    );
    let existing = [date("2026-01-01"), date("2027-03-01")];
    assert_eq!(
        RateSchedule::validate_new_rate(&existing, date("2027-03-01"), today),
        Err(ResourcesError::RateNotAfterLatest)
    );
    assert_eq!(
        RateSchedule::validate_new_rate(&existing, date("2027-02-01"), today),
        Err(ResourcesError::RateNotAfterLatest)
    );
    assert_eq!(
        RateSchedule::validate_new_rate(&existing, date("2027-03-02"), today),
        Ok(())
    );
    let past = [date("2026-01-01")];
    assert_eq!(
        RateSchedule::validate_new_rate(&past, date("2026-12-15"), today),
        Err(ResourcesError::RateBeforeToday)
    );
    assert_eq!(RateSchedule::validate_new_rate(&past, today, today), Ok(()));
    assert_eq!(
        RateSchedule::validate_new_rate(&past, date("2027-01-10"), today),
        Ok(())
    );
}

#[test]
fn effective_rate_is_the_latest_non_cancelled_start_on_or_before_the_date() {
    let january = Uuid::new_v4();
    let march = Uuid::new_v4();
    let cancelled = Uuid::new_v4();
    let entries = [
        RateEntry {
            id: january,
            effective_from: date("2027-01-01"),
            cancelled: false,
        },
        RateEntry {
            id: march,
            effective_from: date("2027-03-01"),
            cancelled: false,
        },
        RateEntry {
            id: cancelled,
            effective_from: date("2027-02-20"),
            cancelled: true,
        },
    ];
    for (day, expected) in [
        ("2026-12-31", None),
        ("2027-01-01", Some(january)),
        ("2027-02-15", Some(january)),
        ("2027-02-28", Some(january)),
        ("2027-03-01", Some(march)),
        ("2027-03-10", Some(march)),
    ] {
        assert_eq!(
            RateSchedule::effective_on(&entries, date(day)),
            expected,
            "{day}"
        );
    }
}

#[test]
fn only_rates_starting_after_today_can_be_cancelled() {
    let today = date("2026-12-16");
    assert_eq!(
        RateSchedule::ensure_cancellable(date("2026-12-17"), today),
        Ok(())
    );
    assert_eq!(
        RateSchedule::ensure_cancellable(today, today),
        Err(ResourcesError::RateAlreadyEffective)
    );
    assert_eq!(
        RateSchedule::ensure_cancellable(date("2026-01-01"), today),
        Err(ResourcesError::RateAlreadyEffective)
    );
}
