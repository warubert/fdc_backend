use super::{
    BANNER_PLACEMENTS, CollectionDetails, CollectionStatus, Homepage, HomepageSection, Hostname,
    SectionContent, SectionInput, SectionKind, StoreCollection, StorefrontError,
    StorefrontSettings, Transition, ensure_domain_capacity, is_exact_permutation, is_visible,
    publish_decision, unpublish_decision,
};
use crate::catalog::ProductStatus;
use uuid::Uuid;

const NOW: i64 = 1_800_000_000;

fn ok<T, E: std::fmt::Debug>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|error| panic!("expected success: {error:?}"))
}

fn details(slug: &str) -> CollectionDetails {
    ok(CollectionDetails::new("Verão", slug, None))
}

fn collection() -> StoreCollection {
    StoreCollection::new(Uuid::new_v4(), details(" Verão 2027 "), NOW)
}

fn input(kind: SectionKind) -> SectionInput {
    SectionInput {
        kind,
        banner_placement: None,
        collection_id: None,
        product_ids: None,
        title: None,
        body: None,
    }
}

fn text_section(body: &str) -> SectionContent {
    ok(SectionContent::new(SectionInput {
        body: Some(body.to_owned()),
        ..input(SectionKind::Text)
    }))
}

fn section(body: &str) -> HomepageSection {
    HomepageSection {
        id: Uuid::new_v4(),
        content: text_section(body),
    }
}

#[test]
fn collection_details_are_normalized_and_bounded() {
    assert_eq!(collection().details().slug(), "verao-2027");
    assert!(CollectionDetails::new(" ", "a", None).is_err());
    assert!(CollectionDetails::new(&"a".repeat(121), "a", None).is_err());
    assert!(CollectionDetails::new("a", "!!!", None).is_err());
    assert!(CollectionDetails::new("a", &"a".repeat(81), None).is_err());
    assert!(CollectionDetails::new("a", "a", Some("x".repeat(501))).is_err());
}

#[test]
fn collection_slug_is_locked_while_published_and_transitions_are_recorded() {
    let actor = Uuid::new_v4();
    let mut collection = collection();
    assert_eq!(collection.status(), CollectionStatus::Draft);
    assert_eq!(
        collection.unpublish(NOW, actor),
        Err(StorefrontError::InvalidTransition)
    );
    assert_eq!(collection.publish(NOW, actor), Transition::Changed);
    assert_eq!(collection.publish(NOW + 1, actor), Transition::Unchanged);
    assert_eq!(collection.publication().published_at, Some(NOW));
    assert_eq!(collection.publication().published_by, Some(actor));
    assert_eq!(
        collection.edit(details("outro"), NOW),
        Err(StorefrontError::SlugLocked)
    );
    ok(collection.edit(details("verao-2027"), NOW));
    assert_eq!(
        collection.unpublish(NOW + 2, actor),
        Ok(Transition::Changed)
    );
    assert_eq!(collection.status(), CollectionStatus::Draft);
    assert_eq!(collection.publication().unpublished_at, Some(NOW + 2));
    ok(collection.edit(details("outro"), NOW));
}

#[test]
fn collection_products_are_ordered_unique_and_limited() {
    let mut collection = collection();
    let (first, second, third) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    for product in [first, second, third] {
        ok(collection.add_product(product, NOW));
    }
    assert_eq!(
        collection.add_product(first, NOW),
        Err(StorefrontError::DuplicateProduct)
    );
    ok(collection.reorder(vec![third, first, second], NOW));
    assert_eq!(collection.product_ids(), [third, first, second]);
    for invalid in [
        vec![third, first],
        vec![third, first, first],
        vec![third, first, Uuid::new_v4()],
        vec![third, first, second, second],
    ] {
        assert_eq!(
            collection.reorder(invalid, NOW),
            Err(StorefrontError::Validation)
        );
    }
    assert_eq!(collection.product_ids(), [third, first, second]);
    ok(collection.remove_product(first, NOW));
    assert_eq!(
        collection.remove_product(first, NOW),
        Err(StorefrontError::NotFound)
    );
    while collection.product_ids().len() < 200 {
        ok(collection.add_product(Uuid::new_v4(), NOW));
    }
    assert_eq!(
        collection.add_product(Uuid::new_v4(), NOW),
        Err(StorefrontError::Validation)
    );
}

#[test]
fn permutation_requires_exactly_the_same_ids() {
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    assert!(is_exact_permutation(&[a, b], &[b, a]));
    assert!(is_exact_permutation(&[], &[]));
    assert!(!is_exact_permutation(&[a, b], &[a, a]));
    assert!(!is_exact_permutation(&[a, b], &[a]));
}

#[test]
fn each_section_kind_requires_exactly_its_own_fields() {
    let products = vec![Uuid::new_v4()];
    let valid = [
        SectionInput {
            banner_placement: Some("home_hero".into()),
            ..input(SectionKind::HeroBanners)
        },
        SectionInput {
            collection_id: Some(Uuid::new_v4()),
            title: Some("Destaque".into()),
            ..input(SectionKind::FeaturedCollection)
        },
        SectionInput {
            product_ids: Some(products.clone()),
            ..input(SectionKind::FeaturedProducts)
        },
        SectionInput {
            body: Some("Texto".into()),
            ..input(SectionKind::Text)
        },
    ];
    for value in valid {
        let kind = value.kind;
        assert_eq!(ok(SectionContent::new(value)).kind(), kind);
    }
    let many: Vec<Uuid> = (0..25).map(|_| Uuid::new_v4()).collect();
    let invalid = [
        input(SectionKind::HeroBanners),
        SectionInput {
            banner_placement: Some("footer".into()),
            ..input(SectionKind::HeroBanners)
        },
        SectionInput {
            banner_placement: Some("store_header".into()),
            ..input(SectionKind::HeroBanners)
        },
        SectionInput {
            banner_placement: Some("home_hero".into()),
            title: Some("não".into()),
            ..input(SectionKind::HeroBanners)
        },
        input(SectionKind::FeaturedCollection),
        input(SectionKind::FeaturedProducts),
        SectionInput {
            product_ids: Some(Vec::new()),
            ..input(SectionKind::FeaturedProducts)
        },
        SectionInput {
            product_ids: Some(many),
            ..input(SectionKind::FeaturedProducts)
        },
        SectionInput {
            product_ids: Some(vec![products[0], products[0]]),
            ..input(SectionKind::FeaturedProducts)
        },
        input(SectionKind::Text),
        SectionInput {
            body: Some("a".repeat(20_001)),
            ..input(SectionKind::Text)
        },
        SectionInput {
            body: Some("t".into()),
            collection_id: Some(Uuid::new_v4()),
            ..input(SectionKind::Text)
        },
        SectionInput {
            body: Some("t".into()),
            title: Some("x".repeat(121)),
            ..input(SectionKind::Text)
        },
    ];
    for value in invalid {
        assert!(SectionContent::new(value.clone()).is_err(), "{value:?}");
    }
}

#[test]
fn homepage_orders_at_most_thirty_sections() {
    let mut homepage = Homepage::default();
    let first = section("a");
    let second = section("b");
    ok(homepage.add_section(first.clone()));
    ok(homepage.add_section(second.clone()));
    ok(homepage.reorder_sections(&[second.id, first.id]));
    assert_eq!(homepage.draft_sections[0].id, second.id);
    assert_eq!(
        homepage.reorder_sections(&[second.id]),
        Err(StorefrontError::Validation)
    );
    assert_eq!(
        homepage.replace_section(Uuid::new_v4(), text_section("x")),
        Err(StorefrontError::NotFound)
    );
    let other_kind = ok(SectionContent::new(SectionInput {
        banner_placement: Some("home_hero".into()),
        ..input(SectionKind::HeroBanners)
    }));
    assert_eq!(
        homepage.replace_section(first.id, other_kind),
        Err(StorefrontError::Validation)
    );
    ok(homepage.replace_section(first.id, text_section("novo")));
    ok(homepage.remove_section(second.id));
    assert_eq!(
        homepage.remove_section(second.id),
        Err(StorefrontError::NotFound)
    );
    while homepage.draft_sections.len() < 30 {
        ok(homepage.add_section(section("x")));
    }
    assert_eq!(
        homepage.add_section(section("x")),
        Err(StorefrontError::Validation)
    );
}

#[test]
fn homepage_publication_copies_the_draft_and_is_idempotent() {
    let actor = Uuid::new_v4();
    let mut homepage = Homepage::default();
    assert_eq!(
        homepage.publish(NOW, actor, Uuid::new_v4),
        Err(StorefrontError::HomepageEmpty)
    );
    assert_eq!(
        homepage.unpublish(NOW, actor),
        Err(StorefrontError::InvalidTransition)
    );
    let draft = section("a");
    ok(homepage.add_section(draft.clone()));
    assert_eq!(
        homepage.publish(NOW, actor, Uuid::new_v4),
        Ok(Transition::Changed)
    );
    assert_eq!(homepage.published_sections.len(), 1);
    assert_ne!(homepage.published_sections[0].id, draft.id);
    assert_eq!(homepage.published_sections[0].content, draft.content);
    assert_eq!(
        homepage.publish(NOW + 1, actor, Uuid::new_v4),
        Ok(Transition::Unchanged)
    );
    assert_eq!(homepage.publication.published_at, Some(NOW));
    ok(homepage.replace_section(draft.id, text_section("b")));
    assert_eq!(homepage.published_sections[0].content, draft.content);
    assert_eq!(
        homepage.publish(NOW + 2, actor, Uuid::new_v4),
        Ok(Transition::Changed)
    );
    assert_eq!(homepage.unpublish(NOW + 3, actor), Ok(Transition::Changed));
    assert!(homepage.published_sections.is_empty());
    assert_eq!(homepage.publication.status, CollectionStatus::Draft);
}

#[test]
fn banner_placements_are_the_homepage_ones_of_the_content_context() {
    let content: Vec<&str> = crate::content::BannerPlacement::ALL
        .into_iter()
        .filter(|placement| placement.is_on_homepage())
        .map(crate::content::BannerPlacement::key)
        .collect();
    assert_eq!(content, BANNER_PLACEMENTS);
}

#[test]
fn hostnames_are_normalized_and_restricted_to_public_names() {
    assert_eq!(
        ok(Hostname::parse("  Loja.Example.COM ")).as_str(),
        "loja.example.com"
    );
    assert!(Hostname::parse("a.bc").is_ok());
    let longest = format!("{0}.{0}.{0}.{1}", "a".repeat(63), "b".repeat(61));
    assert_eq!(longest.len(), 253);
    assert!(Hostname::parse(&longest).is_ok());
    assert!(Hostname::parse(&format!("{longest}c")).is_err());
    for invalid in [
        "",
        "a.b",
        "localhost",
        "loja.localhost",
        "semponto",
        "https://loja.com",
        "loja.com/caminho",
        "loja.com:443",
        "192.168.0.1",
        "::1",
        "*.loja.com",
        "-loja.com",
        "loja-.com",
        "loja..com",
        "loja.com.",
        "loja_1.com",
        "lojá.com",
        "loja.123",
    ] {
        assert!(Hostname::parse(invalid).is_err(), "{invalid}");
    }
    assert!(Hostname::parse(&format!("{}.com", "a".repeat(64))).is_err());
}

#[test]
fn settings_default_to_a_closed_brazilian_storefront() {
    let settings = StorefrontSettings::default();
    assert!(!settings.is_open);
    assert_eq!(settings.timezone, "America/Sao_Paulo");
    assert!(StorefrontSettings::new(true, "America/Manaus", None).is_ok());
    assert!(StorefrontSettings::new(true, "America/Manaus", Some("BRL")).is_ok());
    assert!(StorefrontSettings::new(true, "Europe/Lisbon", None).is_err());
    assert!(StorefrontSettings::new(true, "America/Manaus", Some("USD")).is_err());
}

#[test]
fn a_store_keeps_at_most_five_domains() {
    assert!(ensure_domain_capacity(4).is_ok());
    assert_eq!(ensure_domain_capacity(5), Err(StorefrontError::Validation));
}

#[test]
fn collection_descriptions_may_span_several_lines() {
    assert!(CollectionDetails::new("a", "a", Some("um\ndois".into())).is_ok());
    assert!(CollectionDetails::new("a", "a", Some("um\u{0}".into())).is_err());
    assert!(CollectionDetails::new("a\nb", "a", None).is_err());
}

#[test]
fn a_product_is_visible_only_when_published_and_active() {
    assert!(is_visible(true, ProductStatus::Active));
    for (published, status) in [
        (false, ProductStatus::Active),
        (true, ProductStatus::Draft),
        (true, ProductStatus::Archived),
        (false, ProductStatus::Draft),
    ] {
        assert!(!is_visible(published, status), "{published} {status:?}");
    }
}

#[test]
fn product_publication_transitions() {
    assert_eq!(
        publish_decision(false, ProductStatus::Active),
        Ok(Transition::Changed)
    );
    assert_eq!(
        publish_decision(true, ProductStatus::Active),
        Ok(Transition::Unchanged)
    );
    for published in [false, true] {
        for status in [ProductStatus::Draft, ProductStatus::Archived] {
            assert_eq!(
                publish_decision(published, status),
                Err(StorefrontError::ProductNotPublishable)
            );
        }
    }
    assert_eq!(unpublish_decision(true), Ok(Transition::Changed));
    assert_eq!(
        unpublish_decision(false),
        Err(StorefrontError::InvalidTransition)
    );
}
