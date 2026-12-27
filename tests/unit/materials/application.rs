use super::{
    MaterialCategorySummary, MaterialPhotoRepository, MaterialSummary, MaterialsApplicationError,
    MaterialsRepository, MaterialsRepositoryError, MaterialsService,
};
use crate::{
    identity::{
        Membership, Role, SessionId, Tenant, TenantId, User, UserId,
        application::{
            AuditEventFilter, AuditEventSummary, AuthenticatedSession, IdentityRepository,
            IdentityService, IdentitySnapshot, RepositoryError, TenantMembership, UserRecord,
        },
    },
    materials::{
        Material, MaterialCategory, MaterialCategoryId, MaterialId, MaterialStatus,
        MaterialUnitCost, UnitConversion, UnitOfMeasure,
    },
    media::{
        NewPhoto, PHOTO_MAX_BYTES, PhotoFormat, PhotoMetadata, PhotoStorage, PhotoStorageError,
        StoredPhoto,
    },
};
use async_trait::async_trait;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};
use uuid::Uuid;

const JWT_SECRET: &[u8] = b"test-jwt-signing-secret-that-is-long-enough";
const JPEG_PHOTO: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];
const PNG_PHOTO: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00];

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|error| panic!("test lock must succeed: {error}"))
}

/// Um material no tenant do ator; a foto gravada e os objetos do storage ficam em memória.
struct FakeMaterials {
    tenant_id: TenantId,
    material_id: MaterialId,
    photo: Mutex<Option<(NewPhoto, String)>>,
    stored_objects: Mutex<HashMap<String, (&'static str, Vec<u8>)>>,
    fail_photo_record: Mutex<bool>,
}

impl FakeMaterials {
    fn owns(&self, tenant_id: TenantId, material_id: MaterialId) -> bool {
        tenant_id == self.tenant_id && material_id == self.material_id
    }
}

#[async_trait]
impl MaterialsRepository for FakeMaterials {
    async fn list_categories(
        &self,
        _tenant_id: TenantId,
        _limit: u32,
        _offset: u32,
    ) -> Result<Vec<MaterialCategorySummary>, MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn get_category(
        &self,
        _tenant_id: TenantId,
        _category_id: MaterialCategoryId,
    ) -> Result<MaterialCategory, MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn create_category(
        &self,
        _category: MaterialCategory,
    ) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn update_category(
        &self,
        _tenant_id: TenantId,
        _category_id: MaterialCategoryId,
        _name: &str,
    ) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn delete_category(
        &self,
        _tenant_id: TenantId,
        _category_id: MaterialCategoryId,
    ) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn list_materials(
        &self,
        _tenant_id: TenantId,
        _status: Option<MaterialStatus>,
        _limit: u32,
        _offset: u32,
    ) -> Result<Vec<MaterialSummary>, MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn get_material_summary(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
    ) -> Result<MaterialSummary, MaterialsRepositoryError> {
        if !self.owns(tenant_id, material_id) {
            return Err(MaterialsRepositoryError::NotFound);
        }
        Ok(MaterialSummary {
            id: material_id,
            name: "Linho".to_owned(),
            category_id: MaterialCategoryId(Uuid::new_v4()),
            category_name: "Tecidos".to_owned(),
            base_unit: UnitOfMeasure::Meter,
            status: MaterialStatus::Active,
            unit_cost: None,
            unit_cost_updated_at: None,
            photo: None,
        })
    }

    async fn set_material_unit_cost(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
        _unit_cost: Option<MaterialUnitCost>,
    ) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn get_material(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
    ) -> Result<Material, MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn create_material(&self, _material: Material) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn update_material(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
        _name: &str,
        _category_id: MaterialCategoryId,
    ) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn set_material_status(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
        _status: MaterialStatus,
    ) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn create_conversion(
        &self,
        _tenant_id: TenantId,
        _conversion: &UnitConversion,
    ) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }

    async fn delete_conversion(
        &self,
        _tenant_id: TenantId,
        _material_id: MaterialId,
        _unit: UnitOfMeasure,
    ) -> Result<(), MaterialsRepositoryError> {
        Err(MaterialsRepositoryError::Storage)
    }
}

#[async_trait]
impl MaterialPhotoRepository for FakeMaterials {
    async fn replace_material_photo(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
        photo: NewPhoto,
    ) -> Result<(PhotoMetadata, Option<String>), MaterialsRepositoryError> {
        if !self.owns(tenant_id, material_id) {
            return Err(MaterialsRepositoryError::NotFound);
        }
        if *locked(&self.fail_photo_record) {
            return Err(MaterialsRepositoryError::Storage);
        }
        let saved = PhotoMetadata {
            format: photo.format,
            size_bytes: photo.size_bytes,
            updated_at: "2026-12-27T12:00:00.000000Z".to_owned(),
        };
        let previous = locked(&self.photo)
            .replace((photo, saved.updated_at.clone()))
            .map(|(previous, _)| previous.storage_key);
        Ok((saved, previous))
    }

    async fn get_material_photo(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
    ) -> Result<Option<StoredPhoto>, MaterialsRepositoryError> {
        if !self.owns(tenant_id, material_id) {
            return Err(MaterialsRepositoryError::NotFound);
        }
        Ok(locked(&self.photo).as_ref().map(|(photo, _)| StoredPhoto {
            storage_key: photo.storage_key.clone(),
            format: photo.format,
        }))
    }

    async fn clear_material_photo(
        &self,
        tenant_id: TenantId,
        material_id: MaterialId,
    ) -> Result<Option<String>, MaterialsRepositoryError> {
        if !self.owns(tenant_id, material_id) {
            return Err(MaterialsRepositoryError::NotFound);
        }
        Ok(locked(&self.photo)
            .take()
            .map(|(photo, _)| photo.storage_key))
    }
}

#[async_trait]
impl PhotoStorage for FakeMaterials {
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
        _filter: AuditEventFilter,
    ) -> Result<Vec<AuditEventSummary>, RepositoryError> {
        Ok(Vec::new())
    }
}

struct Context {
    service: MaterialsService,
    actor: AuthenticatedSession,
    tenant_id: TenantId,
    material_id: MaterialId,
    materials: Arc<FakeMaterials>,
}

fn context(role: Role) -> Context {
    let user_id = UserId(Uuid::new_v4());
    let tenant_id = TenantId(Uuid::new_v4());
    let identity = IdentityService::new(
        Arc::new(FakeIdentityRepository {
            snapshot: IdentitySnapshot {
                user: User {
                    id: user_id,
                    email: "materials@example.test".to_owned(),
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
    let material_id = MaterialId(Uuid::new_v4());
    let materials = Arc::new(FakeMaterials {
        tenant_id,
        material_id,
        photo: Mutex::new(None),
        stored_objects: Mutex::new(HashMap::new()),
        fail_photo_record: Mutex::new(false),
    });
    Context {
        service: MaterialsService::new(
            identity,
            materials.clone(),
            materials.clone(),
            materials.clone(),
        ),
        actor: AuthenticatedSession {
            user_id,
            session_id: SessionId(Uuid::new_v4()),
        },
        tenant_id,
        material_id,
        materials,
    }
}

#[tokio::test]
async fn material_photo_is_stored_read_replaced_and_removed() {
    let context = context(Role::MaterialsManager);
    let photo = context
        .service
        .set_material_photo(&context.actor, context.material_id, JPEG_PHOTO.to_vec())
        .await
        .unwrap_or_else(|error| panic!("valid photo must be stored: {error}"));
    assert_eq!(photo.format, PhotoFormat::Jpeg);
    assert_eq!(photo.size_bytes, 10);
    let first_key = locked(&context.materials.photo)
        .as_ref()
        .map(|(photo, _)| photo.storage_key.clone())
        .unwrap_or_else(|| panic!("photo must be recorded"));
    let prefix = format!(
        "tenants/{}/materials/{}/photo/",
        context.tenant_id.0, context.material_id.0
    );
    assert!(first_key.starts_with(&prefix), "{first_key}");
    assert_eq!(
        locked(&context.materials.stored_objects).get(&first_key),
        Some(&("image/jpeg", JPEG_PHOTO.to_vec()))
    );

    let content = context
        .service
        .material_photo_content(&context.actor, context.material_id)
        .await
        .unwrap_or_else(|error| panic!("photo content must be read: {error}"));
    assert_eq!(content.format, PhotoFormat::Jpeg);
    assert_eq!(content.bytes, JPEG_PHOTO);

    // A nova foto usa outra chave; a anterior sai do storage depois de gravada a nova.
    let replaced = context
        .service
        .set_material_photo(&context.actor, context.material_id, PNG_PHOTO.to_vec())
        .await
        .unwrap_or_else(|error| panic!("photo must be replaced: {error}"));
    assert_eq!(replaced.format, PhotoFormat::Png);
    {
        let objects = locked(&context.materials.stored_objects);
        assert_eq!(objects.len(), 1);
        assert!(!objects.contains_key(&first_key));
    }

    context
        .service
        .delete_material_photo(&context.actor, context.material_id)
        .await
        .unwrap_or_else(|error| panic!("photo must be removed: {error}"));
    assert!(locked(&context.materials.photo).is_none());
    assert!(locked(&context.materials.stored_objects).is_empty());
    assert_eq!(
        context
            .service
            .delete_material_photo(&context.actor, context.material_id)
            .await,
        Err(MaterialsApplicationError::NotFound)
    );
    assert_eq!(
        context
            .service
            .material_photo_content(&context.actor, context.material_id)
            .await,
        Err(MaterialsApplicationError::NotFound)
    );
}

#[tokio::test]
async fn invalid_material_photos_never_reach_the_storage() {
    let context = context(Role::MaterialsManager);
    let mut too_large = vec![0_u8; PHOTO_MAX_BYTES + 1];
    too_large[..JPEG_PHOTO.len()].copy_from_slice(JPEG_PHOTO);
    for (bytes, expected) in [
        (Vec::new(), MaterialsApplicationError::Validation),
        (
            b"GIF89a....".to_vec(),
            MaterialsApplicationError::UnsupportedPhotoType,
        ),
        (too_large, MaterialsApplicationError::PhotoTooLarge),
    ] {
        assert_eq!(
            context
                .service
                .set_material_photo(&context.actor, context.material_id, bytes)
                .await,
            Err(expected)
        );
    }
    assert_eq!(
        context
            .service
            .set_material_photo(
                &context.actor,
                MaterialId(Uuid::new_v4()),
                JPEG_PHOTO.to_vec()
            )
            .await,
        Err(MaterialsApplicationError::NotFound)
    );
    assert!(locked(&context.materials.stored_objects).is_empty());
}

#[tokio::test]
async fn failed_photo_record_removes_the_uploaded_object() {
    let context = context(Role::MaterialsManager);
    *locked(&context.materials.fail_photo_record) = true;
    assert_eq!(
        context
            .service
            .set_material_photo(&context.actor, context.material_id, JPEG_PHOTO.to_vec())
            .await,
        Err(MaterialsApplicationError::Storage)
    );
    assert!(locked(&context.materials.stored_objects).is_empty());
}

#[tokio::test]
async fn material_photo_changes_require_manage_and_reading_requires_read() {
    let reader = context(Role::InventoryManager);
    assert_eq!(
        reader
            .service
            .set_material_photo(&reader.actor, reader.material_id, JPEG_PHOTO.to_vec())
            .await,
        Err(MaterialsApplicationError::Forbidden)
    );
    assert_eq!(
        reader
            .service
            .delete_material_photo(&reader.actor, reader.material_id)
            .await,
        Err(MaterialsApplicationError::Forbidden)
    );
    assert_eq!(
        reader
            .service
            .material_photo_content(&reader.actor, reader.material_id)
            .await,
        Err(MaterialsApplicationError::NotFound)
    );
    assert!(locked(&reader.materials.stored_objects).is_empty());

    let outsider = context(Role::CatalogManager);
    assert_eq!(
        outsider
            .service
            .material_photo_content(&outsider.actor, outsider.material_id)
            .await,
        Err(MaterialsApplicationError::Forbidden)
    );
}
