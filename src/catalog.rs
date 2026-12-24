use crate::identity::TenantId;
use slug::slugify;
use std::collections::BTreeMap;
use thiserror::Error;
use uuid::Uuid;

pub mod application;
pub mod infrastructure;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ProductId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct VariantId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CategoryId(pub Uuid);

/// Identificação atual de uma variante para exibição em listas de outros contextos (ADR-025):
/// SKU e produto como estão no catálogo agora, inclusive arquivados; não é snapshot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VariantReference {
    pub variant_id: VariantId,
    pub sku: String,
    pub product_id: ProductId,
    pub product_name: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProductStatus {
    Draft,
    Active,
    Archived,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VariantStatus {
    Active,
    Archived,
}

#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum CatalogError {
    #[error("catalog value is invalid")]
    Validation,
    #[error("variant SKU already exists in this product")]
    DuplicateSku,
    #[error("variant option combination already exists in this product")]
    DuplicateVariantCombination,
    #[error("product requires at least one variant before activation")]
    ProductNeedsVariant,
    #[error("category cannot be its own parent")]
    InvalidParent,
    #[error("catalog references must belong to the same tenant")]
    CrossTenantReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VariantOption {
    name: String,
    value: String,
}

impl VariantOption {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn new(name: &str, value: &str) -> Self {
        Self {
            name: name.trim().to_owned(),
            value: value.trim().to_owned(),
        }
    }

    fn canonical_name(&self) -> String {
        self.name.to_lowercase()
    }

    fn canonical_value(&self) -> String {
        self.value.to_lowercase()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductVariant {
    id: VariantId,
    sku: String,
    options: Vec<VariantOption>,
    status: VariantStatus,
}

impl ProductVariant {
    pub fn new(
        id: VariantId,
        sku: &str,
        options: Vec<VariantOption>,
    ) -> Result<Self, CatalogError> {
        let sku = sku.trim().to_uppercase();
        if sku.is_empty() {
            return Err(CatalogError::Validation);
        }

        let mut option_names = BTreeMap::new();
        for option in &options {
            if option.name.is_empty() || option.value.is_empty() {
                return Err(CatalogError::Validation);
            }
            if option_names.insert(option.canonical_name(), ()).is_some() {
                return Err(CatalogError::Validation);
            }
        }

        Ok(Self {
            id,
            sku,
            options,
            status: VariantStatus::Active,
        })
    }

    pub fn id(&self) -> VariantId {
        self.id
    }

    pub fn options(&self) -> &[VariantOption] {
        &self.options
    }

    pub fn option_signature(&self) -> String {
        self.option_combination()
            .into_iter()
            .map(|(name, value)| format!("{}:{name}{}:{value}", name.len(), value.len()))
            .collect::<Vec<_>>()
            .join("|")
    }

    pub fn sku(&self) -> &str {
        &self.sku
    }

    pub fn status(&self) -> VariantStatus {
        self.status
    }

    pub fn archive(&mut self) {
        self.status = VariantStatus::Archived;
    }

    fn option_combination(&self) -> Vec<(String, String)> {
        let mut options = self
            .options
            .iter()
            .map(|option| (option.canonical_name(), option.canonical_value()))
            .collect::<Vec<_>>();
        options.sort_unstable();
        options
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Product {
    id: ProductId,
    tenant_id: TenantId,
    name: String,
    slug: String,
    status: ProductStatus,
    variants: Vec<ProductVariant>,
    category_ids: Vec<CategoryId>,
}

impl Product {
    pub fn new(
        id: ProductId,
        tenant_id: TenantId,
        name: String,
        slug: Option<&str>,
    ) -> Result<Self, CatalogError> {
        let name = name.trim();
        let normalized_slug = normalize_slug(slug.unwrap_or(name));
        if name.is_empty() || normalized_slug.is_empty() {
            return Err(CatalogError::Validation);
        }

        Ok(Self {
            id,
            tenant_id,
            name: name.to_owned(),
            slug: normalized_slug,
            status: ProductStatus::Draft,
            variants: Vec::new(),
            category_ids: Vec::new(),
        })
    }

    pub fn id(&self) -> ProductId {
        self.id
    }

    pub fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn slug(&self) -> &str {
        &self.slug
    }

    pub fn category_ids(&self) -> &[CategoryId] {
        &self.category_ids
    }

    pub fn status(&self) -> ProductStatus {
        self.status
    }

    pub fn add_variant(&mut self, variant: ProductVariant) -> Result<(), CatalogError> {
        if self
            .variants
            .iter()
            .any(|existing| existing.sku == variant.sku)
        {
            return Err(CatalogError::DuplicateSku);
        }
        if self
            .variants
            .iter()
            .any(|existing| existing.option_combination() == variant.option_combination())
        {
            return Err(CatalogError::DuplicateVariantCombination);
        }
        self.variants.push(variant);
        Ok(())
    }

    pub fn rename(&mut self, name: &str) -> Result<(), CatalogError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(CatalogError::Validation);
        }
        self.name = name.to_owned();
        Ok(())
    }

    pub fn set_slug(&mut self, slug: &str) -> Result<(), CatalogError> {
        let normalized_slug = normalize_slug(slug);
        if normalized_slug.is_empty() {
            return Err(CatalogError::Validation);
        }
        self.slug = normalized_slug;
        Ok(())
    }

    pub fn assign_category(&mut self, category: &Category) -> Result<(), CatalogError> {
        if self.tenant_id != category.tenant_id {
            return Err(CatalogError::CrossTenantReference);
        }
        if !self.category_ids.contains(&category.id) {
            self.category_ids.push(category.id);
        }
        Ok(())
    }

    pub fn activate(&mut self) -> Result<(), CatalogError> {
        if !self
            .variants
            .iter()
            .any(|variant| variant.status() == VariantStatus::Active)
        {
            return Err(CatalogError::ProductNeedsVariant);
        }
        self.status = ProductStatus::Active;
        Ok(())
    }

    pub fn archive(&mut self) {
        self.status = ProductStatus::Archived;
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Category {
    id: CategoryId,
    tenant_id: TenantId,
    name: String,
    slug: String,
    parent_category_id: Option<CategoryId>,
}

impl Category {
    pub fn new(
        id: CategoryId,
        tenant_id: TenantId,
        name: String,
        slug: Option<&str>,
        parent_category_id: Option<CategoryId>,
    ) -> Result<Self, CatalogError> {
        let name = name.trim();
        let normalized_slug = normalize_slug(slug.unwrap_or(name));
        if name.is_empty() || normalized_slug.is_empty() {
            return Err(CatalogError::Validation);
        }
        if parent_category_id == Some(id) {
            return Err(CatalogError::InvalidParent);
        }

        Ok(Self {
            id,
            tenant_id,
            name: name.to_owned(),
            slug: normalized_slug,
            parent_category_id,
        })
    }

    pub fn slug(&self) -> &str {
        &self.slug
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn rename(&mut self, name: &str) -> Result<(), CatalogError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(CatalogError::Validation);
        }
        self.name = name.to_owned();
        Ok(())
    }

    pub fn set_slug(&mut self, slug: &str) -> Result<(), CatalogError> {
        let normalized_slug = normalize_slug(slug);
        if normalized_slug.is_empty() {
            return Err(CatalogError::Validation);
        }
        self.slug = normalized_slug;
        Ok(())
    }

    pub fn id(&self) -> CategoryId {
        self.id
    }

    pub fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }

    pub fn parent_category_id(&self) -> Option<CategoryId> {
        self.parent_category_id
    }

    pub fn set_parent_category_id(
        &mut self,
        parent_category_id: Option<CategoryId>,
    ) -> Result<(), CatalogError> {
        if parent_category_id == Some(self.id) {
            return Err(CatalogError::InvalidParent);
        }
        self.parent_category_id = parent_category_id;
        Ok(())
    }
}

fn normalize_slug(value: &str) -> String {
    slugify(value.trim())
}

#[cfg(test)]
#[path = "../tests/unit/catalog.rs"]
mod tests;
