use super::{
    Category, CategoryId, Product, ProductId, ProductStatus, ProductVariant, VariantId,
    VariantOption, VariantReference, VariantStatus,
    application::{CatalogProductSummary, CatalogRepository, CatalogRepositoryError},
};
use crate::identity::TenantId;
use async_trait::async_trait;
use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction};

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

/// Estado de uma variante do tenant, travada com `FOR SHARE` até o fim da transação para que
/// um arquivamento concorrente espere (porta de leitura para Product Engineering, ADR-021).
pub(crate) async fn variant_status_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
) -> Result<Option<VariantStatus>, sqlx::Error> {
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM catalog_variants WHERE tenant_id = $1 AND id = $2 FOR SHARE",
    )
    .bind(tenant_id.0)
    .bind(variant_id.0)
    .fetch_optional(&mut *connection)
    .await?;
    Ok(status.map(|status| {
        if status == "active" {
            VariantStatus::Active
        } else {
            VariantStatus::Archived
        }
    }))
}

/// Dados da variante usados pelo Costing (ADR-022): produto, SKU e estado, sem lock (leitura
/// para cálculo, research R2).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct VariantCostProfile {
    pub variant_id: VariantId,
    pub product_id: ProductId,
    pub sku: String,
    pub status: VariantStatus,
}

fn variant_status_from(status: &str) -> VariantStatus {
    if status == "active" {
        VariantStatus::Active
    } else {
        VariantStatus::Archived
    }
}

/// Perfil de custeio de uma variante do tenant (porta de leitura para Costing, ADR-022).
pub(crate) async fn variant_cost_profile_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_id: VariantId,
) -> Result<Option<VariantCostProfile>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT product_id, sku, status FROM catalog_variants WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.0)
    .bind(variant_id.0)
    .fetch_optional(&mut *connection)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(VariantCostProfile {
        variant_id,
        product_id: ProductId(row.try_get("product_id")?),
        sku: row.try_get("sku")?,
        status: variant_status_from(&row.try_get::<String, _>("status")?),
    }))
}

/// SKU e produto atuais das variantes do tenant, numa única consulta para a lista inteira
/// (porta de leitura para relatórios de outros contextos, ADR-025). Variante ou produto
/// arquivado aparece normalmente; id de outro tenant ou inexistente fica fora do mapa.
pub(crate) async fn variant_references_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    variant_ids: &[VariantId],
) -> Result<std::collections::HashMap<VariantId, VariantReference>, sqlx::Error> {
    let mut ids: Vec<uuid::Uuid> = variant_ids.iter().map(|id| id.0).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let rows = sqlx::query(
        "SELECT v.id, v.sku, v.product_id, p.name AS product_name FROM catalog_variants v \
         JOIN catalog_products p ON p.tenant_id = v.tenant_id AND p.id = v.product_id \
         WHERE v.tenant_id = $1 AND v.id = ANY($2)",
    )
    .bind(tenant_id.0)
    .bind(&ids)
    .fetch_all(&mut *connection)
    .await?;
    rows.iter()
        .map(|row| {
            let variant_id = VariantId(row.try_get("id")?);
            Ok((
                variant_id,
                VariantReference {
                    variant_id,
                    sku: row.try_get("sku")?,
                    product_id: ProductId(row.try_get("product_id")?),
                    product_name: row.try_get("product_name")?,
                },
            ))
        })
        .collect()
}

/// Variantes de um produto do tenant em ordem de criação (`created_at, id`), até `limit`
/// (porta de leitura para Costing, ADR-022); `None` quando o produto não existe no tenant.
pub(crate) async fn product_variants_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    product_id: ProductId,
    limit: usize,
) -> Result<Option<Vec<VariantCostProfile>>, sqlx::Error> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM catalog_products WHERE tenant_id = $1 AND id = $2)",
    )
    .bind(tenant_id.0)
    .bind(product_id.0)
    .fetch_one(&mut *connection)
    .await?;
    if !exists {
        return Ok(None);
    }
    let limit =
        i64::try_from(limit).map_err(|_| sqlx::Error::Protocol("invalid limit".to_owned()))?;
    let rows = sqlx::query(
        "SELECT id, sku, status FROM catalog_variants \
         WHERE tenant_id = $1 AND product_id = $2 ORDER BY created_at, id LIMIT $3",
    )
    .bind(tenant_id.0)
    .bind(product_id.0)
    .bind(limit)
    .fetch_all(&mut *connection)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(VariantCostProfile {
                variant_id: VariantId(row.try_get("id")?),
                product_id,
                sku: row.try_get("sku")?,
                status: variant_status_from(&row.try_get::<String, _>("status")?),
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map(Some)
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
            "SELECT v.id, v.product_id, v.sku, v.status, \
             COALESCE(array_agg(o.option_name ORDER BY o.option_name_key) \
               FILTER (WHERE o.variant_id IS NOT NULL), ARRAY[]::text[]) AS option_names, \
             COALESCE(array_agg(o.option_value ORDER BY o.option_name_key) \
               FILTER (WHERE o.variant_id IS NOT NULL), ARRAY[]::text[]) AS option_values \
             FROM catalog_variants v \
             LEFT JOIN catalog_variant_options o \
               ON o.tenant_id = v.tenant_id AND o.variant_id = v.id \
             WHERE v.tenant_id = $1 AND v.product_id = $2 \
             GROUP BY v.id \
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
                let options = names
                    .iter()
                    .zip(values.iter())
                    .map(|(name, value)| VariantOption::new(name, value))
                    .collect();
                let status = match row.get::<String, _>("status").as_str() {
                    "active" => VariantStatus::Active,
                    "archived" => VariantStatus::Archived,
                    _ => return Err(CatalogRepositoryError::Storage),
                };
                Ok(super::application::CatalogVariantSummary {
                    id: VariantId(row.get("id")),
                    product_id: ProductId(row.get("product_id")),
                    sku: row.get("sku"),
                    options,
                    status,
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
            "SELECT p.id, p.name, p.slug, p.status, \
             COUNT(v.id) FILTER (WHERE v.status = 'active') AS variant_count \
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
            "SELECT p.id, p.name, p.slug, p.status, \
             COUNT(v.id) FILTER (WHERE v.status = 'active') AS variant_count \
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

    async fn create_product(&self, product: Product) -> Result<(), CatalogRepositoryError> {
        sqlx::query(
            "INSERT INTO catalog_products (id, tenant_id, name, slug, status) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(product.id().0)
        .bind(product.tenant_id().0)
        .bind(product.name())
        .bind(product.slug())
        .bind(product_status_key(product.status()))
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
    ) -> Result<(), CatalogRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)?;
        sqlx::query(
            "INSERT INTO catalog_variants \
             (id, tenant_id, product_id, sku, option_signature) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(variant.id().0)
        .bind(tenant_id.0)
        .bind(product_id.0)
        .bind(variant.sku())
        .bind(variant.option_signature())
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
    ) -> Result<(), CatalogRepositoryError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|_| CatalogRepositoryError::Storage)?;
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM catalog_variants \
             WHERE tenant_id = $1 AND product_id = $2 AND id = $3 FOR UPDATE)",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .bind(variant.id().0)
        .fetch_one(&mut *transaction)
        .await
        .map_err(map_catalog_error)?;
        if !exists {
            return Err(CatalogRepositoryError::NotFound);
        }
        sqlx::query(
            "UPDATE catalog_variants SET sku = $4, option_signature = $5, updated_at = now() \
             WHERE tenant_id = $1 AND product_id = $2 AND id = $3",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .bind(variant.id().0)
        .bind(variant.sku())
        .bind(variant.option_signature())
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
        name: String,
        slug: Option<String>,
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
            .rename(&name)
            .map_err(|_| CatalogRepositoryError::Validation)?;
        if let Some(slug) = slug {
            product
                .set_slug(&slug)
                .map_err(|_| CatalogRepositoryError::Validation)?;
        }
        sqlx::query(
            "UPDATE catalog_products SET name = $3, slug = $4, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(product_id.0)
        .bind(product.name())
        .bind(product.slug())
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
        product
            .activate()
            .map_err(|_| CatalogRepositoryError::ProductNeedsVariant)?;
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

async fn load_product(
    transaction: &mut Transaction<'_, Postgres>,
    tenant_id: TenantId,
    product_id: ProductId,
) -> Result<Option<Product>, CatalogRepositoryError> {
    let Some(row) = sqlx::query(
        "SELECT name, slug, status FROM catalog_products \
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
    let variant_rows = sqlx::query(
        "SELECT id, sku, status FROM catalog_variants \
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
        let mut variant = ProductVariant::new(variant_id, &sku, options)
            .map_err(|_| CatalogRepositoryError::Storage)?;
        if variant_row.get::<String, _>("status") == "archived" {
            variant.archive();
        }
        product
            .add_variant(variant)
            .map_err(|_| CatalogRepositoryError::Storage)?;
    }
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
        status: parse_product_status(row.get::<String, _>("status").as_str())?,
        variant_count: row.get::<i64, _>("variant_count") as u64,
    })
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
