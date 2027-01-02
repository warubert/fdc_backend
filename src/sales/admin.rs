//! Operação administrativa de pedidos e indicadores (ADR-035). A autorização, a persistência,
//! o fuso da loja e a expedição chegam por portas; nada aqui afirma pagamento recebido.

use super::{
    checkout::{OrderRecord, OrderStorageError},
    metrics::{LocalDate, MetricsData, Period, SalesMetrics},
    order::{
        Cancellation, Confirmation, FulfillmentStatus, OrderError, OrderState, OrderStatus,
        PaymentStatus, StoreCancellation,
    },
};
use crate::{
    application::{Clock, is_valid_page},
    identity::{TenantId, UserId},
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

const PAGE_DEFAULT: u32 = 50;
const TOP_DEFAULT: u32 = 10;
const TOP_MAX: u32 = 50;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum OrderAdminError {
    #[error("order input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("order permission is required")]
    Forbidden,
    #[error("order was not found")]
    NotFound,
    #[error("order transition is not allowed")]
    TransitionNotAllowed,
    #[error("order storage is unavailable")]
    Unavailable,
    #[error("order operation failed")]
    Internal,
}

impl From<OrderStorageError> for OrderAdminError {
    fn from(_: OrderStorageError) -> Self {
        Self::Unavailable
    }
}

impl From<OrderError> for OrderAdminError {
    fn from(error: OrderError) -> Self {
        match error {
            OrderError::Validation => Self::Validation,
            OrderError::EmptyCart => Self::Internal,
            OrderError::NotCancellable | OrderError::TransitionNotAllowed => {
                Self::TransitionNotAllowed
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OrderPermission {
    Read,
    Manage,
    /// Custo e lucro das vendas (ADR-042).
    ReadCosts,
}

/// Loja ativa da sessão e quem opera.
#[derive(Clone, Copy, Debug)]
pub struct StaffScope {
    pub tenant_id: TenantId,
    pub user_id: UserId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum StaffError {
    #[error("authentication is required")]
    Unauthenticated,
    #[error("permission is required")]
    Forbidden,
    #[error("identity is unavailable")]
    Unavailable,
    #[error("authorization failed")]
    Internal,
}

impl From<StaffError> for OrderAdminError {
    fn from(error: StaffError) -> Self {
        match error {
            StaffError::Unauthenticated => Self::Unauthenticated,
            StaffError::Forbidden => Self::Forbidden,
            StaffError::Unavailable => Self::Unavailable,
            StaffError::Internal => Self::Internal,
        }
    }
}

/// Sessão administrativa de uma requisição, implementada pelo Identity.
#[async_trait]
pub trait StaffAccess: Send + Sync {
    async fn require(&self, permission: OrderPermission) -> Result<StaffScope, StaffError>;
}

/// Filtros como chegaram na consulta.
#[derive(Clone, Debug, Default)]
pub struct OrderListInput {
    pub status: Option<String>,
    pub fulfillment_status: Option<String>,
    pub created_from: Option<String>,
    pub created_to: Option<String>,
    pub number: Option<String>,
    pub customer_id: Option<String>,
    pub limit: Option<String>,
    pub offset: Option<String>,
}

/// Filtros validados; as datas valem no fuso da loja.
#[derive(Clone, Debug)]
pub struct OrderFilter {
    pub status: Option<OrderStatus>,
    pub fulfillment: Option<FulfillmentStatus>,
    pub created_from: Option<LocalDate>,
    pub created_to: Option<LocalDate>,
    pub timezone: String,
    pub number: Option<i64>,
    pub customer_id: Option<Uuid>,
    pub limit: u32,
    pub offset: u32,
}

/// Linha da listagem; o estado já considera o prazo.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminOrderSummary {
    pub id: Uuid,
    pub number: i64,
    pub status: OrderStatus,
    pub payment_status: PaymentStatus,
    pub fulfillment_status: FulfillmentStatus,
    pub contact_name: String,
    pub customer_id: Option<Uuid>,
    /// Soma das quantidades.
    pub item_count: i64,
    pub total: Decimal,
    pub currency: String,
    pub created_at: String,
    pub expires_at: String,
}

#[derive(Clone, Debug)]
pub struct OrderPage {
    pub items: Vec<AdminOrderSummary>,
    pub limit: u32,
    pub offset: u32,
}

/// Expedição do pedido como o Sales a mostra; instantes em RFC 3339 UTC.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShipmentView {
    pub id: Uuid,
    pub status: String,
    pub carrier: Option<String>,
    pub tracking_code: Option<String>,
    pub shipped_at: String,
    pub events: Vec<ShipmentEventView>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShipmentEventView {
    pub position: u16,
    pub kind: String,
    pub occurred_at: String,
    pub recorded_at: String,
    pub description: Option<String>,
    pub carrier: Option<String>,
    pub tracking_code: Option<String>,
    pub actor_user_id: Uuid,
}

#[async_trait]
pub trait OrderAdminReader: Send + Sync {
    /// Do mais recente para o mais antigo, sem gravar a expiração.
    async fn list(
        &self,
        tenant_id: TenantId,
        filter: &OrderFilter,
        now_unix: i64,
    ) -> Result<Vec<AdminOrderSummary>, OrderStorageError>;

    async fn find(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
    ) -> Result<Option<OrderRecord>, OrderStorageError>;
}

/// Unit of Work das operações da loja: cada método é uma transação.
#[async_trait]
pub trait OrderOperations: Send + Sync {
    async fn expire(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
        now_unix: i64,
    ) -> Result<(), OrderStorageError>;

    /// `false` quando o pedido já não aguardava pagamento dentro do prazo.
    async fn confirm(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
        actor: UserId,
        now_unix: i64,
    ) -> Result<bool, OrderStorageError>;

    /// `false` quando o pedido já não podia ser cancelado pela loja.
    async fn cancel_by_store(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
        actor: UserId,
        cancellation: &StoreCancellation,
        now_unix: i64,
    ) -> Result<bool, OrderStorageError>;
}

/// Fuso IANA da loja, do Storefront.
#[async_trait]
pub trait StoreCalendar: Send + Sync {
    async fn timezone(&self, tenant_id: TenantId) -> Result<String, OrderStorageError>;
}

/// Expedição do pedido, do contexto dono dela.
#[async_trait]
pub trait ShipmentViewReader: Send + Sync {
    async fn shipment_of_order(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
    ) -> Result<Option<ShipmentView>, OrderStorageError>;
}

#[async_trait]
pub trait SalesMetricsReader: Send + Sync {
    async fn read(
        &self,
        tenant_id: TenantId,
        period: &Period,
        timezone: &str,
        top: u32,
        now_unix: i64,
    ) -> Result<MetricsData, OrderStorageError>;
}

#[derive(Clone)]
pub struct OrderAdminService {
    reader: Arc<dyn OrderAdminReader>,
    operations: Arc<dyn OrderOperations>,
    calendar: Arc<dyn StoreCalendar>,
    shipments: Arc<dyn ShipmentViewReader>,
    metrics: Arc<dyn SalesMetricsReader>,
    clock: Arc<dyn Clock>,
}

/// Valor opcional da consulta; presente e ilegível é recusado.
fn parsed<T>(
    value: Option<&str>,
    parse: impl FnOnce(&str) -> Option<T>,
) -> Result<Option<T>, OrderAdminError> {
    value
        .map(|value| parse(value).ok_or(OrderAdminError::Validation))
        .transpose()
}

fn date(value: &str) -> Option<LocalDate> {
    LocalDate::parse(value).ok()
}

impl OrderAdminService {
    pub fn new(
        reader: Arc<dyn OrderAdminReader>,
        operations: Arc<dyn OrderOperations>,
        calendar: Arc<dyn StoreCalendar>,
        shipments: Arc<dyn ShipmentViewReader>,
        metrics: Arc<dyn SalesMetricsReader>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            reader,
            operations,
            calendar,
            shipments,
            metrics,
            clock,
        }
    }

    /// Usado antes de recusar um corpo inválido.
    pub async fn authorize_manage(&self, access: &dyn StaffAccess) -> Result<(), OrderAdminError> {
        access.require(OrderPermission::Manage).await?;
        Ok(())
    }

    pub async fn list(
        &self,
        access: &dyn StaffAccess,
        input: OrderListInput,
    ) -> Result<OrderPage, OrderAdminError> {
        let tenant_id = access.require(OrderPermission::Read).await?.tenant_id;
        let created_from = parsed(input.created_from.as_deref(), date)?;
        let created_to = parsed(input.created_to.as_deref(), date)?;
        if created_from
            .zip(created_to)
            .is_some_and(|(from, to)| from > to)
        {
            return Err(OrderAdminError::Validation);
        }
        let limit =
            parsed(input.limit.as_deref(), |value| value.parse().ok())?.unwrap_or(PAGE_DEFAULT);
        let offset = parsed(input.offset.as_deref(), |value| value.parse().ok())?.unwrap_or(0);
        if !is_valid_page(limit, offset) {
            return Err(OrderAdminError::Validation);
        }
        let filter = OrderFilter {
            status: parsed(input.status.as_deref(), OrderStatus::from_key)?,
            fulfillment: parsed(
                input.fulfillment_status.as_deref(),
                FulfillmentStatus::from_key,
            )?,
            created_from,
            created_to,
            number: parsed(input.number.as_deref(), |value| {
                value.parse().ok().filter(|number: &i64| *number >= 1)
            })?,
            customer_id: parsed(input.customer_id.as_deref(), |value| {
                Uuid::parse_str(value).ok()
            })?,
            limit,
            offset,
            timezone: self.calendar.timezone(tenant_id).await?,
        };
        let items = self
            .reader
            .list(tenant_id, &filter, self.clock.now_unix())
            .await?;
        Ok(OrderPage {
            items,
            limit,
            offset,
        })
    }

    /// `order_id` `None` é um identificador malformado, indistinguível de inexistente.
    pub async fn get(
        &self,
        access: &dyn StaffAccess,
        order_id: Option<Uuid>,
    ) -> Result<OrderRecord, OrderAdminError> {
        let tenant_id = access.require(OrderPermission::Read).await?.tenant_id;
        let order = self.load(tenant_id, order_id).await?;
        self.detail(tenant_id, order).await
    }

    /// Repetir devolve o pedido atual, sem efeito.
    pub async fn confirm(
        &self,
        access: &dyn StaffAccess,
        order_id: Option<Uuid>,
    ) -> Result<OrderRecord, OrderAdminError> {
        let scope = access.require(OrderPermission::Manage).await?;
        let tenant_id = scope.tenant_id;
        let mut order = self.load(tenant_id, order_id).await?;
        let now = self.clock.now_unix();
        if state(&order).confirm(now)? == Confirmation::Apply {
            let applied = self
                .operations
                .confirm(tenant_id, order.id, scope.user_id, now)
                .await?;
            order = self.load(tenant_id, order_id).await?;
            // Sem aplicar, outra transação mudou o pedido: decide de novo sobre o atual.
            if !applied && state(&order).confirm(now)? == Confirmation::Apply {
                return Err(OrderAdminError::Unavailable);
            }
        }
        self.detail(tenant_id, order).await
    }

    /// Repetir devolve o cancelamento original, ainda que o motivo seja outro.
    pub async fn cancel(
        &self,
        access: &dyn StaffAccess,
        order_id: Option<Uuid>,
        reason: Option<&str>,
        note: Option<&str>,
    ) -> Result<OrderRecord, OrderAdminError> {
        let scope = access.require(OrderPermission::Manage).await?;
        let tenant_id = scope.tenant_id;
        let cancellation =
            StoreCancellation::new(reason.ok_or(OrderAdminError::Validation)?, note)?;
        let mut order = self.load(tenant_id, order_id).await?;
        let now = self.clock.now_unix();
        if state(&order).cancel_by_store(now)? == Cancellation::Apply {
            let applied = self
                .operations
                .cancel_by_store(tenant_id, order.id, scope.user_id, &cancellation, now)
                .await?;
            order = self.load(tenant_id, order_id).await?;
            if !applied && state(&order).cancel_by_store(now)? == Cancellation::Apply {
                return Err(OrderAdminError::Unavailable);
            }
        }
        self.detail(tenant_id, order).await
    }

    pub async fn metrics(
        &self,
        access: &dyn StaffAccess,
        from: Option<&str>,
        to: Option<&str>,
        top: Option<&str>,
    ) -> Result<SalesMetrics, OrderAdminError> {
        let tenant_id = access.require(OrderPermission::Read).await?.tenant_id;
        let show_costs = match access.require(OrderPermission::ReadCosts).await {
            Ok(_) => true,
            Err(StaffError::Forbidden) => false,
            Err(error) => return Err(error.into()),
        };
        let required =
            |value: Option<&str>| value.and_then(date).ok_or(OrderAdminError::Validation);
        let period =
            Period::new(required(from)?, required(to)?).map_err(|_| OrderAdminError::Validation)?;
        let top = parsed(top, |value| {
            value.parse().ok().filter(|top| (1..=TOP_MAX).contains(top))
        })?
        .unwrap_or(TOP_DEFAULT);
        let timezone = self.calendar.timezone(tenant_id).await?;
        let data = self
            .metrics
            .read(tenant_id, &period, &timezone, top, self.clock.now_unix())
            .await?;
        Ok(SalesMetrics::new(period, timezone, data, show_costs))
    }

    /// Lê o pedido da loja, gravando antes a expiração se o prazo venceu.
    async fn load(
        &self,
        tenant_id: TenantId,
        order_id: Option<Uuid>,
    ) -> Result<OrderRecord, OrderAdminError> {
        let order_id = order_id.ok_or(OrderAdminError::NotFound)?;
        let find = || async {
            self.reader
                .find(tenant_id, order_id)
                .await?
                .ok_or(OrderAdminError::NotFound)
        };
        let order = find().await?;
        let now = self.clock.now_unix();
        if order.status != OrderStatus::AwaitingPayment || now < order.expires_at_unix {
            return Ok(order);
        }
        self.operations.expire(tenant_id, order_id, now).await?;
        find().await
    }

    async fn detail(
        &self,
        tenant_id: TenantId,
        mut order: OrderRecord,
    ) -> Result<OrderRecord, OrderAdminError> {
        order.shipment = self
            .shipments
            .shipment_of_order(tenant_id, order.id)
            .await?;
        Ok(order)
    }
}

fn state(order: &OrderRecord) -> OrderState {
    OrderState {
        status: order.status,
        fulfillment: order.fulfillment_status,
        expires_at_unix: order.expires_at_unix,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/sales/admin.rs"]
mod tests;
