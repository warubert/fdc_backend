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
fn stock_valuation_domain_is_pure_and_its_adapter_stays_in_inventory() {
    let domain = include_str!("../../src/inventory/valuation.rs");
    for forbidden in ["sqlx", "axum", "presentation", "reqwest", "async fn"] {
        assert!(
            !domain.contains(forbidden),
            "valuation domain must not depend on {forbidden}"
        );
    }

    let adapter = include_str!("../../src/inventory/valuation_infrastructure.rs");
    assert!(adapter.contains("variant_exists_on_connection"));
    assert!(adapter.contains("insert_inventory_audit_on_connection"));
    for forbidden in [
        "catalog_variants",
        "FROM materials",
        "JOIN materials",
        "audit_events",
    ] {
        assert!(
            !adapter.contains(forbidden),
            "valuation adapter must not touch {forbidden}"
        );
    }
}

#[test]
fn stock_valuation_routes_exist_only_under_the_admin_inventory_api() {
    let presentation = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/presentation");
    let mut valuation_routes = 0;
    let entries = std::fs::read_dir(&presentation)
        .unwrap_or_else(|error| panic!("presentation sources must be readable: {error}"));
    for entry in entries {
        let path = entry
            .unwrap_or_else(|error| panic!("presentation entry must be readable: {error}"))
            .path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("{} must be readable: {error}", path.display()));
        for route in source.split('"').filter(|text| text.starts_with("/api/")) {
            if route.contains("valuation") || route.ends_with("/revaluations") {
                assert!(
                    route.starts_with("/api/v1/admin/inventory/"),
                    "{route} in {} exposes stock valuation outside the admin inventory API",
                    path.display()
                );
                valuation_routes += 1;
            }
        }
    }
    assert_eq!(valuation_routes, 9);
}
