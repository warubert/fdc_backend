use super::{
    AddressInput, Banner, BannerContent, BannerPlacement, ContentError, ContentPage, PageContent,
    PublicationStatus, SocialLinksInput, StoreInformation, StoreInformationInput,
    StoreInformationRecord, Transition,
};
use uuid::Uuid;

const NOW: i64 = 1_800_000_000;
const MIN_UNIX: i64 = -62_135_596_800;
const MAX_UNIX: i64 = 253_402_300_799;

fn ok<T, E: std::fmt::Debug>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|error| panic!("expected success: {error:?}"))
}

fn information(
    change: impl FnOnce(&mut StoreInformationInput),
) -> Result<StoreInformation, ContentError> {
    let mut input = StoreInformationInput {
        display_name: "Loja".to_owned(),
        ..StoreInformationInput::default()
    };
    change(&mut input);
    StoreInformation::new(input)
}

fn page_content(title: &str) -> PageContent {
    ok(PageContent::new(title, "Corpo", None, None))
}

fn page() -> ContentPage {
    ok(ContentPage::new(
        Uuid::new_v4(),
        " Sobre Nós ",
        page_content("Sobre"),
        NOW,
    ))
}

fn banner() -> Banner {
    ok(Banner::new(
        Uuid::new_v4(),
        BannerPlacement::HomeHero,
        0,
        ok(BannerContent::new("Promo", None, None)),
        NOW,
    ))
}

#[test]
fn store_information_requires_a_display_name_within_the_limit() {
    assert!(information(|input| input.display_name = "  ".into()).is_err());
    assert!(information(|input| input.display_name = "é".repeat(120)).is_ok());
    assert!(information(|input| input.display_name = "é".repeat(121)).is_err());
    assert!(information(|input| input.display_name = "a\u{0}b".into()).is_err());
}

#[test]
fn store_information_validates_and_normalizes_contact_fields() {
    let value = ok(information(|input| {
        input.contact_email = Some("  Contato@Loja.COM ".into());
        input.contact_phone = Some("+55 (81) 99999-0000".into());
        input.description = Some("   ".into());
    }));
    assert_eq!(value.contact_email(), Some("contato@loja.com"));
    assert_eq!(value.description(), None);
    for email in ["sem-arroba", "@x.com", "x@", "a b@x.com"] {
        assert!(
            information(|input| input.contact_email = Some(email.into())).is_err(),
            "{email}"
        );
    }
    for phone in ["1234567", "123456789012345678901", "81-ABCD-0000"] {
        assert!(
            information(|input| input.contact_phone = Some(phone.into())).is_err(),
            "{phone}"
        );
    }
    assert!(information(|input| input.description = Some("x".repeat(501))).is_err());
}

#[test]
fn store_information_address_requires_city_with_state_and_normalizes_postal_code() {
    let address = |city: Option<&str>, state: Option<&str>, postal: Option<&str>| AddressInput {
        city: city.map(Into::into),
        state: state.map(Into::into),
        postal_code: postal.map(Into::into),
        ..AddressInput::default()
    };
    let value = ok(information(|input| {
        input.address = Some(address(Some("Recife"), Some("pe"), Some("50000-123")));
    }));
    let stored = value
        .address()
        .unwrap_or_else(|| panic!("address expected"));
    assert_eq!(stored.state.as_deref(), Some("PE"));
    assert_eq!(stored.postal_code.as_deref(), Some("50000123"));
    for invalid in [
        address(Some("Recife"), None, None),
        address(None, Some("PE"), None),
        address(Some("Recife"), Some("XX"), None),
        address(None, None, Some("5000-123")),
        address(None, None, Some("abcdefgh")),
    ] {
        assert!(information(|input| input.address = Some(invalid.clone())).is_err());
    }
    let empty = ok(information(|input| {
        input.address = Some(AddressInput::default())
    }));
    assert!(empty.address().is_none());
}

#[test]
fn store_information_accepts_only_https_social_links_and_bounds_seo() {
    let link = |url: &str| {
        information(|input| {
            input.social_links = SocialLinksInput {
                instagram_url: Some(url.into()),
                ..SocialLinksInput::default()
            };
        })
    };
    assert!(link("https://instagram.com/loja").is_ok());
    for url in [
        "http://instagram.com/loja",
        "https://",
        "https:///caminho",
        "https://user@evil.com",
        "https://a b.com",
        "/relativo",
        "javascript:alert(1)",
    ] {
        assert!(link(url).is_err(), "{url}");
    }
    assert!(link(&format!("https://x.com/{}", "a".repeat(2048))).is_err());
    for field in ["youtube", "facebook", "tiktok", "whatsapp"] {
        let result = information(|input| {
            let url = Some("http://x.com".to_owned());
            match field {
                "youtube" => input.social_links.youtube_url = url,
                "facebook" => input.social_links.facebook_url = url,
                "tiktok" => input.social_links.tiktok_url = url,
                _ => input.social_links.whatsapp_url = url,
            }
        });
        assert!(result.is_err(), "{field}");
    }
    assert!(information(|input| input.seo_title = Some("x".repeat(71))).is_err());
    assert!(information(|input| input.seo_description = Some("x".repeat(161))).is_err());
}

#[test]
fn store_information_publishes_the_draft_once() {
    let actor = Uuid::new_v4();
    let mut record = StoreInformationRecord::default();
    assert_eq!(record.publish(NOW, actor), Err(ContentError::DraftMissing));
    record.save_draft(ok(information(|_| {})));
    assert!(record.published.is_none());
    assert_eq!(record.publish(NOW, actor), Ok(Transition::Changed));
    assert_eq!(record.published, record.draft);
    assert_eq!(record.published_at, Some(NOW));
    assert_eq!(
        record.publish(NOW + 10, Uuid::new_v4()),
        Ok(Transition::Unchanged)
    );
    assert_eq!(record.published_at, Some(NOW));
    record.save_draft(ok(information(|input| input.display_name = "Nova".into())));
    assert_ne!(record.published, record.draft);
}

#[test]
fn page_slug_is_normalized_and_locked_outside_draft() {
    let actor = Uuid::new_v4();
    let mut page = page();
    assert_eq!(page.slug(), "sobre-nos");
    assert!(ContentPage::new(Uuid::new_v4(), "!!!", page_content("x"), NOW).is_err());
    assert!(ContentPage::new(Uuid::new_v4(), &"a".repeat(81), page_content("x"), NOW).is_err());
    assert_eq!(page.edit("quem-somos", page_content("Novo"), NOW), Ok(()));
    assert_eq!(page.slug(), "quem-somos");
    ok(page.publish(NOW, actor));
    assert_eq!(
        page.edit("outro", page_content("Novo"), NOW),
        Err(ContentError::SlugLocked)
    );
    ok(page.edit("quem-somos", page_content("Rascunho"), NOW));
    assert_eq!(page.published().map(PageContent::title), Some("Novo"));
    assert_eq!(page.draft().title(), "Rascunho");
}

#[test]
fn page_content_and_banner_content_respect_limits() {
    assert!(PageContent::new("", "corpo", None, None).is_err());
    assert!(PageContent::new("t", "  ", None, None).is_err());
    assert!(PageContent::new("t", &"a".repeat(20_001), None, None).is_err());
    assert!(PageContent::new("t", "a\nb", None, None).is_ok());
    assert!(PageContent::new("t", "b", Some("x".repeat(71)), None).is_err());
    assert!(PageContent::new("t", "b", None, Some("x".repeat(161))).is_err());
    assert!(BannerContent::new("", None, None).is_err());
    assert!(BannerContent::new("t", Some("x".repeat(501)), None).is_err());
    for url in ["https://loja.com/x", "/colecoes/verao?a=1"] {
        assert!(
            BannerContent::new("t", None, Some(url.into())).is_ok(),
            "{url}"
        );
    }
    for url in [
        "//evil.com",
        "http://x.com",
        "colecoes",
        "/a\\b",
        "/a\nb",
        "/\\evil.com",
    ] {
        assert!(
            BannerContent::new("t", None, Some(url.into())).is_err(),
            "{url}"
        );
    }
}

#[test]
fn banner_placement_and_sort_order_are_closed_and_publishing_needs_an_image() {
    assert_eq!(
        BannerPlacement::from_key("home_hero"),
        Some(BannerPlacement::HomeHero)
    );
    assert_eq!(
        BannerPlacement::from_key("home_secondary"),
        Some(BannerPlacement::HomeSecondary)
    );
    assert_eq!(BannerPlacement::from_key("footer"), None);
    let content = || ok(BannerContent::new("t", None, None));
    for sort_order in [-1, 1001] {
        assert!(
            Banner::new(
                Uuid::new_v4(),
                BannerPlacement::HomeHero,
                sort_order,
                content(),
                NOW
            )
            .is_err()
        );
    }
    let mut banner = banner();
    assert!(!banner.has_image());
    assert_eq!(
        banner.publish(NOW, Uuid::new_v4()),
        Err(ContentError::BannerImageRequired)
    );
    assert_eq!(
        banner.schedule(NOW, Some(NOW + 1), NOW, Uuid::new_v4()),
        Err(ContentError::BannerImageRequired)
    );
    assert_eq!(banner.state().status(), PublicationStatus::Draft);
    assert!(banner.published().is_none());
    assert_eq!(
        banner.unpublish(NOW, Uuid::new_v4()),
        Err(ContentError::InvalidTransition)
    );
    assert_eq!(banner.ensure_deletable(), Ok(()));
}

#[test]
fn publish_and_unpublish_transitions_record_actor_and_instant() {
    let actor = Uuid::new_v4();
    let mut page = page();
    assert_eq!(
        page.unpublish(NOW, actor),
        Err(ContentError::InvalidTransition)
    );
    assert!(!page.state().is_live(NOW));
    assert_eq!(page.publish(NOW, actor), Ok(Transition::Changed));
    assert_eq!(page.state().status(), PublicationStatus::Published);
    assert_eq!(page.state().published_at(), Some(NOW));
    assert_eq!(page.state().published_by(), Some(actor));
    assert!(page.state().is_live(NOW + 1_000_000));
    assert_eq!(page.publish(NOW + 5, actor), Ok(Transition::Unchanged));
    assert_eq!(page.state().published_at(), Some(NOW));
    ok(page.edit("sobre-nos", page_content("v2"), NOW));
    assert_eq!(page.publish(NOW + 6, actor), Ok(Transition::Changed));
    assert_eq!(page.state().published_at(), Some(NOW + 6));
    assert_eq!(page.ensure_deletable(), Err(ContentError::Published));

    let other = Uuid::new_v4();
    assert_eq!(page.unpublish(NOW + 7, other), Ok(Transition::Changed));
    assert_eq!(page.state().status(), PublicationStatus::Draft);
    assert_eq!(page.state().unpublished_at(), Some(NOW + 7));
    assert_eq!(page.state().unpublished_by(), Some(other));
    assert!(page.published().is_none());
    assert!(!page.state().is_live(NOW + 8));
    assert_eq!(page.ensure_deletable(), Ok(()));
}

#[test]
fn schedule_validates_the_period_and_is_live_only_inside_it() {
    let actor = Uuid::new_v4();
    let mut page = page();
    for (start, end) in [
        (NOW + 10, Some(NOW + 10)),
        (NOW + 10, Some(NOW + 9)),
        (NOW - 100, Some(NOW)),
        (MIN_UNIX - 1, None),
        (MAX_UNIX + 1, None),
        (NOW, Some(MAX_UNIX + 1)),
    ] {
        assert_eq!(
            page.schedule(start, end, NOW, actor),
            Err(ContentError::Validation),
            "{start} {end:?}"
        );
    }
    assert_eq!(page.state().status(), PublicationStatus::Draft);

    assert_eq!(
        page.schedule(NOW + 10, Some(NOW + 20), NOW, actor),
        Ok(Transition::Changed)
    );
    assert_eq!(page.state().status(), PublicationStatus::Scheduled);
    assert_eq!(page.state().scheduled_start_at(), Some(NOW + 10));
    assert_eq!(page.state().scheduled_end_at(), Some(NOW + 20));
    assert!(page.published().is_some());
    for (instant, live) in [
        (NOW, false),
        (NOW + 10, true),
        (NOW + 19, true),
        (NOW + 20, false),
    ] {
        assert_eq!(page.state().is_live(instant), live, "{instant}");
    }
    assert_eq!(
        page.schedule(NOW + 10, Some(NOW + 20), NOW + 1, actor),
        Ok(Transition::Unchanged)
    );
    assert_eq!(
        page.schedule(NOW - 50, None, NOW, actor),
        Ok(Transition::Changed)
    );
    assert!(page.state().is_live(NOW));
    assert_eq!(page.state().published_at(), Some(NOW));
    assert_eq!(page.publish(NOW + 1, actor), Ok(Transition::Changed));
    assert_eq!(page.state().scheduled_start_at(), None);
    assert_eq!(page.state().scheduled_end_at(), None);
    assert_eq!(
        page.schedule(MIN_UNIX, Some(MAX_UNIX), NOW, actor),
        Ok(Transition::Changed)
    );
    assert_eq!(page.unpublish(NOW, actor), Ok(Transition::Changed));
    assert_eq!(page.state().scheduled_start_at(), None);
}

#[test]
fn rescheduling_with_a_changed_draft_republishes_it() {
    let actor = Uuid::new_v4();
    let mut page = page();
    ok(page.schedule(NOW + 10, None, NOW, actor));
    ok(page.edit("sobre-nos", page_content("v2"), NOW));
    assert_eq!(
        page.schedule(NOW + 10, None, NOW, actor),
        Ok(Transition::Changed)
    );
    assert_eq!(page.published().map(PageContent::title), Some("v2"));
}

#[test]
fn descriptions_and_subtitles_may_span_several_lines() {
    let value = ok(information(|input| {
        input.description = Some("Linha 1\nLinha 2".into());
    }));
    assert_eq!(value.description(), Some("Linha 1\nLinha 2"));
    assert!(BannerContent::new("t", Some("a\nb".into()), None).is_ok());
    assert!(information(|input| input.description = Some("a\u{0}b".into())).is_err());
    assert!(information(|input| input.seo_title = Some("a\nb".into())).is_err());
}
