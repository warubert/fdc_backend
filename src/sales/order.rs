//! Domínio do pedido (ADR-034): estados e transições, expiração, itens, totais, contato,
//! endereço e a impressão da requisição de checkout. Sem I/O.

use super::{CartSummary, LineOption, LineState, Quantity, allocate_discount};
use crate::customers::{CustomerAddress, CustomerAddressId, DeliveryAddress};
use rust_decimal::Decimal;
use thiserror::Error;
use uuid::Uuid;

/// Prazo para o pagamento; depois dele o pedido expira.
pub const ORDER_TTL_HOURS: i64 = 72;
/// Pedidos aguardando pagamento e no prazo que um comprador mantém em cada loja (ADR-036).
pub const MAX_OPEN_ORDERS_PER_BUYER: i64 = 5;

/// Se o comprador com `open_orders` pedidos abertos ainda pode fazer outro.
pub fn may_open_order(open_orders: i64) -> bool {
    open_orders < MAX_OPEN_ORDERS_PER_BUYER
}
pub const MIN_HEIGHT_CM: i64 = 50;
pub const MAX_HEIGHT_CM: i64 = 250;
/// Linhas de um pedido, já divididas por altura.
pub const MAX_ORDER_LINES: usize = 50;
const CONTACT_NAME_MAX_CHARS: usize = 200;
const CONTACT_EMAIL_MAX_CHARS: usize = 254;
const CONTACT_PHONE_MAX_CHARS: usize = 40;
const CANCEL_NOTE_MAX_CHARS: usize = 500;
/// Único país atendido.
const COUNTRY: &str = "BR";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum OrderError {
    #[error("order input is invalid")]
    Validation,
    #[error("cart has no line ready to be ordered")]
    EmptyCart,
    #[error("order cannot be cancelled")]
    NotCancellable,
    #[error("order transition is not allowed")]
    TransitionNotAllowed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OrderStatus {
    AwaitingPayment,
    /// A loja assumiu o pedido; o pagamento segue pendente (ADR-035).
    Confirmed,
    Cancelled,
    Expired,
}

impl OrderStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::AwaitingPayment => "awaiting_payment",
            Self::Confirmed => "confirmed",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [
            Self::AwaitingPayment,
            Self::Confirmed,
            Self::Cancelled,
            Self::Expired,
        ]
        .into_iter()
        .find(|status| status.key() == key)
    }
}

/// Separado do estado do pedido; nenhum valor deste ciclo afirma pagamento recebido.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaymentStatus {
    Pending,
    Cancelled,
}

impl PaymentStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Situação da expedição vista pelo pedido (projeção de Sales, ADR-035).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FulfillmentStatus {
    Unfulfilled,
    Shipped,
    Delivered,
    Returned,
}

impl FulfillmentStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Unfulfilled => "unfulfilled",
            Self::Shipped => "shipped",
            Self::Delivered => "delivered",
            Self::Returned => "returned",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [
            Self::Unfulfilled,
            Self::Shipped,
            Self::Delivered,
            Self::Returned,
        ]
        .into_iter()
        .find(|status| status.key() == key)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CancelReason {
    ConsumerRequested,
    Expired,
    CustomerRequest,
    OutOfStock,
    PaymentNotReceived,
    SuspectedFraud,
    Other,
}

impl CancelReason {
    pub const fn key(self) -> &'static str {
        match self {
            Self::ConsumerRequested => "consumer_requested",
            Self::Expired => "expired",
            Self::CustomerRequest => "customer_request",
            Self::OutOfStock => "out_of_stock",
            Self::PaymentNotReceived => "payment_not_received",
            Self::SuspectedFraud => "suspected_fraud",
            Self::Other => "other",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [
            Self::ConsumerRequested,
            Self::Expired,
            Self::CustomerRequest,
            Self::OutOfStock,
            Self::PaymentNotReceived,
            Self::SuspectedFraud,
            Self::Other,
        ]
        .into_iter()
        .find(|reason| reason.key() == key)
    }

    /// Motivo escolhido pela loja.
    pub const fn is_store_reason(self) -> bool {
        !matches!(self, Self::ConsumerRequested | Self::Expired)
    }

    /// O que o consumidor vê: o motivo da loja não é exposto.
    pub const fn consumer_key(self) -> &'static str {
        if self.is_store_reason() {
            "store_cancelled"
        } else {
            self.key()
        }
    }
}

/// Cancelamento pedido pela loja. `Debug` não mostra a observação.
#[derive(Clone, Eq, PartialEq)]
pub struct StoreCancellation {
    reason: CancelReason,
    note: Option<String>,
}

impl std::fmt::Debug for StoreCancellation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "StoreCancellation({})", self.reason.key())
    }
}

impl StoreCancellation {
    /// Observação opcional, obrigatória em `other`; em branco vale como ausente.
    pub fn new(reason: &str, note: Option<&str>) -> Result<Self, OrderError> {
        let reason = CancelReason::from_key(reason)
            .filter(|reason| reason.is_store_reason())
            .ok_or(OrderError::Validation)?;
        let note = note.map(str::trim).filter(|note| !note.is_empty());
        let invalid = |note: &str| {
            note.chars().count() > CANCEL_NOTE_MAX_CHARS
                || note
                    .chars()
                    .any(|character| character.is_control() && !"\n\r\t".contains(character))
        };
        if note.is_some_and(invalid) || (reason == CancelReason::Other && note.is_none()) {
            return Err(OrderError::Validation);
        }
        Ok(Self {
            reason,
            note: note.map(str::to_owned),
        })
    }

    pub const fn reason(&self) -> CancelReason {
        self.reason
    }

    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }
}

/// O que um pedido de cancelamento aceito faz.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cancellation {
    Apply,
    /// Repetição: nada muda.
    AlreadyCancelled,
}

/// O que um pedido de confirmação aceito faz.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Confirmation {
    Apply,
    /// Repetição: nada muda.
    AlreadyConfirmed,
}

/// Estado gravado, expedição e prazo. O instante vem sempre de quem chama.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OrderState {
    pub status: OrderStatus,
    pub fulfillment: FulfillmentStatus,
    pub expires_at_unix: i64,
}

impl OrderState {
    /// Pedido criado agora.
    pub fn placed(now_unix: i64) -> Self {
        Self {
            status: OrderStatus::AwaitingPayment,
            fulfillment: FulfillmentStatus::Unfulfilled,
            expires_at_unix: now_unix.saturating_add(ORDER_TTL_HOURS * 3600),
        }
    }

    /// No instante do prazo o pedido já está expirado, gravado ou não.
    pub fn effective_status(&self, now_unix: i64) -> OrderStatus {
        match self.status {
            OrderStatus::AwaitingPayment if now_unix >= self.expires_at_unix => {
                OrderStatus::Expired
            }
            status => status,
        }
    }

    pub fn payment_status(&self, now_unix: i64) -> PaymentStatus {
        match self.effective_status(now_unix) {
            OrderStatus::AwaitingPayment | OrderStatus::Confirmed => PaymentStatus::Pending,
            OrderStatus::Cancelled | OrderStatus::Expired => PaymentStatus::Cancelled,
        }
    }

    /// Transições gravadas permitidas: aguardando → confirmado ou cancelado (antes do prazo)
    /// ou → expirado (no prazo ou depois); confirmado e não expedido → cancelado. Cancelado e
    /// expirado não mudam.
    pub fn allows(&self, to: OrderStatus, now_unix: i64) -> bool {
        match (self.status, to) {
            (OrderStatus::AwaitingPayment, OrderStatus::Confirmed | OrderStatus::Cancelled) => {
                now_unix < self.expires_at_unix
            }
            (OrderStatus::AwaitingPayment, OrderStatus::Expired) => {
                now_unix >= self.expires_at_unix
            }
            (OrderStatus::Confirmed, OrderStatus::Cancelled) => {
                self.fulfillment == FulfillmentStatus::Unfulfilled
            }
            _ => false,
        }
    }

    /// Cancelamento pelo consumidor, só enquanto o pedido aguarda pagamento.
    pub fn cancel(&self, now_unix: i64) -> Result<Cancellation, OrderError> {
        match self.effective_status(now_unix) {
            OrderStatus::AwaitingPayment => Ok(Cancellation::Apply),
            OrderStatus::Cancelled => Ok(Cancellation::AlreadyCancelled),
            OrderStatus::Confirmed | OrderStatus::Expired => Err(OrderError::NotCancellable),
        }
    }

    pub fn confirm(&self, now_unix: i64) -> Result<Confirmation, OrderError> {
        match self.effective_status(now_unix) {
            OrderStatus::AwaitingPayment => Ok(Confirmation::Apply),
            OrderStatus::Confirmed => Ok(Confirmation::AlreadyConfirmed),
            OrderStatus::Cancelled | OrderStatus::Expired => Err(OrderError::TransitionNotAllowed),
        }
    }

    pub fn cancel_by_store(&self, now_unix: i64) -> Result<Cancellation, OrderError> {
        if self.effective_status(now_unix) == OrderStatus::Cancelled {
            Ok(Cancellation::AlreadyCancelled)
        } else if self.allows(OrderStatus::Cancelled, now_unix) {
            Ok(Cancellation::Apply)
        } else {
            Err(OrderError::TransitionNotAllowed)
        }
    }

    /// Só o pedido confirmado e ainda não expedido pode ser expedido.
    pub fn dispatch(&self) -> Result<(), OrderError> {
        if self.status == OrderStatus::Confirmed
            && self.fulfillment == FulfillmentStatus::Unfulfilled
        {
            Ok(())
        } else {
            Err(OrderError::TransitionNotAllowed)
        }
    }
}

/// Altura de quem vai usar o item, em centímetros inteiros.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeightCm(u16);

impl HeightCm {
    pub fn new(value: i64) -> Result<Self, OrderError> {
        u16::try_from(value)
            .ok()
            .filter(|_| (MIN_HEIGHT_CM..=MAX_HEIGHT_CM).contains(&value))
            .map(Self)
            .ok_or(OrderError::Validation)
    }

    pub const fn get(self) -> u16 {
        self.0
    }
}

fn text(value: &str, max_chars: usize) -> Result<&str, OrderError> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > max_chars || value.chars().any(char::is_control)
    {
        return Err(OrderError::Validation);
    }
    Ok(value)
}

/// Contato copiado no pedido. `Debug` não mostra os dados pessoais.
#[derive(Clone, Eq, PartialEq)]
pub struct OrderContact {
    name: String,
    email: String,
    phone: Option<String>,
}

impl std::fmt::Debug for OrderContact {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("OrderContact(***)")
    }
}

impl OrderContact {
    pub fn new(name: &str, email: &str, phone: Option<&str>) -> Result<Self, OrderError> {
        Ok(Self {
            name: Self::parse_name(name)?,
            email: Self::parse_email(email)?,
            phone: phone.map(Self::parse_phone).transpose()?,
        })
    }

    pub fn parse_name(value: &str) -> Result<String, OrderError> {
        text(value, CONTACT_NAME_MAX_CHARS).map(str::to_owned)
    }

    /// Normalizado em minúsculas.
    pub fn parse_email(value: &str) -> Result<String, OrderError> {
        let value = text(value, CONTACT_EMAIL_MAX_CHARS)?.to_ascii_lowercase();
        let valid = value.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && !domain.is_empty() && !domain.contains('@')
        });
        valid.then_some(value).ok_or(OrderError::Validation)
    }

    pub fn parse_phone(value: &str) -> Result<String, OrderError> {
        text(value, CONTACT_PHONE_MAX_CHARS).map(str::to_owned)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn email(&self) -> &str {
        &self.email
    }

    pub fn phone(&self) -> Option<&str> {
        self.phone.as_deref()
    }
}

/// Endereço como chega do cliente.
#[derive(Clone)]
pub struct ShippingAddressInput {
    pub recipient_name: String,
    pub postal_code: String,
    pub street: String,
    pub number: String,
    pub complement: Option<String>,
    pub district: String,
    pub city: String,
    pub state: String,
    pub country: String,
}

impl std::fmt::Debug for ShippingAddressInput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ShippingAddressInput(***)")
    }
}

/// Endereço de entrega validado pelas regras do endereço do consumidor (ADR-031).
#[derive(Clone, Eq, PartialEq)]
pub struct ShippingAddress {
    pub recipient_name: String,
    pub postal_code: String,
    pub street: String,
    pub number: String,
    pub complement: Option<String>,
    pub district: String,
    pub city: String,
    pub state: String,
    pub country: String,
}

impl std::fmt::Debug for ShippingAddress {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ShippingAddress(***)")
    }
}

impl ShippingAddress {
    pub fn new(input: ShippingAddressInput) -> Result<Self, OrderError> {
        if input.country.trim() != COUNTRY {
            return Err(OrderError::Validation);
        }
        let complement = input.complement.filter(|value| !value.trim().is_empty());
        let fields = [
            &input.recipient_name,
            &input.street,
            &input.number,
            &input.district,
            &input.city,
        ];
        if fields
            .into_iter()
            .chain(complement.as_ref())
            .any(|value| value.chars().any(char::is_control))
        {
            return Err(OrderError::Validation);
        }
        let address = CustomerAddress::delivery(
            CustomerAddressId(Uuid::nil()),
            DeliveryAddress {
                label: "order".to_owned(),
                recipient_name: input.recipient_name,
                postal_code: input.postal_code,
                street: input.street,
                number: input.number,
                complement,
                district: input.district,
                city: input.city,
                state: input.state,
            },
        )
        .map_err(|_| OrderError::Validation)?;
        Ok(Self {
            recipient_name: address.recipient_name.ok_or(OrderError::Validation)?,
            postal_code: address.postal_code,
            street: address.street,
            number: address.number.ok_or(OrderError::Validation)?,
            complement: address.complement,
            district: address.district.ok_or(OrderError::Validation)?,
            city: address.city,
            state: address.region,
            country: address.country_code,
        })
    }
}

/// Item do pedido: cópia do catálogo no momento da compra, sem foto.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrderLine {
    pub product_id: Uuid,
    pub variant_id: Uuid,
    pub quantity: u32,
    pub product_name: String,
    pub variant_name: String,
    pub sku: String,
    pub options: Vec<LineOption>,
    pub unit_price: Decimal,
    pub line_subtotal: Decimal,
    pub discount: Decimal,
    pub line_total: Decimal,
    pub requires_height: bool,
    pub height: Option<HeightCm>,
}

/// Duas casas fixas.
fn money(mut amount: Decimal) -> Decimal {
    amount.rescale(2);
    amount
}

/// Altura como chega do cliente.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ItemHeightInput {
    pub variant_id: Uuid,
    pub height_cm: i64,
    /// Peças com essa altura; ausente vale a linha inteira do carrinho.
    pub quantity: Option<i64>,
}

/// Altura de quem vai usar uma parte (ou o total) das peças de uma variante (ADR-037).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ItemHeight {
    pub variant_id: Uuid,
    pub height: HeightCm,
    pub quantity: Option<u32>,
}

impl ItemHeight {
    /// Valida e soma as entradas de mesma variante e altura, na ordem recebida. A variante só
    /// repete se todas as entradas dela trazem quantidade.
    pub fn parse_all(inputs: &[ItemHeightInput]) -> Result<Vec<Self>, OrderError> {
        let mut parsed: Vec<Self> = Vec::with_capacity(inputs.len());
        for input in inputs {
            let entry = Self {
                variant_id: input.variant_id,
                height: HeightCm::new(input.height_cm)?,
                quantity: input.quantity.map(line_quantity).transpose()?,
            };
            if parsed.iter().any(|known| {
                known.variant_id == entry.variant_id
                    && (known.quantity.is_none() || entry.quantity.is_none())
            }) {
                return Err(OrderError::Validation);
            }
            let same = parsed
                .iter_mut()
                .find(|known| known.variant_id == entry.variant_id && known.height == entry.height);
            match (same, entry.quantity) {
                (Some(known), Some(more)) => {
                    let sum = i64::from(known.quantity.unwrap_or_default()) + i64::from(more);
                    known.quantity = Some(line_quantity(sum)?);
                }
                _ => parsed.push(entry),
            }
        }
        Ok(parsed)
    }
}

fn line_quantity(value: i64) -> Result<u32, OrderError> {
    u32::try_from(value)
        .ok()
        .and_then(|value| Quantity::new(value).ok())
        .map(Quantity::get)
        .ok_or(OrderError::Validation)
}

/// Partes `(quantidade, altura)` de uma linha do carrinho; juntas somam a linha inteira.
fn line_parts(
    quantity: u32,
    requires_height: bool,
    heights: &[ItemHeight],
    variant_id: Uuid,
) -> Result<Vec<(u32, Option<HeightCm>)>, OrderError> {
    if !requires_height {
        return Ok(vec![(quantity, None)]);
    }
    let parts: Vec<(u32, Option<HeightCm>)> = heights
        .iter()
        .filter(|entry| entry.variant_id == variant_id)
        .map(|entry| (entry.quantity.unwrap_or(quantity), Some(entry.height)))
        .collect();
    let informed: u64 = parts.iter().map(|(part, _)| u64::from(*part)).sum();
    if informed == u64::from(quantity) {
        Ok(parts)
    } else {
        Err(OrderError::Validation)
    }
}

/// Linhas do pedido a partir do carrinho recalculado, na ordem dele: uma por variante ou, quando
/// as peças têm alturas diferentes, uma por altura, dividindo entre elas o desconto da linha.
/// Todas as peças que exigem altura precisam dela; altura de variante fora do carrinho é
/// recusada; altura em item que não exige é ignorada.
pub fn build_order_lines(
    cart: &CartSummary,
    heights: &[ItemHeight],
) -> Result<Vec<OrderLine>, OrderError> {
    if !cart.ready_for_checkout || cart.lines.is_empty() {
        return Err(OrderError::EmptyCart);
    }
    let in_cart = |variant_id: Uuid| {
        cart.lines
            .iter()
            .any(|line| line.line.variant_id == variant_id)
    };
    if !heights.iter().all(|entry| in_cart(entry.variant_id)) {
        return Err(OrderError::Validation);
    }
    let mut lines = Vec::with_capacity(cart.lines.len());
    for priced in &cart.lines {
        let (LineState::Purchasable, Some(variant)) = (priced.state, &priced.variant) else {
            return Err(OrderError::EmptyCart);
        };
        let parts = line_parts(
            priced.line.quantity.get(),
            variant.requires_height,
            heights,
            priced.line.variant_id,
        )?;
        let unit_price = money(variant.unit_price);
        let subtotals: Vec<Decimal> = parts
            .iter()
            .map(|(quantity, _)| money(unit_price.saturating_mul(Decimal::from(*quantity))))
            .collect();
        let discounts = allocate_discount(priced.discount, &subtotals);
        for (((quantity, height), line_subtotal), discount) in
            parts.into_iter().zip(subtotals).zip(discounts)
        {
            lines.push(OrderLine {
                product_id: priced.line.product_id,
                variant_id: priced.line.variant_id,
                quantity,
                product_name: variant.product_name.clone(),
                variant_name: variant.variant_name.clone(),
                sku: variant.sku.clone(),
                options: variant.options.clone(),
                unit_price,
                line_subtotal,
                discount,
                line_total: money(line_subtotal - discount),
                requires_height: variant.requires_height,
                height,
            });
        }
    }
    if lines.len() > MAX_ORDER_LINES {
        return Err(OrderError::Validation);
    }
    Ok(lines)
}

/// Unidades por variante, na ordem das linhas: o estoque não distingue alturas.
pub fn units_by_variant(lines: &[OrderLine]) -> Vec<(Uuid, u32)> {
    let mut units: Vec<(Uuid, u32)> = Vec::with_capacity(lines.len());
    for line in lines {
        match units.iter_mut().find(|(id, _)| *id == line.variant_id) {
            Some((_, quantity)) => *quantity = quantity.saturating_add(line.quantity),
            None => units.push((line.variant_id, line.quantity)),
        }
    }
    units
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OrderTotals {
    pub subtotal: Decimal,
    pub discount: Decimal,
    pub delivery_fee: Decimal,
    pub total: Decimal,
}

impl OrderTotals {
    /// `total = subtotal - desconto + frete`.
    pub fn new(lines: &[OrderLine], delivery_fee: Decimal) -> Self {
        let sum = |value: fn(&OrderLine) -> Decimal| {
            money(
                lines
                    .iter()
                    .map(value)
                    .fold(Decimal::ZERO, Decimal::saturating_add),
            )
        };
        let subtotal = sum(|line| line.line_subtotal);
        let discount = sum(|line| line.discount);
        let delivery_fee = money(delivery_fee);
        Self {
            subtotal,
            discount,
            delivery_fee,
            total: money((subtotal - discount).saturating_add(delivery_fee)),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum FingerprintDestination<'a> {
    Inline(&'a ShippingAddress),
    Saved(Uuid),
}

/// A requisição como enviada, sem o conteúdo do carrinho (que é consumido).
#[derive(Clone, Copy, Debug)]
pub struct FingerprintInput<'a> {
    /// Hash do token do carrinho do convidado ou ID da conta.
    pub owner: &'a str,
    pub contact_name: Option<&'a str>,
    pub contact_email: Option<&'a str>,
    pub contact_phone: Option<&'a str>,
    pub destination: FingerprintDestination<'a>,
    pub quote_id: Uuid,
    pub method_code: &'a str,
    pub heights: &'a [ItemHeight],
    pub expected_total: Option<Decimal>,
}

/// Texto canônico: cada campo leva o próprio tamanho, para que valores não se confundam.
pub fn checkout_fingerprint_input(input: &FingerprintInput<'_>) -> String {
    fn push(text: &mut String, value: Option<&str>) {
        match value {
            Some(value) => {
                text.push_str(&value.len().to_string());
                text.push(':');
                text.push_str(value);
            }
            None => text.push('-'),
        }
        text.push('|');
    }
    let mut text = String::new();
    push(&mut text, Some(input.owner));
    push(&mut text, input.contact_name);
    push(&mut text, input.contact_email);
    push(&mut text, input.contact_phone);
    match input.destination {
        FingerprintDestination::Inline(address) => {
            push(&mut text, Some("inline"));
            for value in [
                &address.recipient_name,
                &address.postal_code,
                &address.street,
                &address.number,
                &address.district,
                &address.city,
                &address.state,
                &address.country,
            ] {
                push(&mut text, Some(value));
            }
            push(&mut text, address.complement.as_deref());
        }
        FingerprintDestination::Saved(id) => {
            push(&mut text, Some("saved"));
            push(&mut text, Some(&id.to_string()));
        }
    }
    push(&mut text, Some(&input.quote_id.to_string()));
    push(&mut text, Some(input.method_code));
    let mut heights: Vec<(Uuid, u16, Option<u32>)> = input
        .heights
        .iter()
        .map(|entry| (entry.variant_id, entry.height.get(), entry.quantity))
        .collect();
    heights.sort_unstable();
    for (variant_id, height, quantity) in heights {
        // Sem quantidade, o texto é o de antes do ADR-037: repetições antigas seguem valendo.
        let quantity = quantity.map_or_else(String::new, |quantity| format!("x{quantity}"));
        push(&mut text, Some(&format!("{variant_id}={height}{quantity}")));
    }
    push(
        &mut text,
        input
            .expected_total
            .map(|total| total.normalize().to_string())
            .as_deref(),
    );
    text
}

#[cfg(test)]
#[path = "../../tests/unit/sales/order.rs"]
mod tests;
