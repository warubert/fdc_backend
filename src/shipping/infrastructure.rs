//! PostgreSQL do Shipping (ADR-033): só tabelas `shipping_*`. Os outros contextos são
//! alcançados pelos seus casos de uso.

pub mod carrier;
pub mod shipments;
pub mod superfrete;

use super::{
    LocalDate, PostalCode, QuoteComputation, QuoteOption, QuotedRegion, ShippingMethodRule,
    ShippingRegionRule, ShippingRules,
    application::{
        CartQuoteBasis, CartQuoteItem, CartQuoteSource, ConsumerPostalCodeReader, Revalidation,
        RulesChange, ShippingApplicationError, ShippingQuote, ShippingQuoteRepository,
        ShippingQuoteService, ShippingRulesRepository, ShippingSettings, ShippingStorageError,
    },
};
use crate::{
    consumers::application::{ConsumerAccountService, ConsumerApplicationError},
    customers::CustomerAddressId,
    identity::{TenantId, UserId, infrastructure::record_audit_event_on_connection},
    sales::{
        application::{CartCredential, CartError, CartService},
        checkout::{CheckoutShipping, ConfirmedDelivery, DeliveryError, DeliveryRequest},
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use uuid::Uuid;

#[derive(Clone)]
pub struct PgShippingRepository {
    pool: PgPool,
}

impl PgShippingRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn storage(error: sqlx::Error) -> ShippingStorageError {
    tracing::error!(error = %error, "shipping database operation failed");
    ShippingStorageError
}

/// Configuração, regiões e modalidades numa única instrução, para a leitura nunca ver metade
/// de uma substituição. `$region_filter` restringe as regiões.
macro_rules! rules_query {
    ($region_filter:literal) => {
        concat!(
            "SELECT s.version, s.preparation_days, \
             extract(epoch FROM s.updated_at)::bigint AS updated_at, s.updated_by_user_id, \
             r.id AS region_id, r.name AS region_name, r.postal_code_start, r.postal_code_end, \
             m.name AS method_name, m.fee, m.free_shipping_min_subtotal, m.transit_min_days, \
             m.transit_max_days \
             FROM shipping_settings s \
             LEFT JOIN shipping_regions r ON r.tenant_id = s.tenant_id",
            $region_filter,
            " LEFT JOIN shipping_methods m ON m.tenant_id = r.tenant_id AND m.region_id = r.id \
             WHERE s.tenant_id = $1 ORDER BY r.position, m.position"
        )
    };
}

const ALL_RULES: &str = rules_query!("");
/// Usa o índice `(tenant_id, postal_code_start, postal_code_end)`.
const RULES_FOR_POSTAL_CODE: &str =
    rules_query!(" AND r.postal_code_start <= $2 AND r.postal_code_end >= $2");

async fn load_settings(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    destination: Option<&PostalCode>,
) -> Result<ShippingSettings, ShippingStorageError> {
    let query = match destination {
        Some(destination) => sqlx::query(RULES_FOR_POSTAL_CODE)
            .bind(tenant_id.0)
            .bind(destination.as_str()),
        None => sqlx::query(ALL_RULES).bind(tenant_id.0),
    };
    let rows = query.fetch_all(connection).await.map_err(storage)?;
    let Some(first) = rows.first() else {
        return Ok(ShippingSettings::default());
    };
    let mut settings = ShippingSettings {
        version: first.try_get("version").map_err(storage)?,
        rules: ShippingRules {
            preparation_days: days(first, "preparation_days")?,
            regions: Vec::new(),
        },
        updated_at: Some(first.try_get("updated_at").map_err(storage)?),
        updated_by: Some(UserId(
            first.try_get("updated_by_user_id").map_err(storage)?,
        )),
    };
    let mut last_region: Option<Uuid> = None;
    for row in &rows {
        let Some(region_id) = row
            .try_get::<Option<Uuid>, _>("region_id")
            .map_err(storage)?
        else {
            continue;
        };
        if last_region != Some(region_id) {
            last_region = Some(region_id);
            settings.rules.regions.push(ShippingRegionRule {
                name: row.try_get("region_name").map_err(storage)?,
                postal_code_start: postal_code(row, "postal_code_start")?,
                postal_code_end: postal_code(row, "postal_code_end")?,
                methods: Vec::new(),
            });
        }
        let name: Option<String> = row.try_get("method_name").map_err(storage)?;
        if let (Some(name), Some(region)) = (name, settings.rules.regions.last_mut()) {
            region.methods.push(ShippingMethodRule {
                name,
                fee: row.try_get("fee").map_err(storage)?,
                free_shipping_min_subtotal: row
                    .try_get("free_shipping_min_subtotal")
                    .map_err(storage)?,
                transit_min_days: days(row, "transit_min_days")?,
                transit_max_days: days(row, "transit_max_days")?,
            });
        }
    }
    Ok(settings)
}

fn days(row: &PgRow, column: &str) -> Result<u16, ShippingStorageError> {
    let value: i16 = row.try_get(column).map_err(storage)?;
    u16::try_from(value).map_err(|_| ShippingStorageError)
}

fn small(value: u16) -> Result<i16, ShippingStorageError> {
    i16::try_from(value).map_err(|_| ShippingStorageError)
}

fn postal_code(row: &PgRow, column: &str) -> Result<PostalCode, ShippingStorageError> {
    let value: String = row.try_get(column).map_err(storage)?;
    PostalCode::parse(&value).map_err(|_| ShippingStorageError)
}

/// Insere regiões e modalidades em duas instruções, seja qual for a quantidade.
async fn insert_regions(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    regions: &[ShippingRegionRule],
) -> Result<(), ShippingStorageError> {
    let ids: Vec<Uuid> = regions.iter().map(|_| Uuid::new_v4()).collect();
    let mut positions = Vec::with_capacity(regions.len());
    for position in 0..regions.len() {
        positions.push(i16::try_from(position).map_err(|_| ShippingStorageError)?);
    }
    let names: Vec<String> = regions.iter().map(|region| region.name.clone()).collect();
    let starts: Vec<String> = regions
        .iter()
        .map(|region| region.postal_code_start.as_str().to_owned())
        .collect();
    let ends: Vec<String> = regions
        .iter()
        .map(|region| region.postal_code_end.as_str().to_owned())
        .collect();
    sqlx::query(
        "INSERT INTO shipping_regions \
         (tenant_id, id, position, name, postal_code_start, postal_code_end) \
         SELECT $1, region.* FROM UNNEST($2::uuid[], $3::smallint[], $4::text[], $5::text[], \
          $6::text[]) AS region",
    )
    .bind(tenant_id.0)
    .bind(&ids)
    .bind(&positions)
    .bind(&names)
    .bind(&starts)
    .bind(&ends)
    .execute(&mut *connection)
    .await
    .map_err(storage)?;

    let mut region_ids = Vec::new();
    let mut method_positions = Vec::new();
    let mut method_names = Vec::new();
    let mut fees: Vec<Decimal> = Vec::new();
    let mut minimums: Vec<Option<Decimal>> = Vec::new();
    let mut transit_min = Vec::new();
    let mut transit_max = Vec::new();
    for (region, id) in regions.iter().zip(&ids) {
        for (index, method) in region.methods.iter().enumerate() {
            region_ids.push(*id);
            method_positions.push(i16::try_from(index + 1).map_err(|_| ShippingStorageError)?);
            method_names.push(method.name.clone());
            fees.push(method.fee);
            minimums.push(method.free_shipping_min_subtotal);
            transit_min.push(small(method.transit_min_days)?);
            transit_max.push(small(method.transit_max_days)?);
        }
    }
    sqlx::query(
        "INSERT INTO shipping_methods (tenant_id, region_id, position, name, fee, \
          free_shipping_min_subtotal, transit_min_days, transit_max_days) \
         SELECT $1, method.* FROM UNNEST($2::uuid[], $3::smallint[], $4::text[], $5::numeric[], \
          $6::numeric[], $7::smallint[], $8::smallint[]) AS method",
    )
    .bind(tenant_id.0)
    .bind(&region_ids)
    .bind(&method_positions)
    .bind(&method_names)
    .bind(&fees)
    .bind(&minimums)
    .bind(&transit_min)
    .bind(&transit_max)
    .execute(&mut *connection)
    .await
    .map_err(storage)?;
    Ok(())
}

#[async_trait]
impl ShippingRulesRepository for PgShippingRepository {
    async fn current(&self, tenant_id: TenantId) -> Result<ShippingSettings, ShippingStorageError> {
        let mut connection = self.pool.acquire().await.map_err(storage)?;
        load_settings(&mut connection, tenant_id, None).await
    }

    async fn applicable(
        &self,
        tenant_id: TenantId,
        postal_code: &PostalCode,
    ) -> Result<ShippingSettings, ShippingStorageError> {
        let mut connection = self.pool.acquire().await.map_err(storage)?;
        load_settings(&mut connection, tenant_id, Some(postal_code)).await
    }

    async fn replace(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        now_unix: i64,
        change: RulesChange,
    ) -> Result<ShippingSettings, ShippingStorageError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        // Na primeira gravação a linha é criada aqui; um concorrente espera nesta instrução.
        // Sem mudança, o rollback a descarta.
        let created = sqlx::query(
            "INSERT INTO shipping_settings \
             (tenant_id, version, preparation_days, updated_at, updated_by_user_id) \
             VALUES ($1, 1, 0, TIMESTAMPTZ 'epoch' + $2::bigint * INTERVAL '1 second', $3) \
             ON CONFLICT (tenant_id) DO NOTHING",
        )
        .bind(tenant_id.0)
        .bind(now_unix)
        .bind(actor.0)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?
        .rows_affected()
            == 1;
        let current = if created {
            ShippingSettings::default()
        } else {
            sqlx::query("SELECT 1 FROM shipping_settings WHERE tenant_id = $1 FOR UPDATE")
                .bind(tenant_id.0)
                .fetch_one(&mut *transaction)
                .await
                .map_err(storage)?;
            load_settings(&mut transaction, tenant_id, None).await?
        };
        let Some(rules) = change(&current) else {
            transaction.rollback().await.map_err(storage)?;
            return Ok(current);
        };
        let version = current.version + 1;
        sqlx::query("DELETE FROM shipping_regions WHERE tenant_id = $1")
            .bind(tenant_id.0)
            .execute(&mut *transaction)
            .await
            .map_err(storage)?;
        sqlx::query(
            "UPDATE shipping_settings SET version = $2, preparation_days = $3, \
              updated_at = TIMESTAMPTZ 'epoch' + $4::bigint * INTERVAL '1 second', \
              updated_by_user_id = $5 WHERE tenant_id = $1",
        )
        .bind(tenant_id.0)
        .bind(version)
        .bind(small(rules.preparation_days)?)
        .bind(now_unix)
        .bind(actor.0)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;
        insert_regions(&mut transaction, tenant_id, &rules.regions).await?;
        record_audit_event_on_connection(
            &mut transaction,
            tenant_id,
            actor,
            "shipping.settings.updated",
            "shipping_settings",
            tenant_id.0,
        )
        .await
        .map_err(storage)?;
        transaction.commit().await.map_err(storage)?;
        Ok(ShippingSettings {
            version,
            rules,
            updated_at: Some(now_unix),
            updated_by: Some(actor),
        })
    }
}

const QUOTE: &str = "SELECT q.postal_code, q.region_name, q.region_postal_code_start, \
     q.region_postal_code_end, q.preparation_days, q.rules_version, q.timezone, \
     q.utc_offset_minutes, q.subtotal_after_discount, q.cart_fingerprint, \
     extract(epoch FROM q.issued_at)::bigint AS issued_at, \
     extract(epoch FROM q.expires_at)::bigint AS expires_at, \
     o.code, o.name, o.configured_fee, o.free_shipping_min_subtotal, o.fee, \
     o.free_shipping_applied, o.transit_min_days, o.transit_max_days, o.min_days, o.max_days, \
     (o.earliest_date - DATE '1970-01-01') AS earliest_day, \
     (o.latest_date - DATE '1970-01-01') AS latest_day \
     FROM shipping_quotes q \
     JOIN shipping_quote_options o ON o.tenant_id = q.tenant_id AND o.quote_id = q.id \
     WHERE q.tenant_id = $1 AND q.cart_id = $2 AND q.id = $3 ORDER BY o.code";

fn column<'r, T>(row: &'r PgRow, name: &str) -> Result<T, ShippingStorageError>
where
    T: sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres>,
{
    row.try_get(name).map_err(storage)
}

fn parse_option(row: &PgRow) -> Result<QuoteOption, ShippingStorageError> {
    let code: i16 = column(row, "code")?;
    let earliest: i32 = column(row, "earliest_day")?;
    let latest: i32 = column(row, "latest_day")?;
    Ok(QuoteOption {
        code: u8::try_from(code).map_err(|_| ShippingStorageError)?,
        name: column(row, "name")?,
        configured_fee: column(row, "configured_fee")?,
        free_shipping_min_subtotal: column(row, "free_shipping_min_subtotal")?,
        fee: column(row, "fee")?,
        free_shipping_applied: column(row, "free_shipping_applied")?,
        transit_min_days: days(row, "transit_min_days")?,
        transit_max_days: days(row, "transit_max_days")?,
        min_days: days(row, "min_days")?,
        max_days: days(row, "max_days")?,
        earliest_date: LocalDate(earliest.into()),
        latest_date: LocalDate(latest.into()),
    })
}

/// O banco garante as três colunas ou nenhuma.
fn quoted_region(row: &PgRow) -> Result<Option<QuotedRegion>, ShippingStorageError> {
    let Some(name) = column::<Option<String>>(row, "region_name")? else {
        return Ok(None);
    };
    Ok(Some(QuotedRegion {
        name,
        postal_code_start: postal_code(row, "region_postal_code_start")?,
        postal_code_end: postal_code(row, "region_postal_code_end")?,
    }))
}

fn quote_items(items: &[(Uuid, u32)]) -> Vec<CartQuoteItem> {
    items
        .iter()
        .map(|(variant_id, quantity)| CartQuoteItem {
            variant_id: *variant_id,
            quantity: *quantity,
        })
        .collect()
}

fn epoch_day(date: LocalDate) -> Result<i32, ShippingStorageError> {
    i32::try_from(date.0).map_err(|_| ShippingStorageError)
}

/// Apaga um lote de cotações da loja vencidas há mais de sete dias, carência que cobre a
/// revalidação do checkout; a falha só é registrada (ADR-036).
async fn purge_expired_quotes(pool: &PgPool, tenant_id: TenantId) {
    let purged = sqlx::query(
        "WITH expired AS MATERIALIZED ( \
             SELECT id FROM shipping_quotes \
             WHERE tenant_id = $1 AND expires_at < now() - interval '7 days' \
             ORDER BY expires_at LIMIT 20 FOR UPDATE SKIP LOCKED \
         ) \
         DELETE FROM shipping_quotes AS quotes USING expired \
         WHERE quotes.tenant_id = $1 AND quotes.id = expired.id",
    )
    .bind(tenant_id.0)
    .execute(pool)
    .await;
    if purged.is_err() {
        tracing::warn!("expired shipping quote cleanup failed");
    }
}

#[async_trait]
impl ShippingQuoteRepository for PgShippingRepository {
    async fn insert(&self, quote: &ShippingQuote) -> Result<(), ShippingStorageError> {
        let snapshot = &quote.computation;
        let region = snapshot.region.as_ref();
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        sqlx::query(
            "INSERT INTO shipping_quotes (id, tenant_id, cart_id, postal_code, region_name, \
              region_postal_code_start, region_postal_code_end, preparation_days, \
              rules_version, timezone, utc_offset_minutes, subtotal_after_discount, \
              cart_fingerprint, issued_at, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, \
              TIMESTAMPTZ 'epoch' + $14::bigint * INTERVAL '1 second', \
              TIMESTAMPTZ 'epoch' + $15::bigint * INTERVAL '1 second')",
        )
        .bind(quote.id)
        .bind(quote.tenant_id.0)
        .bind(quote.cart_id)
        .bind(snapshot.postal_code.as_str())
        .bind(region.map(|region| region.name.as_str()))
        .bind(region.map(|region| region.postal_code_start.as_str()))
        .bind(region.map(|region| region.postal_code_end.as_str()))
        .bind(small(snapshot.preparation_days)?)
        .bind(snapshot.rules_version)
        .bind(&snapshot.timezone)
        .bind(snapshot.utc_offset_minutes)
        .bind(snapshot.subtotal_after_discount)
        .bind(&quote.cart_fingerprint)
        .bind(snapshot.issued_at)
        .bind(snapshot.expires_at)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;
        for option in &snapshot.options {
            sqlx::query(
                "INSERT INTO shipping_quote_options (tenant_id, quote_id, code, name, \
                  configured_fee, free_shipping_min_subtotal, fee, free_shipping_applied, \
                  transit_min_days, transit_max_days, min_days, max_days, earliest_date, \
                  latest_date) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, \
                  DATE '1970-01-01' + $13::int, DATE '1970-01-01' + $14::int)",
            )
            .bind(quote.tenant_id.0)
            .bind(quote.id)
            .bind(i16::from(option.code))
            .bind(&option.name)
            .bind(option.configured_fee)
            .bind(option.free_shipping_min_subtotal)
            .bind(option.fee)
            .bind(option.free_shipping_applied)
            .bind(small(option.transit_min_days)?)
            .bind(small(option.transit_max_days)?)
            .bind(small(option.min_days)?)
            .bind(small(option.max_days)?)
            .bind(epoch_day(option.earliest_date)?)
            .bind(epoch_day(option.latest_date)?)
            .execute(&mut *transaction)
            .await
            .map_err(storage)?;
        }
        transaction.commit().await.map_err(storage)?;
        purge_expired_quotes(&self.pool, quote.tenant_id).await;
        Ok(())
    }

    async fn find(
        &self,
        tenant_id: TenantId,
        cart_id: Uuid,
        quote_id: Uuid,
    ) -> Result<Option<ShippingQuote>, ShippingStorageError> {
        let rows = sqlx::query(QUOTE)
            .bind(tenant_id.0)
            .bind(cart_id)
            .bind(quote_id)
            .fetch_all(&self.pool)
            .await
            .map_err(storage)?;
        let Some(first) = rows.first() else {
            return Ok(None);
        };
        Ok(Some(ShippingQuote {
            id: quote_id,
            tenant_id,
            cart_id,
            cart_fingerprint: column(first, "cart_fingerprint")?,
            computation: QuoteComputation {
                postal_code: postal_code(first, "postal_code")?,
                region: quoted_region(first)?,
                preparation_days: days(first, "preparation_days")?,
                rules_version: column(first, "rules_version")?,
                timezone: column(first, "timezone")?,
                utc_offset_minutes: column(first, "utc_offset_minutes")?,
                subtotal_after_discount: column(first, "subtotal_after_discount")?,
                options: rows.iter().map(parse_option).collect::<Result<_, _>>()?,
                issued_at: column(first, "issued_at")?,
                expires_at: column(first, "expires_at")?,
            },
        }))
    }
}

/// A cotação revalidada para o checkout: só passa sem mudança de tarifa nem de janela.
#[derive(Clone)]
pub struct ShippingCheckoutAdapter {
    quotes: ShippingQuoteService,
}

impl ShippingCheckoutAdapter {
    pub fn new(quotes: ShippingQuoteService) -> Self {
        Self { quotes }
    }
}

fn confirmed(quote: &ShippingQuote, option: &QuoteOption) -> ConfirmedDelivery {
    ConfirmedDelivery {
        quote_id: quote.id,
        method_name: option.name.clone(),
        fee: option.fee,
        earliest_date: option.earliest_date.to_string(),
        latest_date: option.latest_date.to_string(),
    }
}

#[async_trait]
impl CheckoutShipping for ShippingCheckoutAdapter {
    async fn confirm(&self, request: &DeliveryRequest) -> Result<ConfirmedDelivery, DeliveryError> {
        let basis = CartQuoteBasis {
            tenant_id: request.tenant_id,
            cart_id: request.cart_id,
            fingerprint: request.cart_fingerprint.clone(),
            subtotal_after_discount: request.subtotal_after_discount,
            has_purchasable_line: request.has_purchasable_line,
            items: quote_items(&request.items),
        };
        let revalidation = self
            .quotes
            .revalidate(
                request.tenant_id,
                &basis,
                &request.postal_code,
                request.quote_id,
                &request.method_code,
            )
            .await
            .map_err(|_| DeliveryError::Storage)?;
        match revalidation {
            Revalidation::Current { quote, option } => Ok(confirmed(&quote, &option)),
            Revalidation::Requoted { option: None, .. }
            | Revalidation::MethodUnavailable { .. } => Err(DeliveryError::MethodUnavailable),
            Revalidation::Requoted {
                quote,
                option: Some(option),
                fee_changed: false,
                window_changed: false,
                ..
            } => Ok(confirmed(&quote, &option)),
            Revalidation::Requoted { .. } => Err(DeliveryError::QuoteChanged),
            Revalidation::NotFound => Err(DeliveryError::NotFound),
            Revalidation::NotAvailable => Err(DeliveryError::NotAvailable),
            Revalidation::NotQuotable => Err(DeliveryError::NotQuotable),
        }
    }
}

/// O carrinho recalculado pelo caso de uso do Sales, dono dele.
#[derive(Clone)]
pub struct SalesCartQuoteSource {
    carts: CartService,
}

impl SalesCartQuoteSource {
    pub fn new(carts: CartService) -> Self {
        Self { carts }
    }
}

#[async_trait]
impl CartQuoteSource for SalesCartQuoteSource {
    async fn quote_basis(
        &self,
        store_slug: &str,
        credential: &CartCredential,
    ) -> Result<CartQuoteBasis, ShippingApplicationError> {
        let basis = self
            .carts
            .quote_basis(store_slug, credential)
            .await
            .map_err(|error| match error {
                CartError::Validation => ShippingApplicationError::Validation,
                CartError::Unauthenticated => ShippingApplicationError::Unauthenticated,
                CartError::NotFound => ShippingApplicationError::NotFound,
                CartError::Storage => ShippingApplicationError::Storage,
                // Erros de comandos de escrita não saem de uma leitura.
                CartError::ItemNotPurchasable
                | CartError::LineLimit
                | CartError::CouponNotApplicable
                | CartError::Internal => ShippingApplicationError::Internal,
            })?;
        Ok(CartQuoteBasis {
            tenant_id: basis.tenant_id,
            cart_id: basis.cart_id,
            fingerprint: basis.fingerprint,
            subtotal_after_discount: basis.subtotal_after_discount,
            has_purchasable_line: basis.has_purchasable_line,
            items: quote_items(&basis.items),
        })
    }
}

/// CEP do endereço do próprio consumidor, pelos casos de uso do Consumers.
#[derive(Clone)]
pub struct ConsumerPostalCodeAdapter {
    consumers: ConsumerAccountService,
}

impl ConsumerPostalCodeAdapter {
    pub fn new(consumers: ConsumerAccountService) -> Self {
        Self { consumers }
    }
}

#[async_trait]
impl ConsumerPostalCodeReader for ConsumerPostalCodeAdapter {
    async fn postal_code(
        &self,
        store_slug: &str,
        bearer: &str,
        address_id: Uuid,
    ) -> Result<String, ShippingApplicationError> {
        let map = |error| match error {
            ConsumerApplicationError::Unauthenticated => ShippingApplicationError::Unauthenticated,
            ConsumerApplicationError::NotFound => ShippingApplicationError::NotFound,
            ConsumerApplicationError::Storage | ConsumerApplicationError::Unavailable => {
                ShippingApplicationError::Storage
            }
            ConsumerApplicationError::Validation
            | ConsumerApplicationError::InvalidCredentials
            | ConsumerApplicationError::EmailAlreadyRegistered
            | ConsumerApplicationError::AddressLimitReached
            | ConsumerApplicationError::Internal => ShippingApplicationError::Internal,
        };
        let principal = self
            .consumers
            .authenticate(store_slug, Some(bearer))
            .await
            .map_err(map)?;
        self.consumers
            .address(&principal, CustomerAddressId(address_id))
            .await
            .map(|address| address.postal_code)
            .map_err(map)
    }
}
