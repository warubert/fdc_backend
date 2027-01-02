//! Persistência do pedido (ADR-034). Só as tabelas `sales_*`; reservas, cupom e perfil são
//! gravados pelos contextos donos, na mesma transação, por quem a compõe.

use super::{EXPIRES_AT, load_lines};
use crate::{
    identity::TenantId,
    sales::{
        LineOption,
        admin::{AdminOrderSummary, OrderAdminReader, OrderFilter},
        cart_fingerprint_input,
        checkout::{
            ConfirmedDelivery, KeyedOrder, OrderAccess, OrderCoupon, OrderItemRecord, OrderOwner,
            OrderReader, OrderRecord, OrderStorageError, OrderSummary, PlaceError, PlaceOrder,
        },
        order::{
            CancelReason, FulfillmentStatus, OrderContact, OrderStatus, PaymentStatus,
            ShippingAddress, StoreCancellation,
        },
    },
};
use async_trait::async_trait;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use uuid::Uuid;

/// Pedidos vencidos expirados por checkout, para manter a transação curta.
const EXPIRY_BATCH: i64 = 100;
const IDEMPOTENCY_CONSTRAINT: &str = "sales_orders_tenant_id_idempotency_key_key";

/// Chave do resgate do cupom de um pedido; a devolução usa a mesma.
pub fn coupon_redemption_key(order_id: Uuid) -> String {
    format!("order-{}", order_id.simple())
}

fn storage(_: sqlx::Error) -> OrderStorageError {
    OrderStorageError
}

fn place_storage(_: sqlx::Error) -> PlaceError {
    PlaceError::Storage
}

/// Pedidos da loja aguardando pagamento e no prazo com o mesmo e-mail de contato, sem
/// diferenciar maiúsculas, ou da mesma conta. Só é exato sob a trava do contador de números,
/// que serializa os checkouts da loja até o commit (ADR-036).
pub async fn open_orders_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    contact_email: &str,
    account_id: Option<Uuid>,
    now_unix: i64,
) -> Result<i64, PlaceError> {
    sqlx::query_scalar(
        "SELECT count(*) FROM sales_orders \
         WHERE tenant_id = $1 AND status = 'awaiting_payment' \
         AND expires_at > to_timestamp($4) \
         AND (lower(contact_email) = lower($2) OR consumer_account_id = $3)",
    )
    .bind(tenant_id.0)
    .bind(contact_email)
    .bind(account_id)
    .bind(now_unix)
    .fetch_one(connection)
    .await
    .map_err(place_storage)
}

/// Trava o carrinho e confere que ele ainda é o que foi precificado.
pub async fn lock_cart_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    cart_id: Uuid,
    expected_fingerprint: &[u8],
) -> Result<(), PlaceError> {
    let coupon: Option<Option<String>> = sqlx::query_scalar(
        "SELECT coupon_code FROM sales_carts \
         WHERE tenant_id = $1 AND id = $2 AND merged_into_cart_id IS NULL \
         AND checked_out_at IS NULL AND expires_at > now() FOR UPDATE",
    )
    .bind(tenant_id.0)
    .bind(cart_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(place_storage)?;
    let coupon = coupon.ok_or(PlaceError::CartGone)?;
    let lines = load_lines(connection, tenant_id, cart_id)
        .await
        .map_err(|_| PlaceError::Storage)?;
    let current =
        crate::credentials::token_hash(&cart_fingerprint_input(&lines, coupon.as_deref()));
    if current != expected_fingerprint {
        return Err(PlaceError::CartChanged);
    }
    Ok(())
}

/// Número sequencial da loja; a linha do contador serializa os checkouts até o commit.
pub async fn next_order_number_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
) -> Result<i64, PlaceError> {
    sqlx::query_scalar(
        "INSERT INTO sales_order_counters (tenant_id, last_number) VALUES ($1, 1) \
         ON CONFLICT (tenant_id) DO UPDATE \
         SET last_number = sales_order_counters.last_number + 1 RETURNING last_number",
    )
    .bind(tenant_id.0)
    .fetch_one(connection)
    .await
    .map_err(place_storage)
}

/// O pedido e os itens. `coupon` é o tipo e o valor do resgate.
pub async fn insert_order_on_connection(
    connection: &mut PgConnection,
    order: &PlaceOrder,
    number: i64,
    coupon: Option<&OrderCoupon>,
) -> Result<(), PlaceError> {
    let (customer_id, account_id, cart_hash, access_hash) = match &order.owner {
        OrderOwner::Guest {
            cart_token_hash,
            access_token_hash,
        } => (None, None, Some(cart_token_hash), Some(access_token_hash)),
        OrderOwner::Account {
            account_id,
            customer_id,
        } => (Some(*customer_id), Some(*account_id), None, None),
    };
    sqlx::query(
        "INSERT INTO sales_orders \
         (id, tenant_id, number, status, payment_status, customer_id, consumer_account_id, \
          guest_cart_token_hash, guest_access_token_hash, idempotency_key, request_fingerprint, \
          contact_name, contact_email, contact_phone, ship_recipient_name, ship_street, \
          ship_number, ship_complement, ship_district, ship_city, ship_state, ship_postal_code, \
          ship_country, delivery_method_name, delivery_fee, delivery_earliest_date, \
          delivery_latest_date, delivery_estimate_only, delivery_quote_id, coupon_code, \
          coupon_discount_type, coupon_discount_value, currency, subtotal, discount, total, \
          created_at, expires_at) \
         VALUES ($1, $2, $3, 'awaiting_payment', 'pending', $4, $5, $6, $7, $8, $9, $10, $11, \
          $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24::date, $25::date, TRUE, \
          $26, $27, $28, $29, 'BRL', $30, $31, $32, to_timestamp($33), to_timestamp($34))",
    )
    .bind(order.order_id)
    .bind(order.tenant_id.0)
    .bind(number)
    .bind(customer_id)
    .bind(account_id)
    .bind(cart_hash)
    .bind(access_hash)
    .bind(&order.idempotency_key)
    .bind(&order.request_fingerprint)
    .bind(order.contact.name())
    .bind(order.contact.email())
    .bind(order.contact.phone())
    .bind(&order.address.recipient_name)
    .bind(&order.address.street)
    .bind(&order.address.number)
    .bind(&order.address.complement)
    .bind(&order.address.district)
    .bind(&order.address.city)
    .bind(&order.address.state)
    .bind(&order.address.postal_code)
    .bind(&order.address.country)
    .bind(&order.delivery.method_name)
    .bind(order.delivery.fee)
    .bind(&order.delivery.earliest_date)
    .bind(&order.delivery.latest_date)
    .bind(order.delivery.quote_id)
    .bind(coupon.map(|coupon| &coupon.code))
    .bind(coupon.map(|coupon| &coupon.discount_type))
    .bind(coupon.map(|coupon| coupon.discount_value))
    .bind(order.totals.subtotal)
    .bind(order.totals.discount)
    .bind(order.totals.total)
    .bind(order.now_unix)
    .bind(order.expires_at_unix)
    .execute(&mut *connection)
    .await
    .map_err(|error| {
        let duplicate = error
            .as_database_error()
            .and_then(|error| error.constraint())
            == Some(IDEMPOTENCY_CONSTRAINT);
        if duplicate {
            PlaceError::DuplicateKey
        } else {
            PlaceError::Storage
        }
    })?;
    for (position, line) in order.lines.iter().enumerate() {
        let position = i16::try_from(position + 1).map_err(|_| PlaceError::Storage)?;
        let quantity = i32::try_from(line.quantity).map_err(|_| PlaceError::Storage)?;
        let height = line
            .height
            .map(|height| i16::try_from(height.get()))
            .transpose()
            .map_err(|_| PlaceError::Storage)?;
        let names: Vec<&str> = line.options.iter().map(|o| o.name.as_str()).collect();
        let values: Vec<&str> = line.options.iter().map(|o| o.value.as_str()).collect();
        sqlx::query(
            "INSERT INTO sales_order_items \
             (tenant_id, order_id, position, product_id, variant_id, quantity, product_name, \
              variant_name, sku, options, unit_price, line_subtotal, line_discount, line_total, \
              requires_height, height_cm, unit_cost) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, \
              (SELECT COALESCE(jsonb_agg(jsonb_build_object('name', name, 'value', value) \
                 ORDER BY ordinal), '[]'::jsonb) \
               FROM unnest($10::text[], $11::text[]) WITH ORDINALITY AS o(name, value, ordinal)), \
              $12, $13, $14, $15, $16, $17, $18)",
        )
        .bind(order.tenant_id.0)
        .bind(order.order_id)
        .bind(position)
        .bind(line.product_id)
        .bind(line.variant_id)
        .bind(quantity)
        .bind(&line.product_name)
        .bind(&line.variant_name)
        .bind(&line.sku)
        .bind(names)
        .bind(values)
        .bind(line.unit_price)
        .bind(line.line_subtotal)
        .bind(line.discount)
        .bind(line.line_total)
        .bind(line.requires_height)
        .bind(height)
        .bind(order.unit_costs.get(&line.variant_id))
        .execute(&mut *connection)
        .await
        .map_err(place_storage)?;
    }
    Ok(())
}

/// O carrinho deixa de existir para as demais operações.
pub async fn consume_cart_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    cart_id: Uuid,
    order_id: Uuid,
    now_unix: i64,
) -> Result<(), PlaceError> {
    let consumed = sqlx::query(
        "UPDATE sales_carts SET checked_out_at = to_timestamp($4), checked_out_order_id = $3 \
         WHERE tenant_id = $1 AND id = $2 AND checked_out_at IS NULL",
    )
    .bind(tenant_id.0)
    .bind(cart_id)
    .bind(order_id)
    .bind(now_unix)
    .execute(connection)
    .await
    .map_err(place_storage)?;
    if consumed.rows_affected() == 1 {
        Ok(())
    } else {
        Err(PlaceError::CartGone)
    }
}

/// Vencidos da loja ainda não gravados como expirados; os já travados ficam para depois.
pub async fn due_orders_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    now_unix: i64,
) -> Result<Vec<Uuid>, OrderStorageError> {
    sqlx::query_scalar(
        "SELECT id FROM sales_orders \
         WHERE tenant_id = $1 AND status = 'awaiting_payment' \
         AND expires_at <= to_timestamp($2) \
         ORDER BY id LIMIT $3 FOR UPDATE SKIP LOCKED",
    )
    .bind(tenant_id.0)
    .bind(now_unix)
    .bind(EXPIRY_BATCH)
    .fetch_all(connection)
    .await
    .map_err(storage)
}

/// `false` quando não estava aguardando ou o prazo não venceu.
pub async fn expire_order_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
    now_unix: i64,
) -> Result<bool, OrderStorageError> {
    let updated = sqlx::query(
        "UPDATE sales_orders SET status = 'expired', payment_status = 'cancelled', \
         cancelled_at = to_timestamp($3), cancel_reason = 'expired' \
         WHERE tenant_id = $1 AND id = $2 AND status = 'awaiting_payment' \
         AND expires_at <= to_timestamp($3)",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .bind(now_unix)
    .execute(connection)
    .await
    .map_err(storage)?;
    Ok(updated.rows_affected() == 1)
}

/// Cancelamento pelo consumidor. Devolve o número do pedido; `None` quando não estava
/// aguardando ou o prazo já venceu.
pub async fn cancel_order_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
    now_unix: i64,
) -> Result<Option<i64>, OrderStorageError> {
    sqlx::query_scalar(
        "UPDATE sales_orders SET status = 'cancelled', payment_status = 'cancelled', \
         cancelled_at = to_timestamp($3), cancel_reason = 'consumer_requested' \
         WHERE tenant_id = $1 AND id = $2 AND status = 'awaiting_payment' \
         AND expires_at > to_timestamp($3) RETURNING number",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .bind(now_unix)
    .fetch_optional(connection)
    .await
    .map_err(storage)
}

/// Confirmação pela loja; o pagamento segue pendente. `false` quando o pedido já não aguardava
/// dentro do prazo.
pub async fn confirm_order_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
    now_unix: i64,
) -> Result<bool, OrderStorageError> {
    let updated = sqlx::query(
        "UPDATE sales_orders SET status = 'confirmed', confirmed_at = to_timestamp($3) \
         WHERE tenant_id = $1 AND id = $2 AND status = 'awaiting_payment' \
         AND expires_at > to_timestamp($3)",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .bind(now_unix)
    .execute(connection)
    .await
    .map_err(storage)?;
    Ok(updated.rows_affected() == 1)
}

/// Cancelamento pela loja de pedido aguardando (no prazo) ou confirmado, não expedido. Devolve
/// o número do pedido; `None` quando já não podia ser cancelado.
pub async fn cancel_order_by_store_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
    cancellation: &StoreCancellation,
    now_unix: i64,
) -> Result<Option<i64>, OrderStorageError> {
    sqlx::query_scalar(
        "UPDATE sales_orders SET status = 'cancelled', payment_status = 'cancelled', \
         cancelled_at = to_timestamp($3), cancel_reason = $4, cancel_note = $5 \
         WHERE tenant_id = $1 AND id = $2 AND fulfillment_status = 'unfulfilled' \
         AND (status = 'confirmed' \
              OR (status = 'awaiting_payment' AND expires_at > to_timestamp($3))) \
         RETURNING number",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .bind(now_unix)
    .bind(cancellation.reason().key())
    .bind(cancellation.note())
    .fetch_optional(connection)
    .await
    .map_err(storage)
}

/// O que a expedição precisa do pedido.
pub struct DispatchedOrder {
    pub confirmed_at_unix: i64,
    /// `(variant_id, quantidade)`, somando as alturas (ADR-037); itens de variante apagada ficam de fora.
    pub items: Vec<(Uuid, u32)>,
}

/// Marca como expedido o pedido confirmado e ainda não expedido, travando-o até o commit.
/// `None` quando ele não está nessa situação.
pub async fn project_dispatch_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
) -> Result<Option<DispatchedOrder>, OrderStorageError> {
    let Some(confirmed_at_unix) = sqlx::query_scalar::<_, i64>(
        "UPDATE sales_orders SET fulfillment_status = 'shipped' \
         WHERE tenant_id = $1 AND id = $2 AND status = 'confirmed' \
         AND fulfillment_status = 'unfulfilled' \
         RETURNING extract(epoch FROM confirmed_at)::bigint",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(storage)?
    else {
        return Ok(None);
    };
    let items = sqlx::query_as::<_, (Uuid, i32)>(
        "SELECT variant_id, SUM(quantity)::integer FROM sales_order_items \
         WHERE tenant_id = $1 AND order_id = $2 AND variant_id IS NOT NULL \
         GROUP BY variant_id ORDER BY variant_id",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .fetch_all(connection)
    .await
    .map_err(storage)?
    .into_iter()
    .map(|(variant, quantity)| {
        u32::try_from(quantity)
            .map(|quantity| (variant, quantity))
            .map_err(|_| OrderStorageError)
    })
    .collect::<Result<_, _>>()?;
    Ok(Some(DispatchedOrder {
        confirmed_at_unix,
        items,
    }))
}

/// Situação final da expedição refletida no pedido já expedido.
pub async fn project_fulfillment_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
    fulfillment: FulfillmentStatus,
) -> Result<(), OrderStorageError> {
    sqlx::query(
        "UPDATE sales_orders SET fulfillment_status = $3 \
         WHERE tenant_id = $1 AND id = $2 AND fulfillment_status <> 'unfulfilled'",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .bind(fulfillment.key())
    .execute(connection)
    .await
    .map_err(storage)?;
    Ok(())
}

pub async fn order_exists_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
) -> Result<bool, OrderStorageError> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sales_orders WHERE tenant_id = $1 AND id = $2)",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .fetch_one(connection)
    .await
    .map_err(storage)
}

/// O token anterior do pedido de convidado deixa de valer.
pub async fn rotate_guest_token_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
    access_token_hash: &[u8],
) -> Result<(), OrderStorageError> {
    sqlx::query(
        "UPDATE sales_orders SET guest_access_token_hash = $3 \
         WHERE tenant_id = $1 AND id = $2 AND guest_access_token_hash IS NOT NULL",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .bind(access_token_hash)
    .execute(connection)
    .await
    .map_err(storage)?;
    Ok(())
}

/// Instante em RFC 3339 UTC, como o do carrinho.
fn rfc3339(column: &str) -> String {
    EXPIRES_AT.replace("expires_at", column)
}

fn order_columns() -> String {
    format!(
        "id, number, status, payment_status, {} AS created, {} AS expires, \
         extract(epoch FROM expires_at)::bigint AS expires_unix, {} AS cancelled, cancel_reason, \
         currency, subtotal, discount, delivery_fee, total, coupon_code, coupon_discount_type, \
         coupon_discount_value, delivery_quote_id, delivery_method_name, \
         to_char(delivery_earliest_date, 'YYYY-MM-DD') AS earliest, \
         to_char(delivery_latest_date, 'YYYY-MM-DD') AS latest, contact_name, contact_email, \
         contact_phone, ship_recipient_name, ship_street, ship_number, ship_complement, \
         ship_district, ship_city, ship_state, ship_postal_code, ship_country, \
         consumer_account_id, customer_id, guest_cart_token_hash, guest_access_token_hash, \
         request_fingerprint, cancel_note, fulfillment_status, {} AS confirmed",
        rfc3339("created_at"),
        rfc3339("expires_at"),
        rfc3339("cancelled_at"),
        rfc3339("confirmed_at"),
    )
}

fn parse_status(row: &PgRow) -> Result<(OrderStatus, PaymentStatus), OrderStorageError> {
    let status = OrderStatus::from_key(&row.get::<String, _>("status")).ok_or(OrderStorageError)?;
    let payment = match row.get::<String, _>("payment_status").as_str() {
        "pending" => PaymentStatus::Pending,
        "cancelled" => PaymentStatus::Cancelled,
        _ => return Err(OrderStorageError),
    };
    Ok((status, payment))
}

async fn items(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    order_id: Uuid,
) -> Result<Vec<OrderItemRecord>, OrderStorageError> {
    sqlx::query(
        "SELECT product_id, variant_id, quantity, product_name, variant_name, sku, unit_price, \
                line_subtotal, line_discount, line_total, requires_height, height_cm, \
                ARRAY(SELECT option->>'name' FROM jsonb_array_elements(options) \
                      WITH ORDINALITY AS o(option, ordinal) ORDER BY ordinal) AS option_names, \
                ARRAY(SELECT option->>'value' FROM jsonb_array_elements(options) \
                      WITH ORDINALITY AS o(option, ordinal) ORDER BY ordinal) AS option_values \
         FROM sales_order_items WHERE tenant_id = $1 AND order_id = $2 ORDER BY position",
    )
    .bind(tenant_id.0)
    .bind(order_id)
    .fetch_all(connection)
    .await
    .map_err(storage)?
    .iter()
    .map(|row| {
        let options = row
            .get::<Vec<String>, _>("option_names")
            .into_iter()
            .zip(row.get::<Vec<String>, _>("option_values"))
            .map(|(name, value)| LineOption { name, value })
            .collect();
        Ok(OrderItemRecord {
            product_id: row.get("product_id"),
            variant_id: row.get("variant_id"),
            product_name: row.get("product_name"),
            variant_name: row.get("variant_name"),
            sku: row.get("sku"),
            options,
            quantity: u32::try_from(row.get::<i32, _>("quantity"))
                .map_err(|_| OrderStorageError)?,
            unit_price: row.get("unit_price"),
            line_subtotal: row.get("line_subtotal"),
            discount: row.get("line_discount"),
            line_total: row.get("line_total"),
            requires_height: row.get("requires_height"),
            height_cm: row
                .get::<Option<i16>, _>("height_cm")
                .map(u16::try_from)
                .transpose()
                .map_err(|_| OrderStorageError)?,
        })
    })
    .collect()
}

async fn record(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    row: &PgRow,
) -> Result<OrderRecord, OrderStorageError> {
    let id: Uuid = row.get("id");
    let (status, payment_status) = parse_status(row)?;
    let cancel_reason = row
        .get::<Option<String>, _>("cancel_reason")
        .map(|reason| CancelReason::from_key(&reason).ok_or(OrderStorageError))
        .transpose()?;
    let coupon = match (
        row.get::<Option<String>, _>("coupon_code"),
        row.get::<Option<String>, _>("coupon_discount_type"),
        row.get("coupon_discount_value"),
    ) {
        (Some(code), Some(discount_type), Some(discount_value)) => Some(OrderCoupon {
            code,
            discount_type,
            discount_value,
        }),
        _ => None,
    };
    let contact = OrderContact::new(
        row.get("contact_name"),
        row.get("contact_email"),
        row.get::<Option<String>, _>("contact_phone").as_deref(),
    )
    .map_err(|_| OrderStorageError)?;
    let address = ShippingAddress {
        recipient_name: row.get("ship_recipient_name"),
        postal_code: row.get("ship_postal_code"),
        street: row.get("ship_street"),
        number: row.get("ship_number"),
        complement: row.get("ship_complement"),
        district: row.get("ship_district"),
        city: row.get("ship_city"),
        state: row.get("ship_state"),
        country: row.get("ship_country"),
    };
    Ok(OrderRecord {
        id,
        number: row.get("number"),
        status,
        payment_status,
        created_at: row.get("created"),
        expires_at: row.get("expires"),
        expires_at_unix: row.get("expires_unix"),
        cancelled_at: row.get("cancelled"),
        cancel_reason,
        cancel_note: row.get("cancel_note"),
        confirmed_at: row.get("confirmed"),
        fulfillment_status: FulfillmentStatus::from_key(
            &row.get::<String, _>("fulfillment_status"),
        )
        .ok_or(OrderStorageError)?,
        customer_id: row.get("customer_id"),
        currency: row.get("currency"),
        items: items(connection, tenant_id, id).await?,
        subtotal: row.get("subtotal"),
        discount: row.get("discount"),
        delivery_fee: row.get("delivery_fee"),
        total: row.get("total"),
        coupon,
        delivery: ConfirmedDelivery {
            quote_id: row.get("delivery_quote_id"),
            method_name: row.get("delivery_method_name"),
            fee: row.get("delivery_fee"),
            earliest_date: row.get("earliest"),
            latest_date: row.get("latest"),
        },
        contact,
        address,
        shipment: None,
    })
}

#[derive(Clone)]
pub struct PgOrderReader {
    pub(super) pool: PgPool,
}

impl PgOrderReader {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl OrderReader for PgOrderReader {
    async fn by_key(
        &self,
        tenant_id: TenantId,
        idempotency_key: &str,
    ) -> Result<Option<KeyedOrder>, OrderStorageError> {
        let mut connection = self.pool.acquire().await.map_err(storage)?;
        let query = format!(
            "SELECT {} FROM sales_orders WHERE tenant_id = $1 AND idempotency_key = $2",
            order_columns()
        );
        // Só fragmentos constantes são interpolados.
        let Some(row) = sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(tenant_id.0)
            .bind(idempotency_key)
            .fetch_optional(&mut *connection)
            .await
            .map_err(storage)?
        else {
            return Ok(None);
        };
        let owner = match (
            row.get::<Option<Uuid>, _>("consumer_account_id"),
            row.get::<Option<Uuid>, _>("customer_id"),
            row.get::<Option<Vec<u8>>, _>("guest_cart_token_hash"),
            row.get::<Option<Vec<u8>>, _>("guest_access_token_hash"),
        ) {
            (Some(account_id), Some(customer_id), None, None) => OrderOwner::Account {
                account_id,
                customer_id,
            },
            (None, None, Some(cart_token_hash), Some(access_token_hash)) => OrderOwner::Guest {
                cart_token_hash,
                access_token_hash,
            },
            _ => return Err(OrderStorageError),
        };
        Ok(Some(KeyedOrder {
            owner,
            request_fingerprint: row.get("request_fingerprint"),
            order: record(&mut connection, tenant_id, &row).await?,
        }))
    }

    async fn find(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
        access: &OrderAccess,
    ) -> Result<Option<OrderRecord>, OrderStorageError> {
        let mut connection = self.pool.acquire().await.map_err(storage)?;
        let condition = match access {
            OrderAccess::Account(_) => "consumer_account_id = $3",
            OrderAccess::Guest(_) => "guest_access_token_hash = $3",
        };
        let query = format!(
            "SELECT {} FROM sales_orders WHERE tenant_id = $1 AND id = $2 AND {condition}",
            order_columns()
        );
        let query = sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(tenant_id.0)
            .bind(order_id);
        let query = match access {
            OrderAccess::Account(account_id) => query.bind(account_id),
            OrderAccess::Guest(hash) => query.bind(hash),
        };
        match query
            .fetch_optional(&mut *connection)
            .await
            .map_err(storage)?
        {
            Some(row) => record(&mut connection, tenant_id, &row).await.map(Some),
            None => Ok(None),
        }
    }

    async fn list(
        &self,
        tenant_id: TenantId,
        account_id: Uuid,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<OrderSummary>, OrderStorageError> {
        let query = format!(
            "SELECT id, number, status, payment_status, total, currency, {} AS created, \
             {} AS expires, extract(epoch FROM expires_at)::bigint AS expires_unix \
             FROM sales_orders WHERE tenant_id = $1 AND consumer_account_id = $2 \
             ORDER BY created_at DESC, id DESC LIMIT $3 OFFSET $4",
            rfc3339("created_at"),
            rfc3339("expires_at"),
        );
        sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(tenant_id.0)
            .bind(account_id)
            .bind(i64::from(limit))
            .bind(i64::from(offset))
            .fetch_all(&self.pool)
            .await
            .map_err(storage)?
            .iter()
            .map(|row| {
                let (status, payment_status) = parse_status(row)?;
                Ok(OrderSummary {
                    id: row.get("id"),
                    number: row.get("number"),
                    status,
                    payment_status,
                    total: row.get("total"),
                    currency: row.get("currency"),
                    created_at: row.get("created"),
                    expires_at: row.get("expires"),
                    expires_at_unix: row.get("expires_unix"),
                })
            })
            .collect()
    }
}

/// Estado gravado, ou `expired` para o vencido ainda não gravado. `$2` é o instante.
const EFFECTIVE_STATUS: &str = "CASE WHEN status = 'awaiting_payment' \
     AND expires_at <= to_timestamp($2) THEN 'expired' ELSE status END";

#[async_trait]
impl OrderAdminReader for PgOrderReader {
    async fn list(
        &self,
        tenant_id: TenantId,
        filter: &OrderFilter,
        now_unix: i64,
    ) -> Result<Vec<AdminOrderSummary>, OrderStorageError> {
        let query = format!(
            "SELECT id, number, {EFFECTIVE_STATUS} AS status, \
             CASE WHEN status = 'awaiting_payment' AND expires_at <= to_timestamp($2) \
                 THEN 'cancelled' ELSE payment_status END AS payment_status, \
             fulfillment_status, contact_name, customer_id, total, currency, \
             (SELECT COALESCE(SUM(i.quantity), 0)::bigint FROM sales_order_items i \
               WHERE i.tenant_id = sales_orders.tenant_id AND i.order_id = sales_orders.id) \
               AS item_count, \
             {} AS created, {} AS expires \
             FROM sales_orders WHERE tenant_id = $1 \
             AND ($3::text IS NULL OR {EFFECTIVE_STATUS} = $3) \
             AND ($4::text IS NULL OR fulfillment_status = $4) \
             AND ($5::text IS NULL OR created_at >= ($5::date)::timestamp AT TIME ZONE $7) \
             AND ($6::text IS NULL \
                  OR created_at < ($6::date + 1)::timestamp AT TIME ZONE $7) \
             AND ($8::bigint IS NULL OR number = $8) \
             AND ($9::uuid IS NULL OR customer_id = $9) \
             ORDER BY created_at DESC, id DESC LIMIT $10 OFFSET $11",
            rfc3339("created_at"),
            rfc3339("expires_at"),
        );
        // Só fragmentos constantes são interpolados.
        sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(tenant_id.0)
            .bind(now_unix)
            .bind(filter.status.map(OrderStatus::key))
            .bind(filter.fulfillment.map(FulfillmentStatus::key))
            .bind(filter.created_from.map(|date| date.to_string()))
            .bind(filter.created_to.map(|date| date.to_string()))
            .bind(&filter.timezone)
            .bind(filter.number)
            .bind(filter.customer_id)
            .bind(i64::from(filter.limit))
            .bind(i64::from(filter.offset))
            .fetch_all(&self.pool)
            .await
            .map_err(storage)?
            .iter()
            .map(|row| {
                let (status, payment_status) = parse_status(row)?;
                Ok(AdminOrderSummary {
                    id: row.get("id"),
                    number: row.get("number"),
                    status,
                    payment_status,
                    fulfillment_status: FulfillmentStatus::from_key(
                        &row.get::<String, _>("fulfillment_status"),
                    )
                    .ok_or(OrderStorageError)?,
                    contact_name: row.get("contact_name"),
                    customer_id: row.get("customer_id"),
                    item_count: row.get("item_count"),
                    total: row.get("total"),
                    currency: row.get("currency"),
                    created_at: row.get("created"),
                    expires_at: row.get("expires"),
                })
            })
            .collect()
    }

    async fn find(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
    ) -> Result<Option<OrderRecord>, OrderStorageError> {
        let mut connection = self.pool.acquire().await.map_err(storage)?;
        let query = format!(
            "SELECT {} FROM sales_orders WHERE tenant_id = $1 AND id = $2",
            order_columns()
        );
        match sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(tenant_id.0)
            .bind(order_id)
            .fetch_optional(&mut *connection)
            .await
            .map_err(storage)?
        {
            Some(row) => record(&mut connection, tenant_id, &row).await.map(Some),
            None => Ok(None),
        }
    }
}
