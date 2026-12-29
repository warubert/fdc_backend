//! Catálogo público (ADR-030). Harness da loja em `tests/unit/storefront/application.rs`.

use crate::{
    catalog::{
        VariantOption,
        application::{
            PublicCandidate, PublicCandidateFilter, PublicCandidateVariant, PublicCategory,
            PublicDetail, PublicDetailVariant, PublicListPhoto, PublicVariantPhoto,
        },
    },
    identity::{Role, TenantId},
    media::{PhotoFormat, PhotoStorage, PhotoStorageError, StoredPhoto},
    storefront::application::{
        AvailabilityUnavailable, Money, ProductCandidate, PublicCatalogQuery, PublicCatalogReader,
        PublicCatalogService, PublicSort, PurchaseState, RawCatalogQuery,
        StorefrontApplicationError, StorefrontRepositoryError, StorefrontResolver,
        VariantAvailabilityReader,
        tests::{FakeClock, NOW, harness, locked},
    },
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::Duration,
};
use uuid::Uuid;

/// Fake do Inventory: variantes compráveis, falha ou demora.
#[derive(Clone, Default)]
struct FakeAvailability {
    purchasable: Vec<Uuid>,
    fails: bool,
    delay: Duration,
    /// Instantes recebidos, para o desconto das reservas (ADR-036).
    asked_at: Arc<Mutex<Vec<i64>>>,
}

#[async_trait]
impl VariantAvailabilityReader for FakeAvailability {
    async fn purchasable_variants(
        &self,
        _tenant_id: TenantId,
        variant_ids: &[Uuid],
        now_unix: i64,
    ) -> Result<HashSet<Uuid>, AvailabilityUnavailable> {
        locked(&self.asked_at).push(now_unix);
        tokio::time::sleep(self.delay).await;
        if self.fails {
            return Err(AvailabilityUnavailable);
        }
        Ok(variant_ids
            .iter()
            .filter(|id| self.purchasable.contains(id))
            .copied()
            .collect())
    }
}

#[derive(Default)]
struct FakeCatalog {
    candidates: Vec<ProductCandidate>,
    /// Filtros repassados ao Catalog.
    filters: Arc<Mutex<Vec<PublicCandidateFilter>>>,
    detail: Option<PublicDetail>,
    photo: Option<StoredPhoto>,
    /// Slugs de produto consultados.
    asked: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl PublicCatalogReader for FakeCatalog {
    async fn product_candidates(
        &self,
        _tenant_id: TenantId,
        filter: &PublicCandidateFilter,
    ) -> Result<Vec<ProductCandidate>, StorefrontRepositoryError> {
        locked(&self.filters).push(filter.clone());
        Ok(self.candidates.clone())
    }

    async fn categories(
        &self,
        _tenant_id: TenantId,
    ) -> Result<Vec<PublicCategory>, StorefrontRepositoryError> {
        Ok(Vec::new())
    }

    async fn product_detail(
        &self,
        _tenant_id: TenantId,
        slug: &str,
    ) -> Result<Option<PublicDetail>, StorefrontRepositoryError> {
        locked(&self.asked).push(slug.to_owned());
        Ok(self.detail.clone())
    }

    async fn product_photo(
        &self,
        _tenant_id: TenantId,
        slug: &str,
    ) -> Result<Option<StoredPhoto>, StorefrontRepositoryError> {
        locked(&self.asked).push(slug.to_owned());
        Ok(self.photo.clone())
    }

    async fn variant_photo(
        &self,
        _tenant_id: TenantId,
        _photo_id: Uuid,
    ) -> Result<Option<StoredPhoto>, StorefrontRepositoryError> {
        Ok(self.photo.clone())
    }
}

/// Storage que devolve a própria chave como conteúdo, ou falha.
struct FakeStorage {
    available: bool,
}

#[async_trait]
impl PhotoStorage for FakeStorage {
    async fn put_photo(
        &self,
        _key: &str,
        _content_type: &'static str,
        _bytes: Vec<u8>,
    ) -> Result<(), PhotoStorageError> {
        Err(PhotoStorageError::Unavailable)
    }

    async fn get_photo(&self, key: &str) -> Result<Vec<u8>, PhotoStorageError> {
        if self.available {
            Ok(key.as_bytes().to_vec())
        } else {
            Err(PhotoStorageError::Unavailable)
        }
    }

    async fn delete_photo(&self, _key: &str) -> Result<(), PhotoStorageError> {
        Err(PhotoStorageError::Unavailable)
    }
}

fn price(value: &str) -> Decimal {
    value
        .parse()
        .unwrap_or_else(|error| panic!("test price: {error}"))
}

fn candidate(number: u128, published_at: i64, prices: &[&str]) -> ProductCandidate {
    ProductCandidate {
        product: PublicCandidate {
            id: Uuid::from_u128(number),
            name: format!("Produto {number}"),
            sort_name: format!("produto {number}"),
            slug: format!("produto-{number}"),
            requires_height: true,
            variants: prices
                .iter()
                .enumerate()
                .map(|(index, value)| PublicCandidateVariant {
                    id: Uuid::from_u128(number * 100 + index as u128),
                    price: price(value),
                })
                .collect(),
            photo: None,
        },
        published_at,
    }
}

/// Serviço sobre uma loja aberta de slug `loja`.
fn open_service(reader: FakeCatalog) -> PublicCatalogService {
    service_with(reader, FakeStorage { available: true })
}

fn service_with(reader: FakeCatalog, storage: FakeStorage) -> PublicCatalogService {
    service_for(reader, storage, FakeAvailability::default())
}

fn service_for(
    reader: FakeCatalog,
    storage: FakeStorage,
    availability: FakeAvailability,
) -> PublicCatalogService {
    let store = harness(Role::Owner);
    locked(&store.repository.settings).is_open = true;
    PublicCatalogService::new(
        StorefrontResolver::new(store.repository.clone()),
        Arc::new(reader),
        Arc::new(availability),
        Arc::new(storage),
        Arc::new(FakeClock),
    )
}

fn query(pairs: &[(&str, &str)]) -> RawCatalogQuery {
    let mut raw = RawCatalogQuery::default();
    for (key, value) in pairs {
        let value = Some((*value).to_owned());
        match *key {
            "q" => raw.q = value,
            "category" => raw.category = value,
            "min_price" => raw.min_price = value,
            "max_price" => raw.max_price = value,
            "available_only" => raw.available_only = value,
            "sort" => raw.sort = value,
            "limit" => raw.limit = value,
            "offset" => raw.offset = value,
            other => panic!("unknown parameter {other}"),
        }
    }
    raw
}

#[test]
fn pagination_parameters_are_bounded() {
    let defaults = PublicCatalogQuery::parse(&RawCatalogQuery::default())
        .unwrap_or_else(|error| panic!("defaults: {error}"));
    assert_eq!((defaults.limit, defaults.offset), (24, 0));
    for pairs in [("limit", "1"), ("limit", "48"), ("offset", "10000")] {
        assert!(
            PublicCatalogQuery::parse(&query(&[pairs])).is_ok(),
            "{pairs:?}"
        );
    }
    for pairs in [
        ("limit", "0"),
        ("limit", "49"),
        ("limit", "-1"),
        ("limit", "x"),
        ("limit", ""),
        ("offset", "-1"),
        ("offset", "10001"),
        ("offset", "1.5"),
    ] {
        assert!(
            PublicCatalogQuery::parse(&query(&[pairs])).is_err(),
            "{pairs:?}"
        );
    }
}

#[test]
fn money_is_brl_with_two_decimal_places() {
    for (input, expected) in [("59.9", "59.90"), ("10", "10.00"), ("0.05", "0.05")] {
        let money = Money::brl(price(input));
        assert_eq!(money.amount.to_string(), expected);
        assert_eq!(money.currency, "BRL");
    }
}

#[tokio::test]
async fn the_list_is_paginated_with_price_range_and_photo() {
    let mut first = candidate(1, 30, &["89.9", "59.9"]);
    first.product.photo = Some(PublicListPhoto::Product {
        format: PhotoFormat::Png,
    });
    let second = candidate(2, 20, &["10"]);
    // Sem variante com preço: não é vendável e não aparece.
    let empty = candidate(3, 25, &[]);
    let third = candidate(4, 10, &["20"]);
    let service = open_service(FakeCatalog {
        candidates: vec![third, second, empty, first],
        ..FakeCatalog::default()
    });

    let read = service
        .products("loja", &query(&[("limit", "2")]))
        .await
        .unwrap_or_else(|error| panic!("list: {error}"))
        .unwrap_or_else(|| panic!("store resolves"));
    let page = read.value;
    assert_eq!((page.total, page.limit, page.offset), (3, 2, 0));
    let names: Vec<&str> = page.items.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(
        names,
        ["Produto 1", "Produto 2"],
        "newest publication first"
    );
    assert_eq!(page.items[0].price_min, Money::brl(price("59.90")));
    assert_eq!(page.items[0].price_max, Money::brl(price("89.90")));
    assert_eq!(
        page.items[0].photo,
        Some(PublicListPhoto::Product {
            format: PhotoFormat::Png
        })
    );
    assert_eq!(page.items[0].purchase_state, PurchaseState::Unavailable);

    let beyond = service
        .products("loja", &query(&[("offset", "10")]))
        .await
        .unwrap_or_else(|error| panic!("list: {error}"))
        .unwrap_or_else(|| panic!("store resolves"));
    assert_eq!((beyond.value.total, beyond.value.items.len()), (3, 0));
    assert!(
        service
            .products("outra", &RawCatalogQuery::default())
            .await
            .unwrap_or_else(|error| panic!("list: {error}"))
            .is_none()
    );
}

fn detail(prices: &[&str]) -> PublicDetail {
    PublicDetail {
        id: Uuid::from_u128(1),
        name: "Camiseta".to_owned(),
        slug: "camiseta".to_owned(),
        description: Some("Algodão".to_owned()),
        categories: Vec::new(),
        requires_height: true,
        photo: Some(PhotoFormat::Webp),
        variants: prices
            .iter()
            .enumerate()
            .map(|(index, value)| PublicDetailVariant {
                id: Uuid::from_u128(100 + index as u128),
                name: format!("V{index}"),
                sku: format!("SKU-{index}"),
                options: vec![VariantOption::new("Tamanho", "P")],
                price: price(value),
                photos: vec![PublicVariantPhoto {
                    id: Uuid::from_u128(200 + index as u128),
                    format: PhotoFormat::Png,
                }],
            })
            .collect(),
    }
}

#[tokio::test]
async fn the_detail_keeps_variant_order_options_prices_and_photos() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let service = open_service(FakeCatalog {
        detail: Some(detail(&["59.9", "10"])),
        asked: asked.clone(),
        ..FakeCatalog::default()
    });
    let read = service
        .product("loja", " CAMISETA ")
        .await
        .unwrap_or_else(|error| panic!("detail: {error}"))
        .unwrap_or_else(|| panic!("product is visible"));
    assert_eq!(*locked(&asked), ["camiseta"], "slug is normalized");
    let product = read.value;
    assert_eq!(product.photo, Some(PhotoFormat::Webp));
    assert_eq!(product.purchase_state, PurchaseState::Unavailable);
    let skus: Vec<&str> = product.variants.iter().map(|v| v.sku.as_str()).collect();
    assert_eq!(skus, ["SKU-0", "SKU-1"]);
    assert_eq!(product.variants[0].price, Money::brl(price("59.90")));
    assert_eq!(product.variants[0].options[0].value(), "P");
    assert_eq!(product.variants[0].photos[0].id, Uuid::from_u128(200));
}

#[tokio::test]
async fn an_impossible_product_slug_never_reaches_the_database() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let service = open_service(FakeCatalog {
        detail: Some(detail(&["1"])),
        photo: Some(StoredPhoto {
            storage_key: "chave".to_owned(),
            format: PhotoFormat::Png,
        }),
        asked: asked.clone(),
        ..FakeCatalog::default()
    });
    for slug in ["", "  ", "a\0b", "a b", "a_b", "camisão", "a/b"] {
        assert!(
            service
                .product("loja", slug)
                .await
                .is_ok_and(|read| read.is_none()),
            "{slug:?}"
        );
        assert!(
            service
                .product_photo("loja", slug)
                .await
                .is_ok_and(|photo| photo.is_none()),
            "{slug:?}"
        );
    }
    assert!(locked(&asked).is_empty());

    // O Catalog não limita o tamanho do slug: um slug longo válido é consultado.
    let long = "a".repeat(300);
    assert!(
        service
            .product("loja", &long)
            .await
            .is_ok_and(|read| read.is_some())
    );
    assert_eq!(*locked(&asked), [long]);
}

#[tokio::test]
async fn photos_are_read_only_when_visible_and_storage_failures_are_reported() {
    let photo = StoredPhoto {
        storage_key: "chave".to_owned(),
        format: PhotoFormat::Jpeg,
    };
    let visible = || FakeCatalog {
        photo: Some(photo.clone()),
        ..FakeCatalog::default()
    };
    let service = open_service(visible());
    for content in [
        service.product_photo("loja", "camiseta").await,
        service.variant_photo("loja", Uuid::new_v4()).await,
    ] {
        let content = content
            .unwrap_or_else(|error| panic!("photo: {error}"))
            .unwrap_or_else(|| panic!("photo is visible"));
        assert_eq!(content.format, PhotoFormat::Jpeg);
        assert_eq!(content.bytes, b"chave");
    }
    let hidden = open_service(FakeCatalog::default());
    assert!(
        hidden
            .variant_photo("loja", Uuid::new_v4())
            .await
            .is_ok_and(|content| content.is_none())
    );
    let broken = service_with(visible(), FakeStorage { available: false });
    assert_eq!(
        broken.variant_photo("loja", Uuid::new_v4()).await.map(drop),
        Err(StorefrontApplicationError::Storage)
    );
}

async fn states(
    service: &PublicCatalogService,
) -> (bool, Vec<PurchaseState>, bool, Vec<PurchaseState>) {
    let list = service
        .products("loja", &RawCatalogQuery::default())
        .await
        .unwrap_or_else(|error| panic!("list: {error}"))
        .unwrap_or_else(|| panic!("store resolves"));
    let detail = service
        .product("loja", "camiseta")
        .await
        .unwrap_or_else(|error| panic!("detail: {error}"))
        .unwrap_or_else(|| panic!("product is visible"));
    let mut variants = vec![detail.value.purchase_state];
    variants.extend(detail.value.variants.iter().map(|v| v.purchase_state));
    (
        list.cacheable,
        list.value.items.iter().map(|i| i.purchase_state).collect(),
        detail.cacheable,
        variants,
    )
}

fn stocked_catalog() -> FakeCatalog {
    FakeCatalog {
        // Variantes 100 e 101 no primeiro produto; 200 no segundo.
        candidates: vec![candidate(1, 20, &["1", "2"]), candidate(2, 10, &["3"])],
        detail: Some(detail(&["1", "2"])),
        ..FakeCatalog::default()
    }
}

#[tokio::test]
async fn purchase_state_comes_from_the_inventory_without_quantities() {
    use PurchaseState::{Purchasable, Unavailable};
    let service = service_for(
        stocked_catalog(),
        FakeStorage { available: true },
        FakeAvailability {
            purchasable: vec![Uuid::from_u128(101)],
            ..FakeAvailability::default()
        },
    );
    let (list_cacheable, list, detail_cacheable, variants) = states(&service).await;
    assert!(list_cacheable && detail_cacheable);
    assert_eq!(list, [Purchasable, Unavailable]);
    // Produto, depois cada variante (IDs 100 e 101).
    assert_eq!(variants, [Purchasable, Unavailable, Purchasable]);
}

#[tokio::test]
async fn a_failing_or_slow_inventory_makes_everything_unavailable_and_uncacheable() {
    use PurchaseState::Unavailable;
    let all = vec![Uuid::from_u128(100), Uuid::from_u128(101)];
    for availability in [
        FakeAvailability {
            purchasable: all.clone(),
            fails: true,
            ..FakeAvailability::default()
        },
        FakeAvailability {
            purchasable: all.clone(),
            delay: Duration::from_secs(30),
            ..FakeAvailability::default()
        },
    ] {
        let service = service_for(
            stocked_catalog(),
            FakeStorage { available: true },
            availability,
        )
        .with_availability_timeout(Duration::from_millis(20));
        let (list_cacheable, list, detail_cacheable, variants) = states(&service).await;
        assert!(!list_cacheable && !detail_cacheable);
        assert_eq!(list, [Unavailable, Unavailable]);
        assert_eq!(variants, [Unavailable, Unavailable, Unavailable]);
    }
}

fn parsed(pairs: &[(&str, &str)]) -> PublicCatalogQuery {
    PublicCatalogQuery::parse(&query(pairs)).unwrap_or_else(|error| panic!("{pairs:?}: {error}"))
}

fn refused(pairs: &[(&str, &str)]) {
    assert!(
        PublicCatalogQuery::parse(&query(pairs)).is_err(),
        "{pairs:?} must be refused"
    );
}

#[test]
fn search_category_price_and_sort_are_validated() {
    let defaults = parsed(&[]);
    assert_eq!(defaults.sort, PublicSort::Newest);
    assert!(!defaults.available_only);
    assert_eq!((defaults.search, defaults.category_slug), (None, None));
    assert_eq!((defaults.min_price, defaults.max_price), (None, None));

    assert_eq!(parsed(&[("q", "  ab  ")]).search.as_deref(), Some("ab"));
    // Curingas são texto: a busca é por trecho literal.
    assert_eq!(parsed(&[("q", "%_\\")]).search.as_deref(), Some("%_\\"));
    let hundred = "é".repeat(100);
    assert!(parsed(&[("q", &hundred)]).search.is_some());
    let long = "é".repeat(101);
    for value in ["", "   ", "a", "a\0b", "a\nb", long.as_str()] {
        refused(&[("q", value)]);
    }

    // O Catalog não limita o tamanho do slug de categoria; só o formato é validado.
    let long = "a".repeat(300);
    assert!(parsed(&[("category", &long)]).category_slug.is_some());
    for value in ["", "Roupas", "a b", "a_b", "a\0"] {
        refused(&[("category", value)]);
    }

    let range = parsed(&[("min_price", "0"), ("max_price", "99999999.99")]);
    assert_eq!(range.min_price, Some(price("0")));
    assert_eq!(range.max_price, Some(price("99999999.99")));
    parsed(&[("min_price", "10.5"), ("max_price", "10.50")]);
    for value in [
        "",
        "-1",
        "-0",
        "+1",
        "1.234",
        "1.",
        ".5",
        "1,5",
        "1e3",
        "1_000",
        "100000000",
        "x",
    ] {
        refused(&[("min_price", value)]);
        refused(&[("max_price", value)]);
    }
    refused(&[("min_price", "2"), ("max_price", "1.99")]);

    assert!(parsed(&[("available_only", "true")]).available_only);
    assert!(!parsed(&[("available_only", "false")]).available_only);
    for value in ["", "1", "yes", "TRUE"] {
        refused(&[("available_only", value)]);
    }
    for (value, sort) in [
        ("newest", PublicSort::Newest),
        ("name_asc", PublicSort::NameAsc),
        ("price_asc", PublicSort::PriceAsc),
        ("price_desc", PublicSort::PriceDesc),
    ] {
        assert_eq!(parsed(&[("sort", value)]).sort, sort);
    }
    for value in ["", "name", "price", "NEWEST", "name_desc"] {
        refused(&[("sort", value)]);
    }
}

async fn ids(service: &PublicCatalogService, pairs: &[(&str, &str)]) -> (u64, Vec<u128>) {
    let page = service
        .products("loja", &query(pairs))
        .await
        .unwrap_or_else(|error| panic!("list: {error}"))
        .unwrap_or_else(|| panic!("store resolves"))
        .value;
    let ids = page.items.iter().map(|item| item.id.as_u128()).collect();
    (page.total, ids)
}

#[tokio::test]
async fn candidates_are_filtered_and_sorted_before_pagination() {
    let filters = Arc::new(Mutex::new(Vec::new()));
    let mut first = candidate(1, 10, &["50", "200"]);
    first.product.sort_name = "bermuda".to_owned();
    let mut second = candidate(2, 30, &["20"]);
    second.product.sort_name = "calca".to_owned();
    let mut third = candidate(3, 20, &["50"]);
    third.product.sort_name = "agua".to_owned();
    // Mesmo preço, nome e instante do primeiro: desempata pelo ID.
    let mut fourth = candidate(4, 10, &["50"]);
    fourth.product.sort_name = "bermuda".to_owned();
    let service = service_for(
        FakeCatalog {
            candidates: vec![fourth, third, second, first],
            filters: filters.clone(),
            ..FakeCatalog::default()
        },
        FakeStorage { available: true },
        FakeAvailability {
            // Segunda variante do primeiro e a do terceiro.
            purchasable: vec![Uuid::from_u128(101), Uuid::from_u128(300)],
            ..FakeAvailability::default()
        },
    );
    for (sort, expected) in [
        ("newest", [2, 3, 1, 4]),
        ("name_asc", [3, 1, 4, 2]),
        ("price_asc", [2, 1, 3, 4]),
        ("price_desc", [1, 3, 4, 2]),
    ] {
        assert_eq!(
            ids(&service, &[("sort", sort)]).await,
            (4, expected.to_vec()),
            "{sort}"
        );
    }
    // Basta uma variante dentro da faixa fechada.
    assert_eq!(
        ids(&service, &[("min_price", "200"), ("max_price", "200")]).await,
        (1, vec![1])
    );
    assert_eq!(ids(&service, &[("max_price", "20")]).await, (1, vec![2]));
    assert_eq!(
        ids(&service, &[("min_price", "21"), ("max_price", "49.99")]).await,
        (0, Vec::new())
    );
    assert_eq!(
        ids(&service, &[("available_only", "true")]).await,
        (2, vec![3, 1])
    );
    // Com os dois filtros, a mesma variante precisa estar na faixa e ser comprável: no primeiro,
    // a de 50 está esgotada e a comprável custa 200.
    assert_eq!(
        ids(
            &service,
            &[("available_only", "true"), ("max_price", "100")]
        )
        .await,
        (1, vec![3])
    );
    assert_eq!(
        ids(
            &service,
            &[("available_only", "true"), ("limit", "1"), ("offset", "1")]
        )
        .await,
        (2, vec![1])
    );
    locked(&filters).clear();
    ids(&service, &[("q", " Saia "), ("category", "roupas")]).await;
    assert_eq!(
        *locked(&filters),
        [PublicCandidateFilter {
            search: Some("Saia".to_owned()),
            category_slug: Some("roupas".to_owned()),
        }]
    );
}

#[tokio::test]
async fn only_purchasable_products_are_none_when_availability_is_unknown() {
    let service = service_for(
        stocked_catalog(),
        FakeStorage { available: true },
        FakeAvailability {
            fails: true,
            ..FakeAvailability::default()
        },
    );
    assert_eq!(
        ids(&service, &[("available_only", "true")]).await,
        (0, Vec::new())
    );
}

#[tokio::test]
async fn availability_is_asked_at_the_current_instant() -> Result<(), StorefrontApplicationError> {
    let availability = FakeAvailability::default();
    let asked = availability.asked_at.clone();
    let reader = FakeCatalog {
        candidates: vec![candidate(1, NOW, &["10"])],
        detail: Some(detail(&["10"])),
        ..FakeCatalog::default()
    };
    let service = service_for(reader, FakeStorage { available: true }, availability);
    service.products("loja", &query(&[])).await?;
    service.product("loja", "vestido").await?;
    assert_eq!(*locked(&asked), [NOW, NOW]);
    Ok(())
}
