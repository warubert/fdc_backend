use super::{
    ActorStamp, AvailabilitySourceLine, ConflictKind, CreateOrderInput, NewProductionOrder,
    OrderAvailabilitySource, OrderFilter, OrderListQuery, ProductionApplicationError,
    ProductionOperation, ProductionOrderRecord, ProductionOrderSummaryRecord, ProductionRepository,
    ProductionRepositoryError, ProductionService, UpdateOrderInput, required_permissions,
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
    materials::MaterialId,
    production::{
        CancellationReason, OrderNumber, OrderTerms, ProductionError, ProductionOrder,
        ProductionOrderId, ProductionOrderStatus, SpecificationRef, StandardCostRef,
        TransitionOutcome,
    },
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
