//! Custo unitário atual das variantes para o Sales copiar no pedido (ADR-042).

use super::{
    VariantId,
    application::{CatalogRepositoryError, CatalogService},
};
use crate::{
    identity::TenantId,
    sales::checkout::{ItemCostReader, OrderStorageError},
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::collections::HashMap;
use uuid::Uuid;

#[async_trait]
impl ItemCostReader for CatalogService {
    async fn unit_costs(
        &self,
        tenant_id: TenantId,
        variant_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Decimal>, OrderStorageError> {
        let mut costs = HashMap::with_capacity(variant_ids.len());
        for variant_id in variant_ids {
            match self.total_cost(tenant_id, VariantId(*variant_id)).await {
                // Custo nunca preenchido soma zero: a peça não tem custo cadastrado.
                Ok(Some(cost)) if !cost.is_zero() => {
                    costs.insert(*variant_id, cost);
                }
                Ok(_) | Err(CatalogRepositoryError::NotFound) => {}
                Err(_) => return Err(OrderStorageError),
            }
        }
        Ok(costs)
    }
}
