use super::{
    CatalogApplicationError, CatalogCategorySummary, CatalogProductSummary, CatalogRepository,
    CatalogRepositoryError, CatalogService, CatalogVariantSummary, MaterialCostInfo,
    MaterialCostReader, NewVariantPhoto, OptionColorChange, OptionColorInput, PackageInput,
    ProductChanges, ProductInput, ProductPhotoRepository, VariantCostInput, VariantInput,
    VariantPhotoRecord, VariantPhotoRepository, VariantStockReader,
};
use crate::{
    catalog::costs::{LossPercent, MaterialQuantity, VariantCostSheet, VariantMaterial},
    catalog::photos::{PHOTOS_PER_VARIANT_MAX, VariantPhotoId},
    catalog::{
        Category, CategoryId, OptionColor, Price, Product, ProductId, ProductPackage,
        ProductStatus, ProductVariant, VariantId, VariantOption, VariantStatus,
    },
    identity::{
        Membership, Role, SessionId, Tenant, TenantId, User, UserId,
        application::{
            AuthenticatedSession, IdentityRepository, IdentityService, IdentitySnapshot,
            RepositoryError, TenantMembership, UserRecord,
        },
    },
    materials::MaterialId,
    media::{
        NewPhoto, PHOTO_MAX_BYTES, PhotoFormat, PhotoMetadata, PhotoStorage, PhotoStorageError,
        StoredPhoto,
    },
};
use async_trait::async_trait;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use uuid::Uuid;

const JWT_SECRET: &[u8] = b"test-jwt-signing-secret-that-is-long-enough";

type ProductUpdate = (TenantId, ProductId, ProductChanges);
type CategoryUpdate = (
    TenantId,
    CategoryId,
    String,
    Option<String>,
    Option<CategoryId>,
);
type ProductListing = (TenantId, Option<ProductStatus>, u32, u32);

#[derive(Default)]
struct FakeCatalogRepository {
    product: Mutex<Option<Product>>,
    category: Mutex<Option<Category>>,
    activated_product: Mutex<Option<(TenantId, ProductId)>>,
    archived_product: Mutex<Option<(TenantId, ProductId)>>,
    assigned_categories: Mutex<Option<(TenantId, ProductId, Vec<CategoryId>)>>,
    created_variant: Mutex<Option<(TenantId, ProductId, ProductVariant)>>,
    updated_variant: Mutex<Option<(TenantId, ProductId, ProductVariant)>>,
    variant_colors: Mutex<Vec<OptionColorChange>>,
    archived_variant: Mutex<Option<(TenantId, VariantId)>>,
    updated_product: Mutex<Option<ProductUpdate>>,
    updated_category: Mutex<Option<CategoryUpdate>>,
    category_delete_error: Mutex<Option<CatalogRepositoryError>>,
    listed_products: Mutex<Option<ProductListing>>,
    listed_categories: Mutex<Option<(TenantId, u32, u32)>>,
    listed_variants: Mutex<Option<(TenantId, ProductId, u32, u32)>>,
    listed_product_categories: Mutex<Option<(TenantId, ProductId)>>,
    read_product: Mutex<Option<(TenantId, ProductId)>>,
    variant_error: Mutex<Option<CatalogRepositoryError>>,
    product_result: Mutex<Option<Result<CatalogProductSummary, CatalogRepositoryError>>>,
    product_categories_result:
        Mutex<Option<Result<Vec<CatalogCategorySummary>, CatalogRepositoryError>>>,
    variants: Mutex<Vec<CatalogVariantSummary>>,
    stock: Mutex<HashMap<VariantId, i64>>,
    stock_query: Mutex<Option<(TenantId, Vec<VariantId>)>>,
    cost_sheet: Mutex<Option<(VariantCostSheet, Option<Price>)>>,
    saved_cost_sheet: Mutex<Option<(TenantId, VariantId, VariantCostSheet)>>,
    material_costs: Mutex<HashMap<MaterialId, MaterialCostInfo>>,
    photos: Mutex<Vec<VariantPhotoRecord>>,
    photo_add_error: Mutex<Option<CatalogRepositoryError>>,
    photo_order: Mutex<Option<(TenantId, VariantId, Vec<VariantPhotoId>)>>,
    stored_objects: Mutex<HashMap<String, (&'static str, Vec<u8>)>>,
    product_photo: Mutex<Option<NewPhoto>>,
    product_photo_error: Mutex<Option<CatalogRepositoryError>>,
}

impl FakeCatalogRepository {
    /// O produto existe no fake quando `product_result` traz esse produto no tenant lido.
    fn has_product(&self, product_id: ProductId) -> bool {
        matches!(&*locked(&self.product_result), Some(Ok(product)) if product.id == product_id)
    }
}

#[async_trait]
impl ProductPhotoRepository for FakeCatalogRepository {
    async fn replace_product_photo(
        &self,
        _tenant_id: TenantId,
        product_id: ProductId,
        photo: NewPhoto,
    ) -> Result<(PhotoMetadata, Option<String>), CatalogRepositoryError> {
        if !self.has_product(product_id) {
            return Err(CatalogRepositoryError::NotFound);
        }
        if let Some(error) = *locked(&self.product_photo_error) {
            return Err(error);
        }
        let saved = PhotoMetadata {
            format: photo.format,
            size_bytes: photo.size_bytes,
            updated_at: "2026-12-27T12:00:00.000000Z".to_owned(),
        };
        let previous = locked(&self.product_photo)
            .replace(photo)
            .map(|previous| previous.storage_key);
        Ok((saved, previous))
    }

    async fn get_product_photo(
        &self,
        _tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<Option<StoredPhoto>, CatalogRepositoryError> {
        if !self.has_product(product_id) {
            return Err(CatalogRepositoryError::NotFound);
        }
        Ok(locked(&self.product_photo)
            .as_ref()
            .map(|photo| StoredPhoto {
                storage_key: photo.storage_key.clone(),
                format: photo.format,
            }))
    }

    async fn clear_product_photo(
        &self,
        _tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<Option<String>, CatalogRepositoryError> {
        if !self.has_product(product_id) {
            return Err(CatalogRepositoryError::NotFound);
        }
        Ok(locked(&self.product_photo)
            .take()
            .map(|photo| photo.storage_key))
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
}

#[async_trait]
impl VariantPhotoRepository for FakeCatalogRepository {
    async fn list_variant_photos(
        &self,
        _tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<Vec<VariantPhotoRecord>, CatalogRepositoryError> {
        Ok(locked(&self.photos)
            .iter()
            .filter(|photo| photo.variant_id == variant_id)
            .cloned()
            .collect())
    }

    async fn add_variant_photo(
        &self,
        _tenant_id: TenantId,
        variant_id: VariantId,
        photo: NewVariantPhoto,
    ) -> Result<VariantPhotoRecord, CatalogRepositoryError> {
        if let Some(error) = *locked(&self.photo_add_error) {
            return Err(error);
        }
        let mut photos = locked(&self.photos);
        let record = VariantPhotoRecord {
            id: photo.id,
            variant_id,
            storage_key: photo.storage_key,
            format: photo.format,
            size_bytes: photo.size_bytes,
            position: u32::try_from(photos.len()).unwrap_or(u32::MAX),
            created_at: "2026-12-26T00:00:00.000000Z".to_owned(),
        };
        photos.push(record.clone());
        Ok(record)
    }

    async fn get_variant_photo(
        &self,
        _tenant_id: TenantId,
        variant_id: VariantId,
        photo_id: VariantPhotoId,
    ) -> Result<VariantPhotoRecord, CatalogRepositoryError> {
        locked(&self.photos)
            .iter()
            .find(|photo| photo.variant_id == variant_id && photo.id == photo_id)
            .cloned()
            .ok_or(CatalogRepositoryError::NotFound)
    }

    async fn reorder_variant_photos(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        photo_ids: &[VariantPhotoId],
    ) -> Result<(), CatalogRepositoryError> {
        *locked(&self.photo_order) = Some((tenant_id, variant_id, photo_ids.to_vec()));
        Ok(())
    }

    async fn delete_variant_photo(
        &self,
        _tenant_id: TenantId,
        variant_id: VariantId,
        photo_id: VariantPhotoId,
    ) -> Result<VariantPhotoRecord, CatalogRepositoryError> {
        let mut photos = locked(&self.photos);
        let index = photos
            .iter()
            .position(|photo| photo.variant_id == variant_id && photo.id == photo_id)
            .ok_or(CatalogRepositoryError::NotFound)?;
        Ok(photos.remove(index))
    }
}

#[async_trait]
impl PhotoStorage for FakeCatalogRepository {
    async fn put_photo(
        &self,
        key: &str,
        content_type: &'static str,
        bytes: Vec<u8>,
    ) -> Result<(), PhotoStorageError> {
        locked(&self.stored_objects).insert(key.to_owned(), (content_type, bytes));
        Ok(())
    }

    async fn get_photo(&self, key: &str) -> Result<Vec<u8>, PhotoStorageError> {
        locked(&self.stored_objects)
            .get(key)
            .map(|(_, bytes)| bytes.clone())
            .ok_or(PhotoStorageError::Unavailable)
    }

    async fn delete_photo(&self, key: &str) -> Result<(), PhotoStorageError> {
        locked(&self.stored_objects).remove(key);
        Ok(())
    }
}

#[async_trait]
impl MaterialCostReader for FakeCatalogRepository {
    async fn material_costs(
        &self,
        _tenant_id: TenantId,
        material_ids: &[MaterialId],
    ) -> Result<HashMap<MaterialId, MaterialCostInfo>, CatalogRepositoryError> {
        let known = self
            .material_costs
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)?;
        Ok(material_ids
            .iter()
            .filter_map(|id| known.get(id).map(|info| (*id, info.clone())))
            .collect())
    }
}

#[async_trait]
impl VariantStockReader for FakeCatalogRepository {
    async fn stock_quantities(
        &self,
        tenant_id: TenantId,
        variant_ids: &[VariantId],
    ) -> Result<HashMap<VariantId, i64>, CatalogRepositoryError> {
        *self
            .stock_query
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? =
            Some((tenant_id, variant_ids.to_vec()));
        Ok(self
            .stock
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)?
            .clone())
    }
}

#[async_trait]
impl CatalogRepository for FakeCatalogRepository {
    async fn list_products(
        &self,
        tenant_id: TenantId,
        status: Option<ProductStatus>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CatalogProductSummary>, CatalogRepositoryError> {
        *self
            .listed_products
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? =
            Some((tenant_id, status, limit, offset));
        Ok(Vec::new())
    }

    async fn list_categories(
        &self,
        tenant_id: TenantId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CatalogCategorySummary>, CatalogRepositoryError> {
        *self
            .listed_categories
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? = Some((tenant_id, limit, offset));
        Ok(Vec::new())
    }

    async fn list_variants(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CatalogVariantSummary>, CatalogRepositoryError> {
        *self
            .listed_variants
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? =
            Some((tenant_id, product_id, limit, offset));
        Ok(self
            .variants
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)?
            .clone())
    }

    async fn get_product(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<CatalogProductSummary, CatalogRepositoryError> {
        *self
            .read_product
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? = Some((tenant_id, product_id));
        self.product_result
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)?
            .clone()
            .unwrap_or(Err(CatalogRepositoryError::NotFound))
    }

    async fn list_product_categories(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<Vec<CatalogCategorySummary>, CatalogRepositoryError> {
        *self
            .listed_product_categories
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? = Some((tenant_id, product_id));
        self.product_categories_result
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)?
            .clone()
            .unwrap_or_else(|| Ok(Vec::new()))
    }

    async fn get_variant_cost_sheet(
        &self,
        _tenant_id: TenantId,
        _variant_id: VariantId,
    ) -> Result<(VariantCostSheet, Option<Price>), CatalogRepositoryError> {
        self.cost_sheet
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)?
            .clone()
            .ok_or(CatalogRepositoryError::NotFound)
    }

    async fn replace_variant_cost_sheet(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
        sheet: VariantCostSheet,
    ) -> Result<(), CatalogRepositoryError> {
        *self
            .saved_cost_sheet
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? = Some((tenant_id, variant_id, sheet));
        Ok(())
    }

    async fn create_product(&self, product: Product) -> Result<(), CatalogRepositoryError> {
        *self
            .product
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? = Some(product);
        Ok(())
    }

    async fn create_category(&self, category: Category) -> Result<(), CatalogRepositoryError> {
        *self
            .category
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? = Some(category);
        Ok(())
    }

    async fn create_variant(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        variant: ProductVariant,
        colors: Vec<OptionColorChange>,
    ) -> Result<(), CatalogRepositoryError> {
        if let Some(error) = *self
            .variant_error
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)?
        {
            return Err(error);
        }
        *self
            .created_variant
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? = Some((tenant_id, product_id, variant));
        *self
            .variant_colors
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? = colors;
        Ok(())
    }

    async fn archive_variant(
        &self,
        tenant_id: TenantId,
        variant_id: VariantId,
    ) -> Result<(), CatalogRepositoryError> {
        *self
            .archived_variant
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? = Some((tenant_id, variant_id));
        Ok(())
    }

    async fn update_variant(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        variant: ProductVariant,
        colors: Vec<OptionColorChange>,
    ) -> Result<(), CatalogRepositoryError> {
        if let Some(error) = *self
            .variant_error
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)?
        {
            return Err(error);
        }
        *self
            .updated_variant
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? = Some((tenant_id, product_id, variant));
        *self
            .variant_colors
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? = colors;
        Ok(())
    }

    async fn replace_product_categories(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        category_ids: Vec<CategoryId>,
    ) -> Result<(), CatalogRepositoryError> {
        *self
            .assigned_categories
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? =
            Some((tenant_id, product_id, category_ids));
        Ok(())
    }

    async fn activate_product(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<(), CatalogRepositoryError> {
        *self
            .activated_product
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? = Some((tenant_id, product_id));
        Ok(())
    }

    async fn archive_product(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
    ) -> Result<(), CatalogRepositoryError> {
        *self
            .archived_product
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? = Some((tenant_id, product_id));
        Ok(())
    }

    async fn update_product(
        &self,
        tenant_id: TenantId,
        product_id: ProductId,
        changes: ProductChanges,
    ) -> Result<(), CatalogRepositoryError> {
        *self
            .updated_product
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? = Some((tenant_id, product_id, changes));
        Ok(())
    }

    async fn update_category(
        &self,
        tenant_id: TenantId,
        category_id: CategoryId,
        name: String,
        slug: Option<String>,
        parent_category_id: Option<CategoryId>,
    ) -> Result<(), CatalogRepositoryError> {
        *self
            .updated_category
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)? =
            Some((tenant_id, category_id, name, slug, parent_category_id));
        Ok(())
    }

    async fn delete_category(
        &self,
        _tenant_id: TenantId,
        _category_id: CategoryId,
    ) -> Result<(), CatalogRepositoryError> {
        match *self
            .category_delete_error
            .lock()
            .map_err(|_| CatalogRepositoryError::Storage)?
        {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

struct FakeIdentityRepository {
    snapshot: IdentitySnapshot,
}

#[async_trait]
impl IdentityRepository for FakeIdentityRepository {
    async fn user_by_email(&self, _email: &str) -> Result<Option<UserRecord>, RepositoryError> {
        Ok(None)
    }

    async fn create_session(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
        _expires_at_unix: i64,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn session_is_active(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
    ) -> Result<bool, RepositoryError> {
        Ok(true)
    }

    async fn revoke_session(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn identity_snapshot(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
    ) -> Result<Option<IdentitySnapshot>, RepositoryError> {
        Ok(Some(self.snapshot.clone()))
    }

    async fn select_tenant(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
        _tenant_id: TenantId,
    ) -> Result<bool, RepositoryError> {
        Ok(false)
    }

    async fn bootstrap_owner(
        &self,
        _user: &User,
        _password_hash: &str,
        _tenant: &Tenant,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn list_audit_events(
        &self,
        _tenant_id: TenantId,
        _filter: crate::identity::application::AuditEventFilter,
    ) -> Result<Vec<crate::identity::application::AuditEventSummary>, RepositoryError> {
        Ok(Vec::new())
    }
}

fn service(
    role: Role,
) -> (
    CatalogService,
    AuthenticatedSession,
    TenantId,
    Arc<FakeCatalogRepository>,
) {
    let user_id = UserId(Uuid::new_v4());
    let tenant_id = TenantId(Uuid::new_v4());
    let session_id = SessionId(Uuid::new_v4());
    let identity = IdentityService::new(
        Arc::new(FakeIdentityRepository {
            snapshot: IdentitySnapshot {
                user: User {
                    id: user_id,
                    email: "admin@example.test".to_owned(),
                },
                memberships: vec![TenantMembership {
                    tenant: Tenant {
                        id: tenant_id,
                        name: "Shop".to_owned(),
                        slug: "shop".to_owned(),
                    },
                    membership: Membership {
                        user_id,
                        tenant_id,
                        is_owner: false,
                        role,
                    },
                }],
                active_tenant_id: Some(tenant_id),
            },
        }),
        JWT_SECRET,
    )
    .unwrap_or_else(|error| panic!("test identity must be valid: {error}"));
    let repository = Arc::new(FakeCatalogRepository::default());
    (
        CatalogService::new(
            identity,
            repository.clone(),
            repository.clone(),
            repository.clone(),
            repository.clone(),
            repository.clone(),
            repository.clone(),
        ),
        AuthenticatedSession {
            user_id,
            session_id,
        },
        tenant_id,
        repository,
    )
}

#[tokio::test]
async fn product_creation_uses_authorized_active_tenant() {
    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);

    let product_id = service
        .create_product(
            &actor,
            product_input("Camisa", Some("  Algodão  "), Some("89.9")),
        )
        .await
        .unwrap_or_else(|error| panic!("authorized product creation must succeed: {error}"));

    let saved_product = repository
        .product
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
        .clone()
        .unwrap_or_else(|| panic!("created product must be persisted"));
    assert_eq!(saved_product.id(), product_id);
    assert_eq!(saved_product.tenant_id(), tenant_id);
    assert_eq!(saved_product.description(), Some("Algodão"));
    assert_eq!(saved_product.price(), Some(price("89.90")));
}

#[tokio::test]
async fn product_and_variant_prices_must_be_non_negative_with_two_places() {
    let (service, actor, _, repository) = service(Role::CatalogManager);
    let product_id = ProductId(Uuid::new_v4());
    for invalid in ["-1", "1.001"] {
        assert_eq!(
            service
                .create_product(&actor, product_input("Camisa", None, Some(invalid)))
                .await,
            Err(CatalogApplicationError::Validation),
            "{invalid}"
        );
        assert_eq!(
            service
                .update_product(
                    &actor,
                    product_id,
                    product_input("Camisa", None, Some(invalid))
                )
                .await,
            Err(CatalogApplicationError::Validation),
            "{invalid}"
        );
        assert_eq!(
            service
                .create_variant(&actor, product_id, variant_input("SKU-1", Some(invalid)))
                .await,
            Err(CatalogApplicationError::Validation),
            "{invalid}"
        );
    }
    assert!(
        repository
            .product
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
            .is_none()
    );
}

#[tokio::test]
async fn price_rules_from_the_repository_map_to_specific_errors() {
    for (repository_error, expected) in [
        (
            CatalogRepositoryError::ProductNeedsPrice,
            CatalogApplicationError::ProductNeedsPrice,
        ),
        (
            CatalogRepositoryError::ActiveVariantNeedsPrice,
            CatalogApplicationError::ActiveVariantNeedsPrice,
        ),
    ] {
        let (service, actor, _, repository) = service(Role::CatalogManager);
        *repository
            .variant_error
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")) =
            Some(repository_error);
        assert_eq!(
            service
                .create_variant(
                    &actor,
                    ProductId(Uuid::new_v4()),
                    variant_input("SKU-1", None)
                )
                .await,
            Err(expected)
        );
    }
}

fn price(value: &str) -> Price {
    let amount = value
        .parse()
        .unwrap_or_else(|error| panic!("valid decimal {value}: {error}"));
    Price::new(amount).unwrap_or_else(|error| panic!("valid price {value}: {error}"))
}

fn product_input<'a>(
    name: &'a str,
    description: Option<&'a str>,
    amount: Option<&str>,
) -> ProductInput<'a> {
    ProductInput {
        name,
        slug: None,
        description,
        price: amount.map(|value| {
            value
                .parse()
                .unwrap_or_else(|error| panic!("valid decimal {value}: {error}"))
        }),
        requires_height: None,
        package: None,
    }
}

fn variant_input<'a>(sku: &'a str, amount: Option<&str>) -> VariantInput<'a> {
    VariantInput {
        name: "Azul P",
        sku,
        options: Vec::new(),
        colors: Vec::new(),
        price: amount.map(|value| {
            value
                .parse()
                .unwrap_or_else(|error| panic!("valid decimal {value}: {error}"))
        }),
    }
}

#[tokio::test]
async fn product_creation_is_denied_without_catalog_write_permission() {
    let (service, actor, _, repository) = service(Role::Auditor);

    assert_eq!(
        service
            .create_product(&actor, product_input("Camisa", None, None))
            .await,
        Err(CatalogApplicationError::Forbidden)
    );
    assert!(
        repository
            .product
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
            .is_none()
    );
}

#[tokio::test]
async fn product_activation_uses_authorized_active_tenant() {
    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);
    let product_id = ProductId(Uuid::new_v4());

    service
        .activate_product(&actor, product_id)
        .await
        .unwrap_or_else(|error| panic!("authorized product activation must succeed: {error}"));

    assert_eq!(
        *repository
            .activated_product
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")),
        Some((tenant_id, product_id))
    );
}

#[tokio::test]
async fn product_archiving_uses_authorized_active_tenant() {
    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);
    let product_id = ProductId(Uuid::new_v4());

    service
        .archive_product(&actor, product_id)
        .await
        .unwrap_or_else(|error| panic!("authorized product archiving must succeed: {error}"));

    assert_eq!(
        *repository
            .archived_product
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")),
        Some((tenant_id, product_id))
    );
}

#[tokio::test]
async fn category_creation_uses_authorized_active_tenant() {
    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);

    let category_id = service
        .create_category(&actor, "Roupas", None, None)
        .await
        .unwrap_or_else(|error| panic!("authorized category creation must succeed: {error}"));

    let saved_category = repository
        .category
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
        .clone()
        .unwrap_or_else(|| panic!("created category must be persisted"));
    assert_eq!(saved_category.id(), category_id);
    assert_eq!(saved_category.tenant_id(), tenant_id);
}

#[tokio::test]
async fn product_update_uses_authorized_tenant_and_optional_explicit_slug() {
    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);
    let product_id = ProductId(Uuid::new_v4());

    service
        .update_product(
            &actor,
            product_id,
            product_input("Camiseta Premium", None, Some("120")),
        )
        .await
        .unwrap_or_else(|error| panic!("authorized product update must succeed: {error}"));

    assert_eq!(
        *repository
            .updated_product
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")),
        Some((
            tenant_id,
            product_id,
            ProductChanges {
                name: "Camiseta Premium".to_owned(),
                slug: None,
                description: None,
                price: Some(price("120.00")),
                requires_height: true,
                package: None,
            }
        ))
    );
}

#[tokio::test]
async fn category_update_uses_authorized_tenant_and_optional_explicit_slug() {
    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);
    let category_id = CategoryId(Uuid::new_v4());
    let parent_category_id = CategoryId(Uuid::new_v4());

    service
        .update_category(
            &actor,
            category_id,
            "Vestuário",
            Some("vestuario"),
            Some(parent_category_id),
        )
        .await
        .unwrap_or_else(|error| panic!("authorized category update must succeed: {error}"));

    assert_eq!(
        *repository
            .updated_category
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")),
        Some((
            tenant_id,
            category_id,
            "Vestuário".to_owned(),
            Some("vestuario".to_owned()),
            Some(parent_category_id)
        ))
    );
}

#[tokio::test]
async fn deleting_referenced_category_returns_conflict() {
    let (service, actor, _, repository) = service(Role::CatalogManager);
    *repository
        .category_delete_error
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")) =
        Some(CatalogRepositoryError::Conflict);

    assert_eq!(
        service
            .delete_category(&actor, CategoryId(Uuid::new_v4()))
            .await,
        Err(CatalogApplicationError::Conflict)
    );
}

#[tokio::test]
async fn variant_creation_validates_sku_and_uses_authorized_tenant() {
    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);
    let product_id = ProductId(Uuid::new_v4());

    service
        .create_variant(
            &actor,
            product_id,
            VariantInput {
                name: " Vermelha ",
                sku: " sku-1 ",
                options: vec![VariantOption::new(" Color ", " Red ")],
                colors: vec![OptionColorInput {
                    name: " Color ",
                    value: " Red ",
                    color: Some("#CC0000"),
                }],
                price: Some("99.5".parse().unwrap_or_default()),
            },
        )
        .await
        .unwrap_or_else(|error| panic!("valid variant creation must succeed: {error}"));

    let saved_variant = repository
        .created_variant
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
        .clone()
        .unwrap_or_else(|| panic!("created variant must be persisted"));
    assert_eq!(saved_variant.0, tenant_id);
    assert_eq!(saved_variant.1, product_id);
    assert_eq!(saved_variant.2.sku(), "SKU-1");
    assert_eq!(saved_variant.2.name(), "Vermelha");
    assert_eq!(saved_variant.2.price(), Some(price("99.50")));
    assert_eq!(
        *repository
            .variant_colors
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")),
        vec![OptionColorChange {
            name: "Color".to_owned(),
            value: "Red".to_owned(),
            color: Some(
                OptionColor::new("#cc0000")
                    .unwrap_or_else(|error| panic!("valid color must be accepted: {error}"))
            ),
        }]
    );
}

#[tokio::test]
async fn variant_with_an_invalid_option_color_is_refused_before_saving() {
    let (service, actor, _, repository) = service(Role::CatalogManager);
    let input = || VariantInput {
        name: "Azul",
        sku: "sku-3",
        options: vec![VariantOption::new("Cor", "Azul")],
        colors: vec![OptionColorInput {
            name: "Cor",
            value: "Azul",
            color: Some("azul"),
        }],
        price: None,
    };
    let product_id = ProductId(Uuid::new_v4());

    assert_eq!(
        service.create_variant(&actor, product_id, input()).await,
        Err(CatalogApplicationError::Validation)
    );
    assert_eq!(
        service
            .update_variant(&actor, product_id, VariantId(Uuid::new_v4()), input())
            .await,
        Err(CatalogApplicationError::Validation)
    );
    assert!(
        repository
            .created_variant
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
            .is_none()
    );
    assert!(
        repository
            .updated_variant
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
            .is_none()
    );
}

#[tokio::test]
async fn product_category_assignment_uses_authorized_tenant() {
    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);
    let product_id = ProductId(Uuid::new_v4());
    let category_ids = vec![CategoryId(Uuid::new_v4()), CategoryId(Uuid::new_v4())];

    service
        .assign_categories(&actor, product_id, category_ids.clone())
        .await
        .unwrap_or_else(|error| panic!("authorized category assignment must succeed: {error}"));

    assert_eq!(
        *repository
            .assigned_categories
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")),
        Some((tenant_id, product_id, category_ids))
    );
}

#[tokio::test]
async fn product_listing_uses_authorized_tenant_and_validates_pagination() {
    let (service, actor, tenant_id, repository) = service(Role::Auditor);

    service
        .list_products(&actor, Some(ProductStatus::Draft), 25, 50)
        .await
        .unwrap_or_else(|error| panic!("authorized product listing must succeed: {error}"));
    assert_eq!(
        *repository
            .listed_products
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")),
        Some((tenant_id, Some(ProductStatus::Draft), 25, 50))
    );

    assert_eq!(
        service.list_products(&actor, None, 101, 0).await,
        Err(CatalogApplicationError::Validation)
    );
}

#[tokio::test]
async fn category_and_variant_listings_use_authorized_tenant() {
    let (service, actor, tenant_id, repository) = service(Role::Auditor);
    let product_id = ProductId(Uuid::new_v4());

    service
        .list_categories(&actor, 25, 0)
        .await
        .unwrap_or_else(|error| panic!("authorized category listing must succeed: {error}"));
    service
        .list_variants(&actor, product_id, 25, 0)
        .await
        .unwrap_or_else(|error| panic!("authorized variant listing must succeed: {error}"));

    assert_eq!(
        *repository
            .listed_categories
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")),
        Some((tenant_id, 25, 0))
    );
    assert_eq!(
        *repository
            .listed_variants
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")),
        Some((tenant_id, product_id, 25, 0))
    );
}

#[tokio::test]
async fn variant_archiving_uses_authorized_tenant() {
    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);
    let variant_id = VariantId(Uuid::new_v4());

    service
        .archive_variant(&actor, variant_id)
        .await
        .unwrap_or_else(|error| panic!("authorized variant archival must succeed: {error}"));

    assert_eq!(
        *repository
            .archived_variant
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")),
        Some((tenant_id, variant_id))
    );
}

#[tokio::test]
async fn variant_update_uses_authorized_tenant_and_validates_options() {
    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);
    let product_id = ProductId(Uuid::new_v4());
    let variant_id = VariantId(Uuid::new_v4());
    let options = vec![VariantOption::new("Color", "Blue")];

    service
        .update_variant(
            &actor,
            product_id,
            variant_id,
            VariantInput {
                name: "Azul",
                sku: " sku-2 ",
                options: options.clone(),
                colors: vec![OptionColorInput {
                    name: "Color",
                    value: "Blue",
                    color: None,
                }],
                price: None,
            },
        )
        .await
        .unwrap_or_else(|error| panic!("authorized variant update must succeed: {error}"));

    let updated = repository
        .updated_variant
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
        .clone()
        .unwrap_or_else(|| panic!("updated variant must be persisted"));
    assert_eq!(updated.0, tenant_id);
    assert_eq!(updated.1, product_id);
    assert_eq!(updated.2.id(), variant_id);
    assert_eq!(updated.2.sku(), "SKU-2");
    assert_eq!(updated.2.options(), options);
    let colors = repository
        .variant_colors
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
        .clone();
    assert_eq!(colors.len(), 1);
    assert_eq!(colors[0].color, None);
}

#[tokio::test]
async fn product_category_assignment_collapses_repeated_ids_keeping_first_occurrence() {
    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);
    let product_id = ProductId(Uuid::new_v4());
    let first = CategoryId(Uuid::new_v4());
    let second = CategoryId(Uuid::new_v4());

    service
        .assign_categories(&actor, product_id, vec![first, second, first, second])
        .await
        .unwrap_or_else(|error| panic!("repeated category IDs must be accepted: {error}"));

    assert_eq!(
        *repository
            .assigned_categories
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")),
        Some((tenant_id, product_id, vec![first, second]))
    );
}

#[tokio::test]
async fn product_categories_reading_uses_authorized_tenant_and_returns_full_list() {
    let (service, actor, tenant_id, repository) = service(Role::Auditor);
    let product_id = ProductId(Uuid::new_v4());
    let categories = vec![CatalogCategorySummary {
        id: CategoryId(Uuid::new_v4()),
        name: "Camisas".to_owned(),
        slug: "camisas".to_owned(),
        parent_category_id: None,
    }];
    *repository
        .product_categories_result
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")) =
        Some(Ok(categories.clone()));

    let listed = service
        .list_product_categories(&actor, product_id)
        .await
        .unwrap_or_else(|error| panic!("authorized category reading must succeed: {error}"));

    assert_eq!(listed, categories);
    assert_eq!(
        *repository
            .listed_product_categories
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")),
        Some((tenant_id, product_id))
    );
}

#[tokio::test]
async fn product_categories_reading_requires_catalog_read_permission() {
    let (service, actor, _, repository) = service(Role::CustomerManager);

    assert_eq!(
        service
            .list_product_categories(&actor, ProductId(Uuid::new_v4()))
            .await,
        Err(CatalogApplicationError::Forbidden)
    );
    assert!(
        repository
            .listed_product_categories
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
            .is_none()
    );
}

#[tokio::test]
async fn product_categories_reading_maps_missing_product_to_not_found() {
    let (service, actor, _, repository) = service(Role::CatalogManager);
    *repository
        .product_categories_result
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")) =
        Some(Err(CatalogRepositoryError::NotFound));

    assert_eq!(
        service
            .list_product_categories(&actor, ProductId(Uuid::new_v4()))
            .await,
        Err(CatalogApplicationError::NotFound)
    );
}

#[tokio::test]
async fn product_reading_uses_authorized_tenant() {
    let (service, actor, tenant_id, repository) = service(Role::Auditor);
    let product = CatalogProductSummary {
        id: ProductId(Uuid::new_v4()),
        name: "Camisa".to_owned(),
        slug: "camisa".to_owned(),
        description: Some("Algodão".to_owned()),
        price: Some(price("79.90")),
        status: ProductStatus::Archived,
        requires_height: true,
        package: None,
        variant_count: 2,
        photo: None,
    };
    *repository
        .product_result
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")) =
        Some(Ok(product.clone()));

    assert_eq!(
        service.get_product(&actor, product.id).await,
        Ok(product.clone())
    );
    assert_eq!(
        *repository
            .read_product
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")),
        Some((tenant_id, product.id))
    );
}

#[tokio::test]
async fn product_reading_requires_catalog_read_and_maps_missing_product() {
    let (forbidden_service, actor, _, repository) = service(Role::CustomerManager);
    assert_eq!(
        forbidden_service
            .get_product(&actor, ProductId(Uuid::new_v4()))
            .await,
        Err(CatalogApplicationError::Forbidden)
    );
    assert!(
        repository
            .read_product
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
            .is_none()
    );

    let (service, actor, _, _) = service(Role::CatalogManager);
    assert_eq!(
        service.get_product(&actor, ProductId(Uuid::new_v4())).await,
        Err(CatalogApplicationError::NotFound)
    );
}

#[tokio::test]
async fn variant_uniqueness_conflicts_stay_distinguishable() {
    for (repository_error, expected) in [
        (
            CatalogRepositoryError::DuplicateSku,
            CatalogApplicationError::DuplicateSku,
        ),
        (
            CatalogRepositoryError::DuplicateVariantCombination,
            CatalogApplicationError::DuplicateVariantCombination,
        ),
        (
            CatalogRepositoryError::Conflict,
            CatalogApplicationError::Conflict,
        ),
    ] {
        let (service, actor, _, repository) = service(Role::CatalogManager);
        *repository
            .variant_error
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")) =
            Some(repository_error);
        let product_id = ProductId(Uuid::new_v4());

        assert_eq!(
            service
                .create_variant(&actor, product_id, variant_input("SKU-1", None))
                .await,
            Err(expected)
        );
        assert_eq!(
            service
                .update_variant(
                    &actor,
                    product_id,
                    VariantId(Uuid::new_v4()),
                    variant_input("SKU-1", None)
                )
                .await,
            Err(expected)
        );
    }
}

fn listed_variant(product_id: ProductId, sku: &str) -> CatalogVariantSummary {
    CatalogVariantSummary {
        id: VariantId(Uuid::new_v4()),
        product_id,
        name: sku.to_owned(),
        sku: sku.to_owned(),
        options: Vec::new(),
        price: None,
        effective_price: None,
        status: VariantStatus::Active,
        stock_quantity: 0,
    }
}

#[tokio::test]
async fn variant_listing_carries_the_stock_quantity_from_inventory() {
    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);
    let product_id = ProductId(Uuid::new_v4());
    let stocked = listed_variant(product_id, "SKU-1");
    let empty = listed_variant(product_id, "SKU-2");
    *repository
        .variants
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")) =
        vec![stocked.clone(), empty.clone()];
    repository
        .stock
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
        .insert(stocked.id, 12);

    let variants = service
        .list_variants(&actor, product_id, 25, 0)
        .await
        .unwrap_or_else(|error| panic!("authorized variant listing must succeed: {error}"));

    assert_eq!(
        variants
            .iter()
            .map(|variant| variant.stock_quantity)
            .collect::<Vec<_>>(),
        vec![12, 0]
    );
    assert_eq!(
        *repository
            .stock_query
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")),
        Some((tenant_id, vec![stocked.id, empty.id]))
    );
}

fn decimal(value: &str) -> rust_decimal::Decimal {
    value
        .parse()
        .unwrap_or_else(|error| panic!("valid decimal {value}: {error}"))
}

#[tokio::test]
async fn variant_costs_combine_the_sheet_with_current_material_costs() {
    let (service, actor, _, repository) = service(Role::Auditor);
    let (linen, button) = (MaterialId(Uuid::new_v4()), MaterialId(Uuid::new_v4()));
    let sheet = VariantCostSheet::new(
        vec![
            VariantMaterial {
                material_id: linen,
                quantity: MaterialQuantity::new(decimal("1.5"))
                    .unwrap_or_else(|error| panic!("{error}")),
            },
            VariantMaterial {
                material_id: button,
                quantity: MaterialQuantity::new(decimal("2"))
                    .unwrap_or_else(|error| panic!("{error}")),
            },
        ],
        price("12"),
        price("3.5"),
        LossPercent::new(decimal("10")).unwrap_or_else(|error| panic!("{error}")),
    )
    .unwrap_or_else(|error| panic!("valid sheet: {error}"));
    *repository
        .cost_sheet
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")) =
        Some((sheet, Some(price("89.90"))));
    repository
        .material_costs
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
        .extend([
            (
                linen,
                MaterialCostInfo {
                    name: "Linho".to_owned(),
                    base_unit: "m".to_owned(),
                    unit_cost: Some(decimal("20")),
                },
            ),
            (
                button,
                MaterialCostInfo {
                    name: "Botão".to_owned(),
                    base_unit: "unit".to_owned(),
                    unit_cost: Some(decimal("0.35")),
                },
            ),
        ]);

    let report = service
        .variant_costs(&actor, VariantId(Uuid::new_v4()))
        .await
        .unwrap_or_else(|error| panic!("catalog readers see costs: {error}"));

    assert_eq!(report.breakdown.total_cost, Some(decimal("49.27")));
    assert_eq!(report.breakdown.margin, Some(decimal("40.63")));
    assert_eq!(report.effective_price, Some(price("89.90")));
    assert_eq!(
        report.materials.get(&linen).map(|info| info.name.as_str()),
        Some("Linho")
    );
}

#[tokio::test]
async fn variant_costs_are_edited_with_catalog_write_and_validated() {
    let material_id = MaterialId(Uuid::new_v4());
    let input = |labor: &str, materials: Vec<(MaterialId, &str)>| VariantCostInput {
        materials: materials
            .into_iter()
            .map(|(id, quantity)| (id, decimal(quantity)))
            .collect(),
        labor_cost: decimal(labor),
        machine_cost: decimal("1"),
        loss_percent: decimal("5"),
    };
    let variant_id = VariantId(Uuid::new_v4());

    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);
    service
        .set_variant_costs(&actor, variant_id, input("10", vec![(material_id, "0.75")]))
        .await
        .unwrap_or_else(|error| panic!("catalog writers edit costs: {error}"));
    let (saved_tenant, saved_variant, saved) = repository
        .saved_cost_sheet
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
        .clone()
        .unwrap_or_else(|| panic!("sheet must be saved"));
    assert_eq!((saved_tenant, saved_variant), (tenant_id, variant_id));
    assert_eq!(saved.labor_cost(), price("10"));
    assert_eq!(saved.materials()[0].quantity.amount(), decimal("0.75"));

    for invalid in [
        input("-1", Vec::new()),
        input("1.001", Vec::new()),
        input("1", vec![(material_id, "0")]),
        input("1", vec![(material_id, "1"), (material_id, "2")]),
    ] {
        assert_eq!(
            service.set_variant_costs(&actor, variant_id, invalid).await,
            Err(CatalogApplicationError::Validation)
        );
    }

    let (reader, reader_actor, _, repository) = self::service(Role::Auditor);
    assert_eq!(
        reader
            .set_variant_costs(&reader_actor, variant_id, input("10", Vec::new()))
            .await,
        Err(CatalogApplicationError::Forbidden)
    );
    assert!(
        repository
            .saved_cost_sheet
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
            .is_none()
    );
}

#[tokio::test]
async fn variant_costs_require_catalog_read() {
    let (service, actor, _, _) = service(Role::ProcurementManager);
    assert_eq!(
        service
            .variant_costs(&actor, VariantId(Uuid::new_v4()))
            .await
            .map(|_| ()),
        Err(CatalogApplicationError::Forbidden)
    );
}

const JPEG_PHOTO: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];

#[tokio::test]
async fn photos_are_stored_listed_read_and_deleted() {
    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);
    let variant_id = VariantId(Uuid::new_v4());

    let first = service
        .upload_variant_photo(&actor, variant_id, JPEG_PHOTO.to_vec())
        .await
        .unwrap_or_else(|error| panic!("valid photo must be uploaded: {error}"));
    assert_eq!(first.format, PhotoFormat::Jpeg);
    assert_eq!(first.size_bytes, 10);
    assert_eq!(first.position, 0);
    assert_eq!(
        first.storage_key,
        format!(
            "tenants/{}/catalog/variants/{}/photos/{}",
            tenant_id.0, variant_id.0, first.id.0
        )
    );
    assert_eq!(
        locked(&repository.stored_objects).get(&first.storage_key),
        Some(&("image/jpeg", JPEG_PHOTO.to_vec()))
    );

    let listed = service
        .list_variant_photos(&actor, variant_id)
        .await
        .unwrap_or_else(|error| panic!("photos must be listed: {error}"));
    assert_eq!(listed, vec![first.clone()]);

    let content = service
        .variant_photo_content(&actor, variant_id, first.id)
        .await
        .unwrap_or_else(|error| panic!("photo content must be read: {error}"));
    assert_eq!(content.format, PhotoFormat::Jpeg);
    assert_eq!(content.bytes, JPEG_PHOTO);

    service
        .delete_variant_photo(&actor, variant_id, first.id)
        .await
        .unwrap_or_else(|error| panic!("photo must be deleted: {error}"));
    assert!(locked(&repository.photos).is_empty());
    assert!(locked(&repository.stored_objects).is_empty());
    assert_eq!(
        service
            .delete_variant_photo(&actor, variant_id, first.id)
            .await,
        Err(CatalogApplicationError::NotFound)
    );
}

#[tokio::test]
async fn invalid_photos_never_reach_the_storage() {
    let (service, actor, _, repository) = service(Role::CatalogManager);
    let variant_id = VariantId(Uuid::new_v4());
    let mut too_large = vec![0_u8; PHOTO_MAX_BYTES + 1];
    too_large[..JPEG_PHOTO.len()].copy_from_slice(JPEG_PHOTO);
    for (bytes, expected) in [
        (Vec::new(), CatalogApplicationError::Validation),
        (
            b"GIF89a....".to_vec(),
            CatalogApplicationError::UnsupportedPhotoType,
        ),
        (too_large, CatalogApplicationError::PhotoTooLarge),
    ] {
        assert_eq!(
            service
                .upload_variant_photo(&actor, variant_id, bytes)
                .await,
            Err(expected)
        );
    }

    for _ in 0..PHOTOS_PER_VARIANT_MAX {
        service
            .upload_variant_photo(&actor, variant_id, JPEG_PHOTO.to_vec())
            .await
            .unwrap_or_else(|error| panic!("photo under the limit must be uploaded: {error}"));
    }
    assert_eq!(
        service
            .upload_variant_photo(&actor, variant_id, JPEG_PHOTO.to_vec())
            .await,
        Err(CatalogApplicationError::PhotoLimitReached)
    );
    assert_eq!(
        locked(&repository.stored_objects).len(),
        PHOTOS_PER_VARIANT_MAX
    );
}

#[tokio::test]
async fn a_photo_that_cannot_be_recorded_is_removed_from_the_storage() {
    let (service, actor, _, repository) = service(Role::CatalogManager);
    *locked(&repository.photo_add_error) = Some(CatalogRepositoryError::PhotoLimitReached);

    assert_eq!(
        service
            .upload_variant_photo(&actor, VariantId(Uuid::new_v4()), JPEG_PHOTO.to_vec())
            .await,
        Err(CatalogApplicationError::PhotoLimitReached)
    );
    assert!(locked(&repository.stored_objects).is_empty());
}

#[tokio::test]
async fn photo_order_is_passed_to_the_repository_and_bounded() {
    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);
    let variant_id = VariantId(Uuid::new_v4());
    let order = vec![
        VariantPhotoId(Uuid::new_v4()),
        VariantPhotoId(Uuid::new_v4()),
    ];

    service
        .reorder_variant_photos(&actor, variant_id, order.clone())
        .await
        .unwrap_or_else(|error| panic!("photo order must be saved: {error}"));
    assert_eq!(
        *locked(&repository.photo_order),
        Some((tenant_id, variant_id, order))
    );

    let too_many = (0..=PHOTOS_PER_VARIANT_MAX)
        .map(|_| VariantPhotoId(Uuid::new_v4()))
        .collect();
    assert_eq!(
        service
            .reorder_variant_photos(&actor, variant_id, too_many)
            .await,
        Err(CatalogApplicationError::Validation)
    );
}

#[tokio::test]
async fn photos_follow_catalog_read_and_write_permissions() {
    let variant_id = VariantId(Uuid::new_v4());
    let photo_id = VariantPhotoId(Uuid::new_v4());

    let (reader, actor, _, repository) = service(Role::InventoryManager);
    assert_eq!(
        reader.list_variant_photos(&actor, variant_id).await,
        Ok(Vec::new())
    );
    assert_eq!(
        reader
            .upload_variant_photo(&actor, variant_id, JPEG_PHOTO.to_vec())
            .await,
        Err(CatalogApplicationError::Forbidden)
    );
    assert_eq!(
        reader
            .reorder_variant_photos(&actor, variant_id, Vec::new())
            .await,
        Err(CatalogApplicationError::Forbidden)
    );
    assert_eq!(
        reader
            .delete_variant_photo(&actor, variant_id, photo_id)
            .await,
        Err(CatalogApplicationError::Forbidden)
    );
    assert!(locked(&repository.stored_objects).is_empty());

    let (outsider, actor, _, _) = service(Role::ProcurementManager);
    assert_eq!(
        outsider.list_variant_photos(&actor, variant_id).await,
        Err(CatalogApplicationError::Forbidden)
    );
    assert_eq!(
        outsider
            .variant_photo_content(&actor, variant_id, photo_id)
            .await,
        Err(CatalogApplicationError::Forbidden)
    );
}

const PNG_PHOTO: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00];

/// Registra no fake um produto do tenant do ator e devolve o id.
fn existing_product(repository: &FakeCatalogRepository) -> ProductId {
    let id = ProductId(Uuid::new_v4());
    *locked(&repository.product_result) = Some(Ok(CatalogProductSummary {
        id,
        name: "Camisa".to_owned(),
        slug: "camisa".to_owned(),
        description: None,
        price: None,
        status: ProductStatus::Draft,
        requires_height: true,
        package: None,
        variant_count: 0,
        photo: None,
    }));
    id
}

#[tokio::test]
async fn product_photo_is_stored_read_replaced_and_removed() {
    let (service, actor, tenant_id, repository) = service(Role::CatalogManager);
    let product_id = existing_product(&repository);
    let photo = service
        .set_product_photo(&actor, product_id, JPEG_PHOTO.to_vec())
        .await
        .unwrap_or_else(|error| panic!("valid photo must be stored: {error}"));
    assert_eq!(photo.format, PhotoFormat::Jpeg);
    assert_eq!(photo.size_bytes, 10);
    let first_key = locked(&repository.product_photo)
        .as_ref()
        .map(|photo| photo.storage_key.clone())
        .unwrap_or_else(|| panic!("photo must be recorded"));
    let prefix = format!(
        "tenants/{}/catalog/products/{}/photo/",
        tenant_id.0, product_id.0
    );
    assert!(first_key.starts_with(&prefix), "{first_key}");
    assert_eq!(
        locked(&repository.stored_objects).get(&first_key),
        Some(&("image/jpeg", JPEG_PHOTO.to_vec()))
    );

    let content = service
        .product_photo_content(&actor, product_id)
        .await
        .unwrap_or_else(|error| panic!("photo content must be read: {error}"));
    assert_eq!(content.format, PhotoFormat::Jpeg);
    assert_eq!(content.bytes, JPEG_PHOTO);

    // A nova foto usa outra chave; a anterior sai do storage depois de gravada a nova.
    let replaced = service
        .set_product_photo(&actor, product_id, PNG_PHOTO.to_vec())
        .await
        .unwrap_or_else(|error| panic!("photo must be replaced: {error}"));
    assert_eq!(replaced.format, PhotoFormat::Png);
    {
        let objects = locked(&repository.stored_objects);
        assert_eq!(objects.len(), 1);
        assert!(!objects.contains_key(&first_key));
    }

    service
        .delete_product_photo(&actor, product_id)
        .await
        .unwrap_or_else(|error| panic!("photo must be removed: {error}"));
    assert!(locked(&repository.product_photo).is_none());
    assert!(locked(&repository.stored_objects).is_empty());
    assert_eq!(
        service.delete_product_photo(&actor, product_id).await,
        Err(CatalogApplicationError::NotFound)
    );
    assert_eq!(
        service.product_photo_content(&actor, product_id).await,
        Err(CatalogApplicationError::NotFound)
    );
}

#[tokio::test]
async fn invalid_product_photos_never_reach_the_storage() {
    let (service, actor, _, repository) = service(Role::CatalogManager);
    let product_id = existing_product(&repository);
    let mut too_large = vec![0_u8; PHOTO_MAX_BYTES + 1];
    too_large[..JPEG_PHOTO.len()].copy_from_slice(JPEG_PHOTO);
    for (bytes, expected) in [
        (Vec::new(), CatalogApplicationError::Validation),
        (
            b"GIF89a....".to_vec(),
            CatalogApplicationError::UnsupportedPhotoType,
        ),
        (too_large, CatalogApplicationError::PhotoTooLarge),
    ] {
        assert_eq!(
            service.set_product_photo(&actor, product_id, bytes).await,
            Err(expected)
        );
    }
    assert_eq!(
        service
            .set_product_photo(&actor, ProductId(Uuid::new_v4()), JPEG_PHOTO.to_vec())
            .await,
        Err(CatalogApplicationError::NotFound)
    );
    assert!(locked(&repository.stored_objects).is_empty());
}

#[tokio::test]
async fn failed_product_photo_record_removes_the_uploaded_object() {
    let (service, actor, _, repository) = service(Role::CatalogManager);
    let product_id = existing_product(&repository);
    *locked(&repository.product_photo_error) = Some(CatalogRepositoryError::Storage);
    assert_eq!(
        service
            .set_product_photo(&actor, product_id, JPEG_PHOTO.to_vec())
            .await,
        Err(CatalogApplicationError::Storage)
    );
    assert!(locked(&repository.stored_objects).is_empty());
}

#[tokio::test]
async fn product_photo_changes_require_write_and_reading_requires_read() {
    let (reader, reader_actor, _, repository) = service(Role::Auditor);
    let product_id = existing_product(&repository);
    assert_eq!(
        reader
            .set_product_photo(&reader_actor, product_id, JPEG_PHOTO.to_vec())
            .await,
        Err(CatalogApplicationError::Forbidden)
    );
    assert_eq!(
        reader.delete_product_photo(&reader_actor, product_id).await,
        Err(CatalogApplicationError::Forbidden)
    );
    assert_eq!(
        reader
            .product_photo_content(&reader_actor, product_id)
            .await,
        Err(CatalogApplicationError::NotFound)
    );
    assert!(locked(&repository.stored_objects).is_empty());

    let (outsider, outsider_actor, _, repository) = service(Role::MaterialsManager);
    let product_id = existing_product(&repository);
    assert_eq!(
        outsider
            .product_photo_content(&outsider_actor, product_id)
            .await,
        Err(CatalogApplicationError::Forbidden)
    );
}

#[tokio::test]
async fn product_update_keeps_the_explicit_height_requirement() {
    let (service, actor, _, repository) = service(Role::CatalogManager);
    let product_id = ProductId(Uuid::new_v4());

    service
        .update_product(
            &actor,
            product_id,
            ProductInput {
                requires_height: Some(false),
                ..product_input("Bolsa", None, None)
            },
        )
        .await
        .unwrap_or_else(|error| panic!("authorized product update must succeed: {error}"));

    let updated = repository
        .updated_product
        .lock()
        .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}"))
        .clone();
    assert!(updated.is_some_and(|(_, _, changes)| !changes.requires_height));
}

#[tokio::test]
async fn product_package_is_validated_and_replaced_with_the_product() {
    let (service, actor, _, repository) = service(Role::CatalogManager);
    let product_id = ProductId(Uuid::new_v4());
    let package = |weight_grams| {
        Some(PackageInput {
            weight_grams,
            height_cm: 4,
            width_cm: 25,
            length_cm: 30,
        })
    };
    let invalid = ProductInput {
        package: package(0),
        ..product_input("Camisa", None, None)
    };
    assert_eq!(
        service.create_product(&actor, invalid.clone()).await,
        Err(CatalogApplicationError::Validation)
    );
    assert_eq!(
        service.update_product(&actor, product_id, invalid).await,
        Err(CatalogApplicationError::Validation)
    );
    assert!(locked(&repository.updated_product).is_none());

    let valid = ProductInput {
        package: package(300),
        ..product_input("Camisa", None, None)
    };
    assert_eq!(
        service.update_product(&actor, product_id, valid).await,
        Ok(())
    );
    let changes = locked(&repository.updated_product).clone();
    assert_eq!(
        changes.and_then(|(_, _, changes)| changes.package),
        ProductPackage::new(300, 4, 25, 30).ok()
    );
}

/// ADR-042: custo copiado na venda. Zero ou material sem custo é "sem custo", não custo zero.
#[tokio::test]
async fn sale_costs_leave_out_variants_without_a_known_cost() {
    use crate::sales::checkout::ItemCostReader;

    let (service, _, tenant_id, repository) = service(Role::CustomerManager);
    let variant = Uuid::new_v4();
    let unpriced = VariantMaterial {
        material_id: MaterialId(Uuid::new_v4()),
        quantity: MaterialQuantity::new(decimal("1")).unwrap_or_else(|error| panic!("{error}")),
    };
    let sheet = |materials, labor| {
        VariantCostSheet::new(
            materials,
            price(labor),
            price("3.5"),
            LossPercent::new(decimal("0")).unwrap_or_else(|error| panic!("{error}")),
        )
        .unwrap_or_else(|error| panic!("valid sheet: {error}"))
    };
    for (stored, expected) in [
        (
            Some(sheet(Vec::new(), "12")),
            HashMap::from([(variant, decimal("15.50"))]),
        ),
        (Some(VariantCostSheet::empty()), HashMap::new()),
        (Some(sheet(vec![unpriced], "12")), HashMap::new()),
        // Variante apagada durante a compra: a transação do pedido é quem decide.
        (None, HashMap::new()),
    ] {
        *repository
            .cost_sheet
            .lock()
            .unwrap_or_else(|error| panic!("test repository lock must succeed: {error}")) =
            stored.map(|sheet| (sheet, None));
        assert_eq!(
            service.unit_costs(tenant_id, &[variant]).await,
            Ok(expected)
        );
    }
}
