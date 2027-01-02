use super::*;
use crate::identity::TenantId;
use uuid::Uuid;

#[test]
fn variant_option_combinations_are_unique_ignoring_order_and_case() {
    let tenant_id = TenantId(Uuid::new_v4());
    let mut product = Product::new(
        ProductId(Uuid::new_v4()),
        tenant_id,
        "Camisa".to_owned(),
        None,
    )
    .unwrap_or_else(|error| panic!("valid product should be created: {error}"));

    let first = ProductVariant::new(
        VariantId(Uuid::new_v4()),
        "Variante",
        "CAMISA-AZUL-P",
        vec![
            VariantOption::new("Cor", "Azul"),
            VariantOption::new("Tamanho", "P"),
        ],
        None,
    )
    .unwrap_or_else(|error| panic!("valid variant should be created: {error}"));
    product
        .add_variant(first)
        .unwrap_or_else(|error| panic!("first variant should be added: {error}"));

    let duplicate_combination = ProductVariant::new(
        VariantId(Uuid::new_v4()),
        "Variante",
        "CAMISA-AZUL-P-2",
        vec![
            VariantOption::new("tamanho", "p"),
            VariantOption::new("cor", "azul"),
        ],
        None,
    )
    .unwrap_or_else(|error| panic!("valid variant should be created: {error}"));

    assert_eq!(
        product.add_variant(duplicate_combination),
        Err(CatalogError::DuplicateVariantCombination)
    );
}

#[test]
fn sku_is_required_and_stored_trimmed_and_uppercase() {
    let variant = ProductVariant::new(
        VariantId(Uuid::new_v4()),
        "Variante",
        " sku-azul-p ",
        Vec::new(),
        None,
    )
    .unwrap_or_else(|error| panic!("valid SKU should create a variant: {error}"));

    assert_eq!(variant.sku(), "SKU-AZUL-P");
    assert!(matches!(
        ProductVariant::new(
            VariantId(Uuid::new_v4()),
            "Variante",
            "   ",
            Vec::new(),
            None
        ),
        Err(CatalogError::Validation)
    ));
}

#[test]
fn variant_archival_preserves_sku_and_marks_variant_unavailable() {
    let mut variant = ProductVariant::new(
        VariantId(Uuid::new_v4()),
        "Variante",
        " sku-1 ",
        Vec::new(),
        None,
    )
    .unwrap_or_else(|error| panic!("valid SKU should create a variant: {error}"));

    variant.archive();

    assert_eq!(variant.sku(), "SKU-1");
    assert_eq!(variant.status(), VariantStatus::Archived);
}

#[test]
fn archived_variant_does_not_satisfy_product_activation() {
    let mut product = Product::new(
        ProductId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        "Camisa".to_owned(),
        None,
    )
    .unwrap_or_else(|error| panic!("valid product should be created: {error}"));
    let mut variant = ProductVariant::new(
        VariantId(Uuid::new_v4()),
        "Variante",
        "SKU-1",
        Vec::new(),
        None,
    )
    .unwrap_or_else(|error| panic!("valid variant should be created: {error}"));
    variant.archive();
    product
        .add_variant(variant)
        .unwrap_or_else(|error| panic!("archived variant should remain attached: {error}"));

    assert_eq!(product.activate(), Err(CatalogError::ProductNeedsVariant));
}

#[test]
fn product_slug_is_generated_from_name_and_activation_requires_variant() {
    let mut product = Product::new(
        ProductId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        "Café Rouge".to_owned(),
        None,
    )
    .unwrap_or_else(|error| panic!("valid product should be created: {error}"));

    assert_eq!(product.slug(), "cafe-rouge");
    assert_eq!(product.activate(), Err(CatalogError::ProductNeedsVariant));
    set_product_price(&mut product, "59.90");

    let optionless_variant = ProductVariant::new(
        VariantId(Uuid::new_v4()),
        "Variante",
        "CAFE-ROUGE-1",
        Vec::new(),
        None,
    )
    .unwrap_or_else(|error| panic!("valid optionless variant should be created: {error}"));
    product
        .add_variant(optionless_variant)
        .unwrap_or_else(|error| panic!("optionless variant should be added: {error}"));
    product
        .activate()
        .unwrap_or_else(|error| panic!("product with a variant should activate: {error}"));
}

#[test]
fn category_slug_is_generated_from_name() {
    let category = Category::new(
        CategoryId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        "Moda & Acessórios".to_owned(),
        None,
        None,
    )
    .unwrap_or_else(|error| panic!("valid category should be created: {error}"));

    assert_eq!(category.slug(), "moda-acessorios");
}

#[test]
fn product_categories_are_tenant_scoped() {
    let tenant_id = TenantId(Uuid::new_v4());
    let mut product = Product::new(
        ProductId(Uuid::new_v4()),
        tenant_id,
        "Camisa".to_owned(),
        None,
    )
    .unwrap_or_else(|error| panic!("valid product should be created: {error}"));
    let category = Category::new(
        CategoryId(Uuid::new_v4()),
        tenant_id,
        "Roupas".to_owned(),
        None,
        None,
    )
    .unwrap_or_else(|error| panic!("valid category should be created: {error}"));
    let foreign_category = Category::new(
        CategoryId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        "Roupas".to_owned(),
        None,
        None,
    )
    .unwrap_or_else(|error| panic!("valid foreign category should be created: {error}"));

    product
        .assign_category(&category)
        .unwrap_or_else(|error| panic!("same-tenant category should be assigned: {error}"));

    assert_eq!(product.category_ids(), &[category.id()]);
    assert_eq!(
        product.assign_category(&foreign_category),
        Err(CatalogError::CrossTenantReference)
    );
}

#[test]
fn category_cannot_be_its_own_parent() {
    let category_id = CategoryId(Uuid::new_v4());

    assert_eq!(
        Category::new(
            category_id,
            TenantId(Uuid::new_v4()),
            "Roupas".to_owned(),
            None,
            Some(category_id),
        ),
        Err(CatalogError::InvalidParent)
    );
}

#[test]
fn renaming_category_does_not_change_slug_automatically() {
    let mut category = Category::new(
        CategoryId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        "Roupas".to_owned(),
        None,
        None,
    )
    .unwrap_or_else(|error| panic!("valid category should be created: {error}"));

    category
        .rename("Vestuário")
        .unwrap_or_else(|error| panic!("valid category name should be accepted: {error}"));
    assert_eq!(category.name(), "Vestuário");
    assert_eq!(category.slug(), "roupas");

    category
        .set_slug("vestuario")
        .unwrap_or_else(|error| panic!("valid explicit slug should be accepted: {error}"));
    assert_eq!(category.slug(), "vestuario");
}

#[test]
fn renaming_product_does_not_change_slug_automatically() {
    let mut product = Product::new(
        ProductId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        "Camiseta Básica".to_owned(),
        None,
    )
    .unwrap_or_else(|error| panic!("valid product should be created: {error}"));

    product
        .rename("Camiseta Premium")
        .unwrap_or_else(|error| panic!("valid product name should be accepted: {error}"));
    assert_eq!(product.name(), "Camiseta Premium");
    assert_eq!(product.slug(), "camiseta-basica");

    product
        .set_slug("camiseta-premium")
        .unwrap_or_else(|error| panic!("valid explicit slug should be accepted: {error}"));
    assert_eq!(product.slug(), "camiseta-premium");
}

#[test]
fn archived_product_can_be_reactivated_when_it_has_a_variant() {
    let mut product = Product::new(
        ProductId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        "Camiseta Básica".to_owned(),
        None,
    )
    .unwrap_or_else(|error| panic!("valid product should be created: {error}"));
    product
        .add_variant(
            ProductVariant::new(
                VariantId(Uuid::new_v4()),
                "Variante",
                "CAMISETA-1",
                Vec::new(),
                None,
            )
            .unwrap_or_else(|error| panic!("valid variant should be created: {error}")),
        )
        .unwrap_or_else(|error| panic!("valid variant should be added: {error}"));
    set_product_price(&mut product, "39.90");
    product
        .activate()
        .unwrap_or_else(|error| panic!("product with variant should activate: {error}"));

    product.archive();
    product
        .activate()
        .unwrap_or_else(|error| panic!("archived product with variant should reactivate: {error}"));

    assert_eq!(product.status(), ProductStatus::Active);
}

fn price(value: &str) -> Price {
    let amount = value
        .parse()
        .unwrap_or_else(|error| panic!("valid decimal {value}: {error}"));
    Price::new(amount).unwrap_or_else(|error| panic!("valid price {value}: {error}"))
}

fn set_product_price(product: &mut Product, value: &str) {
    product
        .set_price(Some(price(value)))
        .unwrap_or_else(|error| panic!("product price should be accepted: {error}"));
}

fn draft_product() -> Product {
    Product::new(
        ProductId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        "Camisa".to_owned(),
        None,
    )
    .unwrap_or_else(|error| panic!("valid product should be created: {error}"))
}

fn variant(sku: &str, own_price: Option<&str>) -> ProductVariant {
    ProductVariant::new(
        VariantId(Uuid::new_v4()),
        "Azul P",
        sku,
        vec![VariantOption::new("Código", sku)],
        own_price.map(price),
    )
    .unwrap_or_else(|error| panic!("valid variant should be created: {error}"))
}

#[test]
fn price_is_non_negative_brl_with_at_most_two_places() {
    assert_eq!(
        price("89.9").amount(),
        "89.90".parse::<rust_decimal::Decimal>().unwrap_or_default()
    );
    assert_eq!(price("0").amount(), rust_decimal::Decimal::ZERO);
    for invalid in ["-0.01", "1.001"] {
        let amount = invalid
            .parse()
            .unwrap_or_else(|error| panic!("valid decimal {invalid}: {error}"));
        assert_eq!(
            Price::new(amount),
            Err(CatalogError::Validation),
            "{invalid}"
        );
    }
}

#[test]
fn variant_name_is_required_trimmed_and_limited() {
    let named = ProductVariant::new(
        VariantId(Uuid::new_v4()),
        "  Azul P  ",
        "SKU-1",
        Vec::new(),
        None,
    )
    .unwrap_or_else(|error| panic!("valid variant should be created: {error}"));
    assert_eq!(named.name(), "Azul P");
    for invalid in ["   ".to_owned(), "x".repeat(201)] {
        assert_eq!(
            ProductVariant::new(
                VariantId(Uuid::new_v4()),
                &invalid,
                "SKU-2",
                Vec::new(),
                None
            ),
            Err(CatalogError::Validation)
        );
    }
}

#[test]
fn product_description_is_optional_trimmed_and_limited() {
    let mut product = draft_product();
    assert_eq!(product.description(), None);
    product
        .set_description(Some("  Algodão orgânico  "))
        .unwrap_or_else(|error| panic!("valid description should be accepted: {error}"));
    assert_eq!(product.description(), Some("Algodão orgânico"));
    product
        .set_description(Some("   "))
        .unwrap_or_else(|error| panic!("blank description clears it: {error}"));
    assert_eq!(product.description(), None);
    assert_eq!(
        product.set_description(Some(&"x".repeat(2001))),
        Err(CatalogError::Validation)
    );
}

#[test]
fn effective_price_is_the_variant_price_or_else_the_product_price() {
    let product_price = Some(price("100.00"));
    assert_eq!(
        variant("SKU-1", Some("120.00")).effective_price(product_price),
        Some(price("120.00"))
    );
    assert_eq!(
        variant("SKU-2", None).effective_price(product_price),
        product_price
    );
    assert_eq!(variant("SKU-3", None).effective_price(None), None);
}

#[test]
fn activation_requires_an_effective_price_on_every_active_variant() {
    let mut product = draft_product();
    product
        .add_variant(variant("SKU-1", Some("50.00")))
        .unwrap_or_else(|error| panic!("variant should be added: {error}"));
    product
        .add_variant(variant("SKU-2", None))
        .unwrap_or_else(|error| panic!("variant should be added: {error}"));
    assert_eq!(product.activate(), Err(CatalogError::ProductNeedsPrice));
    assert_eq!(product.status(), ProductStatus::Draft);

    set_product_price(&mut product, "45.00");
    product
        .activate()
        .unwrap_or_else(|error| panic!("priced product should activate: {error}"));
    assert_eq!(product.status(), ProductStatus::Active);
}

#[test]
fn active_product_rejects_changes_that_leave_an_active_variant_without_price() {
    let mut product = draft_product();
    let priced = variant("SKU-1", Some("50.00"));
    let priced_id = priced.id();
    product
        .add_variant(priced)
        .unwrap_or_else(|error| panic!("variant should be added: {error}"));
    product
        .activate()
        .unwrap_or_else(|error| panic!("variant with own price should activate: {error}"));

    // Sem preço do produto, uma variante nova sem preço próprio não entra.
    assert_eq!(
        product.add_variant(variant("SKU-2", None)),
        Err(CatalogError::ActiveVariantNeedsPrice)
    );
    // Tirar o preço próprio da única variante deixaria o produto ativo sem preço.
    let unpriced_replacement = ProductVariant::new(
        priced_id,
        "Azul P",
        "SKU-1",
        vec![VariantOption::new("Código", "SKU-1")],
        None,
    )
    .unwrap_or_else(|error| panic!("valid variant should be created: {error}"));
    assert_eq!(
        product.replace_variant(unpriced_replacement.clone()),
        Err(CatalogError::ActiveVariantNeedsPrice)
    );

    // Com preço do produto, as duas mudanças passam; limpá-lo depois não.
    set_product_price(&mut product, "45.00");
    product
        .replace_variant(unpriced_replacement)
        .unwrap_or_else(|error| panic!("product price covers the variant: {error}"));
    product
        .add_variant(variant("SKU-2", None))
        .unwrap_or_else(|error| panic!("product price covers the new variant: {error}"));
    assert_eq!(
        product.set_price(None),
        Err(CatalogError::ActiveVariantNeedsPrice)
    );
    assert_eq!(product.price(), Some(price("45.00")));

    // Em rascunho não há exigência.
    product.archive();
    product
        .set_price(None)
        .unwrap_or_else(|error| panic!("archived product may lose its price: {error}"));
}

#[test]
fn replacing_an_unknown_variant_is_rejected() {
    let mut product = draft_product();
    assert_eq!(
        product.replace_variant(variant("SKU-1", None)),
        Err(CatalogError::VariantNotFound)
    );
}

#[test]
fn products_require_height_unless_turned_off() {
    let mut product = Product::new(
        ProductId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        "Camisa".to_owned(),
        None,
    )
    .unwrap_or_else(|error| panic!("valid product should be created: {error}"));

    assert!(product.requires_height());
    product.set_requires_height(false);
    assert!(!product.requires_height());
}

#[test]
fn product_package_accepts_only_the_shippable_limits() {
    for (weight, height, width, length) in [(1, 1, 1, 1), (30_000, 200, 200, 200)] {
        let package = ProductPackage::new(weight, height, width, length)
            .unwrap_or_else(|error| panic!("valid package: {error}"));
        assert_eq!(
            (
                i64::from(package.weight_grams()),
                i64::from(package.height_cm()),
                i64::from(package.width_cm()),
                i64::from(package.length_cm()),
            ),
            (weight, height, width, length)
        );
    }
    for (weight, height, width, length) in [
        (0, 1, 1, 1),
        (30_001, 1, 1, 1),
        (-1, 1, 1, 1),
        (1, 0, 1, 1),
        (1, 201, 1, 1),
        (1, 1, 0, 1),
        (1, 1, 201, 1),
        (1, 1, 1, 0),
        (1, 1, 1, i64::MAX),
    ] {
        assert!(matches!(
            ProductPackage::new(weight, height, width, length),
            Err(CatalogError::Validation)
        ));
    }
}

#[test]
fn option_color_is_a_six_digit_hex_stored_in_lowercase() {
    let color = OptionColor::new(" #1F3A5F ")
        .unwrap_or_else(|error| panic!("valid color must be accepted: {error}"));
    assert_eq!(color.as_str(), "#1f3a5f");

    for invalid in [
        "", "#", "1f3a5f", "#1f3", "#1f3a5", "#1f3a5f0", "#1f3a5g", "azul", "#1f3a5é",
    ] {
        assert!(
            matches!(OptionColor::new(invalid), Err(CatalogError::Validation)),
            "{invalid}"
        );
    }
}

#[test]
fn option_color_does_not_take_part_in_the_variant_combination() {
    let color = OptionColor::new("#1f3a5f")
        .unwrap_or_else(|error| panic!("valid color must be accepted: {error}"));
    let build = |option: VariantOption| {
        ProductVariant::new(
            VariantId(Uuid::new_v4()),
            "Azul",
            "AZUL",
            vec![option],
            None,
        )
        .unwrap_or_else(|error| panic!("valid variant must be created: {error}"))
    };
    let plain = build(VariantOption::new("Cor", "Azul"));
    let colored = build(VariantOption::new("Cor", "Azul").with_color(Some(color.clone())));

    assert_eq!(plain.option_signature(), colored.option_signature());
    assert_eq!(colored.options()[0].color(), Some(&color));
    assert_eq!(plain.options()[0].color(), None);
}
