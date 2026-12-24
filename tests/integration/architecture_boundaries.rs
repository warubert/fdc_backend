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

#[test]
fn resources_domain_is_pure_and_its_adapter_uses_the_identity_audit_port() {
    let domain = include_str!("../../src/resources.rs");
    for forbidden in ["sqlx", "axum", "presentation", "reqwest", "async fn"] {
        assert!(
            !domain.contains(forbidden),
            "resources domain must not depend on {forbidden}"
        );
    }

    let adapter = include_str!("../../src/resources/infrastructure.rs");
    assert!(adapter.contains("record_audit_event_on_connection"));
    for forbidden in [
        "audit_events",
        "FROM materials",
        "catalog_variants",
        "inventory_",
    ] {
        assert!(
            !adapter.contains(forbidden),
            "resources adapter must not touch {forbidden}"
        );
    }
}

#[test]
fn resources_routes_exist_only_under_the_admin_resources_api() {
    let presentation = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/presentation");
    let entries = std::fs::read_dir(&presentation)
        .unwrap_or_else(|error| panic!("presentation sources must be readable: {error}"));
    for entry in entries {
        let path = entry
            .unwrap_or_else(|error| panic!("presentation entry must be readable: {error}"))
            .path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("rs") {
            continue;
        }
        let is_resources_module =
            path.file_name().and_then(|name| name.to_str()) == Some("resources.rs");
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("{} must be readable: {error}", path.display()));
        for route in source.split('"').filter(|text| text.starts_with("/api/")) {
            if is_resources_module {
                assert!(
                    route.starts_with("/api/v1/admin/resources/"),
                    "{route} exposes Resources outside the admin resources API"
                );
            } else {
                assert!(
                    !route.starts_with("/api/v1/admin/resources"),
                    "{route} in {} registers a Resources route outside its module",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn engineering_domain_is_pure_and_its_adapter_uses_owner_context_ports() {
    let domain = include_str!("../../src/engineering.rs");
    for forbidden in ["sqlx", "axum", "presentation", "reqwest", "async fn"] {
        assert!(
            !domain.contains(forbidden),
            "engineering domain must not depend on {forbidden}"
        );
    }

    let adapter = include_str!("../../src/engineering/infrastructure.rs");
    for required in [
        "record_audit_event_on_connection",
        "variant_status_on_connection",
        "material_unit_profile_on_connection",
        "work_center_status_on_connection",
        "machine_profile_on_connection",
    ] {
        assert!(
            adapter.contains(required),
            "engineering adapter must use the owner context port {required}"
        );
    }
    for forbidden in [
        "audit_events",
        "catalog_variants",
        "FROM materials",
        "JOIN materials",
        "materials_unit_conversions",
        "resources_work_centers",
        "resources_machines",
    ] {
        assert!(
            !adapter.contains(forbidden),
            "engineering adapter must not touch {forbidden}"
        );
    }
}

#[test]
fn engineering_routes_exist_only_under_the_admin_engineering_api() {
    let presentation = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/presentation");
    let entries = std::fs::read_dir(&presentation)
        .unwrap_or_else(|error| panic!("presentation sources must be readable: {error}"));
    for entry in entries {
        let path = entry
            .unwrap_or_else(|error| panic!("presentation entry must be readable: {error}"))
            .path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("rs") {
            continue;
        }
        let is_engineering_module =
            path.file_name().and_then(|name| name.to_str()) == Some("engineering.rs");
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("{} must be readable: {error}", path.display()));
        for route in source.split('"').filter(|text| text.starts_with("/api/")) {
            if is_engineering_module {
                assert!(
                    route.starts_with("/api/v1/admin/engineering/"),
                    "{route} exposes Engineering outside the admin engineering API"
                );
            } else {
                assert!(
                    !route.starts_with("/api/v1/admin/engineering")
                        && !route.contains("specification-versions"),
                    "{route} in {} registers an Engineering route outside its module",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn costing_domain_is_pure_and_its_adapter_uses_owner_context_ports() {
    let domain = include_str!("../../src/costing.rs");
    for forbidden in ["sqlx", "axum", "presentation", "reqwest", "async fn"] {
        assert!(
            !domain.contains(forbidden),
            "costing domain must not depend on {forbidden}"
        );
    }

    let adapter = include_str!("../../src/costing/infrastructure.rs");
    for required in [
        "record_audit_event_on_connection",
        "variant_cost_profile_on_connection",
        "product_variants_on_connection",
        "current_specification_on_connection",
        "material_average_costs_on_connection",
        "material_base_units_on_connection",
        "labor_rates_effective_on_connection",
        "machine_rates_effective_on_connection",
        "current_price_on_connection",
    ] {
        assert!(
            adapter.contains(required),
            "costing adapter must use the owner context port {required}"
        );
    }
    for forbidden in [
        "catalog_variants",
        "catalog_products",
        "engineering_specification",
        "inventory_material_stock_balances",
        "FROM materials",
        "JOIN materials",
        "resources_labor_rates",
        "resources_machine_rates",
        "pricing_product_prices",
        "audit_events",
    ] {
        assert!(
            !adapter.contains(forbidden),
            "costing adapter must not touch {forbidden}"
        );
    }
}

#[test]
fn costing_production_code_never_panics() {
    for (name, source) in [
        ("src/costing.rs", include_str!("../../src/costing.rs")),
        (
            "src/costing/application.rs",
            include_str!("../../src/costing/application.rs"),
        ),
        (
            "src/costing/infrastructure.rs",
            include_str!("../../src/costing/infrastructure.rs"),
        ),
        (
            "src/presentation/costing.rs",
            include_str!("../../src/presentation/costing.rs"),
        ),
    ] {
        for forbidden in ["todo!", "unimplemented!", "panic!", ".unwrap()", ".expect("] {
            assert!(
                !source.contains(forbidden),
                "{name} must not contain {forbidden}"
            );
        }
    }
}

#[test]
fn costing_routes_exist_only_under_the_admin_costing_api() {
    let presentation = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/presentation");
    let mut costing_routes = 0;
    let entries = std::fs::read_dir(&presentation)
        .unwrap_or_else(|error| panic!("presentation sources must be readable: {error}"));
    for entry in entries {
        let path = entry
            .unwrap_or_else(|error| panic!("presentation entry must be readable: {error}"))
            .path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("rs") {
            continue;
        }
        let is_costing_module =
            path.file_name().and_then(|name| name.to_str()) == Some("costing.rs");
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("{} must be readable: {error}", path.display()));
        for route in source.split('"').filter(|text| text.starts_with("/api/")) {
            if is_costing_module {
                assert!(
                    route.starts_with("/api/v1/admin/costing/"),
                    "{route} exposes Costing outside the admin costing API"
                );
                costing_routes += 1;
            } else {
                assert!(
                    !route.contains("costing")
                        && !route.contains("standard-costs")
                        && !route.contains("overhead-rates")
                        && !route.ends_with("/cost")
                        && !route.ends_with("/cost-summary"),
                    "{route} in {} registers a Costing route outside its module",
                    path.display()
                );
            }
        }
    }
    // Ciclo 22: custo real, variação e dois relatórios de custo.
    assert_eq!(costing_routes, 7 + 4);
}

#[test]
fn production_domain_is_pure_and_its_adapter_uses_owner_context_ports() {
    for (name, domain) in [
        ("src/production.rs", include_str!("../../src/production.rs")),
        (
            "src/inventory/reservation.rs",
            include_str!("../../src/inventory/reservation.rs"),
        ),
    ] {
        for forbidden in ["sqlx", "axum", "presentation", "reqwest", "async fn"] {
            assert!(
                !domain.contains(forbidden),
                "{name} must not depend on {forbidden}"
            );
        }
    }
    let application = include_str!("../../src/production/application.rs");
    for forbidden in ["sqlx", "axum", "presentation"] {
        assert!(
            !application.contains(forbidden),
            "production application must not depend on {forbidden}"
        );
    }

    let adapter = include_str!("../../src/production/infrastructure.rs");
    for required in [
        "record_audit_event_on_connection",
        "variant_status_on_connection",
        "current_specification_on_connection",
        "material_base_units_on_connection",
        "lock_material_active_on_connection",
        "work_center_status_on_connection",
        "machine_profile_on_connection",
        "current_standard_cost_id_on_connection",
        "reserve_materials_on_connection",
        "release_reservations_on_connection",
        "material_availability_on_connection",
        "reservations_by_origin_on_connection",
    ] {
        assert!(
            adapter.contains(required),
            "production adapter must use the owner context port {required}"
        );
    }
    for forbidden in [
        "catalog_",
        "engineering_",
        "FROM materials",
        "JOIN materials",
        "resources_",
        "costing_",
        "inventory_",
        "audit_events",
    ] {
        assert!(
            !adapter.contains(forbidden),
            "production adapter must not touch {forbidden}"
        );
    }
}

/// Ciclo 21 (T039): os submódulos de execução e apontamentos seguem as mesmas fronteiras do
/// adapter da Production: só tabelas `production_*`, e os demais contextos pelas portas donas.
#[test]
fn production_execution_adapters_use_owner_context_ports_only() {
    let execution = include_str!("../../src/production/infrastructure/execution.rs");
    let entries = include_str!("../../src/production/infrastructure/entries.rs");
    for (name, adapter) in [
        ("src/production/infrastructure/execution.rs", execution),
        ("src/production/infrastructure/entries.rs", entries),
    ] {
        for forbidden in [
            "catalog_",
            "engineering_",
            "FROM materials",
            "JOIN materials",
            "materials_",
            "resources_",
            "costing_",
            "inventory_",
            "audit_events",
            "use axum",
            "todo!",
            "unimplemented!",
            "panic!",
            ".unwrap()",
            ".expect(",
        ] {
            assert!(
                !adapter.contains(forbidden),
                "{name} must not contain {forbidden}"
            );
        }
    }
    assert!(execution.contains("record_audit_event_on_connection"));
    for required in [
        "consume_for_origin_on_connection",
        "record_production_loss_on_connection",
        "return_to_origin_on_connection",
        "material_unit_profile_on_connection",
        "material_base_units_on_connection",
        "employee_profile_on_connection",
        "machine_profile_on_connection",
        "work_center_status_on_connection",
        "labor_rates_effective_on_connection",
        "machine_rates_effective_on_connection",
        "record_audit_event_on_connection",
    ] {
        assert!(
            entries.contains(required),
            "production entries adapter must use the owner context port {required}"
        );
    }
}

#[test]
fn material_reservations_are_written_only_by_inventory() {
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
                if source.contains("inventory_material_reservations") {
                    found.push(path.display().to_string());
                }
            }
        }
    }
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    visit(&source, &mut found);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].ends_with("src/inventory/reservation_infrastructure.rs"),
        "{found:?}"
    );
}

#[test]
fn production_code_never_panics() {
    for (name, source) in [
        ("src/production.rs", include_str!("../../src/production.rs")),
        (
            "src/production/application.rs",
            include_str!("../../src/production/application.rs"),
        ),
        (
            "src/production/infrastructure.rs",
            include_str!("../../src/production/infrastructure.rs"),
        ),
        (
            "src/presentation/production.rs",
            include_str!("../../src/presentation/production.rs"),
        ),
        (
            "src/inventory/reservation.rs",
            include_str!("../../src/inventory/reservation.rs"),
        ),
        (
            "src/inventory/reservation_infrastructure.rs",
            include_str!("../../src/inventory/reservation_infrastructure.rs"),
        ),
    ] {
        for forbidden in ["todo!", "unimplemented!", "panic!", ".unwrap()", ".expect("] {
            assert!(
                !source.contains(forbidden),
                "{name} must not contain {forbidden}"
            );
        }
    }
}

#[test]
fn production_routes_exist_only_under_the_admin_production_api() {
    let presentation = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/presentation");
    let mut production_routes = 0;
    let entries = std::fs::read_dir(&presentation)
        .unwrap_or_else(|error| panic!("presentation sources must be readable: {error}"));
    for entry in entries {
        let path = entry
            .unwrap_or_else(|error| panic!("presentation entry must be readable: {error}"))
            .path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("rs") {
            continue;
        }
        let is_production_module =
            path.file_name().and_then(|name| name.to_str()) == Some("production.rs");
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("{} must be readable: {error}", path.display()));
        for route in source.split('"').filter(|text| text.starts_with("/api/")) {
            if is_production_module {
                assert!(
                    route.starts_with("/api/v1/admin/production/"),
                    "{route} exposes Production outside the admin production API"
                );
                production_routes += 1;
            } else {
                // O custo real, a variação e os relatórios de custo das ordens pertencem ao
                // Costing (ADR-017, Ciclo 22) e ficam sob `/api/v1/admin/costing/`.
                assert!(
                    !route.contains("production") || route.starts_with("/api/v1/admin/costing/"),
                    "{route} in {} registers a Production route outside its module",
                    path.display()
                );
            }
        }
    }
    // Ciclo 20: 7 caminhos. Ciclo 21: start/pause/resume da ordem (3), transições de operação (4),
    // cinco coleções de apontamentos (5), seus estornos (5) e material-usage (1). Ciclo 22:
    // entregas (1), estorno de entrega (1), conclusão (1), encerramento (1) e relatório (1).
    assert_eq!(production_routes, 7 + 18 + 5);
}

#[test]
fn actual_cost_domain_is_pure_and_never_panics() {
    let domain = include_str!("../../src/costing/actual.rs");
    for forbidden in [
        "sqlx",
        "axum",
        "presentation",
        "reqwest",
        "async fn",
        "todo!",
        "unimplemented!",
        "panic!",
        ".unwrap()",
        ".expect(",
    ] {
        assert!(
            !domain.contains(forbidden),
            "actual cost domain must not contain {forbidden}"
        );
    }
}

#[test]
fn costing_never_reads_production_tables_and_completion_never_touches_costing_or_inventory() {
    for (name, source) in [
        ("src/costing.rs", include_str!("../../src/costing.rs")),
        (
            "src/costing/actual.rs",
            include_str!("../../src/costing/actual.rs"),
        ),
        (
            "src/costing/application.rs",
            include_str!("../../src/costing/application.rs"),
        ),
        (
            "src/costing/infrastructure.rs",
            include_str!("../../src/costing/infrastructure.rs"),
        ),
        (
            "src/costing/infrastructure/actual.rs",
            include_str!("../../src/costing/infrastructure/actual.rs"),
        ),
    ] {
        assert!(
            !source.contains("production_"),
            "{name} must not cite production tables"
        );
    }
    let actual_adapter = include_str!("../../src/costing/infrastructure/actual.rs");
    for required in [
        "order_cost_facts_on_connection",
        "material_movement_values_on_connection",
    ] {
        assert!(
            actual_adapter.contains(required),
            "actual cost adapter must use the owner context port {required}"
        );
    }
    assert!(!actual_adapter.contains("inventory_material_stock_movements"));

    let completion = include_str!("../../src/production/infrastructure/completion.rs");
    for forbidden in [
        "catalog_",
        "engineering_",
        "costing_",
        "inventory_",
        "resources_",
        "audit_events",
        "use axum",
        "todo!",
        "unimplemented!",
        "panic!",
        ".unwrap()",
        ".expect(",
    ] {
        assert!(
            !completion.contains(forbidden),
            "src/production/infrastructure/completion.rs must not contain {forbidden}"
        );
    }
    for required in [
        "record_production_output_on_connection",
        "reverse_production_output_on_connection",
        "release_reservations_on_connection",
        "freeze_actual_cost_on_connection",
        "standard_cost_unit_total_on_connection",
        "record_audit_event_on_connection",
    ] {
        assert!(
            completion.contains(required),
            "completion adapter must use the owner context port {required}"
        );
    }
}

#[test]
fn completion_and_actual_cost_code_never_panics() {
    for (name, source) in [
        (
            "src/costing/infrastructure/actual.rs",
            include_str!("../../src/costing/infrastructure/actual.rs"),
        ),
        (
            "src/presentation/costing/production_costs.rs",
            include_str!("../../src/presentation/costing/production_costs.rs"),
        ),
        (
            "src/inventory/infrastructure.rs",
            include_str!("../../src/inventory/infrastructure.rs"),
        ),
    ] {
        for forbidden in ["todo!", "unimplemented!", "panic!", ".unwrap()", ".expect("] {
            assert!(
                !source.contains(forbidden),
                "{name} must not contain {forbidden}"
            );
        }
    }
}

/// Ciclo 25 (ADR-025): as listas de custo, produção e estoque valorizado identificam as linhas
/// com os rótulos atuais lidos em lote pelas portas donas (uma consulta por página, nunca por
/// linha) e sem SQL das tabelas do Catalog ou de Materials no contexto consumidor.
#[test]
fn report_rows_are_labeled_through_batched_owner_context_ports() {
    let catalog = include_str!("../../src/catalog/infrastructure.rs");
    let materials = include_str!("../../src/materials/infrastructure.rs");
    assert!(catalog.contains("pub(crate) async fn variant_references_on_connection"));
    assert!(catalog.contains("= ANY($2)"));
    assert!(materials.contains("pub(crate) async fn material_references_on_connection"));

    for (name, adapter, ports) in [
        (
            "src/inventory/valuation_infrastructure.rs",
            include_str!("../../src/inventory/valuation_infrastructure.rs"),
            &[
                "variant_references_on_connection",
                "material_references_on_connection",
            ][..],
        ),
        (
            "src/costing/infrastructure/actual.rs",
            include_str!("../../src/costing/infrastructure/actual.rs"),
            &["variant_references_on_connection"][..],
        ),
        (
            "src/production/infrastructure/completion.rs",
            include_str!("../../src/production/infrastructure/completion.rs"),
            &["variant_references_on_connection"][..],
        ),
    ] {
        for port in ports {
            assert!(
                adapter.contains(port),
                "{name} must use the batched port {port}"
            );
        }
        for forbidden in [
            "catalog_variants",
            "catalog_products",
            "FROM materials",
            "JOIN materials",
        ] {
            assert!(
                !adapter.contains(forbidden),
                "{name} must not touch {forbidden}"
            );
        }
    }
}
