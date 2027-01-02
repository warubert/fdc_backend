//! Checkout e pedidos sem pagamento (ADR-034). Tudo é recalculado no servidor; endereço,
//! entrega e a gravação atômica chegam por portas. Sales não conhece os outros contextos.

use super::{
    CouponState,
    admin::{ShipmentView, ShipmentViewReader},
    application::{Buyer, CartCredential, CartError, CartService, CheckoutBasis, ConsumerIdentity},
    order::{
        CancelReason, Cancellation, FingerprintDestination, FingerprintInput, FulfillmentStatus,
        HeightCm, ItemHeight, ItemHeightInput, OrderContact, OrderError, OrderLine, OrderState,
        OrderStatus, OrderTotals, PaymentStatus, ShippingAddress, ShippingAddressInput,
        build_order_lines, checkout_fingerprint_input,
    },
};
use crate::{application::Clock, credentials, identity::TenantId};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use thiserror::Error;
use uuid::Uuid;

const IDEMPOTENCY_KEY_MAX: usize = 128;
const METHOD_CODE_MAX: usize = 40;
const PAGE_MAX: u32 = 100;
/// 256 bits em hexadecimal.
const ACCESS_TOKEN_HEX: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum CheckoutError {
    #[error("checkout input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("resource was not found")]
    NotFound,
    #[error("idempotency key was already used for another request")]
    IdempotencyConflict,
    #[error("cart is not ready for checkout")]
    CartNotReady,
    #[error("coupon is not applicable")]
    CouponNotApplicable,
    #[error("some items are no longer available")]
    ItemsUnavailable,
    #[error("too many orders are awaiting payment")]
    TooManyOpenOrders,
    #[error("delivery quote changed")]
    QuoteChanged,
    #[error("delivery method is unavailable")]
    MethodUnavailable,
    #[error("delivery is not available for the address")]
    NotAvailable,
    #[error("order total changed")]
    TotalChanged,
    #[error("cart changed during checkout")]
    CartChanged,
    #[error("order cannot be cancelled")]
    NotCancellable,
    #[error("order storage is unavailable")]
    Storage,
    #[error("checkout failed")]
    Internal,
}

/// Pedido de checkout como chegou. Sem `Debug`: traz dados pessoais.
#[derive(Clone)]
pub struct CheckoutRequest {
    pub idempotency_key: Option<String>,
    pub contact_name: Option<String>,
    pub contact_email: Option<String>,
    pub contact_phone: Option<String>,
    pub address: Option<ShippingAddressInput>,
    pub address_id: Option<Uuid>,
    pub quote_id: Uuid,
    pub method_code: String,
    pub heights: Vec<ItemHeightInput>,
    pub expected_total: Option<Decimal>,
}

#[derive(Debug)]
pub struct CheckoutOutcome {
    pub order: OrderRecord,
    /// Só de convidado; a cada repetição é um token novo.
    pub access_token: Option<String>,
    pub created: bool,
}

/// Como o pedido é alcançado numa leitura ou cancelamento. Sem `Debug`: traz segredos.
pub enum OrderCredential {
    /// Valor do bearer quando há `Authorization`; nunca cai para convidado.
    Consumer(Option<String>),
    /// Valor de `X-Order-Token`, se veio.
    Guest(Option<String>),
}

/// Cópia do cupom no pedido.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderCoupon {
    pub code: String,
    pub discount_type: String,
    pub discount_value: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderItemRecord {
    /// Nulo quando o lojista apagou a variante depois da compra.
    pub product_id: Option<Uuid>,
    pub variant_id: Option<Uuid>,
    pub product_name: String,
    pub variant_name: String,
    pub sku: String,
    pub options: Vec<super::LineOption>,
    pub quantity: u32,
    pub unit_price: Decimal,
    pub line_subtotal: Decimal,
    pub discount: Decimal,
    pub line_total: Decimal,
    pub requires_height: bool,
    pub height_cm: Option<u16>,
}

/// Pedido gravado. Datas em RFC 3339 UTC; datas de entrega em `AAAA-MM-DD`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderRecord {
    pub id: Uuid,
    pub number: i64,
    pub status: OrderStatus,
    pub payment_status: PaymentStatus,
    pub created_at: String,
    pub expires_at: String,
    pub expires_at_unix: i64,
    pub cancelled_at: Option<String>,
    pub cancel_reason: Option<CancelReason>,
    /// Observação interna da loja; nunca vai ao consumidor.
    pub cancel_note: Option<String>,
    pub confirmed_at: Option<String>,
    pub fulfillment_status: FulfillmentStatus,
    /// Cliente do CRM; nulo em pedido de convidado.
    pub customer_id: Option<Uuid>,
    pub currency: String,
    pub items: Vec<OrderItemRecord>,
    pub subtotal: Decimal,
    pub discount: Decimal,
    pub delivery_fee: Decimal,
    pub total: Decimal,
    pub coupon: Option<OrderCoupon>,
    pub delivery: ConfirmedDelivery,
    pub contact: OrderContact,
    pub address: ShippingAddress,
    /// Preenchida pelo caso de uso no detalhe; a persistência do pedido não a conhece.
    pub shipment: Option<ShipmentView>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderSummary {
    pub id: Uuid,
    pub number: i64,
    pub status: OrderStatus,
    pub payment_status: PaymentStatus,
    pub total: Decimal,
    pub currency: String,
    pub created_at: String,
    pub expires_at: String,
    pub expires_at_unix: i64,
}

/// Dados do perfil usados quando o consumidor não os envia. Sem `Debug`.
pub struct ContactDefaults {
    pub name: String,
    pub email: String,
    pub phone: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum AddressBookError {
    #[error("address was not found")]
    NotFound,
    #[error("address book is unavailable")]
    Storage,
}

/// Perfil e endereços do consumidor autenticado.
#[async_trait]
pub trait CheckoutAddressBook: Send + Sync {
    async fn contact_defaults(
        &self,
        consumer: &ConsumerIdentity,
    ) -> Result<ContactDefaults, AddressBookError>;

    /// Endereço de outra conta é `NotFound`.
    async fn saved_address(
        &self,
        consumer: &ConsumerIdentity,
        address_id: Uuid,
    ) -> Result<ShippingAddressInput, AddressBookError>;
}

/// A cotação escolhida, a confirmar contra o carrinho e o destino atuais.
#[derive(Clone)]
pub struct DeliveryRequest {
    pub tenant_id: TenantId,
    pub cart_id: Uuid,
    pub cart_fingerprint: Vec<u8>,
    pub subtotal_after_discount: Decimal,
    pub has_purchasable_line: bool,
    /// Variante e quantidade das linhas compráveis.
    pub items: Vec<(Uuid, u32)>,
    pub postal_code: String,
    pub quote_id: Uuid,
    pub method_code: String,
}

/// Entrega confirmada; o prazo é estimativa. Datas em `AAAA-MM-DD`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfirmedDelivery {
    pub quote_id: Uuid,
    pub method_name: String,
    pub fee: Decimal,
    pub earliest_date: String,
    pub latest_date: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum DeliveryError {
    #[error("delivery quote changed")]
    QuoteChanged,
    #[error("delivery method is unavailable")]
    MethodUnavailable,
    #[error("delivery is not available for the destination")]
    NotAvailable,
    #[error("delivery quote was not found")]
    NotFound,
    #[error("cart cannot be quoted")]
    NotQuotable,
    #[error("delivery data is unavailable")]
    Storage,
}

/// Porta implementada pelo Shipping, dono da cotação.
#[async_trait]
pub trait CheckoutShipping: Send + Sync {
    async fn confirm(&self, request: &DeliveryRequest) -> Result<ConfirmedDelivery, DeliveryError>;
}

/// Dono do pedido; do convidado só os hashes dos tokens.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OrderOwner {
    Guest {
        cart_token_hash: Vec<u8>,
        access_token_hash: Vec<u8>,
    },
    Account {
        account_id: Uuid,
        customer_id: Uuid,
    },
}

/// Custo atual das variantes, implementado pelo Catalog (ADR-042). Fica fora do mapa a peça sem
/// custo cadastrado. Só a loja vê o custo: nada que o comprador recebe o contém.
#[async_trait]
pub trait ItemCostReader: Send + Sync {
    async fn unit_costs(
        &self,
        tenant_id: TenantId,
        variant_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Decimal>, OrderStorageError>;
}

/// Tudo o que a transação do checkout grava, já validado e recalculado.
#[derive(Clone)]
pub struct PlaceOrder {
    pub tenant_id: TenantId,
    pub order_id: Uuid,
    pub cart_id: Uuid,
    pub cart_fingerprint: Vec<u8>,
    pub idempotency_key: String,
    pub request_fingerprint: Vec<u8>,
    pub owner: OrderOwner,
    pub contact: OrderContact,
    pub address: ShippingAddress,
    pub delivery: ConfirmedDelivery,
    pub lines: Vec<OrderLine>,
    /// Custo unitário por variante, das que têm custo (ADR-042).
    pub unit_costs: HashMap<Uuid, Decimal>,
    pub totals: OrderTotals,
    pub coupon_code: Option<String>,
    /// Altura a guardar no perfil do consumidor.
    pub profile_height: Option<u16>,
    pub now_unix: i64,
    pub expires_at_unix: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum PlaceError {
    #[error("cart no longer exists")]
    CartGone,
    #[error("cart changed")]
    CartChanged,
    #[error("items are unavailable")]
    ItemsUnavailable,
    #[error("coupon is not applicable")]
    CouponNotApplicable,
    #[error("idempotency key already has an order")]
    DuplicateKey,
    #[error("the buyer has too many orders awaiting payment")]
    TooManyOpenOrders,
    #[error("order storage is unavailable")]
    Storage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
#[error("order storage is unavailable")]
pub struct OrderStorageError;

/// Unit of Work do pedido: cada método é uma transação.
#[async_trait]
pub trait OrderTransactions: Send + Sync {
    /// Reserva, resgata o cupom, grava o pedido e consome o carrinho; ou nada.
    async fn place(&self, order: PlaceOrder) -> Result<(), PlaceError>;

    async fn rotate_guest_token(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
        access_token_hash: &[u8],
    ) -> Result<(), OrderStorageError>;

    /// `false` quando o pedido já não podia ser cancelado neste instante.
    async fn cancel(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
        now_unix: i64,
    ) -> Result<bool, OrderStorageError>;

    /// Grava a expiração de um pedido vencido; repetir não muda nada.
    async fn expire(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
        now_unix: i64,
    ) -> Result<(), OrderStorageError>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OrderAccess {
    Account(Uuid),
    /// Hash do token do pedido de convidado.
    Guest(Vec<u8>),
}

/// Pedido encontrado pela chave de idempotência, com o necessário para conferir a repetição.
#[derive(Clone)]
pub struct KeyedOrder {
    pub owner: OrderOwner,
    pub request_fingerprint: Vec<u8>,
    pub order: OrderRecord,
}

#[async_trait]
pub trait OrderReader: Send + Sync {
    async fn by_key(
        &self,
        tenant_id: TenantId,
        idempotency_key: &str,
    ) -> Result<Option<KeyedOrder>, OrderStorageError>;

    async fn find(
        &self,
        tenant_id: TenantId,
        order_id: Uuid,
        access: &OrderAccess,
    ) -> Result<Option<OrderRecord>, OrderStorageError>;

    /// Do mais recente para o mais antigo.
    async fn list(
        &self,
        tenant_id: TenantId,
        account_id: Uuid,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<OrderSummary>, OrderStorageError>;
}

/// Campos da requisição já validados.
struct Validated {
    key: String,
    contact_name: Option<String>,
    contact_email: Option<String>,
    contact_phone: Option<String>,
    destination: Destination,
    heights: Vec<ItemHeight>,
}

enum Destination {
    Inline(ShippingAddress),
    Saved(Uuid),
}

fn validate(request: &CheckoutRequest, buyer: &Buyer) -> Result<Validated, CheckoutError> {
    let key = request
        .idempotency_key
        .as_deref()
        .filter(|key| {
            (1..=IDEMPOTENCY_KEY_MAX).contains(&key.len())
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        })
        .ok_or(CheckoutError::Validation)?
        .to_owned();
    let consumer = matches!(buyer, Buyer::Consumer(_));
    let destination = match (&request.address, request.address_id) {
        (Some(input), None) => Destination::Inline(ShippingAddress::new(input.clone())?),
        (None, Some(id)) if consumer => Destination::Saved(id),
        _ => return Err(CheckoutError::Validation),
    };
    let contact_name = request
        .contact_name
        .as_deref()
        .map(OrderContact::parse_name)
        .transpose()?;
    let contact_email = request
        .contact_email
        .as_deref()
        .map(OrderContact::parse_email)
        .transpose()?;
    let contact_phone = request
        .contact_phone
        .as_deref()
        .map(OrderContact::parse_phone)
        .transpose()?;
    if !consumer && (contact_name.is_none() || contact_email.is_none()) {
        return Err(CheckoutError::Validation);
    }
    if request.method_code.is_empty() || request.method_code.len() > METHOD_CODE_MAX {
        return Err(CheckoutError::Validation);
    }
    let heights = ItemHeight::parse_all(&request.heights)?;
    Ok(Validated {
        key,
        contact_name,
        contact_email,
        contact_phone,
        destination,
        heights,
    })
}

fn request_fingerprint(
    request: &CheckoutRequest,
    validated: &Validated,
    buyer: &Buyer,
) -> Result<Vec<u8>, CheckoutError> {
    let owner = match buyer {
        Buyer::Guest { token_hash } => token_hash
            .as_ref()
            .ok_or(CheckoutError::NotFound)?
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        Buyer::Consumer(consumer) => consumer.account_id.to_string(),
    };
    let destination = match &validated.destination {
        Destination::Inline(address) => FingerprintDestination::Inline(address),
        Destination::Saved(id) => FingerprintDestination::Saved(*id),
    };
    Ok(credentials::token_hash(&checkout_fingerprint_input(
        &FingerprintInput {
            owner: &owner,
            contact_name: validated.contact_name.as_deref(),
            contact_email: validated.contact_email.as_deref(),
            contact_phone: validated.contact_phone.as_deref(),
            destination,
            quote_id: request.quote_id,
            method_code: &request.method_code,
            heights: &validated.heights,
            expected_total: request.expected_total,
        },
    )))
}

fn new_access_token() -> Result<(String, Vec<u8>), CheckoutError> {
    let token = credentials::random_token_hex().map_err(|_| CheckoutError::Internal)?;
    let hash = credentials::token_hash(&token);
    Ok((token, hash))
}

#[derive(Clone)]
pub struct CheckoutService {
    carts: CartService,
    delivery: Arc<dyn CheckoutShipping>,
    addresses: Arc<dyn CheckoutAddressBook>,
    transactions: Arc<dyn OrderTransactions>,
    reader: Arc<dyn OrderReader>,
    shipments: Arc<dyn ShipmentViewReader>,
    costs: Arc<dyn ItemCostReader>,
    clock: Arc<dyn Clock>,
}

impl CheckoutService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        carts: CartService,
        delivery: Arc<dyn CheckoutShipping>,
        addresses: Arc<dyn CheckoutAddressBook>,
        transactions: Arc<dyn OrderTransactions>,
        reader: Arc<dyn OrderReader>,
        shipments: Arc<dyn ShipmentViewReader>,
        costs: Arc<dyn ItemCostReader>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            carts,
            delivery,
            addresses,
            transactions,
            reader,
            shipments,
            costs,
            clock,
        }
    }

    /// Loja e sessão; usado antes de recusar um corpo inválido.
    pub async fn check_access(
        &self,
        slug: &str,
        credential: &CartCredential,
    ) -> Result<(), CheckoutError> {
        self.carts.identify(slug, credential).await?;
        Ok(())
    }

    pub async fn checkout(
        &self,
        slug: &str,
        credential: &CartCredential,
        request: CheckoutRequest,
    ) -> Result<CheckoutOutcome, CheckoutError> {
        let outcome = self.submit(slug, credential, request).await;
        // Só o motivo: nenhum dado da requisição entra no log.
        if let Err(reason) = &outcome {
            tracing::info!(?reason, "checkout refused");
        }
        outcome
    }

    async fn submit(
        &self,
        slug: &str,
        credential: &CartCredential,
        request: CheckoutRequest,
    ) -> Result<CheckoutOutcome, CheckoutError> {
        let (tenant_id, buyer) = self.carts.identify(slug, credential).await?;
        let validated = validate(&request, &buyer)?;
        let fingerprint = request_fingerprint(&request, &validated, &buyer)?;
        // Antes do carrinho: o da compra original já foi consumido.
        if let Some(existing) = self.reader.by_key(tenant_id, &validated.key).await? {
            return self.replay(tenant_id, &buyer, &fingerprint, existing).await;
        }
        let order = match self
            .prepare(tenant_id, &buyer, &request, &validated, fingerprint.clone())
            .await
        {
            Ok(order) => order,
            // A requisição concorrente com a mesma chave pode ter consumido o carrinho.
            Err(error) => {
                return match self.reader.by_key(tenant_id, &validated.key).await? {
                    Some(existing) => self.replay(tenant_id, &buyer, &fingerprint, existing).await,
                    None => Err(error),
                };
            }
        };
        let (mut order, access_token) = order;
        let order_id = order.order_id;
        let access = match &order.owner {
            OrderOwner::Guest {
                access_token_hash, ..
            } => OrderAccess::Guest(access_token_hash.clone()),
            OrderOwner::Account { account_id, .. } => OrderAccess::Account(*account_id),
        };
        order.now_unix = self.clock.now_unix();
        order.expires_at_unix = OrderState::placed(order.now_unix).expires_at_unix;
        match self.transactions.place(order).await {
            Ok(()) => {}
            Err(error) => {
                // Qualquer falha pode vir de uma repetição concorrente que venceu a corrida.
                return match self.reader.by_key(tenant_id, &validated.key).await? {
                    Some(existing) => self.replay(tenant_id, &buyer, &fingerprint, existing).await,
                    None => Err(error.into()),
                };
            }
        }
        let order = self
            .reader
            .find(tenant_id, order_id, &access)
            .await?
            .ok_or(CheckoutError::Storage)?;
        tracing::info!(
            order_id = %order.id,
            order_number = order.number,
            tenant_id = %tenant_id.0,
            postal_code_prefix = order.address.postal_code.get(..5).unwrap_or_default(),
            "order placed"
        );
        Ok(CheckoutOutcome {
            order,
            access_token,
            created: true,
        })
    }

    /// Recalcula tudo e monta o que a transação vai gravar.
    async fn prepare(
        &self,
        tenant_id: TenantId,
        buyer: &Buyer,
        request: &CheckoutRequest,
        validated: &Validated,
        request_fingerprint: Vec<u8>,
    ) -> Result<(PlaceOrder, Option<String>), CheckoutError> {
        let CheckoutBasis {
            cart_id,
            fingerprint: cart_fingerprint,
            coupon_code,
            summary,
        } = self.carts.checkout_basis(tenant_id, buyer).await?;
        if !summary.ready_for_checkout {
            return Err(CheckoutError::CartNotReady);
        }
        if matches!(summary.coupon, Some(CouponState::NotApplicable { .. })) {
            return Err(CheckoutError::CouponNotApplicable);
        }
        let (address, contact) = self.destination(buyer, validated).await?;
        let lines = build_order_lines(&summary, &validated.heights)?;
        let delivery = self
            .delivery
            .confirm(&DeliveryRequest {
                tenant_id,
                cart_id,
                cart_fingerprint: cart_fingerprint.clone(),
                subtotal_after_discount: summary.total,
                has_purchasable_line: true,
                items: summary.purchasable_items(),
                postal_code: address.postal_code.clone(),
                quote_id: request.quote_id,
                method_code: request.method_code.clone(),
            })
            .await?;
        let totals = OrderTotals::new(&lines, delivery.fee);
        if request
            .expected_total
            .is_some_and(|expected| expected != totals.total)
        {
            return Err(CheckoutError::TotalChanged);
        }
        let (owner, access_token, profile_height) = match buyer {
            Buyer::Guest { token_hash } => {
                let (token, access_token_hash) = new_access_token()?;
                let owner = OrderOwner::Guest {
                    cart_token_hash: token_hash.clone().ok_or(CheckoutError::NotFound)?,
                    access_token_hash,
                };
                (owner, Some(token), None)
            }
            Buyer::Consumer(consumer) => {
                let owner = OrderOwner::Account {
                    account_id: consumer.account_id,
                    customer_id: consumer.customer_id,
                };
                let height = lines.iter().find_map(|line| line.height).map(HeightCm::get);
                (owner, None, height)
            }
        };
        let unit_costs = self.unit_costs(tenant_id, &lines).await;
        let order = PlaceOrder {
            tenant_id,
            order_id: Uuid::new_v4(),
            cart_id,
            cart_fingerprint,
            idempotency_key: validated.key.clone(),
            request_fingerprint,
            owner,
            contact,
            address,
            delivery,
            lines,
            unit_costs,
            totals,
            coupon_code,
            profile_height,
            now_unix: 0,
            expires_at_unix: 0,
        };
        Ok((order, access_token))
    }

    /// O custo é informação da loja: se não puder ser lido, a venda segue sem ele.
    async fn unit_costs(&self, tenant_id: TenantId, lines: &[OrderLine]) -> HashMap<Uuid, Decimal> {
        let variant_ids: Vec<Uuid> = lines
            .iter()
            .map(|line| line.variant_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        self.costs
            .unit_costs(tenant_id, &variant_ids)
            .await
            .unwrap_or_else(|_| {
                tracing::warn!(tenant_id = %tenant_id.0, "unit costs could not be read for an order");
                HashMap::new()
            })
    }

    /// Endereço e contato do pedido; o consumidor completa o contato pelo perfil.
    async fn destination(
        &self,
        buyer: &Buyer,
        validated: &Validated,
    ) -> Result<(ShippingAddress, OrderContact), CheckoutError> {
        let mut name = validated.contact_name.clone();
        let mut email = validated.contact_email.clone();
        let mut phone = validated.contact_phone.clone();
        let address = match (&validated.destination, buyer) {
            (Destination::Inline(address), _) => address.clone(),
            (Destination::Saved(id), Buyer::Consumer(consumer)) => {
                ShippingAddress::new(self.addresses.saved_address(consumer, *id).await?)?
            }
            (Destination::Saved(_), Buyer::Guest { .. }) => return Err(CheckoutError::Validation),
        };
        if let Buyer::Consumer(consumer) = buyer {
            let defaults = self.addresses.contact_defaults(consumer).await?;
            name = name.or(Some(defaults.name));
            email = email.or(Some(defaults.email));
            phone = phone.or(defaults.phone);
        }
        let (Some(name), Some(email)) = (name, email) else {
            return Err(CheckoutError::Validation);
        };
        let contact = OrderContact::new(&name, &email, phone.as_deref())?;
        Ok((address, contact))
    }

    /// Só o mesmo dono com a mesma requisição recebe o pedido original.
    async fn replay(
        &self,
        tenant_id: TenantId,
        buyer: &Buyer,
        fingerprint: &[u8],
        existing: KeyedOrder,
    ) -> Result<CheckoutOutcome, CheckoutError> {
        let same_owner = match (&existing.owner, buyer) {
            (
                OrderOwner::Guest {
                    cart_token_hash, ..
                },
                Buyer::Guest { token_hash },
            ) => token_hash.as_ref() == Some(cart_token_hash),
            (OrderOwner::Account { account_id, .. }, Buyer::Consumer(consumer)) => {
                *account_id == consumer.account_id
            }
            _ => false,
        };
        if !same_owner || existing.request_fingerprint != fingerprint {
            return Err(CheckoutError::IdempotencyConflict);
        }
        let (access_token, access) = match existing.owner {
            OrderOwner::Guest { .. } => {
                let (token, hash) = new_access_token()?;
                self.transactions
                    .rotate_guest_token(tenant_id, existing.order.id, &hash)
                    .await?;
                (Some(token), OrderAccess::Guest(hash))
            }
            OrderOwner::Account { account_id, .. } => (None, OrderAccess::Account(account_id)),
        };
        // Um pedido vencido é gravado como expirado antes de ser devolvido.
        let order = self
            .load(tenant_id, Some(existing.order.id), &access)
            .await?;
        Ok(CheckoutOutcome {
            order,
            access_token,
            created: false,
        })
    }

    /// Pedidos da conta nesta loja.
    pub async fn list(
        &self,
        slug: &str,
        bearer: Option<&str>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<OrderSummary>, CheckoutError> {
        let credential = CartCredential::Consumer(bearer.map(str::to_owned));
        let (tenant_id, buyer) = self.carts.identify(slug, &credential).await?;
        let Buyer::Consumer(consumer) = buyer else {
            return Err(CheckoutError::Unauthenticated);
        };
        if !(1..=PAGE_MAX).contains(&limit) {
            return Err(CheckoutError::Validation);
        }
        let account = consumer.account_id;
        let orders = self.reader.list(tenant_id, account, limit, offset).await?;
        let now = self.clock.now_unix();
        let overdue: Vec<Uuid> = orders
            .iter()
            .filter(|order| {
                order.status == OrderStatus::AwaitingPayment && now >= order.expires_at_unix
            })
            .map(|order| order.id)
            .collect();
        if overdue.is_empty() {
            return Ok(orders);
        }
        for order_id in overdue {
            self.transactions.expire(tenant_id, order_id, now).await?;
        }
        Ok(self.reader.list(tenant_id, account, limit, offset).await?)
    }

    /// `order_id` `None` é um identificador malformado, indistinguível de inexistente.
    pub async fn get(
        &self,
        slug: &str,
        credential: &OrderCredential,
        order_id: Option<Uuid>,
    ) -> Result<OrderRecord, CheckoutError> {
        let (tenant_id, access) = self.access(slug, credential).await?;
        self.load(tenant_id, order_id, &access).await
    }

    /// Cancelar de novo devolve o pedido já cancelado, sem efeito.
    pub async fn cancel(
        &self,
        slug: &str,
        credential: &OrderCredential,
        order_id: Option<Uuid>,
    ) -> Result<OrderRecord, CheckoutError> {
        let (tenant_id, access) = self.access(slug, credential).await?;
        let order = self.load(tenant_id, order_id, &access).await?;
        let now = self.clock.now_unix();
        let state = OrderState {
            status: order.status,
            fulfillment: order.fulfillment_status,
            expires_at_unix: order.expires_at_unix,
        };
        if state.cancel(now)? == Cancellation::AlreadyCancelled {
            return Ok(order);
        }
        let applied = self.transactions.cancel(tenant_id, order.id, now).await?;
        // Sem aplicar, outra transação mudou o pedido entre a leitura e a gravação.
        let order = self.load(tenant_id, order_id, &access).await?;
        match order.status {
            OrderStatus::Cancelled => {
                if applied {
                    tracing::info!(order_id = %order.id, "order cancelled");
                }
                Ok(order)
            }
            // A loja confirmou entre a leitura e a gravação.
            OrderStatus::Confirmed | OrderStatus::Expired => Err(CheckoutError::NotCancellable),
            OrderStatus::AwaitingPayment => Err(CheckoutError::Storage),
        }
    }

    /// Loja, depois credencial.
    async fn access(
        &self,
        slug: &str,
        credential: &OrderCredential,
    ) -> Result<(TenantId, OrderAccess), CheckoutError> {
        let cart = match credential {
            OrderCredential::Consumer(bearer) => CartCredential::Consumer(bearer.clone()),
            OrderCredential::Guest(_) => CartCredential::Guest(None),
        };
        let (tenant_id, buyer) = self.carts.identify(slug, &cart).await?;
        let access = match (buyer, credential) {
            (Buyer::Consumer(consumer), _) => OrderAccess::Account(consumer.account_id),
            (_, OrderCredential::Guest(Some(token)))
                if token.len() == ACCESS_TOKEN_HEX
                    && token.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
            {
                OrderAccess::Guest(credentials::token_hash(token))
            }
            _ => return Err(CheckoutError::NotFound),
        };
        Ok((tenant_id, access))
    }

    /// Lê o pedido, gravando antes a expiração se o prazo venceu.
    async fn load(
        &self,
        tenant_id: TenantId,
        order_id: Option<Uuid>,
        access: &OrderAccess,
    ) -> Result<OrderRecord, CheckoutError> {
        let order_id = order_id.ok_or(CheckoutError::NotFound)?;
        let mut order = self
            .reader
            .find(tenant_id, order_id, access)
            .await?
            .ok_or(CheckoutError::NotFound)?;
        let now = self.clock.now_unix();
        if order.status == OrderStatus::AwaitingPayment && now >= order.expires_at_unix {
            self.transactions.expire(tenant_id, order_id, now).await?;
            order = self
                .reader
                .find(tenant_id, order_id, access)
                .await?
                .ok_or(CheckoutError::NotFound)?;
        }
        order.shipment = self
            .shipments
            .shipment_of_order(tenant_id, order.id)
            .await?;
        Ok(order)
    }
}

impl From<CartError> for CheckoutError {
    fn from(error: CartError) -> Self {
        match error {
            CartError::Validation => Self::Validation,
            CartError::Unauthenticated => Self::Unauthenticated,
            CartError::NotFound => Self::NotFound,
            CartError::CouponNotApplicable => Self::CouponNotApplicable,
            CartError::Storage => Self::Storage,
            CartError::ItemNotPurchasable | CartError::LineLimit | CartError::Internal => {
                Self::Internal
            }
        }
    }
}

impl From<OrderError> for CheckoutError {
    fn from(error: OrderError) -> Self {
        match error {
            OrderError::Validation => Self::Validation,
            OrderError::EmptyCart => Self::CartNotReady,
            OrderError::NotCancellable | OrderError::TransitionNotAllowed => Self::NotCancellable,
        }
    }
}

impl From<AddressBookError> for CheckoutError {
    fn from(error: AddressBookError) -> Self {
        match error {
            AddressBookError::NotFound => Self::NotFound,
            AddressBookError::Storage => Self::Storage,
        }
    }
}

impl From<DeliveryError> for CheckoutError {
    fn from(error: DeliveryError) -> Self {
        match error {
            DeliveryError::QuoteChanged => Self::QuoteChanged,
            DeliveryError::MethodUnavailable => Self::MethodUnavailable,
            DeliveryError::NotAvailable => Self::NotAvailable,
            DeliveryError::NotFound => Self::NotFound,
            DeliveryError::NotQuotable => Self::CartNotReady,
            DeliveryError::Storage => Self::Storage,
        }
    }
}

impl From<PlaceError> for CheckoutError {
    fn from(error: PlaceError) -> Self {
        match error {
            PlaceError::CartGone => Self::NotFound,
            PlaceError::CartChanged => Self::CartChanged,
            PlaceError::ItemsUnavailable => Self::ItemsUnavailable,
            PlaceError::CouponNotApplicable => Self::CouponNotApplicable,
            PlaceError::TooManyOpenOrders => Self::TooManyOpenOrders,
            PlaceError::DuplicateKey | PlaceError::Storage => Self::Storage,
        }
    }
}

impl From<OrderStorageError> for CheckoutError {
    fn from(_: OrderStorageError) -> Self {
        Self::Storage
    }
}

#[cfg(test)]
#[path = "../../tests/unit/sales/checkout.rs"]
mod tests;
