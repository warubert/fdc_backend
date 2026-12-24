//! Casos de uso, autorização e porta de persistência do contexto Costing.

use super::{
    CivilDate, CostEstimate, CostingError, EstimateInputs, EstimateStatus, Margin,
    OverheadHourlyRate, OverheadRateId, ProductCostSummary, StandardCost, StandardCostId,
    SummaryEntry,
    actual::{
        ActualCostResult, OrderCostFacts, OrderStage, OverheadRateOnDate, StandardUnitCost,
        Variance,
    },
};
use crate::{
    catalog::{ProductId, VariantId, VariantReference, VariantStatus},
    engineering::SpecificationVersionId,
    identity::{
        Permission, TenantId, UserId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
    pricing::Currency,
    resources::{ReportPeriod, application::Clock},
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{collections::HashMap, sync::Arc};
use thiserror::Error;
use uuid::Uuid;

/// Motivo de um conflito, refinado no contrato HTTP (ADR-016).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConflictKind {
    IncompleteEstimate,
    NoCurrentSpecification,
    ArchivedVariant,
    IdempotencyKeyReused,
    RateNotAfterLatest,
    RateBeforeToday,
    RateAlreadyEffective,
    /// Ordem sem execução (rascunho, planejada, liberada ou cancelada) não tem custo real.
    NotStarted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum CostingApplicationError {
    #[error("costing input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("costing permission is required")]
    Forbidden,
    #[error("resource was not found")]
    NotFound,
    #[error("costing operation conflicts with current state")]
    Conflict(ConflictKind),
    #[error("costing storage is unavailable")]
    Storage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum CostingRepositoryError {
    #[error("resource was not found")]
    NotFound,
    #[error("costing operation conflicts with current state")]
    Conflict(ConflictKind),
    #[error("costing domain rule failed")]
    Domain(CostingError),
    #[error("costing repository operation failed")]
    Storage,
}

/// Operações do contexto, usadas para decidir as permissões exigidas (research R9).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CostingOperation {
    /// Consultar estimativa, padrão, histórico, taxa de overhead e resumo.
    Read,
    /// Fixar padrão e incluir ou cancelar taxa de overhead.
    Manage,
    /// Custo real, variação e relatórios de custo de produção (Ciclo 22).
    ReadProduction,
}

/// Permissões exigidas por operação; todas precisam estar presentes. Escrever exige também
/// a leitura de custos.
pub const fn required_permissions(operation: CostingOperation) -> &'static [Permission] {
    match operation {
        CostingOperation::Read => &[Permission::CostingRead],
        CostingOperation::Manage => &[Permission::CostingRead, Permission::CostingManage],
        CostingOperation::ReadProduction => &[Permission::CostingRead, Permission::ProductionRead],
    }
}

/// Taxa de overhead gravada; `cancelled_at` presente indica taxa cancelada. Instantes em UTC
/// (ISO 8601).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OverheadRateRecord {
    pub id: OverheadRateId,
    pub hourly_rate: OverheadHourlyRate,
    pub effective_from: CivilDate,
    pub created_by_user_id: UserId,
    pub created_at: String,
    pub cancelled_by_user_id: Option<UserId>,
    pub cancelled_at: Option<String>,
}

/// Taxa de overhead a incluir, já validada; `id` só é usado se a chave for nova.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NewOverheadRate {
    pub id: OverheadRateId,
    pub idempotency_key: Uuid,
    pub hourly_rate: OverheadHourlyRate,
    pub effective_from: CivilDate,
}

impl NewOverheadRate {
    /// Uma repetição da chave só devolve a taxa original quando os dados são os mesmos
    /// (valores comparados numericamente: `12.0` é igual a `12.000000`).
    pub fn matches(&self, existing: &OverheadRateRecord) -> bool {
        existing.hourly_rate.value() == self.hourly_rate.value()
            && existing.effective_from == self.effective_from
    }
}

/// Resposta da consulta de vigência: `rate` ausente significa "sem taxa vigente", nunca zero.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EffectiveOverheadRate {
    pub date: CivilDate,
    pub rate: Option<OverheadRateRecord>,
}

/// Preço vigente da variante (Pricing).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PriceRecord {
    pub amount: Decimal,
    pub currency: Currency,
}

/// Resumo de um custo padrão gravado. `is_current` indica o padrão vigente da variante e
/// `specification_version_is_current` se a versão usada ainda é a vigente da ficha.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StandardCostSummaryRecord {
    pub id: StandardCostId,
    pub variant_id: VariantId,
    pub specification_version_id: SpecificationVersionId,
    pub specification_version_number: u32,
    pub specification_version_is_current: bool,
    pub is_current: bool,
    pub reference_date: CivilDate,
    pub total_cost: Decimal,
    pub created_by_user_id: UserId,
    pub created_at: String,
}

/// Custo padrão gravado: resumo e snapshot completo.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StandardCostRecord {
    pub summary: StandardCostSummaryRecord,
    pub standard: StandardCost,
}

/// Pedido de fixação; `id` só é usado se a chave for nova.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NewStandardCost {
    pub id: StandardCostId,
    pub idempotency_key: Uuid,
    pub variant_id: VariantId,
}

/// Insumos lidos para o custo de uma variante: perfil da variante, entradas do cálculo na data,
/// padrão vigente e preço vigente.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VariantCostSource {
    pub variant_id: VariantId,
    pub product_id: ProductId,
    pub sku: String,
    pub status: VariantStatus,
    pub inputs: EstimateInputs,
    pub current_standard: Option<StandardCostSummaryRecord>,
    pub price: Option<PriceRecord>,
}

/// Custo da variante: estimativa atual, padrão vigente, preço e margens (FR-015, FR-022,
/// FR-023).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VariantCostView {
    pub variant_id: VariantId,
    pub product_id: ProductId,
    pub variant_status: VariantStatus,
    pub estimate: CostEstimate,
    pub current_standard_cost: Option<StandardCostSummaryRecord>,
    pub price: Option<PriceRecord>,
    pub estimated_margin: Margin,
    pub standard_margin: Margin,
}

impl VariantCostView {
    /// Calcula a estimativa e as margens a partir dos insumos lidos.
    pub fn from_source(source: VariantCostSource) -> Result<Self, CostingError> {
        let estimate = CostEstimate::calculate(source.inputs)?;
        let price = source.price.map(|price| price.amount);
        let estimated_margin = Margin::calculate(price, estimate.total());
        let standard_margin = Margin::calculate(
            price,
            source
                .current_standard
                .as_ref()
                .map(|standard| standard.total_cost),
        );
        Ok(Self {
            variant_id: source.variant_id,
            product_id: source.product_id,
            variant_status: source.status,
            estimate,
            current_standard_cost: source.current_standard,
            price: source.price,
            estimated_margin,
            standard_margin,
        })
    }
}

/// Variantes de um produto em ordem de criação (até o limite pedido) e se havia mais.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductCostSources {
    pub variants: Vec<VariantCostSource>,
    pub truncated: bool,
}

/// Linha do resumo por produto.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VariantCostRowView {
    pub variant_id: VariantId,
    pub sku: String,
    pub variant_status: VariantStatus,
    pub estimate_status: EstimateStatus,
    pub estimated_cost: Option<Decimal>,
    pub standard_cost: Option<Decimal>,
    pub price: Option<PriceRecord>,
    pub estimated_margin: Margin,
    pub standard_margin: Margin,
}

/// Resumo de custo do produto (FR-024, FR-026).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductCostSummaryView {
    pub product_id: ProductId,
    pub reference_date: CivilDate,
    pub rows: Vec<VariantCostRowView>,
    pub totals: ProductCostSummary,
    pub truncated: bool,
}

/// Fonte do custo real de uma ordem: fatos atuais (provisório) ou snapshot congelado no
/// encerramento.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ActualCostSource {
    /// Fatos de Production, valores das saídas de material (Inventory) e taxas de overhead
    /// vigentes em cada data de trabalho.
    Live {
        facts: OrderCostFacts,
        movement_values: HashMap<Uuid, Option<Decimal>>,
        overhead_by_date: HashMap<CivilDate, OverheadRateOnDate>,
        /// Componentes unitários do padrão congelado na liberação (`None` sem padrão).
        standard_unit: Option<StandardUnitCost>,
    },
    /// Snapshot: cabeçalho da ordem copiado (sem apontamentos), resultado, instante e os
    /// componentes unitários do padrão congelado.
    Frozen {
        facts: OrderCostFacts,
        result: ActualCostResult,
        frozen_at: String,
        standard_unit: StandardUnitCost,
    },
}

/// Variação padrão × real da ordem (provisória ou do snapshot).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VarianceView {
    pub order_id: Uuid,
    pub standard_cost_id: StandardCostId,
    pub is_provisional: bool,
    pub good_quantity: u32,
    pub variance: Variance,
    pub planned_setup_minutes: Decimal,
    pub rework_cost: Option<Decimal>,
}

/// Custo real da ordem (provisório ou congelado).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActualCostView {
    pub order_id: Uuid,
    pub order_number: u32,
    pub variant_id: VariantId,
    pub status: OrderStage,
    pub is_provisional: bool,
    pub good_quantity: u32,
    pub scrap_quantity: u32,
    pub result: ActualCostResult,
    pub frozen_at: Option<String>,
}

impl ActualCostView {
    /// Completo quando não há pendência (total disponível).
    pub fn is_complete(&self) -> bool {
        self.result.issues.is_empty() && self.result.components.total.is_some()
    }

    fn from_facts(
        facts: &OrderCostFacts,
        result: ActualCostResult,
        frozen_at: Option<String>,
    ) -> Self {
        Self {
            order_id: facts.order_id,
            order_number: facts.order_number,
            variant_id: facts.variant_id,
            status: facts.status,
            is_provisional: frozen_at.is_none(),
            good_quantity: facts.good_quantity,
            scrap_quantity: facts.scrap_quantity,
            result,
            frozen_at,
        }
    }
}

/// Filtros dos relatórios de custo: período de encerramento (datas UTC, obrigatórias) e
/// paginação; texto validado depois da autorização.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CostReportQuery {
    pub closed_from: Option<String>,
    pub closed_to: Option<String>,
    pub variant_id: Option<VariantId>,
    pub limit: u32,
    pub offset: u32,
}

/// Página de relatório com o total de linhas.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReportPage<T> {
    pub items: Vec<T>,
    pub total: u64,
}

/// Linha do relatório de custo por ordem encerrada (lida dos snapshots).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderCostReportRow {
    pub order_id: Uuid,
    pub order_number: u32,
    /// Variante com SKU e produto atuais do catálogo (ADR-025).
    pub variant: VariantReference,
    pub closed_at: String,
    pub good_quantity: u32,
    pub scrap_quantity: u32,
    pub is_complete: bool,
    pub actual_total: Option<Decimal>,
    pub unit_cost: Option<Decimal>,
    /// Padrão unitário congelado × peças boas.
    pub standard_total: Decimal,
    /// Real − padrão; `None` com custo incompleto ou zero peças.
    pub variance_total: Option<Decimal>,
}

/// Linha do relatório por variante; médias e somas só das ordens completas.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VariantCostReportRow {
    /// Variante com SKU e produto atuais do catálogo (ADR-025).
    pub variant: VariantReference,
    pub orders: u64,
    pub incomplete_orders: u64,
    pub good_quantity: u64,
    pub actual_total: Option<Decimal>,
    pub average_unit_cost: Option<Decimal>,
    pub current_standard_unit_cost: Option<Decimal>,
    pub variance_total: Option<Decimal>,
}

/// Máximo de variantes no resumo por produto.
pub const MAX_SUMMARY_VARIANTS: usize = 100;

/// Persistência do contexto. Todo método recebe o tenant autorizado; toda mutação grava a
/// auditoria na mesma transação. Insumos de outros contextos são lidos pelos adapters dos
/// contextos donos (research R2).
#[async_trait]
pub trait CostingRepository: Send + Sync {
    /// Histórico por início crescente, com as canceladas.
    async fn list_overhead_rates(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<OverheadRateRecord>, CostingRepositoryError>;
    /// Taxa vigente na data (`OverheadSchedule::effective_on`), se houver.
    async fn effective_overhead_rate(
        &self,
        tenant_id: TenantId,
        date: CivilDate,
    ) -> Result<Option<OverheadRateRecord>, CostingRepositoryError>;
    /// Inclui numa transação: trava o cabeçalho da loja, resolve a chave de idempotência e só
    /// então aplica `OverheadSchedule::validate_new_rate`, gravando a auditoria.
    async fn append_overhead_rate(
        &self,
        tenant_id: TenantId,
        rate: &NewOverheadRate,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<OverheadRateRecord, CostingRepositoryError>;
    /// Cancela sob lock; idempotente para taxa já cancelada; exige início depois de hoje.
    async fn cancel_overhead_rate(
        &self,
        tenant_id: TenantId,
        rate_id: OverheadRateId,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<OverheadRateRecord, CostingRepositoryError>;
    /// Insumos do custo da variante na data, numa transação curta de leitura; `NotFound` se a
    /// variante não existe no tenant.
    async fn variant_cost_source(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        date: CivilDate,
    ) -> Result<VariantCostSource, CostingRepositoryError>;
    /// Fixa numa transação (research R6/R7): trava o cabeçalho da variante, resolve a chave
    /// (mesma variante → original; outra → `IdempotencyKeyReused`), recusa variante arquivada,
    /// calcula a estimativa na data, aplica `StandardCost::fix_from`, grava o snapshot, troca o
    /// padrão vigente e audita.
    async fn fix_standard_cost(
        &self,
        tenant_id: TenantId,
        request: &NewStandardCost,
        today: CivilDate,
        actor_user_id: UserId,
    ) -> Result<StandardCostRecord, CostingRepositoryError>;
    /// Histórico da variante, do mais recente ao mais antigo; `NotFound` sem a variante.
    async fn list_standard_costs(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<StandardCostSummaryRecord>, CostingRepositoryError>;
    /// Snapshot completo do tenant.
    async fn get_standard_cost(
        &self,
        tenant_id: TenantId,
        standard_cost_id: StandardCostId,
    ) -> Result<StandardCostRecord, CostingRepositoryError>;
    /// Insumos de até `limit` variantes do produto em ordem de criação, em lote numa transação
    /// de leitura (research R12); `NotFound` se o produto não existe no tenant.
    async fn product_cost_sources(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        date: CivilDate,
        limit: usize,
    ) -> Result<ProductCostSources, CostingRepositoryError>;
    /// Snapshot da ordem encerrada ou, sem snapshot, os fatos atuais numa transação de leitura;
    /// `NotFound` se a ordem não existe no tenant.
    async fn actual_cost_source(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
    ) -> Result<ActualCostSource, CostingRepositoryError>;
    /// Snapshots com encerramento no período (UTC), por `closed_at` desc, `id`.
    async fn order_cost_report(
        &self,
        tenant_id: TenantId,
        period: ReportPeriod,
        variant_id: Option<VariantId>,
        limit: u32,
        offset: u32,
    ) -> Result<ReportPage<OrderCostReportRow>, CostingRepositoryError>;
    /// Agregado por variante dos snapshots com encerramento no período, por `variant_id`.
    async fn variant_cost_report(
        &self,
        tenant_id: TenantId,
        period: ReportPeriod,
        limit: u32,
        offset: u32,
    ) -> Result<ReportPage<VariantCostReportRow>, CostingRepositoryError>;
}

#[derive(Clone)]
pub struct CostingService {
    identity: IdentityService,
    repository: Arc<dyn CostingRepository>,
    clock: Arc<dyn Clock>,
}

impl CostingService {
    pub fn new(
        identity: IdentityService,
        repository: Arc<dyn CostingRepository>,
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
        operation: CostingOperation,
    ) -> Result<TenantId, CostingApplicationError> {
        let mut tenant_id = None;
        for permission in required_permissions(operation) {
            let authorized = self
                .identity
                .require_permission(actor, *permission)
                .await
                .map_err(map_identity_error)?;
            tenant_id = Some(authorized);
        }
        tenant_id.ok_or(CostingApplicationError::Forbidden)
    }

    fn today(&self) -> CivilDate {
        self.clock.today_utc()
    }

    fn repository(&self) -> &dyn CostingRepository {
        self.repository.as_ref()
    }
}

/// Taxa de overhead da loja (US3). Valores e datas chegam como texto para que a validação
/// aconteça depois da autorização (401 → 403 → 422 → chave → 404 → 409).
impl CostingService {
    pub async fn add_overhead_rate(
        &self,
        actor: &AuthenticatedSession,
        idempotency_key: Option<Uuid>,
        hourly_rate: &str,
        effective_from: &str,
    ) -> Result<OverheadRateRecord, CostingApplicationError> {
        let tenant_id = self.authorize(actor, CostingOperation::Manage).await?;
        let hourly_rate = OverheadHourlyRate::parse(hourly_rate).map_err(map_domain_error)?;
        let effective_from = parse_date(effective_from)?;
        let idempotency_key = idempotency_key.ok_or(CostingApplicationError::Validation)?;
        let rate = NewOverheadRate {
            id: OverheadRateId(Uuid::new_v4()),
            idempotency_key,
            hourly_rate,
            effective_from,
        };
        self.repository()
            .append_overhead_rate(tenant_id, &rate, self.today(), actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn cancel_overhead_rate(
        &self,
        actor: &AuthenticatedSession,
        rate_id: OverheadRateId,
    ) -> Result<OverheadRateRecord, CostingApplicationError> {
        let tenant_id = self.authorize(actor, CostingOperation::Manage).await?;
        self.repository()
            .cancel_overhead_rate(tenant_id, rate_id, self.today(), actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_overhead_rates(
        &self,
        actor: &AuthenticatedSession,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<OverheadRateRecord>, CostingApplicationError> {
        let tenant_id = self.authorize(actor, CostingOperation::Read).await?;
        validate_page(limit, offset)?;
        self.repository()
            .list_overhead_rates(tenant_id, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    /// Sem data, usa a data atual em UTC.
    pub async fn effective_overhead_rate(
        &self,
        actor: &AuthenticatedSession,
        date: Option<&str>,
    ) -> Result<EffectiveOverheadRate, CostingApplicationError> {
        let tenant_id = self.authorize(actor, CostingOperation::Read).await?;
        let date = match date {
            Some(date) => parse_date(date)?,
            None => self.today(),
        };
        let rate = self
            .repository()
            .effective_overhead_rate(tenant_id, date)
            .await
            .map_err(map_repository_error)?;
        Ok(EffectiveOverheadRate { date, rate })
    }
}

/// Custo da variante (US2): estimativa sob demanda na data atual (UTC), sem gravar nada.
impl CostingService {
    pub async fn variant_cost(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
    ) -> Result<VariantCostView, CostingApplicationError> {
        let tenant_id = self.authorize(actor, CostingOperation::Read).await?;
        let source = self
            .repository()
            .variant_cost_source(tenant_id, variant_id, self.today())
            .await
            .map_err(map_repository_error)?;
        VariantCostView::from_source(source).map_err(map_domain_error)
    }
}

/// Custo padrão (US4): fixação idempotente, histórico e consulta do snapshot.
impl CostingService {
    pub async fn fix_standard_cost(
        &self,
        actor: &AuthenticatedSession,
        idempotency_key: Option<Uuid>,
        variant_id: VariantId,
    ) -> Result<StandardCostRecord, CostingApplicationError> {
        let tenant_id = self.authorize(actor, CostingOperation::Manage).await?;
        let idempotency_key = idempotency_key.ok_or(CostingApplicationError::Validation)?;
        let request = NewStandardCost {
            id: StandardCostId(Uuid::new_v4()),
            idempotency_key,
            variant_id,
        };
        self.repository()
            .fix_standard_cost(tenant_id, &request, self.today(), actor.user_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_standard_costs(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<StandardCostSummaryRecord>, CostingApplicationError> {
        let tenant_id = self.authorize(actor, CostingOperation::Read).await?;
        validate_page(limit, offset)?;
        self.repository()
            .list_standard_costs(tenant_id, variant_id, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_standard_cost(
        &self,
        actor: &AuthenticatedSession,
        standard_cost_id: StandardCostId,
    ) -> Result<StandardCostRecord, CostingApplicationError> {
        let tenant_id = self.authorize(actor, CostingOperation::Read).await?;
        self.repository()
            .get_standard_cost(tenant_id, standard_cost_id)
            .await
            .map_err(map_repository_error)
    }
}

/// Resumo por produto (US5): estimativas, padrões, preços e margens das variantes.
impl CostingService {
    pub async fn product_cost_summary(
        &self,
        actor: &AuthenticatedSession,
        product_id: ProductId,
    ) -> Result<ProductCostSummaryView, CostingApplicationError> {
        let tenant_id = self.authorize(actor, CostingOperation::Read).await?;
        let reference_date = self.today();
        let sources = self
            .repository()
            .product_cost_sources(tenant_id, product_id, reference_date, MAX_SUMMARY_VARIANTS)
            .await
            .map_err(map_repository_error)?;
        let rows = sources
            .variants
            .into_iter()
            .map(|source| {
                let sku = source.sku.clone();
                let view = VariantCostView::from_source(source)?;
                Ok(VariantCostRowView {
                    variant_id: view.variant_id,
                    sku,
                    variant_status: view.variant_status,
                    estimate_status: view.estimate.status,
                    estimated_cost: view.estimate.total(),
                    standard_cost: view
                        .current_standard_cost
                        .as_ref()
                        .map(|standard| standard.total_cost),
                    price: view.price,
                    estimated_margin: view.estimated_margin,
                    standard_margin: view.standard_margin,
                })
            })
            .collect::<Result<Vec<_>, CostingError>>()
            .map_err(map_domain_error)?;
        let entries: Vec<SummaryEntry> = rows
            .iter()
            .map(|row| SummaryEntry {
                estimate_status: row.estimate_status,
                estimated_cost: row.estimated_cost,
                standard_cost: row.standard_cost,
            })
            .collect();
        Ok(ProductCostSummaryView {
            product_id,
            reference_date,
            totals: ProductCostSummary::aggregate(&entries),
            rows,
            truncated: sources.truncated,
        })
    }
}

/// Custo real da ordem de produção (Ciclo 22, US2/US3).
impl CostingService {
    pub async fn get_actual_cost(
        &self,
        actor: &AuthenticatedSession,
        order_id: Uuid,
    ) -> Result<ActualCostView, CostingApplicationError> {
        let tenant_id = self
            .authorize(actor, CostingOperation::ReadProduction)
            .await?;
        let source = self
            .repository()
            .actual_cost_source(tenant_id, order_id)
            .await
            .map_err(map_repository_error)?;
        actual_cost_view(source)
    }
}

/// Calcula o provisório ou devolve o snapshot; ordem sem execução → `NotStarted` (D7).
/// Devolve também o padrão unitário congelado e os fatos do cabeçalho.
fn evaluate_source(
    source: ActualCostSource,
) -> Result<(ActualCostView, Option<StandardUnitCost>, OrderCostFacts), CostingApplicationError> {
    match source {
        ActualCostSource::Frozen {
            facts,
            result,
            frozen_at,
            standard_unit,
        } => Ok((
            ActualCostView::from_facts(&facts, result, Some(frozen_at)),
            Some(standard_unit),
            facts,
        )),
        ActualCostSource::Live {
            facts,
            movement_values,
            overhead_by_date,
            standard_unit,
        } => {
            if !facts.status.has_execution() {
                return Err(CostingApplicationError::Conflict(ConflictKind::NotStarted));
            }
            let result = ActualCostResult::compute(&facts, &movement_values, &overhead_by_date)
                .map_err(map_domain_error)?;
            Ok((
                ActualCostView::from_facts(&facts, result, None),
                standard_unit,
                facts,
            ))
        }
    }
}

fn actual_cost_view(source: ActualCostSource) -> Result<ActualCostView, CostingApplicationError> {
    evaluate_source(source).map(|(view, _, _)| view)
}

/// Variação da ordem (Ciclo 22, US4): sobre o snapshot, se encerrada; senão, sobre o cálculo
/// provisório e o padrão congelado na liberação (decisão D9).
impl CostingService {
    pub async fn get_variance(
        &self,
        actor: &AuthenticatedSession,
        order_id: Uuid,
    ) -> Result<VarianceView, CostingApplicationError> {
        let tenant_id = self
            .authorize(actor, CostingOperation::ReadProduction)
            .await?;
        let source = self
            .repository()
            .actual_cost_source(tenant_id, order_id)
            .await
            .map_err(map_repository_error)?;
        let (view, standard_unit, facts) = evaluate_source(source)?;
        let standard_unit = standard_unit.ok_or(CostingApplicationError::Storage)?;
        let standard_cost_id = facts
            .standard_cost_id
            .ok_or(CostingApplicationError::Storage)?;
        let variance =
            Variance::compute(&standard_unit, &view.result.components, view.good_quantity)
                .map_err(map_domain_error)?;
        Ok(VarianceView {
            order_id: view.order_id,
            standard_cost_id,
            is_provisional: view.is_provisional,
            good_quantity: view.good_quantity,
            variance,
            planned_setup_minutes: facts.planned_setup_minutes,
            rework_cost: view.result.rework_cost,
        })
    }
}

/// Relatórios de custo (Ciclo 22, US5): `costing.read` + `production.read`, período
/// obrigatório de até 366 dias e paginação limitada.
impl CostingService {
    pub async fn order_cost_report(
        &self,
        actor: &AuthenticatedSession,
        query: CostReportQuery,
    ) -> Result<ReportPage<OrderCostReportRow>, CostingApplicationError> {
        let tenant_id = self
            .authorize(actor, CostingOperation::ReadProduction)
            .await?;
        let period = report_period(&query)?;
        self.repository()
            .order_cost_report(
                tenant_id,
                period,
                query.variant_id,
                query.limit,
                query.offset,
            )
            .await
            .map_err(map_repository_error)
    }

    pub async fn variant_cost_report(
        &self,
        actor: &AuthenticatedSession,
        query: CostReportQuery,
    ) -> Result<ReportPage<VariantCostReportRow>, CostingApplicationError> {
        let tenant_id = self
            .authorize(actor, CostingOperation::ReadProduction)
            .await?;
        let period = report_period(&query)?;
        self.repository()
            .variant_cost_report(tenant_id, period, query.limit, query.offset)
            .await
            .map_err(map_repository_error)
    }
}

fn report_period(query: &CostReportQuery) -> Result<ReportPeriod, CostingApplicationError> {
    let from = parse_date(
        query
            .closed_from
            .as_deref()
            .ok_or(CostingApplicationError::Validation)?,
    )?;
    let to = parse_date(
        query
            .closed_to
            .as_deref()
            .ok_or(CostingApplicationError::Validation)?,
    )?;
    let period = ReportPeriod::new(from, to).map_err(|_| CostingApplicationError::Validation)?;
    validate_page(query.limit, query.offset)?;
    Ok(period)
}

/// Data civil `AAAA-MM-DD` entre 2000-01-01 e 9999-12-31.
fn parse_date(text: &str) -> Result<CivilDate, CostingApplicationError> {
    CivilDate::parse(text).map_err(|_| CostingApplicationError::Validation)
}

fn validate_page(limit: u32, offset: u32) -> Result<(), CostingApplicationError> {
    if !crate::application::is_valid_page(limit, offset) {
        return Err(CostingApplicationError::Validation);
    }
    Ok(())
}

fn map_domain_error(error: CostingError) -> CostingApplicationError {
    match error {
        CostingError::Validation => CostingApplicationError::Validation,
        CostingError::RateNotAfterLatest => {
            CostingApplicationError::Conflict(ConflictKind::RateNotAfterLatest)
        }
        CostingError::RateBeforeToday => {
            CostingApplicationError::Conflict(ConflictKind::RateBeforeToday)
        }
        CostingError::RateAlreadyEffective => {
            CostingApplicationError::Conflict(ConflictKind::RateAlreadyEffective)
        }
        CostingError::IncompleteEstimate => {
            CostingApplicationError::Conflict(ConflictKind::IncompleteEstimate)
        }
        CostingError::NoCurrentSpecification => {
            CostingApplicationError::Conflict(ConflictKind::NoCurrentSpecification)
        }
        CostingError::Overflow => CostingApplicationError::Storage,
    }
}

fn map_repository_error(error: CostingRepositoryError) -> CostingApplicationError {
    match error {
        CostingRepositoryError::NotFound => CostingApplicationError::NotFound,
        CostingRepositoryError::Conflict(kind) => CostingApplicationError::Conflict(kind),
        CostingRepositoryError::Domain(error) => map_domain_error(error),
        CostingRepositoryError::Storage => CostingApplicationError::Storage,
    }
}

fn map_identity_error(error: IdentityError) -> CostingApplicationError {
    match error {
        IdentityError::Unauthenticated => CostingApplicationError::Unauthenticated,
        IdentityError::Forbidden | IdentityError::Conflict => CostingApplicationError::Forbidden,
        IdentityError::Validation => CostingApplicationError::Validation,
        IdentityError::Unavailable | IdentityError::Internal => CostingApplicationError::Storage,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/costing/application.rs"]
mod tests;
