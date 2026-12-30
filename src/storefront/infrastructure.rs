use super::{
    CollectionDetails, CollectionStatus, CollectionSummary, DomainStatus, Homepage,
    HomepageSection, Hostname, Publication, SectionContent, SectionInput, SectionKind,
    StoreCollection, StoreDomain, StorefrontSettings,
    application::{
        CollectionChange, CollectionGuard, HomepageChange, HomepageReferences, Mutation,
        ProductCandidate, ProductPublicationPage, ProductPublicationState, ProductPublicationView,
        PublicCatalogReader, PublicStorefrontReader, PublishedCollection, PublishedComposition,
        SettingsChange, StorefrontRepository, StorefrontRepositoryError,
    },
    ensure_domain_capacity, publish_decision, unpublish_decision,
};
use crate::{
    catalog::{
        ProductStatus,
        application::{PublicCandidate, PublicCandidateFilter, PublicCategory, PublicDetail},
        infrastructure::{
            active_product_id_by_slug_on_connection, product_exists_on_connection,
            product_status_on_connection, public_categories_on_connection,
            public_product_candidates_on_connection, public_product_detail_on_connection,
            public_product_photo_on_connection, public_variant_photo_on_connection,
            public_variants_on_connection, publication_product_summaries_on_connection,
            variant_photo_product_id_on_connection,
        },
    },
    content::infrastructure::published_banners_on_connection,
    identity::{
        TenantId, UserId,
        infrastructure::{
            record_audit_event_on_connection, tenant_id_by_slug_on_connection,
            tenant_slug_on_connection,
        },
    },
    media::StoredPhoto,
    sales::application::{
        LineOption, PurchasableVariant, PurchasableVariantReader, SalesStorageError,
    },
    sales::{admin::StoreCalendar, checkout::OrderStorageError},
    shipping::application::{ShippingStorageError, StoreTimezoneReader},
};
use async_trait::async_trait;
use sqlx::{AssertSqlSafe, PgConnection, PgPool, Row, postgres::PgRow};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Clone)]
pub struct PgStorefrontRepository {
    pool: PgPool,
}

impl PgStorefrontRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn storage(_: sqlx::Error) -> StorefrontRepositoryError {
    StorefrontRepositoryError::Storage
}

fn on_unique_violation(
    error: sqlx::Error,
    conflict: StorefrontRepositoryError,
) -> StorefrontRepositoryError {
    if error
        .as_database_error()
        .is_some_and(|database_error| database_error.is_unique_violation())
    {
        conflict
    } else {
        StorefrontRepositoryError::Storage
    }
}

async fn audit(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    actor: UserId,
    mutation: Mutation,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<(), StorefrontRepositoryError> {
    if let Mutation::Audited(action) = mutation {
        record_audit_event_on_connection(
            connection,
            tenant_id,
            actor,
            action,
            entity_type,
            entity_id,
        )
        .await
        .map_err(storage)?;
    }
    Ok(())
}

/// Serializa, até o fim da transação, operações da loja que não têm uma linha para bloquear.
async fn lock_tenant_scope(
    connection: &mut PgConnection,
    scope: &str,
    tenant_id: TenantId,
) -> Result<(), StorefrontRepositoryError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("{scope}:{}", tenant_id.0))
        .execute(&mut *connection)
        .await
        .map_err(storage)?;
    Ok(())
}

async fn require_products(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    product_ids: &[Uuid],
) -> Result<(), StorefrontRepositoryError> {
    for product_id in product_ids {
        if !product_exists_on_connection(connection, tenant_id, *product_id)
            .await
            .map_err(storage)?
        {
            return Err(StorefrontRepositoryError::NotFound);
        }
    }
    Ok(())
}

async fn require_product_status(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    product_id: Uuid,
) -> Result<ProductStatus, StorefrontRepositoryError> {
    product_status_on_connection(connection, tenant_id, product_id)
        .await
        .map_err(storage)?
        .ok_or(StorefrontRepositoryError::NotFound)
}

async fn product_published_at(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    product_id: Uuid,
) -> Result<Option<i64>, StorefrontRepositoryError> {
    sqlx::query_scalar(
        "SELECT extract(epoch FROM published_at)::bigint FROM storefront_product_publications \
         WHERE tenant_id = $1 AND product_id = $2",
    )
    .bind(tenant_id.0)
    .bind(product_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(storage)
}

const PUBLICATION_COLUMNS: &str = "status, \
     extract(epoch FROM published_at)::bigint AS published_at, published_by_user_id, \
     extract(epoch FROM unpublished_at)::bigint AS unpublished_at, unpublished_by_user_id";

fn parse_publication(row: &PgRow) -> Result<Publication, StorefrontRepositoryError> {
    Ok(Publication {
        status: CollectionStatus::from_key(row.get::<&str, _>("status"))
            .ok_or(StorefrontRepositoryError::Storage)?,
        published_at: row.get("published_at"),
        published_by: row.get("published_by_user_id"),
        unpublished_at: row.get("unpublished_at"),
        unpublished_by: row.get("unpublished_by_user_id"),
    })
}

fn parse_details(row: &PgRow) -> Result<CollectionDetails, StorefrontRepositoryError> {
    CollectionDetails::new(
        row.get::<&str, _>("name"),
        row.get::<&str, _>("slug"),
        row.get("description"),
    )
    .map_err(|_| StorefrontRepositoryError::Storage)
}

async fn load_collection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    collection_id: Uuid,
) -> Result<StoreCollection, StorefrontRepositoryError> {
    let row = sqlx::query(AssertSqlSafe(format!(
        "SELECT c.id, c.name, c.slug, c.description, {PUBLICATION_COLUMNS}, \
         extract(epoch FROM c.created_at)::bigint AS created_at, \
         extract(epoch FROM c.updated_at)::bigint AS updated_at, \
         ARRAY(SELECT i.product_id FROM storefront_collection_products i \
               WHERE i.tenant_id = c.tenant_id AND i.collection_id = c.id \
               ORDER BY i.position) AS product_ids \
         FROM storefront_collections c WHERE c.tenant_id = $1 AND c.id = $2"
    )))
    .bind(tenant_id.0)
    .bind(collection_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(storage)?
    .ok_or(StorefrontRepositoryError::NotFound)?;
    Ok(StoreCollection::restore(
        row.get("id"),
        parse_details(&row)?,
        parse_publication(&row)?,
        row.get("product_ids"),
        row.get("created_at"),
        row.get("updated_at"),
    ))
}

async fn lock_collection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    collection_id: Uuid,
) -> Result<StoreCollection, StorefrontRepositoryError> {
    sqlx::query("SELECT 1 FROM storefront_collections WHERE tenant_id = $1 AND id = $2 FOR UPDATE")
        .bind(tenant_id.0)
        .bind(collection_id)
        .fetch_optional(&mut *connection)
        .await
        .map_err(storage)?
        .ok_or(StorefrontRepositoryError::NotFound)?;
    load_collection(connection, tenant_id, collection_id).await
}

async fn save_collection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    collection: &StoreCollection,
) -> Result<(), StorefrontRepositoryError> {
    let details = collection.details();
    let publication = collection.publication();
    sqlx::query(
        "INSERT INTO storefront_collections \
         (id, tenant_id, name, slug, description, status, published_at, published_by_user_id, \
          unpublished_at, unpublished_by_user_id, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, \
          TIMESTAMPTZ 'epoch' + $7::bigint * INTERVAL '1 second', $8, \
          TIMESTAMPTZ 'epoch' + $9::bigint * INTERVAL '1 second', $10, \
          TIMESTAMPTZ 'epoch' + $11::bigint * INTERVAL '1 second', \
          TIMESTAMPTZ 'epoch' + $12::bigint * INTERVAL '1 second') \
         ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name, slug = EXCLUDED.slug, \
          description = EXCLUDED.description, status = EXCLUDED.status, \
          published_at = EXCLUDED.published_at, \
          published_by_user_id = EXCLUDED.published_by_user_id, \
          unpublished_at = EXCLUDED.unpublished_at, \
          unpublished_by_user_id = EXCLUDED.unpublished_by_user_id, \
          updated_at = EXCLUDED.updated_at",
    )
    .bind(collection.id())
    .bind(tenant_id.0)
    .bind(details.name())
    .bind(details.slug())
    .bind(details.description())
    .bind(publication.status.key())
    .bind(publication.published_at)
    .bind(publication.published_by)
    .bind(publication.unpublished_at)
    .bind(publication.unpublished_by)
    .bind(collection.created_at())
    .bind(collection.updated_at())
    .execute(&mut *connection)
    .await
    .map_err(|error| on_unique_violation(error, StorefrontRepositoryError::SlugTaken))?;
    sqlx::query(
        "DELETE FROM storefront_collection_products \
         WHERE tenant_id = $1 AND collection_id = $2 AND NOT (product_id = ANY($3))",
    )
    .bind(tenant_id.0)
    .bind(collection.id())
    .bind(collection.product_ids())
    .execute(&mut *connection)
    .await
    .map_err(storage)?;
    sqlx::query(
        "INSERT INTO storefront_collection_products \
         (tenant_id, collection_id, product_id, position) \
         SELECT $1, $2, item.product_id, (item.ordinality - 1)::integer \
         FROM unnest($3::uuid[]) WITH ORDINALITY AS item (product_id, ordinality) \
         ON CONFLICT (collection_id, product_id) DO UPDATE SET position = EXCLUDED.position",
    )
    .bind(tenant_id.0)
    .bind(collection.id())
    .bind(collection.product_ids())
    .execute(&mut *connection)
    .await
    .map_err(storage)?;
    Ok(())
}

async fn load_homepage(
    connection: &mut PgConnection,
    tenant_id: TenantId,
) -> Result<Homepage, StorefrontRepositoryError> {
    let mut homepage = Homepage::default();
    if let Some(row) = sqlx::query(AssertSqlSafe(format!(
        "SELECT {PUBLICATION_COLUMNS} FROM storefront_homepages WHERE tenant_id = $1"
    )))
    .bind(tenant_id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(storage)?
    {
        homepage.publication = parse_publication(&row)?;
    }
    let rows = sqlx::query(
        "SELECT s.id, s.version_kind, s.kind, s.banner_placement, s.collection_id, s.title, \
         s.body, ARRAY(SELECT p.product_id FROM storefront_homepage_section_products p \
                       WHERE p.tenant_id = s.tenant_id AND p.section_id = s.id \
                       ORDER BY p.position) AS product_ids \
         FROM storefront_homepage_sections s WHERE s.tenant_id = $1 ORDER BY s.position",
    )
    .bind(tenant_id.0)
    .fetch_all(&mut *connection)
    .await
    .map_err(storage)?;
    for row in rows {
        let section = parse_section(&row)?;
        if row.get::<&str, _>("version_kind") == "draft" {
            homepage.draft_sections.push(section);
        } else {
            homepage.published_sections.push(section);
        }
    }
    Ok(homepage)
}

fn parse_section(row: &PgRow) -> Result<HomepageSection, StorefrontRepositoryError> {
    let product_ids: Vec<Uuid> = row.get("product_ids");
    let content = SectionContent::new(SectionInput {
        kind: SectionKind::from_key(row.get::<&str, _>("kind"))
            .ok_or(StorefrontRepositoryError::Storage)?,
        banner_placement: row.get("banner_placement"),
        collection_id: row.get("collection_id"),
        product_ids: (!product_ids.is_empty()).then_some(product_ids),
        title: row.get("title"),
        body: row.get("body"),
    })
    .map_err(|_| StorefrontRepositoryError::Storage)?;
    Ok(HomepageSection {
        id: row.get("id"),
        content,
    })
}

async fn save_sections(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    version_kind: &str,
    sections: &[HomepageSection],
) -> Result<(), StorefrontRepositoryError> {
    let ids: Vec<Uuid> = sections.iter().map(|section| section.id).collect();
    sqlx::query(
        "DELETE FROM storefront_homepage_sections \
         WHERE tenant_id = $1 AND version_kind = $2 AND NOT (id = ANY($3))",
    )
    .bind(tenant_id.0)
    .bind(version_kind)
    .bind(&ids)
    .execute(&mut *connection)
    .await
    .map_err(storage)?;
    for (position, section) in (0_i32..).zip(sections) {
        let content = &section.content;
        sqlx::query(
            "INSERT INTO storefront_homepage_sections \
             (id, tenant_id, version_kind, position, kind, banner_placement, collection_id, \
              title, body) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
             ON CONFLICT (id) DO UPDATE SET position = EXCLUDED.position, \
              banner_placement = EXCLUDED.banner_placement, \
              collection_id = EXCLUDED.collection_id, title = EXCLUDED.title, \
              body = EXCLUDED.body, updated_at = now()",
        )
        .bind(section.id)
        .bind(tenant_id.0)
        .bind(version_kind)
        .bind(position)
        .bind(content.kind().key())
        .bind(content.banner_placement())
        .bind(content.collection_id())
        .bind(content.title())
        .bind(content.body())
        .execute(&mut *connection)
        .await
        .map_err(storage)?;
        sqlx::query(
            "DELETE FROM storefront_homepage_section_products \
             WHERE tenant_id = $1 AND section_id = $2",
        )
        .bind(tenant_id.0)
        .bind(section.id)
        .execute(&mut *connection)
        .await
        .map_err(storage)?;
        sqlx::query(
            "INSERT INTO storefront_homepage_section_products \
             (tenant_id, section_id, product_id, position) \
             SELECT $1, $2, item.product_id, (item.ordinality - 1)::integer \
             FROM unnest($3::uuid[]) WITH ORDINALITY AS item (product_id, ordinality)",
        )
        .bind(tenant_id.0)
        .bind(section.id)
        .bind(content.product_ids())
        .execute(&mut *connection)
        .await
        .map_err(storage)?;
    }
    Ok(())
}

async fn save_homepage(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    homepage: &Homepage,
) -> Result<(), StorefrontRepositoryError> {
    let publication = &homepage.publication;
    sqlx::query(
        "UPDATE storefront_homepages SET status = $2, \
         published_at = TIMESTAMPTZ 'epoch' + $3::bigint * INTERVAL '1 second', \
         published_by_user_id = $4, \
         unpublished_at = TIMESTAMPTZ 'epoch' + $5::bigint * INTERVAL '1 second', \
         unpublished_by_user_id = $6 WHERE tenant_id = $1",
    )
    .bind(tenant_id.0)
    .bind(publication.status.key())
    .bind(publication.published_at)
    .bind(publication.published_by)
    .bind(publication.unpublished_at)
    .bind(publication.unpublished_by)
    .execute(&mut *connection)
    .await
    .map_err(storage)?;
    save_sections(connection, tenant_id, "draft", &homepage.draft_sections).await?;
    save_sections(
        connection,
        tenant_id,
        "published",
        &homepage.published_sections,
    )
    .await
}

async fn load_settings(
    connection: &mut PgConnection,
    tenant_id: TenantId,
) -> Result<StorefrontSettings, StorefrontRepositoryError> {
    let row = sqlx::query(
        "SELECT is_open, timezone, extract(epoch FROM updated_at)::bigint AS updated_at \
         FROM storefront_settings WHERE tenant_id = $1",
    )
    .bind(tenant_id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(storage)?;
    Ok(
        row.map_or_else(StorefrontSettings::default, |row| StorefrontSettings {
            is_open: row.get("is_open"),
            timezone: row.get("timezone"),
            updated_at: row.get("updated_at"),
        }),
    )
}

fn parse_domain(row: PgRow) -> Result<StoreDomain, StorefrontRepositoryError> {
    Ok(StoreDomain {
        id: row.get("id"),
        hostname: Hostname::parse(row.get::<&str, _>("hostname"))
            .map_err(|_| StorefrontRepositoryError::Storage)?,
        status: DomainStatus::from_key(row.get::<&str, _>("status"))
            .ok_or(StorefrontRepositoryError::Storage)?,
        created_at: row.get("created_at"),
    })
}

/// Coleções publicadas, entre as pedidas por ID ou a pedida pelo slug.
async fn load_published_collections(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    ids: &[Uuid],
    slug: Option<&str>,
) -> Result<Vec<PublishedCollection>, StorefrontRepositoryError> {
    let rows = sqlx::query(
        "SELECT c.id, c.name, c.slug, c.description, \
         ARRAY(SELECT i.product_id FROM storefront_collection_products i \
               WHERE i.tenant_id = c.tenant_id AND i.collection_id = c.id \
               ORDER BY i.position) AS product_ids \
         FROM storefront_collections c \
         WHERE c.tenant_id = $1 AND c.status = 'published' \
         AND (c.id = ANY($2) OR c.slug = $3)",
    )
    .bind(tenant_id.0)
    .bind(ids)
    .bind(slug)
    .fetch_all(&mut *connection)
    .await
    .map_err(storage)?;
    rows.iter()
        .map(|row| {
            Ok(PublishedCollection {
                id: row.get("id"),
                details: parse_details(row)?,
                product_ids: row.get("product_ids"),
            })
        })
        .collect()
}

/// Visíveis (ADR-030): publicados na vitrine e `active` no Catalog.
async fn eligible_products(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    product_ids: &[Uuid],
) -> Result<Vec<PublicCandidate>, StorefrontRepositoryError> {
    let product_ids = published_among(connection, tenant_id, product_ids).await?;
    public_product_candidates_on_connection(
        connection,
        tenant_id,
        &product_ids,
        &PublicCandidateFilter::default(),
    )
    .await
    .map_err(storage)
}

impl PgStorefrontRepository {
    /// Transação de leitura com uma visão única do banco.
    async fn snapshot(
        &self,
    ) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, StorefrontRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(storage)?;
        Ok(transaction)
    }
}

/// Produtos publicados da loja e o instante (microssegundos) de cada publicação.
async fn published_products(
    connection: &mut PgConnection,
    tenant_id: TenantId,
) -> Result<HashMap<Uuid, i64>, StorefrontRepositoryError> {
    sqlx::query_as::<_, (Uuid, i64)>(
        "SELECT product_id, (extract(epoch FROM published_at) * 1000000)::bigint \
         FROM storefront_product_publications WHERE tenant_id = $1",
    )
    .bind(tenant_id.0)
    .fetch_all(&mut *connection)
    .await
    .map(|rows| rows.into_iter().collect())
    .map_err(storage)
}

async fn published_ids(
    connection: &mut PgConnection,
    tenant_id: TenantId,
) -> Result<Vec<Uuid>, StorefrontRepositoryError> {
    Ok(published_products(connection, tenant_id)
        .await?
        .into_keys()
        .collect())
}

/// Os produtos informados que estão publicados; lê só as publicações deles.
async fn published_among(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    product_ids: &[Uuid],
) -> Result<Vec<Uuid>, StorefrontRepositoryError> {
    if product_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT product_id FROM storefront_product_publications \
         WHERE tenant_id = $1 AND product_id = ANY($2)",
    )
    .bind(tenant_id.0)
    .bind(product_ids)
    .fetch_all(&mut *connection)
    .await
    .map_err(storage)
}

/// O produto `active` do slug, se publicado: nenhum ou um ID.
async fn published_by_slug(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    slug: &str,
) -> Result<Vec<Uuid>, StorefrontRepositoryError> {
    let product = active_product_id_by_slug_on_connection(connection, tenant_id, slug)
        .await
        .map_err(storage)?;
    published_among(connection, tenant_id, product.as_slice()).await
}

/// Porta do carrinho (ADR-032): publicação lida aqui, produto e preço pelo adapter do Catalog,
/// numa visão única do banco.
#[async_trait]
impl PurchasableVariantReader for PgStorefrontRepository {
    async fn purchasable_variants(
        &self,
        tenant_id: TenantId,
        lines: &[(Uuid, Uuid)],
    ) -> Result<HashMap<Uuid, PurchasableVariant>, SalesStorageError> {
        let product_ids: Vec<Uuid> = lines.iter().map(|(product, _)| *product).collect();
        let mut transaction = self.snapshot().await.map_err(|_| SalesStorageError)?;
        let published = published_among(&mut transaction, tenant_id, &product_ids)
            .await
            .map_err(|_| SalesStorageError)?;
        let records = public_variants_on_connection(&mut transaction, tenant_id, &published, lines)
            .await
            .map_err(|_| SalesStorageError)?;
        transaction.commit().await.map_err(|_| SalesStorageError)?;
        Ok(records
            .into_iter()
            .map(|record| {
                let options = record
                    .options
                    .iter()
                    .map(|option| LineOption {
                        name: option.name().to_owned(),
                        value: option.value().to_owned(),
                    })
                    .collect();
                (
                    record.variant_id,
                    PurchasableVariant {
                        product_id: record.product_id,
                        product_name: record.product_name,
                        product_slug: record.product_slug,
                        variant_name: record.variant_name,
                        sku: record.sku,
                        options,
                        unit_price: record.price,
                        requires_height: record.requires_height,
                    },
                )
            })
            .collect())
    }
}

#[async_trait]
impl PublicCatalogReader for PgStorefrontRepository {
    async fn product_detail(
        &self,
        tenant_id: TenantId,
        slug: &str,
    ) -> Result<Option<PublicDetail>, StorefrontRepositoryError> {
        let mut transaction = self.snapshot().await?;
        let ids = published_by_slug(&mut transaction, tenant_id, slug).await?;
        let detail = public_product_detail_on_connection(&mut transaction, tenant_id, &ids, slug)
            .await
            .map_err(storage)?;
        transaction.commit().await.map_err(storage)?;
        Ok(detail)
    }

    async fn product_photo(
        &self,
        tenant_id: TenantId,
        slug: &str,
    ) -> Result<Option<StoredPhoto>, StorefrontRepositoryError> {
        let mut transaction = self.snapshot().await?;
        let ids = published_by_slug(&mut transaction, tenant_id, slug).await?;
        let photo = public_product_photo_on_connection(&mut transaction, tenant_id, &ids, slug)
            .await
            .map_err(storage)?;
        transaction.commit().await.map_err(storage)?;
        Ok(photo)
    }

    async fn variant_photo(
        &self,
        tenant_id: TenantId,
        photo_id: Uuid,
    ) -> Result<Option<StoredPhoto>, StorefrontRepositoryError> {
        let mut transaction = self.snapshot().await?;
        let product = variant_photo_product_id_on_connection(&mut transaction, tenant_id, photo_id)
            .await
            .map_err(storage)?;
        let ids = published_among(&mut transaction, tenant_id, product.as_slice()).await?;
        let photo = public_variant_photo_on_connection(&mut transaction, tenant_id, &ids, photo_id)
            .await
            .map_err(storage)?;
        transaction.commit().await.map_err(storage)?;
        Ok(photo)
    }

    async fn product_candidates(
        &self,
        tenant_id: TenantId,
        filter: &PublicCandidateFilter,
    ) -> Result<Vec<ProductCandidate>, StorefrontRepositoryError> {
        let mut transaction = self.snapshot().await?;
        let published = published_products(&mut transaction, tenant_id).await?;
        let ids: Vec<Uuid> = published.keys().copied().collect();
        let candidates =
            public_product_candidates_on_connection(&mut transaction, tenant_id, &ids, filter)
                .await
                .map_err(storage)?;
        transaction.commit().await.map_err(storage)?;
        Ok(candidates
            .into_iter()
            .filter_map(|product| {
                published
                    .get(&product.id)
                    .map(|published_at| ProductCandidate {
                        published_at: *published_at,
                        product,
                    })
            })
            .collect())
    }

    async fn categories(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<PublicCategory>, StorefrontRepositoryError> {
        let mut transaction = self.snapshot().await?;
        let ids = published_ids(&mut transaction, tenant_id).await?;
        let categories = public_categories_on_connection(&mut transaction, tenant_id, &ids)
            .await
            .map_err(storage)?;
        transaction.commit().await.map_err(storage)?;
        Ok(categories)
    }
}

#[async_trait]
impl PublicStorefrontReader for PgStorefrontRepository {
    async fn published_composition(
        &self,
        tenant_id: TenantId,
    ) -> Result<PublishedComposition, StorefrontRepositoryError> {
        let mut transaction = self.snapshot().await?;
        let homepage = load_homepage(&mut transaction, tenant_id).await?;
        if homepage.publication.status != CollectionStatus::Published {
            return Ok(PublishedComposition::default());
        }
        let sections: Vec<SectionContent> = homepage
            .published_sections
            .into_iter()
            .map(|section| section.content)
            .collect();
        let collection_ids: Vec<Uuid> = sections
            .iter()
            .filter_map(SectionContent::collection_id)
            .collect();
        let collections =
            load_published_collections(&mut transaction, tenant_id, &collection_ids, None).await?;
        let product_ids: Vec<Uuid> = sections
            .iter()
            .flat_map(SectionContent::product_ids)
            .chain(
                collections
                    .iter()
                    .flat_map(|collection| &collection.product_ids),
            )
            .copied()
            .collect();
        let products = eligible_products(&mut transaction, tenant_id, &product_ids).await?;
        let banners = if sections
            .iter()
            .any(|section| section.banner_placement().is_some())
        {
            published_banners_on_connection(&mut transaction, tenant_id, None)
                .await
                .map_err(|_| StorefrontRepositoryError::Storage)?
        } else {
            Vec::new()
        };
        transaction.commit().await.map_err(storage)?;
        Ok(PublishedComposition {
            sections,
            collections,
            products,
            banners,
        })
    }

    async fn published_collection(
        &self,
        tenant_id: TenantId,
        slug: &str,
    ) -> Result<Option<(PublishedCollection, Vec<PublicCandidate>)>, StorefrontRepositoryError>
    {
        let mut transaction = self.snapshot().await?;
        let Some(collection) =
            load_published_collections(&mut transaction, tenant_id, &[], Some(slug))
                .await?
                .pop()
        else {
            return Ok(None);
        };
        let products =
            eligible_products(&mut transaction, tenant_id, &collection.product_ids).await?;
        transaction.commit().await.map_err(storage)?;
        Ok(Some((collection, products)))
    }
}

#[async_trait]
impl StorefrontRepository for PgStorefrontRepository {
    async fn publish_product(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        product_id: Uuid,
    ) -> Result<ProductPublicationState, StorefrontRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        let status = require_product_status(&mut transaction, tenant_id, product_id).await?;
        let current = product_published_at(&mut transaction, tenant_id, product_id).await?;
        publish_decision(current.is_some(), status)?;
        // O instante é o do banco (microssegundos), que ordena publicações do mesmo segundo.
        // O bloqueio do produto serializa publicar e retirar; só quem insere a linha audita.
        let inserted: Option<i64> = sqlx::query_scalar(
            "INSERT INTO storefront_product_publications \
             (tenant_id, product_id, published_by_user_id) VALUES ($1, $2, $3) \
             ON CONFLICT (tenant_id, product_id) DO NOTHING \
             RETURNING extract(epoch FROM published_at)::bigint",
        )
        .bind(tenant_id.0)
        .bind(product_id)
        .bind(actor.0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(storage)?;
        if inserted.is_some() {
            audit(
                &mut transaction,
                tenant_id,
                actor,
                Mutation::Audited("storefront.product.published"),
                "product",
                product_id,
            )
            .await?;
        }
        let published_at = match inserted {
            Some(at) => Some(at),
            None => product_published_at(&mut transaction, tenant_id, product_id).await?,
        };
        transaction.commit().await.map_err(storage)?;
        Ok(ProductPublicationState {
            product_id,
            status,
            published_at,
        })
    }

    async fn unpublish_product(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        product_id: Uuid,
    ) -> Result<ProductPublicationState, StorefrontRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        let status = require_product_status(&mut transaction, tenant_id, product_id).await?;
        let removed = sqlx::query(
            "DELETE FROM storefront_product_publications \
             WHERE tenant_id = $1 AND product_id = $2 RETURNING product_id",
        )
        .bind(tenant_id.0)
        .bind(product_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(storage)?;
        unpublish_decision(removed.is_some())?;
        audit(
            &mut transaction,
            tenant_id,
            actor,
            Mutation::Audited("storefront.product.unpublished"),
            "product",
            product_id,
        )
        .await?;
        transaction.commit().await.map_err(storage)?;
        Ok(ProductPublicationState {
            product_id,
            status,
            published_at: None,
        })
    }

    async fn product_publication(
        &self,
        tenant_id: TenantId,
        product_id: Uuid,
    ) -> Result<ProductPublicationState, StorefrontRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        let status = require_product_status(&mut transaction, tenant_id, product_id).await?;
        let published_at = product_published_at(&mut transaction, tenant_id, product_id).await?;
        transaction.commit().await.map_err(storage)?;
        Ok(ProductPublicationState {
            product_id,
            status,
            published_at,
        })
    }

    async fn list_product_publications(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<ProductPublicationPage, StorefrontRepositoryError> {
        let mut transaction = self.snapshot().await?;
        let total: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM storefront_product_publications WHERE tenant_id = $1",
        )
        .bind(tenant_id.0)
        .fetch_one(&mut *transaction)
        .await
        .map_err(storage)?;
        let published: Vec<(Uuid, i64)> = sqlx::query_as(
            "SELECT product_id, extract(epoch FROM published_at)::bigint \
             FROM storefront_product_publications WHERE tenant_id = $1 \
             ORDER BY published_at DESC, product_id DESC LIMIT $2 OFFSET $3",
        )
        .bind(tenant_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&mut *transaction)
        .await
        .map_err(storage)?;
        let ids: Vec<Uuid> = published.iter().map(|(id, _)| *id).collect();
        let mut products: HashMap<_, _> =
            publication_product_summaries_on_connection(&mut transaction, tenant_id, &ids)
                .await
                .map_err(storage)?
                .into_iter()
                .map(|product| (product.id, product))
                .collect();
        transaction.commit().await.map_err(storage)?;
        Ok(ProductPublicationPage {
            items: published
                .into_iter()
                .filter_map(|(product_id, published_at)| {
                    products
                        .remove(&product_id)
                        .map(|product| ProductPublicationView {
                            product_id,
                            name: product.name,
                            slug: product.slug,
                            status: product.status,
                            published_at,
                        })
                })
                .collect(),
            total: u64::try_from(total).map_err(|_| StorefrontRepositoryError::Storage)?,
        })
    }

    async fn list_collections(
        &self,
        tenant_id: TenantId,
        status: Option<CollectionStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CollectionSummary>, StorefrontRepositoryError> {
        let rows = sqlx::query(AssertSqlSafe(format!(
            "SELECT c.id, c.name, c.slug, c.description, {PUBLICATION_COLUMNS}, \
             extract(epoch FROM c.created_at)::bigint AS created_at, \
             extract(epoch FROM c.updated_at)::bigint AS updated_at, \
             (SELECT count(*) FROM storefront_collection_products i \
              WHERE i.tenant_id = c.tenant_id AND i.collection_id = c.id) AS product_count \
             FROM storefront_collections c \
             WHERE c.tenant_id = $1 AND ($2::text IS NULL OR c.status = $2) \
             ORDER BY c.created_at DESC, c.id LIMIT $3 OFFSET $4"
        )))
        .bind(tenant_id.0)
        .bind(status.map(CollectionStatus::key))
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?;
        rows.into_iter()
            .map(|row| {
                Ok(CollectionSummary {
                    id: row.get("id"),
                    details: parse_details(&row)?,
                    publication: parse_publication(&row)?,
                    product_count: u32::try_from(row.get::<i64, _>("product_count"))
                        .map_err(|_| StorefrontRepositoryError::Storage)?,
                    created_at: row.get("created_at"),
                    updated_at: row.get("updated_at"),
                })
            })
            .collect()
    }

    async fn get_collection(
        &self,
        tenant_id: TenantId,
        collection_id: Uuid,
    ) -> Result<StoreCollection, StorefrontRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(storage)?;
        load_collection(&mut connection, tenant_id, collection_id).await
    }

    async fn create_collection(
        &self,
        tenant_id: TenantId,
        collection: &StoreCollection,
    ) -> Result<(), StorefrontRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        save_collection(&mut transaction, tenant_id, collection).await?;
        transaction.commit().await.map_err(storage)
    }

    async fn change_collection(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        collection_id: Uuid,
        required_products: Vec<Uuid>,
        change: CollectionChange,
    ) -> Result<StoreCollection, StorefrontRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        let mut collection = lock_collection(&mut transaction, tenant_id, collection_id).await?;
        require_products(&mut transaction, tenant_id, &required_products).await?;
        let mutation = change(&mut collection)?;
        if mutation == Mutation::Unchanged {
            return Ok(collection);
        }
        save_collection(&mut transaction, tenant_id, &collection).await?;
        audit(
            &mut transaction,
            tenant_id,
            actor,
            mutation,
            "collection",
            collection_id,
        )
        .await?;
        transaction.commit().await.map_err(storage)?;
        Ok(collection)
    }

    async fn delete_collection(
        &self,
        tenant_id: TenantId,
        collection_id: Uuid,
        guard: CollectionGuard,
    ) -> Result<(), StorefrontRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        let collection = lock_collection(&mut transaction, tenant_id, collection_id).await?;
        guard(&collection)?;
        sqlx::query("DELETE FROM storefront_collections WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.0)
            .bind(collection_id)
            .execute(&mut *transaction)
            .await
            .map_err(|error| {
                // Só as seções da homepage referenciam a coleção sem cascata.
                if error
                    .as_database_error()
                    .is_some_and(|database_error| database_error.is_foreign_key_violation())
                {
                    StorefrontRepositoryError::CollectionInUse
                } else {
                    StorefrontRepositoryError::Storage
                }
            })?;
        transaction.commit().await.map_err(storage)
    }

    async fn homepage(&self, tenant_id: TenantId) -> Result<Homepage, StorefrontRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *transaction)
            .await
            .map_err(storage)?;
        let homepage = load_homepage(&mut transaction, tenant_id).await?;
        transaction.commit().await.map_err(storage)?;
        Ok(homepage)
    }

    async fn change_homepage(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        references: HomepageReferences,
        change: HomepageChange,
    ) -> Result<Homepage, StorefrontRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        // A linha da homepage serializa edições, ordenação e publicação.
        sqlx::query(
            "INSERT INTO storefront_homepages (tenant_id, status) VALUES ($1, 'draft') \
             ON CONFLICT (tenant_id) DO NOTHING",
        )
        .bind(tenant_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;
        sqlx::query("SELECT 1 FROM storefront_homepages WHERE tenant_id = $1 FOR UPDATE")
            .bind(tenant_id.0)
            .execute(&mut *transaction)
            .await
            .map_err(storage)?;
        let mut homepage = load_homepage(&mut transaction, tenant_id).await?;
        if let Some(collection_id) = references.collection_id {
            sqlx::query(
                "SELECT 1 FROM storefront_collections \
                 WHERE tenant_id = $1 AND id = $2 FOR KEY SHARE",
            )
            .bind(tenant_id.0)
            .bind(collection_id)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(storage)?
            .ok_or(StorefrontRepositoryError::NotFound)?;
        }
        require_products(&mut transaction, tenant_id, &references.product_ids).await?;
        let mutation = change(&mut homepage)?;
        if mutation == Mutation::Unchanged {
            return Ok(homepage);
        }
        save_homepage(&mut transaction, tenant_id, &homepage).await?;
        audit(
            &mut transaction,
            tenant_id,
            actor,
            mutation,
            "homepage",
            tenant_id.0,
        )
        .await?;
        transaction.commit().await.map_err(storage)?;
        Ok(homepage)
    }

    async fn settings(
        &self,
        tenant_id: TenantId,
    ) -> Result<StorefrontSettings, StorefrontRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(storage)?;
        load_settings(&mut connection, tenant_id).await
    }

    async fn public_slug(&self, tenant_id: TenantId) -> Result<String, StorefrontRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(storage)?;
        tenant_slug_on_connection(&mut connection, tenant_id)
            .await
            .map_err(storage)?
            .ok_or(StorefrontRepositoryError::Storage)
    }

    async fn change_settings(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        change: SettingsChange,
    ) -> Result<StorefrontSettings, StorefrontRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        lock_tenant_scope(&mut transaction, "storefront_settings", tenant_id).await?;
        let mut settings = load_settings(&mut transaction, tenant_id).await?;
        let mutation = change(&mut settings)?;
        if mutation == Mutation::Unchanged {
            return Ok(settings);
        }
        sqlx::query(
            "INSERT INTO storefront_settings \
             (tenant_id, is_open, timezone, updated_at, updated_by_user_id) \
             VALUES ($1, $2, $3, TIMESTAMPTZ 'epoch' + $4::bigint * INTERVAL '1 second', $5) \
             ON CONFLICT (tenant_id) DO UPDATE SET is_open = EXCLUDED.is_open, \
              timezone = EXCLUDED.timezone, updated_at = EXCLUDED.updated_at, \
              updated_by_user_id = EXCLUDED.updated_by_user_id",
        )
        .bind(tenant_id.0)
        .bind(settings.is_open)
        .bind(&settings.timezone)
        .bind(settings.updated_at)
        .bind(actor.0)
        .execute(&mut *transaction)
        .await
        .map_err(storage)?;
        audit(
            &mut transaction,
            tenant_id,
            actor,
            mutation,
            "storefront_settings",
            tenant_id.0,
        )
        .await?;
        transaction.commit().await.map_err(storage)?;
        Ok(settings)
    }

    async fn domains(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<StoreDomain>, StorefrontRepositoryError> {
        let rows = sqlx::query(
            "SELECT id, hostname, status, extract(epoch FROM created_at)::bigint AS created_at \
             FROM storefront_domains WHERE tenant_id = $1 ORDER BY created_at, id",
        )
        .bind(tenant_id.0)
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?;
        rows.into_iter().map(parse_domain).collect()
    }

    async fn register_domain(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        domain: &StoreDomain,
    ) -> Result<(), StorefrontRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        lock_tenant_scope(&mut transaction, "storefront_domains", tenant_id).await?;
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM storefront_domains WHERE tenant_id = $1")
                .bind(tenant_id.0)
                .fetch_one(&mut *transaction)
                .await
                .map_err(storage)?;
        ensure_domain_capacity(
            usize::try_from(count).map_err(|_| StorefrontRepositoryError::Storage)?,
        )?;
        sqlx::query(
            "INSERT INTO storefront_domains \
             (id, tenant_id, hostname, status, created_at, created_by_user_id) \
             VALUES ($1, $2, $3, $4, \
              TIMESTAMPTZ 'epoch' + $5::bigint * INTERVAL '1 second', $6)",
        )
        .bind(domain.id)
        .bind(tenant_id.0)
        .bind(domain.hostname.as_str())
        .bind(domain.status.key())
        .bind(domain.created_at)
        .bind(actor.0)
        .execute(&mut *transaction)
        .await
        .map_err(|error| on_unique_violation(error, StorefrontRepositoryError::DomainTaken))?;
        audit(
            &mut transaction,
            tenant_id,
            actor,
            Mutation::Audited("storefront.domain.registered"),
            "store_domain",
            domain.id,
        )
        .await?;
        transaction.commit().await.map_err(storage)
    }

    async fn remove_domain(
        &self,
        tenant_id: TenantId,
        actor: UserId,
        domain_id: Uuid,
    ) -> Result<(), StorefrontRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(storage)?;
        let removed =
            sqlx::query("DELETE FROM storefront_domains WHERE tenant_id = $1 AND id = $2")
                .bind(tenant_id.0)
                .bind(domain_id)
                .execute(&mut *transaction)
                .await
                .map_err(storage)?;
        if removed.rows_affected() != 1 {
            return Err(StorefrontRepositoryError::NotFound);
        }
        audit(
            &mut transaction,
            tenant_id,
            actor,
            Mutation::Audited("storefront.domain.removed"),
            "store_domain",
            domain_id,
        )
        .await?;
        transaction.commit().await.map_err(storage)
    }

    async fn tenant_by_verified_domain(
        &self,
        hostname: &Hostname,
    ) -> Result<Option<TenantId>, StorefrontRepositoryError> {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT tenant_id FROM storefront_domains \
             WHERE hostname = $1 AND status = 'verified'",
        )
        .bind(hostname.as_str())
        .fetch_optional(&self.pool)
        .await
        .map(|tenant_id| tenant_id.map(TenantId))
        .map_err(storage)
    }

    async fn tenant_by_slug(
        &self,
        slug: &str,
    ) -> Result<Option<TenantId>, StorefrontRepositoryError> {
        let mut connection = self.pool.acquire().await.map_err(storage)?;
        tenant_id_by_slug_on_connection(&mut connection, slug)
            .await
            .map_err(storage)
    }
}

/// O fuso é configuração da loja; sem configuração vale o padrão (ADR-028, ADR-033).
#[async_trait]
impl StoreTimezoneReader for PgStorefrontRepository {
    async fn store_timezone(&self, tenant_id: TenantId) -> Result<String, ShippingStorageError> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|_| ShippingStorageError)?;
        load_settings(&mut connection, tenant_id)
            .await
            .map(|settings| settings.timezone)
            .map_err(|_| ShippingStorageError)
    }
}

/// Porta do Sales para os períodos no fuso da loja (ADR-035).
#[async_trait]
impl StoreCalendar for PgStorefrontRepository {
    async fn timezone(&self, tenant_id: TenantId) -> Result<String, OrderStorageError> {
        self.store_timezone(tenant_id)
            .await
            .map_err(|_| OrderStorageError)
    }
}
