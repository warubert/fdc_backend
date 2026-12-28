//! Unit of Work do pedido (ADR-034): compõe, numa transação, as operações que Sales,
//! Inventory, Promotions e Customers oferecem sobre uma conexão. Não tem consulta própria nem
//! faz chamada de rede.

use crate::{
    customers::CustomerId,
    customers::infrastructure::set_height_on_connection,
    identity::TenantId,
    inventory::{
        application::{ReleaseReason, ReservationError},
        infrastructure::{release_reservations_on_connection, reserve_variants_on_connection},
    },
    promotions::{
        application::{RedeemCoupon, RedemptionError},
        infrastructure::{redeem_on_connection, release_redemption_on_connection},
    },
    sales::{
        checkout::{
            OrderCoupon, OrderOwner, OrderStorageError, OrderTransactions, PlaceError, PlaceOrder,
        },
        infrastructure::{
            cancel_order_on_connection, consume_cart_on_connection, coupon_redemption_key,
            due_orders_on_connection, expire_order_on_connection, insert_order_on_connection,
            lock_cart_on_connection, next_order_number_on_connection,
            rotate_guest_token_on_connection,
        },
    },
};
use async_trait::async_trait;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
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
        let due = due_orders_on_connection(&mut transaction, tenant_id, order.now_unix)
            .await
            .map_err(|_| PlaceError::Storage)?;
        for order_id in due {
            expire_on_connection(&mut transaction, tenant_id, order_id, order.now_unix)
                .await
                .map_err(|_| PlaceError::Storage)?;
        }
        lock_cart_on_connection(
            &mut transaction,
            tenant_id,
            order.cart_id,
            &order.cart_fingerprint,
        )
        .await?;
        let number = next_order_number_on_connection(&mut transaction, tenant_id).await?;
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
        if cancelled {
            release(
                &mut transaction,
                tenant_id,
                order_id,
                ReleaseReason::Cancelled,
                now_unix,
            )
            .await?;
        }
        transaction.commit().await.map_err(|_| OrderStorageError)?;
        Ok(cancelled)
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
