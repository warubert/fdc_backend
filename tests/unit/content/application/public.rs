//! Leituras públicas do conteúdo (ADR-029). Fakes e harness em `tests/unit/content/application.rs`.

use super::{PublicContentService, PublicStoreResolution};
use crate::{
    content::{
        BannerPlacement, ContentImageId,
        application::{
            BannerInput, ContentApplicationError,
            tests::{
                Harness, NOW, PNG, banner_input, harness, information, ok, page_input,
                published_banner,
            },
        },
    },
    identity::{Role, TenantId},
};
use async_trait::async_trait;
use std::sync::{Arc, atomic::Ordering};
use uuid::Uuid;

struct FakeResolution(Option<TenantId>);

#[async_trait]
impl PublicStoreResolution for FakeResolution {
    async fn resolve_store(&self, slug: &str) -> Result<Option<TenantId>, ContentApplicationError> {
        Ok(self.0.filter(|_| slug == "loja"))
    }
}

fn public(harness: &Harness) -> PublicContentService {
    PublicContentService::new(
        Arc::new(FakeResolution(Some(harness.tenant))),
        harness.repository.clone(),
        harness.storage.clone(),
        harness.clock.clone(),
    )
}

fn found<T>(result: Result<Option<T>, ContentApplicationError>) -> T {
    ok(result).unwrap_or_else(|| panic!("public content expected"))
}

#[tokio::test]
async fn public_reads_of_an_unresolved_store_find_nothing() {
    let harness = harness(Role::Owner);
    let (_, image) = published_banner(&harness).await;
    let public = public(&harness);
    assert!(ok(public.store_information("outra").await).is_none());
    assert!(ok(public.pages("outra", 50, 0).await).is_none());
    assert!(ok(public.page("outra", "sobre").await).is_none());
    assert!(ok(public.banners("outra", None).await).is_none());
    assert!(ok(public.image("outra", image).await).is_none());
    for (limit, offset) in [(0, 0), (101, 0), (1, 10_001)] {
        assert_eq!(
            public.pages("loja", limit, offset).await.map(drop),
            Err(ContentApplicationError::Validation)
        );
    }
}

#[tokio::test]
async fn public_pages_and_information_show_only_live_published_versions() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    let public = public(&harness);
    ok(harness
        .service
        .save_store_information(actor, information("Loja"))
        .await);
    assert!(ok(public.store_information("loja").await).is_none());
    ok(harness.service.publish_store_information(actor).await);
    let read = found(public.store_information("loja").await);
    assert_eq!(read.value.display_name(), "Loja");

    for (slug, title) in [("a", "B"), ("b", "A"), ("c", "C"), ("d", "D")] {
        let page = ok(harness
            .service
            .create_page(actor, page_input(slug, title))
            .await);
        match slug {
            "a" => drop(ok(harness.service.publish_page(actor, page.id()).await)),
            "b" => drop(ok(harness
                .service
                .schedule_page(actor, page.id(), NOW - 1, Some(NOW + 40))
                .await)),
            "c" => drop(ok(harness
                .service
                .schedule_page(actor, page.id(), NOW + 25, None)
                .await)),
            _ => {}
        }
    }
    let list = found(public.pages("loja", 50, 0).await);
    let slugs: Vec<&str> = list.value.iter().map(|page| page.slug.as_str()).collect();
    assert_eq!(slugs, ["b", "a"]);
    assert_eq!(list.next_change_at, Some(NOW + 25));
    assert_eq!(found(public.pages("loja", 1, 1).await).value[0].slug, "a");
    assert_eq!(
        found(public.page("loja", "b").await).next_change_at,
        Some(NOW + 40)
    );
    assert!(ok(public.page("loja", "c").await).is_none());
    for invalid in ["so\0bre", "Sobre", &"a".repeat(81)] {
        assert!(
            ok(public.page("loja", invalid).await).is_none(),
            "{invalid:?}"
        );
    }
    assert!(ok(public.page("loja", "d").await).is_none());
    harness.clock.0.store(NOW + 40, Ordering::SeqCst);
    assert!(
        ok(public.page("loja", "b").await).is_none(),
        "end is exclusive"
    );
}

#[tokio::test]
async fn public_banners_and_images_follow_publication_and_schedule() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    let public = public(&harness);
    let (first, published_image) = published_banner(&harness).await;
    let future = ok(harness.service.create_banner(actor, banner_input()).await);
    let future_image = ok(harness
        .service
        .set_banner_image(actor, future.id(), PNG.to_vec())
        .await);
    ok(harness
        .service
        .schedule_banner(actor, future.id(), NOW + 30, None)
        .await);
    let draft_image = ok(harness
        .service
        .set_banner_image(actor, first, PNG.to_vec())
        .await);

    let read = found(
        public
            .banners("loja", Some(BannerPlacement::HomeHero))
            .await,
    );
    assert_eq!(read.value.len(), 1);
    assert_eq!(read.value[0].image.id, published_image);
    assert_eq!(read.next_change_at, Some(NOW + 30));
    assert!(
        found(
            public
                .banners("loja", Some(BannerPlacement::HomeSecondary))
                .await
        )
        .value
        .is_empty()
    );
    assert_eq!(
        found(public.image("loja", published_image).await).bytes,
        PNG
    );
    for hidden in [
        draft_image.id,
        future_image.id,
        ContentImageId(Uuid::new_v4()),
    ] {
        assert!(ok(public.image("loja", hidden).await).is_none());
    }

    ok(harness
        .service
        .save_store_information(actor, information("Loja"))
        .await);
    let logo = ok(harness.service.set_store_logo(actor, PNG.to_vec()).await);
    assert!(ok(public.image("loja", logo.id).await).is_none());
    ok(harness.service.publish_store_information(actor).await);
    assert_eq!(found(public.image("loja", logo.id).await).bytes, PNG);

    harness.storage.fail_get.store(true, Ordering::SeqCst);
    assert_eq!(
        public.image("loja", published_image).await.map(drop),
        Err(ContentApplicationError::Storage)
    );
}

#[tokio::test]
async fn the_store_header_is_the_first_live_banner_and_only_when_asked_for() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    let public = public(&harness);
    let header = || public.banners("loja", Some(BannerPlacement::StoreHeader));
    let empty = found(header().await);
    assert!(empty.value.is_empty());
    assert_eq!(empty.next_change_at, None);

    let mut ids = Vec::new();
    for sort_order in [2, 1, 0] {
        let banner = ok(harness
            .service
            .create_banner(
                actor,
                BannerInput {
                    placement: BannerPlacement::StoreHeader,
                    sort_order,
                    ..banner_input()
                },
            )
            .await);
        ok(harness
            .service
            .set_banner_image(actor, banner.id(), PNG.to_vec())
            .await);
        ids.push(banner.id());
    }
    ok(harness.service.publish_banner(actor, ids[0]).await);
    ok(harness.service.publish_banner(actor, ids[1]).await);
    ok(harness
        .service
        .schedule_banner(actor, ids[2], NOW + 30, None)
        .await);

    let read = found(header().await);
    let shown: Vec<Uuid> = read.value.iter().map(|banner| banner.id).collect();
    assert_eq!(shown, [ids[1]]);
    assert_eq!(read.next_change_at, Some(NOW + 30));
    assert_eq!(
        found(public.image("loja", read.value[0].image.id).await).bytes,
        PNG
    );

    // A lista sem filtro continua só com as posições da homepage.
    let (home, _) = published_banner(&harness).await;
    let all = found(public.banners("loja", None).await);
    let listed: Vec<Uuid> = all.value.iter().map(|banner| banner.id).collect();
    assert_eq!(listed, [home]);
    assert_eq!(all.next_change_at, None);

    harness.clock.0.store(NOW + 30, Ordering::SeqCst);
    assert_eq!(found(header().await).value[0].id, ids[2]);
}

#[tokio::test]
async fn a_public_image_is_checked_without_loading_every_banner() {
    let harness = harness(Role::Owner);
    let actor = &harness.actor;
    let public = public(&harness);
    let (_, image) = published_banner(&harness).await;
    ok(harness
        .service
        .save_store_information(actor, information("Loja"))
        .await);
    let logo = ok(harness.service.set_store_logo(actor, PNG.to_vec()).await);
    ok(harness.service.publish_store_information(actor).await);
    harness
        .repository
        .fail_banner_scan
        .store(true, Ordering::SeqCst);
    assert_eq!(found(public.image("loja", image).await).bytes, PNG);
    assert_eq!(found(public.image("loja", logo.id).await).bytes, PNG);
    assert!(ok(public.image("loja", ContentImageId(Uuid::new_v4())).await).is_none());
}
