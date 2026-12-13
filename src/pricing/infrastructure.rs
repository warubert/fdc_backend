use super::{
    ProductPrice,
    application::{PricingRepository, PricingRepositoryError},
};
use crate::identity::TenantId;
use async_trait::async_trait;
use sqlx::{PgPool, Row};

#[derive(Clone)]
pub struct PgPricingRepository {
    pool: PgPool,
}

impl PgPricingRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl PricingRepository for PgPricingRepository {
    async fn get_price(
        &self,
        tenant_id: TenantId,
        variant_id: crate::catalog::VariantId,
    ) -> Result<ProductPrice, PricingRepositoryError> {
        let row = sqlx::query(
            "SELECT amount, currency FROM pricing_product_prices \
             WHERE tenant_id = $1 AND variant_id = $2",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| PricingRepositoryError::Storage)?
        .ok_or(PricingRepositoryError::NotFound)?;
        let currency: String = row.get("currency");
        let currency = match currency.as_str() {
            "BRL" => super::Currency::Brl,
            _ => return Err(PricingRepositoryError::Storage),
        };
        ProductPrice::new(variant_id, row.get("amount"), currency)
            .map_err(|_| PricingRepositoryError::Storage)
    }

    async fn set_price(
        &self,
        tenant_id: TenantId,
        price: ProductPrice,
    ) -> Result<(), PricingRepositoryError> {
        sqlx::query(
            "INSERT INTO pricing_product_prices (tenant_id, variant_id, amount, currency) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (tenant_id, variant_id) DO UPDATE \
             SET amount = EXCLUDED.amount, currency = EXCLUDED.currency, updated_at = now()",
        )
        .bind(tenant_id.0)
        .bind(price.variant_id().0)
        .bind(price.amount())
        .bind(price.currency().code())
        .execute(&self.pool)
        .await
        .map_err(|error| {
            if error
                .as_database_error()
                .and_then(|database_error| database_error.code())
                .as_deref()
                == Some("23503")
            {
                PricingRepositoryError::NotFound
            } else {
                PricingRepositoryError::Storage
            }
        })?;
        Ok(())
    }
}
