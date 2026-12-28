use rust_decimal::{Decimal, RoundingStrategy};
use thiserror::Error;
use uuid::Uuid;

const MIN_SUPPORTED_UNIX_TIMESTAMP: i64 = -62_135_596_800;
const MAX_SUPPORTED_UNIX_TIMESTAMP: i64 = 253_402_300_799;

pub mod application;
pub mod infrastructure;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum CouponError {
    #[error("coupon input is invalid")]
    Validation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CouponDiscount {
    Percentage(Decimal),
    FixedBrl(Decimal),
}

impl CouponDiscount {
    pub fn percentage(value: Decimal) -> Result<Self, CouponError> {
        if value <= Decimal::ZERO || value > Decimal::ONE_HUNDRED || value.scale() > 2 {
            return Err(CouponError::Validation);
        }
        Ok(Self::Percentage(value))
    }

    pub fn fixed_brl(value: Decimal) -> Result<Self, CouponError> {
        if value <= Decimal::ZERO || value.scale() > 2 {
            return Err(CouponError::Validation);
        }
        Ok(Self::FixedBrl(value))
    }

    pub const fn kind(self) -> &'static str {
        match self {
            Self::Percentage(_) => "percentage",
            Self::FixedBrl(_) => "fixed_brl",
        }
    }

    pub const fn value(self) -> Decimal {
        match self {
            Self::Percentage(value) | Self::FixedBrl(value) => value,
        }
    }

    /// Desconto em BRL sobre o subtotal (ADR-032): percentual arredondado meio para cima em
    /// duas casas, nunca acima do subtotal.
    pub fn amount_for(self, subtotal: Decimal) -> Decimal {
        let raw = match self {
            // Estouro (fora de qualquer subtotal real) cai no teto, que é o subtotal.
            Self::Percentage(percentage) => subtotal
                .checked_mul(percentage)
                .map_or(subtotal, |product| product / Decimal::ONE_HUNDRED)
                .round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero),
            Self::FixedBrl(value) => value,
        };
        let mut amount = raw.min(subtotal).max(Decimal::ZERO);
        amount.rescale(2);
        amount
    }
}

/// Código como é guardado: aparado, em maiúsculas ASCII, com letras, números, `-` e `_`.
pub fn normalize_code(raw: &str) -> Option<String> {
    let code = raw.trim().to_ascii_uppercase();
    let accepted = !code.is_empty()
        && code.len() <= 64
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    accepted.then_some(code)
}

/// Por que um cupom não vale agora. Só vai para log: a API pública responde sempre igual.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotApplicableReason {
    InvalidCode,
    NotFound,
    Status,
    NotStarted,
    Expired,
    UsageLimitReached,
    RequiresCustomer,
    CustomerLimitReached,
}

/// Uso registrado de um cupom, com o desconto como snapshot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CouponRedemption {
    pub id: Uuid,
    pub coupon_id: Uuid,
    pub coupon_code: String,
    pub customer_id: Option<Uuid>,
    pub idempotency_key: String,
    pub subtotal: Decimal,
    pub discount_amount: Decimal,
    /// Tipo e valor do cupom no instante do uso.
    pub discount: CouponDiscount,
    pub redeemed_at: i64,
    /// Repetição de um resgate já registrado.
    pub replayed: bool,
}

/// Chave de idempotência do resgate, única por loja.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RedemptionKey(String);

impl RedemptionKey {
    pub fn parse(raw: &str) -> Option<Self> {
        let accepted = (1..=128).contains(&raw.len())
            && raw
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
        accepted.then(|| Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CouponStatus {
    Draft,
    Active,
    Inactive,
    Archived,
}

impl CouponStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Active => "active",
            Self::Inactive => "inactive",
            Self::Archived => "archived",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Coupon {
    id: Uuid,
    tenant_id: crate::identity::TenantId,
    code: String,
    discount: CouponDiscount,
    starts_at: Option<i64>,
    expires_at: Option<i64>,
    usage_limit: Option<u32>,
    per_customer_limit: Option<u32>,
    priority: i32,
    status: CouponStatus,
}

impl Coupon {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: Uuid,
        tenant_id: crate::identity::TenantId,
        code: &str,
        discount: CouponDiscount,
        starts_at: Option<i64>,
        expires_at: Option<i64>,
        usage_limit: Option<u32>,
        per_customer_limit: Option<u32>,
        priority: i32,
        status: CouponStatus,
    ) -> Result<Self, CouponError> {
        let code = normalize_code(code).ok_or(CouponError::Validation)?;
        if starts_at.is_some_and(|value| {
            !(MIN_SUPPORTED_UNIX_TIMESTAMP..=MAX_SUPPORTED_UNIX_TIMESTAMP).contains(&value)
        }) || expires_at.is_some_and(|value| {
            !(MIN_SUPPORTED_UNIX_TIMESTAMP..=MAX_SUPPORTED_UNIX_TIMESTAMP).contains(&value)
        }) || starts_at
            .zip(expires_at)
            .is_some_and(|(starts_at, expires_at)| expires_at <= starts_at)
            || usage_limit.is_some_and(|limit| limit == 0 || i32::try_from(limit).is_err())
            || per_customer_limit.is_some_and(|limit| limit == 0 || i32::try_from(limit).is_err())
        {
            return Err(CouponError::Validation);
        }

        Ok(Self {
            id,
            tenant_id,
            code,
            discount,
            starts_at,
            expires_at,
            usage_limit,
            per_customer_limit,
            priority,
            status,
        })
    }

    pub const fn id(&self) -> Uuid {
        self.id
    }

    pub const fn tenant_id(&self) -> crate::identity::TenantId {
        self.tenant_id
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub const fn discount(&self) -> CouponDiscount {
        self.discount
    }

    pub const fn starts_at(&self) -> Option<i64> {
        self.starts_at
    }

    pub const fn expires_at(&self) -> Option<i64> {
        self.expires_at
    }

    pub const fn usage_limit(&self) -> Option<u32> {
        self.usage_limit
    }

    pub const fn per_customer_limit(&self) -> Option<u32> {
        self.per_customer_limit
    }

    pub const fn priority(&self) -> i32 {
        self.priority
    }

    pub const fn status(&self) -> CouponStatus {
        self.status
    }

    /// Regra única de aplicabilidade, da avaliação do carrinho e do resgate (ADR-032): início
    /// inclusivo, fim exclusivo. `customer_uses` é `None` quando não há consumidor identificado.
    pub fn applicability(
        &self,
        now_unix: i64,
        total_uses: u32,
        customer_uses: Option<u32>,
    ) -> Result<(), NotApplicableReason> {
        if self.status != CouponStatus::Active {
            return Err(NotApplicableReason::Status);
        }
        if self.starts_at.is_some_and(|starts_at| now_unix < starts_at) {
            return Err(NotApplicableReason::NotStarted);
        }
        if self
            .expires_at
            .is_some_and(|expires_at| now_unix >= expires_at)
        {
            return Err(NotApplicableReason::Expired);
        }
        if self.usage_limit.is_some_and(|limit| total_uses >= limit) {
            return Err(NotApplicableReason::UsageLimitReached);
        }
        if let Some(limit) = self.per_customer_limit {
            let uses = customer_uses.ok_or(NotApplicableReason::RequiresCustomer)?;
            if uses >= limit {
                return Err(NotApplicableReason::CustomerLimitReached);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/unit/promotions.rs"]
mod tests;
