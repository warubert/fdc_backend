use super::{
    Material, MaterialCategory, MaterialCategoryId, MaterialId, MaterialStatus, MaterialUnitCost,
    MaterialsError, UnitConversion, UnitDimension, UnitOfMeasure,
};
use crate::identity::{
    Permission, TenantId,
    application::{AuthenticatedSession, IdentityError, IdentityService},
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialCategorySummary {
    pub id: MaterialCategoryId,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialSummary {
    pub id: MaterialId,
    pub name: String,
    pub category_id: MaterialCategoryId,
    pub category_name: String,
    pub base_unit: UnitOfMeasure,
    pub status: MaterialStatus,
    /// Custo unitário em BRL por unidade-base (ADR-027); `None` enquanto não houver custo.
    pub unit_cost: Option<MaterialUnitCost>,
    /// Instante UTC da última alteração do custo, em RFC 3339.
    pub unit_cost_updated_at: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialDetails {
    pub material: MaterialSummary,
    pub conversions: Vec<UnitConversion>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum MaterialsApplicationError {
    #[error("materials input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("materials permission is required")]
    Forbidden,
    #[error("materials resource was not found")]
    NotFound,
    #[error("materials operation conflicts with current state")]
    Conflict,
    #[error("materials storage is unavailable")]
    Storage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum MaterialsRepositoryError {
    #[error("materials repository operation failed")]
    Storage,
    #[error("materials resource already exists or is in use")]
    Conflict,
    #[error("materials resource was not found")]
    NotFound,
}

#[async_trait]
pub trait MaterialsRepository: Send + Sync {
    async fn list_categories(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MaterialCategorySummary>, MaterialsRepositoryError>;
    async fn get_category(
        &self,
        tenant_id: TenantId,
        category_id: MaterialCategoryId,
    ) -> Result<MaterialCategory, MaterialsRepositoryError>;
    async fn create_category(
        &self,
        category: MaterialCategory,
    ) -> Result<(), MaterialsRepositoryError>;
    async fn update_category(
        &self,
        tenant_id: TenantId,
        category_id: MaterialCategoryId,
        name: &str,
    ) -> Result<(), MaterialsRepositoryError>;
    async fn delete_category(
        &self,
        tenant_id: TenantId,
        category_id: MaterialCategoryId,
    ) -> Result<(), MaterialsRepositoryError>;
    async fn list_materials(
        &self,
        tenant_id: TenantId,
        status: Option<MaterialStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MaterialSummary>, MaterialsRepositoryError>;
    async fn get_material_summary(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
    ) -> Result<MaterialSummary, MaterialsRepositoryError>;
    /// Define ou limpa o custo unitário do material, carimbando o instante da alteração.
    async fn set_material_unit_cost(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        unit_cost: Option<MaterialUnitCost>,
    ) -> Result<(), MaterialsRepositoryError>;
    async fn get_material(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
    ) -> Result<Material, MaterialsRepositoryError>;
    async fn create_material(&self, material: Material) -> Result<(), MaterialsRepositoryError>;
    async fn update_material(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        name: &str,
        category_id: MaterialCategoryId,
    ) -> Result<(), MaterialsRepositoryError>;
    async fn set_material_status(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        status: MaterialStatus,
    ) -> Result<(), MaterialsRepositoryError>;
    async fn create_conversion(
        &self,
        tenant_id: TenantId,
        conversion: &UnitConversion,
    ) -> Result<(), MaterialsRepositoryError>;
    async fn delete_conversion(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        unit: UnitOfMeasure,
    ) -> Result<(), MaterialsRepositoryError>;
}

#[derive(Clone)]
pub struct MaterialsService {
    identity: IdentityService,
    repository: Arc<dyn MaterialsRepository>,
}

impl MaterialsService {
    pub fn new(identity: IdentityService, repository: Arc<dyn MaterialsRepository>) -> Self {
        Self {
            identity,
            repository,
        }
    }

    pub async fn list_units(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<Vec<UnitOfMeasure>, MaterialsApplicationError> {
        self.require_read(actor).await?;
        Ok(UnitOfMeasure::ALL.to_vec())
    }

    pub async fn list_categories(
        &self,
        actor: &AuthenticatedSession,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MaterialCategorySummary>, MaterialsApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        validate_page(limit, offset)?;
        self.repository
            .list_categories(tenant_id, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn create_category(
        &self,
        actor: &AuthenticatedSession,
        name: &str,
    ) -> Result<MaterialCategorySummary, MaterialsApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let category = MaterialCategory::new(MaterialCategoryId(Uuid::new_v4()), tenant_id, name)
            .map_err(map_domain_error)?;
        self.repository
            .create_category(category.clone())
            .await
            .map_err(map_repository_error)?;
        Ok(MaterialCategorySummary {
            id: category.id(),
            name: category.name().to_owned(),
        })
    }

    pub async fn update_category(
        &self,
        actor: &AuthenticatedSession,
        category_id: MaterialCategoryId,
        name: &str,
    ) -> Result<(), MaterialsApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let mut category = self
            .repository
            .get_category(tenant_id, category_id)
            .await
            .map_err(map_repository_error)?;
        category.rename(name).map_err(map_domain_error)?;
        self.repository
            .update_category(tenant_id, category_id, category.name())
            .await
            .map_err(map_repository_error)
    }

    pub async fn delete_category(
        &self,
        actor: &AuthenticatedSession,
        category_id: MaterialCategoryId,
    ) -> Result<(), MaterialsApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        self.repository
            .delete_category(tenant_id, category_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_materials(
        &self,
        actor: &AuthenticatedSession,
        status: Option<MaterialStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MaterialSummary>, MaterialsApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        validate_page(limit, offset)?;
        self.repository
            .list_materials(tenant_id, status, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn get_material(
        &self,
        actor: &AuthenticatedSession,
        material_id: MaterialId,
    ) -> Result<MaterialDetails, MaterialsApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        self.material_details(tenant_id, material_id).await
    }

    pub async fn create_material(
        &self,
        actor: &AuthenticatedSession,
        name: String,
        category_id: MaterialCategoryId,
        base_unit: UnitOfMeasure,
    ) -> Result<MaterialId, MaterialsApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let category = self
            .repository
            .get_category(tenant_id, category_id)
            .await
            .map_err(map_repository_error)?;
        let material = Material::new(
            MaterialId(Uuid::new_v4()),
            tenant_id,
            name,
            &category,
            base_unit,
        )
        .map_err(map_domain_error)?;
        let material_id = material.id();
        self.repository
            .create_material(material)
            .await
            .map_err(map_repository_error)?;
        Ok(material_id)
    }

    pub async fn update_material(
        &self,
        actor: &AuthenticatedSession,
        material_id: MaterialId,
        name: &str,
        category_id: MaterialCategoryId,
    ) -> Result<(), MaterialsApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let mut material = self
            .repository
            .get_material(tenant_id, material_id)
            .await
            .map_err(map_repository_error)?;
        let category = self
            .repository
            .get_category(tenant_id, category_id)
            .await
            .map_err(map_repository_error)?;
        material.update(name, &category).map_err(map_domain_error)?;
        self.repository
            .update_material(tenant_id, material_id, material.name(), category_id)
            .await
            .map_err(map_repository_error)
    }

    /// Edição manual do custo unitário (ADR-027): exige `materials.manage`; `None` limpa o custo.
    pub async fn set_material_unit_cost(
        &self,
        actor: &AuthenticatedSession,
        material_id: MaterialId,
        unit_cost: Option<Decimal>,
    ) -> Result<(), MaterialsApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let unit_cost = unit_cost
            .map(MaterialUnitCost::new)
            .transpose()
            .map_err(map_domain_error)?;
        self.repository
            .set_material_unit_cost(tenant_id, material_id, unit_cost)
            .await
            .map_err(map_repository_error)
    }

    pub async fn set_material_status(
        &self,
        actor: &AuthenticatedSession,
        material_id: MaterialId,
        status: MaterialStatus,
    ) -> Result<(), MaterialsApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        self.repository
            .set_material_status(tenant_id, material_id, status)
            .await
            .map_err(map_repository_error)
    }

    pub async fn add_conversion(
        &self,
        actor: &AuthenticatedSession,
        material_id: MaterialId,
        unit: UnitOfMeasure,
    ) -> Result<UnitConversion, MaterialsApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        let mut material = self
            .repository
            .get_material(tenant_id, material_id)
            .await
            .map_err(map_repository_error)?;
        let conversion = material.allow_conversion(unit).map_err(map_domain_error)?;
        self.repository
            .create_conversion(tenant_id, &conversion)
            .await
            .map_err(map_repository_error)?;
        Ok(conversion)
    }

    pub async fn delete_conversion(
        &self,
        actor: &AuthenticatedSession,
        material_id: MaterialId,
        unit: UnitOfMeasure,
    ) -> Result<(), MaterialsApplicationError> {
        let tenant_id = self.require_manage(actor).await?;
        if unit
            == self
                .repository
                .get_material(tenant_id, material_id)
                .await
                .map_err(map_repository_error)?
                .base_unit()
        {
            return Err(MaterialsApplicationError::Conflict);
        }
        self.repository
            .delete_conversion(tenant_id, material_id, unit)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_conversions(
        &self,
        actor: &AuthenticatedSession,
        material_id: MaterialId,
    ) -> Result<Vec<UnitConversion>, MaterialsApplicationError> {
        let tenant_id = self.require_read(actor).await?;
        Ok(self
            .repository
            .get_material(tenant_id, material_id)
            .await
            .map_err(map_repository_error)?
            .conversions()
            .to_vec())
    }

    pub(crate) async fn material_for_inventory(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
    ) -> Result<Material, MaterialsApplicationError> {
        self.repository
            .get_material(tenant_id, material_id)
            .await
            .map_err(map_repository_error)
    }

    async fn material_details(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
    ) -> Result<MaterialDetails, MaterialsApplicationError> {
        let material = self
            .repository
            .get_material(tenant_id, material_id)
            .await
            .map_err(map_repository_error)?;
        let summary = self
            .repository
            .get_material_summary(tenant_id, material_id)
            .await
            .map_err(map_repository_error)?;
        Ok(MaterialDetails {
            material: summary,
            conversions: material.conversions().to_vec(),
        })
    }

    async fn require_read(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, MaterialsApplicationError> {
        self.identity
            .require_permission(actor, Permission::MaterialsRead)
            .await
            .map_err(map_identity_error)
    }

    async fn require_manage(
        &self,
        actor: &AuthenticatedSession,
    ) -> Result<TenantId, MaterialsApplicationError> {
        self.identity
            .require_permission(actor, Permission::MaterialsManage)
            .await
            .map_err(map_identity_error)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialUnitSummary {
    pub unit: UnitOfMeasure,
    pub dimension: UnitDimension,
    pub factor_to_reference: rust_decimal::Decimal,
}

impl From<UnitOfMeasure> for MaterialUnitSummary {
    fn from(unit: UnitOfMeasure) -> Self {
        Self {
            unit,
            dimension: unit.dimension(),
            factor_to_reference: unit.factor_to_reference(),
        }
    }
}

fn validate_page(limit: u32, offset: u32) -> Result<(), MaterialsApplicationError> {
    if !crate::application::is_valid_page(limit, offset) {
        return Err(MaterialsApplicationError::Validation);
    }
    Ok(())
}

fn map_identity_error(error: IdentityError) -> MaterialsApplicationError {
    match error {
        IdentityError::Unauthenticated => MaterialsApplicationError::Unauthenticated,
        IdentityError::Forbidden => MaterialsApplicationError::Forbidden,
        IdentityError::Validation => MaterialsApplicationError::Validation,
        IdentityError::Conflict => MaterialsApplicationError::Conflict,
        IdentityError::Unavailable | IdentityError::Internal => MaterialsApplicationError::Storage,
    }
}

fn map_domain_error(error: MaterialsError) -> MaterialsApplicationError {
    match error {
        MaterialsError::Validation
        | MaterialsError::IncompatibleUnits
        | MaterialsError::Precision => MaterialsApplicationError::Validation,
        MaterialsError::CrossTenantReference | MaterialsError::ConversionNotAllowed => {
            MaterialsApplicationError::NotFound
        }
        MaterialsError::DuplicateConversion => MaterialsApplicationError::Conflict,
    }
}

fn map_repository_error(error: MaterialsRepositoryError) -> MaterialsApplicationError {
    match error {
        MaterialsRepositoryError::Storage => MaterialsApplicationError::Storage,
        MaterialsRepositoryError::Conflict => MaterialsApplicationError::Conflict,
        MaterialsRepositoryError::NotFound => MaterialsApplicationError::NotFound,
    }
}
