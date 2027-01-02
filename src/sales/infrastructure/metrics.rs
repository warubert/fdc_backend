//! Indicadores de vendas lidos dos pedidos (ADR-035), num único retrato do banco. Venda é o
//! pedido confirmado; o dia é o da criação no fuso da loja.

use super::PgOrderReader;
use crate::{
    identity::TenantId,
    sales::{
        admin::SalesMetricsReader,
        checkout::OrderStorageError,
        metrics::{DailySales, MetricsData, Period, ProductSales, SaleCosts, SalesTotals},
        order::OrderStatus,
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use sqlx::{Row, postgres::PgRow};
use std::collections::HashMap;

fn storage(_: sqlx::Error) -> OrderStorageError {
    OrderStorageError
}

/// Pedidos da loja criados no período: `$1` loja, `$2` e `$3` datas, `$4` fuso.
const IN_PERIOD: &str = "o.tenant_id = $1 \
     AND o.created_at >= ($2::date)::timestamp AT TIME ZONE $4 \
     AND o.created_at < ($3::date + 1)::timestamp AT TIME ZONE $4";

/// Somas do custo copiado nos itens (`i`); item sem custo só entra na contagem (ADR-042).
const ITEM_COSTS: &str = "COALESCE(SUM(i.quantity) FILTER (WHERE i.unit_cost IS NOT NULL), 0)::bigint \
         AS units_with_cost, \
     COALESCE(SUM(i.quantity) FILTER (WHERE i.unit_cost IS NULL), 0)::bigint \
         AS units_without_cost, \
     COALESCE(SUM(i.line_total) FILTER (WHERE i.unit_cost IS NOT NULL), 0.00) \
         AS revenue_with_cost, \
     COALESCE(SUM(i.unit_cost * i.quantity), 0.00) AS cost";

fn item_costs(row: &PgRow) -> SaleCosts {
    SaleCosts {
        units_with_cost: row.get("units_with_cost"),
        units_without_cost: row.get("units_without_cost"),
        revenue_with_cost: row.get("revenue_with_cost"),
        cost: row.get("cost"),
    }
}

#[async_trait]
impl SalesMetricsReader for PgOrderReader {
    async fn read(
        &self,
        tenant_id: TenantId,
        period: &Period,
        timezone: &str,
        top: u32,
        now_unix: i64,
    ) -> Result<MetricsData, OrderStorageError> {
        let from = period.from().to_string();
        let to = period.to().to_string();
        let mut transaction = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(storage)?;
        // Só fragmentos constantes são interpolados nas consultas abaixo.
        let totals = format!(
            "SELECT count(*) AS orders, COALESCE(SUM(o.total), 0.00) AS total, \
             COALESCE(SUM(o.subtotal), 0.00) AS subtotal, \
             COALESCE(SUM(o.discount), 0.00) AS discount, \
             COALESCE(SUM(o.delivery_fee), 0.00) AS delivery_fee \
             FROM sales_orders o WHERE {IN_PERIOD} AND o.status = 'confirmed'"
        );
        let row = sqlx::query(sqlx::AssertSqlSafe(totals))
            .bind(tenant_id.0)
            .bind(&from)
            .bind(&to)
            .bind(timezone)
            .fetch_one(&mut *transaction)
            .await
            .map_err(storage)?;
        let sales = SalesTotals {
            orders: row.get("orders"),
            total: row.get("total"),
            subtotal: row.get("subtotal"),
            discount: row.get("discount"),
            delivery_fee: row.get("delivery_fee"),
        };

        let by_status = format!(
            "SELECT CASE WHEN o.status = 'awaiting_payment' \
             AND o.expires_at <= to_timestamp($5) THEN 'expired' ELSE o.status END AS status, \
             count(*) AS orders, SUM(o.total) AS total \
             FROM sales_orders o WHERE {IN_PERIOD} GROUP BY 1"
        );
        let by_status = sqlx::query(sqlx::AssertSqlSafe(by_status))
            .bind(tenant_id.0)
            .bind(&from)
            .bind(&to)
            .bind(timezone)
            .bind(now_unix)
            .fetch_all(&mut *transaction)
            .await
            .map_err(storage)?
            .iter()
            .map(|row| {
                Ok((
                    OrderStatus::from_key(&row.get::<String, _>("status"))
                        .ok_or(OrderStorageError)?,
                    row.get("orders"),
                    row.get("total"),
                ))
            })
            .collect::<Result<Vec<(OrderStatus, i64, Decimal)>, OrderStorageError>>()?;

        // Nulo no dia é a linha do período inteiro; dia sem venda não aparece.
        let costs = format!(
            "SELECT to_char((o.created_at AT TIME ZONE $4)::date, 'YYYY-MM-DD') AS date, \
             {ITEM_COSTS} \
             FROM sales_orders o JOIN sales_order_items i \
               ON i.tenant_id = o.tenant_id AND i.order_id = o.id \
             WHERE {IN_PERIOD} AND o.status = 'confirmed' GROUP BY GROUPING SETS ((1), ())"
        );
        let mut costs: HashMap<Option<String>, SaleCosts> = sqlx::query(sqlx::AssertSqlSafe(costs))
            .bind(tenant_id.0)
            .bind(&from)
            .bind(&to)
            .bind(timezone)
            .fetch_all(&mut *transaction)
            .await
            .map_err(storage)?
            .iter()
            .map(|row| (row.get("date"), item_costs(row)))
            .collect();
        let period_costs = costs.remove(&None).unwrap_or_default();

        let daily = format!(
            "SELECT to_char(d.day, 'YYYY-MM-DD') AS date, count(o.id) AS orders, \
             COALESCE(SUM(o.total), 0.00) AS total \
             FROM generate_series($2::date::timestamp, $3::date::timestamp, \
                  INTERVAL '1 day') AS d (day) \
             LEFT JOIN sales_orders o ON {IN_PERIOD} AND o.status = 'confirmed' \
                  AND (o.created_at AT TIME ZONE $4)::date = d.day::date \
             GROUP BY d.day ORDER BY d.day"
        );
        let daily = sqlx::query(sqlx::AssertSqlSafe(daily))
            .bind(tenant_id.0)
            .bind(&from)
            .bind(&to)
            .bind(timezone)
            .fetch_all(&mut *transaction)
            .await
            .map_err(storage)?
            .iter()
            .map(|row| {
                let date: String = row.get("date");
                let day_costs = costs.remove(&Some(date.clone())).unwrap_or_default();
                DailySales {
                    date,
                    orders: row.get("orders"),
                    total: row.get("total"),
                    costs: Some(day_costs),
                }
            })
            .collect();

        // Produto apagado não tem referência e é agrupado pelo nome copiado no pedido.
        let ranking = format!(
            "SELECT i.product_id, \
             (array_agg(i.product_name ORDER BY o.created_at DESC, o.id DESC))[1] AS name, \
             SUM(i.quantity)::bigint AS units, SUM(i.line_total) AS revenue, {ITEM_COSTS} \
             FROM sales_orders o JOIN sales_order_items i \
               ON i.tenant_id = o.tenant_id AND i.order_id = o.id \
             WHERE {IN_PERIOD} AND o.status = 'confirmed' \
             GROUP BY i.product_id, CASE WHEN i.product_id IS NULL THEN i.product_name END \
             ORDER BY units DESC, revenue DESC, name, i.product_id LIMIT $5"
        );
        let top_products = sqlx::query(sqlx::AssertSqlSafe(ranking))
            .bind(tenant_id.0)
            .bind(&from)
            .bind(&to)
            .bind(timezone)
            .bind(i64::from(top))
            .fetch_all(&mut *transaction)
            .await
            .map_err(storage)?
            .iter()
            .map(|row| ProductSales {
                product_id: row.get("product_id"),
                product_name: row.get("name"),
                units: row.get("units"),
                revenue: row.get("revenue"),
                costs: Some(item_costs(row)),
            })
            .collect();
        transaction.commit().await.map_err(storage)?;
        Ok(MetricsData {
            sales,
            costs: Some(period_costs),
            by_status,
            daily,
            top_products,
        })
    }
}
