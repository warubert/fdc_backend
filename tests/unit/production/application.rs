use super::{
    ActorStamp, AvailabilitySourceLine, ConflictKind, CreateOrderInput, EntryHeader, EntryKind,
    EntryPage, EntryReversal, MaterialConsumptionInput, MaterialConsumptionRecord,
    NewEntryReversal, NewMaterialConsumption, NewProductionOrder, NewTimeEntry, OperationExecution,
    OrderAvailabilitySource, OrderFilter, OrderListQuery, OrderPauseRecord,
    ProductionApplicationError, ProductionEntryRecord, ProductionOperation, ProductionOrderRecord,
    ProductionOrderSummaryRecord, ProductionRepository, ProductionRepositoryError,
    ProductionService, TimeEntryInput, TimeEntryRecord, TimeResource, UpdateOrderInput,
    map_domain_error, required_permissions,
};
use super::{
    ClosingRecord, CompletionRecord, NewOutputReversal, NewProductionOutput, OutputInput,
    OutputPage, OutputReportPage, OutputReportQuery, ProductionOutputRecord,
};
use super::{
    MaterialLossInput, MaterialLossRecord, NewMaterialLoss, NewScrapEntry, ScrapEntryInput,
    ScrapEntryRecord,
};
use crate::{
    catalog::VariantId,
    engineering::SpecificationVersionId,
    identity::{
        Membership, Permission, Role, SessionId, Tenant, TenantId, User, UserId,
        application::{
            AuditEventFilter, AuditEventSummary, AuthenticatedSession, IdentityRepository,
            IdentityService, IdentitySnapshot, RepositoryError, TenantMembership, UserRecord,
        },
    },
    inventory::reservation::{ConsumptionRejection, ConsumptionSplit, evaluate_loss},
    materials::{MaterialId, UnitOfMeasure},
    production::{
        CancellationReason, CompletionReason, ExecutionReason, OperationStatus,
        OperationTransition, OrderNumber, OrderTerms, OutputProgress, PlannedOperation,
        ProductionError, ProductionOperationId, ProductionOrder, ProductionOrderId,
        ProductionOrderStatus, SpecificationRef, StandardCostRef, TransitionOutcome,
    },
    resources::{EmployeeId, MachineId, WorkCenterId},
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{
    str::FromStr,
    sync::{Arc, Mutex, MutexGuard},
};
use uuid::Uuid;

const JWT_SECRET: &[u8] = b"test-jwt-signing-secret-that-is-long-enough";
const TIMESTAMP: &str = "2026-12-16T12:00:00.000000Z";

const ALL_ROLES: [Role; 9] = [
    Role::Owner,
    Role::Administrator,
    Role::CatalogManager,
    Role::MaterialsManager,
    Role::InventoryManager,
    Role::ProcurementManager,
    Role::CustomerManager,
    Role::Auditor,
    Role::ProductionManager,
];

const MANAGERS: [Role; 3] = [Role::Owner, Role::Administrator, Role::ProductionManager];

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

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|error| panic!("fake lock must succeed: {error}"))
}

fn dec(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap_or_else(|error| panic!("valid decimal {text}: {error}"))
}

fn stamp(user_id: UserId) -> ActorStamp {
    ActorStamp {
        user_id,
        at: TIMESTAMP.to_owned(),
    }
}

/// Repositório em memória com o escopo por tenant e a idempotência que o PostgreSQL garante.
/// As regras de transição vêm do domínio, como no adapter real.
#[derive(Default)]
struct FakeProduction {
    orders: Mutex<Vec<(TenantId, Uuid, ProductionOrderRecord)>>,
    /// Quantas vezes o repositório foi chamado (autorização e validação acontecem antes).
    calls: Mutex<usize>,
    /// Quantas reservas e liberações de reserva o fake efetuou.
    reservations_made: Mutex<usize>,
    reservations_released: Mutex<usize>,
    /// Erro a devolver na próxima chamada, para testar o mapeamento.
    fail_with: Mutex<Option<ProductionRepositoryError>>,
    /// Último filtro de lista recebido.
    filter: Mutex<Option<OrderFilter>>,
    /// Fonte de disponibilidade devolvida.
    availability: Mutex<Option<OrderAvailabilitySource>>,
    /// Gravações efetivas de execução (cada uma com sua auditoria, como no adapter real).
    writes: Mutex<usize>,
    /// Estoque dos materiais conhecidos pelo fake (o que o Inventory decidiria).
    stock: Mutex<Vec<(TenantId, MaterialId, FakeStock)>>,
    /// Consumos gravados, com a chave de idempotência.
    entries: Mutex<Vec<(TenantId, Uuid, ProductionEntryRecord)>>,
    /// Colaboradores e máquinas do fake (o que Resources responderia).
    employees: Mutex<Vec<(TenantId, EmployeeId, bool)>>,
    machines: Mutex<Vec<(TenantId, MachineId, WorkCenterId, bool)>>,
    /// Se há taxa vigente para qualquer recurso.
    rated: Mutex<bool>,
    /// Última página de apontamentos pedida.
    page: Mutex<Option<EntryPage>>,
    /// Totais de apontamentos de material devolvidos pelo uso de materiais.
    usage_totals: Mutex<Vec<super::MaterialEntryTotals>>,
    /// Entregas de peças boas gravadas, com a chave de idempotência.
    outputs: Mutex<Vec<(TenantId, Uuid, ProductionOutputRecord)>>,
}

/// Situação de um material no fake: ativo, saldo, reserva restante da ordem e de todas as
/// origens.
#[derive(Clone, Copy, Debug)]
struct FakeStock {
    active: bool,
    on_hand: Decimal,
    reserved_for_order: Decimal,
    reserved_total: Decimal,
}

impl FakeProduction {
    fn enter(&self) -> Result<(), ProductionRepositoryError> {
        *lock(&self.calls) += 1;
        match lock(&self.fail_with).take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn calls(&self) -> usize {
        *lock(&self.calls)
    }

    fn writes(&self) -> usize {
        *lock(&self.writes)
    }

    fn applied(&self, outcome: TransitionOutcome) {
        if outcome == TransitionOutcome::Applied {
            *lock(&self.writes) += 1;
        }
    }

    fn with_order<T>(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        change: impl FnOnce(&mut ProductionOrderRecord) -> Result<T, ProductionRepositoryError>,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        let mut orders = lock(&self.orders);
        let record = orders
            .iter_mut()
            .find(|(tenant, _, record)| *tenant == tenant_id && record.order.id == order_id)
            .map(|(_, _, record)| record)
            .ok_or(ProductionRepositoryError::NotFound)?;
        change(record)?;
        Ok(record.clone())
    }

    /// Soma das entregas não estornadas da ordem (o que o adapter soma sob o lock da ordem).
    fn delivered(&self, tenant_id: TenantId, order_id: ProductionOrderId) -> u32 {
        lock(&self.outputs)
            .iter()
            .filter(|(tenant, _, output)| {
                *tenant == tenant_id
                    && output.header.order_id == order_id
                    && output.header.reversal.is_none()
            })
            .map(|(_, _, output)| output.quantity.value())
            .sum()
    }
}

#[async_trait]
impl ProductionRepository for FakeProduction {
    async fn create_order(
        &self,
        tenant_id: TenantId,
        request: &NewProductionOrder,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        self.enter()?;
        let mut orders = lock(&self.orders);
        if let Some((_, _, existing)) = orders
            .iter()
            .find(|(tenant, key, _)| *tenant == tenant_id && *key == request.idempotency_key)
        {
            return if request.matches(&existing.order) {
                Ok(existing.clone())
            } else {
                Err(ProductionRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                ))
            };
        }
        let number = u32::try_from(
            orders
                .iter()
                .filter(|(tenant, _, _)| *tenant == tenant_id)
                .count()
                + 1,
        )
        .map_err(|_| ProductionRepositoryError::Storage)?;
        let order = ProductionOrder::draft(
            request.id,
            OrderNumber::new(number).map_err(ProductionRepositoryError::Domain)?,
            request.variant_id,
            request.terms.clone(),
            SpecificationRef {
                version_id: SpecificationVersionId(Uuid::new_v4()),
                version_number: 1,
            },
        );
        let record = ProductionOrderRecord {
            order,
            operation_ids: Vec::new(),
            reservations: Vec::new(),
            created: stamp(actor_user_id),
            planned: None,
            released: None,
            cancelled: None,
            started: None,
            pauses: Vec::new(),
            operation_execution: Vec::new(),
            completion: None,
            closing: None,
            good_quantity: 0,
            scrap_quantity: 0,
        };
        orders.push((tenant_id, request.idempotency_key, record.clone()));
        Ok(record)
    }

    async fn update_draft(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        expected_revision: u32,
        terms: &OrderTerms,
        _actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        self.enter()?;
        self.with_order(tenant_id, order_id, |record| {
            record
                .order
                .edit(expected_revision, terms.clone())
                .map_err(ProductionRepositoryError::Domain)
        })
    }

    async fn refresh_specification(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        expected_revision: u32,
        _actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        self.enter()?;
        self.with_order(tenant_id, order_id, |record| {
            let current = SpecificationRef {
                version_id: record.order.specification_version_id,
                version_number: record.order.specification_version_number,
            };
            record
                .order
                .refresh_specification(
                    expected_revision,
                    crate::catalog::VariantStatus::Active,
                    Some(current),
                )
                .map_err(ProductionRepositoryError::Domain)
        })
    }

    async fn plan_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        expected_revision: u32,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        self.enter()?;
        self.with_order(tenant_id, order_id, |record| {
            if record.order.status != ProductionOrderStatus::Draft {
                return Err(ProductionRepositoryError::Domain(
                    ProductionError::InvalidTransition,
                ));
            }
            if record.order.revision != expected_revision {
                return Err(ProductionRepositoryError::Domain(
                    ProductionError::StaleRevision,
                ));
            }
            record.order.status = ProductionOrderStatus::Planned;
            record.order.revision += 1;
            record.planned = Some(stamp(actor_user_id));
            Ok(())
        })
    }

    async fn release_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        self.enter()?;
        self.with_order(tenant_id, order_id, |record| {
            let outcome = record
                .order
                .release(StandardCostRef(Uuid::new_v4()))
                .map_err(ProductionRepositoryError::Domain)?;
            if outcome == TransitionOutcome::Applied {
                *lock(&self.reservations_made) += 1;
                record.released = Some(stamp(actor_user_id));
            }
            Ok(())
        })
    }

    async fn cancel_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        reason: &CancellationReason,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        self.enter()?;
        self.with_order(tenant_id, order_id, |record| {
            let outcome = record
                .order
                .cancel(reason.clone())
                .map_err(ProductionRepositoryError::Domain)?;
            if outcome == TransitionOutcome::Applied {
                *lock(&self.reservations_released) += 1;
                record.cancelled = Some(stamp(actor_user_id));
            }
            Ok(())
        })
    }

    async fn get_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        self.enter()?;
        self.with_order(tenant_id, order_id, |_| Ok(()))
    }

    async fn list_orders(
        &self,
        tenant_id: TenantId,
        filter: &OrderFilter,
    ) -> Result<Vec<ProductionOrderSummaryRecord>, ProductionRepositoryError> {
        self.enter()?;
        *lock(&self.filter) = Some(filter.clone());
        Ok(lock(&self.orders)
            .iter()
            .filter(|(tenant, _, _)| *tenant == tenant_id)
            .map(|(_, _, record)| ProductionOrderSummaryRecord::from_record(record))
            .collect())
    }

    async fn order_availability(
        &self,
        _tenant_id: TenantId,
        _order_id: ProductionOrderId,
    ) -> Result<OrderAvailabilitySource, ProductionRepositoryError> {
        self.enter()?;
        lock(&self.availability)
            .clone()
            .ok_or(ProductionRepositoryError::NotFound)
    }

    async fn record_material_consumption(
        &self,
        tenant_id: TenantId,
        request: &NewMaterialConsumption,
        actor_user_id: UserId,
    ) -> Result<MaterialConsumptionRecord, ProductionRepositoryError> {
        self.enter()?;
        if let Some((_, _, ProductionEntryRecord::MaterialConsumption(existing))) =
            lock(&self.entries).iter().find(|(tenant, key, entry)| {
                *tenant == tenant_id
                    && *key == request.idempotency_key
                    && entry.kind() == EntryKind::MaterialConsumption
            })
        {
            return if request.matches(existing) {
                Ok(existing.clone())
            } else {
                Err(ProductionRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                ))
            };
        }
        let order = self.with_order(tenant_id, request.order_id, |_| Ok(()))?;
        order
            .order
            .ensure_in_progress()
            .map_err(ProductionRepositoryError::Domain)?;
        let mut stock = lock(&self.stock);
        let material = stock
            .iter_mut()
            .find(|(tenant, material, _)| *tenant == tenant_id && *material == request.material_id)
            .map(|(_, _, stock)| stock)
            .ok_or(ProductionRepositoryError::NotFound)?;
        if !material.active {
            return Err(ProductionRepositoryError::Conflict(
                ConflictKind::InactiveReference,
            ));
        }
        let split = ConsumptionSplit::evaluate(
            request.quantity,
            material.reserved_for_order,
            material.on_hand,
            material.reserved_total,
            request.reason.is_some(),
        )
        .map_err(|rejection| match rejection {
            ConsumptionRejection::ReasonRequired => {
                ProductionRepositoryError::Domain(ProductionError::ReasonRequired)
            }
            ConsumptionRejection::Insufficient => {
                ProductionRepositoryError::Conflict(ConflictKind::InsufficientAvailability)
            }
        })?;
        material.on_hand -= request.quantity;
        material.reserved_for_order -= split.from_reservation;
        material.reserved_total -= split.from_reservation;
        let record = MaterialConsumptionRecord {
            header: EntryHeader {
                id: request.id,
                order_id: request.order_id,
                recorded: stamp(actor_user_id),
                reversal: None,
            },
            material_id: request.material_id,
            input_quantity: request.quantity,
            unit: request.unit,
            base_quantity: request.quantity,
            from_reservation: split.from_reservation,
            over_planned: split.over_planned,
            reason: request.reason.clone(),
            is_rework: request.is_rework,
            movement_id: Uuid::new_v4(),
            return_movement_id: None,
        };
        lock(&self.entries).push((
            tenant_id,
            request.idempotency_key,
            ProductionEntryRecord::MaterialConsumption(record.clone()),
        ));
        *lock(&self.writes) += 1;
        Ok(record)
    }

    async fn reverse_entry(
        &self,
        tenant_id: TenantId,
        request: &NewEntryReversal,
        actor_user_id: UserId,
    ) -> Result<ProductionEntryRecord, ProductionRepositoryError> {
        self.enter()?;
        let mut entries = lock(&self.entries);
        if let Some((_, _, existing)) = entries.iter().find(|(tenant, _, entry)| {
            *tenant == tenant_id
                && entry.kind() == request.kind
                && entry
                    .header()
                    .reversal
                    .as_ref()
                    .is_some_and(|reversal| reversal.idempotency_key == request.idempotency_key)
        }) {
            return if request.matches(existing.header()) {
                Ok(existing.clone())
            } else {
                Err(ProductionRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                ))
            };
        }
        let order = self.with_order(tenant_id, request.order_id, |_| Ok(()))?;
        order
            .order
            .ensure_in_progress()
            .map_err(ProductionRepositoryError::Domain)?;
        let entry = entries
            .iter_mut()
            .find(|(tenant, _, entry)| {
                *tenant == tenant_id
                    && entry.kind() == request.kind
                    && entry.header().id == request.entry_id
                    && entry.header().order_id == request.order_id
            })
            .map(|(_, _, entry)| entry)
            .ok_or(ProductionRepositoryError::NotFound)?;
        if entry.header().reversal.is_some() {
            return Err(ProductionRepositoryError::Domain(
                ProductionError::AlreadyReversed,
            ));
        }
        reverse_in_fake(entry, request, actor_user_id);
        *lock(&self.writes) += 1;
        Ok(entry.clone())
    }

    async fn material_usage(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
    ) -> Result<super::MaterialUsageSource, ProductionRepositoryError> {
        self.enter()?;
        let record = self.with_order(tenant_id, order_id, |_| Ok(()))?;
        let totals = lock(&self.usage_totals).clone();
        let outside_units = totals
            .iter()
            .filter(|item| {
                !record
                    .order
                    .materials
                    .iter()
                    .any(|line| line.material_id == item.material_id)
            })
            .map(|item| (item.material_id, UnitOfMeasure::Meter))
            .collect();
        Ok(super::MaterialUsageSource {
            record,
            totals,
            outside_units,
        })
    }

    async fn list_entries(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        kind: EntryKind,
        page: EntryPage,
    ) -> Result<Vec<ProductionEntryRecord>, ProductionRepositoryError> {
        self.enter()?;
        self.with_order(tenant_id, order_id, |_| Ok(()))?;
        *lock(&self.page) = Some(page);
        Ok(lock(&self.entries)
            .iter()
            .filter(|(tenant, _, entry)| {
                *tenant == tenant_id && entry.kind() == kind && entry.header().order_id == order_id
            })
            .map(|(_, _, entry)| entry.clone())
            .collect())
    }

    async fn record_material_loss(
        &self,
        tenant_id: TenantId,
        request: &NewMaterialLoss,
        actor_user_id: UserId,
    ) -> Result<MaterialLossRecord, ProductionRepositoryError> {
        self.enter()?;
        if let Some((_, _, existing)) = lock(&self.entries).iter().find(|(tenant, key, entry)| {
            *tenant == tenant_id
                && *key == request.idempotency_key
                && entry.kind() == EntryKind::MaterialLoss
        }) {
            return match existing {
                ProductionEntryRecord::MaterialLoss(existing) if request.matches(existing) => {
                    Ok(existing.clone())
                }
                _ => Err(ProductionRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                )),
            };
        }
        let order = self.with_order(tenant_id, request.order_id, |_| Ok(()))?;
        let mut stock = lock(&self.stock);
        let material = stock
            .iter_mut()
            .find(|(tenant, material, _)| *tenant == tenant_id && *material == request.material_id)
            .map(|(_, _, stock)| stock)
            .ok_or(ProductionRepositoryError::NotFound)?;
        order
            .order
            .ensure_in_progress()
            .map_err(ProductionRepositoryError::Domain)?;
        if !material.active {
            return Err(ProductionRepositoryError::Conflict(
                ConflictKind::InactiveReference,
            ));
        }
        evaluate_loss(request.quantity, material.on_hand, material.reserved_total).map_err(
            |_| ProductionRepositoryError::Conflict(ConflictKind::InsufficientAvailability),
        )?;
        material.on_hand -= request.quantity;
        let record = MaterialLossRecord {
            header: EntryHeader {
                id: request.id,
                order_id: request.order_id,
                recorded: stamp(actor_user_id),
                reversal: None,
            },
            material_id: request.material_id,
            input_quantity: request.quantity,
            unit: request.unit,
            base_quantity: request.quantity,
            reason: request.reason.clone(),
            movement_id: Uuid::new_v4(),
            return_movement_id: None,
        };
        lock(&self.entries).push((
            tenant_id,
            request.idempotency_key,
            ProductionEntryRecord::MaterialLoss(record.clone()),
        ));
        *lock(&self.writes) += 1;
        Ok(record)
    }

    async fn record_scrap_entry(
        &self,
        tenant_id: TenantId,
        request: &NewScrapEntry,
        actor_user_id: UserId,
    ) -> Result<ScrapEntryRecord, ProductionRepositoryError> {
        self.enter()?;
        if let Some((_, _, existing)) = lock(&self.entries).iter().find(|(tenant, key, entry)| {
            *tenant == tenant_id
                && *key == request.idempotency_key
                && entry.kind() == EntryKind::Scrap
        }) {
            return match existing {
                ProductionEntryRecord::Scrap(existing) if request.matches(existing) => {
                    Ok(existing.clone())
                }
                _ => Err(ProductionRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                )),
            };
        }
        let order = self.with_order(tenant_id, request.order_id, |_| Ok(()))?;
        if let Some(operation) = request.operation_id
            && !order.operation_ids.contains(&operation)
        {
            return Err(ProductionRepositoryError::NotFound);
        }
        order
            .order
            .ensure_in_progress()
            .map_err(ProductionRepositoryError::Domain)?;
        let record = ScrapEntryRecord {
            header: EntryHeader {
                id: request.id,
                order_id: request.order_id,
                recorded: stamp(actor_user_id),
                reversal: None,
            },
            operation_id: request.operation_id,
            quantity: request.quantity,
            reason: request.reason.clone(),
        };
        lock(&self.entries).push((
            tenant_id,
            request.idempotency_key,
            ProductionEntryRecord::Scrap(record.clone()),
        ));
        *lock(&self.writes) += 1;
        Ok(record)
    }

    async fn record_time_entry(
        &self,
        tenant_id: TenantId,
        request: &NewTimeEntry,
        actor_user_id: UserId,
    ) -> Result<TimeEntryRecord, ProductionRepositoryError> {
        self.enter()?;
        let kind = request.resource.kind();
        if let Some((_, _, existing)) = lock(&self.entries).iter().find(|(tenant, key, entry)| {
            *tenant == tenant_id && *key == request.idempotency_key && entry.kind() == kind
        }) {
            return match existing {
                ProductionEntryRecord::Labor(existing)
                | ProductionEntryRecord::Machine(existing)
                    if request.matches(existing) =>
                {
                    Ok(existing.clone())
                }
                _ => Err(ProductionRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                )),
            };
        }
        let order = self.with_order(tenant_id, request.order_id, |_| Ok(()))?;
        let index = order
            .operation_ids
            .iter()
            .position(|id| *id == request.operation_id)
            .ok_or(ProductionRepositoryError::NotFound)?;
        let center = order.order.operations[index].work_center_id;
        let active = match request.resource {
            TimeResource::Employee(employee) => lock(&self.employees)
                .iter()
                .find(|(tenant, id, _)| *tenant == tenant_id && *id == employee)
                .map(|(_, _, active)| *active)
                .ok_or(ProductionRepositoryError::NotFound)?,
            TimeResource::Machine(machine) => {
                let (machine_center, active) = lock(&self.machines)
                    .iter()
                    .find(|(tenant, id, _, _)| *tenant == tenant_id && *id == machine)
                    .map(|(_, _, center, active)| (*center, *active))
                    .ok_or(ProductionRepositoryError::NotFound)?;
                order
                    .order
                    .ensure_time_entry_allowed(index)
                    .map_err(ProductionRepositoryError::Domain)?;
                if machine_center != center {
                    return Err(ProductionRepositoryError::Conflict(
                        ConflictKind::MachineNotInWorkCenter,
                    ));
                }
                active
            }
        };
        order
            .order
            .ensure_time_entry_allowed(index)
            .map_err(ProductionRepositoryError::Domain)?;
        if !active {
            return Err(ProductionRepositoryError::Conflict(
                ConflictKind::InactiveReference,
            ));
        }
        let record = TimeEntryRecord {
            header: EntryHeader {
                id: request.id,
                order_id: request.order_id,
                recorded: stamp(actor_user_id),
                reversal: None,
            },
            operation_id: request.operation_id,
            resource: request.resource,
            work_center_id: center,
            hours: request.hours,
            work_date: request.work_date,
            is_rework: request.is_rework,
            has_rate: *lock(&self.rated),
        };
        let entry = match request.resource {
            TimeResource::Employee(_) => ProductionEntryRecord::Labor(record.clone()),
            TimeResource::Machine(_) => ProductionEntryRecord::Machine(record.clone()),
        };
        lock(&self.entries).push((tenant_id, request.idempotency_key, entry));
        *lock(&self.writes) += 1;
        Ok(record)
    }

    async fn record_output(
        &self,
        tenant_id: TenantId,
        request: &NewProductionOutput,
        actor_user_id: UserId,
    ) -> Result<ProductionOutputRecord, ProductionRepositoryError> {
        self.enter()?;
        if let Some((_, _, existing)) = lock(&self.outputs)
            .iter()
            .find(|(tenant, key, _)| *tenant == tenant_id && *key == request.idempotency_key)
        {
            return if request.matches(existing) {
                Ok(existing.clone())
            } else {
                Err(ProductionRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                ))
            };
        }
        let delivered = self.delivered(tenant_id, request.order_id);
        let order = self.with_order(tenant_id, request.order_id, |record| {
            let progress = record
                .order
                .record_output(delivered, request.quantity)
                .map_err(ProductionRepositoryError::Domain)?;
            record.good_quantity = delivered + request.quantity.value();
            if progress == OutputProgress::ReachesPlanned {
                record.completion = Some(CompletionRecord {
                    completed: stamp(actor_user_id),
                    good_quantity: record.good_quantity,
                    reason: None,
                });
            }
            Ok(())
        })?;
        let output = ProductionOutputRecord {
            header: EntryHeader {
                id: request.id,
                order_id: request.order_id,
                recorded: stamp(actor_user_id),
                reversal: None,
            },
            variant_id: order.order.variant_id,
            quantity: request.quantity,
            movement_id: request.movement_key,
            return_movement_id: None,
        };
        lock(&self.outputs).push((tenant_id, request.idempotency_key, output.clone()));
        *lock(&self.writes) += 1;
        Ok(output)
    }

    async fn reverse_output(
        &self,
        tenant_id: TenantId,
        request: &NewOutputReversal,
        actor_user_id: UserId,
    ) -> Result<ProductionOutputRecord, ProductionRepositoryError> {
        self.enter()?;
        let mut outputs = lock(&self.outputs);
        if let Some((_, _, existing)) = outputs.iter().find(|(tenant, _, output)| {
            *tenant == tenant_id
                && output
                    .header
                    .reversal
                    .as_ref()
                    .is_some_and(|reversal| reversal.idempotency_key == request.idempotency_key)
        }) {
            return if request.matches(&existing.header) {
                Ok(existing.clone())
            } else {
                Err(ProductionRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                ))
            };
        }
        let order = self.with_order(tenant_id, request.order_id, |_| Ok(()))?;
        order
            .order
            .ensure_in_progress()
            .map_err(ProductionRepositoryError::Domain)?;
        let output = outputs
            .iter_mut()
            .find(|(tenant, _, output)| {
                *tenant == tenant_id
                    && output.header.id == request.entry_id
                    && output.header.order_id == request.order_id
            })
            .map(|(_, _, output)| output)
            .ok_or(ProductionRepositoryError::NotFound)?;
        if output.header.reversal.is_some() {
            return Err(ProductionRepositoryError::Domain(
                ProductionError::AlreadyReversed,
            ));
        }
        output.header.reversal = Some(EntryReversal {
            reversed: stamp(actor_user_id),
            reason: request.reason.clone(),
            idempotency_key: request.idempotency_key,
        });
        output.return_movement_id = Some(request.return_movement_key);
        let reversed = output.clone();
        drop(outputs);
        let delivered = self.delivered(tenant_id, request.order_id);
        self.with_order(tenant_id, request.order_id, |record| {
            record.good_quantity = delivered;
            Ok(())
        })?;
        *lock(&self.writes) += 1;
        Ok(reversed)
    }

    async fn list_outputs(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        page: EntryPage,
    ) -> Result<OutputPage, ProductionRepositoryError> {
        self.enter()?;
        self.with_order(tenant_id, order_id, |_| Ok(()))?;
        *lock(&self.page) = Some(page);
        let items: Vec<ProductionOutputRecord> = lock(&self.outputs)
            .iter()
            .filter(|(tenant, _, output)| {
                *tenant == tenant_id && output.header.order_id == order_id
            })
            .map(|(_, _, output)| output.clone())
            .collect();
        let total = u64::try_from(items.len()).map_err(|_| ProductionRepositoryError::Storage)?;
        Ok(OutputPage { items, total })
    }

    async fn output_report(
        &self,
        _tenant_id: TenantId,
        _period: crate::resources::ReportPeriod,
        _variant_id: Option<VariantId>,
        _limit: u32,
        _offset: u32,
    ) -> Result<OutputReportPage, ProductionRepositoryError> {
        self.enter()?;
        Ok(OutputReportPage {
            items: Vec::new(),
            total: 0,
        })
    }

    async fn complete_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        reason: &CompletionReason,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        self.enter()?;
        let delivered = self.delivered(tenant_id, order_id);
        self.with_order(tenant_id, order_id, |record| {
            let outcome = record
                .order
                .declare_completion(delivered, Some(reason))
                .map_err(ProductionRepositoryError::Domain)?;
            if outcome == TransitionOutcome::Applied {
                record.completion = Some(CompletionRecord {
                    completed: stamp(actor_user_id),
                    good_quantity: delivered,
                    reason: (delivered < record.order.quantity.value()).then(|| reason.clone()),
                });
            }
            self.applied(outcome);
            Ok(())
        })
    }

    async fn close_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        note: Option<&crate::production::ClosingNote>,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        self.enter()?;
        self.with_order(tenant_id, order_id, |record| {
            let outcome = record
                .order
                .close()
                .map_err(ProductionRepositoryError::Domain)?;
            if outcome == TransitionOutcome::Applied {
                record.closing = Some(ClosingRecord {
                    closed: stamp(actor_user_id),
                    note: note.cloned(),
                });
            }
            self.applied(outcome);
            Ok(())
        })
    }

    async fn start_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        self.enter()?;
        self.with_order(tenant_id, order_id, |record| {
            let outcome = record
                .order
                .start()
                .map_err(ProductionRepositoryError::Domain)?;
            if outcome == TransitionOutcome::Applied {
                record.started = Some(stamp(actor_user_id));
            }
            self.applied(outcome);
            Ok(())
        })
    }

    async fn pause_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        reason: &ExecutionReason,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        self.enter()?;
        self.with_order(tenant_id, order_id, |record| {
            let outcome = record
                .order
                .pause()
                .map_err(ProductionRepositoryError::Domain)?;
            if outcome == TransitionOutcome::Applied {
                record.pauses.push(OrderPauseRecord {
                    paused: stamp(actor_user_id),
                    reason: reason.clone(),
                    resumed: None,
                });
            }
            self.applied(outcome);
            Ok(())
        })
    }

    async fn resume_order(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        self.enter()?;
        self.with_order(tenant_id, order_id, |record| {
            let outcome = record
                .order
                .resume()
                .map_err(ProductionRepositoryError::Domain)?;
            if outcome == TransitionOutcome::Applied
                && let Some(pause) = record.pauses.last_mut()
            {
                pause.resumed = Some(stamp(actor_user_id));
            }
            self.applied(outcome);
            Ok(())
        })
    }

    async fn change_operation_status(
        &self,
        tenant_id: TenantId,
        order_id: ProductionOrderId,
        operation_id: ProductionOperationId,
        transition: OperationTransition,
        actor_user_id: UserId,
    ) -> Result<ProductionOrderRecord, ProductionRepositoryError> {
        self.enter()?;
        self.with_order(tenant_id, order_id, |record| {
            let index = record
                .operation_ids
                .iter()
                .position(|id| *id == operation_id)
                .ok_or(ProductionRepositoryError::NotFound)?;
            let outcome = record
                .order
                .transition_operation(index, transition)
                .map_err(ProductionRepositoryError::Domain)?;
            if outcome == TransitionOutcome::Applied
                && let Some(execution) = record.operation_execution.get_mut(index)
            {
                let now = Some(stamp(actor_user_id));
                if execution.started.is_none() {
                    execution.started.clone_from(&now);
                }
                if transition == OperationTransition::Complete {
                    execution.completed.clone_from(&now);
                }
                execution.status_changed = now;
            }
            self.applied(outcome);
            Ok(())
        })
    }
}

/// Preenche o estorno no fake, como o adapter real faria.
fn reverse_in_fake(entry: &mut ProductionEntryRecord, request: &NewEntryReversal, actor: UserId) {
    let reversal = Some(EntryReversal {
        reversed: stamp(actor),
        reason: request.reason.clone(),
        idempotency_key: request.idempotency_key,
    });
    match entry {
        ProductionEntryRecord::MaterialConsumption(record) => {
            record.header.reversal = reversal;
            record.return_movement_id = Some(request.return_movement_key);
        }
        ProductionEntryRecord::MaterialLoss(record) => {
            record.header.reversal = reversal;
            record.return_movement_id = Some(request.return_movement_key);
        }
        ProductionEntryRecord::Labor(record) | ProductionEntryRecord::Machine(record) => {
            record.header.reversal = reversal;
        }
        ProductionEntryRecord::Scrap(record) => record.header.reversal = reversal,
    }
}

struct Context {
    service: ProductionService,
    actor: AuthenticatedSession,
    repository: Arc<FakeProduction>,
    tenant_id: TenantId,
}

fn context(role: Role) -> Context {
    let tenant_id = TenantId(Uuid::new_v4());
    let user_id = UserId(Uuid::new_v4());
    let identity = IdentityService::new(
        Arc::new(FakeIdentityRepository {
            snapshot: IdentitySnapshot {
                user: User {
                    id: user_id,
                    email: "production@example.test".to_owned(),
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
    let repository = Arc::new(FakeProduction::default());
    let service = ProductionService::new(identity, repository.clone());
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

fn create_input(variant_id: VariantId, quantity: i64) -> CreateOrderInput {
    CreateOrderInput {
        variant_id,
        quantity,
        due_date: Some("2027-01-31".to_owned()),
        note: Some("Coleção verão".to_owned()),
    }
}

fn update_input(revision: i64, quantity: i64) -> UpdateOrderInput {
    UpdateOrderInput {
        revision,
        quantity,
        due_date: None,
        note: None,
    }
}

fn list_query() -> OrderListQuery {
    OrderListQuery {
        status: None,
        variant_id: None,
        due_from: None,
        due_to: None,
        limit: 25,
        offset: 0,
    }
}

async fn created(context: &Context) -> ProductionOrderRecord {
    ok(
        context
            .service
            .create_order(
                &context.actor,
                Some(Uuid::new_v4()),
                create_input(VariantId(Uuid::new_v4()), 50),
            )
            .await,
        "create must succeed",
    )
}

/// Insere uma ordem direto no fake (para papéis sem permissão de escrita).
fn seeded(context: &Context) -> ProductionOrderId {
    let id = ProductionOrderId(Uuid::new_v4());
    let order = ProductionOrder::draft(
        id,
        ok(OrderNumber::new(1), "number"),
        VariantId(Uuid::new_v4()),
        OrderTerms {
            quantity: ok(crate::production::OrderQuantity::new(5), "quantity"),
            due_date: None,
            note: None,
        },
        SpecificationRef {
            version_id: SpecificationVersionId(Uuid::new_v4()),
            version_number: 1,
        },
    );
    lock(&context.repository.orders).push((
        context.tenant_id,
        Uuid::new_v4(),
        ProductionOrderRecord {
            order,
            operation_ids: Vec::new(),
            reservations: Vec::new(),
            created: stamp(context.actor.user_id),
            planned: None,
            released: None,
            cancelled: None,
            started: None,
            pauses: Vec::new(),
            operation_execution: Vec::new(),
            completion: None,
            closing: None,
            good_quantity: 0,
            scrap_quantity: 0,
        },
    ));
    id
}

// --- Permissões ---

#[test]
fn reads_require_production_read_and_writes_require_read_and_manage() {
    assert_eq!(
        required_permissions(ProductionOperation::Read),
        &[Permission::ProductionRead]
    );
    assert_eq!(
        required_permissions(ProductionOperation::Manage),
        &[Permission::ProductionRead, Permission::ProductionManage]
    );
}

#[test]
fn execution_requires_production_read_and_manage() {
    assert_eq!(
        required_permissions(ProductionOperation::Execute),
        &[Permission::ProductionRead, Permission::ProductionManage]
    );
}

#[test]
fn execution_domain_errors_map_to_refined_conflicts() {
    for (error, kind) in [
        (
            ProductionError::OrderNotInProgress,
            ConflictKind::OrderNotInProgress,
        ),
        (
            ProductionError::OperationNotStarted,
            ConflictKind::OperationNotStarted,
        ),
        (
            ProductionError::AlreadyReversed,
            ConflictKind::AlreadyReversed,
        ),
        (
            ProductionError::ReasonRequired,
            ConflictKind::ReasonRequired,
        ),
    ] {
        assert_eq!(
            map_domain_error(error),
            ProductionApplicationError::Conflict(kind)
        );
    }
    assert_ne!(
        ConflictKind::MachineNotInWorkCenter,
        ConflictKind::InactiveReference
    );
}

#[tokio::test]
async fn only_production_managers_change_orders() {
    for role in ALL_ROLES {
        let context = context(role);
        let order_id = seeded(&context);
        let allowed = MANAGERS.contains(&role);
        let results = [
            context
                .service
                .create_order(
                    &context.actor,
                    Some(Uuid::new_v4()),
                    create_input(VariantId(Uuid::new_v4()), 5),
                )
                .await
                .map(|_| ()),
            context
                .service
                .update_draft(&context.actor, order_id, update_input(1, 6))
                .await
                .map(|_| ()),
            context
                .service
                .refresh_specification(&context.actor, order_id, 2)
                .await
                .map(|_| ()),
            context
                .service
                .plan_order(&context.actor, order_id, 3)
                .await
                .map(|_| ()),
            context
                .service
                .release_order(&context.actor, order_id)
                .await
                .map(|_| ()),
            context
                .service
                .cancel_order(&context.actor, order_id, "Pedido desistido")
                .await
                .map(|_| ()),
        ];
        for (index, result) in results.into_iter().enumerate() {
            if allowed {
                assert_eq!(result, Ok(()), "{role:?} command {index}");
            } else {
                assert_eq!(
                    result,
                    Err(ProductionApplicationError::Forbidden),
                    "{role:?} command {index}"
                );
            }
        }
        if !allowed {
            assert_eq!(context.repository.calls(), 0, "{role:?}");
        }
    }
}

#[tokio::test]
async fn auditor_and_managers_read_orders_and_availability() {
    for role in ALL_ROLES {
        let context = context(role);
        let order_id = seeded(&context);
        *lock(&context.repository.availability) = Some(OrderAvailabilitySource {
            order_id,
            status: ProductionOrderStatus::Planned,
            materials: Vec::new(),
        });
        let allowed = MANAGERS.contains(&role) || role == Role::Auditor;
        let results = [
            context
                .service
                .get_order(&context.actor, order_id)
                .await
                .map(|_| ()),
            context
                .service
                .list_orders(&context.actor, list_query())
                .await
                .map(|_| ()),
            context
                .service
                .order_availability(&context.actor, order_id)
                .await
                .map(|_| ()),
        ];
        for (index, result) in results.into_iter().enumerate() {
            if allowed {
                assert_eq!(result, Ok(()), "{role:?} read {index}");
            } else {
                assert_eq!(
                    result,
                    Err(ProductionApplicationError::Forbidden),
                    "{role:?} read {index}"
                );
            }
        }
    }
}

// --- Criação, edição, especificação e planejamento (T017) ---

#[tokio::test]
async fn create_uses_the_session_tenant_and_author() {
    let context = context(Role::ProductionManager);
    let variant_id = VariantId(Uuid::new_v4());
    let record = ok(
        context
            .service
            .create_order(
                &context.actor,
                Some(Uuid::new_v4()),
                create_input(variant_id, 50),
            )
            .await,
        "create",
    );
    assert_eq!(record.order.status, ProductionOrderStatus::Draft);
    assert_eq!(record.order.variant_id, variant_id);
    assert_eq!(record.order.quantity.value(), 50);
    assert_eq!(
        record.order.due_date.map(|date| date.to_string()),
        Some("2027-01-31".to_owned())
    );
    assert_eq!(
        record.order.note.as_ref().map(|note| note.as_str()),
        Some("Coleção verão")
    );
    assert_eq!(record.created.user_id, context.actor.user_id);
    let orders = lock(&context.repository.orders);
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].0, context.tenant_id);
}

#[tokio::test]
async fn create_validates_input_after_authorization_and_before_the_repository() {
    let context = context(Role::ProductionManager);
    let variant = VariantId(Uuid::new_v4());
    let invalid = [
        create_input(variant, 0),
        create_input(variant, -1),
        create_input(variant, 1_000_001),
        CreateOrderInput {
            due_date: Some("2027-02-30".to_owned()),
            ..create_input(variant, 1)
        },
        CreateOrderInput {
            due_date: Some("1999-12-31".to_owned()),
            ..create_input(variant, 1)
        },
        CreateOrderInput {
            note: Some(String::new()),
            ..create_input(variant, 1)
        },
        CreateOrderInput {
            note: Some(" nota".to_owned()),
            ..create_input(variant, 1)
        },
        CreateOrderInput {
            note: Some("x".repeat(1_001)),
            ..create_input(variant, 1)
        },
    ];
    for input in invalid {
        assert_eq!(
            context
                .service
                .create_order(&context.actor, Some(Uuid::new_v4()), input.clone())
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Validation),
            "{input:?}"
        );
    }
    assert_eq!(
        context
            .service
            .create_order(&context.actor, None, create_input(variant, 1))
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Validation),
        "missing idempotency key"
    );
    assert_eq!(context.repository.calls(), 0);

    let auditor = self::context(Role::Auditor);
    assert_eq!(
        auditor
            .service
            .create_order(&auditor.actor, None, create_input(variant, 0))
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Forbidden)
    );
}

#[tokio::test]
async fn create_repeated_with_the_same_key_returns_the_original_order() {
    let context = context(Role::ProductionManager);
    let key = Some(Uuid::new_v4());
    let variant = VariantId(Uuid::new_v4());
    let first = ok(
        context
            .service
            .create_order(&context.actor, key, create_input(variant, 50))
            .await,
        "first",
    );
    let replay = ok(
        context
            .service
            .create_order(&context.actor, key, create_input(variant, 50))
            .await,
        "replay",
    );
    assert_eq!(replay, first);
    assert_eq!(
        context
            .service
            .create_order(&context.actor, key, create_input(variant, 51))
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::IdempotencyKeyReused
        ))
    );
    assert_eq!(lock(&context.repository.orders).len(), 1);
}

#[test]
fn idempotent_request_matches_numerically_and_by_every_field() {
    let variant = VariantId(Uuid::new_v4());
    let terms = OrderTerms {
        quantity: ok(crate::production::OrderQuantity::new(5), "quantity"),
        due_date: None,
        note: None,
    };
    let request = NewProductionOrder {
        id: ProductionOrderId(Uuid::new_v4()),
        idempotency_key: Uuid::new_v4(),
        variant_id: variant,
        terms: terms.clone(),
    };
    let order = ProductionOrder::draft(
        ProductionOrderId(Uuid::new_v4()),
        ok(OrderNumber::new(1), "number"),
        variant,
        terms,
        SpecificationRef {
            version_id: SpecificationVersionId(Uuid::new_v4()),
            version_number: 1,
        },
    );
    assert!(request.matches(&order));
    let other_variant = NewProductionOrder {
        variant_id: VariantId(Uuid::new_v4()),
        ..request.clone()
    };
    assert!(!other_variant.matches(&order));
    let other_note = NewProductionOrder {
        terms: OrderTerms {
            note: Some(ok(crate::production::OrderNote::new("Outra"), "note")),
            ..request.terms.clone()
        },
        ..request
    };
    assert!(!other_note.matches(&order));
}

#[tokio::test]
async fn update_refresh_and_plan_check_revision_and_state() {
    let context = context(Role::Owner);
    let order = created(&context).await;
    let id = order.order.id;
    let updated = ok(
        context
            .service
            .update_draft(&context.actor, id, update_input(1, 60))
            .await,
        "update",
    );
    assert_eq!(updated.order.revision, 2);
    assert_eq!(updated.order.quantity.value(), 60);
    assert_eq!(updated.order.due_date, None);
    assert_eq!(updated.order.note, None);
    assert_eq!(
        context
            .service
            .update_draft(&context.actor, id, update_input(1, 70))
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::StaleRevision
        ))
    );
    let refreshed = ok(
        context
            .service
            .refresh_specification(&context.actor, id, 2)
            .await,
        "refresh",
    );
    assert_eq!(refreshed.order.revision, 3);
    let planned = ok(
        context.service.plan_order(&context.actor, id, 3).await,
        "plan",
    );
    assert_eq!(planned.order.status, ProductionOrderStatus::Planned);
    assert_eq!(
        context
            .service
            .update_draft(&context.actor, id, update_input(4, 70))
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::InvalidTransition
        ))
    );
    assert_eq!(
        context
            .service
            .plan_order(&context.actor, id, 1)
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::InvalidTransition
        ))
    );
}

#[tokio::test]
async fn revision_must_be_a_positive_integer() {
    let context = context(Role::Owner);
    let id = ProductionOrderId(Uuid::new_v4());
    for revision in [0, -1, i64::from(u32::MAX) + 1] {
        assert_eq!(
            context
                .service
                .update_draft(&context.actor, id, update_input(revision, 5))
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Validation)
        );
        assert_eq!(
            context
                .service
                .refresh_specification(&context.actor, id, revision)
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Validation)
        );
        assert_eq!(
            context
                .service
                .plan_order(&context.actor, id, revision)
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Validation)
        );
    }
    assert_eq!(
        context
            .service
            .update_draft(&context.actor, id, update_input(1, 0))
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Validation)
    );
    assert_eq!(context.repository.calls(), 0);
}

#[tokio::test]
async fn repository_errors_are_mapped_without_changing_the_order() {
    let cases = [
        (
            ProductionRepositoryError::NotFound,
            ProductionApplicationError::NotFound,
        ),
        (
            ProductionRepositoryError::Storage,
            ProductionApplicationError::Storage,
        ),
        (
            ProductionRepositoryError::Conflict(ConflictKind::ArchivedVariant),
            ProductionApplicationError::Conflict(ConflictKind::ArchivedVariant),
        ),
        (
            ProductionRepositoryError::Conflict(ConflictKind::NoCurrentSpecification),
            ProductionApplicationError::Conflict(ConflictKind::NoCurrentSpecification),
        ),
        (
            ProductionRepositoryError::Domain(ProductionError::InvalidTransition),
            ProductionApplicationError::Conflict(ConflictKind::InvalidTransition),
        ),
        (
            ProductionRepositoryError::Domain(ProductionError::StaleRevision),
            ProductionApplicationError::Conflict(ConflictKind::StaleRevision),
        ),
        (
            ProductionRepositoryError::Domain(ProductionError::SpecificationNotCurrent),
            ProductionApplicationError::Conflict(ConflictKind::SpecificationNotCurrent),
        ),
        (
            ProductionRepositoryError::Domain(ProductionError::NoCurrentSpecification),
            ProductionApplicationError::Conflict(ConflictKind::NoCurrentSpecification),
        ),
        (
            ProductionRepositoryError::Domain(ProductionError::ArchivedVariant),
            ProductionApplicationError::Conflict(ConflictKind::ArchivedVariant),
        ),
        (
            ProductionRepositoryError::Domain(ProductionError::Validation),
            ProductionApplicationError::Validation,
        ),
        (
            ProductionRepositoryError::Domain(ProductionError::Overflow),
            ProductionApplicationError::Storage,
        ),
    ];
    for (repository_error, expected) in cases {
        let context = context(Role::ProductionManager);
        let order = created(&context).await;
        *lock(&context.repository.fail_with) = Some(repository_error);
        assert_eq!(
            context
                .service
                .plan_order(&context.actor, order.order.id, 1)
                .await
                .map(|_| ()),
            Err(expected),
            "{repository_error:?}"
        );
        let unchanged = ok(
            context
                .service
                .get_order(&context.actor, order.order.id)
                .await,
            "get",
        );
        assert_eq!(unchanged, order);
    }
}

// --- Liberação e disponibilidade (T026) ---

#[tokio::test]
async fn release_conflicts_are_passed_through() {
    for kind in [
        ConflictKind::ArchivedVariant,
        ConflictKind::InactiveReference,
        ConflictKind::NoStandardCost,
        ConflictKind::InsufficientAvailability,
        ConflictKind::InvalidTransition,
    ] {
        let context = context(Role::ProductionManager);
        let order_id = seeded(&context);
        *lock(&context.repository.fail_with) = Some(ProductionRepositoryError::Conflict(kind));
        assert_eq!(
            context
                .service
                .release_order(&context.actor, order_id)
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Conflict(kind))
        );
    }
}

#[tokio::test]
async fn repeated_release_returns_the_order_without_reserving_again() {
    let context = context(Role::ProductionManager);
    let order = created(&context).await;
    let id = order.order.id;
    ok(
        context.service.plan_order(&context.actor, id, 1).await,
        "plan",
    );
    let first = ok(
        context.service.release_order(&context.actor, id).await,
        "release",
    );
    let again = ok(
        context.service.release_order(&context.actor, id).await,
        "release again",
    );
    assert_eq!(again, first);
    assert_eq!(first.order.status, ProductionOrderStatus::Released);
    assert_eq!(*lock(&context.repository.reservations_made), 1);
}

fn availability_line(
    material: MaterialId,
    required: &str,
    on_hand: &str,
    reserved_total: &str,
    reserved_for_order: &str,
) -> AvailabilitySourceLine {
    AvailabilitySourceLine {
        material_id: material,
        required_quantity: dec(required),
        on_hand: dec(on_hand),
        reserved_total: dec(reserved_total),
        reserved_for_order: dec(reserved_for_order),
    }
}

#[tokio::test]
async fn availability_reports_shortage_and_releasable_for_planned_orders() {
    let context = context(Role::Auditor);
    let order_id = ProductionOrderId(Uuid::new_v4());
    let fabric = MaterialId(Uuid::new_v4());
    let button = MaterialId(Uuid::new_v4());
    *lock(&context.repository.availability) = Some(OrderAvailabilitySource {
        order_id,
        status: ProductionOrderStatus::Planned,
        materials: vec![
            availability_line(fabric, "65.625", "100", "40", "0"),
            availability_line(button, "200", "1000", "0", "0"),
        ],
    });
    let view = ok(
        context
            .service
            .order_availability(&context.actor, order_id)
            .await,
        "availability",
    );
    assert_eq!(view.order_id, order_id);
    assert_eq!(view.status, ProductionOrderStatus::Planned);
    assert!(!view.releasable);
    let fabric_line = &view.materials[0];
    assert_eq!(fabric_line.material_id, fabric);
    assert_eq!(fabric_line.reserved_by_others, dec("40"));
    assert_eq!(fabric_line.reserved_for_order, dec("0"));
    assert_eq!(fabric_line.available_for_order, dec("60"));
    assert_eq!(fabric_line.shortage, dec("5.625"));
    assert_eq!(view.materials[1].shortage, Decimal::ZERO);
    assert_eq!(view.materials[1].available_for_order, dec("1000"));
}

#[tokio::test]
async fn availability_counts_the_own_reservation_and_negative_balance() {
    let context = context(Role::ProductionManager);
    let order_id = ProductionOrderId(Uuid::new_v4());
    let fabric = MaterialId(Uuid::new_v4());
    let thread = MaterialId(Uuid::new_v4());
    *lock(&context.repository.availability) = Some(OrderAvailabilitySource {
        order_id,
        status: ProductionOrderStatus::Released,
        materials: vec![
            availability_line(fabric, "65.625", "70", "65.625", "65.625"),
            availability_line(thread, "2", "-3", "0", "0"),
        ],
    });
    let view = ok(
        context
            .service
            .order_availability(&context.actor, order_id)
            .await,
        "availability",
    );
    assert_eq!(view.materials[0].reserved_by_others, Decimal::ZERO);
    assert_eq!(view.materials[0].available_for_order, dec("70"));
    assert_eq!(view.materials[0].shortage, Decimal::ZERO);
    assert_eq!(view.materials[1].available_for_order, dec("-3"));
    assert_eq!(view.materials[1].shortage, dec("5"));
    assert!(!view.releasable);
}

#[tokio::test]
async fn availability_of_draft_or_cancelled_orders_is_not_planned() {
    for status in [
        ProductionOrderStatus::Draft,
        ProductionOrderStatus::Cancelled,
    ] {
        let context = context(Role::ProductionManager);
        let order_id = ProductionOrderId(Uuid::new_v4());
        *lock(&context.repository.availability) = Some(OrderAvailabilitySource {
            order_id,
            status,
            materials: Vec::new(),
        });
        assert_eq!(
            context
                .service
                .order_availability(&context.actor, order_id)
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Conflict(
                ConflictKind::NotPlanned
            )),
            "{status:?}"
        );
    }
}

// --- Cancelamento (T037) ---

#[tokio::test]
async fn cancel_validates_the_reason_and_is_idempotent() {
    let context = context(Role::Administrator);
    let order = created(&context).await;
    let id = order.order.id;
    for reason in ["", " motivo", "motivo ", &"x".repeat(501)] {
        assert_eq!(
            context
                .service
                .cancel_order(&context.actor, id, reason)
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Validation),
            "{reason:?}"
        );
    }
    let cancelled = ok(
        context
            .service
            .cancel_order(&context.actor, id, "Pedido desistido")
            .await,
        "cancel",
    );
    assert_eq!(cancelled.order.status, ProductionOrderStatus::Cancelled);
    assert_eq!(
        cancelled
            .order
            .cancellation_reason
            .as_ref()
            .map(|reason| reason.as_str()),
        Some("Pedido desistido")
    );
    let again = ok(
        context
            .service
            .cancel_order(&context.actor, id, "Outro motivo")
            .await,
        "cancel again",
    );
    assert_eq!(again, cancelled);
    assert_eq!(*lock(&context.repository.reservations_released), 1);
}

// --- Lista (T043) ---

#[tokio::test]
async fn list_validates_pagination_dates_and_status() {
    let context = context(Role::Auditor);
    let invalid = [
        OrderListQuery {
            limit: 101,
            ..list_query()
        },
        OrderListQuery {
            limit: 0,
            ..list_query()
        },
        OrderListQuery {
            offset: 10_001,
            ..list_query()
        },
        OrderListQuery {
            due_from: Some("2027-02-01".to_owned()),
            due_to: Some("2027-01-31".to_owned()),
            ..list_query()
        },
        OrderListQuery {
            due_from: Some("2027-13-01".to_owned()),
            ..list_query()
        },
        OrderListQuery {
            status: Some("archived".to_owned()),
            ..list_query()
        },
    ];
    for query in invalid {
        assert_eq!(
            context
                .service
                .list_orders(&context.actor, query.clone())
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Validation),
            "{query:?}"
        );
    }
    assert_eq!(context.repository.calls(), 0);
}

#[tokio::test]
async fn list_passes_the_parsed_filter_to_the_repository() {
    let context = context(Role::ProductionManager);
    let variant = VariantId(Uuid::new_v4());
    let orders = ok(
        context
            .service
            .list_orders(
                &context.actor,
                OrderListQuery {
                    status: Some("planned".to_owned()),
                    variant_id: Some(variant),
                    due_from: Some("2027-01-01".to_owned()),
                    due_to: Some("2027-01-01".to_owned()),
                    limit: 10,
                    offset: 20,
                },
            )
            .await,
        "list",
    );
    assert!(orders.is_empty());
    let filter = lock(&context.repository.filter)
        .clone()
        .unwrap_or_else(|| panic!("filter must be received"));
    assert_eq!(filter.status, Some(ProductionOrderStatus::Planned));
    assert_eq!(filter.variant_id, Some(variant));
    assert_eq!(
        filter.due_from.map(|date| date.to_string()),
        Some("2027-01-01".to_owned())
    );
    assert_eq!(
        filter.due_to.map(|date| date.to_string()),
        Some("2027-01-01".to_owned())
    );
    assert_eq!((filter.limit, filter.offset), (10, 20));
}

// --- Execução da ordem e das operações (Ciclo 21, T012) ---

const OPERATIONS: usize = 2;

/// Ordem liberada com duas operações pendentes, inserida direto no fake.
fn seeded_released(context: &Context, tenant_id: TenantId) -> ProductionOrderRecord {
    let mut order = ProductionOrder::draft(
        ProductionOrderId(Uuid::new_v4()),
        ok(OrderNumber::new(1), "number"),
        VariantId(Uuid::new_v4()),
        OrderTerms {
            quantity: ok(crate::production::OrderQuantity::new(5), "quantity"),
            due_date: None,
            note: None,
        },
        SpecificationRef {
            version_id: SpecificationVersionId(Uuid::new_v4()),
            version_number: 1,
        },
    );
    order.status = ProductionOrderStatus::Released;
    order.operations = (1..=OPERATIONS)
        .map(|position| PlannedOperation {
            sequence: u32::try_from(position * 10).unwrap_or(10),
            name: format!("Operação {position}"),
            work_center_id: WorkCenterId(Uuid::new_v4()),
            machine_id: None,
            setup_minutes: Decimal::ZERO,
            per_unit_minutes: Decimal::ONE,
            planned_minutes: Decimal::from(5),
            status: OperationStatus::Pending,
        })
        .collect();
    let record = ProductionOrderRecord {
        order,
        operation_ids: (0..OPERATIONS)
            .map(|_| ProductionOperationId(Uuid::new_v4()))
            .collect(),
        reservations: Vec::new(),
        created: stamp(context.actor.user_id),
        planned: Some(stamp(context.actor.user_id)),
        released: Some(stamp(context.actor.user_id)),
        cancelled: None,
        started: None,
        pauses: Vec::new(),
        operation_execution: vec![OperationExecution::default(); OPERATIONS],
        completion: None,
        closing: None,
        good_quantity: 0,
        scrap_quantity: 0,
    };
    lock(&context.repository.orders).push((tenant_id, Uuid::new_v4(), record.clone()));
    record
}

#[tokio::test]
async fn managers_start_pause_and_resume_orders_recording_who_and_why() {
    for role in MANAGERS {
        let context = context(role);
        let seeded = seeded_released(&context, context.tenant_id);
        let id = seeded.order.id;
        let started = ok(
            context.service.start_order(&context.actor, id).await,
            "start",
        );
        assert_eq!(started.order.status, ProductionOrderStatus::InProgress);
        assert_eq!(started.started, Some(stamp(context.actor.user_id)));
        let paused = ok(
            context
                .service
                .pause_order(&context.actor, id, "Falta de energia")
                .await,
            "pause",
        );
        assert_eq!(paused.order.status, ProductionOrderStatus::Paused);
        assert_eq!(paused.pauses.len(), 1);
        assert_eq!(paused.pauses[0].reason.as_str(), "Falta de energia");
        assert_eq!(paused.pauses[0].resumed, None);
        let resumed = ok(
            context.service.resume_order(&context.actor, id).await,
            "resume",
        );
        assert_eq!(resumed.order.status, ProductionOrderStatus::InProgress);
        assert_eq!(
            resumed.pauses[0].resumed,
            Some(stamp(context.actor.user_id))
        );
        assert_eq!(context.repository.writes(), 3, "{role:?}");
    }
}

#[tokio::test]
async fn repeating_an_execution_transition_writes_nothing() {
    let context = context(Role::Owner);
    let id = seeded_released(&context, context.tenant_id).order.id;
    ok(
        context.service.start_order(&context.actor, id).await,
        "start",
    );
    ok(
        context.service.start_order(&context.actor, id).await,
        "repeat start",
    );
    ok(
        context
            .service
            .pause_order(&context.actor, id, "Almoço")
            .await,
        "pause",
    );
    let repeated = ok(
        context
            .service
            .pause_order(&context.actor, id, "Outro motivo")
            .await,
        "repeat pause",
    );
    assert_eq!(repeated.pauses.len(), 1);
    assert_eq!(repeated.pauses[0].reason.as_str(), "Almoço");
    ok(
        context.service.resume_order(&context.actor, id).await,
        "resume",
    );
    ok(
        context.service.resume_order(&context.actor, id).await,
        "repeat resume",
    );
    assert_eq!(context.repository.writes(), 3);
}

#[tokio::test]
async fn execution_requires_manage_permission() {
    for role in ALL_ROLES
        .into_iter()
        .filter(|role| !MANAGERS.contains(role))
    {
        let context = context(role);
        let seeded = seeded_released(&context, context.tenant_id);
        let id = seeded.order.id;
        let operation = seeded.operation_ids[0];
        assert_eq!(
            context
                .service
                .start_order(&context.actor, id)
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(
            context
                .service
                .pause_order(&context.actor, id, "")
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(
            context
                .service
                .resume_order(&context.actor, id)
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(
            context
                .service
                .change_operation_status(&context.actor, id, operation, OperationTransition::Start)
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(context.repository.calls(), 0, "{role:?}");
    }
}

#[tokio::test]
async fn pause_reason_is_validated_before_looking_up_the_order() {
    let context = context(Role::ProductionManager);
    for reason in ["", " pontas", &"x".repeat(501)] {
        assert_eq!(
            context
                .service
                .pause_order(&context.actor, ProductionOrderId(Uuid::new_v4()), reason)
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Validation),
            "{reason:?}"
        );
    }
    assert_eq!(context.repository.calls(), 0);
}

#[tokio::test]
async fn orders_and_operations_of_another_tenant_are_not_found() {
    let context = context(Role::Owner);
    let foreign = seeded_released(&context, TenantId(Uuid::new_v4()));
    let id = foreign.order.id;
    for result in [
        context
            .service
            .start_order(&context.actor, id)
            .await
            .map(|_| ()),
        context
            .service
            .pause_order(&context.actor, id, "Motivo")
            .await
            .map(|_| ()),
        context
            .service
            .resume_order(&context.actor, id)
            .await
            .map(|_| ()),
        context
            .service
            .change_operation_status(
                &context.actor,
                id,
                foreign.operation_ids[0],
                OperationTransition::Start,
            )
            .await
            .map(|_| ()),
    ] {
        assert_eq!(result, Err(ProductionApplicationError::NotFound));
    }
    // Operação de outra ordem (do próprio tenant) também não existe nesta ordem.
    let own = seeded_released(&context, context.tenant_id);
    ok(
        context
            .service
            .start_order(&context.actor, own.order.id)
            .await,
        "start",
    );
    assert_eq!(
        context
            .service
            .change_operation_status(
                &context.actor,
                own.order.id,
                foreign.operation_ids[0],
                OperationTransition::Start,
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::NotFound)
    );
}

#[tokio::test]
async fn operation_transitions_return_the_operation_with_its_stamps() {
    let context = context(Role::ProductionManager);
    let seeded = seeded_released(&context, context.tenant_id);
    let id = seeded.order.id;
    let operation = seeded.operation_ids[1];
    assert_eq!(
        context
            .service
            .change_operation_status(&context.actor, id, operation, OperationTransition::Start)
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::OrderNotInProgress
        ))
    );
    ok(
        context.service.start_order(&context.actor, id).await,
        "start",
    );
    let started = ok(
        context
            .service
            .change_operation_status(&context.actor, id, operation, OperationTransition::Start)
            .await,
        "operation start",
    );
    assert_eq!(started.id, operation);
    assert_eq!(started.operation.status, OperationStatus::InProgress);
    assert_eq!(
        started.execution.started,
        Some(stamp(context.actor.user_id))
    );
    assert_eq!(started.execution.completed, None);
    assert_eq!(
        context
            .service
            .change_operation_status(
                &context.actor,
                id,
                seeded.operation_ids[0],
                OperationTransition::Pause,
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::InvalidTransition
        ))
    );
    let writes = context.repository.writes();
    ok(
        context
            .service
            .change_operation_status(&context.actor, id, operation, OperationTransition::Start)
            .await,
        "repeat",
    );
    assert_eq!(context.repository.writes(), writes);
    let completed = ok(
        context
            .service
            .change_operation_status(&context.actor, id, operation, OperationTransition::Complete)
            .await,
        "complete",
    );
    assert_eq!(completed.operation.status, OperationStatus::Completed);
    assert_eq!(
        completed.execution.completed,
        Some(stamp(context.actor.user_id))
    );
}

// --- Consumo de material e estorno (Ciclo 21, US2, T018) ---

/// Ordem em andamento com um material de 65,625 m reservados e 100 m em estoque.
fn consumption_context(role: Role) -> (Context, ProductionOrderId, MaterialId) {
    let context = context(role);
    let mut record = seeded_released(&context, context.tenant_id);
    let id = record.order.id;
    {
        let mut orders = lock(&context.repository.orders);
        if let Some((_, _, stored)) = orders
            .iter_mut()
            .find(|(_, _, stored)| stored.order.id == id)
        {
            if let Err(error) = stored.order.start() {
                panic!("start must succeed: {error}");
            }
            record = stored.clone();
        }
    }
    assert_eq!(record.order.status, ProductionOrderStatus::InProgress);
    let material = MaterialId(Uuid::new_v4());
    lock(&context.repository.stock).push((
        context.tenant_id,
        material,
        FakeStock {
            active: true,
            on_hand: dec("100"),
            reserved_for_order: dec("65.625"),
            reserved_total: dec("65.625"),
        },
    ));
    (context, id, material)
}

fn consumption(
    material: MaterialId,
    quantity: &str,
    reason: Option<&str>,
) -> MaterialConsumptionInput {
    MaterialConsumptionInput {
        material_id: material,
        quantity: quantity.to_owned(),
        unit_code: "m".to_owned(),
        reason: reason.map(ToOwned::to_owned),
        is_rework: false,
    }
}

#[tokio::test]
async fn consumption_takes_the_reservation_first_and_the_excess_needs_a_reason() {
    for role in MANAGERS {
        let (context, order, material) = consumption_context(role);
        let first = ok(
            context
                .service
                .record_material_consumption(
                    &context.actor,
                    order,
                    Some(Uuid::new_v4()),
                    consumption(material, "60", None),
                )
                .await,
            "first consumption",
        );
        assert_eq!(first.from_reservation, dec("60"));
        assert_eq!(first.over_planned, Decimal::ZERO);
        assert_eq!(first.unit, UnitOfMeasure::Meter);
        assert_eq!(
            context
                .service
                .record_material_consumption(
                    &context.actor,
                    order,
                    Some(Uuid::new_v4()),
                    consumption(material, "10", None),
                )
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Conflict(
                ConflictKind::ReasonRequired
            ))
        );
        let second = ok(
            context
                .service
                .record_material_consumption(
                    &context.actor,
                    order,
                    Some(Uuid::new_v4()),
                    consumption(material, "10", Some("Tecido com defeito")),
                )
                .await,
            "second consumption",
        );
        assert_eq!(second.from_reservation, dec("5.625"));
        assert_eq!(second.over_planned, dec("4.375"));
        assert_eq!(
            second.reason.as_ref().map(ExecutionReason::as_str),
            Some("Tecido com defeito")
        );
        assert_eq!(
            context
                .service
                .record_material_consumption(
                    &context.actor,
                    order,
                    Some(Uuid::new_v4()),
                    consumption(material, "40", Some("Mais")),
                )
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Conflict(
                ConflictKind::InsufficientAvailability
            ))
        );
        assert_eq!(context.repository.writes(), 2, "{role:?}");
    }
}

#[tokio::test]
async fn consumption_validates_the_body_then_the_key_then_the_order() {
    let (context, order, material) = consumption_context(Role::Owner);
    for input in [
        consumption(material, "0", None),
        consumption(material, "-1", None),
        consumption(material, "1.0000001", None),
        consumption(material, "abc", None),
        consumption(material, "1e3", None),
        consumption(material, "", None),
        consumption(material, "1", Some("")),
        consumption(material, "1", Some(" pontas")),
        MaterialConsumptionInput {
            unit_code: "parsec".to_owned(),
            ..consumption(material, "1", None)
        },
    ] {
        assert_eq!(
            context
                .service
                .record_material_consumption(&context.actor, order, None, input.clone())
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Validation),
            "{input:?}"
        );
        assert_eq!(
            context
                .service
                .record_material_consumption(
                    &context.actor,
                    ProductionOrderId(Uuid::new_v4()),
                    Some(Uuid::new_v4()),
                    input.clone(),
                )
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Validation),
            "{input:?}"
        );
    }
    assert_eq!(
        context
            .service
            .record_material_consumption(
                &context.actor,
                order,
                None,
                consumption(material, "1", None),
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Validation)
    );
    assert_eq!(context.repository.calls(), 0);
    assert_eq!(
        context
            .service
            .record_material_consumption(
                &context.actor,
                ProductionOrderId(Uuid::new_v4()),
                Some(Uuid::new_v4()),
                consumption(material, "1", None),
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::NotFound)
    );
    assert_eq!(
        context
            .service
            .record_material_consumption(
                &context.actor,
                order,
                Some(Uuid::new_v4()),
                consumption(MaterialId(Uuid::new_v4()), "1", None),
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::NotFound)
    );
    for role in ALL_ROLES
        .into_iter()
        .filter(|role| !MANAGERS.contains(role))
    {
        let (context, order, material) = consumption_context(role);
        assert_eq!(
            context
                .service
                .record_material_consumption(
                    &context.actor,
                    order,
                    None,
                    consumption(material, "0", None),
                )
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(
            context
                .service
                .reverse_entry(
                    &context.actor,
                    order,
                    EntryKind::MaterialConsumption,
                    Uuid::new_v4(),
                    None,
                    "",
                )
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Forbidden),
            "{role:?}"
        );
    }
}

#[tokio::test]
async fn consumption_replays_the_same_key_and_rejects_different_data() {
    let (context, order, material) = consumption_context(Role::ProductionManager);
    let key = Uuid::new_v4();
    let first = ok(
        context
            .service
            .record_material_consumption(
                &context.actor,
                order,
                Some(key),
                consumption(material, "10.50", None),
            )
            .await,
        "first",
    );
    let replay = ok(
        context
            .service
            .record_material_consumption(
                &context.actor,
                order,
                Some(key),
                consumption(material, "10.5", None),
            )
            .await,
        "replay",
    );
    assert_eq!(replay, first);
    assert_eq!(context.repository.writes(), 1);
    for different in [
        consumption(material, "11", None),
        consumption(material, "10.5", Some("Outro")),
        MaterialConsumptionInput {
            is_rework: true,
            ..consumption(material, "10.5", None)
        },
        MaterialConsumptionInput {
            unit_code: "cm".to_owned(),
            ..consumption(material, "1050", None)
        },
    ] {
        assert_eq!(
            context
                .service
                .record_material_consumption(&context.actor, order, Some(key), different.clone())
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Conflict(
                ConflictKind::IdempotencyKeyReused
            )),
            "{different:?}"
        );
    }
    assert_eq!(context.repository.writes(), 1);
}

#[tokio::test]
async fn consumption_requires_an_order_in_progress_and_an_active_material() {
    let (context, order, material) = consumption_context(Role::Owner);
    ok(
        context
            .service
            .pause_order(&context.actor, order, "Parada")
            .await,
        "pause",
    );
    assert_eq!(
        context
            .service
            .record_material_consumption(
                &context.actor,
                order,
                Some(Uuid::new_v4()),
                consumption(material, "1", None),
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::OrderNotInProgress
        ))
    );
    let released = seeded_released(&context, context.tenant_id);
    assert_eq!(
        context
            .service
            .record_material_consumption(
                &context.actor,
                released.order.id,
                Some(Uuid::new_v4()),
                consumption(material, "1", None),
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::OrderNotInProgress
        ))
    );
    ok(
        context.service.resume_order(&context.actor, order).await,
        "resume",
    );
    if let Some((_, _, stock)) = lock(&context.repository.stock).first_mut() {
        stock.active = false;
    }
    assert_eq!(
        context
            .service
            .record_material_consumption(
                &context.actor,
                order,
                Some(Uuid::new_v4()),
                consumption(material, "1", None),
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::InactiveReference
        ))
    );
}

#[tokio::test]
async fn consumption_is_reversed_once_with_a_reason_and_a_key() {
    let (context, order, material) = consumption_context(Role::Administrator);
    let recorded = ok(
        context
            .service
            .record_material_consumption(
                &context.actor,
                order,
                Some(Uuid::new_v4()),
                consumption(material, "60", None),
            )
            .await,
        "consumption",
    );
    let entry = recorded.header.id;
    for (key, reason) in [
        (None, "Lançado errado"),
        (Some(Uuid::new_v4()), ""),
        (None, ""),
    ] {
        assert_eq!(
            context
                .service
                .reverse_entry(
                    &context.actor,
                    order,
                    EntryKind::MaterialConsumption,
                    entry,
                    key,
                    reason,
                )
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Validation)
        );
    }
    let key = Uuid::new_v4();
    let reversed = ok(
        context
            .service
            .reverse_entry(
                &context.actor,
                order,
                EntryKind::MaterialConsumption,
                entry,
                Some(key),
                "Lançado errado",
            )
            .await,
        "reverse",
    );
    let ProductionEntryRecord::MaterialConsumption(reversed) = reversed else {
        panic!("consumption expected");
    };
    let reversal = reversed
        .header
        .reversal
        .clone()
        .unwrap_or_else(|| panic!("reversal must be recorded"));
    assert_eq!(reversal.reason.as_str(), "Lançado errado");
    assert_eq!(reversal.reversed, stamp(context.actor.user_id));
    assert!(reversed.return_movement_id.is_some());
    let writes = context.repository.writes();
    let replay = ok(
        context
            .service
            .reverse_entry(
                &context.actor,
                order,
                EntryKind::MaterialConsumption,
                entry,
                Some(key),
                "Lançado errado",
            )
            .await,
        "replay",
    );
    assert_eq!(replay, ProductionEntryRecord::MaterialConsumption(reversed));
    assert_eq!(context.repository.writes(), writes);
    assert_eq!(
        context
            .service
            .reverse_entry(
                &context.actor,
                order,
                EntryKind::MaterialConsumption,
                entry,
                Some(key),
                "Outro motivo",
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::IdempotencyKeyReused
        ))
    );
    assert_eq!(
        context
            .service
            .reverse_entry(
                &context.actor,
                order,
                EntryKind::MaterialConsumption,
                entry,
                Some(Uuid::new_v4()),
                "De novo",
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::AlreadyReversed
        ))
    );
    assert_eq!(
        context
            .service
            .reverse_entry(
                &context.actor,
                order,
                EntryKind::MaterialConsumption,
                Uuid::new_v4(),
                Some(Uuid::new_v4()),
                "Inexistente",
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::NotFound)
    );
}

#[tokio::test]
async fn entry_lists_validate_pagination_and_allow_auditors() {
    let (context, order, _) = consumption_context(Role::Auditor);
    for (limit, offset) in [(0, 0), (101, 0), (10, 10_001)] {
        assert_eq!(
            context
                .service
                .list_entries(
                    &context.actor,
                    order,
                    EntryKind::MaterialConsumption,
                    limit,
                    offset,
                )
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Validation)
        );
    }
    assert_eq!(context.repository.calls(), 0);
    let entries = ok(
        context
            .service
            .list_entries(
                &context.actor,
                order,
                EntryKind::MaterialConsumption,
                100,
                10_000,
            )
            .await,
        "list",
    );
    assert!(entries.is_empty());
    assert_eq!(
        *lock(&context.repository.page),
        Some(EntryPage {
            limit: 100,
            offset: 10_000
        })
    );
    assert_eq!(
        context
            .service
            .list_entries(
                &context.actor,
                ProductionOrderId(Uuid::new_v4()),
                EntryKind::MaterialConsumption,
                10,
                0,
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::NotFound)
    );
}

// --- Mão de obra e máquina (Ciclo 21, US3, T024) ---

struct TimeContext {
    context: Context,
    order: ProductionOrderRecord,
    employee: EmployeeId,
    machine: MachineId,
}

/// Ordem em andamento com a operação 0 iniciada, um colaborador e uma máquina do centro dela.
async fn time_context(role: Role) -> TimeContext {
    let context = context(role);
    let seeded = seeded_released(&context, context.tenant_id);
    let id = seeded.order.id;
    {
        let mut orders = lock(&context.repository.orders);
        if let Some((_, _, stored)) = orders.iter_mut().find(|(_, _, s)| s.order.id == id) {
            let started = stored.order.start().and_then(|_| {
                stored
                    .order
                    .transition_operation(0, OperationTransition::Start)
            });
            if let Err(error) = started {
                panic!("start must succeed: {error}");
            }
        }
    }
    let order = lock(&context.repository.orders)
        .iter()
        .find(|(_, _, s)| s.order.id == id)
        .map(|(_, _, s)| s.clone())
        .unwrap_or_else(|| panic!("order must exist"));
    let employee = EmployeeId(Uuid::new_v4());
    let machine = MachineId(Uuid::new_v4());
    lock(&context.repository.employees).push((context.tenant_id, employee, true));
    lock(&context.repository.machines).push((
        context.tenant_id,
        machine,
        order.order.operations[0].work_center_id,
        true,
    ));
    TimeContext {
        context,
        order,
        employee,
        machine,
    }
}

fn time_input(
    operation: ProductionOperationId,
    resource: Uuid,
    hours: &str,
    date: &str,
) -> TimeEntryInput {
    TimeEntryInput {
        operation_id: operation,
        resource_id: resource,
        hours: hours.to_owned(),
        work_date: date.to_owned(),
        is_rework: false,
    }
}

#[tokio::test]
async fn labor_and_machine_entries_snapshot_the_rate_availability() {
    let time = time_context(Role::ProductionManager).await;
    let context = &time.context;
    let order = time.order.order.id;
    let operation = time.order.operation_ids[0];
    let labor = ok(
        context
            .service
            .record_labor_entry(
                &context.actor,
                order,
                Some(Uuid::new_v4()),
                time_input(operation, time.employee.0, "2.5", "2026-12-16"),
            )
            .await,
        "labor",
    );
    assert_eq!(labor.resource, TimeResource::Employee(time.employee));
    assert_eq!(labor.hours.value(), dec("2.5"));
    assert_eq!(labor.work_date.to_string(), "2026-12-16");
    assert!(!labor.has_rate);
    *lock(&context.repository.rated) = true;
    let machine = ok(
        context
            .service
            .record_machine_entry(
                &context.actor,
                order,
                Some(Uuid::new_v4()),
                TimeEntryInput {
                    is_rework: true,
                    ..time_input(operation, time.machine.0, "1", "2026-12-16")
                },
            )
            .await,
        "machine",
    );
    assert!(machine.has_rate && machine.is_rework);
    assert_eq!(
        machine.work_center_id,
        time.order.order.operations[0].work_center_id
    );
    let reversed = ok(
        context
            .service
            .reverse_entry(
                &context.actor,
                order,
                EntryKind::Labor,
                labor.header.id,
                Some(Uuid::new_v4()),
                "Colaborador errado",
            )
            .await,
        "reverse labor",
    );
    assert!(reversed.header().reversal.is_some());
    assert_eq!(
        context
            .service
            .reverse_entry(
                &context.actor,
                order,
                EntryKind::Machine,
                labor.header.id,
                Some(Uuid::new_v4()),
                "Tipo errado",
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::NotFound)
    );
}

#[tokio::test]
async fn time_entries_validate_hours_dates_and_keys_before_the_order() {
    let time = time_context(Role::Owner).await;
    let context = &time.context;
    let operation = time.order.operation_ids[0];
    for (hours, date) in [
        ("0", "2026-12-16"),
        ("24.0001", "2026-12-16"),
        ("1.00001", "2026-12-16"),
        ("-1", "2026-12-16"),
        ("abc", "2026-12-16"),
        ("1", "2026-13-01"),
        ("1", "16/12/2026"),
        ("1", ""),
    ] {
        for result in [
            context
                .service
                .record_labor_entry(
                    &context.actor,
                    ProductionOrderId(Uuid::new_v4()),
                    Some(Uuid::new_v4()),
                    time_input(operation, time.employee.0, hours, date),
                )
                .await
                .map(|_| ()),
            context
                .service
                .record_machine_entry(
                    &context.actor,
                    ProductionOrderId(Uuid::new_v4()),
                    Some(Uuid::new_v4()),
                    time_input(operation, time.machine.0, hours, date),
                )
                .await
                .map(|_| ()),
        ] {
            assert_eq!(
                result,
                Err(ProductionApplicationError::Validation),
                "{hours} {date}"
            );
        }
    }
    assert_eq!(
        context
            .service
            .record_labor_entry(
                &context.actor,
                time.order.order.id,
                None,
                time_input(operation, time.employee.0, "1", "2026-12-16"),
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Validation)
    );
    assert_eq!(context.repository.calls(), 0);
    for role in ALL_ROLES
        .into_iter()
        .filter(|role| !MANAGERS.contains(role))
    {
        let time = time_context(role).await;
        assert_eq!(
            time.context
                .service
                .record_machine_entry(
                    &time.context.actor,
                    time.order.order.id,
                    None,
                    time_input(operation, time.machine.0, "0", ""),
                )
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Forbidden),
            "{role:?}"
        );
    }
}

#[tokio::test]
async fn time_entries_follow_order_operation_and_resource_rules() {
    let time = time_context(Role::Administrator).await;
    let context = &time.context;
    let order = time.order.order.id;
    let started = time.order.operation_ids[0];
    let pending = time.order.operation_ids[1];
    let labor = |operation, employee: EmployeeId| {
        context.service.record_labor_entry(
            &context.actor,
            order,
            Some(Uuid::new_v4()),
            time_input(operation, employee.0, "1", "2026-12-16"),
        )
    };
    assert_eq!(
        labor(pending, time.employee).await.map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::OperationNotStarted
        ))
    );
    assert_eq!(
        labor(ProductionOperationId(Uuid::new_v4()), time.employee)
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::NotFound)
    );
    assert_eq!(
        labor(started, EmployeeId(Uuid::new_v4())).await.map(|_| ()),
        Err(ProductionApplicationError::NotFound)
    );
    let inactive = EmployeeId(Uuid::new_v4());
    lock(&context.repository.employees).push((context.tenant_id, inactive, false));
    assert_eq!(
        labor(started, inactive).await.map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::InactiveReference
        ))
    );
    let elsewhere = MachineId(Uuid::new_v4());
    lock(&context.repository.machines).push((
        context.tenant_id,
        elsewhere,
        WorkCenterId(Uuid::new_v4()),
        true,
    ));
    assert_eq!(
        context
            .service
            .record_machine_entry(
                &context.actor,
                order,
                Some(Uuid::new_v4()),
                time_input(started, elsewhere.0, "1", "2026-12-16"),
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::MachineNotInWorkCenter
        ))
    );
    // Replay com a mesma chave e recusa de dados diferentes.
    let key = Uuid::new_v4();
    let input = time_input(started, time.employee.0, "1.5", "2026-12-16");
    let first = ok(
        context
            .service
            .record_labor_entry(&context.actor, order, Some(key), input.clone())
            .await,
        "first",
    );
    let replay = ok(
        context
            .service
            .record_labor_entry(&context.actor, order, Some(key), input.clone())
            .await,
        "replay",
    );
    assert_eq!(first, replay);
    assert_eq!(
        context
            .service
            .record_labor_entry(
                &context.actor,
                order,
                Some(key),
                TimeEntryInput {
                    hours: "2".to_owned(),
                    ..input
                },
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::IdempotencyKeyReused
        ))
    );
    ok(
        context
            .service
            .pause_order(&context.actor, order, "Parada")
            .await,
        "pause",
    );
    assert_eq!(
        labor(started, time.employee).await.map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::OrderNotInProgress
        ))
    );
}

// --- Perda de material e refugo (Ciclo 21, US4, T030) ---

fn loss(material: MaterialId, quantity: &str, reason: &str) -> MaterialLossInput {
    MaterialLossInput {
        material_id: material,
        quantity: quantity.to_owned(),
        unit_code: "m".to_owned(),
        reason: reason.to_owned(),
    }
}

#[tokio::test]
async fn material_loss_uses_only_free_availability_and_is_reversed_once() {
    let (context, order, material) = consumption_context(Role::ProductionManager);
    // 100 m em estoque, 65,625 m reservados: livres 34,375 m.
    assert_eq!(
        context
            .service
            .record_material_loss(
                &context.actor,
                order,
                Some(Uuid::new_v4()),
                loss(material, "35", "Rasgo"),
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::InsufficientAvailability
        ))
    );
    let recorded = ok(
        context
            .service
            .record_material_loss(
                &context.actor,
                order,
                Some(Uuid::new_v4()),
                loss(material, "2", "Rasgo no enfesto"),
            )
            .await,
        "loss",
    );
    assert_eq!(recorded.base_quantity, dec("2"));
    assert_eq!(recorded.reason.as_str(), "Rasgo no enfesto");
    let reversed = ok(
        context
            .service
            .reverse_entry(
                &context.actor,
                order,
                EntryKind::MaterialLoss,
                recorded.header.id,
                Some(Uuid::new_v4()),
                "Perda lançada errada",
            )
            .await,
        "reverse loss",
    );
    let ProductionEntryRecord::MaterialLoss(reversed) = reversed else {
        panic!("loss expected");
    };
    assert!(reversed.return_movement_id.is_some());
    assert_eq!(
        context
            .service
            .reverse_entry(
                &context.actor,
                order,
                EntryKind::MaterialLoss,
                recorded.header.id,
                Some(Uuid::new_v4()),
                "De novo",
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::AlreadyReversed
        ))
    );
}

#[tokio::test]
async fn loss_and_scrap_require_a_reason_and_valid_quantities() {
    let (context, order, material) = consumption_context(Role::Owner);
    for input in [
        loss(material, "2", ""),
        loss(material, "2", " x"),
        loss(material, "0", "Motivo"),
        loss(material, "1.0000001", "Motivo"),
    ] {
        assert_eq!(
            context
                .service
                .record_material_loss(&context.actor, order, Some(Uuid::new_v4()), input.clone())
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Validation),
            "{input:?}"
        );
    }
    for (quantity, reason) in [
        (0, "Motivo"),
        (1_000_001, "Motivo"),
        (-1, "Motivo"),
        (3, ""),
    ] {
        assert_eq!(
            context
                .service
                .record_scrap_entry(
                    &context.actor,
                    order,
                    Some(Uuid::new_v4()),
                    ScrapEntryInput {
                        operation_id: None,
                        quantity,
                        reason: reason.to_owned(),
                    },
                )
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Validation),
            "{quantity} {reason:?}"
        );
    }
    assert_eq!(
        context
            .service
            .record_scrap_entry(
                &context.actor,
                order,
                None,
                ScrapEntryInput {
                    operation_id: None,
                    quantity: 3,
                    reason: "Costura torta".to_owned(),
                },
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Validation)
    );
    assert_eq!(context.repository.calls(), 0);
}

#[tokio::test]
async fn scrap_records_pieces_with_an_optional_operation_of_the_order() {
    let (context, order, _) = consumption_context(Role::Administrator);
    let operation = lock(&context.repository.orders)
        .iter()
        .find(|(_, _, record)| record.order.id == order)
        .map(|(_, _, record)| record.operation_ids[1])
        .unwrap_or_else(|| panic!("order must exist"));
    let scrap = ok(
        context
            .service
            .record_scrap_entry(
                &context.actor,
                order,
                Some(Uuid::new_v4()),
                ScrapEntryInput {
                    operation_id: Some(operation),
                    quantity: 3,
                    reason: "Costura torta".to_owned(),
                },
            )
            .await,
        "scrap",
    );
    assert_eq!(scrap.quantity.value(), 3);
    assert_eq!(scrap.operation_id, Some(operation));
    assert_eq!(
        context
            .service
            .record_scrap_entry(
                &context.actor,
                order,
                Some(Uuid::new_v4()),
                ScrapEntryInput {
                    operation_id: Some(ProductionOperationId(Uuid::new_v4())),
                    quantity: 1,
                    reason: "Outra ordem".to_owned(),
                },
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::NotFound)
    );
    ok(
        context
            .service
            .reverse_entry(
                &context.actor,
                order,
                EntryKind::Scrap,
                scrap.header.id,
                Some(Uuid::new_v4()),
                "Peça recuperada",
            )
            .await,
        "reverse scrap",
    );
    ok(
        context
            .service
            .pause_order(&context.actor, order, "Parada")
            .await,
        "pause",
    );
    assert_eq!(
        context
            .service
            .record_scrap_entry(
                &context.actor,
                order,
                Some(Uuid::new_v4()),
                ScrapEntryInput {
                    operation_id: None,
                    quantity: 1,
                    reason: "Pausada".to_owned(),
                },
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::OrderNotInProgress
        ))
    );
}

// --- Uso de materiais (US5, T036/T038) ---

fn usage_source(context: &Context) -> (super::MaterialUsageSource, MaterialId, MaterialId) {
    use crate::inventory::reservation::{
        MaterialReservationRecord, MaterialReservationStatus, ReservationOrigin,
    };
    let mut record = seeded_released(context, context.tenant_id);
    let fabric = MaterialId(Uuid::new_v4());
    let button = MaterialId(Uuid::new_v4());
    record.order.materials = [
        (fabric, UnitOfMeasure::Meter, "65.625"),
        (button, UnitOfMeasure::Unit, "200"),
    ]
    .into_iter()
    .enumerate()
    .map(
        |(index, (material_id, base_unit, required))| crate::production::PlannedMaterial {
            position: u16::try_from(index + 1).unwrap_or(1),
            material_id,
            kind: crate::engineering::ItemKind::DirectMaterial,
            base_quantity: dec("1"),
            base_unit,
            planned_loss_percent: Decimal::ZERO,
            required_quantity: dec(required),
        },
    )
    .collect();
    let origin = ReservationOrigin::ProductionOrder(record.order.id.0);
    record.reservations = vec![
        MaterialReservationRecord {
            id: Uuid::new_v4(),
            material_id: fabric,
            origin,
            quantity: dec("65.625"),
            consumed_quantity: dec("60"),
            status: MaterialReservationStatus::Active,
            created_at: "2026-01-01T00:00:00Z".to_owned(),
            released_at: None,
        },
        MaterialReservationRecord {
            id: Uuid::new_v4(),
            material_id: button,
            origin,
            quantity: dec("200"),
            consumed_quantity: dec("10"),
            status: MaterialReservationStatus::Released,
            created_at: "2026-01-01T00:00:00Z".to_owned(),
            released_at: Some("2026-01-02T00:00:00Z".to_owned()),
        },
    ];
    let outside = MaterialId(Uuid::new_v4());
    let source = super::MaterialUsageSource {
        record,
        totals: vec![
            super::MaterialEntryTotals {
                material_id: fabric,
                over_planned: dec("4.375"),
                lost: Decimal::ZERO,
            },
            super::MaterialEntryTotals {
                material_id: fabric,
                over_planned: Decimal::ZERO,
                lost: dec("2"),
            },
            super::MaterialEntryTotals {
                material_id: outside,
                over_planned: dec("2"),
                lost: Decimal::ZERO,
            },
        ],
        outside_units: [(outside, UnitOfMeasure::Meter)].into_iter().collect(),
    };
    (source, fabric, outside)
}

#[test]
fn material_usage_lists_the_snapshot_then_outside_materials_net_of_reservations() {
    let context = context(Role::Auditor);
    let (source, fabric, outside) = usage_source(&context);
    let usage = ok(super::MaterialUsage::from_source(&source), "usage");
    assert_eq!(usage.order_id, source.record.order.id);
    assert_eq!(usage.materials.len(), 3);
    let first = &usage.materials[0];
    assert_eq!(first.material_id, fabric);
    assert!(first.in_snapshot);
    assert_eq!(first.base_unit, UnitOfMeasure::Meter);
    assert_eq!(first.required_quantity, dec("65.625"));
    assert_eq!(first.reserved_quantity, dec("65.625"));
    assert_eq!(first.consumed_from_reservation, dec("60"));
    assert_eq!(first.remaining_reserved, dec("5.625"));
    assert_eq!(first.over_planned_consumed, dec("4.375"));
    assert_eq!(first.lost_quantity, dec("2"));
    let released = &usage.materials[1];
    assert_eq!(released.reserved_quantity, dec("200"));
    assert_eq!(released.consumed_from_reservation, dec("10"));
    assert_eq!(
        released.remaining_reserved,
        Decimal::ZERO,
        "released reservation keeps nothing"
    );
    let extra = &usage.materials[2];
    assert_eq!(extra.material_id, outside);
    assert!(!extra.in_snapshot);
    assert_eq!(extra.required_quantity, Decimal::ZERO);
    assert_eq!(extra.over_planned_consumed, dec("2"));

    let mut missing_unit = source.clone();
    missing_unit.outside_units.clear();
    assert!(matches!(
        super::MaterialUsage::from_source(&missing_unit),
        Err(ProductionApplicationError::Storage)
    ));
}

#[tokio::test]
async fn material_usage_is_read_by_auditors_and_scoped_to_the_tenant() {
    let reader = context(Role::Auditor);
    let (source, _, _) = usage_source(&reader);
    *lock(&reader.repository.usage_totals) = source.totals.clone();
    for (_, _, stored) in lock(&reader.repository.orders).iter_mut() {
        if stored.order.id == source.record.order.id {
            *stored = source.record.clone();
        }
    }
    let usage = ok(
        reader
            .service
            .material_usage(&reader.actor, source.record.order.id)
            .await,
        "auditor reads usage",
    );
    assert_eq!(usage.materials.len(), 3);
    assert!(matches!(
        reader
            .service
            .material_usage(&reader.actor, ProductionOrderId(Uuid::new_v4()))
            .await,
        Err(ProductionApplicationError::NotFound)
    ));

    let outsider = context(Role::CatalogManager);
    let order = seeded_released(&outsider, outsider.tenant_id).order.id;
    assert!(matches!(
        outsider
            .service
            .material_usage(&outsider.actor, order)
            .await,
        Err(ProductionApplicationError::Forbidden)
    ));
    assert_eq!(*lock(&outsider.repository.calls), 0);
}

// --- Entregas, conclusão e estorno de entrega (Ciclo 22, US1, T009) ---

/// Ordem em produção (5 peças, duas operações pendentes) do tenant do contexto.
fn in_progress_context(role: Role) -> (Context, ProductionOrderId) {
    let (context, order, _) = consumption_context(role);
    (context, order)
}

/// Conclui as operações da ordem direto no fake.
fn complete_operations(context: &Context, order: ProductionOrderId) {
    let mut orders = lock(&context.repository.orders);
    if let Some((_, _, stored)) = orders
        .iter_mut()
        .find(|(_, _, stored)| stored.order.id == order)
    {
        for operation in &mut stored.order.operations {
            operation.status = OperationStatus::Completed;
        }
    }
}

fn set_status(context: &Context, order: ProductionOrderId, status: ProductionOrderStatus) {
    let mut orders = lock(&context.repository.orders);
    if let Some((_, _, stored)) = orders
        .iter_mut()
        .find(|(_, _, stored)| stored.order.id == order)
    {
        stored.order.status = status;
    }
}

async fn deliver(
    context: &Context,
    order: ProductionOrderId,
    key: Uuid,
    quantity: i64,
) -> Result<ProductionOutputRecord, ProductionApplicationError> {
    context
        .service
        .record_output(&context.actor, order, Some(key), OutputInput { quantity })
        .await
}

#[tokio::test]
async fn managers_deliver_good_pieces_and_the_last_output_completes_the_order() {
    for role in MANAGERS {
        let (context, order) = in_progress_context(role);
        complete_operations(&context, order);
        let first = ok(deliver(&context, order, Uuid::new_v4(), 3).await, "first");
        assert_eq!(first.quantity.value(), 3);
        assert_eq!(first.header.recorded.user_id, context.actor.user_id);
        assert!(first.header.reversal.is_none());
        let record = ok(
            context.service.get_order(&context.actor, order).await,
            "order",
        );
        assert_eq!(record.order.status, ProductionOrderStatus::InProgress);
        assert_eq!(record.good_quantity, 3);
        ok(deliver(&context, order, Uuid::new_v4(), 2).await, "second");
        let record = ok(
            context.service.get_order(&context.actor, order).await,
            "order",
        );
        assert_eq!(record.order.status, ProductionOrderStatus::Completed);
        assert_eq!(
            record.completion.as_ref().map(|completion| (
                completion.good_quantity,
                completion.reason.is_none(),
                completion.completed.user_id
            )),
            Some((5, true, context.actor.user_id))
        );
        assert_eq!(
            deliver(&context, order, Uuid::new_v4(), 1)
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Conflict(
                ConflictKind::OrderNotInProgress
            ))
        );
    }
}

#[tokio::test]
async fn outputs_and_completion_require_manage_permission() {
    for role in ALL_ROLES {
        if MANAGERS.contains(&role) {
            continue;
        }
        let (context, order) = in_progress_context(role);
        let calls = context.repository.calls();
        assert_eq!(
            deliver(&context, order, Uuid::new_v4(), 1)
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(
            context
                .service
                .complete_order(&context.actor, order, "Faltou malha")
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(
            context
                .service
                .reverse_output(
                    &context.actor,
                    order,
                    Uuid::new_v4(),
                    Some(Uuid::new_v4()),
                    "Duplicada"
                )
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(context.repository.calls(), calls, "{role:?}");
        let listed = context
            .service
            .list_outputs(&context.actor, order, 50, 0)
            .await;
        if role == Role::Auditor {
            assert!(listed.is_ok(), "auditor reads outputs");
        } else {
            assert_eq!(
                listed.map(|_| ()),
                Err(ProductionApplicationError::Forbidden),
                "{role:?}"
            );
        }
    }
}

#[tokio::test]
async fn outputs_validate_the_quantity_then_the_key_then_the_order() {
    let (context, order) = in_progress_context(Role::ProductionManager);
    for quantity in [0, -1, 1_000_001] {
        assert_eq!(
            deliver(
                &context,
                ProductionOrderId(Uuid::new_v4()),
                Uuid::new_v4(),
                quantity
            )
            .await
            .map(|_| ()),
            Err(ProductionApplicationError::Validation),
            "{quantity}"
        );
    }
    assert_eq!(
        context
            .service
            .record_output(
                &context.actor,
                ProductionOrderId(Uuid::new_v4()),
                None,
                OutputInput { quantity: 1 }
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Validation)
    );
    assert_eq!(context.repository.calls(), 0);
    assert_eq!(
        deliver(
            &context,
            ProductionOrderId(Uuid::new_v4()),
            Uuid::new_v4(),
            1
        )
        .await
        .map(|_| ()),
        Err(ProductionApplicationError::NotFound)
    );
    assert_eq!(
        deliver(&context, order, Uuid::new_v4(), 6)
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::OutputExceedsPlanned
        ))
    );
    assert_eq!(
        deliver(&context, order, Uuid::new_v4(), 5)
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::OperationsNotCompleted
        ))
    );
    ok(deliver(&context, order, Uuid::new_v4(), 3).await, "partial");
    assert_eq!(
        deliver(&context, order, Uuid::new_v4(), 3)
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::OutputExceedsPlanned
        ))
    );
    set_status(&context, order, ProductionOrderStatus::Paused);
    assert_eq!(
        deliver(&context, order, Uuid::new_v4(), 1)
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::OrderNotInProgress
        ))
    );
}

#[tokio::test]
async fn an_output_replays_the_same_key_and_rejects_different_data() {
    let (context, order) = in_progress_context(Role::Owner);
    let key = Uuid::new_v4();
    let first = ok(deliver(&context, order, key, 2).await, "first");
    let writes = context.repository.writes();
    let replayed = ok(deliver(&context, order, key, 2).await, "replay");
    assert_eq!(replayed, first);
    assert_eq!(context.repository.writes(), writes);
    assert_eq!(
        deliver(&context, order, key, 3).await.map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::IdempotencyKeyReused
        ))
    );
    let record = ok(
        context.service.get_order(&context.actor, order).await,
        "order",
    );
    assert_eq!(record.good_quantity, 2);
}

#[tokio::test]
async fn declared_completion_needs_operations_and_a_reason_and_is_idempotent() {
    let (context, order) = in_progress_context(Role::Administrator);
    ok(deliver(&context, order, Uuid::new_v4(), 3).await, "partial");
    for invalid in [String::new(), "  ".to_owned(), "x".repeat(501)] {
        assert_eq!(
            context
                .service
                .complete_order(&context.actor, order, &invalid)
                .await
                .map(|_| ()),
            Err(ProductionApplicationError::Validation),
            "{invalid:?}"
        );
    }
    assert_eq!(
        context
            .service
            .complete_order(&context.actor, ProductionOrderId(Uuid::new_v4()), "Faltou")
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::NotFound)
    );
    assert_eq!(
        context
            .service
            .complete_order(&context.actor, order, "Faltou malha")
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::OperationsNotCompleted
        ))
    );
    complete_operations(&context, order);
    set_status(&context, order, ProductionOrderStatus::Paused);
    assert_eq!(
        context
            .service
            .complete_order(&context.actor, order, "Faltou malha")
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::OrderNotInProgress
        ))
    );
    set_status(&context, order, ProductionOrderStatus::InProgress);
    let writes = context.repository.writes();
    let completed = ok(
        context
            .service
            .complete_order(&context.actor, order, "Faltou malha")
            .await,
        "complete",
    );
    assert_eq!(completed.order.status, ProductionOrderStatus::Completed);
    assert_eq!(
        completed.completion.as_ref().map(|completion| (
            completion.good_quantity,
            completion
                .reason
                .as_ref()
                .map(|reason| reason.as_str().to_owned())
        )),
        Some((3, Some("Faltou malha".to_owned())))
    );
    assert_eq!(context.repository.writes(), writes + 1);
    let repeated = ok(
        context
            .service
            .complete_order(&context.actor, order, "Outro motivo")
            .await,
        "repeat",
    );
    assert_eq!(repeated.completion, completed.completion);
    assert_eq!(context.repository.writes(), writes + 1);
    set_status(&context, order, ProductionOrderStatus::Closed);
    assert!(
        context
            .service
            .complete_order(&context.actor, order, "Outro motivo")
            .await
            .is_ok()
    );
    assert_eq!(context.repository.writes(), writes + 1);
}

#[tokio::test]
async fn an_order_can_be_completed_with_zero_good_pieces() {
    let (context, order) = in_progress_context(Role::Owner);
    complete_operations(&context, order);
    let completed = ok(
        context
            .service
            .complete_order(&context.actor, order, "Lote perdido")
            .await,
        "complete",
    );
    assert_eq!(
        completed
            .completion
            .as_ref()
            .map(|completion| completion.good_quantity),
        Some(0)
    );
}

#[tokio::test]
async fn an_output_is_reversed_once_while_the_order_is_in_progress() {
    let (context, order) = in_progress_context(Role::ProductionManager);
    let output = ok(deliver(&context, order, Uuid::new_v4(), 2).await, "output");
    assert_eq!(
        context
            .service
            .reverse_output(&context.actor, order, output.header.id, None, "Duplicada")
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Validation)
    );
    assert_eq!(
        context
            .service
            .reverse_output(
                &context.actor,
                order,
                output.header.id,
                Some(Uuid::new_v4()),
                ""
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Validation)
    );
    let key = Uuid::new_v4();
    let reversed = ok(
        context
            .service
            .reverse_output(
                &context.actor,
                order,
                output.header.id,
                Some(key),
                "Duplicada",
            )
            .await,
        "reverse",
    );
    assert!(reversed.return_movement_id.is_some());
    assert_eq!(
        reversed
            .header
            .reversal
            .as_ref()
            .map(|reversal| reversal.reason.as_str().to_owned()),
        Some("Duplicada".to_owned())
    );
    let replayed = ok(
        context
            .service
            .reverse_output(
                &context.actor,
                order,
                output.header.id,
                Some(key),
                "Duplicada",
            )
            .await,
        "replay",
    );
    assert_eq!(replayed, reversed);
    assert_eq!(
        context
            .service
            .reverse_output(
                &context.actor,
                order,
                output.header.id,
                Some(Uuid::new_v4()),
                "Duplicada"
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::AlreadyReversed
        ))
    );
    let record = ok(
        context.service.get_order(&context.actor, order).await,
        "order",
    );
    assert_eq!(record.good_quantity, 0);
    let second = ok(deliver(&context, order, Uuid::new_v4(), 1).await, "second");
    set_status(&context, order, ProductionOrderStatus::Paused);
    assert_eq!(
        context
            .service
            .reverse_output(
                &context.actor,
                order,
                second.header.id,
                Some(Uuid::new_v4()),
                "Pausada"
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::OrderNotInProgress
        ))
    );
    *lock(&context.repository.fail_with) = Some(ProductionRepositoryError::Conflict(
        ConflictKind::InsufficientStock,
    ));
    assert_eq!(
        context
            .service
            .reverse_output(
                &context.actor,
                order,
                second.header.id,
                Some(Uuid::new_v4()),
                "Sem saldo"
            )
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Conflict(
            ConflictKind::InsufficientStock
        ))
    );
}

#[tokio::test]
async fn output_lists_validate_pagination_and_return_the_total() {
    let (context, order) = in_progress_context(Role::Auditor);
    assert_eq!(
        context
            .service
            .list_outputs(&context.actor, order, 0, 0)
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::Validation)
    );
    assert_eq!(
        context
            .service
            .list_outputs(&context.actor, ProductionOrderId(Uuid::new_v4()), 50, 0)
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::NotFound)
    );
    let page = ok(
        context
            .service
            .list_outputs(&context.actor, order, 50, 0)
            .await,
        "list",
    );
    assert_eq!((page.items.len(), page.total), (0, 0));
}

// --- Encerramento (Ciclo 22, US3, T024) ---

async fn close(
    context: &Context,
    order: ProductionOrderId,
    note: Option<&str>,
) -> Result<ProductionOrderRecord, ProductionApplicationError> {
    context
        .service
        .close_order(&context.actor, order, note)
        .await
}

/// Ordem concluída com 3 peças boas de 5 (motivo informado).
async fn completed_context(role: Role) -> (Context, ProductionOrderId) {
    let (context, order) = in_progress_context(role);
    ok(deliver(&context, order, Uuid::new_v4(), 3).await, "partial");
    complete_operations(&context, order);
    ok(
        context
            .service
            .complete_order(&context.actor, order, "Faltou malha")
            .await,
        "complete",
    );
    (context, order)
}

#[tokio::test]
async fn managers_close_completed_orders_once_with_an_optional_note() {
    for role in MANAGERS {
        let (context, order) = completed_context(role).await;
        let writes = context.repository.writes();
        let closed = ok(
            close(&context, order, Some("Lote encerrado")).await,
            "close",
        );
        assert_eq!(closed.order.status, ProductionOrderStatus::Closed);
        let closing = closed.closing.clone();
        assert_eq!(
            closing.as_ref().map(|closing| (
                closing.closed.user_id,
                closing.note.as_ref().map(|note| note.as_str().to_owned())
            )),
            Some((context.actor.user_id, Some("Lote encerrado".to_owned())))
        );
        assert_eq!(context.repository.writes(), writes + 1);
        // Repetição: mesma ordem, sem gravação nem auditoria.
        let repeated = ok(close(&context, order, None).await, "repeat");
        assert_eq!(repeated.closing, closing);
        assert_eq!(context.repository.writes(), writes + 1);
    }
    let (context, order) = completed_context(Role::Owner).await;
    let closed = ok(close(&context, order, None).await, "close without note");
    assert_eq!(
        closed.closing.map(|closing| closing.note.is_none()),
        Some(true)
    );
}

#[tokio::test]
async fn closing_requires_manage_permission_a_valid_note_and_a_completed_order() {
    for role in ALL_ROLES {
        if MANAGERS.contains(&role) {
            continue;
        }
        let (context, order) = in_progress_context(role);
        let calls = context.repository.calls();
        assert_eq!(
            close(&context, order, None).await.map(|_| ()),
            Err(ProductionApplicationError::Forbidden),
            "{role:?}"
        );
        assert_eq!(context.repository.calls(), calls);
    }
    let (context, order) = completed_context(Role::Administrator).await;
    let calls = context.repository.calls();
    for invalid in [String::new(), "  ".to_owned(), "x".repeat(501)] {
        assert_eq!(
            close(&context, order, Some(&invalid)).await.map(|_| ()),
            Err(ProductionApplicationError::Validation),
            "{invalid:?}"
        );
    }
    assert_eq!(context.repository.calls(), calls);
    assert_eq!(
        close(&context, ProductionOrderId(Uuid::new_v4()), None)
            .await
            .map(|_| ()),
        Err(ProductionApplicationError::NotFound)
    );
    let (context, order) = in_progress_context(Role::Administrator);
    for status in [
        ProductionOrderStatus::InProgress,
        ProductionOrderStatus::Paused,
        ProductionOrderStatus::Cancelled,
    ] {
        set_status(&context, order, status);
        assert_eq!(
            close(&context, order, None).await.map(|_| ()),
            Err(ProductionApplicationError::Conflict(
                ConflictKind::InvalidTransition
            )),
            "{status:?}"
        );
    }
}

#[tokio::test]
async fn an_order_with_incomplete_cost_can_still_be_closed() {
    // O custo real incompleto é congelado como incompleto (clarify Q2): o encerramento não
    // depende do cálculo de custo e a ordem com zero peças também encerra.
    let (context, order) = in_progress_context(Role::Owner);
    complete_operations(&context, order);
    ok(
        context
            .service
            .complete_order(&context.actor, order, "Lote perdido")
            .await,
        "complete with zero pieces",
    );
    let closed = ok(close(&context, order, None).await, "close");
    assert_eq!(closed.order.status, ProductionOrderStatus::Closed);
    assert_eq!(closed.good_quantity, 0);
}

// --- Relatório de produção (US5, T034) ---

fn output_query(
    from: Option<&str>,
    to: Option<&str>,
    limit: u32,
    offset: u32,
) -> OutputReportQuery {
    OutputReportQuery {
        from: from.map(str::to_owned),
        to: to.map(str::to_owned),
        variant_id: None,
        limit,
        offset,
    }
}

#[tokio::test]
async fn output_report_requires_only_production_read_and_a_valid_period() {
    for role in ALL_ROLES {
        let (context, _) = in_progress_context(role);
        let calls = context.repository.calls();
        let result = context
            .service
            .output_report(
                &context.actor,
                output_query(Some("2026-01-01"), Some("2026-12-31"), 50, 0),
            )
            .await;
        if role.allows(Permission::ProductionRead) {
            assert!(result.is_ok(), "{role:?}");
            assert_eq!(context.repository.calls(), calls + 1);
        } else {
            assert_eq!(
                result.err(),
                Some(ProductionApplicationError::Forbidden),
                "{role:?}"
            );
        }
    }
    let (context, _) = in_progress_context(Role::Auditor);
    let calls = context.repository.calls();
    for query in [
        output_query(None, Some("2026-12-31"), 50, 0),
        output_query(Some("2026-01-01"), None, 50, 0),
        output_query(Some("2026-02-30"), Some("2026-12-31"), 50, 0),
        output_query(Some("2026-12-31"), Some("2026-01-01"), 50, 0),
        output_query(Some("2024-12-31"), Some("2026-01-01"), 50, 0),
        output_query(Some("2026-01-01"), Some("2026-01-31"), 0, 0),
        output_query(Some("2026-01-01"), Some("2026-01-31"), 101, 0),
        output_query(Some("2026-01-01"), Some("2026-01-31"), 50, 10_001),
    ] {
        assert_eq!(
            context
                .service
                .output_report(&context.actor, query)
                .await
                .err(),
            Some(ProductionApplicationError::Validation)
        );
    }
    assert_eq!(context.repository.calls(), calls);
}
