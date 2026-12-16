use super::{
    ProductPrice,
    application::{PricingRepository, PricingRepositoryError},
};
use crate::{catalog::VariantId, identity::TenantId};
use async_trait::async_trait;
use rust_decimal::Decimal;
use sqlx::{PgConnection, PgPool, Row};

#[derive(Clone)]
pub struct PgPricingRepository {
    pool: PgPool,
}

impl PgPricingRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Preço vigente de uma variante do tenant (porta de leitura para Costing, ADR-022); `None`
/// sem preço cadastrado.
pub(crate) async fn current_price_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
) -> Result<Option<(Decimal, super::Currency)>, sqlx::Error> {
    Ok(
        current_prices_on_connection(connection, tenant_id, &[variant_id])
            .await?
            .remove(&variant_id),
    )
}

/// Preços vigentes das variantes do tenant, em lote; variante sem preço não aparece no mapa.
pub(crate) async fn current_prices_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_ids: &[VariantId],
) -> Result<std::collections::HashMap<VariantId, (Decimal, super::Currency)>, sqlx::Error> {
    let ids: Vec<uuid::Uuid> = variant_ids.iter().map(|id| id.0).collect();
    let rows = sqlx::query(
        "SELECT variant_id, amount, currency FROM pricing_product_prices \
         WHERE tenant_id = $1 AND variant_id = ANY($2)",
    )
    .bind(tenant_id.0)
    .bind(&ids)
    .fetch_all(&mut *connection)
    .await?;
    rows.iter()
        .map(|row| {
            let currency = match row.try_get::<String, _>("currency")?.as_str() {
                "BRL" => super::Currency::Brl,
                _ => return Err(sqlx::Error::Protocol("unknown price currency".to_owned())),
            };
            Ok((
                VariantId(row.try_get("variant_id")?),
                (row.try_get("amount")?, currency),
            ))
        })
        .collect()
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
