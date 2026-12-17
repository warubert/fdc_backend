use super::{
    ActualCostSource, ConflictKind, CostReportQuery, CostingApplicationError, CostingOperation,
    CostingRepository, CostingRepositoryError, CostingService, NewOverheadRate, NewStandardCost,
    OrderCostReportRow, OverheadRateRecord, PriceRecord, ProductCostSources, ReportPage,
    StandardCostRecord, StandardCostSummaryRecord, VariantCostReportRow, VariantCostSource,
    required_permissions,
};
use crate::{
    catalog::{ProductId, VariantId, VariantStatus},
    costing::{
        CivilDate, CostEstimate, CostingError, EstimateInputs, EstimateStatus, ItemInput, ItemKind,
        OverheadHourlyRate, OverheadRateEntry, OverheadRateId, OverheadSchedule, RateInput,
        SpecificationInput, StandardCost, StandardCostId,
        actual::{
            ActualCostResult, LaborFact, OrderCostFacts, OrderStage, OverheadRateOnDate,
            RateSnapshot, StandardUnitCost,
        },
    },
    engineering::SpecificationVersionId,
    identity::{
        Membership, Permission, Role, SessionId, Tenant, TenantId, User, UserId,
        application::{
            AuditEventFilter, AuditEventSummary, AuthenticatedSession, IdentityRepository,
            IdentityService, IdentitySnapshot, RepositoryError, TenantMembership, UserRecord,
        },
    },
    materials::{MaterialId, UnitOfMeasure},
    pricing::Currency,
    resources::application::Clock,
    resources::{EmployeeId, ReportPeriod, WorkCenterId},
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{
    collections::HashMap,
    str::FromStr,
    sync::{Arc, Mutex, MutexGuard},
};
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

/// Período, variante, limite e deslocamento de um pedido de relatório.
type ReportRequest = (ReportPeriod, Option<VariantId>, u32, u32);

/// Repositório em memória com o escopo por tenant, a idempotência e a auditoria que o
/// PostgreSQL garante.
#[derive(Default)]
struct FakeCosting {
    overhead_rates: Mutex<Vec<(TenantId, Uuid, OverheadRateRecord)>>,
    /// Quantas vezes o repositório foi chamado (validação acontece antes).
    calls: Mutex<usize>,
    /// Data que o fake recebeu como "hoje" ou como data de referência na última chamada.
    received_date: Mutex<Option<CivilDate>>,
    /// Erro a devolver na próxima chamada, para testar o mapeamento.
    fail_with: Mutex<Option<CostingRepositoryError>>,
    audit: Mutex<Vec<(String, Uuid)>>,
    /// Fontes da estimativa por variante (o fake troca a data pela recebida).
    variant_sources: Mutex<Vec<(TenantId, VariantCostSource)>>,
    /// Padrões fixados: tenant, chave de idempotência e registro.
    standard_costs: Mutex<Vec<(TenantId, Uuid, StandardCostRecord)>>,
    /// Limite de variantes pedido na última leitura do resumo.
    summary_limit: Mutex<Option<usize>>,
    /// Fontes do custo real por ordem.
    actual_costs: Mutex<Vec<(TenantId, Uuid, ActualCostSource)>>,
    /// Período, variante, limite e deslocamento recebidos no último relatório.
    report_request: Mutex<Option<ReportRequest>>,
    /// Linhas do relatório por variante a devolver.
    variant_rows: Mutex<Vec<VariantCostReportRow>>,
}

impl FakeCosting {
    fn begin(&self, date: Option<CivilDate>) -> Result<(), CostingRepositoryError> {
        *lock(&self.calls) += 1;
        if date.is_some() {
            *lock(&self.received_date) = date;
        }
        match lock(&self.fail_with).take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn calls(&self) -> usize {
        *lock(&self.calls)
    }

    fn audit_actions(&self) -> Vec<String> {
        lock(&self.audit)
            .iter()
            .map(|(action, _)| action.clone())
            .collect()
    }

    fn entries(&self, tenant_id: TenantId) -> Vec<OverheadRateEntry> {
        lock(&self.overhead_rates)
            .iter()
            .filter(|(tenant, _, _)| *tenant == tenant_id)
            .map(|(_, _, record)| OverheadRateEntry {
                id: record.id,
                effective_from: record.effective_from,
                cancelled: record.cancelled_at.is_some(),
            })
            .collect()
    }
}

#[async_trait]
impl CostingRepository for FakeCosting {
    async fn list_overhead_rates(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<OverheadRateRecord>, CostingRepositoryError> {
        self.begin(None)?;
        let mut records: Vec<OverheadRateRecord> = lock(&self.overhead_rates)
            .iter()
            .filter(|(tenant, _, _)| *tenant == tenant_id)
            .map(|(_, _, record)| record.clone())
            .collect();
        records.sort_by_key(|record| record.effective_from);
        Ok(records
            .into_iter()
            .skip(offset as usize)
            .take(limit as usize)
            .collect())
    }

    async fn effective_overhead_rate(
        &self,
        tenant_id: TenantId,
        date: CivilDate,
    ) -> Result<Option<OverheadRateRecord>, CostingRepositoryError> {
        self.begin(Some(date))?;
        let effective = OverheadSchedule::effective_on(&self.entries(tenant_id), date);
        Ok(lock(&self.overhead_rates)
            .iter()
            .find(|(tenant, _, record)| *tenant == tenant_id && Some(record.id) == effective)
            .map(|(_, _, record)| record.clone()))
    }

    async fn append_overhead_rate(
        &self,
        tenant_id: TenantId,
        rate: &NewOverheadRate,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<OverheadRateRecord, CostingRepositoryError> {
        self.begin(Some(today))?;
        let original = lock(&self.overhead_rates)
            .iter()
            .find(|(tenant, key, _)| *tenant == tenant_id && *key == rate.idempotency_key)
            .map(|(_, _, record)| record.clone());
        if let Some(original) = original {
            return if rate.matches(&original) {
                Ok(original)
            } else {
                Err(CostingRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                ))
            };
        }
        let starts: Vec<CivilDate> = self
            .entries(tenant_id)
            .iter()
            .filter(|entry| !entry.cancelled)
            .map(|entry| entry.effective_from)
            .collect();
        OverheadSchedule::validate_new_rate(&starts, rate.effective_from, today)
            .map_err(CostingRepositoryError::Domain)?;
        let record = OverheadRateRecord {
            id: rate.id,
            hourly_rate: rate.hourly_rate,
            effective_from: rate.effective_from,
            created_by_user_id: actor_user_id,
            created_at: TIMESTAMP.to_owned(),
            cancelled_by_user_id: None,
            cancelled_at: None,
        };
        lock(&self.overhead_rates).push((tenant_id, rate.idempotency_key, record.clone()));
        lock(&self.audit).push(("costing.overhead_rate.created".to_owned(), rate.id.0));
        Ok(record)
    }

    async fn cancel_overhead_rate(
        &self,
        tenant_id: TenantId,
        rate_id: OverheadRateId,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<OverheadRateRecord, CostingRepositoryError> {
        self.begin(Some(today))?;
        let mut rates = lock(&self.overhead_rates);
        let (_, _, record) = rates
            .iter_mut()
            .find(|(tenant, _, record)| *tenant == tenant_id && record.id == rate_id)
            .ok_or(CostingRepositoryError::NotFound)?;
        if record.cancelled_at.is_some() {
            return Ok(record.clone());
        }
        OverheadSchedule::ensure_cancellable(record.effective_from, today)
            .map_err(CostingRepositoryError::Domain)?;
        record.cancelled_at = Some(TIMESTAMP.to_owned());
        record.cancelled_by_user_id = Some(actor_user_id);
        lock(&self.audit).push(("costing.overhead_rate.cancelled".to_owned(), rate_id.0));
        Ok(record.clone())
    }

    async fn variant_cost_source(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        date: CivilDate,
    ) -> Result<VariantCostSource, CostingRepositoryError> {
        self.begin(Some(date))?;
        let mut source = lock(&self.variant_sources)
            .iter()
            .find(|(tenant, source)| *tenant == tenant_id && source.variant_id == variant_id)
            .map(|(_, source)| source.clone())
            .ok_or(CostingRepositoryError::NotFound)?;
        source.inputs.reference_date = date;
        Ok(source)
    }

    async fn fix_standard_cost(
        &self,
        tenant_id: TenantId,
        request: &NewStandardCost,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<StandardCostRecord, CostingRepositoryError> {
        self.begin(Some(today))?;
        let source = lock(&self.variant_sources)
            .iter()
            .find(|(tenant, source)| {
                *tenant == tenant_id && source.variant_id == request.variant_id
            })
            .map(|(_, source)| source.clone())
            .ok_or(CostingRepositoryError::NotFound)?;
        let original = lock(&self.standard_costs)
            .iter()
            .find(|(tenant, key, _)| *tenant == tenant_id && *key == request.idempotency_key)
            .map(|(_, _, record)| record.clone());
        if let Some(original) = original {
            return if original.summary.variant_id == request.variant_id {
                Ok(original)
            } else {
                Err(CostingRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                ))
            };
        }
        if source.status == VariantStatus::Archived {
            return Err(CostingRepositoryError::Conflict(
                ConflictKind::ArchivedVariant,
            ));
        }
        let mut inputs = source.inputs;
        inputs.reference_date = today;
        let estimate = CostEstimate::calculate(inputs).map_err(CostingRepositoryError::Domain)?;
        let standard = StandardCost::fix_from(estimate).map_err(CostingRepositoryError::Domain)?;
        let mut standards = lock(&self.standard_costs);
        for (tenant, _, record) in standards.iter_mut() {
            if *tenant == tenant_id && record.summary.variant_id == request.variant_id {
                record.summary.is_current = false;
            }
        }
        let record = StandardCostRecord {
            summary: StandardCostSummaryRecord {
                id: request.id,
                variant_id: request.variant_id,
                specification_version_id: standard.composition.version_id,
                specification_version_number: standard.composition.version_number,
                specification_version_is_current: true,
                is_current: true,
                reference_date: standard.reference_date,
                total_cost: standard.totals.total,
                created_by_user_id: actor_user_id,
                created_at: TIMESTAMP.to_owned(),
            },
            standard,
        };
        standards.push((tenant_id, request.idempotency_key, record.clone()));
        lock(&self.audit).push(("costing.standard_cost.fixed".to_owned(), request.id.0));
        Ok(record)
    }

    async fn list_standard_costs(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<StandardCostSummaryRecord>, CostingRepositoryError> {
        self.begin(None)?;
        if !lock(&self.variant_sources)
            .iter()
            .any(|(tenant, source)| *tenant == tenant_id && source.variant_id == variant_id)
        {
            return Err(CostingRepositoryError::NotFound);
        }
        Ok(lock(&self.standard_costs)
            .iter()
            .rev()
            .filter(|(tenant, _, record)| {
                *tenant == tenant_id && record.summary.variant_id == variant_id
            })
            .map(|(_, _, record)| record.summary.clone())
            .skip(offset as usize)
            .take(limit as usize)
            .collect())
    }

    async fn get_standard_cost(
        &self,
        tenant_id: TenantId,
        standard_cost_id: StandardCostId,
    ) -> Result<StandardCostRecord, CostingRepositoryError> {
        self.begin(None)?;
        lock(&self.standard_costs)
            .iter()
            .find(|(tenant, _, record)| {
                *tenant == tenant_id && record.summary.id == standard_cost_id
            })
            .map(|(_, _, record)| record.clone())
            .ok_or(CostingRepositoryError::NotFound)
    }

    async fn product_cost_sources(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        date: CivilDate,
        limit: usize,
    ) -> Result<ProductCostSources, CostingRepositoryError> {
        self.begin(Some(date))?;
        *lock(&self.summary_limit) = Some(limit);
        let variants: Vec<VariantCostSource> = lock(&self.variant_sources)
            .iter()
            .filter(|(tenant, source)| *tenant == tenant_id && source.product_id == product_id)
            .map(|(_, source)| {
                let mut source = source.clone();
                source.inputs.reference_date = date;
                source
            })
            .collect();
        if variants.is_empty() {
            return Err(CostingRepositoryError::NotFound);
        }
        let truncated = variants.len() > limit;
        Ok(ProductCostSources {
            variants: variants.into_iter().take(limit).collect(),
            truncated,
        })
    }

    async fn actual_cost_source(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
    ) -> Result<ActualCostSource, CostingRepositoryError> {
        self.begin(None)?;
        lock(&self.actual_costs)
            .iter()
            .find(|(tenant, order, _)| *tenant == tenant_id && *order == order_id)
            .map(|(_, _, source)| source.clone())
            .ok_or(CostingRepositoryError::NotFound)
    }

    async fn order_cost_report(
        &self,
        _tenant_id: TenantId,
        period: ReportPeriod,
        variant_id: Option<VariantId>,
        limit: u32,
        offset: u32,
    ) -> Result<ReportPage<OrderCostReportRow>, CostingRepositoryError> {
        self.begin(None)?;
        *lock(&self.report_request) = Some((period, variant_id, limit, offset));
        Ok(ReportPage {
            items: Vec::new(),
            total: 0,
        })
    }

    async fn variant_cost_report(
        &self,
        _tenant_id: TenantId,
        period: ReportPeriod,
        limit: u32,
        offset: u32,
    ) -> Result<ReportPage<VariantCostReportRow>, CostingRepositoryError> {
        self.begin(None)?;
        *lock(&self.report_request) = Some((period, None, limit, offset));
        let items = lock(&self.variant_rows).clone();
        Ok(ReportPage {
            total: items.len() as u64,
            items,
        })
    }
}

struct Context {
    service: CostingService,
    actor: AuthenticatedSession,
    repository: Arc<FakeCosting>,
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
                    email: "costing@example.test".to_owned(),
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
    let repository = Arc::new(FakeCosting::default());
    let service = CostingService::new(identity, repository.clone(), Arc::new(FixedClock(today())));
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

fn ok<T, E: std::fmt::Debug>(result: Result<T, E>, context: &str) -> T {
    result.unwrap_or_else(|error| panic!("{context}: {error:?}"))
}

// --- Permissões ---

#[test]
fn reads_require_costing_read_and_writes_require_read_and_manage() {
    assert_eq!(
        required_permissions(CostingOperation::Read),
        &[Permission::CostingRead]
    );
    assert_eq!(
        required_permissions(CostingOperation::Manage),
        &[Permission::CostingRead, Permission::CostingManage]
    );
}

// --- Taxa de overhead (T015) ---

#[tokio::test]
async fn managers_add_and_cancel_overhead_rates_with_audit() {
    for role in [Role::Owner, Role::Administrator, Role::ProductionManager] {
        let context = context(role);
        let created = ok(
            context
                .service
                .add_overhead_rate(&context.actor, Some(Uuid::new_v4()), "12", "2026-12-20")
                .await,
            "add overhead rate",
        );
        assert_eq!(created.hourly_rate.value().to_string(), "12");
        assert_eq!(created.effective_from, date("2026-12-20"));
        assert_eq!(created.created_by_user_id, context.actor.user_id);
        let cancelled = ok(
            context
                .service
                .cancel_overhead_rate(&context.actor, created.id)
                .await,
            "cancel overhead rate",
        );
        assert!(cancelled.cancelled_at.is_some());
        assert_eq!(cancelled.cancelled_by_user_id, Some(context.actor.user_id));
        assert_eq!(
            context.repository.audit_actions(),
            [
                "costing.overhead_rate.created",
                "costing.overhead_rate.cancelled"
            ]
        );
    }
}

#[tokio::test]
async fn overhead_writes_are_forbidden_without_costing_manage() {
    for role in [
        Role::Auditor,
        Role::InventoryManager,
        Role::ProcurementManager,
        Role::CatalogManager,
        Role::MaterialsManager,
        Role::CustomerManager,
    ] {
        let context = context(role);
        assert_eq!(
            context
                .service
                .add_overhead_rate(&context.actor, Some(Uuid::new_v4()), "12", "2026-12-20")
                .await,
            Err(CostingApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(
            context
                .service
                .cancel_overhead_rate(&context.actor, OverheadRateId(Uuid::new_v4()))
                .await,
            Err(CostingApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(context.repository.calls(), 0, "{role:?}");
    }
}

#[tokio::test]
async fn overhead_reads_require_costing_read() {
    for role in [
        Role::Owner,
        Role::Administrator,
        Role::ProductionManager,
        Role::Auditor,
    ] {
        let context = context(role);
        assert!(
            context
                .service
                .list_overhead_rates(&context.actor, 25, 0)
                .await
                .is_ok(),
            "{role:?}"
        );
        assert!(
            context
                .service
                .effective_overhead_rate(&context.actor, None)
                .await
                .is_ok(),
            "{role:?}"
        );
    }
    for role in [
        Role::InventoryManager,
        Role::ProcurementManager,
        Role::CatalogManager,
        Role::MaterialsManager,
        Role::CustomerManager,
    ] {
        let context = context(role);
        assert_eq!(
            context
                .service
                .list_overhead_rates(&context.actor, 25, 0)
                .await,
            Err(CostingApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(
            context
                .service
                .effective_overhead_rate(&context.actor, None)
                .await,
            Err(CostingApplicationError::Forbidden),
            "{role:?}"
        );
    }
}

#[tokio::test]
async fn today_comes_from_the_clock() {
    let context = context(Role::ProductionManager);
    ok(
        context
            .service
            .add_overhead_rate(&context.actor, Some(Uuid::new_v4()), "12", "2026-01-01")
            .await,
        "first rate in the past",
    );
    assert_eq!(*lock(&context.repository.received_date), Some(today()));
    let effective = ok(
        context
            .service
            .effective_overhead_rate(&context.actor, None)
            .await,
        "effective without date",
    );
    assert_eq!(effective.date, today());
    assert!(effective.rate.is_some());
    let effective = ok(
        context
            .service
            .effective_overhead_rate(&context.actor, Some("2025-12-31"))
            .await,
        "effective before the first rate",
    );
    assert_eq!(effective.date, date("2025-12-31"));
    assert_eq!(effective.rate, None);
    assert_eq!(
        context
            .service
            .add_overhead_rate(&context.actor, Some(Uuid::new_v4()), "13", "2026-12-15")
            .await,
        Err(CostingApplicationError::Conflict(
            ConflictKind::RateBeforeToday
        ))
    );
}

#[tokio::test]
async fn invalid_overhead_input_is_rejected_before_the_repository() {
    let context = context(Role::Owner);
    for (key, rate, start) in [
        (None, "12", "2026-12-20"),
        (Some(Uuid::new_v4()), "12.0000001", "2026-12-20"),
        (Some(Uuid::new_v4()), "-1", "2026-12-20"),
        (Some(Uuid::new_v4()), "abc", "2026-12-20"),
        (Some(Uuid::new_v4()), "12", "1999-12-31"),
        (Some(Uuid::new_v4()), "12", "2026-02-30"),
        (Some(Uuid::new_v4()), "12", "20261220"),
    ] {
        assert_eq!(
            context
                .service
                .add_overhead_rate(&context.actor, key, rate, start)
                .await,
            Err(CostingApplicationError::Validation),
            "{key:?} {rate} {start}"
        );
    }
    assert_eq!(
        context
            .service
            .effective_overhead_rate(&context.actor, Some("2026-13-01"))
            .await,
        Err(CostingApplicationError::Validation)
    );
    for (limit, offset) in [(0, 0), (101, 0), (25, 10_001)] {
        assert_eq!(
            context
                .service
                .list_overhead_rates(&context.actor, limit, offset)
                .await,
            Err(CostingApplicationError::Validation),
            "{limit} {offset}"
        );
    }
    assert_eq!(context.repository.calls(), 0);
}

#[tokio::test]
async fn overhead_idempotency_and_rules_map_to_conflicts() {
    let context = context(Role::Owner);
    let key = Uuid::new_v4();
    let first = ok(
        context
            .service
            .add_overhead_rate(&context.actor, Some(key), "12", "2026-12-20")
            .await,
        "first",
    );
    let repeated = ok(
        context
            .service
            .add_overhead_rate(&context.actor, Some(key), "12.000000", "2026-12-20")
            .await,
        "repeated",
    );
    assert_eq!(repeated.id, first.id);
    assert_eq!(context.repository.audit_actions().len(), 1);
    assert_eq!(
        context
            .service
            .add_overhead_rate(&context.actor, Some(key), "13", "2026-12-20")
            .await,
        Err(CostingApplicationError::Conflict(
            ConflictKind::IdempotencyKeyReused
        ))
    );
    assert_eq!(
        context
            .service
            .add_overhead_rate(&context.actor, Some(Uuid::new_v4()), "13", "2026-12-20")
            .await,
        Err(CostingApplicationError::Conflict(
            ConflictKind::RateNotAfterLatest
        ))
    );
    let current = ok(
        context
            .service
            .add_overhead_rate(&context.actor, Some(Uuid::new_v4()), "14", "2026-12-21")
            .await,
        "second",
    );
    assert_eq!(context.repository.audit_actions().len(), 2);
    assert_eq!(
        context
            .service
            .cancel_overhead_rate(&context.actor, OverheadRateId(Uuid::new_v4()))
            .await,
        Err(CostingApplicationError::NotFound)
    );
    let past_context = self::context(Role::Owner);
    let past = ok(
        past_context
            .service
            .add_overhead_rate(&past_context.actor, Some(Uuid::new_v4()), "1", "2026-12-16")
            .await,
        "effective today",
    );
    assert_eq!(
        past_context
            .service
            .cancel_overhead_rate(&past_context.actor, past.id)
            .await,
        Err(CostingApplicationError::Conflict(
            ConflictKind::RateAlreadyEffective
        ))
    );
    assert!(current.cancelled_at.is_none());
}

#[tokio::test]
async fn repository_errors_map_to_application_errors() {
    let context = context(Role::Owner);
    for (error, expected) in [
        (
            CostingRepositoryError::NotFound,
            CostingApplicationError::NotFound,
        ),
        (
            CostingRepositoryError::Storage,
            CostingApplicationError::Storage,
        ),
        (
            CostingRepositoryError::Conflict(ConflictKind::RateNotAfterLatest),
            CostingApplicationError::Conflict(ConflictKind::RateNotAfterLatest),
        ),
        (
            CostingRepositoryError::Domain(CostingError::RateBeforeToday),
            CostingApplicationError::Conflict(ConflictKind::RateBeforeToday),
        ),
        (
            CostingRepositoryError::Domain(CostingError::Overflow),
            CostingApplicationError::Storage,
        ),
    ] {
        *lock(&context.repository.fail_with) = Some(error);
        assert_eq!(
            context
                .service
                .add_overhead_rate(&context.actor, Some(Uuid::new_v4()), "12", "2026-12-20")
                .await,
            Err(expected),
            "{error:?}"
        );
    }
}

#[tokio::test]
async fn tenant_comes_from_the_session() {
    let context = context(Role::Owner);
    let foreign = TenantId(Uuid::new_v4());
    lock(&context.repository.overhead_rates).push((
        foreign,
        Uuid::new_v4(),
        OverheadRateRecord {
            id: OverheadRateId(Uuid::new_v4()),
            hourly_rate: ok(OverheadHourlyRate::parse("9"), "rate"),
            effective_from: date("2026-01-01"),
            created_by_user_id: UserId(Uuid::new_v4()),
            created_at: TIMESTAMP.to_owned(),
            cancelled_by_user_id: None,
            cancelled_at: None,
        },
    ));
    assert_eq!(
        ok(
            context
                .service
                .list_overhead_rates(&context.actor, 25, 0)
                .await,
            "list"
        ),
        Vec::new()
    );
    let foreign_id = lock(&context.repository.overhead_rates)[0].2.id;
    assert_eq!(
        context
            .service
            .cancel_overhead_rate(&context.actor, foreign_id)
            .await,
        Err(CostingApplicationError::NotFound)
    );
    assert_ne!(context.tenant_id, foreign);
}

// --- Custo da variante (T023) ---

fn dec(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap_or_else(|error| panic!("{text} must be a decimal: {error}"))
}

/// Variante com um item de 1,25 m com 5% de perda a 20/m (26,25) e taxa de overhead 12/h sem operações;
/// preço 79,90.
fn variant_source(variant_id: VariantId) -> VariantCostSource {
    VariantCostSource {
        variant_id,
        product_id: ProductId(Uuid::new_v4()),
        sku: "CAM-M".to_owned(),
        status: VariantStatus::Active,
        inputs: EstimateInputs {
            reference_date: date("2000-01-01"),
            specification: Some(SpecificationInput {
                version_id: SpecificationVersionId(Uuid::new_v4()),
                version_number: 1,
                items: vec![ItemInput {
                    position: 1,
                    material_id: MaterialId(Uuid::new_v4()),
                    kind: ItemKind::DirectMaterial,
                    base_quantity: dec("1.25"),
                    base_unit: UnitOfMeasure::Meter,
                    planned_loss_percent: dec("5"),
                    average_unit_cost: Some(dec("20")),
                }],
                operations: Vec::new(),
            }),
            overhead_rate: Some(RateInput {
                rate_id: OverheadRateId(Uuid::new_v4()),
                hourly_rate: dec("12"),
                effective_from: date("2020-01-01"),
            }),
        },
        current_standard: None,
        price: Some(PriceRecord {
            amount: dec("79.90"),
            currency: Currency::Brl,
        }),
    }
}

fn with_variant(context: &Context) -> VariantId {
    let variant_id = VariantId(Uuid::new_v4());
    lock(&context.repository.variant_sources).push((context.tenant_id, variant_source(variant_id)));
    variant_id
}

#[tokio::test]
async fn costing_readers_get_the_variant_cost_with_margins() {
    for role in [
        Role::Owner,
        Role::Administrator,
        Role::ProductionManager,
        Role::Auditor,
    ] {
        let context = context(role);
        let variant_id = with_variant(&context);
        let view = ok(
            context
                .service
                .variant_cost(&context.actor, variant_id)
                .await,
            "variant cost",
        );
        assert_eq!(view.variant_id, variant_id, "{role:?}");
        assert_eq!(view.variant_status, VariantStatus::Active);
        assert_eq!(view.estimate.status, EstimateStatus::Complete);
        assert_eq!(view.estimate.total(), Some(dec("26.250000")));
        assert_eq!(view.price.map(|price| price.amount), Some(dec("79.90")));
        assert_eq!(view.estimated_margin.amount, Some(dec("53.65")));
        assert_eq!(view.estimated_margin.percent, Some(dec("67.15")));
        assert_eq!(view.current_standard_cost, None);
        assert_eq!(view.standard_margin.amount, None);
        assert_eq!(view.standard_margin.percent, None);
    }
}

#[tokio::test]
async fn variant_cost_is_forbidden_without_costing_read() {
    for role in [
        Role::InventoryManager,
        Role::ProcurementManager,
        Role::CatalogManager,
        Role::MaterialsManager,
        Role::CustomerManager,
    ] {
        let context = context(role);
        let variant_id = with_variant(&context);
        assert_eq!(
            context
                .service
                .variant_cost(&context.actor, variant_id)
                .await
                .err(),
            Some(CostingApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(context.repository.calls(), 0, "{role:?}");
    }
}

#[tokio::test]
async fn missing_or_foreign_variant_is_not_found() {
    let context = context(Role::ProductionManager);
    let foreign = VariantId(Uuid::new_v4());
    lock(&context.repository.variant_sources)
        .push((TenantId(Uuid::new_v4()), variant_source(foreign)));
    for variant_id in [VariantId(Uuid::new_v4()), foreign] {
        assert_eq!(
            context
                .service
                .variant_cost(&context.actor, variant_id)
                .await
                .err(),
            Some(CostingApplicationError::NotFound)
        );
    }
}

#[tokio::test]
async fn variant_cost_uses_the_clock_date() {
    let context = context(Role::Auditor);
    let variant_id = with_variant(&context);
    let view = ok(
        context
            .service
            .variant_cost(&context.actor, variant_id)
            .await,
        "variant cost",
    );
    assert_eq!(*lock(&context.repository.received_date), Some(today()));
    assert_eq!(view.estimate.reference_date, today());
}

// --- Custo padrão (T028) ---

#[tokio::test]
async fn managers_fix_the_standard_cost_with_audit() {
    for role in [Role::Owner, Role::Administrator, Role::ProductionManager] {
        let context = context(role);
        let variant_id = with_variant(&context);
        let key = Uuid::new_v4();
        let fixed = ok(
            context
                .service
                .fix_standard_cost(&context.actor, Some(key), variant_id)
                .await,
            "fix standard cost",
        );
        assert_eq!(fixed.summary.variant_id, variant_id, "{role:?}");
        assert!(fixed.summary.is_current);
        assert_eq!(fixed.summary.total_cost, dec("26.250000"));
        assert_eq!(fixed.summary.reference_date, today());
        assert_eq!(fixed.summary.created_by_user_id, context.actor.user_id);
        assert_eq!(*lock(&context.repository.received_date), Some(today()));
        let repeated = ok(
            context
                .service
                .fix_standard_cost(&context.actor, Some(key), variant_id)
                .await,
            "repeat fix",
        );
        assert_eq!(repeated, fixed);
        assert_eq!(
            context.repository.audit_actions(),
            ["costing.standard_cost.fixed"]
        );
    }
}

#[tokio::test]
async fn fixing_is_forbidden_without_costing_manage() {
    for role in [
        Role::Auditor,
        Role::InventoryManager,
        Role::ProcurementManager,
        Role::CatalogManager,
        Role::MaterialsManager,
        Role::CustomerManager,
    ] {
        let context = context(role);
        let variant_id = with_variant(&context);
        assert_eq!(
            context
                .service
                .fix_standard_cost(&context.actor, Some(Uuid::new_v4()), variant_id)
                .await
                .err(),
            Some(CostingApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(context.repository.calls(), 0, "{role:?}");
    }
}

#[tokio::test]
async fn fixing_requires_an_idempotency_key() {
    let context = context(Role::ProductionManager);
    let variant_id = with_variant(&context);
    assert_eq!(
        context
            .service
            .fix_standard_cost(&context.actor, None, variant_id)
            .await
            .err(),
        Some(CostingApplicationError::Validation)
    );
    assert_eq!(context.repository.calls(), 0);
}

#[tokio::test]
async fn fixing_refusals_map_to_refined_conflicts() {
    let context = context(Role::ProductionManager);
    let variant_id = with_variant(&context);
    for (error, expected) in [
        (
            CostingRepositoryError::Domain(CostingError::IncompleteEstimate),
            CostingApplicationError::Conflict(ConflictKind::IncompleteEstimate),
        ),
        (
            CostingRepositoryError::Domain(CostingError::NoCurrentSpecification),
            CostingApplicationError::Conflict(ConflictKind::NoCurrentSpecification),
        ),
        (
            CostingRepositoryError::Conflict(ConflictKind::ArchivedVariant),
            CostingApplicationError::Conflict(ConflictKind::ArchivedVariant),
        ),
        (
            CostingRepositoryError::Conflict(ConflictKind::IdempotencyKeyReused),
            CostingApplicationError::Conflict(ConflictKind::IdempotencyKeyReused),
        ),
        (
            CostingRepositoryError::NotFound,
            CostingApplicationError::NotFound,
        ),
        (
            CostingRepositoryError::Storage,
            CostingApplicationError::Storage,
        ),
    ] {
        *lock(&context.repository.fail_with) = Some(error);
        assert_eq!(
            context
                .service
                .fix_standard_cost(&context.actor, Some(Uuid::new_v4()), variant_id)
                .await
                .err(),
            Some(expected)
        );
    }
}

#[tokio::test]
async fn fake_refusals_follow_the_domain_rules() {
    let context = context(Role::ProductionManager);
    let incomplete = with_variant(&context);
    let archived = with_variant(&context);
    {
        let mut sources = lock(&context.repository.variant_sources);
        for (_, source) in sources.iter_mut() {
            if source.variant_id == incomplete {
                source.inputs.overhead_rate = None;
            }
            if source.variant_id == archived {
                source.status = VariantStatus::Archived;
            }
        }
    }
    assert_eq!(
        context
            .service
            .fix_standard_cost(&context.actor, Some(Uuid::new_v4()), incomplete)
            .await
            .err(),
        Some(CostingApplicationError::Conflict(
            ConflictKind::IncompleteEstimate
        ))
    );
    assert_eq!(
        context
            .service
            .fix_standard_cost(&context.actor, Some(Uuid::new_v4()), archived)
            .await
            .err(),
        Some(CostingApplicationError::Conflict(
            ConflictKind::ArchivedVariant
        ))
    );
    assert!(lock(&context.repository.standard_costs).is_empty());
}

#[tokio::test]
async fn history_and_snapshot_require_costing_read() {
    let manager = context(Role::ProductionManager);
    let variant_id = with_variant(&manager);
    let fixed = ok(
        manager
            .service
            .fix_standard_cost(&manager.actor, Some(Uuid::new_v4()), variant_id)
            .await,
        "fix",
    );
    let history = ok(
        manager
            .service
            .list_standard_costs(&manager.actor, variant_id, 25, 0)
            .await,
        "history",
    );
    assert_eq!(history, std::slice::from_ref(&fixed.summary));
    let snapshot = ok(
        manager
            .service
            .get_standard_cost(&manager.actor, fixed.summary.id)
            .await,
        "snapshot",
    );
    assert_eq!(snapshot, fixed);
    assert_eq!(
        manager
            .service
            .get_standard_cost(&manager.actor, StandardCostId(Uuid::new_v4()))
            .await
            .err(),
        Some(CostingApplicationError::NotFound)
    );

    let auditor = context(Role::Auditor);
    let variant_id = with_variant(&auditor);
    assert!(
        auditor
            .service
            .list_standard_costs(&auditor.actor, variant_id, 25, 0)
            .await
            .is_ok()
    );
    for role in [Role::InventoryManager, Role::CatalogManager] {
        let context = context(role);
        let variant_id = with_variant(&context);
        assert_eq!(
            context
                .service
                .list_standard_costs(&context.actor, variant_id, 25, 0)
                .await
                .err(),
            Some(CostingApplicationError::Forbidden)
        );
        assert_eq!(
            context
                .service
                .get_standard_cost(&context.actor, StandardCostId(Uuid::new_v4()))
                .await
                .err(),
            Some(CostingApplicationError::Forbidden)
        );
        assert_eq!(context.repository.calls(), 0);
    }
}

#[tokio::test]
async fn history_validates_pagination_before_the_repository() {
    let context = context(Role::Auditor);
    let variant_id = with_variant(&context);
    for (limit, offset) in [(0, 0), (101, 0), (25, 10_001)] {
        assert_eq!(
            context
                .service
                .list_standard_costs(&context.actor, variant_id, limit, offset)
                .await
                .err(),
            Some(CostingApplicationError::Validation),
            "{limit} {offset}"
        );
    }
    assert_eq!(context.repository.calls(), 0);
}

// --- Resumo por produto (T036) ---

/// Produto com três variantes: completa (26,25, preço 79,90), sem taxa de overhead
/// (incompleta) e sem versão vigente (sem preço).
fn with_product(context: &Context) -> ProductId {
    let product_id = ProductId(Uuid::new_v4());
    let mut complete = variant_source(VariantId(Uuid::new_v4()));
    complete.product_id = product_id;
    let mut incomplete = variant_source(VariantId(Uuid::new_v4()));
    incomplete.product_id = product_id;
    incomplete.inputs.overhead_rate = None;
    let mut unspecified = variant_source(VariantId(Uuid::new_v4()));
    unspecified.product_id = product_id;
    unspecified.inputs.specification = None;
    unspecified.price = None;
    let mut sources = lock(&context.repository.variant_sources);
    for source in [complete, incomplete, unspecified] {
        sources.push((context.tenant_id, source));
    }
    product_id
}

#[tokio::test]
async fn costing_readers_get_the_product_summary() {
    for role in [Role::Owner, Role::ProductionManager, Role::Auditor] {
        let context = context(role);
        let product_id = with_product(&context);
        let summary = ok(
            context
                .service
                .product_cost_summary(&context.actor, product_id)
                .await,
            "summary",
        );
        assert_eq!(summary.product_id, product_id);
        assert_eq!(summary.reference_date, today());
        assert_eq!(*lock(&context.repository.summary_limit), Some(100));
        assert!(!summary.truncated);
        assert_eq!(summary.rows.len(), 3);
        assert_eq!(summary.rows[0].estimate_status, EstimateStatus::Complete);
        assert_eq!(summary.rows[0].estimated_cost, Some(dec("26.250000")));
        assert_eq!(summary.rows[0].estimated_margin.amount, Some(dec("53.65")));
        assert_eq!(summary.rows[1].estimate_status, EstimateStatus::Incomplete);
        assert_eq!(summary.rows[1].estimated_cost, None);
        assert_eq!(
            summary.rows[2].estimate_status,
            EstimateStatus::NoCurrentSpecification
        );
        assert_eq!(summary.rows[2].price, None);
        assert_eq!(summary.totals.min_estimated_cost, Some(dec("26.250000")));
        assert_eq!(summary.totals.incomplete_count, 1);
        assert_eq!(summary.totals.without_specification_count, 1);
        assert_eq!(summary.totals.without_standard_count, 3);
    }
}

#[tokio::test]
async fn product_summary_is_forbidden_without_costing_read() {
    for role in [
        Role::InventoryManager,
        Role::CatalogManager,
        Role::CustomerManager,
    ] {
        let context = context(role);
        let product_id = with_product(&context);
        assert_eq!(
            context
                .service
                .product_cost_summary(&context.actor, product_id)
                .await
                .err(),
            Some(CostingApplicationError::Forbidden)
        );
        assert_eq!(context.repository.calls(), 0);
    }
}

#[tokio::test]
async fn missing_or_foreign_product_is_not_found() {
    let foreign = context(Role::Owner);
    let foreign_product = with_product(&foreign);
    let reader = context(Role::Auditor);
    for product_id in [ProductId(Uuid::new_v4()), foreign_product] {
        assert_eq!(
            reader
                .service
                .product_cost_summary(&reader.actor, product_id)
                .await
                .err(),
            Some(CostingApplicationError::NotFound)
        );
    }
}

// --- Custo real (Ciclo 22, US2) ---

fn order_facts(status: OrderStage) -> OrderCostFacts {
    OrderCostFacts {
        order_id: Uuid::new_v4(),
        order_number: 3,
        variant_id: VariantId(Uuid::new_v4()),
        status,
        planned_quantity: 10,
        standard_cost_id: Some(StandardCostId(Uuid::new_v4())),
        completed_at: None,
        closed_at: None,
        good_quantity: 4,
        scrap_quantity: 1,
        planned_setup_minutes: dec("30"),
        material_kinds: Vec::new(),
        consumptions: Vec::new(),
        losses: Vec::new(),
        labor: vec![LaborFact {
            id: Uuid::new_v4(),
            employee_id: EmployeeId(Uuid::new_v4()),
            work_center_id: WorkCenterId(Uuid::new_v4()),
            hours: dec("2"),
            work_date: date("2026-12-15"),
            is_rework: false,
            rate: Some(RateSnapshot {
                id: Uuid::new_v4(),
                hourly_rate: dec("20"),
            }),
        }],
        machine: Vec::new(),
    }
}

/// Padrão unitário congelado: 10 de mão de obra e 2 de overhead por peça.
fn unit_standard() -> StandardUnitCost {
    StandardUnitCost {
        direct_material: Decimal::ZERO,
        packaging: Decimal::ZERO,
        labor: dec("10"),
        machine: Decimal::ZERO,
        overhead: dec("2"),
    }
}

/// Guarda a fonte "ao vivo" de uma ordem no estado pedido e devolve o id da ordem.
fn with_live_order(context: &Context, status: OrderStage) -> Uuid {
    let facts = order_facts(status);
    let order_id = facts.order_id;
    let overhead = HashMap::from([(
        date("2026-12-15"),
        OverheadRateOnDate {
            id: OverheadRateId(Uuid::new_v4()),
            hourly_rate: dec("5"),
        },
    )]);
    lock(&context.repository.actual_costs).push((
        context.tenant_id,
        order_id,
        ActualCostSource::Live {
            facts,
            movement_values: HashMap::new(),
            overhead_by_date: overhead,
            standard_unit: Some(unit_standard()),
        },
    ));
    order_id
}

#[test]
fn production_cost_reads_require_costing_read_and_production_read() {
    assert_eq!(
        required_permissions(CostingOperation::ReadProduction),
        &[Permission::CostingRead, Permission::ProductionRead]
    );
}

#[tokio::test]
async fn auditor_reads_the_provisional_actual_cost_of_started_orders() {
    for status in [
        OrderStage::InProgress,
        OrderStage::Paused,
        OrderStage::Completed,
    ] {
        let context = context(Role::Auditor);
        let order_id = with_live_order(&context, status);
        let view = ok(
            context
                .service
                .get_actual_cost(&context.actor, order_id)
                .await,
            "started order has a provisional actual cost",
        );
        assert!(view.is_provisional);
        assert_eq!(view.frozen_at, None);
        assert_eq!(view.order_id, order_id);
        assert_eq!(view.status, status);
        assert_eq!(view.good_quantity, 4);
        assert_eq!(view.scrap_quantity, 1);
        // 2 h × 20 de mão de obra + 2 h × 5 de overhead.
        assert_eq!(view.result.components.labor, Some(dec("40")));
        assert_eq!(view.result.components.overhead, Some(dec("10")));
        assert_eq!(view.result.components.total, Some(dec("50")));
        assert_eq!(view.result.unit_cost, Some(dec("12.5")));
        assert!(view.is_complete());
    }
}

#[tokio::test]
async fn actual_cost_of_orders_that_never_started_is_not_started() {
    for status in [
        OrderStage::Draft,
        OrderStage::Planned,
        OrderStage::Released,
        OrderStage::Cancelled,
    ] {
        let context = context(Role::Owner);
        let order_id = with_live_order(&context, status);
        assert_eq!(
            context
                .service
                .get_actual_cost(&context.actor, order_id)
                .await
                .err(),
            Some(CostingApplicationError::Conflict(ConflictKind::NotStarted)),
            "{status:?}"
        );
    }
}

#[tokio::test]
async fn frozen_actual_cost_is_returned_as_final() {
    let context = context(Role::Auditor);
    let mut facts = order_facts(OrderStage::Closed);
    facts.closed_at = Some("2026-12-16T12:00:00.000000Z".to_owned());
    let order_id = facts.order_id;
    let result = ok(
        ActualCostResult::compute(&facts, &HashMap::new(), &HashMap::new()),
        "facts compute",
    );
    lock(&context.repository.actual_costs).push((
        context.tenant_id,
        order_id,
        ActualCostSource::Frozen {
            facts,
            result: result.clone(),
            frozen_at: "2026-12-16T12:00:00.000000Z".to_owned(),
            standard_unit: unit_standard(),
        },
    ));
    let view = ok(
        context
            .service
            .get_actual_cost(&context.actor, order_id)
            .await,
        "closed order reads the snapshot",
    );
    assert!(!view.is_provisional);
    assert_eq!(
        view.frozen_at.as_deref(),
        Some("2026-12-16T12:00:00.000000Z")
    );
    assert_eq!(view.result, result);
    // Sem taxa de overhead na data: pendência congelada, custo incompleto.
    assert!(!view.is_complete());
}

#[tokio::test]
async fn actual_cost_requires_costing_read_before_reading_the_order() {
    for role in [
        Role::CatalogManager,
        Role::InventoryManager,
        Role::CustomerManager,
    ] {
        let context = context(role);
        let order_id = with_live_order(&context, OrderStage::InProgress);
        assert_eq!(
            context
                .service
                .get_actual_cost(&context.actor, order_id)
                .await
                .err(),
            Some(CostingApplicationError::Forbidden)
        );
        assert_eq!(context.repository.calls(), 0);
    }
}

#[tokio::test]
async fn actual_cost_of_a_missing_or_foreign_order_is_not_found() {
    let foreign = context(Role::Owner);
    let foreign_order = with_live_order(&foreign, OrderStage::InProgress);
    let reader = context(Role::Auditor);
    for order_id in [Uuid::new_v4(), foreign_order] {
        assert_eq!(
            reader
                .service
                .get_actual_cost(&reader.actor, order_id)
                .await
                .err(),
            Some(CostingApplicationError::NotFound)
        );
    }
}

// --- Variação (US4) ---

#[tokio::test]
async fn provisional_variance_uses_the_delivered_pieces_and_the_frozen_standard() {
    let context = context(Role::Auditor);
    let order_id = with_live_order(&context, OrderStage::InProgress);
    let view = ok(
        context.service.get_variance(&context.actor, order_id).await,
        "variance",
    );
    assert!(view.is_provisional);
    assert_eq!(view.good_quantity, 4);
    assert_eq!(view.planned_setup_minutes, dec("30"));
    // Padrão 4 × (10 + 2) = 48; real 50 (40 + 10) → variação 2 → 4,17 %.
    assert_eq!(view.variance.standard.total, Some(dec("48")));
    assert_eq!(view.variance.actual.total, Some(dec("50")));
    assert_eq!(view.variance.variance.labor, Some(dec("0")));
    assert_eq!(view.variance.variance.overhead, Some(dec("2")));
    assert_eq!(view.variance.variance_percent.total, Some(dec("4.17")));
    assert_eq!(view.rework_cost, Some(Decimal::ZERO));
}

#[tokio::test]
async fn variance_follows_the_actual_cost_rules_for_access_and_state() {
    let context = context(Role::Owner);
    let released = with_live_order(&context, OrderStage::Released);
    assert_eq!(
        context
            .service
            .get_variance(&context.actor, released)
            .await
            .err(),
        Some(CostingApplicationError::Conflict(ConflictKind::NotStarted))
    );
    assert_eq!(
        context
            .service
            .get_variance(&context.actor, Uuid::new_v4())
            .await
            .err(),
        Some(CostingApplicationError::NotFound)
    );
    let catalog = self::context(Role::CatalogManager);
    let order_id = with_live_order(&catalog, OrderStage::InProgress);
    assert_eq!(
        catalog
            .service
            .get_variance(&catalog.actor, order_id)
            .await
            .err(),
        Some(CostingApplicationError::Forbidden)
    );
}

// --- Relatórios de custo (US5, T034) ---

fn report_query(from: Option<&str>, to: Option<&str>, limit: u32, offset: u32) -> CostReportQuery {
    CostReportQuery {
        closed_from: from.map(str::to_owned),
        closed_to: to.map(str::to_owned),
        variant_id: None,
        limit,
        offset,
    }
}

#[tokio::test]
async fn cost_reports_validate_the_period_and_the_page_after_authorization() {
    let context = context(Role::Auditor);
    for query in [
        report_query(None, Some("2026-12-31"), 50, 0),
        report_query(Some("2026-01-01"), None, 50, 0),
        report_query(Some("2026-13-01"), Some("2026-12-31"), 50, 0),
        report_query(Some("2026-12-31"), Some("2026-01-01"), 50, 0),
        report_query(Some("2024-12-31"), Some("2026-01-01"), 50, 0),
        report_query(Some("2026-01-01"), Some("2026-12-31"), 0, 0),
        report_query(Some("2026-01-01"), Some("2026-12-31"), 101, 0),
        report_query(Some("2026-01-01"), Some("2026-12-31"), 50, 10_001),
    ] {
        assert_eq!(
            context
                .service
                .order_cost_report(&context.actor, query.clone())
                .await
                .err(),
            Some(CostingApplicationError::Validation),
            "{:?}",
            (
                &query.closed_from,
                &query.closed_to,
                query.limit,
                query.offset
            )
        );
        assert_eq!(
            context
                .service
                .variant_cost_report(&context.actor, query)
                .await
                .err(),
            Some(CostingApplicationError::Validation)
        );
    }
    assert_eq!(context.repository.calls(), 0);
    let page = ok(
        context
            .service
            .order_cost_report(
                &context.actor,
                CostReportQuery {
                    variant_id: Some(VariantId(Uuid::nil())),
                    ..report_query(Some("2026-01-01"), Some("2026-12-31"), 100, 10_000)
                },
            )
            .await,
        "valid report",
    );
    assert_eq!(page.total, 0);
    let received = lock(&context.repository.report_request).take();
    assert_eq!(
        received.map(|(period, variant, limit, offset)| (
            period.from().to_string(),
            period.to().to_string(),
            variant,
            limit,
            offset
        )),
        Some((
            "2026-01-01".to_owned(),
            "2026-12-31".to_owned(),
            Some(VariantId(Uuid::nil())),
            100,
            10_000
        ))
    );
}

#[tokio::test]
async fn cost_reports_require_costing_read_before_validation() {
    for role in [Role::CatalogManager, Role::InventoryManager] {
        let context = context(role);
        assert_eq!(
            context
                .service
                .order_cost_report(&context.actor, report_query(None, None, 0, 0))
                .await
                .err(),
            Some(CostingApplicationError::Forbidden)
        );
        assert_eq!(
            context
                .service
                .variant_cost_report(&context.actor, report_query(None, None, 0, 0))
                .await
                .err(),
            Some(CostingApplicationError::Forbidden)
        );
    }
}
