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
        "CAMISA-AZUL-P",
        vec![
            VariantOption::new("Cor", "Azul"),
            VariantOption::new("Tamanho", "P"),
        ],
    )
    .unwrap_or_else(|error| panic!("valid variant should be created: {error}"));
    product
        .add_variant(first)
        .unwrap_or_else(|error| panic!("first variant should be added: {error}"));

    let duplicate_combination = ProductVariant::new(
        VariantId(Uuid::new_v4()),
        "CAMISA-AZUL-P-2",
        vec![
            VariantOption::new("tamanho", "p"),
            VariantOption::new("cor", "azul"),
        ],
    )
    .unwrap_or_else(|error| panic!("valid variant should be created: {error}"));

    assert_eq!(
        product.add_variant(duplicate_combination),
        Err(CatalogError::DuplicateVariantCombination)
    );
}

#[test]
fn sku_is_required_and_stored_trimmed_and_uppercase() {
    let variant = ProductVariant::new(VariantId(Uuid::new_v4()), " sku-azul-p ", Vec::new())
        .unwrap_or_else(|error| panic!("valid SKU should create a variant: {error}"));

    assert_eq!(variant.sku(), "SKU-AZUL-P");
    assert!(matches!(
        ProductVariant::new(VariantId(Uuid::new_v4()), "   ", Vec::new()),
        Err(CatalogError::Validation)
    ));
}

#[test]
fn variant_archival_preserves_sku_and_marks_variant_unavailable() {
    let mut variant = ProductVariant::new(VariantId(Uuid::new_v4()), " sku-1 ", Vec::new())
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
    let mut variant = ProductVariant::new(VariantId(Uuid::new_v4()), "SKU-1", Vec::new())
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

    let optionless_variant =
        ProductVariant::new(VariantId(Uuid::new_v4()), "CAFE-ROUGE-1", Vec::new())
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
            ProductVariant::new(VariantId(Uuid::new_v4()), "CAMISETA-1", Vec::new())
                .unwrap_or_else(|error| panic!("valid variant should be created: {error}")),
        )
        .unwrap_or_else(|error| panic!("valid variant should be added: {error}"));
    product
        .activate()
        .unwrap_or_else(|error| panic!("product with variant should activate: {error}"));

    product.archive();
    product
        .activate()
        .unwrap_or_else(|error| panic!("archived product with variant should reactivate: {error}"));

    assert_eq!(product.status(), ProductStatus::Active);
}
