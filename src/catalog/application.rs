use super::{
    CatalogError, Category, CategoryId, OptionColor, Price, Product, ProductId, ProductPackage,
    ProductStatus, ProductVariant, VariantId, VariantOption, VariantStatus,
    costs::{CostBreakdown, LossPercent, MaterialQuantity, VariantCostSheet, VariantMaterial},
    photos::{PHOTOS_PER_VARIANT_MAX, VariantPhotoId},
};
use crate::{
    identity::{
        Permission, TenantId,
        application::{AuthenticatedSession, IdentityError, IdentityService},
    },
    materials::MaterialId,
    media::{
        NewPhoto, PhotoContent, PhotoError, PhotoFormat, PhotoMetadata, PhotoStorage, StoredPhoto,
        validate_photo,
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use thiserror::Error;
use uuid::Uuid;

/// Variante `active` de um candidato do catálogo público, com o preço efetivo (ADR-030).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublicCandidateVariant {
    pub id: Uuid,
    pub price: Decimal,
}

/// Foto exibida na listagem pública: a do produto ou, sem ela, a principal da variante `active`
/// mais antiga que tem foto.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PublicListPhoto {
    Product { format: PhotoFormat },
    Variant { photo_id: Uuid, format: PhotoFormat },
}

/// Busca e categoria, já validadas, aplicadas pelo Catalog aos candidatos.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PublicCandidateFilter {
    /// Trecho literal do nome, sem diferenciar maiúsculas nem acentos.
    pub search: Option<String>,
    /// Slug de categoria; inclui as descendentes.
    pub category_slug: Option<String>,
}

/// Produto `active` candidato à listagem pública, sem custo, material, estoque ou chave de storage.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicCandidate {
    pub id: Uuid,
    pub name: String,
    /// Nome em minúsculas e sem acentos, para ordenar.
    pub sort_name: String,
    pub slug: String,
    pub variants: Vec<PublicCandidateVariant>,
    pub requires_height: bool,
    pub photo: Option<PublicListPhoto>,
}

/// Categoria pública; `parent_slug` monta a árvore sem expor IDs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicCategory {
    pub name: String,
    pub slug: String,
    pub parent_slug: Option<String>,
}

/// Nome e slug de uma categoria do produto na leitura pública.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicCategoryRef {
    pub name: String,
    pub slug: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublicVariantPhoto {
    pub id: Uuid,
    pub format: PhotoFormat,
}

/// Variante `active` no detalhe público.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicDetailVariant {
    pub id: Uuid,
    pub name: String,
    pub sku: String,
    pub options: Vec<VariantOption>,
    /// Preço da variante ou, sem ele, o do produto.
    pub price: Decimal,
    /// Na ordem da loja; a primeira é a principal.
    pub photos: Vec<PublicVariantPhoto>,
}

/// Detalhe de um produto `active`, sem dado interno.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicDetail {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub categories: Vec<PublicCategoryRef>,
    pub photo: Option<PhotoFormat>,
    pub requires_height: bool,
    pub variants: Vec<PublicDetailVariant>,
}

/// Identificação e status de um produto para a administração da publicação (ADR-030).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicationProductSummary {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub status: ProductStatus,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogProductSummary {
    pub id: ProductId,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub price: Option<Price>,
    pub status: ProductStatus,
    pub requires_height: bool,
    pub package: Option<ProductPackage>,
    pub variant_count: u64,
    /// Foto opcional do produto (ciclo R8); `None` sem foto.
    pub photo: Option<PhotoMetadata>,
}

/// Peso e medidas como informados, ainda não validados.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PackageInput {
    pub weight_grams: i64,
    pub height_cm: i64,
    pub width_cm: i64,
    pub length_cm: i64,
}

/// Dados de criação e substituição completa do produto.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductInput<'a> {
    pub name: &'a str,
    pub slug: Option<&'a str>,
    pub description: Option<&'a str>,
    pub price: Option<Decimal>,
    /// Ausente vale `true` (substituição completa, ADR-034).
    pub requires_height: Option<bool>,
    /// Ausente fica sem medidas (substituição completa, ADR-039).
    pub package: Option<PackageInput>,
}

/// Alteração validada do produto, aplicada pelo repositório sobre o agregado bloqueado.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductChanges {
    pub name: String,
    pub slug: Option<String>,
    pub description: Option<String>,
    pub price: Option<Price>,
    pub requires_height: bool,
    pub package: Option<ProductPackage>,
}

/// Dados de criação e substituição completa da variante.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VariantInput<'a> {
    pub name: &'a str,
    pub sku: &'a str,
    pub options: Vec<VariantOption>,
    /// Tons informados; a opção ausente desta lista mantém o que o produto já tem (ADR-040).
    pub colors: Vec<OptionColorInput<'a>>,
    pub price: Option<Decimal>,
}

/// Tom informado para uma opção, ainda não validado; `None` apaga.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OptionColorInput<'a> {
    pub name: &'a str,
    pub value: &'a str,
    pub color: Option<&'a str>,
}

/// Troca validada do tom de um par opção + valor do produto; `None` apaga.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OptionColorChange {
    pub name: String,
    pub value: String,
    pub color: Option<OptionColor>,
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

/// Identificação e custo atual de um material, lidos do Materials para o custo da variante.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialCostInfo {
    pub name: String,
    pub base_unit: String,
    /// BRL por unidade-base; `None` enquanto o material não tem custo.
    pub unit_cost: Option<Decimal>,
}

/// Leitura em lote dos materiais da variante, implementada pelo Materials (ADR-027, ciclo R5).
/// Material ausente do mapa é tratado como sem custo.
#[async_trait]
pub trait MaterialCostReader: Send + Sync {
    async fn material_costs(
        &self,
        tenant_id: TenantId,
        material_ids: &[MaterialId],
    ) -> Result<HashMap<MaterialId, MaterialCostInfo>, CatalogRepositoryError>;
}

/// Substituição completa da lista de materiais e dos custos da variante.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VariantCostInput {
    /// Material e quantidade por peça na unidade-base do material.
    pub materials: Vec<(MaterialId, Decimal)>,
    pub labor_cost: Decimal,
    pub machine_cost: Decimal,
    pub loss_percent: Decimal,
}

/// Custo calculado da variante com os dados usados no cálculo.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VariantCostReport {
    pub variant_id: VariantId,
    pub effective_price: Option<Price>,
    pub sheet: VariantCostSheet,
    pub breakdown: CostBreakdown,
    pub materials: HashMap<MaterialId, MaterialCostInfo>,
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

/// Foto gravada da variante (ciclo R6). A posição 0 é a foto principal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VariantPhotoRecord {
    pub id: VariantPhotoId,
    pub variant_id: VariantId,
    pub storage_key: String,
    pub format: PhotoFormat,
    pub size_bytes: u32,
    pub position: u32,
    pub created_at: String,
}

/// Foto já enviada ao storage, a registrar no fim da lista da variante.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewVariantPhoto {
    pub id: VariantPhotoId,
    pub storage_key: String,
    pub format: PhotoFormat,
    pub size_bytes: u32,
}

/// Registro das fotos da variante. Toda operação devolve `NotFound` se a variante ou a foto não
/// existir no tenant.
#[async_trait]
pub trait VariantPhotoRepository: Send + Sync {
    async fn list_variant_photos(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<Vec<VariantPhotoRecord>, CatalogRepositoryError>;
    /// Bloqueia a variante, confere o limite (`PhotoLimitReached`) e grava no fim da lista.
    async fn add_variant_photo(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        photo: NewVariantPhoto,
    ) -> Result<VariantPhotoRecord, CatalogRepositoryError>;
    async fn get_variant_photo(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        photo_id: VariantPhotoId,
    ) -> Result<VariantPhotoRecord, CatalogRepositoryError>;
    /// Bloqueia a variante; a nova ordem precisa listar cada foto atual uma vez (`Validation`).
    async fn reorder_variant_photos(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        photo_ids: &[VariantPhotoId],
    ) -> Result<(), CatalogRepositoryError>;
    /// Remove o registro, fecha o espaço na ordem e devolve a foto removida.
    async fn delete_variant_photo(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        photo_id: VariantPhotoId,
    ) -> Result<VariantPhotoRecord, CatalogRepositoryError>;
}

/// Registro da foto do produto (ciclo R8). Toda operação devolve `NotFound` se o produto não
/// existir no tenant.
#[async_trait]
pub trait ProductPhotoRepository: Send + Sync {
    /// Bloqueia o produto, grava a nova foto e devolve a chave do objeto da foto anterior.
    async fn replace_product_photo(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        photo: NewPhoto,
    ) -> Result<(PhotoMetadata, Option<String>), CatalogRepositoryError>;
    async fn get_product_photo(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<Option<StoredPhoto>, CatalogRepositoryError>;
    /// Limpa a foto e devolve a chave do objeto removido; `None` se não havia foto.
    async fn clear_product_photo(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<Option<String>, CatalogRepositoryError>;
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
    #[error("photo exceeds the maximum size")]
    PhotoTooLarge,
    #[error("photo type is not supported")]
    UnsupportedPhotoType,
    #[error("variant already has the maximum number of photos")]
    PhotoLimitReached,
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
    #[error("variant already has the maximum number of photos")]
    PhotoLimitReached,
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
    /// Lista de materiais e custos da variante, com o preço efetivo dela. `NotFound` se a variante
    /// não existir no tenant.
    async fn get_variant_cost_sheet(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<(VariantCostSheet, Option<Price>), CatalogRepositoryError>;
    /// Substitui materiais e custos em uma transação; material de outro tenant ou inexistente →
    /// `NotFound`.
    async fn replace_variant_cost_sheet(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        sheet: VariantCostSheet,
    ) -> Result<(), CatalogRepositoryError>;
    async fn create_product(&self, product: Product) -> Result<(), CatalogRepositoryError>;
    async fn create_category(&self, category: Category) -> Result<(), CatalogRepositoryError>;
    async fn create_variant(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        variant: ProductVariant,
        colors: Vec<OptionColorChange>,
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
        colors: Vec<OptionColorChange>,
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
    material_costs: Arc<dyn MaterialCostReader>,
    photos: Arc<dyn VariantPhotoRepository>,
    product_photos: Arc<dyn ProductPhotoRepository>,
    photo_storage: Arc<dyn PhotoStorage>,
}

impl CatalogService {
    pub fn new(
        identity: IdentityService,
        repository: Arc<dyn CatalogRepository>,
        stock: Arc<dyn VariantStockReader>,
        material_costs: Arc<dyn MaterialCostReader>,
        photos: Arc<dyn VariantPhotoRepository>,
        product_photos: Arc<dyn ProductPhotoRepository>,
        photo_storage: Arc<dyn PhotoStorage>,
    ) -> Self {
        Self {
            identity,
            repository,
            stock,
            material_costs,
            photos,
            product_photos,
            photo_storage,
        }
    }

    /// Envia ou substitui a foto do produto (ciclo R8). O arquivo é validado antes do storage;
    /// cada envio usa uma chave nova, e o objeto anterior só é apagado depois de gravada a nova
    /// foto. Se o registro falhar, o objeto enviado é apagado.
    pub async fn set_product_photo(
        &self,
        actor: &AuthenticatedSession,
        product_id: ProductId,
        bytes: Vec<u8>,
    ) -> Result<PhotoMetadata, CatalogApplicationError> {
        let tenant_id = self.authorize(actor, Permission::CatalogWrite).await?;
        let format = validate_photo(&bytes).map_err(map_photo_error)?;
        let size_bytes =
            u32::try_from(bytes.len()).map_err(|_| map_photo_error(PhotoError::TooLarge))?;
        // Confere o produto antes de enviar ao storage; o repositório confere de novo.
        self.repository
            .get_product(tenant_id, product_id)
            .await
            .map_err(map_repository_error)?;
        let storage_key = format!(
            "tenants/{}/catalog/products/{}/photo/{}",
            tenant_id.0,
            product_id.0,
            Uuid::new_v4()
        );
        self.photo_storage
            .put_photo(&storage_key, format.content_type(), bytes)
            .await
            .map_err(|_| CatalogApplicationError::Storage)?;
        let photo = NewPhoto {
            storage_key: storage_key.clone(),
            format,
            size_bytes,
        };
        match self
            .product_photos
            .replace_product_photo(tenant_id, product_id, photo)
            .await
        {
            Ok((photo, previous)) => {
                if let Some(previous) = previous {
                    self.remove_stored_photo(&previous).await;
                }
                Ok(photo)
            }
            Err(error) => {
                self.remove_stored_photo(&storage_key).await;
                Err(map_repository_error(error))
            }
        }
    }

    /// Conteúdo da foto do produto; `NotFound` se o produto não tiver foto.
    pub async fn product_photo_content(
        &self,
        actor: &AuthenticatedSession,
        product_id: ProductId,
    ) -> Result<PhotoContent, CatalogApplicationError> {
        let tenant_id = self.authorize(actor, Permission::CatalogRead).await?;
        let photo = self
            .product_photos
            .get_product_photo(tenant_id, product_id)
            .await
            .map_err(map_repository_error)?
            .ok_or(CatalogApplicationError::NotFound)?;
        let bytes = self
            .photo_storage
            .get_photo(&photo.storage_key)
            .await
            .map_err(|_| CatalogApplicationError::Storage)?;
        Ok(PhotoContent {
            format: photo.format,
            bytes,
        })
    }

    /// Remove a foto do produto; `NotFound` se o produto não tiver foto.
    pub async fn delete_product_photo(
        &self,
        actor: &AuthenticatedSession,
        product_id: ProductId,
    ) -> Result<(), CatalogApplicationError> {
        let tenant_id = self.authorize(actor, Permission::CatalogWrite).await?;
        let storage_key = self
            .product_photos
            .clear_product_photo(tenant_id, product_id)
            .await
            .map_err(map_repository_error)?
            .ok_or(CatalogApplicationError::NotFound)?;
        self.remove_stored_photo(&storage_key).await;
        Ok(())
    }

    /// Fotos da variante em ordem; exige leitura do catálogo.
    pub async fn list_variant_photos(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
    ) -> Result<Vec<VariantPhotoRecord>, CatalogApplicationError> {
        let tenant_id = self.authorize(actor, Permission::CatalogRead).await?;
        self.photos
            .list_variant_photos(tenant_id, variant_id)
            .await
            .map_err(map_repository_error)
    }

    /// Valida a foto, envia ao storage e a registra no fim da lista; exige escrita no catálogo.
    pub async fn upload_variant_photo(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
        bytes: Vec<u8>,
    ) -> Result<VariantPhotoRecord, CatalogApplicationError> {
        let tenant_id = self.authorize(actor, Permission::CatalogWrite).await?;
        let format = validate_photo(&bytes).map_err(map_photo_error)?;
        let size_bytes =
            u32::try_from(bytes.len()).map_err(|_| map_photo_error(PhotoError::TooLarge))?;
        // Confere variante e limite antes de enviar ao storage; o repositório confere de novo
        // com a variante bloqueada.
        let current = self
            .photos
            .list_variant_photos(tenant_id, variant_id)
            .await
            .map_err(map_repository_error)?;
        if current.len() >= PHOTOS_PER_VARIANT_MAX {
            return Err(CatalogApplicationError::PhotoLimitReached);
        }
        let id = VariantPhotoId(Uuid::new_v4());
        let storage_key = format!(
            "tenants/{}/catalog/variants/{}/photos/{}",
            tenant_id.0, variant_id.0, id.0
        );
        self.photo_storage
            .put_photo(&storage_key, format.content_type(), bytes)
            .await
            .map_err(|_| CatalogApplicationError::Storage)?;
        let photo = NewVariantPhoto {
            id,
            storage_key: storage_key.clone(),
            format,
            size_bytes,
        };
        match self
            .photos
            .add_variant_photo(tenant_id, variant_id, photo)
            .await
        {
            Ok(record) => Ok(record),
            Err(error) => {
                self.remove_stored_photo(&storage_key).await;
                Err(map_repository_error(error))
            }
        }
    }

    /// Conteúdo da foto; exige leitura do catálogo.
    pub async fn variant_photo_content(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
        photo_id: VariantPhotoId,
    ) -> Result<PhotoContent, CatalogApplicationError> {
        let tenant_id = self.authorize(actor, Permission::CatalogRead).await?;
        let record = self
            .photos
            .get_variant_photo(tenant_id, variant_id, photo_id)
            .await
            .map_err(map_repository_error)?;
        let bytes = self
            .photo_storage
            .get_photo(&record.storage_key)
            .await
            .map_err(|_| CatalogApplicationError::Storage)?;
        Ok(PhotoContent {
            format: record.format,
            bytes,
        })
    }

    /// Define a nova ordem das fotos; exige escrita no catálogo.
    pub async fn reorder_variant_photos(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
        photo_ids: Vec<VariantPhotoId>,
    ) -> Result<(), CatalogApplicationError> {
        let tenant_id = self.authorize(actor, Permission::CatalogWrite).await?;
        if photo_ids.len() > PHOTOS_PER_VARIANT_MAX {
            return Err(CatalogApplicationError::Validation);
        }
        self.photos
            .reorder_variant_photos(tenant_id, variant_id, &photo_ids)
            .await
            .map_err(map_repository_error)
    }

    /// Remove a foto do registro e depois do storage; exige escrita no catálogo.
    pub async fn delete_variant_photo(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
        photo_id: VariantPhotoId,
    ) -> Result<(), CatalogApplicationError> {
        let tenant_id = self.authorize(actor, Permission::CatalogWrite).await?;
        let record = self
            .photos
            .delete_variant_photo(tenant_id, variant_id, photo_id)
            .await
            .map_err(map_repository_error)?;
        self.remove_stored_photo(&record.storage_key).await;
        Ok(())
    }

    async fn authorize(
        &self,
        actor: &AuthenticatedSession,
        permission: Permission,
    ) -> Result<TenantId, CatalogApplicationError> {
        self.identity
            .require_permission(actor, permission)
            .await
            .map_err(map_identity_error)
    }

    /// Remoção sem registro no banco: a falha deixa um objeto órfão no bucket, sem efeito para o
    /// lojista, e fica registrada no log para limpeza.
    async fn remove_stored_photo(&self, storage_key: &str) {
        if self.photo_storage.delete_photo(storage_key).await.is_err() {
            tracing::warn!(
                storage_key,
                "catalog photo object could not be removed from storage"
            );
        }
    }

    /// Custo da variante calculado com o custo atual dos materiais; exige leitura do catálogo.
    pub async fn variant_costs(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
    ) -> Result<VariantCostReport, CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogRead)
            .await
            .map_err(map_identity_error)?;
        self.cost_report(tenant_id, variant_id)
            .await
            .map_err(map_repository_error)
    }

    /// Custo total da variante para uso interno; `None` quando falta o custo de algum material.
    pub(super) async fn total_cost(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<Option<Decimal>, CatalogRepositoryError> {
        let report = self.cost_report(tenant_id, variant_id).await?;
        Ok(report.breakdown.total_cost)
    }

    async fn cost_report(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<VariantCostReport, CatalogRepositoryError> {
        let (sheet, effective_price) = self
            .repository
            .get_variant_cost_sheet(tenant_id, variant_id)
            .await?;
        let material_ids = sheet
            .materials()
            .iter()
            .map(|material| material.material_id)
            .collect::<Vec<_>>();
        let materials = self
            .material_costs
            .material_costs(tenant_id, &material_ids)
            .await?;
        let unit_costs = materials
            .iter()
            .map(|(id, info)| (*id, info.unit_cost))
            .collect();
        let breakdown = sheet.breakdown(&unit_costs, effective_price);
        Ok(VariantCostReport {
            variant_id,
            effective_price,
            sheet,
            breakdown,
            materials,
        })
    }

    /// Substitui materiais e custos da variante; exige escrita no catálogo.
    pub async fn set_variant_costs(
        &self,
        actor: &AuthenticatedSession,
        variant_id: VariantId,
        input: VariantCostInput,
    ) -> Result<(), CatalogApplicationError> {
        let tenant_id = self
            .identity
            .require_permission(actor, Permission::CatalogWrite)
            .await
            .map_err(map_identity_error)?;
        let materials = input
            .materials
            .into_iter()
            .map(|(material_id, quantity)| {
                MaterialQuantity::new(quantity).map(|quantity| VariantMaterial {
                    material_id,
                    quantity,
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_domain_error)?;
        let sheet = VariantCostSheet::new(
            materials,
            Price::new(input.labor_cost).map_err(map_domain_error)?,
            Price::new(input.machine_cost).map_err(map_domain_error)?,
            LossPercent::new(input.loss_percent).map_err(map_domain_error)?,
        )
        .map_err(map_domain_error)?;
        self.repository
            .replace_variant_cost_sheet(tenant_id, variant_id, sheet)
            .await
            .map_err(map_repository_error)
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
        product.set_requires_height(input.requires_height.unwrap_or(true));
        product.set_package(parse_package(input.package)?);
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
        let colors = color_changes(&input.colors)?;
        let variant = build_variant(VariantId(uuid::Uuid::new_v4()), input)?;
        let variant_id = variant.id();
        self.repository
            .create_variant(tenant_id, product_id, variant, colors)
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
        let colors = color_changes(&input.colors)?;
        let variant = build_variant(variant_id, input)?;
        self.repository
            .update_variant(tenant_id, product_id, variant, colors)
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
            requires_height: input.requires_height.unwrap_or(true),
            package: parse_package(input.package)?,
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

fn parse_package(
    input: Option<PackageInput>,
) -> Result<Option<ProductPackage>, CatalogApplicationError> {
    input
        .map(|package| {
            ProductPackage::new(
                package.weight_grams,
                package.height_cm,
                package.width_cm,
                package.length_cm,
            )
        })
        .transpose()
        .map_err(map_domain_error)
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

fn color_changes(
    colors: &[OptionColorInput<'_>],
) -> Result<Vec<OptionColorChange>, CatalogApplicationError> {
    colors
        .iter()
        .map(|input| {
            Ok(OptionColorChange {
                name: input.name.trim().to_owned(),
                value: input.value.trim().to_owned(),
                color: input
                    .color
                    .map(OptionColor::new)
                    .transpose()
                    .map_err(map_domain_error)?,
            })
        })
        .collect()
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

fn map_photo_error(error: PhotoError) -> CatalogApplicationError {
    match error {
        PhotoError::TooLarge => CatalogApplicationError::PhotoTooLarge,
        PhotoError::UnsupportedType => CatalogApplicationError::UnsupportedPhotoType,
        PhotoError::Empty => CatalogApplicationError::Validation,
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
        CatalogRepositoryError::PhotoLimitReached => CatalogApplicationError::PhotoLimitReached,
    }
}

#[cfg(test)]
#[path = "../../tests/unit/catalog/application.rs"]
mod tests;
