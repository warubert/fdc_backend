//! Leituras públicas da vitrine (ADR-029). Fakes e harness em `tests/unit/storefront/application.rs`.

use crate::{
    catalog::application::{PublicCandidate, PublicCandidateVariant},
    content::{
        BannerContent, BannerPlacement, ContentImageId, ContentImageMetadata, PublicationRecord,
        PublicationState, PublicationStatus, application::PublishedBanner,
    },
    identity::{Role, TenantId},
    media::PhotoFormat,
    storefront::{
        CollectionDetails, SectionContent,
        application::{
            AvailabilityUnavailable, Money, PublicProductItem, PublicSection,
            PublicStorefrontReader, PublicStorefrontService, PublishedCollection,
            PublishedComposition, PurchaseState, StorefrontRepositoryError, StorefrontResolver,
            VariantAvailabilityReader,
            tests::{FakeClock, NOW, harness, locked},
        },
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};
use uuid::Uuid;

struct FakeReader {
    composition: PublishedComposition,
}

#[async_trait]
impl PublicStorefrontReader for FakeReader {
    async fn published_composition(
        &self,
        _tenant_id: TenantId,
    ) -> Result<PublishedComposition, StorefrontRepositoryError> {
        Ok(self.composition.clone())
    }

    async fn published_collection(
        &self,
        _tenant_id: TenantId,
        slug: &str,
    ) -> Result<Option<(PublishedCollection, Vec<PublicCandidate>)>, StorefrontRepositoryError>
    {
        // Como o PostgreSQL, que recusa texto com byte nulo.
        if slug.contains('\0') {
            return Err(StorefrontRepositoryError::Storage);
        }
        Ok(self
            .composition
            .collections
            .iter()
            .find(|collection| collection.details.slug() == slug)
            .map(|collection| (collection.clone(), self.composition.products.clone())))
    }
}

/// Produto com uma variante por preço.
fn product(name: &str, prices: &[i64]) -> PublicCandidate {
    PublicCandidate {
        id: Uuid::new_v4(),
        name: name.to_owned(),
        sort_name: name.to_owned(),
        slug: name.to_owned(),
        variants: prices
            .iter()
            .map(|price| PublicCandidateVariant {
                id: Uuid::new_v4(),
                price: Decimal::from(*price),
            })
            .collect(),
        requires_height: true,
        photo: None,
    }
}

/// Inventory que conta as leituras; sem resposta (`None`), falha.
#[derive(Clone, Default)]
struct FakeAvailability {
    purchasable: Option<HashSet<Uuid>>,
    reads: Arc<Mutex<u32>>,
}

#[async_trait]
impl VariantAvailabilityReader for FakeAvailability {
    async fn purchasable_variants(
        &self,
        _tenant_id: TenantId,
        _variant_ids: &[Uuid],
        _now_unix: i64,
    ) -> Result<HashSet<Uuid>, AvailabilityUnavailable> {
        *locked(&self.reads) += 1;
        self.purchasable.clone().ok_or(AvailabilityUnavailable)
    }
}

fn banner(status: PublicationStatus, start: Option<i64>) -> PublishedBanner {
    let content = BannerContent::new("Promo", None, None)
        .unwrap_or_else(|error| panic!("{error}"))
        .with_image(Some(ContentImageMetadata {
            id: ContentImageId(Uuid::new_v4()),
            format: PhotoFormat::Png,
            size_bytes: 1,
            uploaded_at: NOW,
        }));
    PublishedBanner {
        id: Uuid::new_v4(),
        placement: BannerPlacement::HomeHero,
        sort_order: 0,
        content,
        state: PublicationState::restore(PublicationRecord {
            status,
            scheduled_start_at: start,
            scheduled_end_at: None,
            published_at: Some(NOW),
            published_by: Some(Uuid::new_v4()),
            unpublished_at: None,
            unpublished_by: None,
        }),
    }
}

fn service(
    composition: PublishedComposition,
    availability: FakeAvailability,
) -> (PublicStorefrontService, String) {
    let harness = harness(Role::Owner);
    let slug = "loja".to_owned();
    locked(&harness.repository.settings).is_open = true;
    let resolver = StorefrontResolver::new(harness.repository.clone());
    let service = PublicStorefrontService::new(
        resolver,
        Arc::new(FakeReader { composition }),
        Arc::new(availability),
        Arc::new(FakeClock),
    );
    (service, slug)
}

fn names(products: &[PublicProductItem]) -> Vec<&str> {
    products
        .iter()
        .map(|product| product.name.as_str())
        .collect()
}

fn placement(value: &'static str) -> SectionContent {
    SectionContent::HeroBanners { placement: value }
}

#[tokio::test]
async fn homepage_resolves_sections_and_omits_the_ones_without_public_content() {
    let (first, second) = (product("a", &[30, 10, 20]), product("b", &[5]));
    // Sem variante com preço não é vendável, como na listagem.
    let (unsellable, hidden) = (product("c", &[]), Uuid::new_v4());
    let collection = PublishedCollection {
        id: Uuid::new_v4(),
        details: CollectionDetails::new("Verão", "verao", None)
            .unwrap_or_else(|error| panic!("{error}")),
        product_ids: vec![second.id, hidden, unsellable.id, first.id],
    };
    let composition = PublishedComposition {
        sections: vec![
            placement("home_hero"),
            placement("home_secondary"),
            SectionContent::FeaturedCollection {
                collection_id: collection.id,
                title: Some("Coleção".into()),
            },
            SectionContent::FeaturedCollection {
                collection_id: Uuid::new_v4(),
                title: None,
            },
            SectionContent::FeaturedProducts {
                product_ids: vec![hidden],
                title: None,
            },
            SectionContent::FeaturedProducts {
                product_ids: vec![first.id, hidden, second.id],
                title: None,
            },
            SectionContent::Text {
                title: None,
                body: "Olá".into(),
            },
        ],
        collections: vec![collection],
        products: vec![first.clone(), second.clone(), unsellable],
        banners: vec![
            banner(PublicationStatus::Published, None),
            banner(PublicationStatus::Scheduled, Some(NOW + 20)),
        ],
    };
    let availability = FakeAvailability {
        purchasable: Some(HashSet::from([first.variants[0].id])),
        ..FakeAvailability::default()
    };
    let reads = availability.reads.clone();
    let (service, slug) = service(composition, availability);
    let read = service
        .homepage(&slug)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .unwrap_or_else(|| panic!("open store expected"));
    assert!(read.cacheable);
    assert_eq!(*locked(&reads), 1, "one inventory read for every section");
    let read = read.value;
    assert_eq!(read.next_change_at, Some(NOW + 20));
    match read.value.as_slice() {
        [
            PublicSection::HeroBanners {
                placement: "home_hero",
                banners,
            },
            PublicSection::FeaturedCollection {
                collection: featured,
                ..
            },
            PublicSection::FeaturedProducts { products, .. },
            PublicSection::Text { body, .. },
        ] => {
            assert_eq!(banners.len(), 1);
            assert_eq!(names(&featured.products), ["b", "a"]);
            assert_eq!(names(products), ["a", "b"]);
            let (a, b) = (&products[0], &products[1]);
            assert_eq!(a.price_min, Money::brl(Decimal::from(10)));
            assert_eq!(a.price_max, Money::brl(Decimal::from(30)));
            assert_eq!(a.purchase_state, PurchaseState::Purchasable);
            assert_eq!(b.purchase_state, PurchaseState::Unavailable);
            assert_eq!(body, "Olá");
        }
        other => panic!("unexpected sections: {other:?}"),
    }
    let collection = service
        .collection(&slug, "verao")
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(collection.is_some());
    assert!(matches!(
        service.collection(&slug, "rascunho").await,
        Ok(None)
    ));
    for invalid in ["ver\0ao", "Verão", &"a".repeat(81)] {
        assert!(
            matches!(service.collection(&slug, invalid).await, Ok(None)),
            "{invalid:?}"
        );
    }
    assert!(matches!(service.homepage("outra").await, Ok(None)));
    assert!(matches!(
        service.collection("outra", "verao").await,
        Ok(None)
    ));
}

#[tokio::test]
async fn an_unpublished_homepage_has_no_sections() {
    let (service, slug) = service(PublishedComposition::default(), FakeAvailability::default());
    let read = service
        .homepage(&slug)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .unwrap_or_else(|| panic!("open store expected"));
    // Sem produtos não há o que perguntar ao Inventory.
    assert!(read.cacheable);
    assert!(read.value.value.is_empty());
    assert_eq!(read.value.next_change_at, None);
}

#[tokio::test]
async fn an_unconfirmed_availability_is_unavailable_and_not_cacheable() {
    let shirt = product("a", &[10]);
    let composition = PublishedComposition {
        sections: vec![SectionContent::FeaturedProducts {
            product_ids: vec![shirt.id],
            title: None,
        }],
        collections: vec![PublishedCollection {
            id: Uuid::new_v4(),
            details: CollectionDetails::new("Verão", "verao", None)
                .unwrap_or_else(|error| panic!("{error}")),
            product_ids: vec![shirt.id],
        }],
        products: vec![shirt],
        banners: Vec::new(),
    };
    let (service, slug) = service(composition, FakeAvailability::default());
    let homepage = service
        .homepage(&slug)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .unwrap_or_else(|| panic!("open store expected"));
    assert!(!homepage.cacheable);
    assert!(matches!(
        homepage.value.value.as_slice(),
        [PublicSection::FeaturedProducts { products, .. }]
            if products[0].purchase_state == PurchaseState::Unavailable
    ));
    let collection = service
        .collection(&slug, "verao")
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .unwrap_or_else(|| panic!("collection expected"));
    assert!(!collection.cacheable);
    assert_eq!(
        collection.value.products[0].purchase_state,
        PurchaseState::Unavailable
    );
}
