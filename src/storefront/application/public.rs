//! Leitura pública da homepage e das coleções (ADR-029): só a composição publicada, com produtos
//! visíveis (publicados na vitrine e `active` no Catalog; ADR-030) e banners vigentes do Content.

use super::catalog::{
    AvailabilityCheck, CatalogRead, PublicProductItem, VariantAvailabilityReader, product_item,
};
use super::{
    PublicStoreAddress, StorefrontApplicationError, StorefrontRepositoryError, StorefrontResolver,
    map_repository_error,
};
use crate::{
    application::Clock,
    catalog::application::PublicCandidate,
    content::application::{
        ContentApplicationError, PublicBanner, PublicRead, PublicStoreResolution, PublishedBanner,
        live_banners,
    },
    identity::TenantId,
    storefront::{CollectionDetails, SectionContent},
};
use async_trait::async_trait;
use std::{collections::HashMap, sync::Arc};
use uuid::Uuid;

/// Coleção publicada com os IDs dos produtos na ordem da loja.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublishedCollection {
    pub id: Uuid,
    pub details: CollectionDetails,
    pub product_ids: Vec<Uuid>,
}

/// Tudo o que a homepage publicada referencia, lido em um mesmo instante do banco.
#[derive(Clone, Debug, Default)]
pub struct PublishedComposition {
    pub sections: Vec<SectionContent>,
    /// Só coleções publicadas.
    pub collections: Vec<PublishedCollection>,
    /// Só produtos elegíveis.
    pub products: Vec<PublicCandidate>,
    pub banners: Vec<PublishedBanner>,
}

#[async_trait]
pub trait PublicStorefrontReader: Send + Sync {
    async fn published_composition(
        &self,
        tenant_id: TenantId,
    ) -> Result<PublishedComposition, StorefrontRepositoryError>;

    /// Coleção publicada pelo slug e os produtos elegíveis entre os dela.
    async fn published_collection(
        &self,
        tenant_id: TenantId,
        slug: &str,
    ) -> Result<Option<(PublishedCollection, Vec<PublicCandidate>)>, StorefrontRepositoryError>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicCollection {
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub products: Vec<PublicProductItem>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PublicSection {
    HeroBanners {
        placement: &'static str,
        banners: Vec<PublicBanner>,
    },
    FeaturedCollection {
        title: Option<String>,
        collection: PublicCollection,
    },
    FeaturedProducts {
        title: Option<String>,
        products: Vec<PublicProductItem>,
    },
    Text {
        title: Option<String>,
        body: String,
    },
}

/// Produtos elegíveis na ordem pedida; os demais são omitidos.
fn ordered(ids: &[Uuid], eligible: &HashMap<Uuid, PublicProductItem>) -> Vec<PublicProductItem> {
    ids.iter()
        .filter_map(|id| eligible.get(id).cloned())
        .collect()
}

fn public_collection(
    collection: &PublishedCollection,
    eligible: &HashMap<Uuid, PublicProductItem>,
) -> PublicCollection {
    PublicCollection {
        slug: collection.details.slug().to_owned(),
        name: collection.details.name().to_owned(),
        description: collection.details.description().map(str::to_owned),
        products: ordered(&collection.product_ids, eligible),
    }
}

/// Resolve cada seção e omite as que não têm conteúdo público.
fn compose(
    sections: Vec<SectionContent>,
    collections: &[PublishedCollection],
    banners: Vec<PublishedBanner>,
    eligible: &HashMap<Uuid, PublicProductItem>,
    now: i64,
) -> PublicRead<Vec<PublicSection>> {
    // Só os banners das posições usadas pela homepage determinam a próxima mudança.
    let banners = live_banners(
        banners
            .into_iter()
            .filter(|banner| {
                sections
                    .iter()
                    .any(|section| section.banner_placement() == Some(banner.placement.key()))
            })
            .collect(),
        now,
    );
    let value = sections
        .into_iter()
        .filter_map(|section| match section {
            SectionContent::HeroBanners { placement } => {
                let banners: Vec<PublicBanner> = banners
                    .value
                    .iter()
                    .filter(|banner| banner.placement.key() == placement)
                    .cloned()
                    .collect();
                (!banners.is_empty()).then_some(PublicSection::HeroBanners { placement, banners })
            }
            SectionContent::FeaturedCollection {
                collection_id,
                title,
            } => collections
                .iter()
                .find(|collection| collection.id == collection_id)
                .map(|collection| PublicSection::FeaturedCollection {
                    title,
                    collection: public_collection(collection, eligible),
                }),
            SectionContent::FeaturedProducts { product_ids, title } => {
                let products = ordered(&product_ids, eligible);
                (!products.is_empty())
                    .then_some(PublicSection::FeaturedProducts { title, products })
            }
            SectionContent::Text { title, body } => Some(PublicSection::Text { title, body }),
        })
        .collect();
    PublicRead {
        value,
        next_change_at: banners.next_change_at,
    }
}

/// Formato de slug de coleção (`^[a-z0-9-]{1,80}$`, como no banco). Fora dele, a coleção não
/// existe e não há consulta: um byte nulo, por exemplo, viraria erro do PostgreSQL.
fn is_collection_slug(value: &str) -> bool {
    (1..=80).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

#[derive(Clone)]
pub struct PublicStorefrontService {
    resolver: StorefrontResolver,
    reader: Arc<dyn PublicStorefrontReader>,
    availability: AvailabilityCheck,
    clock: Arc<dyn Clock>,
}

impl PublicStorefrontService {
    pub fn new(
        resolver: StorefrontResolver,
        reader: Arc<dyn PublicStorefrontReader>,
        availability: Arc<dyn VariantAvailabilityReader>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            resolver,
            reader,
            availability: AvailabilityCheck::new(availability),
            clock,
        }
    }

    pub fn now(&self) -> i64 {
        self.clock.now_unix()
    }

    /// `None` quando a loja não resolve; homepage não publicada não tem seções.
    pub async fn homepage(
        &self,
        slug: &str,
    ) -> Result<Option<CatalogRead<PublicRead<Vec<PublicSection>>>>, StorefrontApplicationError>
    {
        let Some(tenant_id) = self.resolve(slug).await? else {
            return Ok(None);
        };
        let composition = self
            .reader
            .published_composition(tenant_id)
            .await
            .map_err(map_repository_error)?;
        let PublishedComposition {
            sections,
            collections,
            products,
            banners,
        } = composition;
        let (eligible, cacheable) = self.items(tenant_id, products).await;
        Ok(Some(CatalogRead {
            value: compose(sections, &collections, banners, &eligible, self.now()),
            cacheable,
        }))
    }

    pub async fn collection(
        &self,
        slug: &str,
        collection_slug: &str,
    ) -> Result<Option<CatalogRead<PublicCollection>>, StorefrontApplicationError> {
        if !is_collection_slug(collection_slug) {
            return Ok(None);
        }
        let Some(tenant_id) = self.resolve(slug).await? else {
            return Ok(None);
        };
        let found = self
            .reader
            .published_collection(tenant_id, collection_slug)
            .await
            .map_err(map_repository_error)?;
        let Some((collection, products)) = found else {
            return Ok(None);
        };
        let (eligible, cacheable) = self.items(tenant_id, products).await;
        Ok(Some(CatalogRead {
            value: public_collection(&collection, &eligible),
            cacheable,
        }))
    }

    /// Itens com preço e disponibilidade numa só leitura do Inventory, e se ela foi confirmada.
    async fn items(
        &self,
        tenant_id: TenantId,
        products: Vec<PublicCandidate>,
    ) -> (HashMap<Uuid, PublicProductItem>, bool) {
        let variant_ids: Vec<Uuid> = products
            .iter()
            .flat_map(|product| product.variants.iter().map(|variant| variant.id))
            .collect();
        let (purchasable, confirmed) = self
            .availability
            .purchasable(tenant_id, &variant_ids, self.now())
            .await;
        let items = products
            .into_iter()
            .filter_map(|product| product_item(product, &purchasable))
            .map(|item| (item.id, item))
            .collect();
        (items, confirmed)
    }

    async fn resolve(&self, slug: &str) -> Result<Option<TenantId>, StorefrontApplicationError> {
        self.resolver
            .resolve(PublicStoreAddress::Slug(slug.to_owned()))
            .await
    }
}

/// Inversão de dependência: o Content resolve a loja sem conhecer a vitrine.
#[async_trait]
impl PublicStoreResolution for StorefrontResolver {
    async fn resolve_store(&self, slug: &str) -> Result<Option<TenantId>, ContentApplicationError> {
        self.resolve(PublicStoreAddress::Slug(slug.to_owned()))
            .await
            .map_err(|_| ContentApplicationError::Storage)
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/storefront/application/public.rs"]
mod tests;
