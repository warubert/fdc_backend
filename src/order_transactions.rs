//! Unit of Work do pedido (ADR-034, ADR-035): compõe, numa transação, as operações que Sales,
//! Inventory, Promotions, Customers, Shipping, Notifications e a auditoria oferecem sobre uma
//! conexão. Não tem consulta própria nem faz chamada de rede.

use crate::{
    customers::CustomerId,
    customers::infrastructure::set_height_on_connection,
    identity::{TenantId, UserId, infrastructure::record_audit_event_on_connection},
    inventory::{
        application::{FulfillmentError, ReleaseReason, ReservationError},
        infrastructure::{
            fulfill_order_on_connection, hold_reservations_on_connection,
            release_reservations_on_connection, reserve_variants_on_connection,
        },
    },
    notifications::{
        NotificationEventType, NotificationResource, infrastructure::record_event_on_connection,
    },
    promotions::{
        application::{RedeemCoupon, RedemptionError},
        infrastructure::{redeem_on_connection, release_redemption_on_connection},
    },
    sales::{
        admin::OrderOperations,
        application::{CouponEvaluator, CouponOutcome, SalesStorageError},
        checkout::{
            OrderCoupon, OrderOwner, OrderStorageError, OrderTransactions, PlaceError, PlaceOrder,
        },
        infrastructure::{
            cancel_order_by_store_on_connection, cancel_order_on_connection,
            confirm_order_on_connection, consume_cart_on_connection, coupon_redemption_key,
            due_orders_on_connection, expire_order_on_connection, insert_order_on_connection,
            lock_cart_on_connection, next_order_number_on_connection, open_orders_on_connection,
            order_exists_on_connection, project_dispatch_on_connection,
            project_fulfillment_on_connection, rotate_guest_token_on_connection,
        },
        order::{FulfillmentStatus, StoreCancellation, may_open_order},
    },
    shipping::{
        infrastructure::shipments::{append_event_on_connection, insert_shipment_on_connection},
        shipment::ShipmentStatus,
        shipments::{AppendTracking, DispatchShipment, ShipmentError, ShipmentTransactions},
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone)]
pub struct PgOrderTransactions {
    pool: PgPool,
}

impl PgOrderTransactions {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn begin(&self) -> Result<Transaction<'_, Postgres>, OrderStorageError> {
        self.pool.begin().await.map_err(|_| OrderStorageError)
    }

    /// Grava a expiração de um lote de vencidos da loja; `false` quando não havia nenhum.
    async fn expire_due(
        &self,
        tenant_id: TenantId,
        now_unix: i64,
    ) -> Result<bool, OrderStorageError> {
        let mut transaction = self.begin().await?;
        let expired = expire_due_on_connection(&mut transaction, tenant_id, now_unix).await?;
        transaction.commit().await.map_err(|_| OrderStorageError)?;
        Ok(expired)
    }
}

/// Avaliação de cupom do carrinho que não conta o uso de pedidos vencidos: numa recusa, grava os
/// vencidos da loja, que devolvem o uso, e avalia de novo (ADR-034).
pub struct ExpiringCouponEvaluator {
    coupons: Arc<dyn CouponEvaluator>,
    orders: PgOrderTransactions,
}

impl ExpiringCouponEvaluator {
    pub fn new(coupons: Arc<dyn CouponEvaluator>, orders: PgOrderTransactions) -> Self {
        Self { coupons, orders }
    }
}

#[async_trait]
impl CouponEvaluator for ExpiringCouponEvaluator {
    async fn evaluate(
        &self,
        tenant_id: TenantId,
        code: &str,
        customer_id: Option<Uuid>,
        subtotal: Decimal,
        now_unix: i64,
    ) -> Result<CouponOutcome, SalesStorageError> {
        let outcome = self
            .coupons
            .evaluate(tenant_id, code, customer_id, subtotal, now_unix)
            .await?;
        if outcome != CouponOutcome::NotApplicable {
            return Ok(outcome);
        }
        match self.orders.expire_due(tenant_id, now_unix).await {
            Ok(true) => {
                self.coupons
                    .evaluate(tenant_id, code, customer_id, subtotal, now_unix)
                    .await
            }
            Ok(false) => Ok(outcome),
            Err(_) => {
                tracing::warn!("overdue orders could not be expired before a coupon refusal");
                Ok(outcome)
            }
        }
    }
}

/// Devolve o estoque reservado e o uso do cupom de um pedido que deixou de valer.
async fn release(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
    reason: ReleaseReason,
    now_unix: i64,
) -> Result<(), OrderStorageError> {
    release_reservations_on_connection(connection, tenant_id, order_id, reason, now_unix)
        .await
        .map_err(|_| OrderStorageError)?;
    release_redemption_on_connection(
        connection,
        tenant_id,
        &coupon_redemption_key(order_id),
        now_unix,
    )
    .await
    .map_err(|_| OrderStorageError)?;
    Ok(())
}

async fn expire_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
    now_unix: i64,
) -> Result<(), OrderStorageError> {
    if expire_order_on_connection(connection, tenant_id, order_id, now_unix).await? {
        release(
            connection,
            tenant_id,
            order_id,
            ReleaseReason::Expired,
            now_unix,
        )
        .await?;
    }
    Ok(())
}

async fn expire_due_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    now_unix: i64,
) -> Result<bool, OrderStorageError> {
    let due = due_orders_on_connection(connection, tenant_id, now_unix).await?;
    for order_id in &due {
        expire_on_connection(connection, tenant_id, *order_id, now_unix).await?;
    }
    Ok(!due.is_empty())
}

/// Um aviso por fato e pedido; só o número, porque todos os papéis o recebem.
async fn notify(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
    number: i64,
    event_type: NotificationEventType,
) -> Result<(), OrderStorageError> {
    let (title, fact) = match event_type {
        NotificationEventType::OrderCancelled => ("Order cancelled", "was cancelled"),
        _ => ("New order", "was placed"),
    };
    record_event_on_connection(
        connection,
        tenant_id,
        &format!("{}:{order_id}", event_type.key()),
        event_type,
        NotificationResource::Order(order_id),
        title,
        &format!("Order #{number} {fact}."),
    )
    .await
    .map_err(|_| OrderStorageError)
}

async fn audit(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor: UserId,
    action: &str,
    order_id: Uuid,
) -> Result<(), OrderStorageError> {
    record_audit_event_on_connection(connection, tenant_id, actor, action, "order", order_id)
        .await
        .map_err(|_| OrderStorageError)
}

/// Resgata o cupom do carrinho; o desconto registrado tem de ser o que foi precificado.
async fn redeem(
    connection: &mut PgConnection,
    order: &PlaceOrder,
) -> Result<Option<OrderCoupon>, PlaceError> {
    let Some(code) = &order.coupon_code else {
        return Ok(None);
    };
    let customer_id = match order.owner {
        OrderOwner::Account { customer_id, .. } => Some(customer_id),
        OrderOwner::Guest { .. } => None,
    };
    let redemption = RedeemCoupon {
        tenant_id: order.tenant_id,
        code: code.clone(),
        customer_id,
        subtotal: order.totals.subtotal,
        idempotency_key: coupon_redemption_key(order.order_id),
        now_unix: order.now_unix,
    }
    .validate()
    .map_err(redemption_error)?;
    let redeemed = redeem_on_connection(connection, &redemption)
        .await
        .map_err(redemption_error)?;
    if redeemed.discount_amount != order.totals.discount {
        return Err(PlaceError::CartChanged);
    }
    Ok(Some(OrderCoupon {
        code: redeemed.coupon_code,
        discount_type: redeemed.discount.kind().to_owned(),
        discount_value: redeemed.discount.value(),
    }))
}

fn redemption_error(error: RedemptionError) -> PlaceError {
    match error {
        RedemptionError::NotApplicable => PlaceError::CouponNotApplicable,
        RedemptionError::Validation
        | RedemptionError::IdempotencyConflict
        | RedemptionError::Storage => PlaceError::Storage,
    }
}

#[async_trait]
impl OrderTransactions for PgOrderTransactions {
    async fn place(&self, order: PlaceOrder) -> Result<(), PlaceError> {
        let storage = |_| PlaceError::Storage;
        let tenant_id = order.tenant_id;
        let mut transaction = self.begin().await.map_err(|_| PlaceError::Storage)?;
        // Antes do resgate: um pedido vencido ainda ocuparia o limite do cupom.
        expire_due_on_connection(&mut transaction, tenant_id, order.now_unix)
            .await
            .map_err(|_| PlaceError::Storage)?;
        lock_cart_on_connection(
            &mut transaction,
            tenant_id,
            order.cart_id,
            &order.cart_fingerprint,
        )
        .await?;
        let number = next_order_number_on_connection(&mut transaction, tenant_id).await?;
        // Sob a trava do contador; a recusa desfaz o número e não grava a chave (ADR-036).
        let account_id = match order.owner {
            OrderOwner::Account { account_id, .. } => Some(account_id),
            OrderOwner::Guest { .. } => None,
        };
        let open_orders = open_orders_on_connection(
            &mut transaction,
            tenant_id,
            order.contact.email(),
            account_id,
            order.now_unix,
        )
        .await?;
        if !may_open_order(open_orders) {
            return Err(PlaceError::TooManyOpenOrders);
        }
        let items: Vec<(Uuid, u32)> = order
            .lines
            .iter()
            .map(|line| (line.variant_id, line.quantity))
            .collect();
        reserve_variants_on_connection(
            &mut transaction,
            tenant_id,
            order.order_id,
            &items,
            order.expires_at_unix,
            order.now_unix,
        )
        .await
        .map_err(|error| match error {
            // Só o log diz quais faltaram; a resposta não informa saldo (ADR-034).
            ReservationError::Unavailable(variant_ids) => {
                tracing::info!(tenant_id = %tenant_id.0, ?variant_ids, "items unavailable");
                PlaceError::ItemsUnavailable
            }
            ReservationError::Storage => PlaceError::Storage,
        })?;
        let coupon = redeem(&mut transaction, &order).await?;
        insert_order_on_connection(&mut transaction, &order, number, coupon.as_ref()).await?;
        consume_cart_on_connection(
            &mut transaction,
            tenant_id,
            order.cart_id,
            order.order_id,
            order.now_unix,
        )
        .await?;
        if let (OrderOwner::Account { customer_id, .. }, Some(height)) =
            (&order.owner, order.profile_height)
        {
            set_height_on_connection(
                &mut transaction,
                tenant_id,
                CustomerId(*customer_id),
                height,
            )
            .await
            .map_err(|_| PlaceError::Storage)?;
        }
        notify(
            &mut transaction,
            tenant_id,
            order.order_id,
            number,
            NotificationEventType::OrderPlaced,
        )
        .await
        .map_err(|_| PlaceError::Storage)?;
        transaction.commit().await.map_err(storage)
    }

    async fn rotate_guest_token(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
        access_token_hash: &[u8],
    ) -> Result<(), OrderStorageError> {
        let mut transaction = self.begin().await?;
        rotate_guest_token_on_connection(&mut transaction, tenant_id, order_id, access_token_hash)
            .await?;
        transaction.commit().await.map_err(|_| OrderStorageError)
    }

    async fn cancel(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
        now_unix: i64,
    ) -> Result<bool, OrderStorageError> {
        let mut transaction = self.begin().await?;
        let cancelled =
            cancel_order_on_connection(&mut transaction, tenant_id, order_id, now_unix).await?;
        if let Some(number) = cancelled {
            release(
                &mut transaction,
                tenant_id,
                order_id,
                ReleaseReason::Cancelled,
                now_unix,
            )
            .await?;
            notify(
                &mut transaction,
                tenant_id,
                order_id,
                number,
                NotificationEventType::OrderCancelled,
            )
            .await?;
        }
        transaction.commit().await.map_err(|_| OrderStorageError)?;
        Ok(cancelled.is_some())
    }

    async fn expire(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
        now_unix: i64,
    ) -> Result<(), OrderStorageError> {
        let mut transaction = self.begin().await?;
        expire_on_connection(&mut transaction, tenant_id, order_id, now_unix).await?;
        transaction.commit().await.map_err(|_| OrderStorageError)
    }
}

#[async_trait]
impl OrderOperations for PgOrderTransactions {
    async fn expire(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
        now_unix: i64,
    ) -> Result<(), OrderStorageError> {
        OrderTransactions::expire(self, tenant_id, order_id, now_unix).await
    }

    async fn confirm(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
        actor: UserId,
        now_unix: i64,
    ) -> Result<bool, OrderStorageError> {
        let mut transaction = self.begin().await?;
        let confirmed =
            confirm_order_on_connection(&mut transaction, tenant_id, order_id, now_unix).await?;
        if confirmed {
            hold_reservations_on_connection(&mut transaction, tenant_id, order_id)
                .await
                .map_err(|_| OrderStorageError)?;
            audit(
                &mut transaction,
                tenant_id,
                actor,
                "sales.order.confirmed",
                order_id,
            )
            .await?;
        }
        transaction.commit().await.map_err(|_| OrderStorageError)?;
        Ok(confirmed)
    }

    async fn cancel_by_store(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
        actor: UserId,
        cancellation: &StoreCancellation,
        now_unix: i64,
    ) -> Result<bool, OrderStorageError> {
        let mut transaction = self.begin().await?;
        let cancelled = cancel_order_by_store_on_connection(
            &mut transaction,
            tenant_id,
            order_id,
            cancellation,
            now_unix,
        )
        .await?;
        if let Some(number) = cancelled {
            release(
                &mut transaction,
                tenant_id,
                order_id,
                ReleaseReason::Cancelled,
                now_unix,
            )
            .await?;
            audit(
                &mut transaction,
                tenant_id,
                actor,
                "sales.order.cancelled",
                order_id,
            )
            .await?;
            notify(
                &mut transaction,
                tenant_id,
                order_id,
                number,
                NotificationEventType::OrderCancelled,
            )
            .await?;
        }
        transaction.commit().await.map_err(|_| OrderStorageError)?;
        Ok(cancelled.is_some())
    }
}

#[async_trait]
impl ShipmentTransactions for PgOrderTransactions {
    async fn dispatch(&self, command: DispatchShipment) -> Result<(), ShipmentError> {
        let storage = |_| ShipmentError::Storage;
        let (tenant_id, order_id) = (command.tenant_id, command.order_id);
        let mut transaction = self.begin().await.map_err(storage)?;
        // Trava o pedido primeiro, como as demais transições.
        let Some(order) = project_dispatch_on_connection(&mut transaction, tenant_id, order_id)
            .await
            .map_err(storage)?
        else {
            let exists = order_exists_on_connection(&mut transaction, tenant_id, order_id)
                .await
                .map_err(storage)?;
            return Err(if exists {
                ShipmentError::NotAllowed
            } else {
                ShipmentError::NotFound
            });
        };
        let shipped_at = command
            .dispatch
            .instant(order.confirmed_at_unix, command.now_unix)?;
        fulfill_order_on_connection(
            &mut transaction,
            tenant_id,
            order_id,
            command.actor,
            &order.items,
            command.now_unix,
        )
        .await
        .map_err(|error| match error {
            FulfillmentError::InsufficientStock => ShipmentError::InsufficientStock,
            FulfillmentError::Storage => ShipmentError::Storage,
        })?;
        insert_shipment_on_connection(&mut transaction, &command, shipped_at).await?;
        audit(
            &mut transaction,
            tenant_id,
            command.actor,
            "sales.order.shipped",
            order_id,
        )
        .await
        .map_err(storage)?;
        transaction
            .commit()
            .await
            .map_err(|_| ShipmentError::Storage)
    }

    async fn add_event(&self, command: AppendTracking) -> Result<(), ShipmentError> {
        let storage = |_| ShipmentError::Storage;
        let (tenant_id, order_id) = (command.tenant_id, command.order_id);
        let mut transaction = self.begin().await.map_err(storage)?;
        let status = append_event_on_connection(&mut transaction, &command).await?;
        let fulfillment = match status {
            ShipmentStatus::Delivered => Some(FulfillmentStatus::Delivered),
            ShipmentStatus::Returned => Some(FulfillmentStatus::Returned),
            _ => None,
        };
        if let Some(fulfillment) = fulfillment {
            project_fulfillment_on_connection(&mut transaction, tenant_id, order_id, fulfillment)
                .await
                .map_err(storage)?;
        }
        audit(
            &mut transaction,
            tenant_id,
            command.actor,
            "sales.order.tracking_added",
            order_id,
        )
        .await
        .map_err(storage)?;
        transaction
            .commit()
            .await
            .map_err(|_| ShipmentError::Storage)
    }
}
