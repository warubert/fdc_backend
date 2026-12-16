use super::{
    ConflictKind, ContentInput, EngineeringApplicationError, EngineeringOperation,
    EngineeringRepository, EngineeringRepositoryError, EngineeringService, ItemInput,
    NewVersionRequest, OperationInput, ValidationKind, VersionRecord, VersionSummaryRecord,
    VersionTimestamps, required_permission,
};
use crate::{
    catalog::VariantId,
    engineering::{
        ContentDraft, DraftRevision, EngineeringError, MachineReference, MaterialReference,
        ReferenceReport, SpecificationStatus, SpecificationVersion, SpecificationVersionId,
        VersionNumber, VersionOrigin, ensure_can_open_draft,
    },
    identity::{
        Membership, Permission, Role, SessionId, Tenant, TenantId, User, UserId,
        application::{
            AuditEventFilter, AuditEventSummary, AuthenticatedSession, IdentityRepository,
            IdentityService, IdentitySnapshot, RepositoryError, TenantMembership, UserRecord,
        },
    },
    materials::{MaterialId, UnitOfMeasure},
    resources::{MachineId, WorkCenterId},
};
use async_trait::async_trait;
use std::collections::HashMap;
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

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|error| panic!("fake lock must succeed: {error}"))
}

#[derive(Clone)]
struct FakeMaterial {
    active: bool,
    base_unit: UnitOfMeasure,
    allowed: Vec<UnitOfMeasure>,
}

#[derive(Clone)]
struct CreationRequest {
    variant_id: VariantId,
    source_version_id: Option<SpecificationVersionId>,
    notes: Option<String>,
    version_id: Option<SpecificationVersionId>,
}

/// Estado em memória com as referências de Catalog, Materials e Resources e as versões, com
/// as garantias que o PostgreSQL dá (unicidades, escopo por tenant, auditoria na transação).
#[derive(Default)]
struct FakeState {
    variants: HashMap<(TenantId, VariantId), bool>,
    materials: HashMap<(TenantId, MaterialId), FakeMaterial>,
    centers: HashMap<(TenantId, WorkCenterId), bool>,
    machines: HashMap<(TenantId, MachineId), MachineReference>,
    versions: Vec<SpecificationVersion>,
    next_numbers: HashMap<(TenantId, VariantId), u32>,
    requests: HashMap<(TenantId, Uuid), CreationRequest>,
    audit: Vec<(TenantId, String, SpecificationVersionId)>,
}

impl FakeState {
    fn report(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        materials: impl Iterator<Item = (MaterialId, UnitOfMeasure)>,
        operations: impl Iterator<Item = (WorkCenterId, Option<MachineId>)>,
    ) -> ReferenceReport {
        let archived = self
            .variants
            .get(&(tenant_id, variant_id))
            .copied()
            .unwrap_or(false);
        let mut report = ReferenceReport::new(archived);
        for (material_id, unit) in materials {
            if let Some(material) = self.materials.get(&(tenant_id, material_id)) {
                report.add_material(
                    material_id,
                    unit,
                    MaterialReference {
                        active: material.active,
                        base_unit: material.base_unit,
                        unit_allowed: material.allowed.contains(&unit),
                    },
                );
            }
        }
        for (center_id, machine_id) in operations {
            if let Some(active) = self.centers.get(&(tenant_id, center_id)) {
                report.add_work_center(center_id, *active);
            }
            if let Some(machine_id) = machine_id
                && let Some(machine) = self.machines.get(&(tenant_id, machine_id))
            {
                report.add_machine(machine_id, *machine);
            }
        }
        report
    }

    fn version_index(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
    ) -> Result<usize, EngineeringRepositoryError> {
        self.versions
            .iter()
            .position(|version| version.header().tenant_id == tenant_id && version.id() == id)
            .ok_or(EngineeringRepositoryError::NotFound)
    }

    fn record(&self, index: usize) -> VersionRecord {
        let version = self.versions[index].clone();
        let status = version.header().status;
        VersionRecord {
            version,
            timestamps: VersionTimestamps {
                created_at: TIMESTAMP.to_owned(),
                approved_at: (status != SpecificationStatus::Draft).then(|| TIMESTAMP.to_owned()),
                obsoleted_at: (status == SpecificationStatus::Obsolete)
                    .then(|| TIMESTAMP.to_owned()),
            },
        }
    }

    fn audit(&mut self, tenant_id: TenantId, action: &str, id: SpecificationVersionId) {
        self.audit.push((tenant_id, action.to_owned(), id));
    }
}

#[derive(Default)]
struct FakeEngineering {
    state: Mutex<FakeState>,
}

fn domain(error: EngineeringError) -> EngineeringRepositoryError {
    EngineeringRepositoryError::Domain(error)
}

#[async_trait]
impl EngineeringRepository for FakeEngineering {
    async fn list_versions(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<VersionSummaryRecord>, EngineeringRepositoryError> {
        let state = lock(&self.state);
        if !state.variants.contains_key(&(tenant_id, variant_id)) {
            return Err(EngineeringRepositoryError::NotFound);
        }
        let mut indexes: Vec<usize> = (0..state.versions.len())
            .filter(|index| {
                let header = state.versions[*index].header();
                header.tenant_id == tenant_id && header.variant_id == variant_id
            })
            .collect();
        indexes.sort_by_key(|index| state.versions[*index].header().number);
        Ok(indexes
            .into_iter()
            .skip(offset as usize)
            .take(limit as usize)
            .map(|index| VersionSummaryRecord::from(state.record(index)))
            .collect())
    }

    async fn current_version(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<Option<VersionRecord>, EngineeringRepositoryError> {
        let state = lock(&self.state);
        if !state.variants.contains_key(&(tenant_id, variant_id)) {
            return Err(EngineeringRepositoryError::NotFound);
        }
        Ok(state
            .versions
            .iter()
            .position(|version| {
                let header = version.header();
                header.tenant_id == tenant_id
                    && header.variant_id == variant_id
                    && header.status == SpecificationStatus::Approved
            })
            .map(|index| state.record(index)))
    }

    async fn get_version(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
    ) -> Result<VersionRecord, EngineeringRepositoryError> {
        let state = lock(&self.state);
        let index = state.version_index(tenant_id, id)?;
        Ok(state.record(index))
    }

    async fn create_version(
        &self,
        tenant_id: TenantId,
        request: &NewVersionRequest,
        actor_user_id: UserId,
    ) -> Result<VersionRecord, EngineeringRepositoryError> {
        let mut state = lock(&self.state);
        if let Some(original) = state.requests.get(&(tenant_id, request.idempotency_key)) {
            let same = request.matches(
                original.variant_id,
                original.source_version_id,
                original.notes.as_deref(),
            );
            return match (same, original.version_id) {
                (true, Some(id)) => {
                    let index = state.version_index(tenant_id, id)?;
                    Ok(state.record(index))
                }
                _ => Err(EngineeringRepositoryError::Conflict(
                    ConflictKind::IdempotencyKeyReused,
                )),
            };
        }
        let archived = *state
            .variants
            .get(&(tenant_id, request.variant_id))
            .ok_or(EngineeringRepositoryError::NotFound)?;
        let source = match request.source_version_id {
            Some(source_id) => {
                let index = state.version_index(tenant_id, source_id)?;
                Some(state.versions[index].clone())
            }
            None => None,
        };
        let has_draft = state.versions.iter().any(|version| {
            let header = version.header();
            header.tenant_id == tenant_id
                && header.variant_id == request.variant_id
                && header.status == SpecificationStatus::Draft
        });
        ensure_can_open_draft(archived, has_draft).map_err(domain)?;
        let next = state
            .next_numbers
            .entry((tenant_id, request.variant_id))
            .or_insert(1);
        let number = VersionNumber::new(*next).map_err(domain)?;
        *next += 1;
        let version = match &source {
            Some(source) => SpecificationVersion::derive_from(
                source,
                request.id,
                request.variant_id,
                number,
                request.notes.clone(),
                actor_user_id,
            ),
            None => SpecificationVersion::new_draft(
                request.id,
                tenant_id,
                request.variant_id,
                number,
                request.notes.clone(),
                actor_user_id,
            ),
        };
        let action = match version.header().origin {
            VersionOrigin::Empty => "engineering.specification_version.created",
            VersionOrigin::Revision => "engineering.specification_version.revised",
            VersionOrigin::Copy => "engineering.specification_version.copied",
        };
        state.versions.push(version);
        state.requests.insert(
            (tenant_id, request.idempotency_key),
            CreationRequest {
                variant_id: request.variant_id,
                source_version_id: request.source_version_id,
                notes: request
                    .notes
                    .as_ref()
                    .map(|notes| notes.as_str().to_owned()),
                version_id: Some(request.id),
            },
        );
        state.audit(tenant_id, action, request.id);
        let index = state.versions.len() - 1;
        Ok(state.record(index))
    }

    async fn replace_content(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
        expected: DraftRevision,
        draft: ContentDraft,
        _actor_user_id: UserId,
    ) -> Result<VersionRecord, EngineeringRepositoryError> {
        let mut state = lock(&self.state);
        let index = state.version_index(tenant_id, id)?;
        let variant_id = state.versions[index].header().variant_id;
        let report = state.report(
            tenant_id,
            variant_id,
            draft
                .items()
                .iter()
                .map(|item| (item.material_id, item.unit)),
            draft
                .operations()
                .iter()
                .map(|operation| (operation.work_center_id(), operation.machine_id())),
        );
        let mut version = state.versions[index].clone();
        version
            .replace_content(expected, draft, &report)
            .map_err(domain)?;
        state.versions[index] = version;
        state.audit(tenant_id, "engineering.specification_version.updated", id);
        Ok(state.record(index))
    }

    async fn approve(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
        expected: DraftRevision,
        actor_user_id: UserId,
    ) -> Result<VersionRecord, EngineeringRepositoryError> {
        let mut state = lock(&self.state);
        let index = state.version_index(tenant_id, id)?;
        if state.versions[index].header().status == SpecificationStatus::Approved {
            return Ok(state.record(index));
        }
        let version = state.versions[index].clone();
        let variant_id = version.header().variant_id;
        let content = version.content();
        let report = state.report(
            tenant_id,
            variant_id,
            content
                .items()
                .iter()
                .map(|item| (item.material_id(), item.unit())),
            content
                .operations()
                .iter()
                .map(|operation| (operation.work_center_id(), operation.machine_id())),
        );
        let mut approved = version.clone();
        approved
            .approve(expected, actor_user_id, &report)
            .map_err(domain)?;
        if let Some(current) = state.versions.iter().position(|version| {
            let header = version.header();
            header.tenant_id == tenant_id
                && header.variant_id == variant_id
                && header.status == SpecificationStatus::Approved
        }) {
            let mut previous = state.versions[current].clone();
            previous.make_obsolete(actor_user_id).map_err(domain)?;
            let previous_id = previous.id();
            state.versions[current] = previous;
            state.audit(
                tenant_id,
                "engineering.specification_version.obsoleted",
                previous_id,
            );
        }
        state.versions[index] = approved;
        state.audit(tenant_id, "engineering.specification_version.approved", id);
        Ok(state.record(index))
    }

    async fn delete_draft(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
        _actor_user_id: UserId,
    ) -> Result<(), EngineeringRepositoryError> {
        let mut state = lock(&self.state);
        let index = state.version_index(tenant_id, id)?;
        if !state.versions[index].is_deletable() {
            return Err(domain(EngineeringError::InvalidTransition));
        }
        state.versions.remove(index);
        for request in state.requests.values_mut() {
            if request.version_id == Some(id) {
                request.version_id = None;
            }
        }
        state.audit(tenant_id, "engineering.specification_version.deleted", id);
        Ok(())
    }

    async fn make_obsolete(
        &self,
        tenant_id: TenantId,
        id: SpecificationVersionId,
        actor_user_id: UserId,
    ) -> Result<VersionRecord, EngineeringRepositoryError> {
        let mut state = lock(&self.state);
        let index = state.version_index(tenant_id, id)?;
        if state.versions[index].header().status == SpecificationStatus::Obsolete {
            return Ok(state.record(index));
        }
        let mut version = state.versions[index].clone();
        version.make_obsolete(actor_user_id).map_err(domain)?;
        state.versions[index] = version;
        state.audit(tenant_id, "engineering.specification_version.obsoleted", id);
        Ok(state.record(index))
    }
}

/// Referências semeadas no tenant da sessão (e equivalentes num tenant estrangeiro).
struct Seed {
    variant_m: VariantId,
    variant_g: VariantId,
    archived_variant: VariantId,
    malha: MaterialId,
    tag: MaterialId,
    inactive_material: MaterialId,
    corte: WorkCenterId,
    costura: WorkCenterId,
    inactive_center: WorkCenterId,
    reta: MachineId,
    overlock: MachineId,
    inactive_machine: MachineId,
    foreign_variant: VariantId,
    foreign_material: MaterialId,
    foreign_center: WorkCenterId,
    foreign_machine: MachineId,
}

struct Context {
    service: EngineeringService,
    actor: AuthenticatedSession,
    repository: Arc<FakeEngineering>,
    tenant_id: TenantId,
    foreign_tenant_id: TenantId,
    seed: Seed,
}

impl Context {
    fn audit_count(&self) -> usize {
        lock(&self.repository.state).audit.len()
    }

    fn audit_actions(&self, id: SpecificationVersionId) -> Vec<String> {
        lock(&self.repository.state)
            .audit
            .iter()
            .filter(|(tenant_id, _, version_id)| *tenant_id == self.tenant_id && *version_id == id)
            .map(|(_, action, _)| action.clone())
            .collect()
    }

    fn set_material_active(&self, material_id: MaterialId, active: bool) {
        if let Some(material) = lock(&self.repository.state)
            .materials
            .get_mut(&(self.tenant_id, material_id))
        {
            material.active = active;
        }
    }

    fn set_variant_archived(&self, variant_id: VariantId) {
        lock(&self.repository.state)
            .variants
            .insert((self.tenant_id, variant_id), true);
    }

    /// Cria no tenant estrangeiro uma versão rascunho da variante estrangeira.
    fn foreign_version(&self) -> SpecificationVersionId {
        let id = SpecificationVersionId(Uuid::new_v4());
        let version = SpecificationVersion::new_draft(
            id,
            self.foreign_tenant_id,
            self.seed.foreign_variant,
            VersionNumber::new(1).unwrap_or_else(|error| panic!("{error}")),
            None,
            UserId(Uuid::new_v4()),
        );
        lock(&self.repository.state).versions.push(version);
        id
    }
}

fn seed(state: &mut FakeState, tenant_id: TenantId, foreign_tenant_id: TenantId) -> Seed {
    let variant = |state: &mut FakeState, tenant: TenantId, archived: bool| {
        let id = VariantId(Uuid::new_v4());
        state.variants.insert((tenant, id), archived);
        id
    };
    let material = |state: &mut FakeState, tenant: TenantId, active: bool, base: UnitOfMeasure| {
        let id = MaterialId(Uuid::new_v4());
        let mut allowed = vec![base];
        if base == UnitOfMeasure::Meter {
            allowed.push(UnitOfMeasure::Centimeter);
        }
        state.materials.insert(
            (tenant, id),
            FakeMaterial {
                active,
                base_unit: base,
                allowed,
            },
        );
        id
    };
    let center = |state: &mut FakeState, tenant: TenantId, active: bool| {
        let id = WorkCenterId(Uuid::new_v4());
        state.centers.insert((tenant, id), active);
        id
    };
    let machine =
        |state: &mut FakeState, tenant: TenantId, active: bool, work_center_id: WorkCenterId| {
            let id = MachineId(Uuid::new_v4());
            state.machines.insert(
                (tenant, id),
                MachineReference {
                    active,
                    work_center_id,
                },
            );
            id
        };
    let corte = center(state, tenant_id, true);
    let costura = center(state, tenant_id, true);
    let foreign_center = center(state, foreign_tenant_id, true);
    Seed {
        variant_m: variant(state, tenant_id, false),
        variant_g: variant(state, tenant_id, false),
        archived_variant: variant(state, tenant_id, true),
        malha: material(state, tenant_id, true, UnitOfMeasure::Meter),
        tag: material(state, tenant_id, true, UnitOfMeasure::Unit),
        inactive_material: material(state, tenant_id, false, UnitOfMeasure::Unit),
        corte,
        costura,
        inactive_center: center(state, tenant_id, false),
        reta: machine(state, tenant_id, true, costura),
        overlock: machine(state, tenant_id, true, corte),
        inactive_machine: machine(state, tenant_id, false, costura),
        foreign_variant: variant(state, foreign_tenant_id, false),
        foreign_material: material(state, foreign_tenant_id, true, UnitOfMeasure::Meter),
        foreign_center,
        foreign_machine: machine(state, foreign_tenant_id, true, foreign_center),
    }
}

fn context(role: Role) -> Context {
    let tenant_id = TenantId(Uuid::new_v4());
    let foreign_tenant_id = TenantId(Uuid::new_v4());
    let user_id = UserId(Uuid::new_v4());
    let identity = IdentityService::new(
        Arc::new(FakeIdentityRepository {
            snapshot: IdentitySnapshot {
                user: User {
                    id: user_id,
                    email: "engineering@example.test".to_owned(),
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
    let repository = Arc::new(FakeEngineering::default());
    let seed = seed(&mut lock(&repository.state), tenant_id, foreign_tenant_id);
    Context {
        service: EngineeringService::new(identity, repository.clone()),
        actor: AuthenticatedSession {
            user_id,
            session_id: SessionId(Uuid::new_v4()),
        },
        repository,
        tenant_id,
        foreign_tenant_id,
        seed,
    }
}

fn item(material_id: MaterialId, quantity: &str, unit: &str, loss: &str) -> ItemInput {
    ItemInput {
        material_id: material_id.0,
        kind: "direct_material".to_owned(),
        quantity: quantity.to_owned(),
        unit: unit.to_owned(),
        planned_loss_percent: loss.to_owned(),
    }
}

fn operation(
    sequence: i64,
    work_center_id: WorkCenterId,
    machine_id: Option<MachineId>,
) -> OperationInput {
    OperationInput {
        sequence,
        name: format!("Operação {sequence}"),
        work_center_id: work_center_id.0,
        machine_id: machine_id.map(|machine| machine.0),
        setup_minutes: "10".to_owned(),
        run_minutes_per_unit: "1.5".to_owned(),
    }
}

fn content(revision: i64, items: Vec<ItemInput>, operations: Vec<OperationInput>) -> ContentInput {
    ContentInput {
        revision,
        notes: None,
        items,
        operations,
    }
}

fn standard(context: &Context, revision: i64) -> ContentInput {
    let seed = &context.seed;
    content(
        revision,
        vec![
            item(seed.malha, "1.25", "m", "5"),
            ItemInput {
                kind: "packaging".to_owned(),
                ..item(seed.tag, "1", "unit", "0")
            },
        ],
        vec![
            operation(10, seed.corte, None),
            operation(20, seed.costura, Some(seed.reta)),
        ],
    )
}

async fn create_draft(context: &Context, variant_id: VariantId) -> VersionRecord {
    context
        .service
        .create_version(&context.actor, variant_id, Some(Uuid::new_v4()), None, None)
        .await
        .unwrap_or_else(|error| panic!("draft must be created: {error}"))
}

async fn filled_draft(context: &Context, variant_id: VariantId) -> VersionRecord {
    let draft = create_draft(context, variant_id).await;
    context
        .service
        .replace_content(&context.actor, draft.version.id(), standard(context, 1))
        .await
        .unwrap_or_else(|error| panic!("draft content must be replaced: {error}"))
}

async fn approved(context: &Context, variant_id: VariantId) -> VersionRecord {
    let draft = filled_draft(context, variant_id).await;
    let revision = i64::from(draft.version.header().revision.value());
    context
        .service
        .approve(&context.actor, draft.version.id(), revision)
        .await
        .unwrap_or_else(|error| panic!("draft must be approved: {error}"))
}

fn conflict(kind: ConflictKind) -> EngineeringApplicationError {
    EngineeringApplicationError::Conflict(kind)
}

#[test]
fn reads_require_engineering_read_and_writes_engineering_manage() {
    assert_eq!(
        required_permission(EngineeringOperation::Read),
        Permission::EngineeringRead
    );
    assert_eq!(
        required_permission(EngineeringOperation::Manage),
        Permission::EngineeringManage
    );
}

#[tokio::test]
async fn production_manager_creates_fills_approves_and_reads_a_version() {
    let context = context(Role::ProductionManager);
    let draft = create_draft(&context, context.seed.variant_m).await;
    assert_eq!(draft.version.header().number.value(), 1);
    assert_eq!(draft.version.header().status, SpecificationStatus::Draft);
    assert_eq!(draft.version.header().origin, VersionOrigin::Empty);
    assert_eq!(
        context
            .service
            .current_version(&context.actor, context.seed.variant_m)
            .await,
        Ok(None)
    );

    let filled = context
        .service
        .replace_content(&context.actor, draft.version.id(), standard(&context, 1))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(filled.version.header().revision.value(), 2);
    assert_eq!(filled.version.content().items().len(), 2);

    let approved = context
        .service
        .approve(&context.actor, draft.version.id(), 2)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        approved.version.header().status,
        SpecificationStatus::Approved
    );
    assert_eq!(
        approved.version.header().approved_by,
        Some(context.actor.user_id)
    );
    let read = context
        .service
        .get_version(&context.actor, draft.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(read.version, approved.version);
    let current = context
        .service
        .current_version(&context.actor, context.seed.variant_m)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        current.map(|record| record.version.id()),
        Some(draft.version.id())
    );
    assert_eq!(
        context.audit_actions(draft.version.id()),
        [
            "engineering.specification_version.created",
            "engineering.specification_version.updated",
            "engineering.specification_version.approved",
        ]
    );
}

#[tokio::test]
async fn auditor_reads_but_cannot_change_versions() {
    let manager = context(Role::ProductionManager);
    let version = approved(&manager, manager.seed.variant_m).await;
    let auditor = EngineeringService::new(auditor_identity(&manager), manager.repository.clone());
    assert!(
        auditor
            .get_version(&manager.actor, version.version.id())
            .await
            .is_ok()
    );
    assert_eq!(
        auditor
            .create_version(
                &manager.actor,
                manager.seed.variant_m,
                Some(Uuid::new_v4()),
                None,
                None
            )
            .await,
        Err(EngineeringApplicationError::Forbidden)
    );
    assert_eq!(
        auditor
            .approve(&manager.actor, version.version.id(), 1)
            .await,
        Err(EngineeringApplicationError::Forbidden)
    );
}

/// Identidade de auditor no tenant de `manager`.
fn auditor_identity(manager: &Context) -> IdentityService {
    let user_id = UserId(Uuid::new_v4());
    IdentityService::new(
        Arc::new(FakeIdentityRepository {
            snapshot: IdentitySnapshot {
                user: User {
                    id: user_id,
                    email: "auditor@example.test".to_owned(),
                },
                memberships: vec![TenantMembership {
                    tenant: Tenant {
                        id: manager.tenant_id,
                        name: "Fábrica".to_owned(),
                        slug: "fabrica".to_owned(),
                    },
                    membership: Membership {
                        user_id,
                        tenant_id: manager.tenant_id,
                        is_owner: false,
                        role: Role::Auditor,
                    },
                }],
                active_tenant_id: Some(manager.tenant_id),
            },
        }),
        JWT_SECRET,
    )
    .unwrap_or_else(|error| panic!("identity service must be valid: {error}"))
}

#[tokio::test]
async fn roles_without_engineering_permissions_are_forbidden_everywhere() {
    for role in [
        Role::CatalogManager,
        Role::MaterialsManager,
        Role::InventoryManager,
        Role::ProcurementManager,
        Role::CustomerManager,
    ] {
        let context = context(role);
        let variant = context.seed.variant_m;
        let version = SpecificationVersionId(Uuid::new_v4());
        let forbidden = Err(EngineeringApplicationError::Forbidden);
        assert_eq!(
            context
                .service
                .current_version(&context.actor, variant)
                .await
                .map(|_| ()),
            forbidden,
            "{role:?}"
        );
        assert_eq!(
            context
                .service
                .get_version(&context.actor, version)
                .await
                .map(|_| ()),
            forbidden
        );
        assert_eq!(
            context
                .service
                .create_version(&context.actor, variant, Some(Uuid::new_v4()), None, None)
                .await
                .map(|_| ()),
            forbidden
        );
        assert_eq!(
            context
                .service
                .replace_content(&context.actor, version, content(1, vec![], vec![]))
                .await
                .map(|_| ()),
            forbidden
        );
        assert_eq!(
            context
                .service
                .approve(&context.actor, version, 1)
                .await
                .map(|_| ()),
            forbidden
        );
    }
}

#[tokio::test]
async fn foreign_or_missing_variants_versions_and_references_are_not_found() {
    let context = context(Role::Owner);
    let seed = &context.seed;
    let not_found = Err(EngineeringApplicationError::NotFound);
    assert_eq!(
        context
            .service
            .create_version(
                &context.actor,
                seed.foreign_variant,
                Some(Uuid::new_v4()),
                None,
                None
            )
            .await
            .map(|_| ()),
        not_found
    );
    assert_eq!(
        context
            .service
            .create_version(
                &context.actor,
                VariantId(Uuid::new_v4()),
                Some(Uuid::new_v4()),
                None,
                None
            )
            .await
            .map(|_| ()),
        not_found
    );
    let foreign_version = context.foreign_version();
    assert_eq!(
        context
            .service
            .get_version(&context.actor, foreign_version)
            .await
            .map(|_| ()),
        not_found
    );
    assert_eq!(
        context
            .service
            .approve(&context.actor, foreign_version, 1)
            .await
            .map(|_| ()),
        not_found
    );
    let draft = create_draft(&context, seed.variant_m).await;
    let id = draft.version.id();
    for input in [
        content(1, vec![item(seed.foreign_material, "1", "m", "0")], vec![]),
        content(1, vec![], vec![operation(10, seed.foreign_center, None)]),
        content(
            1,
            vec![],
            vec![operation(10, seed.costura, Some(seed.foreign_machine))],
        ),
    ] {
        assert_eq!(
            context
                .service
                .replace_content(&context.actor, id, input)
                .await
                .map(|_| ()),
            not_found
        );
    }
}

#[tokio::test]
async fn second_draft_and_archived_variant_are_conflicts() {
    let context = context(Role::ProductionManager);
    create_draft(&context, context.seed.variant_m).await;
    assert_eq!(
        context
            .service
            .create_version(
                &context.actor,
                context.seed.variant_m,
                Some(Uuid::new_v4()),
                None,
                None
            )
            .await
            .map(|_| ()),
        Err(conflict(ConflictKind::DraftAlreadyExists))
    );
    assert_eq!(
        context
            .service
            .create_version(
                &context.actor,
                context.seed.archived_variant,
                Some(Uuid::new_v4()),
                None,
                None
            )
            .await
            .map(|_| ()),
        Err(conflict(ConflictKind::ArchivedVariant))
    );
}

#[tokio::test]
async fn replacing_content_validates_format_and_references() {
    let context = context(Role::ProductionManager);
    let seed = &context.seed;
    let draft = create_draft(&context, seed.variant_m).await;
    let id = draft.version.id();
    let cases = [
        (
            content(1, vec![item(seed.malha, "0", "m", "0")], vec![]),
            EngineeringApplicationError::Validation(ValidationKind::General),
        ),
        (
            content(1, vec![item(seed.malha, "1", "km", "0")], vec![]),
            EngineeringApplicationError::Validation(ValidationKind::General),
        ),
        (
            content(
                1,
                vec![ItemInput {
                    kind: "shipping".to_owned(),
                    ..item(seed.malha, "1", "m", "0")
                }],
                vec![],
            ),
            EngineeringApplicationError::Validation(ValidationKind::General),
        ),
        (
            content(1, vec![item(seed.malha, "1", "m", "100")], vec![]),
            EngineeringApplicationError::Validation(ValidationKind::General),
        ),
        (
            content(1, vec![item(seed.malha, "1.0000001", "m", "0")], vec![]),
            EngineeringApplicationError::Validation(ValidationKind::QuantityPrecision),
        ),
        (
            content(1, vec![item(seed.malha, "0.000001", "cm", "0")], vec![]),
            EngineeringApplicationError::Validation(ValidationKind::QuantityPrecision),
        ),
        (
            content(
                1,
                vec![
                    item(seed.malha, "1", "m", "0"),
                    item(seed.malha, "2", "m", "0"),
                ],
                vec![],
            ),
            EngineeringApplicationError::Validation(ValidationKind::DuplicateMaterial),
        ),
        (
            content(
                1,
                vec![],
                vec![
                    operation(10, seed.corte, None),
                    operation(10, seed.costura, None),
                ],
            ),
            EngineeringApplicationError::Validation(ValidationKind::DuplicateSequence),
        ),
        (
            content(
                1,
                vec![],
                (1..=101)
                    .map(|sequence| operation(sequence, seed.corte, None))
                    .collect(),
            ),
            EngineeringApplicationError::Validation(ValidationKind::TooManyEntries),
        ),
        (
            content(1, vec![], vec![operation(0, seed.corte, None)]),
            EngineeringApplicationError::Validation(ValidationKind::General),
        ),
        (
            content(0, vec![], vec![]),
            EngineeringApplicationError::Validation(ValidationKind::General),
        ),
        (
            content(1, vec![item(seed.malha, "1", "g", "0")], vec![]),
            conflict(ConflictKind::UnitNotAllowed),
        ),
        (
            content(
                1,
                vec![item(seed.inactive_material, "1", "unit", "0")],
                vec![],
            ),
            conflict(ConflictKind::InactiveReference),
        ),
        (
            content(1, vec![], vec![operation(10, seed.inactive_center, None)]),
            conflict(ConflictKind::InactiveReference),
        ),
        (
            content(
                1,
                vec![],
                vec![operation(20, seed.costura, Some(seed.inactive_machine))],
            ),
            conflict(ConflictKind::InactiveReference),
        ),
        (
            content(
                1,
                vec![],
                vec![operation(20, seed.costura, Some(seed.overlock))],
            ),
            conflict(ConflictKind::MachineWorkCenterMismatch),
        ),
        (
            content(7, vec![], vec![]),
            conflict(ConflictKind::StaleRevision),
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(
            context
                .service
                .replace_content(&context.actor, id, input)
                .await
                .map(|_| ()),
            Err(expected)
        );
    }
    let empty_operation = OperationInput {
        setup_minutes: "0".to_owned(),
        run_minutes_per_unit: "0".to_owned(),
        ..operation(10, seed.corte, None)
    };
    assert_eq!(
        context
            .service
            .replace_content(
                &context.actor,
                id,
                content(1, vec![], vec![empty_operation])
            )
            .await
            .map(|_| ()),
        Err(EngineeringApplicationError::Validation(
            ValidationKind::General
        ))
    );
}

#[tokio::test]
async fn inactive_reference_already_in_the_draft_is_kept() {
    let context = context(Role::ProductionManager);
    let draft = filled_draft(&context, context.seed.variant_m).await;
    context.set_material_active(context.seed.malha, false);
    let mut changed = standard(&context, 2);
    changed.items[0].quantity = "1.3".to_owned();
    let saved = context
        .service
        .replace_content(&context.actor, draft.version.id(), changed)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(saved.version.header().revision.value(), 3);
    assert_eq!(
        context
            .service
            .approve(&context.actor, draft.version.id(), 3)
            .await
            .map(|_| ()),
        Err(conflict(ConflictKind::InactiveReference))
    );
}

#[tokio::test]
async fn approval_requires_complete_content_current_revision_and_active_variant() {
    let context = context(Role::ProductionManager);
    let empty = create_draft(&context, context.seed.variant_m).await;
    assert_eq!(
        context
            .service
            .approve(&context.actor, empty.version.id(), 1)
            .await
            .map(|_| ()),
        Err(conflict(ConflictKind::IncompleteSpecification))
    );
    let filled = context
        .service
        .replace_content(&context.actor, empty.version.id(), standard(&context, 1))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        context
            .service
            .approve(&context.actor, filled.version.id(), 1)
            .await
            .map(|_| ()),
        Err(conflict(ConflictKind::StaleRevision))
    );
    context.set_variant_archived(context.seed.variant_m);
    assert_eq!(
        context
            .service
            .approve(&context.actor, filled.version.id(), 2)
            .await
            .map(|_| ()),
        Err(conflict(ConflictKind::ArchivedVariant))
    );
    // Rascunho de variante arquivada continua editável (D8).
    assert!(
        context
            .service
            .replace_content(&context.actor, filled.version.id(), standard(&context, 2))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn creation_is_idempotent_by_key_and_request() {
    let context = context(Role::ProductionManager);
    let key = Uuid::new_v4();
    let variant = context.seed.variant_m;
    let first = context
        .service
        .create_version(
            &context.actor,
            variant,
            Some(key),
            None,
            Some("Lote piloto"),
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let events = context.audit_count();
    let repeated = context
        .service
        .create_version(
            &context.actor,
            variant,
            Some(key),
            None,
            Some(" Lote piloto "),
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(repeated.version, first.version);
    assert_eq!(context.audit_count(), events);
    assert_eq!(
        context
            .service
            .create_version(&context.actor, variant, Some(key), None, Some("Outro"))
            .await
            .map(|_| ()),
        Err(conflict(ConflictKind::IdempotencyKeyReused))
    );
    assert_eq!(
        context
            .service
            .create_version(
                &context.actor,
                context.seed.variant_g,
                Some(key),
                None,
                Some("Lote piloto")
            )
            .await
            .map(|_| ()),
        Err(conflict(ConflictKind::IdempotencyKeyReused))
    );
    assert_eq!(
        context
            .service
            .create_version(&context.actor, variant, None, None, None)
            .await
            .map(|_| ()),
        Err(EngineeringApplicationError::Validation(
            ValidationKind::General
        ))
    );
}

#[tokio::test]
async fn approving_obsoletes_the_previous_version_and_repeats_idempotently() {
    let context = context(Role::ProductionManager);
    let first = approved(&context, context.seed.variant_m).await;
    let revision = context
        .service
        .create_version(
            &context.actor,
            context.seed.variant_m,
            Some(Uuid::new_v4()),
            Some(first.version.id().0),
            None,
        )
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let second = context
        .service
        .approve(&context.actor, revision.version.id(), 1)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let previous = context
        .service
        .get_version(&context.actor, first.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        previous.version.header().status,
        SpecificationStatus::Obsolete
    );
    assert_eq!(previous.version.content(), first.version.content());
    let events = context.audit_count();
    let repeated = context
        .service
        .approve(&context.actor, revision.version.id(), 1)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(repeated.version, second.version);
    assert_eq!(context.audit_count(), events);
    assert_eq!(
        context.audit_actions(first.version.id()),
        [
            "engineering.specification_version.created",
            "engineering.specification_version.updated",
            "engineering.specification_version.approved",
            "engineering.specification_version.obsoleted",
        ]
    );
}

async fn derive(
    context: &Context,
    variant_id: VariantId,
    source: SpecificationVersionId,
) -> Result<VersionRecord, EngineeringApplicationError> {
    context
        .service
        .create_version(
            &context.actor,
            variant_id,
            Some(Uuid::new_v4()),
            Some(source.0),
            None,
        )
        .await
}

#[tokio::test]
async fn revision_copies_content_with_the_next_number_without_checking_active_references() {
    let context = context(Role::ProductionManager);
    let first = approved(&context, context.seed.variant_m).await;
    // A tag ficou inativa depois da aprovação: a revisão copia mesmo assim (D4).
    context.set_material_active(context.seed.tag, false);
    let revision = derive(&context, context.seed.variant_m, first.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let header = revision.version.header();
    assert_eq!(header.number.value(), 2);
    assert_eq!(header.origin, VersionOrigin::Revision);
    assert_eq!(header.source_version_id, Some(first.version.id()));
    assert_eq!(header.status, SpecificationStatus::Draft);
    assert_eq!(header.revision, DraftRevision::INITIAL);
    assert_eq!(
        revision.version.content().items(),
        first.version.content().items()
    );
    assert_eq!(
        revision.version.content().operations(),
        first.version.content().operations()
    );
    assert_eq!(
        context.audit_actions(revision.version.id()),
        ["engineering.specification_version.revised"]
    );
    // Com o rascunho aberto, nova revisão (inclusive a partir do próprio rascunho) é conflito.
    for source in [first.version.id(), revision.version.id()] {
        assert_eq!(
            derive(&context, context.seed.variant_m, source).await,
            Err(conflict(ConflictKind::DraftAlreadyExists))
        );
    }
}

#[tokio::test]
async fn revision_from_an_obsolete_version_is_allowed() {
    let context = context(Role::ProductionManager);
    let first = approved(&context, context.seed.variant_m).await;
    context
        .service
        .make_obsolete(&context.actor, first.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let revision = derive(&context, context.seed.variant_m, first.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(revision.version.header().number.value(), 2);
    assert_eq!(revision.version.header().origin, VersionOrigin::Revision);
}

#[tokio::test]
async fn making_obsolete_applies_only_to_approved_versions_and_repeats_idempotently() {
    let context = context(Role::ProductionManager);
    let draft = create_draft(&context, context.seed.variant_g).await;
    assert_eq!(
        context
            .service
            .make_obsolete(&context.actor, draft.version.id())
            .await,
        Err(conflict(ConflictKind::InvalidTransition))
    );
    let first = approved(&context, context.seed.variant_m).await;
    let obsolete = context
        .service
        .make_obsolete(&context.actor, first.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        obsolete.version.header().status,
        SpecificationStatus::Obsolete
    );
    assert_eq!(
        obsolete.version.header().obsoleted_by,
        Some(context.actor.user_id)
    );
    assert_eq!(obsolete.version.content(), first.version.content());
    assert_eq!(
        context
            .service
            .current_version(&context.actor, context.seed.variant_m)
            .await,
        Ok(None)
    );
    let events = context.audit_count();
    let repeated = context
        .service
        .make_obsolete(&context.actor, first.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(repeated.version, obsolete.version);
    assert_eq!(context.audit_count(), events);
}

#[tokio::test]
async fn only_drafts_are_deleted_and_numbers_are_not_reused() {
    let context = context(Role::ProductionManager);
    let first = approved(&context, context.seed.variant_m).await;
    assert_eq!(
        context
            .service
            .delete_draft(&context.actor, first.version.id())
            .await,
        Err(conflict(ConflictKind::InvalidTransition))
    );
    let draft = derive(&context, context.seed.variant_m, first.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    context
        .service
        .delete_draft(&context.actor, draft.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        context
            .service
            .get_version(&context.actor, draft.version.id())
            .await,
        Err(EngineeringApplicationError::NotFound)
    );
    assert_eq!(
        context.audit_actions(draft.version.id()),
        [
            "engineering.specification_version.revised",
            "engineering.specification_version.deleted",
        ]
    );
    let next = create_draft(&context, context.seed.variant_m).await;
    assert_eq!(next.version.header().number.value(), 3);
    context
        .service
        .make_obsolete(&context.actor, first.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        context
            .service
            .delete_draft(&context.actor, first.version.id())
            .await,
        Err(conflict(ConflictKind::InvalidTransition))
    );
    assert_eq!(
        context
            .service
            .delete_draft(&context.actor, SpecificationVersionId(Uuid::new_v4()))
            .await,
        Err(EngineeringApplicationError::NotFound)
    );
}

#[tokio::test]
async fn archived_variant_still_allows_editing_deleting_drafts_and_obsoleting() {
    let context = context(Role::ProductionManager);
    let first = approved(&context, context.seed.variant_m).await;
    let draft = derive(&context, context.seed.variant_m, first.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    context.set_variant_archived(context.seed.variant_m);
    let edited = context
        .service
        .replace_content(&context.actor, draft.version.id(), standard(&context, 1))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        context
            .service
            .approve(&context.actor, draft.version.id(), 2)
            .await,
        Err(conflict(ConflictKind::ArchivedVariant))
    );
    context
        .service
        .delete_draft(&context.actor, edited.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    context
        .service
        .make_obsolete(&context.actor, first.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
}

#[tokio::test]
async fn obsoleting_and_deleting_require_manage_and_the_tenant_of_the_session() {
    let context = context(Role::ProductionManager);
    let foreign = context.foreign_version();
    assert_eq!(
        context.service.make_obsolete(&context.actor, foreign).await,
        Err(EngineeringApplicationError::NotFound)
    );
    assert_eq!(
        context.service.delete_draft(&context.actor, foreign).await,
        Err(EngineeringApplicationError::NotFound)
    );
    let auditor = EngineeringService::new(auditor_identity(&context), context.repository.clone());
    let first = approved(&context, context.seed.variant_m).await;
    assert_eq!(
        auditor
            .make_obsolete(&context.actor, first.version.id())
            .await,
        Err(EngineeringApplicationError::Forbidden)
    );
    assert_eq!(
        auditor
            .delete_draft(&context.actor, first.version.id())
            .await,
        Err(EngineeringApplicationError::Forbidden)
    );
}

#[tokio::test]
async fn copy_from_another_variant_creates_an_independent_draft() {
    let context = context(Role::ProductionManager);
    let source = approved(&context, context.seed.variant_m).await;
    // Rascunho anterior da G recebe o número 1; a cópia recebe o próximo número da G.
    let g_draft = create_draft(&context, context.seed.variant_g).await;
    context
        .service
        .delete_draft(&context.actor, g_draft.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let copy = derive(&context, context.seed.variant_g, source.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let header = copy.version.header();
    assert_eq!(header.variant_id, context.seed.variant_g);
    assert_eq!(header.origin, VersionOrigin::Copy);
    assert_eq!(header.source_version_id, Some(source.version.id()));
    assert_eq!(header.number.value(), 2);
    assert_eq!(
        copy.version.content().items(),
        source.version.content().items()
    );
    assert_eq!(
        copy.version.content().operations(),
        source.version.content().operations()
    );
    assert_eq!(
        context.audit_actions(copy.version.id()),
        ["engineering.specification_version.copied"]
    );

    // Alterar o destino não altera a origem.
    let mut changed = standard(&context, 1);
    changed.items[0].quantity = "3".to_owned();
    context
        .service
        .replace_content(&context.actor, copy.version.id(), changed)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let reread = context
        .service
        .get_version(&context.actor, source.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(reread.version, source.version);

    // Destino com rascunho aberto ou arquivado é conflito; origem de outro tenant não existe.
    assert_eq!(
        derive(&context, context.seed.variant_g, source.version.id()).await,
        Err(conflict(ConflictKind::DraftAlreadyExists))
    );
    assert_eq!(
        derive(&context, context.seed.archived_variant, source.version.id()).await,
        Err(conflict(ConflictKind::ArchivedVariant))
    );
    let foreign = context.foreign_version();
    assert_eq!(
        derive(&context, context.seed.variant_m, foreign).await,
        Err(EngineeringApplicationError::NotFound)
    );
}

#[tokio::test]
async fn copy_from_a_draft_of_another_variant_is_allowed() {
    let context = context(Role::ProductionManager);
    let source = filled_draft(&context, context.seed.variant_m).await;
    let copy = derive(&context, context.seed.variant_g, source.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(copy.version.header().origin, VersionOrigin::Copy);
    assert_eq!(copy.version.header().number.value(), 1);
    assert_eq!(
        copy.version.content().items(),
        source.version.content().items()
    );
}

#[tokio::test]
async fn listing_orders_by_number_and_validates_the_page() {
    let context = context(Role::ProductionManager);
    let first = approved(&context, context.seed.variant_m).await;
    let second = derive(&context, context.seed.variant_m, first.version.id())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let listed = context
        .service
        .list_versions(&context.actor, context.seed.variant_m, 25, 0)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        listed
            .iter()
            .map(|summary| summary.header.number.value())
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(listed[0].header.status, SpecificationStatus::Approved);
    assert_eq!(listed[1].header.id, second.version.id());
    assert_eq!(listed[1].header.origin, VersionOrigin::Revision);
    let page = context
        .service
        .list_versions(&context.actor, context.seed.variant_m, 1, 1)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].header.id, second.version.id());
    for (limit, offset) in [(0, 0), (101, 0), (25, 10_001)] {
        assert_eq!(
            context
                .service
                .list_versions(&context.actor, context.seed.variant_m, limit, offset)
                .await,
            Err(EngineeringApplicationError::Validation(
                ValidationKind::General
            ))
        );
    }
    assert_eq!(
        context
            .service
            .list_versions(&context.actor, context.seed.variant_g, 100, 10_000)
            .await,
        Ok(Vec::new())
    );
    for variant in [context.seed.foreign_variant, VariantId(Uuid::new_v4())] {
        assert_eq!(
            context
                .service
                .list_versions(&context.actor, variant, 25, 0)
                .await,
            Err(EngineeringApplicationError::NotFound)
        );
        assert_eq!(
            context
                .service
                .current_version(&context.actor, variant)
                .await,
            Err(EngineeringApplicationError::NotFound)
        );
    }
    assert_eq!(
        context
            .service
            .current_version(&context.actor, context.seed.variant_g)
            .await,
        Ok(None)
    );
}

#[tokio::test]
async fn listing_requires_engineering_read() {
    let manager = context(Role::ProductionManager);
    let auditor = EngineeringService::new(auditor_identity(&manager), manager.repository.clone());
    assert!(
        auditor
            .list_versions(&manager.actor, manager.seed.variant_m, 25, 0)
            .await
            .is_ok()
    );
    let catalog = context(Role::CatalogManager);
    assert_eq!(
        catalog
            .service
            .list_versions(&catalog.actor, catalog.seed.variant_m, 25, 0)
            .await,
        Err(EngineeringApplicationError::Forbidden)
    );
    assert_eq!(
        catalog
            .service
            .current_version(&catalog.actor, catalog.seed.variant_m)
            .await,
        Err(EngineeringApplicationError::Forbidden)
    );
}
