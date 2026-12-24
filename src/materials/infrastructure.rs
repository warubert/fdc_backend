use super::{
    Material, MaterialCategory, MaterialCategoryId, MaterialId, MaterialReference, MaterialStatus,
    UnitConversion, UnitOfMeasure,
    application::{
        MaterialCategorySummary, MaterialSummary, MaterialsRepository, MaterialsRepositoryError,
    },
};
use crate::identity::TenantId;
use async_trait::async_trait;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};

#[derive(Clone)]
pub struct PgMaterialsRepository {
    pool: PgPool,
}

impl PgMaterialsRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn load_category(
        &self,
        tenant_id: TenantId,
        category_id: MaterialCategoryId,
    ) -> Result<MaterialCategory, MaterialsRepositoryError> {
        let row = sqlx::query(
            "SELECT id, name FROM materials_categories WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(category_id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_database_error)?
        .ok_or(MaterialsRepositoryError::NotFound)?;
        parse_category(row, tenant_id)
    }

    async fn load_material(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
    ) -> Result<Material, MaterialsRepositoryError> {
        let row = sqlx::query(
            "SELECT m.id, m.name, m.category_id, m.base_unit_code, m.status, \
             c.name AS category_name FROM materials m \
             JOIN materials_categories c \
               ON c.tenant_id = m.tenant_id AND c.id = m.category_id \
             WHERE m.tenant_id = $1 AND m.id = $2",
        )
        .bind(tenant_id.0)
        .bind(material_id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_database_error)?
        .ok_or(MaterialsRepositoryError::NotFound)?;

        let category = MaterialCategory::new(
            MaterialCategoryId(row.get("category_id")),
            tenant_id,
            row.get::<String, _>("category_name").as_str(),
        )
        .map_err(|_| MaterialsRepositoryError::Storage)?;
        let base_unit = parse_unit(&row.get::<String, _>("base_unit_code"))?;
        let mut material = Material::new(
            MaterialId(row.get("id")),
            tenant_id,
            row.get("name"),
            &category,
            base_unit,
        )
        .map_err(|_| MaterialsRepositoryError::Storage)?;
        match row.get::<String, _>("status").as_str() {
            "active" => material.activate(),
            "inactive" => material.deactivate(),
            _ => return Err(MaterialsRepositoryError::Storage),
        }

        let conversions = sqlx::query(
            "SELECT unit_code FROM materials_unit_conversions \
             WHERE tenant_id = $1 AND material_id = $2 AND NOT is_base \
             ORDER BY unit_code",
        )
        .bind(tenant_id.0)
        .bind(material_id.0)
        .fetch_all(&self.pool)
        .await
        .map_err(map_database_error)?;
        for conversion_row in conversions {
            let unit = parse_unit(&conversion_row.get::<String, _>("unit_code"))?;
            material
                .allow_conversion(unit)
                .map_err(|_| MaterialsRepositoryError::Storage)?;
        }
        Ok(material)
    }
}

pub(crate) async fn lock_material_active_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    material_id: MaterialId,
) -> Result<Option<bool>, sqlx::Error> {
    sqlx::query_scalar::<_, String>(
        "SELECT status FROM materials WHERE tenant_id = $1 AND id = $2 FOR SHARE",
    )
    .bind(tenant_id.0)
    .bind(material_id.0)
    .fetch_optional(&mut *connection)
    .await
    .map(|status| status.map(|status| status == "active"))
}

/// Unidades-base dos materiais do tenant (porta de leitura para Costing, ADR-022; a unidade-base
/// é imutável, ADR-007). Materiais de outro tenant não aparecem no mapa.
pub(crate) async fn material_base_units_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    material_ids: &[MaterialId],
) -> Result<std::collections::HashMap<MaterialId, UnitOfMeasure>, sqlx::Error> {
    let ids: Vec<uuid::Uuid> = material_ids.iter().map(|id| id.0).collect();
    let rows = sqlx::query(
        "SELECT id, base_unit_code FROM materials WHERE tenant_id = $1 AND id = ANY($2)",
    )
    .bind(tenant_id.0)
    .bind(&ids)
    .fetch_all(&mut *connection)
    .await?;
    rows.iter()
        .map(|row| {
            let code: String = row.try_get("base_unit_code")?;
            let unit = UnitOfMeasure::from_code(&code)
                .ok_or_else(|| sqlx::Error::Protocol("unknown material base unit".to_owned()))?;
            Ok((MaterialId(row.try_get("id")?), unit))
        })
        .collect()
}

/// Nome e unidade-base atuais dos materiais do tenant, numa única consulta para a lista
/// inteira (porta de leitura para relatórios de outros contextos, ADR-025). Material inativo
/// aparece normalmente; id de outro tenant ou inexistente fica fora do mapa.
pub(crate) async fn material_references_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    material_ids: &[MaterialId],
) -> Result<std::collections::HashMap<MaterialId, MaterialReference>, sqlx::Error> {
    let mut ids: Vec<uuid::Uuid> = material_ids.iter().map(|id| id.0).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let rows = sqlx::query(
        "SELECT id, name, base_unit_code FROM materials WHERE tenant_id = $1 AND id = ANY($2)",
    )
    .bind(tenant_id.0)
    .bind(&ids)
    .fetch_all(&mut *connection)
    .await?;
    rows.iter()
        .map(|row| {
            let material_id = MaterialId(row.try_get("id")?);
            let code: String = row.try_get("base_unit_code")?;
            let base_unit = UnitOfMeasure::from_code(&code)
                .ok_or_else(|| sqlx::Error::Protocol("unknown material base unit".to_owned()))?;
            Ok((
                material_id,
                MaterialReference {
                    material_id,
                    name: row.try_get("name")?,
                    base_unit,
                },
            ))
        })
        .collect()
}

/// Situação de um material para uma unidade pedida: ativo, unidade-base e se a unidade é a
/// base ou uma conversão habilitada.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MaterialUnitProfile {
    pub active: bool,
    pub base_unit: UnitOfMeasure,
    pub unit_allowed: bool,
}

/// Perfil do material do tenant para a unidade, com a linha do material travada com
/// `FOR SHARE` até o fim da transação (porta de leitura para Product Engineering, ADR-021).
pub(crate) async fn material_unit_profile_on_connection(
    connection: &mut PgConnection,
    tenant_id: TenantId,
    material_id: MaterialId,
    unit: UnitOfMeasure,
) -> Result<Option<MaterialUnitProfile>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT m.status, m.base_unit_code, EXISTS ( \
             SELECT 1 FROM materials_unit_conversions c \
             WHERE c.tenant_id = m.tenant_id AND c.material_id = m.id AND c.unit_code = $3 \
         ) AS unit_allowed \
         FROM materials m WHERE m.tenant_id = $1 AND m.id = $2 FOR SHARE OF m",
    )
    .bind(tenant_id.0)
    .bind(material_id.0)
    .bind(unit.code())
    .fetch_optional(&mut *connection)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let base_unit_code: String = row.try_get("base_unit_code")?;
    let base_unit = UnitOfMeasure::from_code(&base_unit_code)
        .ok_or_else(|| sqlx::Error::Protocol("unknown material base unit".to_owned()))?;
    Ok(Some(MaterialUnitProfile {
        active: row.try_get::<String, _>("status")? == "active",
        base_unit,
        unit_allowed: row.try_get("unit_allowed")?,
    }))
}

#[async_trait]
impl MaterialsRepository for PgMaterialsRepository {
    async fn list_categories(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MaterialCategorySummary>, MaterialsRepositoryError> {
        let rows = sqlx::query(
            "SELECT id, name FROM materials_categories WHERE tenant_id = $1 \
             ORDER BY lower(name), id LIMIT $2 OFFSET $3",
        )
        .bind(tenant_id.0)
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_database_error)?;
        rows.into_iter()
            .map(|row| {
                Ok(MaterialCategorySummary {
                    id: MaterialCategoryId(row.get("id")),
                    name: row.get("name"),
                })
            })
            .collect()
    }

    async fn get_category(
        &self,
        tenant_id: TenantId,
        category_id: MaterialCategoryId,
    ) -> Result<MaterialCategory, MaterialsRepositoryError> {
        self.load_category(tenant_id, category_id).await
    }

    async fn create_category(
        &self,
        category: MaterialCategory,
    ) -> Result<(), MaterialsRepositoryError> {
        sqlx::query("INSERT INTO materials_categories (id, tenant_id, name) VALUES ($1, $2, $3)")
            .bind(category.id().0)
            .bind(category.tenant_id().0)
            .bind(category.name())
            .execute(&self.pool)
            .await
            .map_err(map_database_error)?;
        Ok(())
    }

    async fn update_category(
        &self,
        tenant_id: TenantId,
        category_id: MaterialCategoryId,
        name: &str,
    ) -> Result<(), MaterialsRepositoryError> {
        let result = sqlx::query(
            "UPDATE materials_categories SET name = $3, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(category_id.0)
        .bind(name)
        .execute(&self.pool)
        .await
        .map_err(map_database_error)?;
        ensure_updated(result.rows_affected())
    }

    async fn delete_category(
        &self,
        tenant_id: TenantId,
        category_id: MaterialCategoryId,
    ) -> Result<(), MaterialsRepositoryError> {
        let result =
            sqlx::query("DELETE FROM materials_categories WHERE tenant_id = $1 AND id = $2")
                .bind(tenant_id.0)
                .bind(category_id.0)
                .execute(&self.pool)
                .await
                .map_err(map_database_error)?;
        ensure_updated(result.rows_affected())
    }

    async fn list_materials(
        &self,
        tenant_id: TenantId,
        status: Option<MaterialStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MaterialSummary>, MaterialsRepositoryError> {
        let rows = sqlx::query(
            "SELECT m.id, m.name, m.category_id, c.name AS category_name, \
             m.base_unit_code, m.status FROM materials m \
             JOIN materials_categories c \
               ON c.tenant_id = m.tenant_id AND c.id = m.category_id \
             WHERE m.tenant_id = $1 AND ($2::text IS NULL OR m.status = $2) \
             ORDER BY lower(m.name), m.id LIMIT $3 OFFSET $4",
        )
        .bind(tenant_id.0)
        .bind(status.map(status_key))
        .bind(i64::from(limit))
        .bind(i64::from(offset))
        .fetch_all(&self.pool)
        .await
        .map_err(map_database_error)?;
        rows.into_iter().map(parse_material_summary).collect()
    }

    async fn get_material(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
    ) -> Result<Material, MaterialsRepositoryError> {
        self.load_material(tenant_id, material_id).await
    }

    async fn create_material(&self, material: Material) -> Result<(), MaterialsRepositoryError> {
        sqlx::query(
            "INSERT INTO materials \
             (id, tenant_id, category_id, name, status, base_unit_code, unit_dimension) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(material.id().0)
        .bind(material.tenant_id().0)
        .bind(material.category_id().0)
        .bind(material.name())
        .bind(status_key(material.status()))
        .bind(material.base_unit().code())
        .bind(material.base_unit().dimension().key())
        .execute(&self.pool)
        .await
        .map_err(map_database_error)?;
        Ok(())
    }

    async fn update_material(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        name: &str,
        category_id: MaterialCategoryId,
    ) -> Result<(), MaterialsRepositoryError> {
        let result = sqlx::query(
            "UPDATE materials SET name = $3, category_id = $4, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(material_id.0)
        .bind(name)
        .bind(category_id.0)
        .execute(&self.pool)
        .await
        .map_err(map_database_error)?;
        ensure_updated(result.rows_affected())
    }

    async fn set_material_status(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        status: MaterialStatus,
    ) -> Result<(), MaterialsRepositoryError> {
        let result = sqlx::query(
            "UPDATE materials SET status = $3, updated_at = now() \
             WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.0)
        .bind(material_id.0)
        .bind(status_key(status))
        .execute(&self.pool)
        .await
        .map_err(map_database_error)?;
        ensure_updated(result.rows_affected())
    }

    async fn create_conversion(
        &self,
        tenant_id: TenantId,
        conversion: &UnitConversion,
    ) -> Result<(), MaterialsRepositoryError> {
        sqlx::query(
            "INSERT INTO materials_unit_conversions \
             (tenant_id, material_id, unit_code, unit_dimension, base_unit_code) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(tenant_id.0)
        .bind(conversion.material_id().0)
        .bind(conversion.unit().code())
        .bind(conversion.unit().dimension().key())
        .bind(conversion.base_unit().code())
        .execute(&self.pool)
        .await
        .map_err(map_database_error)?;
        Ok(())
    }

    async fn delete_conversion(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        unit: UnitOfMeasure,
    ) -> Result<(), MaterialsRepositoryError> {
        let result = sqlx::query(
            "DELETE FROM materials_unit_conversions \
             WHERE tenant_id = $1 AND material_id = $2 AND unit_code = $3 AND NOT is_base",
        )
        .bind(tenant_id.0)
        .bind(material_id.0)
        .bind(unit.code())
        .execute(&self.pool)
        .await
        .map_err(map_database_error)?;
        ensure_updated(result.rows_affected())
    }
}

fn parse_category(
    row: PgRow,
    tenant_id: TenantId,
) -> Result<MaterialCategory, MaterialsRepositoryError> {
    MaterialCategory::new(
        MaterialCategoryId(row.get("id")),
        tenant_id,
        row.get::<String, _>("name").as_str(),
    )
    .map_err(|_| MaterialsRepositoryError::Storage)
}

fn parse_material_summary(row: PgRow) -> Result<MaterialSummary, MaterialsRepositoryError> {
    let status = parse_status(&row.get::<String, _>("status"))?;
    Ok(MaterialSummary {
        id: MaterialId(row.get("id")),
        name: row.get("name"),
        category_id: MaterialCategoryId(row.get("category_id")),
        category_name: row.get("category_name"),
        base_unit: parse_unit(&row.get::<String, _>("base_unit_code"))?,
        status,
    })
}

fn parse_unit(code: &str) -> Result<UnitOfMeasure, MaterialsRepositoryError> {
    UnitOfMeasure::from_code(code).ok_or(MaterialsRepositoryError::Storage)
}

fn parse_status(status: &str) -> Result<MaterialStatus, MaterialsRepositoryError> {
    match status {
        "active" => Ok(MaterialStatus::Active),
        "inactive" => Ok(MaterialStatus::Inactive),
        _ => Err(MaterialsRepositoryError::Storage),
    }
}

fn status_key(status: MaterialStatus) -> &'static str {
    match status {
        MaterialStatus::Active => "active",
        MaterialStatus::Inactive => "inactive",
    }
}

fn ensure_updated(rows_affected: u64) -> Result<(), MaterialsRepositoryError> {
    if rows_affected == 0 {
        Err(MaterialsRepositoryError::NotFound)
    } else {
        Ok(())
    }
}

fn map_database_error(error: sqlx::Error) -> MaterialsRepositoryError {
    match error
        .as_database_error()
        .and_then(|database_error| database_error.code())
        .as_deref()
    {
        Some("23505" | "23503" | "23514") => MaterialsRepositoryError::Conflict,
        _ => MaterialsRepositoryError::Storage,
    }
}
