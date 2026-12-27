use super::{
    CatalogError, Category, CategoryId, Price, Product, ProductId, ProductStatus, ProductVariant,
    VariantId, VariantOption, VariantStatus,
};
use crate::identity::{
    Permission, TenantId,
    application::{AuthenticatedSession, IdentityError, IdentityService},
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use thiserror::Error;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogProductSummary {
    pub id: ProductId,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub price: Option<Price>,
    pub status: ProductStatus,
    pub variant_count: u64,
}

/// Dados de criação e substituição completa do produto.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductInput<'a> {
    pub name: &'a str,
    pub slug: Option<&'a str>,
    pub description: Option<&'a str>,
    pub price: Option<Decimal>,
}

/// Alteração validada do produto, aplicada pelo repositório sobre o agregado bloqueado.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductChanges {
    pub name: String,
    pub slug: Option<String>,
    pub description: Option<String>,
    pub price: Option<Price>,
}

/// Dados de criação e substituição completa da variante.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VariantInput<'a> {
    pub name: &'a str,
    pub sku: &'a str,
    pub options: Vec<VariantOption>,
    pub price: Option<Decimal>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogCategorySummary {
    pub id: CategoryId,
    pub name: String,
    pub slug: String,
    pub parent_category_id: Option<CategoryId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogVariantSummary {
    pub id: VariantId,
    pub product_id: ProductId,
    pub name: String,
    pub sku: String,
    pub options: Vec<VariantOption>,
    pub price: Option<Price>,
    /// Preço da variante ou, sem ele, o do produto.
    pub effective_price: Option<Price>,
    pub status: VariantStatus,
    /// Saldo atual no Inventory; o repositório do Catalog devolve 0 e o serviço preenche.
    pub stock_quantity: i64,
}

/// Leitura em lote do saldo das variantes, implementada pelo Inventory (ADR-027, ciclo R4).
/// Variante sem saldo registrado fica fora do mapa e vale 0.
#[async_trait]
pub trait VariantStockReader: Send + Sync {
    async fn stock_quantities(
        &self,
        tenant_id: TenantId,
        variant_ids: &[VariantId],
    ) -> Result<HashMap<VariantId, i64>, CatalogRepositoryError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum CatalogApplicationError {
    #[error("catalog input is invalid")]
    Validation,
    #[error("authentication is required")]
    Unauthenticated,
    #[error("catalog permission is required")]
    Forbidden,
    #[error("catalog resource was not found")]
    NotFound,
    #[error("catalog operation conflicts with current state")]
    Conflict,
    #[error("variant SKU already exists in the tenant")]
    DuplicateSku,
    #[error("variant option combination already exists in the product")]
    DuplicateVariantCombination,
    #[error("every active variant needs an effective price before activation")]
    ProductNeedsPrice,
    #[error("an active product cannot have an active variant without effective price")]
    ActiveVariantNeedsPrice,
    #[error("catalog storage is unavailable")]
    Storage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum CatalogRepositoryError {
    #[error("catalog repository operation failed")]
    Storage,
    #[error("catalog resource already exists")]
    Conflict,
    #[error("catalog resource was not found")]
    NotFound,
    #[error("catalog input is invalid")]
    Validation,
    #[error("product requires at least one variant before activation")]
    ProductNeedsVariant,
    #[error("variant SKU already exists")]
    DuplicateSku,
    #[error("variant option combination already exists")]
    DuplicateVariantCombination,
    #[error("every active variant needs an effective price before activation")]
    ProductNeedsPrice,
    #[error("an active product cannot have an active variant without effective price")]
    ActiveVariantNeedsPrice,
}

#[async_trait]
pub trait CatalogRepository: Send + Sync {
    async fn list_categories(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CatalogCategorySummary>, CatalogRepositoryError>;
    async fn list_variants(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CatalogVariantSummary>, CatalogRepositoryError>;
    async fn get_product(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<CatalogProductSummary, CatalogRepositoryError>;
    /// Returns every category assigned to the product, ordered by
    /// `lower(name)` and then by `id`. Fails with `NotFound` when the product
    /// does not exist in the tenant.
    async fn list_product_categories(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<Vec<CatalogCategorySummary>, CatalogRepositoryError>;
    async fn list_products(
        &self,
        tenant_id: TenantId,
        status: Option<ProductStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CatalogProductSummary>, CatalogRepositoryError>;
    async fn create_product(&self, product: Product) -> Result<(), CatalogRepositoryError>;
    async fn create_category(&self, category: Category) -> Result<(), CatalogRepositoryError>;
    async fn create_variant(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        variant: ProductVariant,
    ) -> Result<(), CatalogRepositoryError>;
    async fn archive_variant(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<(), CatalogRepositoryError>;
    async fn update_variant(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        variant: ProductVariant,
    ) -> Result<(), CatalogRepositoryError>;
    async fn replace_product_categories(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        category_ids: Vec<CategoryId>,
    ) -> Result<(), CatalogRepositoryError>;
    async fn update_category(
        &self,
        tenant_id: TenantId,
        category_id: CategoryId,
        name: String,
        slug: Option<String>,
        parent_category_id: Option<CategoryId>,
    ) -> Result<(), CatalogRepositoryError>;
    async fn delete_category(
        &self,
        tenant_id: TenantId,
        category_id: CategoryId,
    ) -> Result<(), CatalogRepositoryError>;
    async fn update_product(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        changes: ProductChanges,
    ) -> Result<(), CatalogRepositoryError>;
    async fn activate_product(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<(), CatalogRepositoryError>;
    async fn archive_product(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<(), CatalogRepositoryError>;
}

#[derive(Clone)]
pub struct CatalogService {
    identity: IdentityService,
    repository: Arc<dyn CatalogRepository>,
    stock: Arc<dyn VariantStockReader>,
}

impl CatalogService {
    pub fn new(
        identity: IdentityService,
        repository: Arc<dyn CatalogRepository>,
        stock: Arc<dyn VariantStockReader>,
    ) -> Self {
        Self {
            identity,
            repository,
            stock,
        }
    }

    pub async fn list_products(
        &self,
        actor: &AuthenticatedSession,
        status: Option<ProductStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CatalogProductSummary>, CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogRead)
            .await
            .map_err(map_identity_error)?;
        if !crate::application::is_valid_page(limit, offset) {
            return Err(CatalogApplicationError::Validation);
        }
        self.repository
            .list_products(tenant_id, status, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_categories(
        &self,
        actor: &AuthenticatedSession,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CatalogCategorySummary>, CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogRead)
            .await
            .map_err(map_identity_error)?;
        validate_page_size(limit, offset)?;
        self.repository
            .list_categories(tenant_id, limit, offset)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_variants(
        &self,
        actor: &AuthenticatedSession,
        product_id: ProductId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CatalogVariantSummary>, CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogRead)
            .await
            .map_err(map_identity_error)?;
        validate_page_size(limit, offset)?;
        let mut variants = self
            .repository
            .list_variants(tenant_id, product_id, limit, offset)
            .await
            .map_err(map_repository_error)?;
        let variant_ids = variants
            .iter()
            .map(|variant| variant.id)
            .collect::<Vec<_>>();
        let stock = self
            .stock
            .stock_quantities(tenant_id, &variant_ids)
            .await
            .map_err(map_repository_error)?;
        for variant in &mut variants {
            variant.stock_quantity = stock.get(&variant.id).copied().unwrap_or(0);
        }
        Ok(variants)
    }

    pub async fn get_product(
        &self,
        actor: &AuthenticatedSession,
        product_id: ProductId,
    ) -> Result<CatalogProductSummary, CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogRead)
            .await
            .map_err(map_identity_error)?;
        self.repository
            .get_product(tenant_id, product_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn list_product_categories(
        &self,
        actor: &AuthenticatedSession,
        product_id: ProductId,
    ) -> Result<Vec<CatalogCategorySummary>, CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogRead)
            .await
            .map_err(map_identity_error)?;
        self.repository
            .list_product_categories(tenant_id, product_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn create_product(
        &self,
        actor: &AuthenticatedSession,
        input: ProductInput<'_>,
    ) -> Result<ProductId, CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogWrite)
            .await
            .map_err(map_identity_error)?;
        let mut product = Product::new(
            ProductId(uuid::Uuid::new_v4()),
            tenant_id,
            input.name.to_owned(),
            input.slug,
        )
        .map_err(map_domain_error)?;
        product
            .set_description(input.description)
            .map_err(map_domain_error)?;
        product
            .set_price(parse_price(input.price)?)
            .map_err(map_domain_error)?;
        let product_id = product.id();
        self.repository
            .create_product(product)
            .await
            .map_err(map_repository_error)?;
        Ok(product_id)
    }

    pub async fn create_category(
        &self,
        actor: &AuthenticatedSession,
        name: &str,
        slug: Option<&str>,
        parent_category_id: Option<CategoryId>,
    ) -> Result<CategoryId, CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogWrite)
            .await
            .map_err(map_identity_error)?;
        let category = Category::new(
            CategoryId(uuid::Uuid::new_v4()),
            tenant_id,
            name.to_owned(),
            slug,
            parent_category_id,
        )
        .map_err(map_domain_error)?;
        let category_id = category.id();
        self.repository
            .create_category(category)
            .await
            .map_err(map_repository_error)?;
        Ok(category_id)
    }

    pub async fn create_variant(
        &self,
        actor: &AuthenticatedSession,
        product_id: ProductId,
        input: VariantInput<'_>,
    ) -> Result<VariantId, CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogWrite)
            .await
            .map_err(map_identity_error)?;
        let variant = build_variant(VariantId(uuid::Uuid::new_v4()), input)?;
        let variant_id = variant.id();
        self.repository
            .create_variant(tenant_id, product_id, variant)
            .await
            .map_err(map_repository_error)?;
        Ok(variant_id)
    }

    pub async fn archive_variant(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
    ) -> Result<(), CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogWrite)
            .await
            .map_err(map_identity_error)?;
        self.repository
            .archive_variant(tenant_id, variant_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn update_variant(
        &self,
        actor: &AuthenticatedSession,
        product_id: ProductId,
        variant_id: VariantId,
        input: VariantInput<'_>,
    ) -> Result<(), CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogWrite)
            .await
            .map_err(map_identity_error)?;
        let variant = build_variant(variant_id, input)?;
        self.repository
            .update_variant(tenant_id, product_id, variant)
            .await
            .map_err(map_repository_error)
    }

    pub async fn assign_categories(
        &self,
        actor: &AuthenticatedSession,
        product_id: ProductId,
        category_ids: Vec<CategoryId>,
    ) -> Result<(), CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogWrite)
            .await
            .map_err(map_identity_error)?;
        let mut unique_ids = HashSet::with_capacity(category_ids.len());
        let category_ids = category_ids
            .into_iter()
            .filter(|category_id| unique_ids.insert(*category_id))
            .collect();
        self.repository
            .replace_product_categories(tenant_id, product_id, category_ids)
            .await
            .map_err(map_repository_error)
    }

    /// Substitui nome, descrição e preço; o slug só muda quando informado.
    pub async fn update_product(
        &self,
        actor: &AuthenticatedSession,
        product_id: ProductId,
        input: ProductInput<'_>,
    ) -> Result<(), CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogWrite)
            .await
            .map_err(map_identity_error)?;
        let changes = ProductChanges {
            name: input.name.to_owned(),
            slug: input.slug.map(str::to_owned),
            description: input.description.map(str::to_owned),
            price: parse_price(input.price)?,
        };
        self.repository
            .update_product(tenant_id, product_id, changes)
            .await
            .map_err(map_repository_error)
    }

    pub async fn update_category(
        &self,
        actor: &AuthenticatedSession,
        category_id: CategoryId,
        name: &str,
        slug: Option<&str>,
        parent_category_id: Option<CategoryId>,
    ) -> Result<(), CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogWrite)
            .await
            .map_err(map_identity_error)?;
        self.repository
            .update_category(
                tenant_id,
                category_id,
                name.to_owned(),
                slug.map(str::to_owned),
                parent_category_id,
            )
            .await
            .map_err(map_repository_error)
    }

    pub async fn delete_category(
        &self,
        actor: &AuthenticatedSession,
        category_id: CategoryId,
    ) -> Result<(), CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogWrite)
            .await
            .map_err(map_identity_error)?;
        self.repository
            .delete_category(tenant_id, category_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn activate_product(
        &self,
        actor: &AuthenticatedSession,
        product_id: ProductId,
    ) -> Result<(), CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogWrite)
            .await
            .map_err(map_identity_error)?;
        self.repository
            .activate_product(tenant_id, product_id)
            .await
            .map_err(map_repository_error)
    }

    pub async fn archive_product(
        &self,
        actor: &AuthenticatedSession,
        product_id: ProductId,
    ) -> Result<(), CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogWrite)
            .await
            .map_err(map_identity_error)?;
        self.repository
            .archive_product(tenant_id, product_id)
            .await
            .map_err(map_repository_error)
    }
}

fn parse_price(amount: Option<Decimal>) -> Result<Option<Price>, CatalogApplicationError> {
    amount.map(Price::new).transpose().map_err(map_domain_error)
}

fn build_variant(
    id: VariantId,
    input: VariantInput<'_>,
) -> Result<ProductVariant, CatalogApplicationError> {
    ProductVariant::new(
        id,
        input.name,
        input.sku,
        input.options,
        parse_price(input.price)?,
    )
    .map_err(map_domain_error)
}

fn validate_page_size(limit: u32, offset: u32) -> Result<(), CatalogApplicationError> {
    if !crate::application::is_valid_page(limit, offset) {
        return Err(CatalogApplicationError::Validation);
    }
    Ok(())
}

fn map_identity_error(error: IdentityError) -> CatalogApplicationError {
    match error {
        IdentityError::Unauthenticated => CatalogApplicationError::Unauthenticated,
        IdentityError::Forbidden => CatalogApplicationError::Forbidden,
        IdentityError::Validation => CatalogApplicationError::Validation,
        IdentityError::Conflict => CatalogApplicationError::Conflict,
        IdentityError::Unavailable | IdentityError::Internal => CatalogApplicationError::Storage,
    }
}

fn map_domain_error(_: CatalogError) -> CatalogApplicationError {
    CatalogApplicationError::Validation
}

fn map_repository_error(error: CatalogRepositoryError) -> CatalogApplicationError {
    match error {
        CatalogRepositoryError::Storage => CatalogApplicationError::Storage,
        CatalogRepositoryError::Conflict => CatalogApplicationError::Conflict,
        CatalogRepositoryError::NotFound => CatalogApplicationError::NotFound,
        CatalogRepositoryError::Validation => CatalogApplicationError::Validation,
        CatalogRepositoryError::ProductNeedsVariant => CatalogApplicationError::Validation,
        CatalogRepositoryError::DuplicateSku => CatalogApplicationError::DuplicateSku,
        CatalogRepositoryError::DuplicateVariantCombination => {
            CatalogApplicationError::DuplicateVariantCombination
        }
        CatalogRepositoryError::ProductNeedsPrice => CatalogApplicationError::ProductNeedsPrice,
        CatalogRepositoryError::ActiveVariantNeedsPrice => {
            CatalogApplicationError::ActiveVariantNeedsPrice
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/catalog/application.rs"]
mod tests;
