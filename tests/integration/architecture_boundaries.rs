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

/// ADR-028: `content` e `storefront` falam com Catalog, Identity e auditoria só por adapters
/// explícitos, o domínio não conhece HTTP nem banco e os dois domínios não se importam.
#[test]
fn content_and_storefront_respect_context_boundaries() {
    let content_domain = include_str!("../../src/content.rs");
    let content_application = include_str!("../../src/content/application.rs");
    let content_infrastructure = include_str!("../../src/content/infrastructure.rs");
    let storefront_domain = include_str!("../../src/storefront.rs");
    let storefront_application = include_str!("../../src/storefront/application.rs");
    let storefront_infrastructure = include_str!("../../src/storefront/infrastructure.rs");
    let content_public = include_str!("../../src/content/application/public.rs");
    let storefront_public = include_str!("../../src/storefront/application/public.rs");

    for source in [
        content_domain,
        content_application,
        content_infrastructure,
        storefront_domain,
        storefront_application,
        storefront_infrastructure,
        content_public,
        storefront_public,
    ] {
        for forbidden in [
            "catalog_products",
            "FROM tenants",
            "JOIN tenants",
            "audit_events",
        ] {
            assert!(!source.contains(forbidden), "must not use {forbidden}");
        }
    }
    for domain in [content_domain, storefront_domain] {
        assert!(!domain.contains("axum"));
    }
    for source in [
        content_domain,
        content_application,
        storefront_domain,
        storefront_application,
        content_public,
        storefront_public,
    ] {
        assert!(!source.contains("sqlx"));
    }
    assert!(!content_domain.contains("crate::storefront"));
    assert!(!storefront_domain.contains("crate::content"));

    assert!(content_infrastructure.contains("record_audit_event_on_connection"));
    assert!(storefront_infrastructure.contains("record_audit_event_on_connection"));
    assert!(storefront_infrastructure.contains("product_exists_on_connection"));
    assert!(storefront_infrastructure.contains("tenant_slug_on_connection"));
    assert!(storefront_infrastructure.contains("tenant_id_by_slug_on_connection"));
}

/// ADR-029: Storefront chega a banners e produtos só pelos adapters do Content e do Catalog, o
/// Content não lê tabelas dos outros contextos, `media` não conhece consumidores e a apresentação
/// pública não fala com o banco.
#[test]
fn public_storefront_reads_go_through_context_adapters() {
    let storefront = [
        include_str!("../../src/storefront.rs"),
        include_str!("../../src/storefront/application.rs"),
        include_str!("../../src/storefront/application/public.rs"),
        include_str!("../../src/storefront/infrastructure.rs"),
    ];
    for source in storefront {
        for table in ["content_banner", "content_images", "catalog_products"] {
            assert!(!source.contains(table), "storefront must not use {table}");
        }
    }
    let infrastructure = include_str!("../../src/storefront/infrastructure.rs");
    assert!(infrastructure.contains("published_banners_on_connection"));
    assert!(infrastructure.contains("public_product_candidates_on_connection"));

    for source in [
        include_str!("../../src/content.rs"),
        include_str!("../../src/content/application.rs"),
        include_str!("../../src/content/application/public.rs"),
        include_str!("../../src/content/infrastructure.rs"),
    ] {
        for sql in [
            "FROM storefront_",
            "JOIN storefront_",
            "FROM catalog_",
            "JOIN catalog_",
        ] {
            assert!(!source.contains(sql), "content must not use {sql}");
        }
    }

    let presentation = include_str!("../../src/presentation/public_storefront.rs");
    assert!(!presentation.contains("sqlx"));
    assert!(!presentation.contains("authenticated_session"));

    for source in [
        include_str!("../../src/media.rs"),
        include_str!("../../src/media/infrastructure.rs"),
    ] {
        for context in ["crate::content", "crate::storefront", "crate::catalog"] {
            assert!(
                !source.contains(context),
                "media must not depend on {context}"
            );
        }
    }
}

/// ADR-030: o Storefront é dono da publicação e lê Catalog e Inventory só por adapters e portas;
/// o Catalog não conhece publicação.
#[test]
fn public_catalog_keeps_publication_and_context_ownership() {
    fn sources(relative: &str) -> Vec<(String, String)> {
        fn visit(path: &std::path::Path, found: &mut Vec<(String, String)>) {
            if path.is_dir() {
                for entry in std::fs::read_dir(path)
                    .unwrap_or_else(|error| panic!("sources must be readable: {error}"))
                {
                    let entry = entry.unwrap_or_else(|error| panic!("source entry: {error}"));
                    visit(&entry.path(), found);
                }
            } else {
                let source = std::fs::read_to_string(path)
                    .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
                found.push((path.display().to_string(), source));
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let module = root.join(format!("{relative}.rs"));
        visit(&module, &mut found);
        visit(&root.join(relative), &mut found);
        found
    }
    for (path, source) in sources("storefront") {
        for sql in [
            "FROM catalog_",
            "JOIN catalog_",
            "INTO catalog_",
            "UPDATE catalog_",
            "FROM inventory_",
            "JOIN inventory_",
        ] {
            assert!(!source.contains(sql), "{path} must not use {sql}");
        }
    }
    for (path, source) in sources("catalog") {
        assert!(
            !source.contains("storefront_product_publications"),
            "{path} must not know publications"
        );
    }
    let domain = include_str!("../../src/storefront.rs");
    assert!(!domain.contains("sqlx") && !domain.contains("axum"));
    let infrastructure = include_str!("../../src/storefront/infrastructure.rs");
    for adapter in [
        "public_product_candidates_on_connection",
        "public_product_detail_on_connection",
        "public_categories_on_connection",
    ] {
        assert!(infrastructure.contains(adapter), "{adapter}");
    }
    assert!(
        include_str!("../../src/inventory/infrastructure.rs")
            .contains("VariantAvailabilityReader for PgInventoryRepository")
    );
    let presentation = include_str!("../../src/presentation/public_storefront/catalog.rs");
    assert!(!presentation.contains("sqlx"));
    assert!(!presentation.contains("authenticated_session"));
}

/// ADR-031: a identidade do consumidor não conhece a identidade administrativa nem lê tabelas
/// de outros contextos.
#[test]
fn consumer_identity_is_isolated_from_admin_identity_and_private_tables() {
    fn rust_sources(path: &std::path::Path, found: &mut Vec<(String, String)>) {
        if path.is_dir() {
            let entries = std::fs::read_dir(path)
                .unwrap_or_else(|error| panic!("sources must be readable: {error}"));
            for entry in entries {
                let entry = entry.unwrap_or_else(|error| panic!("{error}"));
                rust_sources(&entry.path(), found);
            }
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = std::fs::read_to_string(path)
                .unwrap_or_else(|error| panic!("{} must be readable: {error}", path.display()));
            found.push((path.display().to_string(), source));
        }
    }
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut consumers = Vec::new();
    rust_sources(&source.join("consumers.rs"), &mut consumers);
    rust_sources(&source.join("consumers"), &mut consumers);
    assert!(consumers.len() >= 3, "consumer sources must exist");
    for (path, contents) in &consumers {
        for forbidden in [
            "identity::application",
            "identity::team",
            "identity::infrastructure",
            "Permission",
            "Role",
        ] {
            assert!(
                !contents.contains(forbidden),
                "{path} must not use {forbidden}"
            );
        }
        for table in [
            "users",
            "memberships",
            "auth_sessions",
            "auth_refresh_tokens",
            "customers",
            "customers_contacts",
            "customers_addresses",
        ] {
            for keyword in ["FROM", "JOIN", "INTO", "UPDATE"] {
                let statement = format!("{keyword} {table}");
                let uses = contents.match_indices(&statement).any(|(index, _)| {
                    !contents[index + statement.len()..]
                        .starts_with(|next: char| next.is_alphanumeric() || next == '_')
                });
                assert!(!uses, "{path} must not access {table}");
            }
        }
    }
    let domain = include_str!("../../src/consumers.rs");
    assert!(!domain.contains("sqlx"));
    assert!(!domain.contains("axum"));

    let mut identity = Vec::new();
    rust_sources(&source.join("identity.rs"), &mut identity);
    rust_sources(&source.join("identity"), &mut identity);
    for (path, contents) in identity {
        assert!(
            !contents.contains("consumers"),
            "{path} must not depend on consumers"
        );
    }
}

/// ADR-032: Sales lê Catalog, Storefront, Inventory, Promotions e Consumers só por portas;
/// Promotions não conhece o carrinho como tabela e o domínio de Sales não conhece HTTP nem banco.
#[test]
fn sales_reaches_other_contexts_only_through_ports() {
    fn sources(context: &str) -> Vec<(String, String)> {
        fn visit(path: &std::path::Path, found: &mut Vec<(String, String)>) {
            if path.is_dir() {
                for entry in std::fs::read_dir(path)
                    .unwrap_or_else(|error| panic!("sources must be readable: {error}"))
                {
                    let entry = entry.unwrap_or_else(|error| panic!("source entry: {error}"));
                    visit(&entry.path(), found);
                }
            } else {
                let source = std::fs::read_to_string(path)
                    .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
                found.push((path.display().to_string(), source));
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        visit(&root.join(format!("{context}.rs")), &mut found);
        visit(&root.join(context), &mut found);
        found
    }
    let sales = sources("sales");
    assert!(sales.len() >= 3, "sales sources must exist");
    for (path, source) in &sales {
        for prefix in [
            "catalog_",
            "storefront_",
            "inventory_",
            "promotions_",
            "consumer_accounts",
            "consumer_sessions",
            "customers",
        ] {
            for keyword in ["FROM", "JOIN", "INTO", "UPDATE"] {
                let statement = format!("{keyword} {prefix}");
                assert!(!source.contains(&statement), "{path} must not use {prefix}");
            }
        }
        for forbidden in [
            "catalog::infrastructure",
            "storefront::infrastructure::Pg",
            "inventory::infrastructure",
            "promotions::infrastructure",
            "consumers::infrastructure",
            "identity::application",
            "identity::infrastructure",
        ] {
            assert!(
                !source.contains(forbidden),
                "{path} must not use {forbidden}"
            );
        }
    }
    for (path, source) in sources("promotions") {
        assert!(
            !source.contains("sales_"),
            "{path} must not know cart tables"
        );
    }
    let domain = include_str!("../../src/sales.rs");
    assert!(!domain.contains("sqlx") && !domain.contains("axum"));
}

/// Ciclo 6 (ADR-033): Shipping só alcança os outros contextos por portas, cotações nunca são
/// reescritas e Sales não conhece Shipping.
#[test]
fn shipping_reaches_other_contexts_only_through_ports_and_never_rewrites_quotes() {
    fn visit(path: &std::path::Path, found: &mut Vec<(String, String)>) {
        if path.is_dir() {
            for entry in std::fs::read_dir(path)
                .unwrap_or_else(|error| panic!("sources must be readable: {error}"))
            {
                let entry = entry.unwrap_or_else(|error| panic!("source entry: {error}"));
                visit(&entry.path(), found);
            }
        } else {
            let source = std::fs::read_to_string(path)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            found.push((path.display().to_string(), source));
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let sources = |context: &str| {
        let mut found = Vec::new();
        visit(&root.join(format!("{context}.rs")), &mut found);
        visit(&root.join(context), &mut found);
        found
    };
    let shipping = sources("shipping");
    assert!(shipping.len() >= 3, "shipping sources must exist");
    for (path, source) in &shipping {
        for prefix in [
            "sales_",
            "catalog_",
            "storefront_",
            "inventory_",
            "promotions_",
            "consumer_",
            "customers",
        ] {
            for keyword in ["FROM", "JOIN", "INTO", "UPDATE"] {
                let statement = format!("{keyword} {prefix}");
                assert!(!source.contains(&statement), "{path} must not use {prefix}");
            }
        }
        for forbidden in [
            "catalog::infrastructure",
            "inventory::infrastructure",
            "promotions::infrastructure",
            "consumers::infrastructure",
            "sales::infrastructure",
            "storefront::infrastructure::Pg",
            "identity::infrastructure::Pg",
        ] {
            assert!(
                !source.contains(forbidden),
                "{path} must not use {forbidden}"
            );
        }
    }
    for (path, source) in shipping.iter().chain(&sources("sales")) {
        assert!(
            !source.contains("UPDATE shipping_quote"),
            "{path} must not rewrite quotes"
        );
    }
    for (path, source) in sources("sales") {
        assert!(
            !source.contains("shipping_"),
            "{path} must not know shipping"
        );
    }
    let domain = include_str!("../../src/shipping.rs");
    assert!(!domain.contains("sqlx") && !domain.contains("axum"));
}

/// ADR-034: a Unit of Work do pedido só compõe operações dos contextos donos, sem consulta
/// própria nem rede, e o checkout não conhece provedor de pagamento.
#[test]
fn the_order_unit_of_work_has_no_sql_of_its_own_and_no_network() {
    let composition = include_str!("../../src/order_transactions.rs");
    for forbidden in [
        "FROM ",
        "JOIN ",
        "INSERT",
        "UPDATE ",
        "DELETE",
        "sqlx::query",
        "media::",
        "storage::",
        "ShippingQuoteService",
        "reqwest",
        "aws_sdk",
        "lettre",
    ] {
        assert!(
            !composition.contains(forbidden),
            "order_transactions must not contain {forbidden}"
        );
    }
    let domain = include_str!("../../src/sales/order.rs");
    assert!(!domain.contains("sqlx") && !domain.contains("axum"));
    fn visit(path: &std::path::Path, found: &mut Vec<(String, String)>) {
        if path.is_dir() {
            for entry in std::fs::read_dir(path)
                .unwrap_or_else(|error| panic!("sources must be readable: {error}"))
            {
                let entry =
                    entry.unwrap_or_else(|error| panic!("source entry must be readable: {error}"));
                visit(&entry.path(), found);
            }
        } else if path.extension().and_then(|extension| extension.to_str()) == Some("rs") {
            let source = std::fs::read_to_string(path)
                .unwrap_or_else(|error| panic!("{} must be readable: {error}", path.display()));
            found.push((path.display().to_string(), source));
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    visit(&root, &mut sources);
    for (path, source) in &sources {
        let source = source.to_ascii_lowercase();
        for forbidden in ["mercadopago", "mercado_pago", "/payments"] {
            assert!(
                !source.contains(forbidden),
                "{path} must not call a payment gateway"
            );
        }
        if path.contains("/sales/") || path.ends_with("/sales.rs") {
            for forbidden in [
                "customers::infrastructure",
                "inventory::infrastructure",
                "promotions::infrastructure",
                "from inventory_",
                "from promotions_",
                "from customers",
                "update inventory_",
                "update promotions_",
            ] {
                assert!(
                    !source.contains(forbidden),
                    "{path} must not use {forbidden}"
                );
            }
        }
    }
}

/// ADR-035: os domínios novos não conhecem HTTP nem banco, o Sales chega à identidade só pela
/// porta e o histórico de rastreio nunca é reescrito. Lidos em execução.
#[test]
fn order_operations_keep_pure_domains_a_staff_port_and_append_only_tracking() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let read = |relative: &str| {
        std::fs::read_to_string(root.join(relative))
            .unwrap_or_else(|error| panic!("{relative} must be readable: {error}"))
    };
    for domain in ["shipping/shipment.rs", "sales/metrics.rs", "sales/order.rs"] {
        let source = read(domain);
        assert!(
            !source.contains("sqlx") && !source.contains("axum"),
            "{domain}"
        );
    }
    let admin = read("sales/admin.rs");
    assert!(admin.contains("trait StaffAccess"));
    for forbidden in ["identity::application", "IdentityService", "Permission::"] {
        let found = admin.match_indices(forbidden).any(|(index, _)| {
            !admin[..index].ends_with(|previous: char| previous.is_alphanumeric())
        });
        assert!(!found, "sales/admin.rs must not use {forbidden}");
    }
    fn visit(path: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        if path.is_dir() {
            for entry in std::fs::read_dir(path)
                .unwrap_or_else(|error| panic!("sources must be readable: {error}"))
            {
                let entry = entry.unwrap_or_else(|error| panic!("source entry: {error}"));
                visit(&entry.path(), found);
            }
        } else {
            found.push(path.to_path_buf());
        }
    }
    let mut sources = Vec::new();
    visit(&root, &mut sources);
    for path in sources {
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        assert!(
            !source.contains("UPDATE shipping_tracking_events"),
            "{} rewrites the history",
            path.display()
        );
    }
}

/// ADR-039: o provedor de frete só é conhecido pelo adapter, pela configuração e pela borda HTTP;
/// domínio e casos de uso usam a porta, e só o adapter abre conexão de rede.
#[test]
fn the_shipping_carrier_provider_stays_in_its_adapter() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let read = |relative: &str| {
        std::fs::read_to_string(root.join(relative))
            .unwrap_or_else(|error| panic!("{relative} must be readable: {error}"))
    };
    for inner in [
        "shipping.rs",
        "shipping/application.rs",
        "shipping/carrier.rs",
        "shipping/carrier_service.rs",
        "sales.rs",
        "sales/application.rs",
        "sales/checkout.rs",
    ] {
        let source = read(inner).to_ascii_lowercase();
        for forbidden in ["superfrete", "reqwest", "sqlx", "axum"] {
            assert!(
                !source.contains(forbidden),
                "{inner} must not know {forbidden}"
            );
        }
    }
    assert!(read("shipping/infrastructure/superfrete.rs").contains("reqwest"));
}
