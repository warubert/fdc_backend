//! Domínio de Sales (ADR-032): carrinho, preço recalculado, distribuição do desconto e junção.
//! Dinheiro é `Decimal` em BRL com duas casas; nada aqui é persistido como autoridade.

use rust_decimal::Decimal;
use std::collections::{HashMap, HashSet};
use thiserror::Error;
use uuid::Uuid;

pub mod admin;
pub mod application;
pub mod checkout;
pub mod infrastructure;
pub mod metrics;
pub mod order;

pub const MAX_LINE_QUANTITY: u32 = 99;
pub const MAX_CART_LINES: usize = 50;
/// Dias sem atividade até o carrinho expirar.
pub const CART_TTL_DAYS: u32 = 30;
/// Moeda de todos os valores do carrinho.
pub const CURRENCY: &str = "BRL";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum SalesError {
    #[error("cart input is invalid")]
    Validation,
    #[error("cart line limit was reached")]
    LineLimit,
}

/// Credencial do carrinho de convidado: 256 bits em hexadecimal minúsculo. Não aparece em
/// `Debug`.
#[derive(Clone, Eq, PartialEq)]
pub struct CartToken(String);

impl CartToken {
    pub fn parse(raw: &str) -> Option<Self> {
        (raw.len() == 64 && raw.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| Self(raw.to_ascii_lowercase()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for CartToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CartToken(***)")
    }
}

/// Unidades de uma linha: de 1 a [`MAX_LINE_QUANTITY`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Quantity(u32);

impl Quantity {
    pub fn new(value: u32) -> Result<Self, SalesError> {
        (1..=MAX_LINE_QUANTITY)
            .contains(&value)
            .then_some(Self(value))
            .ok_or(SalesError::Validation)
    }

    pub const fn get(self) -> u32 {
        self.0
    }

    pub fn checked_add(self, other: Self) -> Result<Self, SalesError> {
        Self::new(self.0 + other.0)
    }
}

/// Quantidade final de uma adição: soma na linha existente ou abre uma linha se houver vaga.
pub fn quantity_after_add(
    existing: Option<Quantity>,
    added: Quantity,
    line_count: usize,
) -> Result<Quantity, SalesError> {
    match existing {
        Some(existing) => existing.checked_add(added),
        None if line_count < MAX_CART_LINES => Ok(added),
        None => Err(SalesError::LineLimit),
    }
}

/// Linha do carrinho. Listas de linhas vêm sempre na ordem de inclusão.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CartLine {
    pub product_id: Uuid,
    pub variant_id: Uuid,
    pub quantity: Quantity,
}

/// Dados públicos de uma variante que pode ser comprada agora.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PurchasableVariant {
    pub product_id: Uuid,
    pub product_name: String,
    pub product_slug: String,
    pub variant_name: String,
    pub sku: String,
    pub options: Vec<LineOption>,
    /// Preço efetivo atual: o da variante ou, sem ele, o do produto.
    pub unit_price: Decimal,
    /// O checkout exige a altura de quem vai usar (ADR-034).
    pub requires_height: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LineOption {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineState {
    Purchasable,
    /// Saldo menor que a quantidade, ou disponibilidade não confirmada.
    Unavailable,
    /// Produto retirado ou inativo, ou variante inativa.
    NotPurchasable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PricedLine {
    pub line: CartLine,
    pub state: LineState,
    /// `None` em linha não comprável: dado de produto retirado não é exposto.
    pub variant: Option<PurchasableVariant>,
    pub line_total: Option<Decimal>,
    pub discount: Decimal,
    /// Total da linha depois do desconto.
    pub total: Option<Decimal>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CouponState {
    Applied { code: String, discount: Decimal },
    NotApplicable { code: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CartSummary {
    pub lines: Vec<PricedLine>,
    pub subtotal: Decimal,
    pub discount: Decimal,
    pub total: Decimal,
    pub coupon: Option<CouponState>,
    pub ready_for_checkout: bool,
    pub availability_degraded: bool,
}

impl CartSummary {
    /// Variante e quantidade das linhas compráveis.
    pub fn purchasable_items(&self) -> Vec<(Uuid, u32)> {
        self.lines
            .iter()
            .filter(|line| line.state == LineState::Purchasable)
            .map(|line| (line.line.variant_id, line.line.quantity.get()))
            .collect()
    }
}

/// Duas casas fixas para um valor que já tem no máximo duas.
fn scaled(mut amount: Decimal) -> Decimal {
    amount.rescale(2);
    amount
}

/// Recalcula o carrinho com o preço e a disponibilidade atuais. `sufficient` são as variantes
/// com saldo para a quantidade da linha; `None` quando a disponibilidade não foi confirmada.
pub fn price_cart(
    lines: &[CartLine],
    variants: &HashMap<Uuid, PurchasableVariant>,
    sufficient: Option<&HashSet<Uuid>>,
) -> CartSummary {
    let zero = scaled(Decimal::ZERO);
    let mut subtotal = zero;
    let lines: Vec<PricedLine> = lines
        .iter()
        .map(|line| {
            let variant = variants
                .get(&line.variant_id)
                .filter(|variant| variant.product_id == line.product_id)
                .cloned();
            let state = match &variant {
                None => LineState::NotPurchasable,
                Some(_) if sufficient.is_some_and(|ids| ids.contains(&line.variant_id)) => {
                    LineState::Purchasable
                }
                Some(_) => LineState::Unavailable,
            };
            // Preço NUMERIC sem teto de grandeza: o produto satura em vez de entrar em pânico.
            let line_total = variant.as_ref().map(|variant| {
                scaled(
                    variant
                        .unit_price
                        .saturating_mul(Decimal::from(line.quantity.get())),
                )
            });
            if state == LineState::Purchasable {
                subtotal = subtotal.saturating_add(line_total.unwrap_or(zero));
            }
            PricedLine {
                line: *line,
                state,
                variant,
                line_total,
                discount: zero,
                total: line_total,
            }
        })
        .collect();
    let ready_for_checkout = !lines.is_empty()
        && lines
            .iter()
            .all(|line| line.state == LineState::Purchasable);
    CartSummary {
        lines,
        subtotal,
        discount: zero,
        total: subtotal,
        coupon: None,
        ready_for_checkout,
        availability_degraded: sufficient.is_none(),
    }
}

/// Resumo de um carrinho já gravado cujo preço atual não pôde ser lido: nenhuma linha é
/// confirmada, nada é cobrado e o checkout fica bloqueado.
pub fn unpriced_cart(lines: &[CartLine]) -> CartSummary {
    let mut summary = price_cart(lines, &HashMap::new(), None);
    for line in &mut summary.lines {
        line.state = LineState::Unavailable;
    }
    summary
}

impl CartSummary {
    /// Cupom gravado que não pôde ser reavaliado agora: sem desconto e sem checkout.
    pub fn coupon_unconfirmed(&mut self, code: String) {
        self.apply_coupon(CouponState::NotApplicable { code });
        self.ready_for_checkout = false;
        self.availability_degraded = true;
    }

    /// Aplica o resultado da avaliação do cupom sobre o subtotal comprável.
    pub fn apply_coupon(&mut self, coupon: CouponState) {
        let zero = scaled(Decimal::ZERO);
        let discount = match &coupon {
            CouponState::Applied { discount, .. } => {
                scaled((*discount).min(self.subtotal).max(Decimal::ZERO))
            }
            CouponState::NotApplicable { .. } => zero,
        };
        let totals: Vec<Decimal> = self
            .lines
            .iter()
            .map(|line| match (line.state, line.line_total) {
                (LineState::Purchasable, Some(total)) => total,
                _ => zero,
            })
            .collect();
        for (line, share) in self
            .lines
            .iter_mut()
            .zip(allocate_discount(discount, &totals))
        {
            line.discount = share;
            line.total = line.line_total.map(|total| total - share);
        }
        self.discount = discount;
        self.total = self.subtotal - discount;
        self.coupon = Some(coupon);
    }
}

/// Valor em centavos de um montante com até duas casas.
fn cents(amount: Decimal) -> i128 {
    scaled(amount.max(Decimal::ZERO)).mantissa()
}

/// Distribui o desconto proporcionalmente ao total de cada linha, em centavos, pelo maior
/// resto; empate fica com a linha incluída primeiro. A soma das parcelas é o desconto.
pub fn allocate_discount(discount: Decimal, line_totals: &[Decimal]) -> Vec<Decimal> {
    let totals: Vec<i128> = line_totals.iter().map(|total| cents(*total)).collect();
    let subtotal = totals
        .iter()
        .fold(0_i128, |sum, total| sum.saturating_add(*total));
    let discount = cents(discount).min(subtotal);
    if discount == 0 {
        return vec![scaled(Decimal::ZERO); totals.len()];
    }
    let (mut shares, remainders): (Vec<i128>, Vec<i128>) = totals
        .iter()
        .map(|total| {
            let product = discount.saturating_mul(*total);
            (product / subtotal, product % subtotal)
        })
        .unzip();
    let spare = discount - shares.iter().sum::<i128>();
    let mut order: Vec<usize> = (0..shares.len()).collect();
    // Ordenação estável: no empate vale a ordem de inclusão.
    order.sort_by_key(|&index| std::cmp::Reverse(remainders[index]));
    for index in order.into_iter().take(usize::try_from(spare).unwrap_or(0)) {
        shares[index] += 1;
    }
    shares
        .into_iter()
        .map(|share| Decimal::from_i128_with_scale(share, 2))
        .collect()
}

/// Texto canônico do conteúdo do carrinho (ADR-033): variantes e quantidades em ordem de
/// variante, mais o cupom gravado. Preço não entra: o subtotal é comparado à parte.
pub fn cart_fingerprint_input(lines: &[CartLine], coupon_code: Option<&str>) -> String {
    let mut items: Vec<(Uuid, u32)> = lines
        .iter()
        .map(|line| (line.variant_id, line.quantity.get()))
        .collect();
    items.sort_unstable();
    let items: Vec<String> = items
        .iter()
        .map(|(variant_id, quantity)| format!("{variant_id}:{quantity}"))
        .collect();
    format!(
        "{}|coupon:{}",
        items.join(","),
        coupon_code.unwrap_or_default()
    )
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MergeOutcome {
    pub lines: Vec<CartLine>,
    /// Variantes cuja soma foi limitada a [`MAX_LINE_QUANTITY`].
    pub capped: Vec<Uuid>,
    /// Variantes do convidado que não couberam em [`MAX_CART_LINES`].
    pub dropped: Vec<Uuid>,
}

/// Junta o carrinho de convidado ao da conta, na ordem de inclusão do convidado.
pub fn merge_lines(account: &[CartLine], guest: &[CartLine]) -> MergeOutcome {
    let mut outcome = MergeOutcome {
        lines: account.to_vec(),
        ..MergeOutcome::default()
    };
    for line in guest {
        if let Some(existing) = outcome
            .lines
            .iter_mut()
            .find(|existing| existing.variant_id == line.variant_id)
        {
            let sum = existing.quantity.get() + line.quantity.get();
            if sum > MAX_LINE_QUANTITY {
                outcome.capped.push(line.variant_id);
            }
            existing.quantity = Quantity(sum.min(MAX_LINE_QUANTITY));
        } else if outcome.lines.len() < MAX_CART_LINES {
            outcome.lines.push(*line);
        } else {
            outcome.dropped.push(line.variant_id);
        }
    }
    outcome
}

#[cfg(test)]
#[path = "../tests/unit/sales.rs"]
mod tests;
