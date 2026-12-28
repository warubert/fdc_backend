//! Leituras públicas da vitrine (ADR-029). Fakes e harness em `tests/unit/storefront/application.rs`.

use crate::{
    catalog::application::PublicProductSummary,
    content::{
        BannerContent, BannerPlacement, ContentImageId, ContentImageMetadata, PublicationRecord,
        PublicationState, PublicationStatus, application::PublishedBanner,
    },
    identity::{Role, TenantId},
    media::PhotoFormat,
    storefront::{
        CollectionDetails, SectionContent,
        application::{
            PublicSection, PublicStorefrontReader, PublicStorefrontService, PublishedCollection,
            PublishedComposition, StorefrontRepositoryError, StorefrontResolver,
            tests::{FakeClock, NOW, harness, locked},
        },
    },
};
use async_trait::async_trait;
use std::sync::Arc;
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
    ) -> Result<Option<(PublishedCollection, Vec<PublicProductSummary>)>, StorefrontRepositoryError>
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

fn product(name: &str) -> PublicProductSummary {
    PublicProductSummary {
        id: Uuid::new_v4(),
        name: name.to_owned(),
        slug: name.to_owned(),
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

fn service(composition: PublishedComposition) -> (PublicStorefrontService, String) {
    let harness = harness(Role::Owner);
    let slug = "loja".to_owned();
    locked(&harness.repository.settings).is_open = true;
    let resolver = StorefrontResolver::new(harness.repository.clone());
    let service = PublicStorefrontService::new(
        resolver,
        Arc::new(FakeReader { composition }),
        Arc::new(FakeClock),
    );
    (service, slug)
}

fn placement(value: &'static str) -> SectionContent {
    SectionContent::HeroBanners { placement: value }
}

#[tokio::test]
async fn homepage_resolves_sections_and_omits_the_ones_without_public_content() {
    let (first, second, hidden) = (product("a"), product("b"), Uuid::new_v4());
    let collection = PublishedCollection {
        id: Uuid::new_v4(),
        details: CollectionDetails::new("Verão", "verao", None)
            .unwrap_or_else(|error| panic!("{error}")),
        product_ids: vec![second.id, hidden, first.id],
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
        products: vec![first.clone(), second.clone()],
        banners: vec![
            banner(PublicationStatus::Published, None),
            banner(PublicationStatus::Scheduled, Some(NOW + 20)),
        ],
    };
    let (service, slug) = service(composition);
    let read = service
        .homepage(&slug)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .unwrap_or_else(|| panic!("open store expected"));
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
            assert_eq!(featured.products, [second.clone(), first.clone()]);
            assert_eq!(products, &[first, second]);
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
    let (service, slug) = service(PublishedComposition::default());
    let read = service
        .homepage(&slug)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .unwrap_or_else(|| panic!("open store expected"));
    assert!(read.value.is_empty());
    assert_eq!(read.next_change_at, None);
}
