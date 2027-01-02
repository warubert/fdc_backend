use crate::identity::TenantId;
use rust_decimal::Decimal;
use slug::slugify;
use std::collections::BTreeMap;
use thiserror::Error;
use uuid::Uuid;

pub mod application;
pub mod costs;
pub mod infrastructure;
pub mod photos;
mod sale_costs;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ProductId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct VariantId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CategoryId(pub Uuid);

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
    #[error("every active variant needs an effective price before activation")]
    ProductNeedsPrice,
    #[error("an active product cannot have an active variant without effective price")]
    ActiveVariantNeedsPrice,
    #[error("variant does not belong to the product")]
    VariantNotFound,
    #[error("category cannot be its own parent")]
    InvalidParent,
    #[error("catalog references must belong to the same tenant")]
    CrossTenantReference,
}

/// Moeda única do catálogo no MVP (ADR-005, ADR-027).
pub const CATALOG_CURRENCY: &str = "BRL";

/// Tamanho máximo do nome da variante, em caracteres.
pub const VARIANT_NAME_MAX_CHARS: usize = 200;

/// Tamanho máximo da descrição do produto, em caracteres.
pub const PRODUCT_DESCRIPTION_MAX_CHARS: usize = 2000;

/// Preço de venda em BRL: decimal exato, não negativo, com no máximo duas casas. O valor não é
/// arredondado; mais casas são recusadas (ADR-005).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Price(Decimal);

impl Price {
    pub fn new(amount: Decimal) -> Result<Self, CatalogError> {
        if amount.is_sign_negative() && !amount.is_zero() {
            return Err(CatalogError::Validation);
        }
        let mut amount = amount.normalize();
        if amount.scale() > 2 {
            return Err(CatalogError::Validation);
        }
        amount.rescale(2);
        Ok(Self(amount))
    }

    pub const fn amount(self) -> Decimal {
        self.0
    }
}

/// Peso máximo aceito, em gramas.
const PACKAGE_MAX_WEIGHT_GRAMS: u32 = 30_000;
/// Maior lado aceito, em centímetros.
const PACKAGE_MAX_SIDE_CM: u16 = 200;

/// Peso e medidas de uma unidade embalada para envio (ADR-039), iguais para todas as variantes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProductPackage {
    weight_grams: u32,
    height_cm: u16,
    width_cm: u16,
    length_cm: u16,
}

impl ProductPackage {
    pub fn new(
        weight_grams: i64,
        height_cm: i64,
        width_cm: i64,
        length_cm: i64,
    ) -> Result<Self, CatalogError> {
        let side = |value: i64| {
            u16::try_from(value)
                .ok()
                .filter(|value| (1..=PACKAGE_MAX_SIDE_CM).contains(value))
                .ok_or(CatalogError::Validation)
        };
        Ok(Self {
            weight_grams: u32::try_from(weight_grams)
                .ok()
                .filter(|value| (1..=PACKAGE_MAX_WEIGHT_GRAMS).contains(value))
                .ok_or(CatalogError::Validation)?,
            height_cm: side(height_cm)?,
            width_cm: side(width_cm)?,
            length_cm: side(length_cm)?,
        })
    }

    pub const fn weight_grams(self) -> u32 {
        self.weight_grams
    }

    pub const fn height_cm(self) -> u16 {
        self.height_cm
    }

    pub const fn width_cm(self) -> u16 {
        self.width_cm
    }

    pub const fn length_cm(self) -> u16 {
        self.length_cm
    }
}

/// Tom de uma opção, como a cor "Azul", em `#rrggbb` minúsculo (ADR-040).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OptionColor(String);

impl OptionColor {
    pub fn new(value: &str) -> Result<Self, CatalogError> {
        let value = value.trim();
        value
            .strip_prefix('#')
            .filter(|digits| digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or(CatalogError::Validation)?;
        Ok(Self(value.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VariantOption {
    name: String,
    value: String,
    /// Só para exibição: não entra na combinação que identifica a variante.
    color: Option<OptionColor>,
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
            color: None,
        }
    }

    pub fn with_color(mut self, color: Option<OptionColor>) -> Self {
        self.color = color;
        self
    }

    pub fn color(&self) -> Option<&OptionColor> {
        self.color.as_ref()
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
    name: String,
    sku: String,
    options: Vec<VariantOption>,
    price: Option<Price>,
    status: VariantStatus,
}

impl ProductVariant {
    pub fn new(
        id: VariantId,
        name: &str,
        sku: &str,
        options: Vec<VariantOption>,
        price: Option<Price>,
    ) -> Result<Self, CatalogError> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > VARIANT_NAME_MAX_CHARS {
            return Err(CatalogError::Validation);
        }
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
            name: name.to_owned(),
            sku,
            options,
            price,
            status: VariantStatus::Active,
        })
    }

    pub fn id(&self) -> VariantId {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Preço próprio da variante, que substitui o do produto quando existe.
    pub fn price(&self) -> Option<Price> {
        self.price
    }

    /// Preço efetivo: o próprio da variante ou, sem ele, o do produto (ADR-027).
    pub fn effective_price(&self, product_price: Option<Price>) -> Option<Price> {
        self.price.or(product_price)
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
    description: Option<String>,
    price: Option<Price>,
    status: ProductStatus,
    /// O checkout pede a altura de quem vai usar (ADR-034); ligado por padrão.
    requires_height: bool,
    package: Option<ProductPackage>,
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
            description: None,
            price: None,
            status: ProductStatus::Draft,
            requires_height: true,
            package: None,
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

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    pub fn price(&self) -> Option<Price> {
        self.price
    }

    pub fn requires_height(&self) -> bool {
        self.requires_height
    }

    pub fn set_requires_height(&mut self, requires_height: bool) {
        self.requires_height = requires_height;
    }

    /// `None` deixa o frete do produto na tabela por região (ADR-039).
    pub fn package(&self) -> Option<ProductPackage> {
        self.package
    }

    pub fn set_package(&mut self, package: Option<ProductPackage>) {
        self.package = package;
    }

    pub fn variants(&self) -> &[ProductVariant] {
        &self.variants
    }

    /// Texto em branco limpa a descrição.
    pub fn set_description(&mut self, description: Option<&str>) -> Result<(), CatalogError> {
        let description = description.map(str::trim).filter(|text| !text.is_empty());
        if description.is_some_and(|text| text.chars().count() > PRODUCT_DESCRIPTION_MAX_CHARS) {
            return Err(CatalogError::Validation);
        }
        self.description = description.map(str::to_owned);
        Ok(())
    }

    /// Um produto ativo não pode deixar variante ativa sem preço efetivo.
    pub fn set_price(&mut self, price: Option<Price>) -> Result<(), CatalogError> {
        if self.status == ProductStatus::Active && !all_active_priced(&self.variants, price) {
            return Err(CatalogError::ActiveVariantNeedsPrice);
        }
        self.price = price;
        Ok(())
    }

    /// Substitui a variante de mesmo ID, mantendo o estado dela e as regras de SKU, combinação
    /// de opções e preço do produto ativo.
    pub fn replace_variant(&mut self, variant: ProductVariant) -> Result<(), CatalogError> {
        let position = self
            .variants
            .iter()
            .position(|existing| existing.id == variant.id)
            .ok_or(CatalogError::VariantNotFound)?;
        let mut variant = variant;
        variant.status = self.variants[position].status;
        let others = self
            .variants
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != position)
            .map(|(_, existing)| existing);
        for existing in others {
            if existing.sku == variant.sku {
                return Err(CatalogError::DuplicateSku);
            }
            if existing.option_combination() == variant.option_combination() {
                return Err(CatalogError::DuplicateVariantCombination);
            }
        }
        if self.status == ProductStatus::Active
            && variant.status == VariantStatus::Active
            && variant.effective_price(self.price).is_none()
        {
            return Err(CatalogError::ActiveVariantNeedsPrice);
        }
        self.variants[position] = variant;
        Ok(())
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
        if self.status == ProductStatus::Active
            && variant.status == VariantStatus::Active
            && variant.effective_price(self.price).is_none()
        {
            return Err(CatalogError::ActiveVariantNeedsPrice);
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
        if !all_active_priced(&self.variants, self.price) {
            return Err(CatalogError::ProductNeedsPrice);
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

fn all_active_priced(variants: &[ProductVariant], product_price: Option<Price>) -> bool {
    variants
        .iter()
        .filter(|variant| variant.status == VariantStatus::Active)
        .all(|variant| variant.effective_price(product_price).is_some())
}

fn normalize_slug(value: &str) -> String {
    slugify(value.trim())
}

#[cfg(test)]
#[path = "../tests/unit/catalog.rs"]
mod tests;
