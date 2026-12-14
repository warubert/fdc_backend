use rust_decimal::Decimal;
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
        let code = code.trim().to_ascii_uppercase();
        if code.is_empty()
            || code.len() > 64
            || !code
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            || starts_at.is_some_and(|value| {
                !(MIN_SUPPORTED_UNIX_TIMESTAMP..=MAX_SUPPORTED_UNIX_TIMESTAMP).contains(&value)
            })
            || expires_at.is_some_and(|value| {
                !(MIN_SUPPORTED_UNIX_TIMESTAMP..=MAX_SUPPORTED_UNIX_TIMESTAMP).contains(&value)
            })
            || starts_at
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
}

#[cfg(test)]
#[path = "../tests/unit/promotions.rs"]
mod tests;
