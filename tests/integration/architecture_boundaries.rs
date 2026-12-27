#[test]
fn infrastructure_uses_explicit_cross_context_adapters() {
    let inventory = include_str!("../../src/inventory/infrastructure.rs");
    let procurement = include_str!("../../src/procurement/infrastructure.rs");
    let notifications = include_str!("../../src/notifications/infrastructure.rs");
    let promotions = include_str!("../../src/promotions/infrastructure.rs");

    assert!(inventory.contains("variant_exists_on_connection"));
    assert!(inventory.contains("lock_material_active_on_connection"));
    assert!(inventory.contains("record_audit_event_on_connection"));
    assert!(!inventory.contains("catalog_variants"));
    assert!(!inventory.contains("FROM materials"));
    assert!(!inventory.contains("audit_events"));

    assert!(procurement.contains("lock_material_active_on_connection"));
    assert!(!procurement.contains("FROM materials"));
    assert!(!procurement.contains("JOIN materials"));

    assert!(notifications.contains("tenant_member_ids_on_connection"));
    assert!(!notifications.contains("FROM memberships"));

    assert!(promotions.contains("record_audit_event_on_connection"));
    assert!(!promotions.contains("audit_events"));
}

#[test]
fn no_source_references_removed_industrial_tables() {
    fn visit(directory: &std::path::Path, found: &mut Vec<String>) {
        let entries = std::fs::read_dir(directory)
            .unwrap_or_else(|error| panic!("sources must be readable: {error}"));
        for entry in entries {
            let path = entry
                .unwrap_or_else(|error| panic!("source entry must be readable: {error}"))
                .path();
            if path.is_dir() {
                visit(&path, found);
            } else if path.extension().and_then(|extension| extension.to_str()) == Some("rs") {
                let source = std::fs::read_to_string(&path)
                    .unwrap_or_else(|error| panic!("{} must be readable: {error}", path.display()));
                for table in [
                    "resources_",
                    "engineering_",
                    "costing_",
                    "production_orders",
                    "production_outputs",
                    "inventory_material_reservations",
                    "opening_valuations",
                    "revaluations",
                    "stock_value",
                    "average_unit_cost",
                ] {
                    if source.contains(table) {
                        found.push(format!("{} uses {table}", path.display()));
                    }
                }
            }
        }
    }
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    visit(&source, &mut found);
    assert!(found.is_empty(), "{found:?}");
}

/// ADR-027 (R8): formato, tamanho e storage das fotos ficam em `media`, que não conhece os
/// contextos; Catalog e Materials guardam os próprios registros sem depender um do outro.
#[test]
fn photo_media_is_shared_without_coupling_contexts() {
    let media = [
        include_str!("../../src/media.rs"),
        include_str!("../../src/media/infrastructure.rs"),
    ];
    for source in media {
        for context in ["crate::catalog", "crate::materials", "sqlx", "axum"] {
            assert!(
                !source.contains(context),
                "media must not depend on {context}"
            );
        }
    }
    let materials = [
        include_str!("../../src/materials/application.rs"),
        include_str!("../../src/materials/infrastructure.rs"),
    ];
    for source in materials {
        assert!(!source.contains("catalog::photos"));
        assert!(!source.contains("catalog_variant_photos"));
    }
    let catalog = include_str!("../../src/catalog/infrastructure.rs");
    assert!(!catalog.contains("photo_storage_key FROM materials"));
}
