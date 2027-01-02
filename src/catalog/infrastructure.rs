use super::{
    CatalogError, Category, CategoryId, OptionColor, Price, Product, ProductId, ProductPackage,
    ProductStatus, ProductVariant, VariantId, VariantOption, VariantStatus,
    application::{
        CatalogProductSummary, CatalogRepository, CatalogRepositoryError, NewVariantPhoto,
        OptionColorChange, ProductChanges, ProductPhotoRepository, PublicCandidate,
        PublicCandidateFilter, PublicCandidateVariant, PublicCategory, PublicCategoryRef,
        PublicDetail, PublicDetailVariant, PublicListPhoto, PublicVariantPhoto,
        PublicationProductSummary, VariantPhotoRecord, VariantPhotoRepository,
    },
    costs::{LossPercent, MaterialQuantity, VariantCostSheet, VariantMaterial},
    photos::{PHOTOS_PER_VARIANT_MAX, VariantPhotoId, validate_photo_order},
};
use crate::{
    identity::TenantId,
    materials::MaterialId,
    media::{NewPhoto, PhotoFormat, PhotoMetadata, StoredPhoto},
    shipping::{
        application::ShippingStorageError, carrier::PackageDimensions,
        carrier_service::VariantPackageReader,
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Clone)]
pub struct PgCatalogRepository {
    pool: PgPool,
}

impl PgCatalogRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

pub(crate) async fn variant_exists_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM catalog_variants WHERE tenant_id = $1 AND id = $2)",
    )
    .bind(tenant_id.0)
    .bind(variant_id.0)
    .fetch_one(&mut *connection)
    .await
}

pub(crate) async fn product_exists_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    product_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM catalog_products WHERE tenant_id = $1 AND id = $2)",
    )
    .bind(tenant_id.0)
    .bind(product_id)
    .fetch_one(&mut *connection)
    .await
}

/// Status do produto da loja, com a linha bloqueada contra mudança até o fim da transação
/// (ADR-030); `None` se o produto não existe no tenant. O bloqueio é exclusivo entre quem o
/// pede, para que publicar e retirar o mesmo produto se serializem, mas não impede as
/// referências por chave estrangeira.
pub(crate) async fn product_status_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    product_id: Uuid,
) -> Result<Option<ProductStatus>, sqlx::Error> {
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM catalog_products WHERE tenant_id = $1 AND id = $2 \
         FOR NO KEY UPDATE",
    )
    .bind(tenant_id.0)
    .bind(product_id)
    .fetch_optional(&mut *connection)
    .await?;
    status.map(|status| status_from_row(&status)).transpose()
}

/// Nome, slug e status, em lote, dos produtos publicados na vitrine (ADR-030).
pub(crate) async fn publication_product_summaries_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    product_ids: &[Uuid],
) -> Result<Vec<PublicationProductSummary>, sqlx::Error> {
    sqlx::query(
        "SELECT id, name, slug, status FROM catalog_products \
         WHERE tenant_id = $1 AND id = ANY($2)",
    )
    .bind(tenant_id.0)
    .bind(product_ids)
    .fetch_all(&mut *connection)
    .await?
    .iter()
    .map(|row| {
        Ok(PublicationProductSummary {
            id: row.get("id"),
            name: row.get("name"),
            slug: row.get("slug"),
            status: status_from_row(row.get("status"))?,
        })
    })
    .collect()
}

fn status_from_row(status: &str) -> Result<ProductStatus, sqlx::Error> {
    parse_product_status(status)
        .map_err(|_| sqlx::Error::Decode("unknown catalog product status".into()))
}

fn photo_format(content_type: &str) -> Result<PhotoFormat, sqlx::Error> {
    PhotoFormat::from_content_type(content_type)
        .ok_or_else(|| sqlx::Error::Decode("unknown photo content type".into()))
}

/// Candidatos da listagem, da homepage e das coleções públicas (ADR-030, ADR-037): os produtos
/// publicados informados que estão `active`, com suas variantes `active` que têm preço efetivo.
/// Duas consultas, sem N+1.
pub(crate) async fn public_product_candidates_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    published_ids: &[Uuid],
    filter: &PublicCandidateFilter,
) -> Result<Vec<PublicCandidate>, sqlx::Error> {
    if published_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(
        "SELECT p.id, p.name, public.unaccent(lower(p.name)) AS sort_name, p.slug, \
         p.requires_height, p.photo_content_type, v.id AS variant_id, COALESCE(v.price, p.price) AS price \
         FROM catalog_products p \
         JOIN catalog_variants v ON v.tenant_id = p.tenant_id AND v.product_id = p.id \
         AND v.status = 'active' \
         WHERE p.tenant_id = $1 AND p.id = ANY($2) AND p.status = 'active' \
         AND COALESCE(v.price, p.price) IS NOT NULL \
         AND ($3::text IS NULL \
              OR strpos(public.unaccent(lower(p.name)), public.unaccent(lower($3))) > 0) \
         AND ($4::text IS NULL OR EXISTS ( \
           SELECT 1 FROM catalog_product_categories pc \
           WHERE pc.tenant_id = p.tenant_id AND pc.product_id = p.id AND pc.category_id IN ( \
             WITH RECURSIVE tree AS ( \
               SELECT id FROM catalog_categories WHERE tenant_id = $1 AND lower(btrim(slug)) = $4 \
               UNION \
               SELECT c.id FROM catalog_categories c JOIN tree t ON c.parent_category_id = t.id \
               WHERE c.tenant_id = $1) \
             SELECT id FROM tree))) \
         ORDER BY p.id, v.created_at, v.id",
    )
    .bind(tenant_id.0)
    .bind(published_ids)
    .bind(filter.search.as_deref())
    .bind(filter.category_slug.as_deref())
    .fetch_all(&mut *connection)
    .await?;
    let mut candidates: Vec<PublicCandidate> = Vec::new();
    for row in &rows {
        let id: Uuid = row.get("id");
        if candidates.last().is_none_or(|candidate| candidate.id != id) {
            let format = row
                .get::<Option<&str>, _>("photo_content_type")
                .map(photo_format)
                .transpose()?;
            candidates.push(PublicCandidate {
                id,
                name: row.get("name"),
                sort_name: row.get("sort_name"),
                slug: row.get("slug"),
                variants: Vec::new(),
                requires_height: row.get("requires_height"),
                photo: format.map(|format| PublicListPhoto::Product { format }),
            });
        }
        if let Some(candidate) = candidates.last_mut() {
            candidate.variants.push(PublicCandidateVariant {
                id: row.get("variant_id"),
                price: row.get("price"),
            });
        }
    }
    let without_photo: Vec<Uuid> = candidates
        .iter()
        .filter(|candidate| candidate.photo.is_none())
        .map(|candidate| candidate.id)
        .collect();
    let mut fallbacks: HashMap<Uuid, PublicListPhoto> = sqlx::query(
        "SELECT DISTINCT ON (v.product_id) v.product_id, ph.id, ph.content_type \
         FROM catalog_variants v \
         JOIN catalog_variant_photos ph ON ph.tenant_id = v.tenant_id AND ph.variant_id = v.id \
         WHERE v.tenant_id = $1 AND v.product_id = ANY($2) AND v.status = 'active' \
         ORDER BY v.product_id, v.created_at, v.id, ph.position",
    )
    .bind(tenant_id.0)
    .bind(&without_photo)
    .fetch_all(&mut *connection)
    .await?
    .iter()
    .map(|row| {
        Ok((
            row.get("product_id"),
            PublicListPhoto::Variant {
                photo_id: row.get("id"),
                format: photo_format(row.get("content_type"))?,
            },
        ))
    })
    .collect::<Result<_, sqlx::Error>>()?;
    for candidate in &mut candidates {
        if candidate.photo.is_none() {
            candidate.photo = fallbacks.remove(&candidate.id);
        }
    }
    Ok(candidates)
}

/// ID do produto `active` da loja pelo slug normalizado como o índice único (ADR-030), para o
/// Storefront conferir só a publicação dele.
pub(crate) async fn active_product_id_by_slug_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    slug: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM catalog_products \
         WHERE tenant_id = $1 AND lower(btrim(slug)) = $2 AND status = 'active'",
    )
    .bind(tenant_id.0)
    .bind(slug)
    .fetch_optional(&mut *connection)
    .await
}

/// Produto dono de uma foto de variante da loja (ADR-030).
pub(crate) async fn variant_photo_product_id_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    photo_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT v.product_id FROM catalog_variant_photos ph \
         JOIN catalog_variants v ON v.tenant_id = ph.tenant_id AND v.id = ph.variant_id \
         WHERE ph.tenant_id = $1 AND ph.id = $2",
    )
    .bind(tenant_id.0)
    .bind(photo_id)
    .fetch_optional(&mut *connection)
    .await
}

/// Categorias com produto publicado e `active` (nelas ou em descendentes) e seus ancestrais.
pub(crate) async fn public_categories_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    published_ids: &[Uuid],
) -> Result<Vec<PublicCategory>, sqlx::Error> {
    if published_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(
        "WITH RECURSIVE tree AS ( \
           SELECT c.id, c.name, c.slug, c.parent_category_id FROM catalog_categories c \
           WHERE c.tenant_id = $1 AND c.id IN ( \
             SELECT pc.category_id FROM catalog_product_categories pc \
             JOIN catalog_products p ON p.tenant_id = pc.tenant_id AND p.id = pc.product_id \
             WHERE pc.tenant_id = $1 AND p.id = ANY($2) AND p.status = 'active') \
           UNION \
           SELECT parent.id, parent.name, parent.slug, parent.parent_category_id \
           FROM catalog_categories parent \
           JOIN tree child ON child.parent_category_id = parent.id \
           WHERE parent.tenant_id = $1 \
         ) \
         SELECT t.name, t.slug, parent.slug AS parent_slug FROM tree t \
         LEFT JOIN catalog_categories parent \
         ON parent.tenant_id = $1 AND parent.id = t.parent_category_id \
         ORDER BY lower(t.name), t.id",
    )
    .bind(tenant_id.0)
    .bind(published_ids)
    .fetch_all(&mut *connection)
    .await?;
    Ok(rows
        .iter()
        .map(|row| PublicCategory {
            name: row.get("name"),
            slug: row.get("slug"),
            parent_slug: row.get("parent_slug"),
        })
        .collect())
}

/// Detalhe de um produto publicado e `active`, pelo slug normalizado como o índice único.
pub(crate) async fn public_product_detail_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    published_ids: &[Uuid],
    slug: &str,
) -> Result<Option<PublicDetail>, sqlx::Error> {
    let Some(product) = sqlx::query(
        "SELECT id, name, slug, description, requires_height, photo_content_type \
         FROM catalog_products \
         WHERE tenant_id = $1 AND lower(btrim(slug)) = $2 AND id = ANY($3) AND status = 'active'",
    )
    .bind(tenant_id.0)
    .bind(slug)
    .bind(published_ids)
    .fetch_optional(&mut *connection)
    .await?
    else {
        return Ok(None);
    };
    let id: Uuid = product.get("id");
    let categories = sqlx::query(
        "SELECT c.name, c.slug FROM catalog_product_categories pc \
         JOIN catalog_categories c ON c.tenant_id = pc.tenant_id AND c.id = pc.category_id \
         WHERE pc.tenant_id = $1 AND pc.product_id = $2 ORDER BY lower(c.name), c.id",
    )
    .bind(tenant_id.0)
    .bind(id)
    .fetch_all(&mut *connection)
    .await?
    .iter()
    .map(|row| PublicCategoryRef {
        name: row.get("name"),
        slug: row.get("slug"),
    })
    .collect();
    let mut options: HashMap<Uuid, Vec<VariantOption>> = HashMap::new();
    for row in sqlx::query(
        "SELECT o.variant_id, o.option_name, o.option_value, c.color \
         FROM catalog_variant_options o \
         LEFT JOIN catalog_option_colors c ON c.tenant_id = o.tenant_id \
           AND c.product_id = o.product_id AND c.option_name_key = o.option_name_key \
           AND c.option_value_key = o.option_value_key \
         WHERE o.tenant_id = $1 AND o.product_id = $2 ORDER BY o.option_name_key",
    )
    .bind(tenant_id.0)
    .bind(id)
    .fetch_all(&mut *connection)
    .await?
    {
        options.entry(row.get("variant_id")).or_default().push(
            VariantOption::new(row.get("option_name"), row.get("option_value"))
                .with_color(stored_color(row.get("color"))),
        );
    }
    let mut photos: HashMap<Uuid, Vec<PublicVariantPhoto>> = HashMap::new();
    for row in sqlx::query(
        "SELECT ph.variant_id, ph.id, ph.content_type FROM catalog_variant_photos ph \
         JOIN catalog_variants v ON v.tenant_id = ph.tenant_id AND v.id = ph.variant_id \
         WHERE ph.tenant_id = $1 AND v.product_id = $2 AND v.status = 'active' \
         ORDER BY ph.position",
    )
    .bind(tenant_id.0)
    .bind(id)
    .fetch_all(&mut *connection)
    .await?
    {
        photos
            .entry(row.get("variant_id"))
            .or_default()
            .push(PublicVariantPhoto {
                id: row.get("id"),
                format: photo_format(row.get("content_type"))?,
            });
    }
    let variants = sqlx::query(
        "SELECT v.id, v.name, v.sku, COALESCE(v.price, p.price) AS price \
         FROM catalog_variants v \
         JOIN catalog_products p ON p.tenant_id = v.tenant_id AND p.id = v.product_id \
         WHERE v.tenant_id = $1 AND v.product_id = $2 AND v.status = 'active' \
         AND COALESCE(v.price, p.price) IS NOT NULL ORDER BY v.created_at, v.id",
    )
    .bind(tenant_id.0)
    .bind(id)
    .fetch_all(&mut *connection)
    .await?
    .iter()
    .map(|row| {
        let variant_id: Uuid = row.get("id");
        PublicDetailVariant {
            id: variant_id,
            name: row.get("name"),
            sku: row.get("sku"),
            options: options.remove(&variant_id).unwrap_or_default(),
            price: row.get("price"),
            photos: photos.remove(&variant_id).unwrap_or_default(),
        }
    })
    .collect();
    Ok(Some(PublicDetail {
        id,
        name: product.get("name"),
        slug: product.get("slug"),
        description: product.get("description"),
        requires_height: product.get("requires_height"),
        categories,
        photo: product
            .get::<Option<&str>, _>("photo_content_type")
            .map(photo_format)
            .transpose()?,
        variants,
    }))
}

fn stored_photo(row: Option<sqlx::postgres::PgRow>) -> Result<Option<StoredPhoto>, sqlx::Error> {
    row.map(|row| {
        Ok(StoredPhoto {
            storage_key: row.get("storage_key"),
            format: photo_format(row.get("content_type"))?,
        })
    })
    .transpose()
}

/// Objeto da foto do produto, só se ele está publicado e `active`.
pub(crate) async fn public_product_photo_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    published_ids: &[Uuid],
    slug: &str,
) -> Result<Option<StoredPhoto>, sqlx::Error> {
    stored_photo(
        sqlx::query(
            "SELECT photo_storage_key AS storage_key, photo_content_type AS content_type \
             FROM catalog_products \
             WHERE tenant_id = $1 AND lower(btrim(slug)) = $2 AND id = ANY($3) \
             AND status = 'active' AND photo_storage_key IS NOT NULL",
        )
        .bind(tenant_id.0)
        .bind(slug)
        .bind(published_ids)
        .fetch_optional(&mut *connection)
        .await?,
    )
}

/// Objeto da foto de variante `active` de produto publicado e `active`.
pub(crate) async fn public_variant_photo_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    published_ids: &[Uuid],
    photo_id: Uuid,
) -> Result<Option<StoredPhoto>, sqlx::Error> {
    stored_photo(
        sqlx::query(
            "SELECT ph.storage_key, ph.content_type FROM catalog_variant_photos ph \
             JOIN catalog_variants v ON v.tenant_id = ph.tenant_id AND v.id = ph.variant_id \
             JOIN catalog_products p ON p.tenant_id = v.tenant_id AND p.id = v.product_id \
             WHERE ph.tenant_id = $1 AND ph.id = $2 AND p.id = ANY($3) \
             AND v.status = 'active' AND p.status = 'active'",
        )
        .bind(tenant_id.0)
        .bind(photo_id)
        .bind(published_ids)
        .fetch_optional(&mut *connection)
        .await?,
    )
}

const PHOTO_COLUMNS: &str = "id, variant_id, storage_key, content_type, size_bytes, position, \
     to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at";

/// Bloqueia a linha da variante para serializar mudanças na lista de fotos; `NotFound` se a
/// variante não existir no tenant.
async fn lock_variant_for_photos(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
) -> Result<(), CatalogRepositoryError> {
    sqlx::query_scalar::<_, i32>(
        "SELECT 1 FROM catalog_variants WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind(tenant_id.0)
    .bind(variant_id.0)
    .fetch_optional(&mut *connection)
    .await
    .map_err(map_catalog_error)?
    .map(|_| ())
    .ok_or(CatalogRepositoryError::NotFound)
}

fn photo_record(row: &sqlx::postgres::PgRow) -> Result<VariantPhotoRecord, CatalogRepositoryError> {
    let storage = |_| CatalogRepositoryError::Storage;
    let content_type: String = row.try_get("content_type").map_err(storage)?;
    let size_bytes: i32 = row.try_get("size_bytes").map_err(storage)?;
    let position: i32 = row.try_get("position").map_err(storage)?;
    Ok(VariantPhotoRecord {
        id: VariantPhotoId(row.try_get("id").map_err(storage)?),
        variant_id: VariantId(row.try_get("variant_id").map_err(storage)?),
        storage_key: row.try_get("storage_key").map_err(storage)?,
        format: PhotoFormat::from_content_type(&content_type)
            .ok_or(CatalogRepositoryError::Storage)?,
        size_bytes: u32::try_from(size_bytes).map_err(|_| CatalogRepositoryError::Storage)?,
        position: u32::try_from(position).map_err(|_| CatalogRepositoryError::Storage)?,
        created_at: row.try_get("created_at").map_err(storage)?,
    })
}

async fn photos_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
) -> Result<Vec<VariantPhotoRecord>, CatalogRepositoryError> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {PHOTO_COLUMNS} FROM catalog_variant_photos \
         WHERE tenant_id = $1 AND variant_id = $2 ORDER BY position"
    )))
    .bind(tenant_id.0)
    .bind(variant_id.0)
    .fetch_all(&mut *connection)
    .await
    .map_err(map_catalog_error)?
    .iter()
    .map(photo_record)
    .collect()
}

#[async_trait]
impl VariantPhotoRepository for PgCatalogRepository {
    async fn list_variant_photos(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<Vec<VariantPhotoRecord>, CatalogRepositoryError> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)?;
        if !variant_exists_on_connection(&mut connection, tenant_id, variant_id)
            .await
            .map_err(map_catalog_error)?
        {
            return Err(CatalogRepositoryError::NotFound);
        }
        photos_on_connection(&mut connection, tenant_id, variant_id).await
    }

    async fn add_variant_photo(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        photo: NewVariantPhoto,
    ) -> Result<VariantPhotoRecord, CatalogRepositoryError> {
        let size_bytes =
            i32::try_from(photo.size_bytes).map_err(|_| CatalogRepositoryError::Validation)?;
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)?;
        lock_variant_for_photos(&mut transaction, tenant_id, variant_id).await?;
        let (count, next_position): (i64, i32) = sqlx::query_as(
            "SELECT count(*), COALESCE(max(position) + 1, 0) FROM catalog_variant_photos \
             WHERE tenant_id = $1 AND variant_id = $2",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .fetch_one(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        if usize::try_from(count).map_or(true, |count| count >= PHOTOS_PER_VARIANT_MAX) {
            return Err(CatalogRepositoryError::PhotoLimitReached);
        }
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO catalog_variant_photos \
             (tenant_id, id, variant_id, storage_key, content_type, size_bytes, position) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING {PHOTO_COLUMNS}"
        )))
        .bind(tenant_id.0)
        .bind(photo.id.0)
        .bind(variant_id.0)
        .bind(&photo.storage_key)
        .bind(photo.format.content_type())
        .bind(size_bytes)
        .bind(next_position)
        .fetch_one(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        let record = photo_record(&row)?;
        transaction.commit().await.map_err(map_catalog_error)?;
        Ok(record)
    }

    async fn get_variant_photo(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        photo_id: VariantPhotoId,
    ) -> Result<VariantPhotoRecord, CatalogRepositoryError> {
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {PHOTO_COLUMNS} FROM catalog_variant_photos \
             WHERE tenant_id = $1 AND variant_id = $2 AND id = $3"
        )))
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .bind(photo_id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_catalog_error)?
        .ok_or(CatalogRepositoryError::NotFound)?;
        photo_record(&row)
    }

    async fn reorder_variant_photos(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        photo_ids: &[VariantPhotoId],
    ) -> Result<(), CatalogRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)?;
        lock_variant_for_photos(&mut transaction, tenant_id, variant_id).await?;
        let current = photos_on_connection(&mut transaction, tenant_id, variant_id)
            .await?
            .into_iter()
            .map(|photo| photo.id)
            .collect::<Vec<_>>();
        validate_photo_order(&current, photo_ids)
            .map_err(|_| CatalogRepositoryError::Validation)?;
        let ids = photo_ids.iter().map(|id| id.0).collect::<Vec<_>>();
        sqlx::query(
            "UPDATE catalog_variant_photos AS photo SET position = requested.ordinality - 1 \
             FROM unnest($3::uuid[]) WITH ORDINALITY AS requested(id, ordinality) \
             WHERE photo.tenant_id = $1 AND photo.variant_id = $2 AND photo.id = requested.id",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .bind(&ids)
        .execute(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        transaction.commit().await.map_err(map_catalog_error)
    }

    async fn delete_variant_photo(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        photo_id: VariantPhotoId,
    ) -> Result<VariantPhotoRecord, CatalogRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)?;
        lock_variant_for_photos(&mut transaction, tenant_id, variant_id).await?;
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM catalog_variant_photos \
             WHERE tenant_id = $1 AND variant_id = $2 AND id = $3 RETURNING {PHOTO_COLUMNS}"
        )))
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .bind(photo_id.0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_catalog_error)?
        .ok_or(CatalogRepositoryError::NotFound)?;
        let record = photo_record(&row)?;
        let position =
            i32::try_from(record.position).map_err(|_| CatalogRepositoryError::Storage)?;
        sqlx::query(
            "UPDATE catalog_variant_photos SET position = position - 1 \
             WHERE tenant_id = $1 AND variant_id = $2 AND position > $3",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .bind(position)
        .execute(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        transaction.commit().await.map_err(map_catalog_error)?;
        Ok(record)
    }
}

/// Fotos no bucket S3 configurado (SeaweedFS no ambiente local).
/// Foto do produto (ciclo R8): os metadados ficam em colunas do próprio produto.
#[async_trait]
impl ProductPhotoRepository for PgCatalogRepository {
    async fn replace_product_photo(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        photo: NewPhoto,
    ) -> Result<(PhotoMetadata, Option<String>), CatalogRepositoryError> {
        let size_bytes =
            i32::try_from(photo.size_bytes).map_err(|_| CatalogRepositoryError::Storage)?;
        // O bloqueio da linha serializa envios simultâneos: cada um recebe a chave gravada pelo
        // anterior, e nenhum objeto fica sem dono.
        let mut transaction = self.pool.begin().await.map_err(map_catalog_error)?;
        let previous: Option<String> = sqlx::query_scalar(
            "SELECT photo_storage_key FROM catalog_products \
             WHERE tenant_id = $1 AND id = $2 FOR NO KEY UPDATE",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_catalog_error)?
        .ok_or(CatalogRepositoryError::NotFound)?;
        let row = sqlx::query(
            "UPDATE catalog_products SET photo_storage_key = $3, photo_content_type = $4, \
             photo_size_bytes = $5, photo_updated_at = now() \
             WHERE tenant_id = $1 AND id = $2 \
             RETURNING photo_content_type, photo_size_bytes, \
             to_char(photo_updated_at AT TIME ZONE 'UTC', \
                 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS photo_updated_at",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .bind(&photo.storage_key)
        .bind(photo.format.content_type())
        .bind(size_bytes)
        .fetch_one(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        let saved = product_photo(&row)?.ok_or(CatalogRepositoryError::Storage)?;
        transaction.commit().await.map_err(map_catalog_error)?;
        Ok((saved, previous))
    }

    async fn get_product_photo(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<Option<StoredPhoto>, CatalogRepositoryError> {
        let row = sqlx::query(
            "SELECT photo_storage_key, photo_content_type FROM catalog_products \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_catalog_error)?
        .ok_or(CatalogRepositoryError::NotFound)?;
        let storage_key: Option<String> = row
            .try_get("photo_storage_key")
            .map_err(|_| CatalogRepositoryError::Storage)?;
        let content_type: Option<String> = row
            .try_get("photo_content_type")
            .map_err(|_| CatalogRepositoryError::Storage)?;
        match (storage_key, content_type) {
            (Some(storage_key), Some(content_type)) => Ok(Some(StoredPhoto {
                storage_key,
                format: PhotoFormat::from_content_type(&content_type)
                    .ok_or(CatalogRepositoryError::Storage)?,
            })),
            (None, None) => Ok(None),
            _ => Err(CatalogRepositoryError::Storage),
        }
    }

    async fn clear_product_photo(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<Option<String>, CatalogRepositoryError> {
        let mut transaction = self.pool.begin().await.map_err(map_catalog_error)?;
        let previous: Option<String> = sqlx::query_scalar(
            "SELECT photo_storage_key FROM catalog_products \
             WHERE tenant_id = $1 AND id = $2 FOR NO KEY UPDATE",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_catalog_error)?
        .ok_or(CatalogRepositoryError::NotFound)?;
        if previous.is_some() {
            sqlx::query(
                "UPDATE catalog_products SET photo_storage_key = NULL, \
                 photo_content_type = NULL, photo_size_bytes = NULL, photo_updated_at = NULL \
                 WHERE tenant_id = $1 AND id = $2",
            )
            .bind(tenant_id.0)
            .bind(product_id.0)
            .execute(&mut *transaction)
            .await
            .map_err(map_catalog_error)?;
        }
        transaction.commit().await.map_err(map_catalog_error)?;
        Ok(previous)
    }
}

#[async_trait]
impl CatalogRepository for PgCatalogRepository {
    async fn list_categories(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<super::application::CatalogCategorySummary>, CatalogRepositoryError> {
        let rows = sqlx::query(
            "SELECT id, name, slug, parent_category_id FROM catalog_categories \
             WHERE tenant_id = $1 \
             ORDER BY created_at DESC, id DESC LIMIT $2 OFFSET $3",
        )
        .bind(tenant_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_catalog_error)?;
        Ok(rows
            .into_iter()
            .map(|row| super::application::CatalogCategorySummary {
                id: CategoryId(row.get("id")),
                name: row.get("name"),
                slug: row.get("slug"),
                parent_category_id: row
                    .get::<Option<uuid::Uuid>, _>("parent_category_id")
                    .map(CategoryId),
            })
            .collect())
    }

    async fn list_product_categories(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<Vec<super::application::CatalogCategorySummary>, CatalogRepositoryError> {
        // One statement reads the product and its assignments from the same
        // snapshot: no row means the product is not in this tenant, while a
        // single row with a NULL category means it has no categories.
        let rows = sqlx::query(
            "SELECT c.id, c.name, c.slug, c.parent_category_id \
             FROM catalog_products p \
             LEFT JOIN catalog_product_categories pc \
               ON pc.tenant_id = p.tenant_id AND pc.product_id = p.id \
             LEFT JOIN catalog_categories c \
               ON c.tenant_id = pc.tenant_id AND c.id = pc.category_id \
             WHERE p.tenant_id = $1 AND p.id = $2 \
             ORDER BY lower(c.name) ASC, c.id ASC",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .fetch_all(&self.pool)
        .await
        .map_err(map_catalog_error)?;
        if rows.is_empty() {
            return Err(CatalogRepositoryError::NotFound);
        }
        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let id: Option<uuid::Uuid> = row.get("id");
                id.map(|id| super::application::CatalogCategorySummary {
                    id: CategoryId(id),
                    name: row.get("name"),
                    slug: row.get("slug"),
                    parent_category_id: row
                        .get::<Option<uuid::Uuid>, _>("parent_category_id")
                        .map(CategoryId),
                })
            })
            .collect())
    }

    async fn list_variants(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<super::application::CatalogVariantSummary>, CatalogRepositoryError> {
        let rows = sqlx::query(
            "SELECT v.id, v.product_id, v.name, v.sku, v.status, v.price, \
             COALESCE(v.price, p.price) AS effective_price, \
             COALESCE(array_agg(o.option_name ORDER BY o.option_name_key) \
               FILTER (WHERE o.variant_id IS NOT NULL), ARRAY[]::text[]) AS option_names, \
             COALESCE(array_agg(o.option_value ORDER BY o.option_name_key) \
               FILTER (WHERE o.variant_id IS NOT NULL), ARRAY[]::text[]) AS option_values, \
             COALESCE(array_agg(c.color ORDER BY o.option_name_key) \
               FILTER (WHERE o.variant_id IS NOT NULL), ARRAY[]::text[]) AS option_colors \
             FROM catalog_variants v \
             JOIN catalog_products p ON p.tenant_id = v.tenant_id AND p.id = v.product_id \
             LEFT JOIN catalog_variant_options o \
               ON o.tenant_id = v.tenant_id AND o.variant_id = v.id \
             LEFT JOIN catalog_option_colors c ON c.tenant_id = o.tenant_id \
               AND c.product_id = o.product_id AND c.option_name_key = o.option_name_key \
               AND c.option_value_key = o.option_value_key \
             WHERE v.tenant_id = $1 AND v.product_id = $2 \
             GROUP BY v.id, p.id \
             ORDER BY v.created_at DESC, v.id DESC LIMIT $3 OFFSET $4",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_catalog_error)?;
        rows.into_iter()
            .map(|row| {
                let names: Vec<String> = row.get("option_names");
                let values: Vec<String> = row.get("option_values");
                let colors: Vec<Option<String>> = row.get("option_colors");
                let options = names
                    .iter()
                    .zip(values.iter())
                    .zip(colors)
                    .map(|((name, value), color)| {
                        VariantOption::new(name, value).with_color(stored_color(color))
                    })
                    .collect();
                let status = match row.get::<String, _>("status").as_str() {
                    "active" => VariantStatus::Active,
                    "archived" => VariantStatus::Archived,
                    _ => return Err(CatalogRepositoryError::Storage),
                };
                Ok(super::application::CatalogVariantSummary {
                    id: VariantId(row.get("id")),
                    product_id: ProductId(row.get("product_id")),
                    name: row.get("name"),
                    sku: row.get("sku"),
                    options,
                    price: stored_price(row.get("price"))?,
                    effective_price: stored_price(row.get("effective_price"))?,
                    status,
                    stock_quantity: 0,
                })
            })
            .collect()
    }

    async fn list_products(
        &self,
        tenant_id: TenantId,
        status: Option<ProductStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CatalogProductSummary>, CatalogRepositoryError> {
        let rows = sqlx::query(
            "SELECT p.id, p.name, p.slug, p.description, p.price, p.status, p.requires_height, \
             p.package_weight_grams, p.package_height_cm, p.package_width_cm, \
             p.package_length_cm, \
             COUNT(v.id) FILTER (WHERE v.status = 'active') AS variant_count, \
             p.photo_content_type, p.photo_size_bytes, \
             to_char(p.photo_updated_at AT TIME ZONE 'UTC', \
                 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS photo_updated_at \
             FROM catalog_products p \
             LEFT JOIN catalog_variants v ON v.tenant_id = p.tenant_id AND v.product_id = p.id \
             WHERE p.tenant_id = $1 AND ($2::text IS NULL OR p.status = $2) \
             GROUP BY p.id \
             ORDER BY p.created_at DESC, p.id DESC \
             LIMIT $3 OFFSET $4",
        )
        .bind(tenant_id.0)
        .bind(status.map(product_status_key))
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_catalog_error)?;
        rows.iter().map(product_summary).collect()
    }

    async fn get_product(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<CatalogProductSummary, CatalogRepositoryError> {
        let row = sqlx::query(
            "SELECT p.id, p.name, p.slug, p.description, p.price, p.status, p.requires_height, \
             p.package_weight_grams, p.package_height_cm, p.package_width_cm, \
             p.package_length_cm, \
             COUNT(v.id) FILTER (WHERE v.status = 'active') AS variant_count, \
             p.photo_content_type, p.photo_size_bytes, \
             to_char(p.photo_updated_at AT TIME ZONE 'UTC', \
                 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS photo_updated_at \
             FROM catalog_products p \
             LEFT JOIN catalog_variants v ON v.tenant_id = p.tenant_id AND v.product_id = p.id \
             WHERE p.tenant_id = $1 AND p.id = $2 \
             GROUP BY p.id",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_catalog_error)?
        .ok_or(CatalogRepositoryError::NotFound)?;
        product_summary(&row)
    }

    async fn get_variant_cost_sheet(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<(VariantCostSheet, Option<Price>), CatalogRepositoryError> {
        let row = sqlx::query(
            "SELECT v.labor_cost, v.machine_cost, v.loss_percent, \
             COALESCE(v.price, p.price) AS effective_price \
             FROM catalog_variants v \
             JOIN catalog_products p ON p.tenant_id = v.tenant_id AND p.id = v.product_id \
             WHERE v.tenant_id = $1 AND v.id = $2",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_catalog_error)?
        .ok_or(CatalogRepositoryError::NotFound)?;
        let material_rows = sqlx::query(
            "SELECT material_id, quantity FROM catalog_variant_materials \
             WHERE tenant_id = $1 AND variant_id = $2 ORDER BY position",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .fetch_all(&self.pool)
        .await
        .map_err(map_catalog_error)?;
        let materials = material_rows
            .into_iter()
            .map(|material| {
                MaterialQuantity::new(material.get("quantity")).map(|quantity| VariantMaterial {
                    material_id: MaterialId(material.get("material_id")),
                    quantity,
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| CatalogRepositoryError::Storage)?;
        let stored =
            |column: &str| Price::new(row.get(column)).map_err(|_| CatalogRepositoryError::Storage);
        let sheet = VariantCostSheet::new(
            materials,
            stored("labor_cost")?,
            stored("machine_cost")?,
            LossPercent::new(row.get("loss_percent"))
                .map_err(|_| CatalogRepositoryError::Storage)?,
        )
        .map_err(|_| CatalogRepositoryError::Storage)?;
        Ok((sheet, stored_price(row.get("effective_price"))?))
    }

    async fn replace_variant_cost_sheet(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        sheet: VariantCostSheet,
    ) -> Result<(), CatalogRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)?;
        // A linha da variante bloqueada serializa substituições concorrentes da mesma lista.
        let updated = sqlx::query(
            "UPDATE catalog_variants SET labor_cost = $3, machine_cost = $4, loss_percent = $5, \
             updated_at = now() WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .bind(sheet.labor_cost().amount())
        .bind(sheet.machine_cost().amount())
        .bind(sheet.loss_percent().amount())
        .execute(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        if updated.rows_affected() == 0 {
            return Err(CatalogRepositoryError::NotFound);
        }
        sqlx::query(
            "DELETE FROM catalog_variant_materials WHERE tenant_id = $1 AND variant_id = $2",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        for (position, material) in sheet.materials().iter().enumerate() {
            let position =
                i32::try_from(position).map_err(|_| CatalogRepositoryError::Validation)?;
            sqlx::query(
                "INSERT INTO catalog_variant_materials \
                 (tenant_id, variant_id, material_id, quantity, position) \
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(tenant_id.0)
            .bind(variant_id.0)
            .bind(material.material_id.0)
            .bind(material.quantity.amount())
            .bind(position)
            .execute(&mut *transaction)
            .await
            .map_err(map_catalog_error)?;
        }
        transaction
            .commit()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)
    }

    async fn create_product(&self, product: Product) -> Result<(), CatalogRepositoryError> {
        let columns = PackageColumns::new(product.package())?;
        sqlx::query(
            "INSERT INTO catalog_products \
             (id, tenant_id, name, slug, status, description, price, requires_height, \
              package_weight_grams, package_height_cm, package_width_cm, package_length_cm) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        )
        .bind(product.id().0)
        .bind(product.tenant_id().0)
        .bind(product.name())
        .bind(product.slug())
        .bind(product_status_key(product.status()))
        .bind(product.description())
        .bind(product.price().map(Price::amount))
        .bind(product.requires_height())
        .bind(columns.weight_grams)
        .bind(columns.height_cm)
        .bind(columns.width_cm)
        .bind(columns.length_cm)
        .execute(&self.pool)
        .await
        .map_err(map_catalog_error)?;
        Ok(())
    }

    async fn create_category(&self, category: Category) -> Result<(), CatalogRepositoryError> {
        sqlx::query(
            "INSERT INTO catalog_categories \
             (id, tenant_id, name, slug, parent_category_id) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(category.id().0)
        .bind(category.tenant_id().0)
        .bind(category.name())
        .bind(category.slug())
        .bind(category.parent_category_id().map(|id| id.0))
        .execute(&self.pool)
        .await
        .map_err(map_catalog_error)?;
        Ok(())
    }

    async fn create_variant(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        variant: ProductVariant,
        colors: Vec<OptionColorChange>,
    ) -> Result<(), CatalogRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)?;
        // O produto bloqueado valida SKU, combinação de opções e preço do produto ativo.
        let mut product = load_product(&mut transaction, tenant_id, product_id)
            .await?
            .ok_or(CatalogRepositoryError::NotFound)?;
        product
            .add_variant(variant.clone())
            .map_err(map_domain_error)?;
        sqlx::query(
            "INSERT INTO catalog_variants \
             (id, tenant_id, product_id, sku, option_signature, name, price) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(variant.id().0)
        .bind(tenant_id.0)
        .bind(product_id.0)
        .bind(variant.sku())
        .bind(variant.option_signature())
        .bind(variant.name())
        .bind(variant.price().map(Price::amount))
        .execute(&mut *transaction)
        .await
        .map_err(map_variant_error)?;

        for option in variant.options() {
            sqlx::query(
                "INSERT INTO catalog_variant_options \
                 (tenant_id, product_id, variant_id, option_name, option_value, \
                  option_name_key, option_value_key) VALUES ($1, $2, $3, $4, $5, $6, $7)",
            )
            .bind(tenant_id.0)
            .bind(product_id.0)
            .bind(variant.id().0)
            .bind(option.name())
            .bind(option.value())
            .bind(option.name().to_lowercase())
            .bind(option.value().to_lowercase())
            .execute(&mut *transaction)
            .await
            .map_err(map_catalog_error)?;
        }
        save_option_colors(&mut transaction, tenant_id, product_id, &colors).await?;
        transaction
            .commit()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)
    }

    async fn archive_variant(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<(), CatalogRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)?;
        let row = sqlx::query(
            "SELECT p.status AS product_status, v.status AS variant_status, v.product_id \
             FROM catalog_variants v \
             JOIN catalog_products p ON p.tenant_id = v.tenant_id AND p.id = v.product_id \
             WHERE v.tenant_id = $1 AND v.id = $2 \
             FOR UPDATE OF p, v",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_catalog_error)?
        .ok_or(CatalogRepositoryError::NotFound)?;
        if row.get::<String, _>("variant_status") == "archived" {
            return Ok(());
        }
        if row.get::<String, _>("product_status") == "active" {
            let active_variants: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM catalog_variants \
                 WHERE tenant_id = $1 AND product_id = $2 AND status = 'active'",
            )
            .bind(tenant_id.0)
            .bind(row.get::<uuid::Uuid, _>("product_id"))
            .fetch_one(&mut *transaction)
            .await
            .map_err(map_catalog_error)?;
            if active_variants <= 1 {
                return Err(CatalogRepositoryError::Conflict);
            }
        }
        sqlx::query(
            "UPDATE catalog_variants SET status = 'archived', updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        transaction
            .commit()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)
    }

    async fn update_variant(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        variant: ProductVariant,
        colors: Vec<OptionColorChange>,
    ) -> Result<(), CatalogRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)?;
        let mut product = load_product(&mut transaction, tenant_id, product_id)
            .await?
            .ok_or(CatalogRepositoryError::NotFound)?;
        product
            .replace_variant(variant.clone())
            .map_err(map_domain_error)?;
        sqlx::query(
            "UPDATE catalog_variants SET sku = $4, option_signature = $5, name = $6, \
             price = $7, updated_at = now() \
             WHERE tenant_id = $1 AND product_id = $2 AND id = $3",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .bind(variant.id().0)
        .bind(variant.sku())
        .bind(variant.option_signature())
        .bind(variant.name())
        .bind(variant.price().map(Price::amount))
        .execute(&mut *transaction)
        .await
        .map_err(map_variant_error)?;
        sqlx::query(
            "DELETE FROM catalog_variant_options \
             WHERE tenant_id = $1 AND product_id = $2 AND variant_id = $3",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .bind(variant.id().0)
        .execute(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        for option in variant.options() {
            sqlx::query(
                "INSERT INTO catalog_variant_options \
                 (tenant_id, product_id, variant_id, option_name, option_value, \
                  option_name_key, option_value_key) VALUES ($1, $2, $3, $4, $5, $6, $7)",
            )
            .bind(tenant_id.0)
            .bind(product_id.0)
            .bind(variant.id().0)
            .bind(option.name())
            .bind(option.value())
            .bind(option.name().to_lowercase())
            .bind(option.value().to_lowercase())
            .execute(&mut *transaction)
            .await
            .map_err(map_catalog_error)?;
        }
        save_option_colors(&mut transaction, tenant_id, product_id, &colors).await?;
        transaction
            .commit()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)
    }

    async fn replace_product_categories(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        category_ids: Vec<CategoryId>,
    ) -> Result<(), CatalogRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)?;
        // Locking the product row serializes replacements of the same
        // product, so the DELETE below sees any list committed meanwhile and
        // the last replacement wins instead of merging concurrent lists.
        let locked_product: Option<uuid::Uuid> = sqlx::query_scalar(
            "SELECT id FROM catalog_products WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        if locked_product.is_none() {
            return Err(CatalogRepositoryError::NotFound);
        }
        sqlx::query(
            "DELETE FROM catalog_product_categories WHERE tenant_id = $1 AND product_id = $2",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        for category_id in category_ids {
            sqlx::query(
                "INSERT INTO catalog_product_categories (tenant_id, product_id, category_id) \
                 VALUES ($1, $2, $3)",
            )
            .bind(tenant_id.0)
            .bind(product_id.0)
            .bind(category_id.0)
            .execute(&mut *transaction)
            .await
            .map_err(map_catalog_error)?;
        }
        transaction
            .commit()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)
    }

    async fn update_product(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        changes: ProductChanges,
    ) -> Result<(), CatalogRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)?;
        let mut product = load_product(&mut transaction, tenant_id, product_id)
            .await?
            .ok_or(CatalogRepositoryError::NotFound)?;
        product.rename(&changes.name).map_err(map_domain_error)?;
        if let Some(slug) = changes.slug {
            product.set_slug(&slug).map_err(map_domain_error)?;
        }
        product
            .set_description(changes.description.as_deref())
            .map_err(map_domain_error)?;
        product.set_price(changes.price).map_err(map_domain_error)?;
        product.set_requires_height(changes.requires_height);
        product.set_package(changes.package);
        let columns = PackageColumns::new(product.package())?;
        sqlx::query(
            "UPDATE catalog_products SET name = $3, slug = $4, description = $5, price = $6, \
             requires_height = $7, package_weight_grams = $8, package_height_cm = $9, \
             package_width_cm = $10, package_length_cm = $11, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .bind(product.name())
        .bind(product.slug())
        .bind(product.description())
        .bind(product.price().map(Price::amount))
        .bind(product.requires_height())
        .bind(columns.weight_grams)
        .bind(columns.height_cm)
        .bind(columns.width_cm)
        .bind(columns.length_cm)
        .execute(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        transaction
            .commit()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)
    }

    async fn update_category(
        &self,
        tenant_id: TenantId,
        category_id: CategoryId,
        name: String,
        slug: Option<String>,
        parent_category_id: Option<CategoryId>,
    ) -> Result<(), CatalogRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)?;
        sqlx::query("SELECT id FROM tenants WHERE id = $1 FOR UPDATE")
            .bind(tenant_id.0)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(map_catalog_error)?
            .ok_or(CatalogRepositoryError::NotFound)?;
        let row = sqlx::query(
            "SELECT name, slug, parent_category_id FROM catalog_categories \
             WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
        )
        .bind(tenant_id.0)
        .bind(category_id.0)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(map_catalog_error)?
        .ok_or(CatalogRepositoryError::NotFound)?;
        let current_parent_category_id = row
            .get::<Option<uuid::Uuid>, _>("parent_category_id")
            .map(CategoryId);
        let current_slug: String = row.get("slug");
        let mut category = Category::new(
            category_id,
            tenant_id,
            row.get("name"),
            Some(&current_slug),
            current_parent_category_id,
        )
        .map_err(|_| CatalogRepositoryError::Storage)?;
        category
            .rename(&name)
            .map_err(|_| CatalogRepositoryError::Validation)?;
        if let Some(slug) = slug {
            category
                .set_slug(&slug)
                .map_err(|_| CatalogRepositoryError::Validation)?;
        }
        category
            .set_parent_category_id(parent_category_id)
            .map_err(|_| CatalogRepositoryError::Validation)?;
        if let Some(parent_category_id) = parent_category_id {
            let creates_cycle: bool = sqlx::query_scalar(
                "WITH RECURSIVE descendants(id) AS ( \
                   SELECT id FROM catalog_categories \
                   WHERE tenant_id = $1 AND parent_category_id = $2 \
                   UNION ALL \
                   SELECT child.id FROM catalog_categories child \
                   JOIN descendants parent ON child.parent_category_id = parent.id \
                   WHERE child.tenant_id = $1 \
                 ) SELECT EXISTS (SELECT 1 FROM descendants WHERE id = $3)",
            )
            .bind(tenant_id.0)
            .bind(category_id.0)
            .bind(parent_category_id.0)
            .fetch_one(&mut *transaction)
            .await
            .map_err(map_catalog_error)?;
            if creates_cycle {
                return Err(CatalogRepositoryError::Validation);
            }
        }
        sqlx::query(
            "UPDATE catalog_categories SET name = $3, slug = $4, parent_category_id = $5, \
             updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(category_id.0)
        .bind(category.name())
        .bind(category.slug())
        .bind(category.parent_category_id().map(|id| id.0))
        .execute(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        transaction
            .commit()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)
    }

    async fn delete_category(
        &self,
        tenant_id: TenantId,
        category_id: CategoryId,
    ) -> Result<(), CatalogRepositoryError> {
        let result = sqlx::query("DELETE FROM catalog_categories WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.0)
            .bind(category_id.0)
            .execute(&self.pool)
            .await
            .map_err(map_category_delete_error)?;
        if result.rows_affected() == 0 {
            return Err(CatalogRepositoryError::NotFound);
        }
        Ok(())
    }

    async fn activate_product(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<(), CatalogRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)?;
        let mut product = load_product(&mut transaction, tenant_id, product_id)
            .await?
            .ok_or(CatalogRepositoryError::NotFound)?;
        product.activate().map_err(map_domain_error)?;
        sqlx::query(
            "UPDATE catalog_products SET status = 'active', updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .execute(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        transaction
            .commit()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)
    }

    async fn archive_product(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<(), CatalogRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)?;
        let mut product = load_product(&mut transaction, tenant_id, product_id)
            .await?
            .ok_or(CatalogRepositoryError::NotFound)?;
        product.archive();
        sqlx::query(
            "UPDATE catalog_products SET status = $3, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .bind(product_status_key(product.status()))
        .execute(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        transaction
            .commit()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)
    }
}

/// O formato é garantido pelo banco; um valor inesperado é lido como "sem tom".
fn stored_color(value: Option<String>) -> Option<OptionColor> {
    value.and_then(|value| OptionColor::new(&value).ok())
}

/// Aplica os tons com o produto já bloqueado pela gravação da variante.
async fn save_option_colors(
    transaction: &mut Transaction<'_, Postgres>,
    tenant_id: TenantId,
    product_id: ProductId,
    colors: &[OptionColorChange],
) -> Result<(), CatalogRepositoryError> {
    for change in colors {
        let (name_key, value_key) = (change.name.to_lowercase(), change.value.to_lowercase());
        let query = match &change.color {
            Some(color) => sqlx::query(
                "INSERT INTO catalog_option_colors \
                 (tenant_id, product_id, option_name_key, option_value_key, color) \
                 VALUES ($1, $2, $3, $4, $5) \
                 ON CONFLICT (tenant_id, product_id, option_name_key, option_value_key) \
                 DO UPDATE SET color = EXCLUDED.color",
            )
            .bind(tenant_id.0)
            .bind(product_id.0)
            .bind(name_key)
            .bind(value_key)
            .bind(color.as_str()),
            None => sqlx::query(
                "DELETE FROM catalog_option_colors WHERE tenant_id = $1 AND product_id = $2 \
                 AND option_name_key = $3 AND option_value_key = $4",
            )
            .bind(tenant_id.0)
            .bind(product_id.0)
            .bind(name_key)
            .bind(value_key),
        };
        query
            .execute(&mut **transaction)
            .await
            .map_err(map_catalog_error)?;
    }
    Ok(())
}

async fn load_product(
    transaction: &mut Transaction<'_, Postgres>,
    tenant_id: TenantId,
    product_id: ProductId,
) -> Result<Option<Product>, CatalogRepositoryError> {
    let Some(row) = sqlx::query(
        "SELECT name, slug, status, description, price, requires_height, package_weight_grams, \
         package_height_cm, package_width_cm, package_length_cm FROM catalog_products \
         WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind(tenant_id.0)
    .bind(product_id.0)
    .fetch_optional(&mut **transaction)
    .await
    .map_err(map_catalog_error)?
    else {
        return Ok(None);
    };
    let current_slug: String = row.get("slug");
    let mut product = Product::new(product_id, tenant_id, row.get("name"), Some(&current_slug))
        .map_err(|_| CatalogRepositoryError::Storage)?;
    product
        .set_description(row.get::<Option<String>, _>("description").as_deref())
        .map_err(|_| CatalogRepositoryError::Storage)?;
    product
        .set_price(stored_price(row.get("price"))?)
        .map_err(|_| CatalogRepositoryError::Storage)?;
    let variant_rows = sqlx::query(
        "SELECT id, name, sku, status, price FROM catalog_variants \
         WHERE tenant_id = $1 AND product_id = $2 ORDER BY id",
    )
    .bind(tenant_id.0)
    .bind(product_id.0)
    .fetch_all(&mut **transaction)
    .await
    .map_err(map_catalog_error)?;
    for variant_row in variant_rows {
        let variant_id = VariantId(variant_row.get("id"));
        let option_rows = sqlx::query(
            "SELECT option_name, option_value FROM catalog_variant_options \
             WHERE tenant_id = $1 AND variant_id = $2 ORDER BY option_name_key",
        )
        .bind(tenant_id.0)
        .bind(variant_id.0)
        .fetch_all(&mut **transaction)
        .await
        .map_err(map_catalog_error)?;
        let options = option_rows
            .into_iter()
            .map(|option_row| {
                VariantOption::new(
                    option_row.get::<String, _>("option_name").as_str(),
                    option_row.get::<String, _>("option_value").as_str(),
                )
            })
            .collect();
        let sku: String = variant_row.get("sku");
        let name: String = variant_row.get("name");
        let mut variant = ProductVariant::new(
            variant_id,
            &name,
            &sku,
            options,
            stored_price(variant_row.get("price"))?,
        )
        .map_err(|_| CatalogRepositoryError::Storage)?;
        if variant_row.get::<String, _>("status") == "archived" {
            variant.archive();
        }
        product
            .add_variant(variant)
            .map_err(|_| CatalogRepositoryError::Storage)?;
    }
    product.set_requires_height(row.get("requires_height"));
    product.set_package(stored_package(&row)?);
    match row.get::<String, _>("status").as_str() {
        "draft" => {}
        "active" => product
            .activate()
            .map_err(|_| CatalogRepositoryError::Storage)?,
        "archived" => product.archive(),
        _ => return Err(CatalogRepositoryError::Storage),
    }
    Ok(Some(product))
}

/// Peso e medidas nos tipos das colunas; todas `NULL` sem medidas.
#[derive(Default)]
struct PackageColumns {
    weight_grams: Option<i32>,
    height_cm: Option<i16>,
    width_cm: Option<i16>,
    length_cm: Option<i16>,
}

impl PackageColumns {
    fn new(package: Option<ProductPackage>) -> Result<Self, CatalogRepositoryError> {
        let Some(package) = package else {
            return Ok(Self::default());
        };
        let side = |value: u16| i16::try_from(value).map_err(|_| CatalogRepositoryError::Storage);
        Ok(Self {
            weight_grams: Some(
                i32::try_from(package.weight_grams())
                    .map_err(|_| CatalogRepositoryError::Storage)?,
            ),
            height_cm: Some(side(package.height_cm())?),
            width_cm: Some(side(package.width_cm())?),
            length_cm: Some(side(package.length_cm())?),
        })
    }
}

/// Lê as colunas `package_*`; o banco garante as quatro ou nenhuma.
fn stored_package(
    row: &sqlx::postgres::PgRow,
) -> Result<Option<ProductPackage>, CatalogRepositoryError> {
    let storage = |_| CatalogRepositoryError::Storage;
    let Some(weight_grams) = row
        .try_get::<Option<i32>, _>("package_weight_grams")
        .map_err(storage)?
    else {
        return Ok(None);
    };
    let side = |column| {
        row.try_get::<i16, _>(column)
            .map(i64::from)
            .map_err(|_| CatalogRepositoryError::Storage)
    };
    ProductPackage::new(
        weight_grams.into(),
        side("package_height_cm")?,
        side("package_width_cm")?,
        side("package_length_cm")?,
    )
    .map(Some)
    .map_err(|_| CatalogRepositoryError::Storage)
}

fn product_status_key(status: ProductStatus) -> &'static str {
    match status {
        ProductStatus::Draft => "draft",
        ProductStatus::Active => "active",
        ProductStatus::Archived => "archived",
    }
}

fn parse_product_status(status: &str) -> Result<ProductStatus, CatalogRepositoryError> {
    match status {
        "draft" => Ok(ProductStatus::Draft),
        "active" => Ok(ProductStatus::Active),
        "archived" => Ok(ProductStatus::Archived),
        _ => Err(CatalogRepositoryError::Storage),
    }
}

fn product_summary(
    row: &sqlx::postgres::PgRow,
) -> Result<CatalogProductSummary, CatalogRepositoryError> {
    Ok(CatalogProductSummary {
        id: ProductId(row.get("id")),
        name: row.get("name"),
        slug: row.get("slug"),
        description: row.get("description"),
        price: stored_price(row.get("price"))?,
        status: parse_product_status(row.get::<String, _>("status").as_str())?,
        requires_height: row.get("requires_height"),
        package: stored_package(row)?,
        variant_count: row.get::<i64, _>("variant_count") as u64,
        photo: product_photo(row)?,
    })
}

/// Lê as colunas `photo_content_type`, `photo_size_bytes` e `photo_updated_at` (RFC 3339).
fn product_photo(
    row: &sqlx::postgres::PgRow,
) -> Result<Option<PhotoMetadata>, CatalogRepositoryError> {
    let storage = |_| CatalogRepositoryError::Storage;
    let Some(content_type) = row
        .try_get::<Option<String>, _>("photo_content_type")
        .map_err(storage)?
    else {
        return Ok(None);
    };
    let size_bytes: i32 = row.try_get("photo_size_bytes").map_err(storage)?;
    Ok(Some(PhotoMetadata {
        format: PhotoFormat::from_content_type(&content_type)
            .ok_or(CatalogRepositoryError::Storage)?,
        size_bytes: u32::try_from(size_bytes).map_err(|_| CatalogRepositoryError::Storage)?,
        updated_at: row.try_get("photo_updated_at").map_err(storage)?,
    }))
}

fn stored_price(amount: Option<Decimal>) -> Result<Option<Price>, CatalogRepositoryError> {
    amount
        .map(Price::new)
        .transpose()
        .map_err(|_| CatalogRepositoryError::Storage)
}

fn map_domain_error(error: CatalogError) -> CatalogRepositoryError {
    match error {
        CatalogError::DuplicateSku => CatalogRepositoryError::DuplicateSku,
        CatalogError::DuplicateVariantCombination => {
            CatalogRepositoryError::DuplicateVariantCombination
        }
        CatalogError::ProductNeedsVariant => CatalogRepositoryError::ProductNeedsVariant,
        CatalogError::ProductNeedsPrice => CatalogRepositoryError::ProductNeedsPrice,
        CatalogError::ActiveVariantNeedsPrice => CatalogRepositoryError::ActiveVariantNeedsPrice,
        CatalogError::VariantNotFound => CatalogRepositoryError::NotFound,
        CatalogError::Validation | CatalogError::InvalidParent => {
            CatalogRepositoryError::Validation
        }
        CatalogError::CrossTenantReference => CatalogRepositoryError::NotFound,
    }
}

fn map_catalog_error(error: sqlx::Error) -> CatalogRepositoryError {
    match error
        .as_database_error()
        .and_then(|database_error| database_error.code())
        .as_deref()
    {
        Some("23505") => CatalogRepositoryError::Conflict,
        Some("23503") => CatalogRepositoryError::NotFound,
        _ => CatalogRepositoryError::Storage,
    }
}

fn map_variant_error(error: sqlx::Error) -> CatalogRepositoryError {
    if let Some(database_error) = error
        .as_database_error()
        .filter(|database_error| database_error.code().as_deref() == Some("23505"))
    {
        return match database_error.constraint() {
            Some("catalog_variants_tenant_sku_unique") => CatalogRepositoryError::DuplicateSku,
            Some("catalog_variants_product_options_unique") => {
                CatalogRepositoryError::DuplicateVariantCombination
            }
            _ => CatalogRepositoryError::Conflict,
        };
    }
    map_catalog_error(error)
}

fn map_category_delete_error(error: sqlx::Error) -> CatalogRepositoryError {
    if error
        .as_database_error()
        .and_then(|database_error| database_error.code())
        .as_deref()
        == Some("23503")
    {
        CatalogRepositoryError::Conflict
    } else {
        map_catalog_error(error)
    }
}

/// Peso e medidas por variante para a cotação de frete (ADR-039); sem medidas, fica de fora.
#[async_trait]
impl VariantPackageReader for PgCatalogRepository {
    async fn variant_packages(
        &self,
        tenant_id: TenantId,
        variant_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, PackageDimensions>, ShippingStorageError> {
        let rows = sqlx::query(
            "SELECT v.id, p.package_weight_grams, p.package_height_cm, p.package_width_cm, \
             p.package_length_cm \
             FROM catalog_variants v \
             JOIN catalog_products p ON p.tenant_id = v.tenant_id AND p.id = v.product_id \
             WHERE v.tenant_id = $1 AND v.id = ANY($2) AND p.package_weight_grams IS NOT NULL",
        )
        .bind(tenant_id.0)
        .bind(variant_ids)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "product packages could not be read");
            ShippingStorageError
        })?;
        let mut packages = HashMap::with_capacity(rows.len());
        for row in rows {
            let package = stored_package(&row).map_err(|_| ShippingStorageError)?;
            if let Some(package) = package {
                packages.insert(
                    row.get("id"),
                    PackageDimensions {
                        weight_grams: package.weight_grams(),
                        height_cm: package.height_cm(),
                        width_cm: package.width_cm(),
                        length_cm: package.length_cm(),
                    },
                );
            }
        }
        Ok(packages)
    }
}

/// Variante visível na vitrine, com o preço efetivo, para o carrinho (ADR-032).
pub(crate) struct PublicVariantRecord {
    pub product_id: Uuid,
    pub product_name: String,
    pub product_slug: String,
    pub variant_id: Uuid,
    pub variant_name: String,
    pub sku: String,
    pub price: rust_decimal::Decimal,
    pub requires_height: bool,
    pub options: Vec<VariantOption>,
}

/// Das variantes pedidas, as `active` de produtos `active` e publicados, com preço efetivo, e
/// cujo produto é o informado no par `(product_id, variant_id)`.
pub(crate) async fn public_variants_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    published_ids: &[Uuid],
    pairs: &[(Uuid, Uuid)],
) -> Result<Vec<PublicVariantRecord>, sqlx::Error> {
    let variant_ids: Vec<Uuid> = pairs.iter().map(|(_, variant)| *variant).collect();
    let rows = sqlx::query(
        "SELECT v.id, v.product_id, v.name, v.sku, COALESCE(v.price, p.price) AS price, \
         p.name AS product_name, p.slug AS product_slug, p.requires_height \
         FROM catalog_variants v \
         JOIN catalog_products p ON p.tenant_id = v.tenant_id AND p.id = v.product_id \
         WHERE v.tenant_id = $1 AND v.id = ANY($2) AND v.product_id = ANY($3) \
         AND v.status = 'active' AND p.status = 'active' \
         AND COALESCE(v.price, p.price) IS NOT NULL",
    )
    .bind(tenant_id.0)
    .bind(&variant_ids)
    .bind(published_ids)
    .fetch_all(&mut *connection)
    .await?;
    let mut options: HashMap<Uuid, Vec<VariantOption>> = HashMap::new();
    for row in sqlx::query(
        "SELECT variant_id, option_name, option_value FROM catalog_variant_options \
         WHERE tenant_id = $1 AND variant_id = ANY($2) ORDER BY option_name_key",
    )
    .bind(tenant_id.0)
    .bind(&variant_ids)
    .fetch_all(&mut *connection)
    .await?
    {
        options
            .entry(row.get("variant_id"))
            .or_default()
            .push(VariantOption::new(
                row.get("option_name"),
                row.get("option_value"),
            ));
    }
    Ok(rows
        .iter()
        .map(|row| {
            let variant_id: Uuid = row.get("id");
            PublicVariantRecord {
                product_id: row.get("product_id"),
                product_name: row.get("product_name"),
                requires_height: row.get("requires_height"),
                product_slug: row.get("product_slug"),
                variant_id,
                variant_name: row.get("name"),
                sku: row.get("sku"),
                price: row.get("price"),
                options: options.remove(&variant_id).unwrap_or_default(),
            }
        })
        .filter(|record| pairs.contains(&(record.product_id, record.variant_id)))
        .collect())
}
