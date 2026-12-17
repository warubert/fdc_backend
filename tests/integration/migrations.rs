use fdc_backend::bootstrap::{connect_database, run_migrations};
use fdc_backend::{
    catalog::{
        Category, CategoryId, Product, ProductId, ProductVariant, VariantId,
        application::{CatalogRepository, CatalogRepositoryError},
        infrastructure::PgCatalogRepository,
    },
    identity::{
        TenantId, infrastructure::PgIdentityRepository, recovery::PasswordRecoveryRepository,
    },
    pricing::{
        Currency, ProductPrice, application::PricingRepository, infrastructure::PgPricingRepository,
    },
};
use sqlx::{
    AssertSqlSafe, PgPool, Postgres, Transaction,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{
    env,
    error::Error,
    str::FromStr,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[tokio::test]
async fn applies_embedded_migrations_to_postgres() {
    let _ = dotenvy::dotenv();
    let database_url = env::var("TEST_DATABASE_URL")
        .or_else(|_| env::var("DATABASE_URL"))
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL or DATABASE_URL must be set"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));

    run_migrations(&database)
        .await
        .unwrap_or_else(|_| panic!("embedded migrations must apply"));
    let applied_migrations: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations WHERE success = TRUE")
            .fetch_one(&database)
            .await
            .unwrap_or_else(|_| panic!("migration history must be queryable"));

    assert!(applied_migrations > 0);

    let identity_tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name FROM information_schema.tables \
         WHERE table_schema = current_schema() \
         AND table_name IN ('users', 'tenants', 'memberships', 'auth_sessions', 'password_reset_tokens')",
    )
    .fetch_all(&database)
    .await
    .unwrap_or_else(|_| panic!("identity schema must be queryable"));
    for table in [
        "users",
        "tenants",
        "memberships",
        "auth_sessions",
        "password_reset_tokens",
    ] {
        assert!(identity_tables.iter().any(|actual| actual == table));
    }

    let membership_primary_key_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'memberships_pkey')",
    )
    .fetch_one(&database)
    .await
    .unwrap_or_else(|_| panic!("membership constraint must be queryable"));
    assert!(membership_primary_key_exists);

    let owner_marker_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.columns \
         WHERE table_schema = current_schema() AND table_name = 'memberships' \
         AND column_name = 'is_owner' AND is_nullable = 'NO')",
    )
    .fetch_one(&database)
    .await
    .unwrap_or_else(|_| panic!("membership owner marker must be queryable"));
    assert!(owner_marker_exists);

    let membership_foreign_key_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pg_constraint WHERE conrelid = 'memberships'::regclass AND contype = 'f'",
    )
    .fetch_one(&database)
    .await
    .unwrap_or_else(|_| panic!("membership foreign keys must be queryable"));
    assert_eq!(membership_foreign_key_count, 2);

    let session_foreign_key_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pg_constraint WHERE conrelid = 'auth_sessions'::regclass AND contype = 'f'",
    )
    .fetch_one(&database)
    .await
    .unwrap_or_else(|_| panic!("session foreign keys must be queryable"));
    assert_eq!(session_foreign_key_count, 2);

    let email_unique_index_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_indexes WHERE schemaname = current_schema() AND indexname = 'users_email_lower_unique')",
    )
    .fetch_one(&database)
    .await
    .unwrap_or_else(|_| panic!("email index must be queryable"));
    assert!(email_unique_index_exists);

    let inventory_tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name FROM information_schema.tables \
         WHERE table_schema = current_schema() \
         AND table_name IN ( \
             'inventory_locations', 'inventory_stock_balances', 'inventory_stock_movements', \
             'inventory_material_stock_balances', 'inventory_material_stock_movements', \
             'materials_units', 'materials_categories', 'materials', \
             'materials_unit_conversions' \
         )",
    )
    .fetch_all(&database)
    .await
    .unwrap_or_else(|_| panic!("inventory schema must be queryable"));
    for table in [
        "inventory_locations",
        "inventory_stock_balances",
        "inventory_stock_movements",
        "inventory_material_stock_balances",
        "inventory_material_stock_movements",
        "materials_units",
        "materials_categories",
        "materials",
        "materials_unit_conversions",
    ] {
        assert!(inventory_tables.iter().any(|actual| actual == table));
    }
    let procurement_tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name FROM information_schema.tables \
         WHERE table_schema = current_schema() AND table_name IN ( \
             'procurement_suppliers', 'procurement_purchase_orders', \
             'procurement_purchase_order_items', 'procurement_receipts', \
             'procurement_receipt_items' \
         )",
    )
    .fetch_all(&database)
    .await
    .unwrap_or_else(|_| panic!("procurement schema must be queryable"));
    for table in [
        "procurement_suppliers",
        "procurement_purchase_orders",
        "procurement_purchase_order_items",
        "procurement_receipts",
        "procurement_receipt_items",
    ] {
        assert!(procurement_tables.iter().any(|actual| actual == table));
    }
    let customer_tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name FROM information_schema.tables \
         WHERE table_schema = current_schema() AND table_name IN ( \
             'customers', 'customers_contacts', 'customers_addresses' \
         )",
    )
    .fetch_all(&database)
    .await
    .unwrap_or_else(|_| panic!("customer schema must be queryable"));
    for table in ["customers", "customers_contacts", "customers_addresses"] {
        assert!(customer_tables.iter().any(|actual| actual == table));
    }
    let order_item_foreign_key_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pg_constraint \
         WHERE conrelid = 'procurement_purchase_order_items'::regclass AND contype = 'f'",
    )
    .fetch_one(&database)
    .await
    .unwrap_or_else(|_| panic!("purchase order item foreign keys must be queryable"));
    assert_eq!(order_item_foreign_key_count, 4);
    let receipt_item_foreign_key_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pg_constraint \
         WHERE conrelid = 'procurement_receipt_items'::regclass AND contype = 'f'",
    )
    .fetch_one(&database)
    .await
    .unwrap_or_else(|_| panic!("purchase receipt item foreign keys must be queryable"));
    assert_eq!(receipt_item_foreign_key_count, 4);
    // Migration 0024: cada tabela da cadeia de insumos, estoque de insumos e compras referencia
    // `tenants` com cascata, e as FKs internas não são mais `RESTRICT`.
    let cascading_tenant_tables: Vec<String> = sqlx::query_scalar(
        "SELECT conrelid::regclass::text FROM pg_constraint \
         WHERE contype = 'f' AND confrelid = 'tenants'::regclass AND confdeltype = 'c' \
         AND conrelid::regclass::text IN ('materials', 'materials_unit_conversions', \
         'inventory_material_stock_balances', 'inventory_material_stock_movements', \
         'inventory_material_stock_opening_valuations', 'inventory_material_stock_revaluations', \
         'inventory_material_low_stock_thresholds', 'procurement_purchase_orders', \
         'procurement_purchase_order_items', 'procurement_receipts', 'procurement_receipt_items')",
    )
    .fetch_all(&database)
    .await
    .unwrap_or_else(|_| panic!("tenant foreign keys must be queryable"));
    assert_eq!(cascading_tenant_tables.len(), 11);
    let restrict_in_materials_chain: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pg_constraint \
         WHERE contype = 'f' AND confdeltype = 'r' AND confrelid <> 'users'::regclass \
         AND conrelid::regclass::text ~ '^(materials|inventory_material|procurement)'",
    )
    .fetch_one(&database)
    .await
    .unwrap_or_else(|_| panic!("restrict foreign keys must be queryable"));
    assert_eq!(restrict_in_materials_chain, 0);
    let built_in_unit_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM materials_units")
        .fetch_one(&database)
        .await
        .unwrap_or_else(|_| panic!("built-in material units must be queryable"));
    assert_eq!(built_in_unit_count, 7);

    let inventory_indexes: Vec<String> = sqlx::query_scalar(
        "SELECT indexname FROM pg_indexes WHERE schemaname = current_schema() \
         AND indexname LIKE 'inventory_stock_%'",
    )
    .fetch_all(&database)
    .await
    .unwrap_or_else(|_| panic!("inventory indexes must be queryable"));
    for index in [
        "inventory_stock_balances_tenant_variant_idx",
        "inventory_stock_movements_tenant_variant_sequence_unique",
        "inventory_stock_movements_tenant_location_variant_time_idx",
        "inventory_stock_movements_tenant_idempotency_unique",
    ] {
        assert!(inventory_indexes.iter().any(|actual| actual == index));
    }

    let inventory_location_trigger_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_trigger \
         WHERE tgname = 'tenants_create_default_inventory_location' AND NOT tgisinternal)",
    )
    .fetch_one(&database)
    .await
    .unwrap_or_else(|_| panic!("inventory location trigger must be queryable"));
    assert!(inventory_location_trigger_exists);

    let balance_foreign_key_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pg_constraint \
         WHERE conrelid = 'inventory_stock_balances'::regclass AND contype = 'f'",
    )
    .fetch_one(&database)
    .await
    .unwrap_or_else(|_| panic!("inventory balance foreign keys must be queryable"));
    assert_eq!(balance_foreign_key_count, 2);

    let movement_foreign_key_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pg_constraint \
         WHERE conrelid = 'inventory_stock_movements'::regclass AND contype = 'f'",
    )
    .fetch_one(&database)
    .await
    .unwrap_or_else(|_| panic!("inventory movement foreign keys must be queryable"));
    assert_eq!(movement_foreign_key_count, 3);
    database.close().await;
}

#[tokio::test]
async fn password_reset_consumes_token_once_and_revokes_sessions() {
    let _ = dotenvy::dotenv();
    let database_url = env::var("TEST_DATABASE_URL")
        .or_else(|_| env::var("DATABASE_URL"))
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL or DATABASE_URL must be set"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|_| panic!("embedded migrations must apply"));

    let user_id = Uuid::new_v4();
    let session_id = Uuid::new_v4();
    let email = format!("{user_id}@example.test");
    let expires_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_else(|error| panic!("system clock must be valid: {error}"))
        .as_secs() as i64
        + 3600;
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
        .bind(user_id)
        .bind(&email)
        .bind("old-password-hash")
        .execute(&database)
        .await
        .unwrap_or_else(|_| panic!("test user must be inserted"));
    sqlx::query(
        "INSERT INTO auth_sessions (id, user_id, expires_at) VALUES ($1, $2, to_timestamp($3))",
    )
    .bind(session_id)
    .bind(user_id)
    .bind(expires_at as f64)
    .execute(&database)
    .await
    .unwrap_or_else(|_| panic!("test session must be inserted"));

    let repository = PgIdentityRepository::new(database.clone());
    let token_hash = [73_u8; 32];
    let token_created = repository
        .create_reset_token(&email, &token_hash, expires_at)
        .await
        .unwrap_or_else(|_| panic!("reset token must be stored"));
    assert!(token_created);

    assert!(
        repository
            .complete_password_reset(&token_hash, "new-password-hash")
            .await
            .unwrap_or_else(|_| panic!("reset token must be consumed"))
    );
    assert!(
        !repository
            .complete_password_reset(&token_hash, "another-password-hash")
            .await
            .unwrap_or_else(|_| panic!("reused reset token check must succeed"))
    );

    let revoked: bool =
        sqlx::query_scalar("SELECT revoked_at IS NOT NULL FROM auth_sessions WHERE id = $1")
            .bind(session_id)
            .fetch_one(&database)
            .await
            .unwrap_or_else(|_| panic!("session state must be queryable"));
    let stored_password_hash: String =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_one(&database)
            .await
            .unwrap_or_else(|_| panic!("updated password hash must be queryable"));
    assert!(revoked);
    assert_eq!(stored_password_hash, "new-password-hash");

    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(&database)
        .await
        .unwrap_or_else(|_| panic!("test user cleanup must succeed"));
    database.close().await;
}

#[tokio::test]
async fn catalog_constraints_enforce_tenant_scope_and_uniqueness() {
    let _ = dotenvy::dotenv();
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let admin_database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    let schema = format!("catalog_test_{}", Uuid::new_v4().simple());
    let create_schema = format!("CREATE SCHEMA \"{schema}\"");
    sqlx::query(AssertSqlSafe(create_schema))
        .execute(&admin_database)
        .await
        .unwrap_or_else(|_| panic!("isolated catalog test schema must be created"));
    let options = PgConnectOptions::from_str(&database_url)
        .unwrap_or_else(|_| panic!("test database URL must be valid"))
        .options([("search_path", schema.as_str())]);
    let database = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap_or_else(|_| panic!("isolated catalog test connection must be available"));

    let checks = verify_catalog_constraints(&database).await;
    database.close().await;
    let drop_schema = format!("DROP SCHEMA \"{schema}\" CASCADE");
    sqlx::query(AssertSqlSafe(drop_schema))
        .execute(&admin_database)
        .await
        .unwrap_or_else(|_| panic!("isolated catalog test schema must be removed"));
    admin_database.close().await;

    let checks =
        checks.unwrap_or_else(|error| panic!("catalog constraints must be enforceable: {error}"));
    assert_eq!(checks.len(), 13);
    assert!(checks.into_iter().all(|rejected| rejected));
}

#[tokio::test]
async fn materials_constraints_enforce_tenant_scope_dimensions_and_precision() {
    let _ = dotenvy::dotenv();
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let admin_database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    let schema = format!("materials_test_{}", Uuid::new_v4().simple());
    let create_schema = format!("CREATE SCHEMA \"{schema}\"");
    sqlx::query(AssertSqlSafe(create_schema))
        .execute(&admin_database)
        .await
        .unwrap_or_else(|_| panic!("isolated materials test schema must be created"));
    let options = PgConnectOptions::from_str(&database_url)
        .unwrap_or_else(|_| panic!("test database URL must be valid"))
        .options([("search_path", schema.as_str())]);
    let database = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap_or_else(|_| panic!("isolated materials connection must be available"));

    let checks = verify_material_constraints(&database).await;
    database.close().await;
    let drop_schema = format!("DROP SCHEMA \"{schema}\" CASCADE");
    sqlx::query(AssertSqlSafe(drop_schema))
        .execute(&admin_database)
        .await
        .unwrap_or_else(|_| panic!("isolated materials test schema must be removed"));
    admin_database.close().await;

    let checks =
        checks.unwrap_or_else(|error| panic!("materials constraints must be enforceable: {error}"));
    assert_eq!(checks.len(), 7);
    assert!(checks.into_iter().all(|rejected| rejected));
}

#[tokio::test]
async fn procurement_constraints_enforce_tenant_scope_amounts_and_precision() {
    let _ = dotenvy::dotenv();
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let admin_database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    let schema = format!("procurement_test_{}", Uuid::new_v4().simple());
    let create_schema = format!("CREATE SCHEMA \"{schema}\"");
    sqlx::query(AssertSqlSafe(create_schema))
        .execute(&admin_database)
        .await
        .unwrap_or_else(|_| panic!("isolated procurement test schema must be created"));
    let options = PgConnectOptions::from_str(&database_url)
        .unwrap_or_else(|_| panic!("test database URL must be valid"))
        .options([("search_path", schema.as_str())]);
    let database = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap_or_else(|_| panic!("isolated procurement connection must be available"));

    let checks = verify_procurement_constraints(&database).await;
    database.close().await;
    let drop_schema = format!("DROP SCHEMA \"{schema}\" CASCADE");
    sqlx::query(AssertSqlSafe(drop_schema))
        .execute(&admin_database)
        .await
        .unwrap_or_else(|_| panic!("isolated procurement test schema must be removed"));
    admin_database.close().await;

    let checks = checks
        .unwrap_or_else(|error| panic!("procurement constraints must be enforceable: {error}"));
    assert_eq!(checks.len(), 5);
    assert!(checks.into_iter().all(|rejected| rejected));
}

#[tokio::test]
async fn customers_constraints_enforce_tenant_scope_and_email_uniqueness() {
    let _ = dotenvy::dotenv();
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let admin_database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    let schema = format!("customers_test_{}", Uuid::new_v4().simple());
    let create_schema = format!("CREATE SCHEMA \"{schema}\"");
    sqlx::query(AssertSqlSafe(create_schema))
        .execute(&admin_database)
        .await
        .unwrap_or_else(|_| panic!("isolated customer test schema must be created"));
    let options = PgConnectOptions::from_str(&database_url)
        .unwrap_or_else(|_| panic!("test database URL must be valid"))
        .options([("search_path", schema.as_str())]);
    let database = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap_or_else(|_| panic!("isolated customer connection must be available"));

    let checks = verify_customers_constraints(&database).await;
    database.close().await;
    let drop_schema = format!("DROP SCHEMA \"{schema}\" CASCADE");
    sqlx::query(AssertSqlSafe(drop_schema))
        .execute(&admin_database)
        .await
        .unwrap_or_else(|_| panic!("isolated customer test schema must be removed"));
    admin_database.close().await;

    let checks =
        checks.unwrap_or_else(|error| panic!("customer constraints must be enforceable: {error}"));
    assert_eq!(checks.len(), 4);
    assert!(checks.into_iter().all(|rejected| rejected));
}

#[tokio::test]
async fn category_parent_updates_reject_descendant_cycles() {
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let admin_database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    let schema = format!("category_tree_test_{}", Uuid::new_v4().simple());
    let create_schema = format!("CREATE SCHEMA \"{schema}\"");
    sqlx::query(AssertSqlSafe(create_schema))
        .execute(&admin_database)
        .await
        .unwrap_or_else(|_| panic!("isolated category test schema must be created"));
    let options = PgConnectOptions::from_str(&database_url)
        .unwrap_or_else(|_| panic!("test database URL must be valid"))
        .options([("search_path", schema.as_str())]);
    let database = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap_or_else(|_| panic!("isolated category test connection must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|_| panic!("catalog migrations must apply in isolated schema"));

    let tenant_id = TenantId(Uuid::new_v4());
    sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Tree tenant', $2)")
        .bind(tenant_id.0)
        .bind(format!("tree-{}", Uuid::new_v4()))
        .execute(&database)
        .await
        .unwrap_or_else(|_| panic!("test tenant must be inserted"));
    let root = Category::new(
        CategoryId(Uuid::new_v4()),
        tenant_id,
        "Root".to_owned(),
        None,
        None,
    )
    .unwrap_or_else(|_| panic!("root category must be valid"));
    let child = Category::new(
        CategoryId(Uuid::new_v4()),
        tenant_id,
        "Child".to_owned(),
        None,
        None,
    )
    .unwrap_or_else(|_| panic!("child category must be valid"));
    let grandchild = Category::new(
        CategoryId(Uuid::new_v4()),
        tenant_id,
        "Grandchild".to_owned(),
        None,
        None,
    )
    .unwrap_or_else(|_| panic!("grandchild category must be valid"));
    let repository = PgCatalogRepository::new(database.clone());
    for category in [&root, &child, &grandchild] {
        repository
            .create_category(category.clone())
            .await
            .unwrap_or_else(|_| panic!("test category must be inserted"));
    }
    repository
        .update_category(
            tenant_id,
            child.id(),
            "Child".to_owned(),
            None,
            Some(root.id()),
        )
        .await
        .unwrap_or_else(|_| panic!("child must be assigned to root"));
    repository
        .update_category(
            tenant_id,
            grandchild.id(),
            "Grandchild".to_owned(),
            None,
            Some(child.id()),
        )
        .await
        .unwrap_or_else(|_| panic!("grandchild must be assigned to child"));

    assert_eq!(
        repository
            .update_category(
                tenant_id,
                root.id(),
                "Root".to_owned(),
                None,
                Some(grandchild.id()),
            )
            .await,
        Err(CatalogRepositoryError::Validation)
    );

    database.close().await;
    let drop_schema = format!("DROP SCHEMA \"{schema}\" CASCADE");
    sqlx::query(AssertSqlSafe(drop_schema))
        .execute(&admin_database)
        .await
        .unwrap_or_else(|_| panic!("isolated category test schema must be removed"));
    admin_database.close().await;
}

async fn verify_catalog_constraints(database: &PgPool) -> TestResult<Vec<bool>> {
    run_migrations(database).await?;
    let mut transaction = database.begin().await?;
    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let product_a = Uuid::new_v4();
    let product_a2 = Uuid::new_v4();
    let product_b = Uuid::new_v4();
    let category_a = Uuid::new_v4();
    let category_b = Uuid::new_v4();
    let variant_a = Uuid::new_v4();
    let variant_b = Uuid::new_v4();

    for (tenant_id, suffix) in [(tenant_a, "a"), (tenant_b, "b")] {
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, $2, $3)")
            .bind(tenant_id)
            .bind(format!("Catalog test {suffix}"))
            .bind(format!("catalog-test-{suffix}-{}", Uuid::new_v4()))
            .execute(&mut *transaction)
            .await?;
    }
    for (product_id, tenant_id, slug, status) in [
        (product_a, tenant_a, "shared", "archived"),
        (product_a2, tenant_a, "another", "draft"),
        (product_b, tenant_b, "shared", "draft"),
    ] {
        sqlx::query(
            "INSERT INTO catalog_products (id, tenant_id, name, slug, status) \
             VALUES ($1, $2, 'Product', $3, $4)",
        )
        .bind(product_id)
        .bind(tenant_id)
        .bind(slug)
        .bind(status)
        .execute(&mut *transaction)
        .await?;
    }
    for (category_id, tenant_id, slug, parent_id) in [
        (category_a, tenant_a, "shared", None::<Uuid>),
        (category_b, tenant_b, "other", None::<Uuid>),
    ] {
        sqlx::query(
            "INSERT INTO catalog_categories (id, tenant_id, name, slug, parent_category_id) \
             VALUES ($1, $2, 'Category', $3, $4)",
        )
        .bind(category_id)
        .bind(tenant_id)
        .bind(slug)
        .bind(parent_id)
        .execute(&mut *transaction)
        .await?;
    }
    sqlx::query(
        "INSERT INTO catalog_product_categories (tenant_id, product_id, category_id) \
         VALUES ($1, $2, $3)",
    )
    .bind(tenant_a)
    .bind(product_a)
    .bind(category_a)
    .execute(&mut *transaction)
    .await?;
    for (variant_id, tenant_id, product_id, sku, signature) in [
        (variant_a, tenant_a, product_a, "SKU-1", "color:red"),
        (variant_b, tenant_b, product_b, "SKU-1", "color:red"),
    ] {
        sqlx::query(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(variant_id)
        .bind(tenant_id)
        .bind(product_id)
        .bind(sku)
        .bind(signature)
        .execute(&mut *transaction)
        .await?;
    }
    sqlx::query(
        "INSERT INTO pricing_product_prices (tenant_id, variant_id, amount, currency) \
         VALUES ($1, $2, 10.00, 'BRL')",
    )
    .bind(tenant_a)
    .bind(variant_a)
    .execute(&mut *transaction)
    .await?;

    let violations = [
        format!(
            "INSERT INTO catalog_products (id, tenant_id, name, slug, status) VALUES ('{}', '{}', 'Duplicate', 'shared', 'draft')",
            Uuid::new_v4(),
            tenant_a
        ),
        format!(
            "INSERT INTO catalog_categories (id, tenant_id, name, slug) VALUES ('{}', '{}', 'Duplicate', 'shared')",
            Uuid::new_v4(),
            tenant_a
        ),
        format!(
            "DELETE FROM catalog_categories WHERE tenant_id = '{}' AND id = '{}'",
            tenant_a, category_a
        ),
        format!(
            "INSERT INTO catalog_product_categories (tenant_id, product_id, category_id) VALUES ('{}', '{}', '{}')",
            tenant_a, product_a, category_b
        ),
        format!(
            "INSERT INTO catalog_categories (id, tenant_id, name, slug, parent_category_id) VALUES ('{}', '{}', 'Foreign child', 'foreign-child', '{}')",
            Uuid::new_v4(),
            tenant_a,
            category_b
        ),
        format!(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) VALUES ('{}', '{}', '{}', ' sku-1 ', 'color:blue')",
            Uuid::new_v4(),
            tenant_a,
            product_a2
        ),
        format!(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) VALUES ('{}', '{}', '{}', 'SKU-2', 'color:red')",
            Uuid::new_v4(),
            tenant_a,
            product_a
        ),
        format!(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) VALUES ('{}', '{}', '{}', 'SKU-3', 'color:green')",
            Uuid::new_v4(),
            tenant_a,
            product_b
        ),
        format!(
            "INSERT INTO pricing_product_prices (tenant_id, variant_id, amount, currency) VALUES ('{}', '{}', 12.00, 'BRL')",
            tenant_b, variant_a
        ),
        format!(
            "INSERT INTO pricing_product_prices (tenant_id, variant_id, amount, currency) VALUES ('{}', '{}', -1.00, 'BRL')",
            tenant_a, variant_a
        ),
        format!(
            "INSERT INTO pricing_product_prices (tenant_id, variant_id, amount, currency) VALUES ('{}', '{}', 1.001, 'BRL')",
            tenant_a, variant_a
        ),
        format!(
            "INSERT INTO pricing_product_prices (tenant_id, variant_id, amount, currency) VALUES ('{}', '{}', 1.00, 'USD')",
            tenant_a, variant_a
        ),
        format!(
            "INSERT INTO pricing_product_prices (tenant_id, variant_id, amount, currency) VALUES ('{}', '{}', 11.00, 'BRL')",
            tenant_a, variant_a
        ),
    ];
    let mut rejected = Vec::with_capacity(violations.len());
    for statement in violations {
        rejected.push(constraint_rejects(&mut transaction, &statement).await?);
    }
    transaction.rollback().await?;
    verify_catalog_repositories(database).await?;
    Ok(rejected)
}

async fn verify_catalog_repositories(database: &PgPool) -> TestResult<()> {
    let tenant_id = TenantId(Uuid::new_v4());
    sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Repository test', $2)")
        .bind(tenant_id.0)
        .bind(format!("repository-test-{}", Uuid::new_v4()))
        .execute(database)
        .await?;

    let catalog = PgCatalogRepository::new(database.clone());
    let product = Product::new(
        ProductId(Uuid::new_v4()),
        tenant_id,
        "Original name".to_owned(),
        Some("original-name"),
    )?;
    let product_id = product.id();
    catalog.create_product(product).await?;
    let listed_products = catalog.list_products(tenant_id, None, 25, 0).await?;
    assert_eq!(listed_products.len(), 1);
    assert_eq!(listed_products[0].id, product_id);
    assert_eq!(listed_products[0].variant_count, 0);

    let category = Category::new(
        CategoryId(Uuid::new_v4()),
        tenant_id,
        "Original category".to_owned(),
        Some("original-category"),
        None,
    )?;
    let category_id = category.id();
    catalog.create_category(category).await?;
    let listed_categories = catalog.list_categories(tenant_id, 25, 0).await?;
    assert_eq!(listed_categories.len(), 1);
    assert_eq!(listed_categories[0].id, category_id);

    let variant = ProductVariant::new(VariantId(Uuid::new_v4()), "REPO-SKU", Vec::new())?;
    let variant_id = variant.id();
    catalog
        .create_variant(tenant_id, product_id, variant)
        .await?;
    catalog
        .update_variant(
            tenant_id,
            product_id,
            ProductVariant::new(
                variant_id,
                "REPO-SKU-UPDATED",
                vec![fdc_backend::catalog::VariantOption::new("color", "blue")],
            )?,
        )
        .await?;
    let listed_variants = catalog.list_variants(tenant_id, product_id, 25, 0).await?;
    assert_eq!(listed_variants.len(), 1);
    assert_eq!(listed_variants[0].sku, "REPO-SKU-UPDATED");
    assert_eq!(listed_variants[0].options[0].value(), "blue");

    let pricing = PgPricingRepository::new(database.clone());
    pricing
        .set_price(
            tenant_id,
            ProductPrice::new(
                variant_id,
                rust_decimal::Decimal::new(1299, 2),
                Currency::Brl,
            )?,
        )
        .await?;
    let loaded_price = pricing.get_price(tenant_id, variant_id).await?;
    assert_eq!(loaded_price.amount(), rust_decimal::Decimal::new(1299, 2));
    assert_eq!(loaded_price.currency(), Currency::Brl);
    catalog
        .update_product(
            tenant_id,
            product_id,
            "Updated name".to_owned(),
            Some("updated-name".to_owned()),
        )
        .await?;
    catalog
        .update_category(
            tenant_id,
            category_id,
            "Updated category".to_owned(),
            Some("updated-category".to_owned()),
            None,
        )
        .await?;
    catalog.activate_product(tenant_id, product_id).await?;

    let product_row: (String, String, String) = sqlx::query_as(
        "SELECT name, slug, status FROM catalog_products WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.0)
    .bind(product_id.0)
    .fetch_one(database)
    .await?;
    assert_eq!(
        product_row,
        (
            "Updated name".to_owned(),
            "updated-name".to_owned(),
            "active".to_owned()
        )
    );

    let price_amount: rust_decimal::Decimal = sqlx::query_scalar(
        "SELECT amount FROM pricing_product_prices WHERE tenant_id = $1 AND variant_id = $2",
    )
    .bind(tenant_id.0)
    .bind(variant_id.0)
    .fetch_one(database)
    .await?;
    assert_eq!(price_amount, rust_decimal::Decimal::new(1299, 2));

    assert_eq!(
        catalog.archive_variant(tenant_id, variant_id).await,
        Err(CatalogRepositoryError::Conflict)
    );
    catalog.archive_product(tenant_id, product_id).await?;
    catalog.archive_variant(tenant_id, variant_id).await?;
    let product_status: String =
        sqlx::query_scalar("SELECT status FROM catalog_products WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.0)
            .bind(product_id.0)
            .fetch_one(database)
            .await?;
    assert_eq!(product_status, "archived");
    let variant_status: String =
        sqlx::query_scalar("SELECT status FROM catalog_variants WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.0)
            .bind(variant_id.0)
            .fetch_one(database)
            .await?;
    assert_eq!(variant_status, "archived");
    let preserved_price: rust_decimal::Decimal = sqlx::query_scalar(
        "SELECT amount FROM pricing_product_prices WHERE tenant_id = $1 AND variant_id = $2",
    )
    .bind(tenant_id.0)
    .bind(variant_id.0)
    .fetch_one(database)
    .await?;
    assert_eq!(preserved_price, rust_decimal::Decimal::new(1299, 2));
    assert!(matches!(
        catalog
            .create_variant(
                tenant_id,
                product_id,
                ProductVariant::new(
                    VariantId(Uuid::new_v4()),
                    "repo-sku-updated",
                    vec![fdc_backend::catalog::VariantOption::new("color", "blue")],
                )?,
            )
            .await,
        Err(CatalogRepositoryError::DuplicateSku)
    ));

    sqlx::query(
        "INSERT INTO catalog_product_categories (tenant_id, product_id, category_id) \
         VALUES ($1, $2, $3)",
    )
    .bind(tenant_id.0)
    .bind(product_id.0)
    .bind(category_id.0)
    .execute(database)
    .await?;
    assert!(matches!(
        catalog.delete_category(tenant_id, category_id).await,
        Err(CatalogRepositoryError::Conflict)
    ));

    let disposable_category = Category::new(
        CategoryId(Uuid::new_v4()),
        tenant_id,
        "Disposable".to_owned(),
        Some("disposable"),
        None,
    )?;
    let disposable_category_id = disposable_category.id();
    catalog.create_category(disposable_category).await?;
    catalog
        .delete_category(tenant_id, disposable_category_id)
        .await?;
    Ok(())
}

async fn constraint_rejects(
    transaction: &mut Transaction<'_, Postgres>,
    statement: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query("SAVEPOINT catalog_constraint_check")
        .execute(&mut **transaction)
        .await?;
    let rejected = sqlx::query(AssertSqlSafe(statement))
        .execute(&mut **transaction)
        .await
        .is_err();
    sqlx::query("ROLLBACK TO SAVEPOINT catalog_constraint_check")
        .execute(&mut **transaction)
        .await?;
    sqlx::query("RELEASE SAVEPOINT catalog_constraint_check")
        .execute(&mut **transaction)
        .await?;
    Ok(rejected)
}

async fn verify_material_constraints(database: &PgPool) -> TestResult<Vec<bool>> {
    run_migrations(database).await?;
    let mut transaction = database.begin().await?;
    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let category_a = Uuid::new_v4();
    let category_b = Uuid::new_v4();
    let material_a = Uuid::new_v4();
    let materials_manager_id = Uuid::new_v4();

    for (tenant_id, label) in [(tenant_a, "a"), (tenant_b, "b")] {
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, $2, $3)")
            .bind(tenant_id)
            .bind(format!("Materials tenant {label}"))
            .bind(format!("materials-{label}-{}", Uuid::new_v4()))
            .execute(&mut *transaction)
            .await?;
    }
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'test-hash')")
        .bind(materials_manager_id)
        .bind(format!("{materials_manager_id}@example.test"))
        .execute(&mut *transaction)
        .await?;
    sqlx::query(
        "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
         VALUES ($1, $2, FALSE, 'materials_manager')",
    )
    .bind(materials_manager_id)
    .bind(tenant_a)
    .execute(&mut *transaction)
    .await?;
    for (category_id, tenant_id, name) in [
        (category_a, tenant_a, "Têxteis"),
        (category_b, tenant_b, "Têxteis"),
    ] {
        sqlx::query("INSERT INTO materials_categories (id, tenant_id, name) VALUES ($1, $2, $3)")
            .bind(category_id)
            .bind(tenant_id)
            .bind(name)
            .execute(&mut *transaction)
            .await?;
    }
    sqlx::query(
        "INSERT INTO materials \
             (id, tenant_id, category_id, name, base_unit_code, unit_dimension) \
             VALUES ($1, $2, $3, 'Linho', 'm', 'length')",
    )
    .bind(material_a)
    .bind(tenant_a)
    .bind(category_a)
    .execute(&mut *transaction)
    .await?;
    sqlx::query(
        "INSERT INTO materials_unit_conversions \
             (tenant_id, material_id, unit_code, unit_dimension, base_unit_code) \
             VALUES ($1, $2, 'cm', 'length', 'm')",
    )
    .bind(tenant_a)
    .bind(material_a)
    .execute(&mut *transaction)
    .await?;

    let foreign_category = format!(
        "INSERT INTO materials (tenant_id, category_id, name, base_unit_code, unit_dimension) \
             VALUES ('{tenant_a}', '{category_b}', 'Linho', 'm', 'length')"
    );
    let incompatible_conversion = format!(
        "INSERT INTO materials_unit_conversions \
             (tenant_id, material_id, unit_code, unit_dimension, base_unit_code) \
             VALUES ('{tenant_a}', '{material_a}', 'kg', 'mass', 'm')"
    );
    let cross_tenant_conversion = format!(
        "INSERT INTO materials_unit_conversions \
             (tenant_id, material_id, unit_code, unit_dimension, base_unit_code) \
             VALUES ('{tenant_b}', '{material_a}', 'cm', 'length', 'm')"
    );
    let duplicate_category = format!(
        "INSERT INTO materials_categories (tenant_id, name) VALUES ('{tenant_a}', 'têxteis')"
    );
    let location_id: Uuid =
        sqlx::query_scalar("SELECT id FROM inventory_locations WHERE tenant_id = $1")
            .bind(tenant_a)
            .fetch_one(&mut *transaction)
            .await?;
    let excess_precision = format!(
        "INSERT INTO inventory_material_stock_balances \
             (tenant_id, location_id, material_id, quantity) \
             VALUES ('{tenant_a}', '{location_id}', '{material_a}', 1.0000001)"
    );
    let cross_tenant_balance = format!(
        "INSERT INTO inventory_material_stock_balances \
             (tenant_id, location_id, material_id, quantity) \
             VALUES ('{tenant_b}', '{location_id}', '{material_a}', 1)"
    );
    let invalid_role = format!(
        "UPDATE memberships SET role_key = 'unknown' \
             WHERE user_id = '{materials_manager_id}' AND tenant_id = '{tenant_a}'"
    );
    let checks = vec![
        constraint_rejects(&mut transaction, &foreign_category).await?,
        constraint_rejects(&mut transaction, &incompatible_conversion).await?,
        constraint_rejects(&mut transaction, &cross_tenant_conversion).await?,
        constraint_rejects(&mut transaction, &duplicate_category).await?,
        constraint_rejects(&mut transaction, &excess_precision).await?,
        constraint_rejects(&mut transaction, &cross_tenant_balance).await?,
        constraint_rejects(&mut transaction, &invalid_role).await?,
    ];
    transaction.rollback().await?;
    Ok(checks)
}

async fn verify_procurement_constraints(database: &PgPool) -> TestResult<Vec<bool>> {
    run_migrations(database).await?;
    let mut transaction = database.begin().await?;
    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let supplier_a = Uuid::new_v4();
    let supplier_b = Uuid::new_v4();
    let category_a = Uuid::new_v4();
    let category_b = Uuid::new_v4();
    let material_a = Uuid::new_v4();
    let material_b = Uuid::new_v4();
    let order_a = Uuid::new_v4();
    let order_b = Uuid::new_v4();
    let shared_idempotency_key = Uuid::new_v4();

    for (tenant_id, label) in [(tenant_a, "a"), (tenant_b, "b")] {
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, $2, $3)")
            .bind(tenant_id)
            .bind(format!("Procurement tenant {label}"))
            .bind(format!("procurement-{label}-{}", Uuid::new_v4()))
            .execute(&mut *transaction)
            .await?;
    }
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'test-hash')")
        .bind(user_id)
        .bind(format!("{user_id}@example.test"))
        .execute(&mut *transaction)
        .await?;
    for (supplier_id, tenant_id, name) in [
        (supplier_a, tenant_a, "Supplier A"),
        (supplier_b, tenant_b, "Supplier B"),
    ] {
        sqlx::query("INSERT INTO procurement_suppliers (id, tenant_id, name) VALUES ($1, $2, $3)")
            .bind(supplier_id)
            .bind(tenant_id)
            .bind(name)
            .execute(&mut *transaction)
            .await?;
    }
    for (category_id, tenant_id, name) in [
        (category_a, tenant_a, "Materials A"),
        (category_b, tenant_b, "Materials B"),
    ] {
        sqlx::query("INSERT INTO materials_categories (id, tenant_id, name) VALUES ($1, $2, $3)")
            .bind(category_id)
            .bind(tenant_id)
            .bind(name)
            .execute(&mut *transaction)
            .await?;
    }
    for (material_id, tenant_id, category_id, name) in [
        (material_a, tenant_a, category_a, "Material A"),
        (material_b, tenant_b, category_b, "Material B"),
    ] {
        sqlx::query(
            "INSERT INTO materials \
             (id, tenant_id, category_id, name, base_unit_code, unit_dimension) \
             VALUES ($1, $2, $3, $4, 'unit', 'count')",
        )
        .bind(material_id)
        .bind(tenant_id)
        .bind(category_id)
        .bind(name)
        .execute(&mut *transaction)
        .await?;
    }
    for (order_id, supplier_id) in [(order_a, supplier_a), (order_b, supplier_a)] {
        sqlx::query(
            "INSERT INTO procurement_purchase_orders \
             (id, tenant_id, supplier_id, subtotal, freight, discount, additional_costs, total, created_by) \
             VALUES ($1, $2, $3, 10, 0, 0, 0, 10, $4)",
        )
        .bind(order_id)
        .bind(tenant_a)
        .bind(supplier_id)
        .bind(user_id)
        .execute(&mut *transaction)
        .await?;
    }

    let cross_tenant_supplier = format!(
        "INSERT INTO procurement_purchase_orders \
         (tenant_id, supplier_id, subtotal, freight, discount, additional_costs, total, created_by) \
         VALUES ('{tenant_a}', '{supplier_b}', 10, 0, 0, 0, 10, '{user_id}')"
    );
    let cross_tenant_material = format!(
        "INSERT INTO procurement_purchase_order_items \
         (tenant_id, purchase_order_id, material_id, unit_code, ordered_quantity, unit_cost) \
         VALUES ('{tenant_a}', '{order_a}', '{material_b}', 'unit', 1, 1)"
    );
    let excess_quantity_precision = format!(
        "INSERT INTO procurement_purchase_order_items \
         (tenant_id, purchase_order_id, material_id, unit_code, ordered_quantity, unit_cost) \
         VALUES ('{tenant_a}', '{order_a}', '{material_a}', 'unit', 1.0000001, 1)"
    );
    let inconsistent_total = format!(
        "INSERT INTO procurement_purchase_orders \
         (tenant_id, supplier_id, subtotal, freight, discount, additional_costs, total, created_by) \
         VALUES ('{tenant_a}', '{supplier_a}', 10, 0, 0, 0, 11, '{user_id}')"
    );
    sqlx::query(
        "INSERT INTO procurement_receipts \
         (tenant_id, purchase_order_id, idempotency_key, order_status_after, actor_user_id) \
         VALUES ($1, $2, $3, 'partially_received', $4)",
    )
    .bind(tenant_a)
    .bind(order_a)
    .bind(shared_idempotency_key)
    .bind(user_id)
    .execute(&mut *transaction)
    .await?;
    let duplicate_idempotency_key = format!(
        "INSERT INTO procurement_receipts \
         (tenant_id, purchase_order_id, idempotency_key, order_status_after, actor_user_id) \
         VALUES ('{tenant_a}', '{order_b}', '{shared_idempotency_key}', 'partially_received', '{user_id}')"
    );
    let checks = vec![
        constraint_rejects(&mut transaction, &cross_tenant_supplier).await?,
        constraint_rejects(&mut transaction, &cross_tenant_material).await?,
        constraint_rejects(&mut transaction, &excess_quantity_precision).await?,
        constraint_rejects(&mut transaction, &inconsistent_total).await?,
        constraint_rejects(&mut transaction, &duplicate_idempotency_key).await?,
    ];
    transaction.rollback().await?;
    Ok(checks)
}

async fn verify_customers_constraints(database: &PgPool) -> TestResult<Vec<bool>> {
    run_migrations(database).await?;
    let mut transaction = database.begin().await?;
    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let customer_a = Uuid::new_v4();
    let customer_b = Uuid::new_v4();
    let contact_a = Uuid::new_v4();
    let contact_b = Uuid::new_v4();

    for (tenant_id, label) in [(tenant_a, "a"), (tenant_b, "b")] {
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, $2, $3)")
            .bind(tenant_id)
            .bind(format!("Customer tenant {label}"))
            .bind(format!("customer-{label}-{tenant_id}"))
            .execute(&mut *transaction)
            .await?;
    }
    for (customer_id, tenant_id) in [(customer_a, tenant_a), (customer_b, tenant_b)] {
        sqlx::query("INSERT INTO customers (id, tenant_id, name) VALUES ($1, $2, 'Customer')")
            .bind(customer_id)
            .bind(tenant_id)
            .execute(&mut *transaction)
            .await?;
    }
    for (contact_id, tenant_id, customer_id) in [
        (contact_a, tenant_a, customer_a),
        (contact_b, tenant_b, customer_b),
    ] {
        sqlx::query(
            "INSERT INTO customers_contacts \
             (id, tenant_id, customer_id, contact_kind, value, is_primary) \
             VALUES ($1, $2, $3, 'email', 'shared@example.test', TRUE)",
        )
        .bind(contact_id)
        .bind(tenant_id)
        .bind(customer_id)
        .execute(&mut *transaction)
        .await?;
    }

    let duplicate_email = format!(
        "INSERT INTO customers_contacts \
         (tenant_id, customer_id, contact_kind, value) \
         VALUES ('{tenant_a}', '{customer_a}', 'email', 'SHARED@example.test')"
    );
    let cross_tenant_contact = format!(
        "INSERT INTO customers_contacts \
         (tenant_id, customer_id, contact_kind, value) \
         VALUES ('{tenant_a}', '{customer_b}', 'phone', '+12025550123')"
    );
    let invalid_country = format!(
        "INSERT INTO customers_addresses \
         (tenant_id, customer_id, label, street, city, region, postal_code, country_code) \
         VALUES ('{tenant_a}', '{customer_a}', 'Home', 'Street', 'City', 'Region', '12345', 'USA')"
    );
    let inconsistent_anonymization = format!(
        "INSERT INTO customers (tenant_id, name, status) \
         VALUES ('{tenant_a}', 'Customer', 'anonymized')"
    );
    let checks = vec![
        constraint_rejects(&mut transaction, &duplicate_email).await?,
        constraint_rejects(&mut transaction, &cross_tenant_contact).await?,
        constraint_rejects(&mut transaction, &invalid_country).await?,
        constraint_rejects(&mut transaction, &inconsistent_anonymization).await?,
    ];
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn inventory_valuation_migration_preserves_history_and_enforces_constraints() {
    let _ = dotenvy::dotenv();
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let admin_database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    let schema = format!("valuation_test_{}", Uuid::new_v4().simple());
    let create_schema = format!("CREATE SCHEMA \"{schema}\"");
    sqlx::query(AssertSqlSafe(create_schema))
        .execute(&admin_database)
        .await
        .unwrap_or_else(|_| panic!("isolated valuation test schema must be created"));
    let options = PgConnectOptions::from_str(&database_url)
        .unwrap_or_else(|_| panic!("test database URL must be valid"))
        .options([("search_path", schema.as_str())]);
    let database = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap_or_else(|_| panic!("isolated valuation connection must be available"));

    let checks = verify_inventory_valuation_migration(&database).await;
    database.close().await;
    let drop_schema = format!("DROP SCHEMA \"{schema}\" CASCADE");
    sqlx::query(AssertSqlSafe(drop_schema))
        .execute(&admin_database)
        .await
        .unwrap_or_else(|_| panic!("isolated valuation test schema must be removed"));
    admin_database.close().await;

    let checks =
        checks.unwrap_or_else(|error| panic!("valuation migration must be verifiable: {error}"));
    for (label, rejected) in &checks {
        assert!(rejected, "constraint must reject: {label}");
    }
    assert_eq!(checks.len(), 29);
}

/// Movimentos e saldos gravados antes da 0021, sem as colunas de valorização.
struct LegacyInventory {
    tenant_a: Uuid,
    tenant_b: Uuid,
    user_id: Uuid,
    variant_a: Uuid,
    material_a: Uuid,
    location_a: Uuid,
    location_b: Uuid,
}

async fn insert_legacy_inventory(database: &PgPool) -> TestResult<LegacyInventory> {
    let legacy = LegacyInventory {
        tenant_a: Uuid::new_v4(),
        tenant_b: Uuid::new_v4(),
        user_id: Uuid::new_v4(),
        variant_a: Uuid::new_v4(),
        material_a: Uuid::new_v4(),
        location_a: Uuid::nil(),
        location_b: Uuid::nil(),
    };
    for (tenant_id, label) in [(legacy.tenant_a, "a"), (legacy.tenant_b, "b")] {
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, $2, $3)")
            .bind(tenant_id)
            .bind(format!("Valuation tenant {label}"))
            .bind(format!("valuation-{label}-{}", Uuid::new_v4()))
            .execute(database)
            .await?;
    }
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'test-hash')")
        .bind(legacy.user_id)
        .bind(format!("{}@example.test", legacy.user_id))
        .execute(database)
        .await?;
    let location_a: Uuid =
        sqlx::query_scalar("SELECT id FROM inventory_locations WHERE tenant_id = $1")
            .bind(legacy.tenant_a)
            .fetch_one(database)
            .await?;
    let location_b: Uuid =
        sqlx::query_scalar("SELECT id FROM inventory_locations WHERE tenant_id = $1")
            .bind(legacy.tenant_b)
            .fetch_one(database)
            .await?;
    let product_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO catalog_products (id, tenant_id, name, slug, status) \
         VALUES ($1, $2, 'Legacy product', 'legacy-product', 'active')",
    )
    .bind(product_id)
    .bind(legacy.tenant_a)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) \
         VALUES ($1, $2, $3, 'LEGACY-SKU', '')",
    )
    .bind(legacy.variant_a)
    .bind(legacy.tenant_a)
    .bind(product_id)
    .execute(database)
    .await?;
    let category_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO materials_categories (id, tenant_id, name) VALUES ($1, $2, 'Fabrics')",
    )
    .bind(category_id)
    .bind(legacy.tenant_a)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO materials (id, tenant_id, category_id, name, base_unit_code, unit_dimension) \
         VALUES ($1, $2, $3, 'Linen', 'm', 'length')",
    )
    .bind(legacy.material_a)
    .bind(legacy.tenant_a)
    .bind(category_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO inventory_stock_balances (tenant_id, location_id, variant_id, quantity) \
         VALUES ($1, $2, $3, 7)",
    )
    .bind(legacy.tenant_a)
    .bind(location_a)
    .bind(legacy.variant_a)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO inventory_stock_movements \
         (tenant_id, location_id, variant_id, movement_type, quantity_delta, reason_key, \
          idempotency_key, balance_after, actor_user_id) \
         VALUES ($1, $2, $3, 'inbound', 7, 'opening_stock', $4, 7, $5)",
    )
    .bind(legacy.tenant_a)
    .bind(location_a)
    .bind(legacy.variant_a)
    .bind(Uuid::new_v4())
    .bind(legacy.user_id)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO inventory_material_stock_balances (tenant_id, location_id, material_id, quantity) \
         VALUES ($1, $2, $3, 2.5)",
    )
    .bind(legacy.tenant_a)
    .bind(location_a)
    .bind(legacy.material_a)
    .execute(database)
    .await?;
    sqlx::query(
        "INSERT INTO inventory_material_stock_movements \
         (tenant_id, location_id, material_id, movement_type, quantity_delta, input_quantity, \
          unit_code, reason_key, idempotency_key, balance_after, actor_user_id) \
         VALUES ($1, $2, $3, 'inbound', 2.5, 2.5, 'm', 'opening_stock', $4, 2.5, $5)",
    )
    .bind(legacy.tenant_a)
    .bind(location_a)
    .bind(legacy.material_a)
    .bind(Uuid::new_v4())
    .bind(legacy.user_id)
    .execute(database)
    .await?;
    Ok(LegacyInventory {
        location_a,
        location_b,
        ..legacy
    })
}

async fn legacy_snapshot(database: &PgPool, tenant_id: Uuid) -> TestResult<Vec<String>> {
    let mut rows: Vec<String> = sqlx::query_scalar(
        "SELECT (to_jsonb(m) - 'unit_cost' - 'value_delta' - 'stock_value_after' \
                 - 'average_unit_cost_after' - 'input_unit_cost')::text \
         FROM inventory_stock_movements m WHERE tenant_id = $1 ORDER BY id",
    )
    .bind(tenant_id)
    .fetch_all(database)
    .await?;
    let material_rows: Vec<String> = sqlx::query_scalar(
        "SELECT (to_jsonb(m) - 'unit_cost' - 'value_delta' - 'stock_value_after' \
                 - 'average_unit_cost_after' - 'input_unit_cost')::text \
         FROM inventory_material_stock_movements m WHERE tenant_id = $1 ORDER BY id",
    )
    .bind(tenant_id)
    .fetch_all(database)
    .await?;
    rows.extend(material_rows);
    Ok(rows)
}

async fn verify_inventory_valuation_migration(
    database: &PgPool,
) -> TestResult<Vec<(&'static str, bool)>> {
    sqlx::migrate!("./migrations").run_to(20, database).await?;
    let legacy = insert_legacy_inventory(database).await?;
    let before = legacy_snapshot(database, legacy.tenant_a).await?;
    assert_eq!(before.len(), 2);

    run_migrations(database).await?;
    assert_eq!(legacy_snapshot(database, legacy.tenant_a).await?, before);
    let valued_legacy_rows: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM inventory_stock_movements WHERE tenant_id = $1 \
                 AND (unit_cost IS NOT NULL OR value_delta IS NOT NULL \
                      OR stock_value_after IS NOT NULL OR average_unit_cost_after IS NOT NULL \
                      OR input_unit_cost IS NOT NULL)) \
              + (SELECT count(*) FROM inventory_material_stock_movements WHERE tenant_id = $1 \
                 AND (unit_cost IS NOT NULL OR value_delta IS NOT NULL \
                      OR stock_value_after IS NOT NULL OR average_unit_cost_after IS NOT NULL \
                      OR input_unit_cost IS NOT NULL)) \
              + (SELECT count(*) FROM inventory_stock_balances WHERE tenant_id = $1 \
                 AND (stock_value IS NOT NULL OR average_unit_cost IS NOT NULL)) \
              + (SELECT count(*) FROM inventory_material_stock_balances WHERE tenant_id = $1 \
                 AND (stock_value IS NOT NULL OR average_unit_cost IS NOT NULL))",
    )
    .bind(legacy.tenant_a)
    .fetch_one(database)
    .await?;
    assert_eq!(valued_legacy_rows, 0);

    let LegacyInventory {
        tenant_a,
        tenant_b,
        user_id,
        variant_a,
        material_a,
        location_a,
        location_b,
    } = legacy;
    let variant_movement: Uuid =
        sqlx::query_scalar("SELECT id FROM inventory_stock_movements WHERE tenant_id = $1")
            .bind(tenant_a)
            .fetch_one(database)
            .await?;
    let material_movement: Uuid = sqlx::query_scalar(
        "SELECT id FROM inventory_material_stock_movements WHERE tenant_id = $1",
    )
    .bind(tenant_a)
    .fetch_one(database)
    .await?;

    let mut transaction = database.begin().await?;
    // Controles positivos: estados válidos são aceitos, então as recusas abaixo vêm das
    // constraints e não de erro de escrita no teste.
    sqlx::query(AssertSqlSafe(format!(
        "UPDATE inventory_stock_balances SET stock_value = 70.00, average_unit_cost = 10.000000 \
         WHERE tenant_id = '{tenant_a}' AND variant_id = '{variant_a}'"
    )))
    .execute(&mut *transaction)
    .await?;
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO inventory_stock_movements \
         (tenant_id, location_id, variant_id, movement_type, quantity_delta, reason_key, \
          idempotency_key, balance_after, actor_user_id, unit_cost, value_delta, \
          stock_value_after, average_unit_cost_after) \
         VALUES ('{tenant_a}', '{location_a}', '{variant_a}', 'outbound', -1, 'loss', \
                 gen_random_uuid(), 6, '{user_id}', 10.000000, -10.00, 60.00, 10.000000)"
    )))
    .execute(&mut *transaction)
    .await?;
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO inventory_material_stock_movements \
         (tenant_id, location_id, material_id, movement_type, quantity_delta, input_quantity, \
          unit_code, reason_key, idempotency_key, balance_after, actor_user_id, unit_cost, \
          value_delta, stock_value_after, average_unit_cost_after, input_unit_cost) \
         VALUES ('{tenant_a}', '{location_a}', '{material_a}', 'inbound', 0.5, 0.5, 'm', \
                 'return', gen_random_uuid(), 3.0, '{user_id}', 4.000000, 2.00, 2.00, \
                 4.000000, 4.000000)"
    )))
    .execute(&mut *transaction)
    .await?;
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO inventory_material_stock_opening_valuations \
         (tenant_id, location_id, material_id, source, quantity, unit_cost, value, \
          origin_movement_id, actor_user_id) \
         VALUES ('{tenant_a}', '{location_a}', '{material_a}', 'automatic', 2.5, 4.000000, \
                 10.00, '{material_movement}', '{user_id}')"
    )))
    .execute(&mut *transaction)
    .await?;
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO inventory_stock_opening_valuations \
         (tenant_id, location_id, variant_id, source, quantity, unit_cost, value, \
          idempotency_key, input_unit_cost, actor_user_id) \
         VALUES ('{tenant_a}', '{location_a}', '{variant_a}', 'manual', 7, 10.000000, 70.00, \
                 gen_random_uuid(), 10.000000, '{user_id}')"
    )))
    .execute(&mut *transaction)
    .await?;
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO inventory_stock_revaluations \
         (tenant_id, location_id, variant_id, quantity, value_before, value_after, value_delta, \
          average_unit_cost_after, reason, idempotency_key, actor_user_id) \
         VALUES ('{tenant_a}', '{location_a}', '{variant_a}', 6, 60.00, 54.00, -6.00, \
                 9.000000, 'Contagem de custo', gen_random_uuid(), '{user_id}')"
    )))
    .execute(&mut *transaction)
    .await?;

    let variant_balance = format!("tenant_id = '{tenant_a}' AND variant_id = '{variant_a}'");
    let material_balance = format!("tenant_id = '{tenant_a}' AND material_id = '{material_a}'");
    let variant_movement_columns = "(tenant_id, location_id, variant_id, movement_type, \
         quantity_delta, reason_key, idempotency_key, balance_after, actor_user_id, unit_cost, \
         value_delta, stock_value_after, average_unit_cost_after)";
    let material_movement_columns = "(tenant_id, location_id, material_id, movement_type, \
         quantity_delta, input_quantity, unit_code, reason_key, idempotency_key, balance_after, \
         actor_user_id, unit_cost, value_delta, stock_value_after, average_unit_cost_after)";
    let material_movement = |values: &str| {
        format!(
            "INSERT INTO inventory_material_stock_movements {material_movement_columns} \
             VALUES ('{tenant_a}', '{location_a}', '{material_a}', 'inbound', 1, 1, 'm', \
                     'return', gen_random_uuid(), 3.5, '{user_id}', {values})"
        )
    };
    let informed_cost_movement = |values: &str| {
        format!(
            "INSERT INTO inventory_material_stock_movements \
             (tenant_id, location_id, material_id, movement_type, quantity_delta, input_quantity, \
              unit_code, reason_key, idempotency_key, balance_after, actor_user_id, unit_cost, \
              value_delta, stock_value_after, average_unit_cost_after, input_unit_cost) \
             VALUES ('{tenant_a}', '{location_a}', '{material_a}', 'inbound', 1, 1, 'm', \
                     'return', gen_random_uuid(), 3.5, '{user_id}', {values})"
        )
    };
    let variant_movement_with = |values: &str| {
        format!(
            "INSERT INTO inventory_stock_movements {variant_movement_columns} \
             VALUES ('{tenant_a}', '{location_a}', '{variant_a}', 'inbound', 1, 'return', \
                     gen_random_uuid(), 7, '{user_id}', {values})"
        )
    };
    let opening = |tenant: Uuid, location: Uuid, source: &str, key: &str, origin: &str| {
        let input = if source == "manual" {
            "4, 'm'"
        } else {
            "NULL, NULL"
        };
        format!(
            "INSERT INTO inventory_material_stock_opening_valuations \
             (tenant_id, location_id, material_id, source, quantity, unit_cost, value, \
              idempotency_key, origin_movement_id, input_unit_cost, input_unit_code, \
              actor_user_id) \
             VALUES ('{tenant}', '{location}', '{material_a}', '{source}', 2.5, 4, 10.00, \
                     {key}, {origin}, {input}, '{user_id}')"
        )
    };
    let revaluation = |before: &str, after: &str, delta: &str, reason: &str| {
        format!(
            "INSERT INTO inventory_stock_revaluations \
             (tenant_id, location_id, variant_id, quantity, value_before, value_after, \
              value_delta, average_unit_cost_after, reason, idempotency_key, actor_user_id) \
             VALUES ('{tenant_a}', '{location_a}', '{variant_a}', 6, {before}, {after}, \
                     {delta}, 9, '{reason}', gen_random_uuid(), '{user_id}')"
        )
    };

    let statements: Vec<(&'static str, String)> = vec![
        (
            "variant value without average cost",
            format!(
                "UPDATE inventory_stock_balances SET average_unit_cost = NULL WHERE {variant_balance}"
            ),
        ),
        (
            "material value without average cost",
            format!(
                "UPDATE inventory_material_stock_balances SET stock_value = 1.00 \
                 WHERE {material_balance}"
            ),
        ),
        (
            "variant zero stock with value",
            format!("UPDATE inventory_stock_balances SET quantity = 0 WHERE {variant_balance}"),
        ),
        (
            "material zero stock with value",
            format!(
                "UPDATE inventory_material_stock_balances \
                 SET quantity = 0, stock_value = 1.00, average_unit_cost = 1 \
                 WHERE {material_balance}"
            ),
        ),
        (
            "balance value scale above 2",
            format!(
                "UPDATE inventory_stock_balances SET stock_value = 70.001 WHERE {variant_balance}"
            ),
        ),
        (
            "balance average scale above 6",
            format!(
                "UPDATE inventory_material_stock_balances \
                 SET stock_value = 1.00, average_unit_cost = 0.4000001 WHERE {material_balance}"
            ),
        ),
        (
            "negative balance value",
            format!(
                "UPDATE inventory_stock_balances SET stock_value = -1.00 WHERE {variant_balance}"
            ),
        ),
        (
            "movement unit cost without value",
            material_movement("1, NULL, 1.00, 1"),
        ),
        (
            "movement value scale above 2",
            material_movement("1, 1.001, 1.00, 1"),
        ),
        (
            "movement unit cost scale above 6",
            material_movement("1.0000001, 1.00, 1.00, 1"),
        ),
        (
            "movement value after without average",
            material_movement("1, 1.00, 1.00, NULL"),
        ),
        (
            "informed unit cost without movement value",
            informed_cost_movement("NULL, NULL, NULL, NULL, 1"),
        ),
        (
            "informed unit cost scale above 6",
            informed_cost_movement("1, 1.00, 1.00, 1, 1.0000001"),
        ),
        (
            "movement value against quantity sign",
            variant_movement_with("10, -10.00, 60.00, 10"),
        ),
        (
            "movement value after scale above 2",
            variant_movement_with("10, 10.00, 60.001, 10"),
        ),
        (
            "movement average after scale above 6",
            variant_movement_with("10, 10.00, 60.00, 10.0000001"),
        ),
        (
            "manual opening without idempotency key",
            opening(tenant_a, location_a, "manual", "NULL", "NULL"),
        ),
        (
            "automatic opening without origin movement",
            opening(tenant_a, location_a, "automatic", "NULL", "NULL"),
        ),
        (
            "second opening valuation of the same item",
            opening(tenant_a, location_a, "manual", "gen_random_uuid()", "NULL"),
        ),
        (
            "manual opening valuation without the informed cost",
            format!(
                "UPDATE inventory_stock_opening_valuations SET input_unit_cost = NULL \
                 WHERE {variant_balance}"
            ),
        ),
        (
            "manual material opening valuation without the informed cost",
            format!(
                "UPDATE inventory_material_stock_opening_valuations \
                 SET source = 'manual', idempotency_key = gen_random_uuid(), \
                     origin_movement_id = NULL, input_unit_code = 'm' \
                 WHERE {material_balance}"
            ),
        ),
        (
            "manual material opening valuation without the informed unit",
            format!(
                "UPDATE inventory_material_stock_opening_valuations \
                 SET source = 'manual', idempotency_key = gen_random_uuid(), \
                     origin_movement_id = NULL, input_unit_cost = 4 \
                 WHERE {material_balance}"
            ),
        ),
        (
            "automatic opening valuation with an informed cost",
            format!(
                "UPDATE inventory_material_stock_opening_valuations SET input_unit_cost = 4 \
                 WHERE {material_balance}"
            ),
        ),
        (
            "opening valuation of another tenant item",
            opening(tenant_b, location_b, "manual", "gen_random_uuid()", "NULL"),
        ),
        (
            "automatic opening from another tenant movement",
            format!(
                "INSERT INTO inventory_stock_opening_valuations \
                 (tenant_id, location_id, variant_id, source, quantity, unit_cost, value, \
                  origin_movement_id, actor_user_id) \
                 VALUES ('{tenant_b}', '{location_b}', '{variant_a}', 'automatic', 7, 10, 70.00, \
                         '{variant_movement}', '{user_id}')"
            ),
        ),
        (
            "revaluation delta different from difference",
            revaluation("60.00", "54.00", "-5.00", "Ajuste"),
        ),
        (
            "revaluation without value change",
            revaluation("60.00", "60.00", "0.00", "Ajuste"),
        ),
        (
            "revaluation with blank reason",
            revaluation("60.00", "54.00", "-6.00", "   "),
        ),
    ];
    let mut checks = Vec::with_capacity(statements.len());
    for (label, statement) in statements {
        checks.push((
            label,
            constraint_rejects(&mut transaction, &statement).await?,
        ));
    }
    let material_movement_time_default: Option<String> = sqlx::query_scalar(
        "SELECT column_default FROM information_schema.columns \
         WHERE table_schema = current_schema() \
           AND table_name = 'inventory_material_stock_movements' AND column_name = 'occurred_at'",
    )
    .fetch_one(&mut *transaction)
    .await?;
    checks.push((
        "material movement time taken after the balance lock",
        material_movement_time_default.as_deref() == Some("clock_timestamp()"),
    ));
    transaction.rollback().await?;
    Ok(checks)
}

/// Executa `verify` num schema exclusivo com todas as migrations aplicadas e remove o schema
/// ao final, mesmo quando a verificação falha.
async fn with_isolated_resources_schema<F, Fut, T>(verify: F) -> TestResult<T>
where
    F: FnOnce(PgPool) -> Fut,
    Fut: std::future::Future<Output = TestResult<T>>,
{
    let _ = dotenvy::dotenv();
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let admin_database = connect_database(&database_url).await?;
    let schema = format!("resources_test_{}", Uuid::new_v4().simple());
    sqlx::query(AssertSqlSafe(format!("CREATE SCHEMA \"{schema}\"")))
        .execute(&admin_database)
        .await?;
    let options =
        PgConnectOptions::from_str(&database_url)?.options([("search_path", schema.as_str())]);
    let database = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let result = match run_migrations(&database).await {
        Ok(()) => verify(database.clone()).await,
        Err(error) => Err(error.into()),
    };
    database.close().await;
    sqlx::query(AssertSqlSafe(format!("DROP SCHEMA \"{schema}\" CASCADE")))
        .execute(&admin_database)
        .await?;
    admin_database.close().await;
    result
}

/// Insere dois tenants e um usuário `production_manager` no primeiro.
async fn insert_resources_tenants(
    transaction: &mut Transaction<'_, Postgres>,
) -> TestResult<(Uuid, Uuid, Uuid)> {
    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    for (tenant_id, label) in [(tenant_a, "a"), (tenant_b, "b")] {
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, $2, $3)")
            .bind(tenant_id)
            .bind(format!("Resources tenant {label}"))
            .bind(format!("resources-{label}-{}", Uuid::new_v4()))
            .execute(&mut **transaction)
            .await?;
    }
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'test-hash')")
        .bind(user_id)
        .bind(format!("{user_id}@example.test"))
        .execute(&mut **transaction)
        .await?;
    sqlx::query(
        "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
         VALUES ($1, $2, FALSE, 'production_manager')",
    )
    .bind(user_id)
    .bind(tenant_a)
    .execute(&mut **transaction)
    .await?;
    Ok((tenant_a, tenant_b, user_id))
}

const RESOURCES_AUDIT_ACTIONS: [&str; 16] = [
    "resources.work_center.created",
    "resources.work_center.updated",
    "resources.work_center.status_changed",
    "resources.machine.created",
    "resources.machine.updated",
    "resources.machine.status_changed",
    "resources.job_function.created",
    "resources.job_function.updated",
    "resources.job_function.status_changed",
    "resources.employee.created",
    "resources.employee.updated",
    "resources.employee.status_changed",
    "resources.labor_rate.created",
    "resources.labor_rate.cancelled",
    "resources.machine_rate.created",
    "resources.machine_rate.cancelled",
];

const RESOURCES_AUDIT_ENTITY_TYPES: [&str; 6] = [
    "work_center",
    "machine",
    "job_function",
    "employee",
    "labor_rate",
    "machine_rate",
];

/// Ações e tipos vigentes antes da 0022 (lista da 0021), que continuam aceitos.
const PREVIOUS_AUDIT_ACTIONS: [&str; 16] = [
    "team.invitation.created",
    "team.invitation.accepted",
    "team.invitation.delivery_failed",
    "team.member.role_changed",
    "team.member.removed",
    "promotions.coupon.created",
    "promotions.coupon.updated",
    "promotions.coupon.archived",
    "inventory.variant_threshold.updated",
    "inventory.variant_threshold.deleted",
    "inventory.material_threshold.updated",
    "inventory.material_threshold.deleted",
    "inventory.variant_stock.valued",
    "inventory.variant_stock.revalued",
    "inventory.material_stock.valued",
    "inventory.material_stock.revalued",
];

const PREVIOUS_AUDIT_ENTITY_TYPES: [&str; 9] = [
    "invitation",
    "membership",
    "coupon",
    "variant_stock_threshold",
    "material_stock_threshold",
    "variant_stock_valuation",
    "variant_stock_revaluation",
    "material_stock_valuation",
    "material_stock_revaluation",
];

#[tokio::test]
async fn resources_migration_extends_roles_audit_and_creates_tables() {
    let result = with_isolated_resources_schema(verify_resources_migration).await;
    let checks =
        result.unwrap_or_else(|error| panic!("resources migration must be verifiable: {error}"));
    for (label, passed) in &checks {
        assert!(passed, "resources migration check failed: {label}");
    }
    assert_eq!(checks.len(), 4);
}

async fn verify_resources_migration(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, manager_id) = insert_resources_tenants(&mut transaction).await?;
    let mut checks = Vec::new();

    let mut roles_accepted = true;
    for role in [
        "administrator",
        "catalog_manager",
        "materials_manager",
        "inventory_manager",
        "procurement_manager",
        "customer_manager",
        "auditor",
        "production_manager",
    ] {
        let user_id = Uuid::new_v4();
        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'test-hash')")
            .bind(user_id)
            .bind(format!("{user_id}@example.test"))
            .execute(&mut *transaction)
            .await?;
        let membership = format!(
            "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
             VALUES ('{user_id}', '{tenant_a}', FALSE, '{role}')"
        );
        let invitation = format!(
            "INSERT INTO team_invitations \
             (tenant_id, email, role_key, token_hash, created_by_user_id, expires_at) \
             VALUES ('{tenant_a}', '{role}-{user_id}@example.test', '{role}', \
             decode(md5('{user_id}') || md5('{role}'), 'hex'), '{manager_id}', \
             now() + interval '1 day')"
        );
        roles_accepted &= !constraint_rejects(&mut transaction, &membership).await?;
        roles_accepted &= !constraint_rejects(&mut transaction, &invitation).await?;
    }
    checks.push(("all roles accepted".to_owned(), roles_accepted));

    let mut audit_accepted = true;
    for action in PREVIOUS_AUDIT_ACTIONS
        .iter()
        .chain(RESOURCES_AUDIT_ACTIONS.iter())
    {
        let statement = format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', '{manager_id}', '{action}', 'membership', gen_random_uuid())"
        );
        audit_accepted &= !constraint_rejects(&mut transaction, &statement).await?;
    }
    for entity_type in PREVIOUS_AUDIT_ENTITY_TYPES
        .iter()
        .chain(RESOURCES_AUDIT_ENTITY_TYPES.iter())
    {
        let statement = format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', '{manager_id}', 'team.member.removed', '{entity_type}', \
             gen_random_uuid())"
        );
        audit_accepted &= !constraint_rejects(&mut transaction, &statement).await?;
    }
    let unknown_action = format!(
        "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
         VALUES ('{tenant_a}', '{manager_id}', 'resources.unknown', 'machine', gen_random_uuid())"
    );
    audit_accepted &= constraint_rejects(&mut transaction, &unknown_action).await?;
    checks.push(("audit actions and entity types".to_owned(), audit_accepted));

    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables \
         WHERE table_schema = current_schema() AND table_name LIKE 'resources\\_%' \
         ORDER BY table_name",
    )
    .fetch_all(&mut *transaction)
    .await?;
    checks.push((
        format!("resources tables: {tables:?}"),
        tables
            == [
                "resources_employees",
                "resources_job_functions",
                "resources_labor_rates",
                "resources_machine_rates",
                "resources_machines",
                "resources_work_centers",
            ],
    ));

    let indexes: Vec<String> = sqlx::query_scalar(
        "SELECT indexname::text FROM pg_indexes \
         WHERE schemaname = current_schema() AND tablename LIKE 'resources\\_%'",
    )
    .fetch_all(&mut *transaction)
    .await?;
    let expected_indexes = [
        "resources_work_centers_tenant_code_unique",
        "resources_machines_tenant_code_unique",
        "resources_job_functions_tenant_name_unique",
        "resources_employees_tenant_registration_unique",
        "resources_labor_rates_active_start_unique",
        "resources_machine_rates_active_start_unique",
    ];
    checks.push((
        format!("resources unique indexes: {indexes:?}"),
        expected_indexes
            .iter()
            .all(|index| indexes.iter().any(|actual| actual == index)),
    ));
    transaction.rollback().await?;
    Ok(checks)
}

/// Executa cada comando num savepoint e devolve `(rótulo, recusado)`.
async fn resources_rejections(
    transaction: &mut Transaction<'_, Postgres>,
    statements: Vec<(&str, String)>,
) -> TestResult<Vec<(String, bool)>> {
    let mut checks = Vec::new();
    for (label, statement) in statements {
        checks.push((
            label.to_owned(),
            constraint_rejects(transaction, &statement).await?,
        ));
    }
    Ok(checks)
}

fn assert_resources_checks(result: TestResult<Vec<(String, bool)>>, expected: usize) {
    let checks = result.unwrap_or_else(|error| panic!("resources constraints must run: {error}"));
    for (label, passed) in &checks {
        assert!(passed, "resources constraint check failed: {label}");
    }
    assert_eq!(checks.len(), expected);
}

#[tokio::test]
async fn resources_work_center_and_machine_constraints_enforce_tenant_scope_and_codes() {
    let result = with_isolated_resources_schema(verify_work_center_and_machine_constraints).await;
    assert_resources_checks(result, 11);
}

async fn verify_work_center_and_machine_constraints(
    database: PgPool,
) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, tenant_b, _user_id) = insert_resources_tenants(&mut transaction).await?;
    let center_a = Uuid::new_v4();
    let center_b = Uuid::new_v4();
    for (center_id, tenant_id) in [(center_a, tenant_a), (center_b, tenant_b)] {
        sqlx::query(
            "INSERT INTO resources_work_centers (id, tenant_id, name, code, status) \
             VALUES ($1, $2, 'Costura', 'COST', 'active')",
        )
        .bind(center_id)
        .bind(tenant_id)
        .execute(&mut *transaction)
        .await?;
    }
    sqlx::query(
        "INSERT INTO resources_machines (id, tenant_id, work_center_id, name, code, status) \
         VALUES ($1, $2, $3, 'Reta', 'RETA-01', 'active')",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_a)
    .bind(center_a)
    .execute(&mut *transaction)
    .await?;

    let center = |name: &str, code: &str, description: &str, status: &str| {
        format!(
            "INSERT INTO resources_work_centers (id, tenant_id, name, code, description, status) \
             VALUES (gen_random_uuid(), '{tenant_a}', '{name}', '{code}', {description}, '{status}')"
        )
    };
    let long_name = "N".repeat(101);
    let long_description = format!("'{}'", "d".repeat(501));
    let mut checks = resources_rejections(
        &mut transaction,
        vec![
            (
                "work center code duplicated ignoring case",
                center("Outra", "cost", "NULL", "active"),
            ),
            ("work center empty name", center("  ", "CORT", "NULL", "active")),
            ("work center 101-char name", center(&long_name, "CORT", "NULL", "active")),
            (
                "work center 501-char description",
                center("Corte", "CORT", &long_description, "active"),
            ),
            (
                "work center unknown status",
                center("Corte", "CORT", "NULL", "archived"),
            ),
            (
                "work center code with surrounding spaces",
                center("Corte", " CORT", "NULL", "active"),
            ),
            (
                "machine referencing another tenant's work center",
                format!(
                    "INSERT INTO resources_machines \
                     (id, tenant_id, work_center_id, name, code, status) \
                     VALUES (gen_random_uuid(), '{tenant_a}', '{center_b}', 'Reta', 'RETA-02', 'active')"
                ),
            ),
            (
                "machine code duplicated ignoring case",
                format!(
                    "INSERT INTO resources_machines \
                     (id, tenant_id, work_center_id, name, code, status) \
                     VALUES (gen_random_uuid(), '{tenant_a}', '{center_a}', 'Reta', 'reta-01', 'active')"
                ),
            ),
            (
                "machine 31-char code",
                format!(
                    "INSERT INTO resources_machines \
                     (id, tenant_id, work_center_id, name, code, status) \
                     VALUES (gen_random_uuid(), '{tenant_a}', '{center_a}', 'Reta', '{}', 'active')",
                    "C".repeat(31)
                ),
            ),
        ],
    )
    .await?;
    let same_code_other_tenant = format!(
        "INSERT INTO resources_work_centers (id, tenant_id, name, code, status) \
         VALUES (gen_random_uuid(), '{tenant_b}', 'Corte', 'CORT', 'active')"
    );
    checks.push((
        "same code accepted in another tenant".to_owned(),
        !constraint_rejects(&mut transaction, &same_code_other_tenant).await?,
    ));
    let delete_referenced_center =
        format!("DELETE FROM resources_work_centers WHERE id = '{center_a}'");
    checks.push((
        "work center referenced by a machine cannot be deleted".to_owned(),
        constraint_rejects(&mut transaction, &delete_referenced_center).await?,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn resources_job_function_and_employee_constraints_enforce_tenant_scope_and_uniqueness() {
    let result = with_isolated_resources_schema(verify_job_function_and_employee_constraints).await;
    assert_resources_checks(result, 7);
}

async fn verify_job_function_and_employee_constraints(
    database: PgPool,
) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, tenant_b, _user_id) = insert_resources_tenants(&mut transaction).await?;
    let function_a = Uuid::new_v4();
    let function_b = Uuid::new_v4();
    for (function_id, tenant_id) in [(function_a, tenant_a), (function_b, tenant_b)] {
        sqlx::query(
            "INSERT INTO resources_job_functions (id, tenant_id, name, status) \
             VALUES ($1, $2, 'Costureira', 'active')",
        )
        .bind(function_id)
        .bind(tenant_id)
        .execute(&mut *transaction)
        .await?;
    }
    sqlx::query(
        "INSERT INTO resources_employees (id, tenant_id, job_function_id, name, registration_code, status) \
         VALUES ($1, $2, $3, 'Ana Souza', 'M-001', 'active')",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_a)
    .bind(function_a)
    .execute(&mut *transaction)
    .await?;
    let employee = |function: Uuid, name: &str, registration: &str| {
        format!(
            "INSERT INTO resources_employees \
             (id, tenant_id, job_function_id, name, registration_code, status) \
             VALUES (gen_random_uuid(), '{tenant_a}', '{function}', '{name}', {registration}, 'active')"
        )
    };
    let mut checks = resources_rejections(
        &mut transaction,
        vec![
            (
                "job function name duplicated ignoring case",
                format!(
                    "INSERT INTO resources_job_functions (id, tenant_id, name, status) \
                     VALUES (gen_random_uuid(), '{tenant_a}', 'COSTUREIRA', 'active')"
                ),
            ),
            (
                "registration code duplicated ignoring case",
                employee(function_a, "Bia", "'m-001'"),
            ),
            (
                "employee referencing another tenant's job function",
                employee(function_b, "Caio", "NULL"),
            ),
            (
                "employee 201-char name",
                employee(function_a, &"N".repeat(201), "NULL"),
            ),
            (
                "registration code with surrounding spaces",
                employee(function_a, "Duda", "' M-002 '"),
            ),
        ],
    )
    .await?;
    let without_registration = employee(function_a, "Sem matrícula", "NULL");
    let mut accepted = true;
    for _ in 0..2 {
        accepted &= !constraint_rejects(&mut transaction, &without_registration).await?;
    }
    checks.push((
        "several employees without registration code".to_owned(),
        accepted,
    ));
    let delete_referenced_function =
        format!("DELETE FROM resources_job_functions WHERE id = '{function_a}'");
    checks.push((
        "job function referenced by an employee cannot be deleted".to_owned(),
        constraint_rejects(&mut transaction, &delete_referenced_function).await?,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn resources_rate_constraints_keep_rates_immutable_and_non_overlapping() {
    let result = with_isolated_resources_schema(verify_rate_constraints).await;
    assert_resources_checks(result, 24);
}

async fn verify_rate_constraints(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let center_a = Uuid::new_v4();
    let center_b = Uuid::new_v4();
    for (center_id, tenant_id) in [(center_a, tenant_a), (center_b, tenant_b)] {
        sqlx::query(
            "INSERT INTO resources_work_centers (id, tenant_id, name, code, status) \
             VALUES ($1, $2, 'Costura', 'COST', 'active')",
        )
        .bind(center_id)
        .bind(tenant_id)
        .execute(&mut *transaction)
        .await?;
    }
    let machine_a = Uuid::new_v4();
    let machine_b = Uuid::new_v4();
    for (machine_id, tenant_id, center_id) in [
        (machine_a, tenant_a, center_a),
        (machine_b, tenant_b, center_b),
    ] {
        sqlx::query(
            "INSERT INTO resources_machines (id, tenant_id, work_center_id, name, code, status) \
             VALUES ($1, $2, $3, 'Reta', 'RETA-01', 'active')",
        )
        .bind(machine_id)
        .bind(tenant_id)
        .bind(center_id)
        .execute(&mut *transaction)
        .await?;
    }
    let labor_rate = Uuid::new_v4();
    let labor_key = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO resources_labor_rates \
         (id, tenant_id, work_center_id, hourly_rate, effective_from, idempotency_key, \
          created_by_user_id) VALUES ($1, $2, $3, 18.5, DATE '2027-01-01', $4, $5)",
    )
    .bind(labor_rate)
    .bind(tenant_a)
    .bind(center_a)
    .bind(labor_key)
    .bind(user_id)
    .execute(&mut *transaction)
    .await?;
    let machine_rate = Uuid::new_v4();
    let machine_key = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO resources_machine_rates \
         (id, tenant_id, machine_id, depreciation_per_hour, energy_per_hour, \
          maintenance_per_hour, hourly_rate, effective_from, idempotency_key, \
          created_by_user_id) VALUES ($1, $2, $3, 5, 4, 3, 12, DATE '2027-01-01', $4, $5)",
    )
    .bind(machine_rate)
    .bind(tenant_a)
    .bind(machine_a)
    .bind(machine_key)
    .bind(user_id)
    .execute(&mut *transaction)
    .await?;

    let labor = |center: Uuid, rate: &str, start: &str, key: &str, cancelled: &str| {
        format!(
            "INSERT INTO resources_labor_rates \
             (id, tenant_id, work_center_id, hourly_rate, effective_from, idempotency_key, \
              created_by_user_id, cancelled_at, cancelled_by_user_id) \
             VALUES (gen_random_uuid(), '{tenant_a}', '{center}', {rate}, DATE '{start}', {key}, \
              '{user_id}', {cancelled})"
        )
    };
    let machine = |machine: Uuid, parts: &str, total: &str, start: &str, key: &str| {
        format!(
            "INSERT INTO resources_machine_rates \
             (id, tenant_id, machine_id, depreciation_per_hour, energy_per_hour, \
              maintenance_per_hour, hourly_rate, effective_from, idempotency_key, \
              created_by_user_id) \
             VALUES (gen_random_uuid(), '{tenant_a}', '{machine}', {parts}, {total}, \
              DATE '{start}', {key}, '{user_id}')"
        )
    };
    let new_key = "gen_random_uuid()";
    let labor_key_sql = format!("'{labor_key}'");
    let machine_key_sql = format!("'{machine_key}'");
    let mut checks = resources_rejections(
        &mut transaction,
        vec![
            (
                "labor rate with an active start already in use",
                labor(center_a, "20", "2027-01-01", new_key, "NULL, NULL"),
            ),
            (
                "negative labor rate",
                labor(center_a, "-1", "2027-02-01", new_key, "NULL, NULL"),
            ),
            (
                "labor rate repeating an idempotency key",
                labor(center_a, "20", "2027-02-01", &labor_key_sql, "NULL, NULL"),
            ),
            (
                "labor rate cancelled without author",
                labor(center_a, "20", "2027-02-01", new_key, "now(), NULL"),
            ),
            (
                "labor rate referencing another tenant's work center",
                labor(center_b, "20", "2027-02-01", new_key, "NULL, NULL"),
            ),
            (
                "labor rate value cannot change",
                format!(
                    "UPDATE resources_labor_rates SET hourly_rate = 1 WHERE id = '{labor_rate}'"
                ),
            ),
            (
                "labor rate start cannot change",
                format!(
                    "UPDATE resources_labor_rates SET effective_from = DATE '2027-05-01' \
                     WHERE id = '{labor_rate}'"
                ),
            ),
            (
                "labor rate idempotency key cannot change",
                format!(
                    "UPDATE resources_labor_rates SET idempotency_key = gen_random_uuid() \
                     WHERE id = '{labor_rate}'"
                ),
            ),
            (
                "labor rate cannot be deleted directly",
                format!("DELETE FROM resources_labor_rates WHERE id = '{labor_rate}'"),
            ),
            (
                "machine rate with an active start already in use",
                machine(machine_a, "1, 1, 1", "3", "2027-01-01", new_key),
            ),
            (
                "machine rate with a negative component",
                machine(machine_a, "-1, 1, 1", "1", "2027-02-01", new_key),
            ),
            (
                "machine rate whose total differs from the components",
                machine(machine_a, "1, 1, 1", "4", "2027-02-01", new_key),
            ),
            (
                "machine rate repeating an idempotency key",
                machine(machine_a, "1, 1, 1", "3", "2027-02-01", &machine_key_sql),
            ),
            (
                "machine rate referencing another tenant's machine",
                machine(machine_b, "1, 1, 1", "3", "2027-02-01", new_key),
            ),
            (
                "machine rate component cannot change",
                format!(
                    "UPDATE resources_machine_rates SET energy_per_hour = 5, hourly_rate = 13 \
                     WHERE id = '{machine_rate}'"
                ),
            ),
            (
                "machine rate machine cannot change",
                format!(
                    "UPDATE resources_machine_rates SET machine_id = '{machine_b}' \
                     WHERE id = '{machine_rate}'"
                ),
            ),
            (
                "machine rate cannot be deleted directly",
                format!("DELETE FROM resources_machine_rates WHERE id = '{machine_rate}'"),
            ),
        ],
    )
    .await?;

    for (table, id) in [
        ("resources_labor_rates", labor_rate),
        ("resources_machine_rates", machine_rate),
    ] {
        let cancel = format!(
            "UPDATE {table} SET cancelled_at = now(), cancelled_by_user_id = '{user_id}' \
             WHERE id = '{id}'"
        );
        checks.push((
            format!("{table}: cancellation is the only allowed change"),
            sqlx::query(AssertSqlSafe(cancel))
                .execute(&mut *transaction)
                .await
                .is_ok(),
        ));
        let reverse = format!(
            "UPDATE {table} SET cancelled_at = NULL, cancelled_by_user_id = NULL WHERE id = '{id}'"
        );
        checks.push((
            format!("{table}: cancellation cannot be reversed"),
            constraint_rejects(&mut transaction, &reverse).await?,
        ));
    }
    let reuse_cancelled_labor_start = labor(center_a, "21", "2027-01-01", new_key, "NULL, NULL");
    let reuse_cancelled_machine_start = machine(machine_a, "2, 2, 2", "6", "2027-01-01", new_key);
    checks.push((
        "cancelled labor start can be reused".to_owned(),
        !constraint_rejects(&mut transaction, &reuse_cancelled_labor_start).await?,
    ));
    checks.push((
        "cancelled machine start can be reused".to_owned(),
        !constraint_rejects(&mut transaction, &reuse_cancelled_machine_start).await?,
    ));
    let delete_tenant = format!("DELETE FROM tenants WHERE id = '{tenant_a}'");
    checks.push((
        "tenant removal cascades through its rates".to_owned(),
        !constraint_rejects(&mut transaction, &delete_tenant).await?,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

const ENGINEERING_AUDIT_ACTIONS: [&str; 7] = [
    "engineering.specification_version.created",
    "engineering.specification_version.revised",
    "engineering.specification_version.copied",
    "engineering.specification_version.updated",
    "engineering.specification_version.deleted",
    "engineering.specification_version.approved",
    "engineering.specification_version.obsoleted",
];

#[tokio::test]
async fn engineering_migration_creates_tables_indexes_and_extends_audit() {
    let result = with_isolated_resources_schema(verify_engineering_migration).await;
    assert_resources_checks(result, 4);
}

async fn verify_engineering_migration(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, manager_id) = insert_resources_tenants(&mut transaction).await?;
    let mut checks = Vec::new();

    let mut audit_accepted = true;
    for action in PREVIOUS_AUDIT_ACTIONS
        .iter()
        .chain(RESOURCES_AUDIT_ACTIONS.iter())
        .chain(ENGINEERING_AUDIT_ACTIONS.iter())
    {
        let statement = format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', '{manager_id}', '{action}', 'specification_version', \
             gen_random_uuid())"
        );
        audit_accepted &= !constraint_rejects(&mut transaction, &statement).await?;
    }
    for entity_type in PREVIOUS_AUDIT_ENTITY_TYPES
        .iter()
        .chain(RESOURCES_AUDIT_ENTITY_TYPES.iter())
    {
        let statement = format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', '{manager_id}', 'team.member.removed', '{entity_type}', \
             gen_random_uuid())"
        );
        audit_accepted &= !constraint_rejects(&mut transaction, &statement).await?;
    }
    let unknown_action = format!(
        "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
         VALUES ('{tenant_a}', '{manager_id}', 'engineering.unknown', 'specification_version', \
         gen_random_uuid())"
    );
    audit_accepted &= constraint_rejects(&mut transaction, &unknown_action).await?;
    checks.push((
        "engineering audit actions and entity type".to_owned(),
        audit_accepted,
    ));

    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables \
         WHERE table_schema = current_schema() AND table_name LIKE 'engineering\\_%' \
         ORDER BY table_name",
    )
    .fetch_all(&mut *transaction)
    .await?;
    checks.push((
        format!("engineering tables: {tables:?}"),
        tables
            == [
                "engineering_creation_requests",
                "engineering_specification_items",
                "engineering_specification_operations",
                "engineering_specification_versions",
                "engineering_variant_specifications",
            ],
    ));

    let indexes: Vec<(String, String)> = sqlx::query_as(
        "SELECT indexname::text, indexdef::text FROM pg_indexes \
         WHERE schemaname = current_schema() AND tablename LIKE 'engineering\\_%'",
    )
    .fetch_all(&mut *transaction)
    .await?;
    let expected_indexes = [
        "engineering_versions_one_approved_per_variant",
        "engineering_versions_one_draft_per_variant",
        "engineering_versions_variant_number_unique",
        "engineering_versions_tenant_idempotency_unique",
        "engineering_items_tenant_material_idx",
        "engineering_items_tenant_material_unit_idx",
        "engineering_operations_tenant_work_center_idx",
        "engineering_operations_tenant_machine_idx",
    ];
    checks.push((
        format!("engineering indexes: {indexes:?}"),
        expected_indexes
            .iter()
            .all(|index| indexes.iter().any(|(actual, _)| actual == index)),
    ));
    checks.push((
        "every engineering index except the version primary key starts with tenant_id".to_owned(),
        indexes.iter().all(|(name, definition)| {
            name == "engineering_specification_versions_pkey" || definition.contains("(tenant_id")
        }),
    ));
    transaction.rollback().await?;
    Ok(checks)
}

/// Referências de Catalog, Materials e Resources de um tenant, inseridas direto no schema
/// isolado para os testes de constraint de Product Engineering.
struct EngineeringReferences {
    variant: Uuid,
    other_variant: Uuid,
    material: Uuid,
    other_material: Uuid,
    center: Uuid,
    machine: Uuid,
}

async fn insert_engineering_references(
    transaction: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
) -> TestResult<EngineeringReferences> {
    let product = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO catalog_products (id, tenant_id, name, slug) VALUES ($1, $2, 'P', $3)",
    )
    .bind(product)
    .bind(tenant_id)
    .bind(format!("p-{product}"))
    .execute(&mut **transaction)
    .await?;
    let mut variants = Vec::new();
    for size in ["M", "G"] {
        let variant = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(variant)
        .bind(tenant_id)
        .bind(product)
        .bind(format!("SKU-{variant}"))
        .bind(format!("tamanho={size}"))
        .execute(&mut **transaction)
        .await?;
        variants.push(variant);
    }
    let category = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO materials_categories (id, tenant_id, name) VALUES ($1, $2, 'Tecidos')",
    )
    .bind(category)
    .bind(tenant_id)
    .execute(&mut **transaction)
    .await?;
    let mut materials = Vec::new();
    for name in ["Malha", "Linha"] {
        let material = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO materials (id, tenant_id, category_id, name, base_unit_code, unit_dimension) \
             VALUES ($1, $2, $3, $4, 'm', 'length')",
        )
        .bind(material)
        .bind(tenant_id)
        .bind(category)
        .bind(name)
        .execute(&mut **transaction)
        .await?;
        materials.push(material);
    }
    sqlx::query(
        "INSERT INTO materials_unit_conversions \
         (tenant_id, material_id, unit_code, unit_dimension, base_unit_code) \
         VALUES ($1, $2, 'cm', 'length', 'm')",
    )
    .bind(tenant_id)
    .bind(materials[0])
    .execute(&mut **transaction)
    .await?;
    let center = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO resources_work_centers (id, tenant_id, name, code, status) \
         VALUES ($1, $2, 'Costura', 'COST', 'active')",
    )
    .bind(center)
    .bind(tenant_id)
    .execute(&mut **transaction)
    .await?;
    let machine = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO resources_machines (id, tenant_id, work_center_id, name, code, status) \
         VALUES ($1, $2, $3, 'Reta', 'RETA-01', 'active')",
    )
    .bind(machine)
    .bind(tenant_id)
    .bind(center)
    .execute(&mut **transaction)
    .await?;
    Ok(EngineeringReferences {
        variant: variants[0],
        other_variant: variants[1],
        material: materials[0],
        other_material: materials[1],
        center,
        machine,
    })
}

/// Variante, centro de trabalho e máquina de um tenant sem insumos: `(variant, center, machine)`.
async fn insert_engineering_tenant_without_materials(
    transaction: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
) -> TestResult<(Uuid, Uuid, Uuid)> {
    let product = Uuid::new_v4();
    let variant = Uuid::new_v4();
    let center = Uuid::new_v4();
    let machine = Uuid::new_v4();
    for statement in [
        format!(
            "INSERT INTO catalog_products (id, tenant_id, name, slug) \
             VALUES ('{product}', '{tenant_id}', 'P', 'p-{product}')"
        ),
        format!(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) \
             VALUES ('{variant}', '{tenant_id}', '{product}', 'SKU-{variant}', 'tamanho=M')"
        ),
        format!(
            "INSERT INTO resources_work_centers (id, tenant_id, name, code, status) \
             VALUES ('{center}', '{tenant_id}', 'Costura', 'COST', 'active')"
        ),
        format!(
            "INSERT INTO resources_machines (id, tenant_id, work_center_id, name, code, status) \
             VALUES ('{machine}', '{tenant_id}', '{center}', 'Reta', 'RETA-01', 'active')"
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut **transaction)
            .await?;
    }
    Ok((variant, center, machine))
}

/// Insere cabeçalho (se preciso) e uma versão com o estado pedido.
async fn insert_engineering_version(
    transaction: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    variant_id: Uuid,
    number: i32,
    status: &str,
    user_id: Uuid,
) -> TestResult<Uuid> {
    sqlx::query(
        "INSERT INTO engineering_variant_specifications (tenant_id, variant_id) VALUES ($1, $2) \
         ON CONFLICT DO NOTHING",
    )
    .bind(tenant_id)
    .bind(variant_id)
    .execute(&mut **transaction)
    .await?;
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO engineering_specification_versions \
         (id, tenant_id, variant_id, version_number, status, origin, creation_idempotency_key, \
          created_by) \
         VALUES ($1, $2, $3, $4, 'draft', 'empty', gen_random_uuid(), $5)",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(variant_id)
    .bind(number)
    .bind(user_id)
    .execute(&mut **transaction)
    .await?;
    if status != "draft" {
        sqlx::query(
            "UPDATE engineering_specification_versions \
             SET status = 'approved', approved_by = $2, approved_at = now() WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut **transaction)
        .await?;
    }
    if status == "obsolete" {
        sqlx::query(
            "UPDATE engineering_specification_versions \
             SET status = 'obsolete', obsoleted_by = $2, obsoleted_at = now() WHERE id = $1",
        )
        .bind(id)
        .bind(user_id)
        .execute(&mut **transaction)
        .await?;
    }
    Ok(id)
}

#[tokio::test]
async fn engineering_constraints_enforce_versions_tenant_scope_and_immutability() {
    let result = with_isolated_resources_schema(verify_engineering_constraints).await;
    assert_resources_checks(result, 32);
}

async fn verify_engineering_constraints(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, tenant_b, user) = insert_resources_tenants(&mut transaction).await?;
    let a = insert_engineering_references(&mut transaction, tenant_a).await?;
    let b = insert_engineering_references(&mut transaction, tenant_b).await?;

    let approved =
        insert_engineering_version(&mut transaction, tenant_a, a.variant, 1, "approved", user)
            .await?;
    let draft =
        insert_engineering_version(&mut transaction, tenant_a, a.variant, 2, "draft", user).await?;
    let item = |version: Uuid, material: Uuid, position: i32, quantity: &str, unit: &str| {
        format!(
            "INSERT INTO engineering_specification_items \
             (tenant_id, version_id, material_id, position, kind, quantity, unit_code, \
              base_unit_code, base_quantity, planned_loss_percent) \
             VALUES ('{tenant_a}', '{version}', '{material}', {position}, 'direct_material', \
             {quantity}, '{unit}', 'm', 1, 0)"
        )
    };
    let operation = |version: Uuid, sequence: i32, center: Uuid, machine: &str, times: &str| {
        format!(
            "INSERT INTO engineering_specification_operations \
             (tenant_id, version_id, sequence, name, work_center_id, machine_id, setup_minutes, \
              run_minutes_per_unit) \
             VALUES ('{tenant_a}', '{version}', {sequence}, 'Costura', '{center}', {machine}, \
             {times})"
        )
    };
    // Conteúdo válido do rascunho e da versão aprovada (inserido antes de aprovar não é
    // possível aqui; a versão aprovada recebe conteúdo pelo caminho permitido: rascunho).
    for statement in [
        item(draft, a.material, 1, "1.25", "m"),
        operation(draft, 10, a.center, &format!("'{}'", a.machine), "10, 1.5"),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    let mut checks = resources_rejections(
        &mut transaction,
        vec![
            (
                "second draft of the same variant",
                format!(
                    "INSERT INTO engineering_specification_versions \
                     (id, tenant_id, variant_id, version_number, status, origin, \
                      creation_idempotency_key, created_by) \
                     VALUES (gen_random_uuid(), '{tenant_a}', '{}', 3, 'draft', 'empty', \
                     gen_random_uuid(), '{user}')",
                    a.variant
                ),
            ),
            (
                "repeated version number of the same variant",
                format!(
                    "INSERT INTO engineering_specification_versions \
                     (id, tenant_id, variant_id, version_number, status, origin, \
                      creation_idempotency_key, created_by) \
                     VALUES (gen_random_uuid(), '{tenant_a}', '{}', 1, 'obsolete', 'empty', \
                     gen_random_uuid(), '{user}')",
                    a.variant
                ),
            ),
            (
                "second approved version of the same variant",
                format!(
                    "UPDATE engineering_specification_versions \
                     SET status = 'approved', approved_by = '{user}', approved_at = now() \
                     WHERE id = '{draft}'"
                ),
            ),
            (
                "version of a variant of another tenant",
                format!(
                    "INSERT INTO engineering_variant_specifications (tenant_id, variant_id) \
                     VALUES ('{tenant_a}', '{}')",
                    b.variant
                ),
            ),
            (
                "empty origin with a source version",
                format!(
                    "UPDATE engineering_specification_versions SET source_version_id = '{approved}' \
                     WHERE id = '{draft}'"
                ),
            ),
            ("repeated material in the version", item(draft, a.material, 2, "2", "m")),
            ("repeated item position", item(draft, a.other_material, 1, "2", "m")),
            ("zero quantity", item(draft, a.other_material, 2, "0", "m")),
            (
                "planned loss of 100",
                item(draft, a.other_material, 2, "1", "m").replace(", 0)", ", 100)"),
            ),
            (
                "unknown item kind",
                item(draft, a.other_material, 2, "1", "m").replace("'direct_material'", "'shipping'"),
            ),
            (
                "unit not enabled for the material",
                item(draft, a.other_material, 2, "1", "cm"),
            ),
            (
                "material of another tenant",
                item(draft, b.material, 2, "1", "m"),
            ),
            (
                "repeated operation sequence",
                operation(draft, 10, a.center, "NULL", "5, 0"),
            ),
            (
                "operation with both times zero",
                operation(draft, 20, a.center, "NULL", "0, 0"),
            ),
            (
                "work center of another tenant",
                operation(draft, 20, b.center, "NULL", "5, 0"),
            ),
            (
                "machine of another tenant",
                operation(draft, 20, a.center, &format!("'{}'", b.machine), "5, 0"),
            ),
            (
                "item added to an approved version",
                item(approved, a.material, 1, "1", "m"),
            ),
            (
                "operation added to an approved version",
                operation(approved, 10, a.center, "NULL", "5, 0"),
            ),
            (
                "notes changed in an approved version",
                format!(
                    "UPDATE engineering_specification_versions SET notes = 'x' \
                     WHERE id = '{approved}'"
                ),
            ),
            (
                "revision changed in an approved version",
                format!(
                    "UPDATE engineering_specification_versions SET revision = 5 \
                     WHERE id = '{approved}'"
                ),
            ),
            (
                "approved version deleted directly",
                format!("DELETE FROM engineering_specification_versions WHERE id = '{approved}'"),
            ),
            (
                "draft moved back from approved",
                format!(
                    "UPDATE engineering_specification_versions \
                     SET status = 'draft', approved_by = NULL, approved_at = NULL \
                     WHERE id = '{approved}'"
                ),
            ),
            (
                "referenced variant deleted",
                format!("DELETE FROM catalog_variants WHERE id = '{}'", a.variant),
            ),
            (
                "referenced material deleted",
                format!("DELETE FROM materials WHERE id = '{}'", a.material),
            ),
            (
                "referenced work center deleted",
                format!("DELETE FROM resources_work_centers WHERE id = '{}'", a.center),
            ),
            (
                "referenced machine deleted",
                format!("DELETE FROM resources_machines WHERE id = '{}'", a.machine),
            ),
        ],
    )
    .await?;

    // Conversão usada por item não pode ser removida.
    let draft_g = insert_engineering_version(
        &mut transaction,
        tenant_a,
        a.other_variant,
        1,
        "draft",
        user,
    )
    .await?;
    sqlx::query(AssertSqlSafe(item(draft_g, a.material, 1, "150", "cm")))
        .execute(&mut *transaction)
        .await?;
    checks.push((
        "referenced conversion deleted".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!(
                "DELETE FROM materials_unit_conversions \
                 WHERE material_id = '{}' AND unit_code = 'cm'",
                a.material
            ),
        )
        .await?,
    ));

    // Versão obsoleta não volta a aprovada; aprovar em outra variante é aceito.
    sqlx::query(AssertSqlSafe(format!(
        "UPDATE engineering_specification_versions \
         SET status = 'obsolete', obsoleted_by = '{user}', obsoleted_at = now() \
         WHERE id = '{approved}'"
    )))
    .execute(&mut *transaction)
    .await?;
    checks.push((
        "obsolete version approved again".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!(
                "UPDATE engineering_specification_versions \
                 SET status = 'approved', obsoleted_by = NULL, obsoleted_at = NULL \
                 WHERE id = '{approved}'"
            ),
        )
        .await?,
    ));
    checks.push((
        "approved version of another variant accepted".to_owned(),
        !constraint_rejects(
            &mut transaction,
            &format!(
                "UPDATE engineering_specification_versions \
                 SET status = 'approved', approved_by = '{user}', approved_at = now() \
                 WHERE id = '{draft_g}'"
            ),
        )
        .await?,
    ));

    // Exclusão de rascunho de origem deixa a origem nula na cópia aprovada.
    // A variante M já tem rascunho (número 2): ele é a origem da cópia aprovada em G.
    let copy = Uuid::new_v4();
    for statement in [
        format!(
            "UPDATE engineering_specification_versions \
             SET status = 'approved', approved_by = '{user}', approved_at = now() \
             WHERE id = '{draft_g}'"
        ),
        format!(
            "INSERT INTO engineering_specification_versions \
             (id, tenant_id, variant_id, version_number, status, origin, source_version_id, \
              creation_idempotency_key, created_by) \
             VALUES ('{copy}', '{tenant_a}', '{}', 2, 'draft', 'copy', '{draft}', \
             gen_random_uuid(), '{user}')",
            a.other_variant
        ),
        format!(
            "UPDATE engineering_specification_versions SET status = 'obsolete', \
             obsoleted_by = '{user}', obsoleted_at = now() WHERE id = '{draft_g}'"
        ),
        format!(
            "UPDATE engineering_specification_versions \
             SET status = 'approved', approved_by = '{user}', approved_at = now() \
             WHERE id = '{copy}'"
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    checks.push((
        "source draft deleted".to_owned(),
        !constraint_rejects(
            &mut transaction,
            &format!("DELETE FROM engineering_specification_versions WHERE id = '{draft}'"),
        )
        .await?,
    ));
    sqlx::query(AssertSqlSafe(format!(
        "DELETE FROM engineering_specification_versions WHERE id = '{draft}'"
    )))
    .execute(&mut *transaction)
    .await?;
    let source: Option<Uuid> = sqlx::query_scalar(
        "SELECT source_version_id FROM engineering_specification_versions WHERE id = $1",
    )
    .bind(copy)
    .fetch_one(&mut *transaction)
    .await?;
    checks.push((
        "approved copy keeps origin with null source".to_owned(),
        source.is_none(),
    ));

    // Remoção do tenant inteiro: as tabelas de Engineering não podem bloquear a cascata. A
    // cascata com insumos é coberta por
    // `tenant_removal_cascades_through_materials_inventory_procurement_and_engineering`.
    let tenant_c = Uuid::new_v4();
    sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Engineering c', $2)")
        .bind(tenant_c)
        .bind(format!("engineering-c-{tenant_c}"))
        .execute(&mut *transaction)
        .await?;
    let c = insert_engineering_tenant_without_materials(&mut transaction, tenant_c).await?;
    let obsolete_c =
        insert_engineering_version(&mut transaction, tenant_c, c.0, 1, "draft", user).await?;
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO engineering_specification_operations \
         (tenant_id, version_id, sequence, name, work_center_id, machine_id, setup_minutes, \
          run_minutes_per_unit) \
         VALUES ('{tenant_c}', '{obsolete_c}', 10, 'Costura', '{}', '{}', 10, 1.5)",
        c.1, c.2
    )))
    .execute(&mut *transaction)
    .await?;
    for statement in [
        format!(
            "UPDATE engineering_specification_versions \
             SET status = 'approved', approved_by = '{user}', approved_at = now() \
             WHERE id = '{obsolete_c}'"
        ),
        format!(
            "UPDATE engineering_specification_versions SET status = 'obsolete', \
             obsoleted_by = '{user}', obsoleted_at = now() WHERE id = '{obsolete_c}'"
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    let approved_c = Uuid::new_v4();
    for statement in [
        format!(
            "INSERT INTO engineering_specification_versions \
             (id, tenant_id, variant_id, version_number, status, origin, source_version_id, \
              creation_idempotency_key, created_by) \
             VALUES ('{approved_c}', '{tenant_c}', '{}', 2, 'draft', 'revision', \
             '{obsolete_c}', gen_random_uuid(), '{user}')",
            c.0
        ),
        format!(
            "INSERT INTO engineering_creation_requests \
             (tenant_id, idempotency_key, variant_id, version_id) \
             VALUES ('{tenant_c}', gen_random_uuid(), '{}', '{approved_c}')",
            c.0
        ),
        format!(
            "INSERT INTO engineering_specification_operations \
             (tenant_id, version_id, sequence, name, work_center_id, machine_id, setup_minutes, \
              run_minutes_per_unit) \
             VALUES ('{tenant_c}', '{approved_c}', 10, 'Costura', '{}', '{}', 10, 1.5)",
            c.1, c.2
        ),
        format!(
            "UPDATE engineering_specification_versions \
             SET status = 'approved', approved_by = '{user}', approved_at = now() \
             WHERE id = '{approved_c}'"
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    let delete_tenant = format!("DELETE FROM tenants WHERE id = '{tenant_c}'");
    checks.push((
        "tenant removal cascades through approved versions".to_owned(),
        !constraint_rejects(&mut transaction, &delete_tenant).await?,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

/// Remover um tenant apaga em cascata insumos, estoque de insumos, compras e fichas técnicas
/// que os usam, sem permitir a remoção isolada de um insumo, categoria ou conversão em uso.
#[tokio::test]
async fn tenant_removal_cascades_through_materials_inventory_procurement_and_engineering() {
    let _ = dotenvy::dotenv();
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let admin_database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    let schema = format!("tenant_removal_test_{}", Uuid::new_v4().simple());
    sqlx::query(AssertSqlSafe(format!("CREATE SCHEMA \"{schema}\"")))
        .execute(&admin_database)
        .await
        .unwrap_or_else(|_| panic!("isolated tenant removal schema must be created"));
    let options = PgConnectOptions::from_str(&database_url)
        .unwrap_or_else(|_| panic!("test database URL must be valid"))
        .options([("search_path", schema.as_str())]);
    let database = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap_or_else(|_| panic!("isolated tenant removal connection must be available"));

    let checks = verify_tenant_removal_with_materials(&database).await;
    database.close().await;
    sqlx::query(AssertSqlSafe(format!("DROP SCHEMA \"{schema}\" CASCADE")))
        .execute(&admin_database)
        .await
        .unwrap_or_else(|_| panic!("isolated tenant removal schema must be removed"));
    admin_database.close().await;

    let checks = checks.unwrap_or_else(|error| panic!("tenant removal must be checkable: {error}"));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, passed)| !passed)
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(
        failed.is_empty(),
        "tenant removal checks failed: {failed:?}"
    );
    assert_eq!(checks.len(), 5);
}

async fn verify_tenant_removal_with_materials(
    database: &PgPool,
) -> TestResult<Vec<(String, bool)>> {
    run_migrations(database).await?;
    let mut transaction = database.begin().await?;
    let tenant = Uuid::new_v4();
    let user = Uuid::new_v4();
    sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Removal', $2)")
        .bind(tenant)
        .bind(format!("removal-{tenant}"))
        .execute(&mut *transaction)
        .await?;
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'test-hash')")
        .bind(user)
        .bind(format!("{user}@example.test"))
        .execute(&mut *transaction)
        .await?;
    let references = insert_engineering_references(&mut transaction, tenant).await?;
    let material = references.material;
    let category: Uuid = sqlx::query_scalar("SELECT category_id FROM materials WHERE id = $1")
        .bind(material)
        .fetch_one(&mut *transaction)
        .await?;
    let location: Uuid =
        sqlx::query_scalar("SELECT id FROM inventory_locations WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&mut *transaction)
            .await?;
    let supplier = Uuid::new_v4();
    let order = Uuid::new_v4();
    let order_item = Uuid::new_v4();
    let receipt = Uuid::new_v4();
    let movement = Uuid::new_v4();
    let version = insert_engineering_version(
        &mut transaction,
        tenant,
        references.variant,
        1,
        "draft",
        user,
    )
    .await?;
    for statement in [
        format!(
            "INSERT INTO inventory_material_stock_movements \
             (id, tenant_id, location_id, material_id, movement_type, quantity_delta, \
              input_quantity, unit_code, reason_key, idempotency_key, balance_after, actor_user_id) \
             VALUES ('{movement}', '{tenant}', '{location}', '{material}', 'inbound', 2, 200, \
             'cm', 'purchase_receipt', gen_random_uuid(), 2, '{user}')"
        ),
        format!(
            "INSERT INTO inventory_material_stock_balances \
             (tenant_id, location_id, material_id, quantity) \
             VALUES ('{tenant}', '{location}', '{material}', 2)"
        ),
        format!(
            "INSERT INTO inventory_material_low_stock_thresholds \
             (tenant_id, material_id, threshold_quantity) VALUES ('{tenant}', '{material}', 1)"
        ),
        format!(
            "INSERT INTO procurement_suppliers (id, tenant_id, name) \
             VALUES ('{supplier}', '{tenant}', 'Fornecedor')"
        ),
        format!(
            "INSERT INTO procurement_purchase_orders \
             (id, tenant_id, supplier_id, subtotal, freight, discount, additional_costs, total, \
              created_by) \
             VALUES ('{order}', '{tenant}', '{supplier}', 10, 0, 0, 0, 10, '{user}')"
        ),
        format!(
            "INSERT INTO procurement_purchase_order_items \
             (id, tenant_id, purchase_order_id, material_id, unit_code, ordered_quantity, unit_cost) \
             VALUES ('{order_item}', '{tenant}', '{order}', '{material}', 'cm', 200, 0.05)"
        ),
        format!(
            "INSERT INTO procurement_receipts \
             (id, tenant_id, purchase_order_id, idempotency_key, order_status_after, actor_user_id) \
             VALUES ('{receipt}', '{tenant}', '{order}', gen_random_uuid(), 'received', '{user}')"
        ),
        format!(
            "INSERT INTO procurement_receipt_items \
             (tenant_id, receipt_id, purchase_order_item_id, quantity, inventory_movement_id) \
             VALUES ('{tenant}', '{receipt}', '{order_item}', 200, '{movement}')"
        ),
        format!(
            "INSERT INTO engineering_specification_items \
             (tenant_id, version_id, material_id, position, kind, quantity, unit_code, \
              base_unit_code, base_quantity, planned_loss_percent) \
             VALUES ('{tenant}', '{version}', '{material}', 1, 'direct_material', 150, 'cm', \
             'm', 1.5, 5)"
        ),
        format!(
            "INSERT INTO engineering_specification_operations \
             (tenant_id, version_id, sequence, name, work_center_id, machine_id, setup_minutes, \
              run_minutes_per_unit) \
             VALUES ('{tenant}', '{version}', 10, 'Costura', '{}', '{}', 10, 1.5)",
            references.center, references.machine
        ),
        format!(
            "UPDATE engineering_specification_versions \
             SET status = 'approved', approved_by = '{user}', approved_at = now() \
             WHERE id = '{version}'"
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }

    let mut checks = Vec::new();
    checks.push((
        "material in use cannot be removed on its own".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!("DELETE FROM materials WHERE id = '{material}'"),
        )
        .await?,
    ));
    checks.push((
        "category in use cannot be removed on its own".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!("DELETE FROM materials_categories WHERE id = '{category}'"),
        )
        .await?,
    ));
    checks.push((
        "conversion in use cannot be removed on its own".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!(
                "DELETE FROM materials_unit_conversions \
                 WHERE material_id = '{material}' AND unit_code = 'cm'"
            ),
        )
        .await?,
    ));
    let delete_tenant = format!("DELETE FROM tenants WHERE id = '{tenant}'");
    let removed = sqlx::query(AssertSqlSafe(delete_tenant))
        .execute(&mut *transaction)
        .await
        .is_ok();
    checks.push((
        "tenant removal cascades through materials, stock, purchases and engineering".to_owned(),
        removed,
    ));
    if !removed {
        checks.push(("no tenant rows remain after removal".to_owned(), false));
        transaction.rollback().await?;
        return Ok(checks);
    }
    let mut remaining = 0_i64;
    for table in [
        "materials_categories",
        "materials",
        "materials_unit_conversions",
        "inventory_material_stock_movements",
        "inventory_material_stock_balances",
        "inventory_material_low_stock_thresholds",
        "procurement_suppliers",
        "procurement_purchase_orders",
        "procurement_purchase_order_items",
        "procurement_receipts",
        "procurement_receipt_items",
        "engineering_specification_versions",
        "engineering_specification_items",
    ] {
        let count: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT count(*) FROM {table} WHERE tenant_id = '{tenant}'"
        )))
        .fetch_one(&mut *transaction)
        .await?;
        remaining += count;
    }
    checks.push((
        "no tenant rows remain after removal".to_owned(),
        remaining == 0,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

// --- Costing (Ciclo 19, ADR-022, migration 0025) ---

const COSTING_AUDIT_ACTIONS: [&str; 3] = [
    "costing.overhead_rate.created",
    "costing.overhead_rate.cancelled",
    "costing.standard_cost.fixed",
];

const COSTING_AUDIT_ENTITY_TYPES: [&str; 2] = ["overhead_rate", "standard_cost"];

/// Referências de um tenant para os testes de constraint de Costing, inseridas direto no
/// schema isolado: variante com versão aprovada, material, centro, máquina, taxas de mão de
/// obra e de máquina e uma taxa de overhead.
struct CostingReferences {
    variant: Uuid,
    other_variant: Uuid,
    version: Uuid,
    material: Uuid,
    other_material: Uuid,
    center: Uuid,
    machine: Uuid,
    labor_rate: Uuid,
    machine_rate: Uuid,
    overhead_rate: Uuid,
}

async fn insert_costing_references(
    transaction: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    user_id: Uuid,
) -> TestResult<CostingReferences> {
    let engineering = insert_engineering_references(transaction, tenant_id).await?;
    let version = insert_engineering_version(
        transaction,
        tenant_id,
        engineering.variant,
        1,
        "approved",
        user_id,
    )
    .await?;
    let labor_rate = Uuid::new_v4();
    let machine_rate = Uuid::new_v4();
    let overhead_rate = Uuid::new_v4();
    for statement in [
        format!(
            "INSERT INTO resources_labor_rates \
             (id, tenant_id, work_center_id, hourly_rate, effective_from, idempotency_key, \
              created_by_user_id) \
             VALUES ('{labor_rate}', '{tenant_id}', '{}', 30, '2020-01-01', gen_random_uuid(), \
             '{user_id}')",
            engineering.center
        ),
        format!(
            "INSERT INTO resources_machine_rates \
             (id, tenant_id, machine_id, depreciation_per_hour, energy_per_hour, \
              maintenance_per_hour, hourly_rate, effective_from, idempotency_key, \
              created_by_user_id) \
             VALUES ('{machine_rate}', '{tenant_id}', '{}', 4, 1.5, 0.5, 6, '2020-01-01', \
             gen_random_uuid(), '{user_id}')",
            engineering.machine
        ),
        format!("INSERT INTO costing_overhead_schedules (tenant_id) VALUES ('{tenant_id}')"),
        format!(
            "INSERT INTO costing_overhead_rates \
             (id, tenant_id, hourly_rate, effective_from, idempotency_key, created_by_user_id) \
             VALUES ('{overhead_rate}', '{tenant_id}', 30, '2020-01-01', gen_random_uuid(), \
             '{user_id}')"
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut **transaction)
            .await?;
    }
    Ok(CostingReferences {
        variant: engineering.variant,
        other_variant: engineering.other_variant,
        version,
        material: engineering.material,
        other_material: engineering.other_material,
        center: engineering.center,
        machine: engineering.machine,
        labor_rate,
        machine_rate,
        overhead_rate,
    })
}

/// Comando que insere um cabeçalho de custo padrão (se ainda não existe) e um snapshot
/// coerente (malha 1,25 m × 1,05 × 20 = 26,25; costura 12 min a 30/h = 6 e máquina a 6/h =
/// 1,2; overhead 12 min a 30/h = 6; total 39,45) com o `id` e a chave pedidos.
fn costing_snapshot_statements(
    tenant_id: Uuid,
    references: &CostingReferences,
    user_id: Uuid,
    snapshot_id: Uuid,
) -> [String; 4] {
    let CostingReferences {
        variant,
        version,
        material,
        center,
        machine,
        labor_rate,
        machine_rate,
        overhead_rate,
        ..
    } = references;
    [
        format!(
            "INSERT INTO costing_variant_cost_headers (tenant_id, variant_id) \
             VALUES ('{tenant_id}', '{variant}') ON CONFLICT DO NOTHING"
        ),
        format!(
            "INSERT INTO costing_standard_costs \
             (id, tenant_id, variant_id, specification_version_id, specification_version_number, \
              reference_date, overhead_rate_id, overhead_hourly_rate, overhead_effective_from, \
              direct_labor_minutes, direct_material_cost, packaging_cost, labor_cost, \
              machine_cost, overhead_cost, total_cost, idempotency_key, created_by_user_id) \
             VALUES ('{snapshot_id}', '{tenant_id}', '{variant}', '{version}', 1, '2026-12-16', \
             '{overhead_rate}', 30, '2020-01-01', 12, 26.25, 0, 6, 1.2, 6, 39.45, \
             gen_random_uuid(), '{user_id}')"
        ),
        format!(
            "INSERT INTO costing_standard_cost_items \
             (tenant_id, standard_cost_id, position, material_id, kind, base_quantity, base_unit, \
              planned_loss_percent, gross_quantity, average_unit_cost, cost) \
             VALUES ('{tenant_id}', '{snapshot_id}', 1, '{material}', 'direct_material', 1.25, \
             'm', 5, 1.3125, 20, 26.25)"
        ),
        format!(
            "INSERT INTO costing_standard_cost_operations \
             (tenant_id, standard_cost_id, sequence, name, work_center_id, machine_id, \
              setup_minutes, per_unit_minutes, labor_rate_id, labor_hourly_rate, \
              labor_effective_from, labor_cost, machine_rate_id, machine_hourly_rate, \
              machine_depreciation_per_hour, machine_energy_per_hour, \
              machine_maintenance_per_hour, machine_effective_from, machine_cost) \
             VALUES ('{tenant_id}', '{snapshot_id}', 10, 'Costura', '{center}', '{machine}', 20, \
             12, '{labor_rate}', 30, '2020-01-01', 6, '{machine_rate}', 6, 4, 1.5, 0.5, \
             '2020-01-01', 1.2)"
        ),
    ]
}

/// Insere um snapshot completo e aponta o cabeçalho da variante para ele.
async fn insert_costing_snapshot(
    transaction: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    references: &CostingReferences,
    user_id: Uuid,
) -> TestResult<Uuid> {
    let snapshot_id = Uuid::new_v4();
    for statement in costing_snapshot_statements(tenant_id, references, user_id, snapshot_id) {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut **transaction)
            .await?;
    }
    sqlx::query(
        "UPDATE costing_variant_cost_headers SET current_standard_cost_id = $3, updated_at = now() \
         WHERE tenant_id = $1 AND variant_id = $2",
    )
    .bind(tenant_id)
    .bind(references.variant)
    .bind(snapshot_id)
    .execute(&mut **transaction)
    .await?;
    Ok(snapshot_id)
}

#[tokio::test]
async fn costing_migration_creates_tables_indexes_and_extends_audit() {
    let result = with_isolated_resources_schema(verify_costing_migration).await;
    assert_resources_checks(result, 4);
}

async fn verify_costing_migration(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, manager_id) = insert_resources_tenants(&mut transaction).await?;
    let mut checks = Vec::new();

    let mut audit_accepted = true;
    for action in PREVIOUS_AUDIT_ACTIONS
        .iter()
        .chain(RESOURCES_AUDIT_ACTIONS.iter())
        .chain(ENGINEERING_AUDIT_ACTIONS.iter())
        .chain(COSTING_AUDIT_ACTIONS.iter())
    {
        let statement = format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', '{manager_id}', '{action}', 'standard_cost', gen_random_uuid())"
        );
        audit_accepted &= !constraint_rejects(&mut transaction, &statement).await?;
    }
    for entity_type in PREVIOUS_AUDIT_ENTITY_TYPES
        .iter()
        .chain(RESOURCES_AUDIT_ENTITY_TYPES.iter())
        .chain(["specification_version"].iter())
        .chain(COSTING_AUDIT_ENTITY_TYPES.iter())
    {
        let statement = format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', '{manager_id}', 'team.member.removed', '{entity_type}', \
             gen_random_uuid())"
        );
        audit_accepted &= !constraint_rejects(&mut transaction, &statement).await?;
    }
    for statement in [
        format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', '{manager_id}', 'costing.unknown', 'standard_cost', \
             gen_random_uuid())"
        ),
        format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', '{manager_id}', 'costing.standard_cost.fixed', 'cost_estimate', \
             gen_random_uuid())"
        ),
    ] {
        audit_accepted &= constraint_rejects(&mut transaction, &statement).await?;
    }
    checks.push((
        "costing audit actions and entity types (previous values still accepted)".to_owned(),
        audit_accepted,
    ));

    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables \
         WHERE table_schema = current_schema() AND table_name LIKE 'costing\\_%' \
         ORDER BY table_name",
    )
    .fetch_all(&mut *transaction)
    .await?;
    // Tabelas do Ciclo 19 mais os snapshots de custo real do Ciclo 22 (0028).
    checks.push((
        format!("costing tables: {tables:?}"),
        tables
            == [
                "costing_actual_cost_issues",
                "costing_actual_cost_lines",
                "costing_actual_costs",
                "costing_overhead_rates",
                "costing_overhead_schedules",
                "costing_standard_cost_items",
                "costing_standard_cost_operations",
                "costing_standard_costs",
                "costing_variant_cost_headers",
            ],
    ));

    let indexes: Vec<(String, String)> = sqlx::query_as(
        "SELECT indexname::text, indexdef::text FROM pg_indexes \
         WHERE schemaname = current_schema() AND tablename LIKE 'costing\\_%'",
    )
    .fetch_all(&mut *transaction)
    .await?;
    let expected_indexes = [
        "costing_overhead_rates_tenant_idempotency_unique",
        "costing_overhead_rates_tenant_start_idx",
        "costing_standard_costs_tenant_idempotency_unique",
        "costing_standard_costs_tenant_variant_id_unique",
        "costing_standard_costs_history_idx",
        "costing_standard_cost_items_material_unique",
        "costing_variant_cost_headers_pkey",
    ];
    checks.push((
        format!("costing indexes: {indexes:?}"),
        expected_indexes
            .iter()
            .all(|index| indexes.iter().any(|(actual, _)| actual == index)),
    ));
    checks.push((
        "every costing index except the id primary keys starts with tenant_id".to_owned(),
        indexes.iter().all(|(name, definition)| {
            name == "costing_overhead_rates_pkey"
                || name == "costing_standard_costs_pkey"
                || definition.contains("(tenant_id")
        }),
    ));
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn costing_references_enforce_tenant_scope_uniqueness_and_restrict_removal() {
    let result = with_isolated_resources_schema(verify_costing_reference_constraints).await;
    assert_resources_checks(result, 24);
}

async fn verify_costing_reference_constraints(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let a = insert_costing_references(&mut transaction, tenant_a, user_id).await?;
    let b = insert_costing_references(&mut transaction, tenant_b, user_id).await?;
    let snapshot = insert_costing_snapshot(&mut transaction, tenant_a, &a, user_id).await?;
    let mut checks = Vec::new();

    checks.push((
        "a coherent snapshot is accepted and becomes current".to_owned(),
        sqlx::query_scalar::<_, Option<Uuid>>(
            "SELECT current_standard_cost_id FROM costing_variant_cost_headers \
             WHERE tenant_id = $1 AND variant_id = $2",
        )
        .bind(tenant_a)
        .bind(a.variant)
        .fetch_one(&mut *transaction)
        .await?
            == Some(snapshot),
    ));

    // Snapshot de A apontando para referências de B: cada FK composta recusa.
    let foreign = |label: &'static str, edit: &dyn Fn(&mut CostingReferences)| {
        let mut references = CostingReferences {
            variant: a.variant,
            other_variant: a.other_variant,
            version: a.version,
            material: a.material,
            other_material: a.other_material,
            center: a.center,
            machine: a.machine,
            labor_rate: a.labor_rate,
            machine_rate: a.machine_rate,
            overhead_rate: a.overhead_rate,
        };
        edit(&mut references);
        (label, references)
    };
    let cases = [
        foreign("snapshot rejects a variant of another tenant", &|r| {
            r.variant = b.variant
        }),
        foreign("snapshot rejects a version of another tenant", &|r| {
            r.version = b.version
        }),
        foreign(
            "snapshot rejects an overhead rate of another tenant",
            &|r| r.overhead_rate = b.overhead_rate,
        ),
        foreign("item rejects a material of another tenant", &|r| {
            r.material = b.material
        }),
        foreign("operation rejects a work center of another tenant", &|r| {
            r.center = b.center
        }),
        foreign("operation rejects a machine of another tenant", &|r| {
            r.machine = b.machine
        }),
        foreign("operation rejects a labor rate of another tenant", &|r| {
            r.labor_rate = b.labor_rate
        }),
        foreign("operation rejects a machine rate of another tenant", &|r| {
            r.machine_rate = b.machine_rate
        }),
        foreign("snapshot rejects a version of another variant", &|r| {
            r.variant = a.other_variant
        }),
    ];
    for (label, references) in &cases {
        let statements = costing_snapshot_statements(tenant_a, references, user_id, Uuid::new_v4());
        let combined = format!(
            "DO $$ BEGIN {}; {}; {}; {}; END $$",
            statements[0], statements[1], statements[2], statements[3]
        );
        checks.push((
            (*label).to_owned(),
            constraint_rejects(&mut transaction, &combined).await?,
        ));
    }

    let other_snapshot = {
        let references = CostingReferences {
            variant: a.other_variant,
            other_variant: a.variant,
            version: insert_engineering_version(
                &mut transaction,
                tenant_a,
                a.other_variant,
                1,
                "approved",
                user_id,
            )
            .await?,
            material: a.material,
            other_material: a.other_material,
            center: a.center,
            machine: a.machine,
            labor_rate: a.labor_rate,
            machine_rate: a.machine_rate,
            overhead_rate: a.overhead_rate,
        };
        insert_costing_snapshot(&mut transaction, tenant_a, &references, user_id).await?
    };
    // Referências usadas só pelo snapshot: um centro sem máquina, um centro com uma máquina
    // sem taxa e uma variante só com cabeçalho de custo.
    let lone_center = Uuid::new_v4();
    let machine_center = Uuid::new_v4();
    let lone_machine = Uuid::new_v4();
    let lone_variant = Uuid::new_v4();
    for statement in [
        format!(
            "INSERT INTO resources_work_centers (id, tenant_id, name, code, status) \
             VALUES ('{lone_center}', '{tenant_a}', 'Bordado', 'BORD', 'active'), \
             ('{machine_center}', '{tenant_a}', 'Acabamento', 'ACAB', 'active')"
        ),
        format!(
            "INSERT INTO resources_machines (id, tenant_id, work_center_id, name, code, status) \
             VALUES ('{lone_machine}', '{tenant_a}', '{machine_center}', 'Caseadeira', \
             'CASE-01', 'active')"
        ),
        format!(
            "INSERT INTO costing_standard_cost_operations \
             (tenant_id, standard_cost_id, sequence, name, work_center_id, machine_id, \
              setup_minutes, per_unit_minutes, labor_cost, machine_cost) \
             VALUES ('{tenant_a}', '{snapshot}', 20, 'Preparação', '{lone_center}', NULL, 5, 0, \
             0, NULL), \
             ('{tenant_a}', '{snapshot}', 30, 'Caseado', '{machine_center}', '{lone_machine}', \
             5, 0, 0, 0)"
        ),
        format!(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) \
             SELECT '{lone_variant}', tenant_id, product_id, 'SKU-{lone_variant}', 'tamanho=GG' \
             FROM catalog_variants WHERE id = '{}'",
            a.variant
        ),
        format!(
            "INSERT INTO costing_variant_cost_headers (tenant_id, variant_id) \
             VALUES ('{tenant_a}', '{lone_variant}')"
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    let rejected = [
        (
            "header rejects a current snapshot of another variant",
            format!(
                "UPDATE costing_variant_cost_headers SET current_standard_cost_id = \
                 '{other_snapshot}' WHERE tenant_id = '{tenant_a}' AND variant_id = '{}'",
                a.variant
            ),
        ),
        (
            "second header for the same variant is rejected",
            format!(
                "INSERT INTO costing_variant_cost_headers (tenant_id, variant_id) \
                 VALUES ('{tenant_a}', '{}')",
                a.variant
            ),
        ),
        (
            "header rejects a variant of another tenant",
            format!(
                "INSERT INTO costing_variant_cost_headers (tenant_id, variant_id) \
                 VALUES ('{tenant_a}', '{}')",
                b.variant
            ),
        ),
        (
            "the same material twice in a snapshot is rejected",
            format!(
                "INSERT INTO costing_standard_cost_items \
                 (tenant_id, standard_cost_id, position, material_id, kind, base_quantity, \
                  base_unit, planned_loss_percent, gross_quantity, average_unit_cost, cost) \
                 VALUES ('{tenant_a}', '{snapshot}', 2, '{}', 'direct_material', 1, 'm', 0, 1, \
                 1, 1)",
                a.material
            ),
        ),
        (
            "a repeated idempotency key of a standard cost in the tenant is rejected",
            format!(
                "INSERT INTO costing_standard_costs \
                 (id, tenant_id, variant_id, specification_version_id, \
                  specification_version_number, reference_date, overhead_rate_id, \
                  overhead_hourly_rate, overhead_effective_from, direct_labor_minutes, \
                  direct_material_cost, packaging_cost, labor_cost, machine_cost, overhead_cost, \
                  total_cost, idempotency_key, created_by_user_id) \
                 SELECT gen_random_uuid(), tenant_id, variant_id, specification_version_id, \
                  specification_version_number, reference_date, overhead_rate_id, \
                  overhead_hourly_rate, overhead_effective_from, direct_labor_minutes, \
                  direct_material_cost, packaging_cost, labor_cost, machine_cost, overhead_cost, \
                  total_cost, idempotency_key, created_by_user_id \
                 FROM costing_standard_costs WHERE id = '{snapshot}'"
            ),
        ),
        (
            "a repeated idempotency key of an overhead rate in the tenant is rejected",
            format!(
                "INSERT INTO costing_overhead_rates \
                 (id, tenant_id, hourly_rate, effective_from, idempotency_key, created_by_user_id) \
                 SELECT gen_random_uuid(), tenant_id, 10, '2030-01-01', idempotency_key, \
                  created_by_user_id FROM costing_overhead_rates WHERE id = '{}'",
                a.overhead_rate
            ),
        ),
        (
            "an overhead rate requires the tenant schedule header",
            format!(
                "INSERT INTO costing_overhead_rates \
                 (id, tenant_id, hourly_rate, effective_from, idempotency_key, created_by_user_id) \
                 VALUES (gen_random_uuid(), gen_random_uuid(), 10, '2030-01-01', \
                 gen_random_uuid(), '{user_id}')"
            ),
        ),
        (
            "a material used by a snapshot cannot be removed on its own",
            format!("DELETE FROM materials WHERE id = '{}'", a.material),
        ),
        (
            "a work center used by a snapshot cannot be removed on its own",
            format!("DELETE FROM resources_work_centers WHERE id = '{lone_center}'"),
        ),
        (
            "a machine used by a snapshot cannot be removed on its own",
            format!("DELETE FROM resources_machines WHERE id = '{lone_machine}'"),
        ),
        (
            "a variant with a cost header cannot be removed on its own",
            format!("DELETE FROM catalog_variants WHERE id = '{lone_variant}'"),
        ),
        (
            "a specification version used by a snapshot cannot be removed on its own",
            format!(
                "DELETE FROM engineering_specification_versions WHERE id = '{}'",
                a.version
            ),
        ),
        (
            "an overhead rate used by a snapshot cannot be removed on its own",
            format!(
                "DELETE FROM costing_overhead_rates WHERE id = '{}'",
                a.overhead_rate
            ),
        ),
        (
            "a labor rate used by a snapshot cannot be removed on its own",
            format!(
                "DELETE FROM resources_labor_rates WHERE id = '{}'",
                a.labor_rate
            ),
        ),
    ];
    for (label, statement) in rejected {
        checks.push((
            label.to_owned(),
            constraint_rejects(&mut transaction, &statement).await?,
        ));
    }
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn tenant_removal_cascades_through_costing() {
    let result = with_isolated_resources_schema(verify_costing_tenant_removal).await;
    assert_resources_checks(result, 2);
}

async fn verify_costing_tenant_removal(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let a = insert_costing_references(&mut transaction, tenant_a, user_id).await?;
    insert_costing_snapshot(&mut transaction, tenant_a, &a, user_id).await?;
    let mut checks = Vec::new();
    sqlx::query("SAVEPOINT costing_tenant_removal")
        .execute(&mut *transaction)
        .await?;
    let removed = sqlx::query("DELETE FROM tenants WHERE id = $1")
        .bind(tenant_a)
        .execute(&mut *transaction)
        .await;
    checks.push((
        format!("tenant removal cascades through costing: {removed:?}"),
        removed.is_ok(),
    ));
    let mut remaining = 0_i64;
    if removed.is_ok() {
        for table in [
            "costing_overhead_schedules",
            "costing_overhead_rates",
            "costing_variant_cost_headers",
            "costing_standard_costs",
            "costing_standard_cost_items",
            "costing_standard_cost_operations",
        ] {
            let count: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
                "SELECT count(*) FROM {table} WHERE tenant_id = '{tenant_a}'"
            )))
            .fetch_one(&mut *transaction)
            .await?;
            remaining += count;
        }
    } else {
        remaining = -1;
    }
    checks.push((
        "no costing rows remain after tenant removal".to_owned(),
        remaining == 0,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn costing_overhead_rate_constraints_keep_rates_immutable_and_unique() {
    let result = with_isolated_resources_schema(verify_costing_overhead_rate_constraints).await;
    assert_resources_checks(result, 17);
}

async fn verify_costing_overhead_rate_constraints(
    database: PgPool,
) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let rate_id = Uuid::new_v4();
    let rate_key = Uuid::new_v4();
    for tenant_id in [tenant_a, tenant_b] {
        sqlx::query("INSERT INTO costing_overhead_schedules (tenant_id) VALUES ($1)")
            .bind(tenant_id)
            .execute(&mut *transaction)
            .await?;
    }
    sqlx::query(
        "INSERT INTO costing_overhead_rates \
         (id, tenant_id, hourly_rate, effective_from, idempotency_key, created_by_user_id) \
         VALUES ($1, $2, 12, DATE '2027-01-01', $3, $4)",
    )
    .bind(rate_id)
    .bind(tenant_a)
    .bind(rate_key)
    .bind(user_id)
    .execute(&mut *transaction)
    .await?;

    let rate = |tenant: Uuid, value: &str, start: &str, cancelled: &str| {
        format!(
            "INSERT INTO costing_overhead_rates \
             (id, tenant_id, hourly_rate, effective_from, idempotency_key, created_by_user_id, \
              cancelled_at, cancelled_by_user_id) \
             VALUES (gen_random_uuid(), '{tenant}', {value}, DATE '{start}', gen_random_uuid(), \
              '{user_id}', {cancelled})"
        )
    };
    let mut checks = resources_rejections(
        &mut transaction,
        vec![
            (
                "overhead rate with an active start already in use in the tenant",
                rate(tenant_a, "20", "2027-01-01", "NULL, NULL"),
            ),
            (
                "negative overhead rate",
                rate(tenant_a, "-0.000001", "2027-02-01", "NULL, NULL"),
            ),
            (
                "overhead rate above 999999999.999999",
                rate(tenant_a, "1000000000", "2027-02-01", "NULL, NULL"),
            ),
            (
                "overhead rate starting before 2000-01-01",
                rate(tenant_a, "20", "1999-12-31", "NULL, NULL"),
            ),
            (
                "overhead rate starting after 9999-12-31",
                rate(tenant_a, "20", "10000-01-01", "NULL, NULL"),
            ),
            (
                "overhead rate cancelled without author",
                rate(tenant_a, "20", "2027-02-01", "now(), NULL"),
            ),
            (
                "overhead rate cancellation author without instant",
                rate(tenant_a, "20", "2027-02-01", &format!("NULL, '{user_id}'")),
            ),
            (
                "overhead rate value cannot change",
                format!("UPDATE costing_overhead_rates SET hourly_rate = 1 WHERE id = '{rate_id}'"),
            ),
            (
                "overhead rate start cannot change",
                format!(
                    "UPDATE costing_overhead_rates SET effective_from = DATE '2027-05-01' \
                     WHERE id = '{rate_id}'"
                ),
            ),
            (
                "overhead rate idempotency key cannot change",
                format!(
                    "UPDATE costing_overhead_rates SET idempotency_key = gen_random_uuid() \
                     WHERE id = '{rate_id}'"
                ),
            ),
            (
                "overhead rate cannot be deleted directly",
                format!("DELETE FROM costing_overhead_rates WHERE id = '{rate_id}'"),
            ),
        ],
    )
    .await?;

    checks.push((
        "another tenant may use the same start".to_owned(),
        !constraint_rejects(
            &mut transaction,
            &rate(tenant_b, "20", "2027-01-01", "NULL, NULL"),
        )
        .await?,
    ));
    let cancel = format!(
        "UPDATE costing_overhead_rates SET cancelled_at = now(), cancelled_by_user_id = \
         '{user_id}' WHERE id = '{rate_id}'"
    );
    checks.push((
        "cancellation is the only allowed change".to_owned(),
        sqlx::query(AssertSqlSafe(cancel))
            .execute(&mut *transaction)
            .await
            .is_ok(),
    ));
    checks.push((
        "cancellation cannot be reversed".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!(
                "UPDATE costing_overhead_rates SET cancelled_at = NULL, \
                 cancelled_by_user_id = NULL WHERE id = '{rate_id}'"
            ),
        )
        .await?,
    ));
    checks.push((
        "a cancelled rate cannot be cancelled again".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!(
                "UPDATE costing_overhead_rates SET cancelled_at = now() + interval '1 day' \
                 WHERE id = '{rate_id}'"
            ),
        )
        .await?,
    ));
    checks.push((
        "a cancelled start can be reused".to_owned(),
        !constraint_rejects(
            &mut transaction,
            &rate(tenant_a, "21", "2027-01-01", "NULL, NULL"),
        )
        .await?,
    ));
    let delete_tenant = format!("DELETE FROM tenants WHERE id = '{tenant_a}'");
    checks.push((
        "tenant removal cascades through its overhead rates".to_owned(),
        !constraint_rejects(&mut transaction, &delete_tenant).await?,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

/// Monta um `INSERT` com valores padrão coerentes e substituições por coluna.
fn costing_insert(table: &str, defaults: &[(&str, String)], overrides: &[(&str, &str)]) -> String {
    let columns: Vec<&str> = defaults.iter().map(|(column, _)| *column).collect();
    let values: Vec<String> = defaults
        .iter()
        .map(|(column, value)| {
            overrides
                .iter()
                .find(|(name, _)| name == column)
                .map_or_else(|| value.clone(), |(_, value)| (*value).to_owned())
        })
        .collect();
    format!(
        "INSERT INTO {table} ({}) VALUES ({})",
        columns.join(", "),
        values.join(", ")
    )
}

#[tokio::test]
async fn costing_snapshot_constraints_keep_snapshots_immutable_and_coherent() {
    let result = with_isolated_resources_schema(verify_costing_snapshot_constraints).await;
    assert_resources_checks(result, 49);
}

async fn verify_costing_snapshot_constraints(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let a = insert_costing_references(&mut transaction, tenant_a, user_id).await?;
    let snapshot = insert_costing_snapshot(&mut transaction, tenant_a, &a, user_id).await?;
    let mut checks = Vec::new();

    let snapshot_defaults = [
        ("id", "gen_random_uuid()".to_owned()),
        ("tenant_id", format!("'{tenant_a}'")),
        ("variant_id", format!("'{}'", a.variant)),
        ("specification_version_id", format!("'{}'", a.version)),
        ("specification_version_number", "1".to_owned()),
        ("reference_date", "'2026-12-16'".to_owned()),
        ("overhead_rate_id", format!("'{}'", a.overhead_rate)),
        ("overhead_hourly_rate", "30".to_owned()),
        ("overhead_effective_from", "'2020-01-01'".to_owned()),
        ("direct_labor_minutes", "12".to_owned()),
        ("direct_material_cost", "26.25".to_owned()),
        ("packaging_cost", "0".to_owned()),
        ("labor_cost", "6".to_owned()),
        ("machine_cost", "1.2".to_owned()),
        ("overhead_cost", "6".to_owned()),
        ("total_cost", "39.45".to_owned()),
        ("idempotency_key", "gen_random_uuid()".to_owned()),
        ("created_by_user_id", format!("'{user_id}'")),
    ];
    let standard = |overrides: &[(&str, &str)]| {
        costing_insert("costing_standard_costs", &snapshot_defaults, overrides)
    };
    let item_defaults = [
        ("tenant_id", format!("'{tenant_a}'")),
        ("standard_cost_id", format!("'{snapshot}'")),
        ("position", "2".to_owned()),
        ("material_id", format!("'{}'", a.other_material)),
        ("kind", "'packaging'".to_owned()),
        ("base_quantity", "1.5".to_owned()),
        ("base_unit", "'unit'".to_owned()),
        ("planned_loss_percent", "2.5".to_owned()),
        ("gross_quantity", "1.5375".to_owned()),
        ("average_unit_cost", "0.2".to_owned()),
        ("cost", "0.3075".to_owned()),
    ];
    let item = |overrides: &[(&str, &str)]| {
        costing_insert("costing_standard_cost_items", &item_defaults, overrides)
    };
    let operation_defaults = [
        ("tenant_id", format!("'{tenant_a}'")),
        ("standard_cost_id", format!("'{snapshot}'")),
        ("sequence", "40".to_owned()),
        ("name", "'Pesponto'".to_owned()),
        ("work_center_id", format!("'{}'", a.center)),
        ("machine_id", format!("'{}'", a.machine)),
        ("setup_minutes", "0".to_owned()),
        ("per_unit_minutes", "2".to_owned()),
        ("labor_rate_id", format!("'{}'", a.labor_rate)),
        ("labor_hourly_rate", "30".to_owned()),
        ("labor_effective_from", "'2020-01-01'".to_owned()),
        ("labor_cost", "1".to_owned()),
        ("machine_rate_id", format!("'{}'", a.machine_rate)),
        ("machine_hourly_rate", "6".to_owned()),
        ("machine_depreciation_per_hour", "4".to_owned()),
        ("machine_energy_per_hour", "1.5".to_owned()),
        ("machine_maintenance_per_hour", "0.5".to_owned()),
        ("machine_effective_from", "'2020-01-01'".to_owned()),
        ("machine_cost", "0.2".to_owned()),
    ];
    let operation = |overrides: &[(&str, &str)]| {
        costing_insert(
            "costing_standard_cost_operations",
            &operation_defaults,
            overrides,
        )
    };

    // Controles positivos: os valores padrão são coerentes.
    for (label, statement) in [
        ("a coherent snapshot row is accepted", standard(&[])),
        ("a coherent item is accepted", item(&[])),
        ("a coherent operation is accepted", operation(&[])),
        (
            "an operation without run minutes may omit the labor rate",
            operation(&[
                ("sequence", "41"),
                ("per_unit_minutes", "0"),
                ("labor_rate_id", "NULL"),
                ("labor_hourly_rate", "NULL"),
                ("labor_effective_from", "NULL"),
                ("labor_cost", "0"),
                ("machine_rate_id", "NULL"),
                ("machine_hourly_rate", "NULL"),
                ("machine_depreciation_per_hour", "NULL"),
                ("machine_energy_per_hour", "NULL"),
                ("machine_maintenance_per_hour", "NULL"),
                ("machine_effective_from", "NULL"),
                ("machine_cost", "0"),
            ]),
        ),
    ] {
        checks.push((
            label.to_owned(),
            !constraint_rejects(&mut transaction, &statement).await?,
        ));
    }

    let long_name = format!("'{}'", "x".repeat(101));
    let rejected = vec![
        (
            "snapshot cannot be updated",
            format!(
                "UPDATE costing_standard_costs SET total_cost = total_cost WHERE id = '{snapshot}'"
            ),
        ),
        (
            "snapshot cannot be deleted directly",
            format!("DELETE FROM costing_standard_costs WHERE id = '{snapshot}'"),
        ),
        (
            "snapshot item cannot be updated",
            format!(
                "UPDATE costing_standard_cost_items SET cost = cost \
                 WHERE standard_cost_id = '{snapshot}'"
            ),
        ),
        (
            "snapshot item cannot be deleted directly",
            format!(
                "DELETE FROM costing_standard_cost_items WHERE standard_cost_id = '{snapshot}'"
            ),
        ),
        (
            "snapshot operation cannot be updated",
            format!(
                "UPDATE costing_standard_cost_operations SET name = name \
                 WHERE standard_cost_id = '{snapshot}'"
            ),
        ),
        (
            "snapshot operation cannot be deleted directly",
            format!(
                "DELETE FROM costing_standard_cost_operations WHERE standard_cost_id = '{snapshot}'"
            ),
        ),
        (
            "cost header cannot be deleted directly",
            format!(
                "DELETE FROM costing_variant_cost_headers WHERE tenant_id = '{tenant_a}' \
                 AND variant_id = '{}'",
                a.variant
            ),
        ),
        (
            "total different from the sum of components",
            standard(&[("total_cost", "39.46")]),
        ),
        (
            "negative component",
            standard(&[("packaging_cost", "-1"), ("total_cost", "38.45")]),
        ),
        (
            "negative direct labor minutes",
            standard(&[("direct_labor_minutes", "-1")]),
        ),
        (
            "direct labor minutes with more than 6 places",
            standard(&[("direct_labor_minutes", "12.0000001")]),
        ),
        (
            "version number must be positive",
            standard(&[("specification_version_number", "0")]),
        ),
        (
            "negative overhead rate in snapshot",
            standard(&[("overhead_hourly_rate", "-1")]),
        ),
        (
            "item kind outside the allowed values",
            item(&[("kind", "'service'")]),
        ),
        (
            "item base unit outside the catalog",
            item(&[("base_unit", "'inch'")]),
        ),
        (
            "item base quantity must be positive",
            item(&[("base_quantity", "0")]),
        ),
        (
            "item base quantity with more than 6 places",
            item(&[("base_quantity", "1.0000001")]),
        ),
        (
            "item loss of 100%",
            item(&[("planned_loss_percent", "100")]),
        ),
        (
            "negative item loss",
            item(&[("planned_loss_percent", "-1")]),
        ),
        (
            "item loss with more than 4 places",
            item(&[("planned_loss_percent", "2.50001")]),
        ),
        (
            "item gross quantity must be positive",
            item(&[("gross_quantity", "0")]),
        ),
        (
            "item gross quantity with more than 10 places",
            item(&[("gross_quantity", "1.53750000001")]),
        ),
        (
            "negative average unit cost",
            item(&[("average_unit_cost", "-0.2")]),
        ),
        (
            "average unit cost with more than 6 places",
            item(&[("average_unit_cost", "0.2000001")]),
        ),
        ("negative item cost", item(&[("cost", "-1")])),
        ("operation sequence 0", operation(&[("sequence", "0")])),
        (
            "operation sequence 10000",
            operation(&[("sequence", "10000")]),
        ),
        ("empty operation name", operation(&[("name", "''")])),
        (
            "operation name longer than 100 characters",
            operation(&[("name", &long_name)]),
        ),
        (
            "negative setup minutes",
            operation(&[("setup_minutes", "-1")]),
        ),
        (
            "negative run minutes",
            operation(&[("per_unit_minutes", "-1")]),
        ),
        (
            "run minutes with more than 6 places",
            operation(&[("per_unit_minutes", "2.0000001")]),
        ),
        (
            "setup minutes with more than 6 places",
            operation(&[("setup_minutes", "1.0000001")]),
        ),
        ("negative labor cost", operation(&[("labor_cost", "-1")])),
        (
            "negative machine cost",
            operation(&[("machine_cost", "-1")]),
        ),
        (
            "labor rate missing with run minutes",
            operation(&[
                ("labor_rate_id", "NULL"),
                ("labor_hourly_rate", "NULL"),
                ("labor_effective_from", "NULL"),
            ]),
        ),
        (
            "labor rate data without the rate id",
            operation(&[("labor_rate_id", "NULL")]),
        ),
        (
            "labor rate id without the hourly rate",
            operation(&[("labor_hourly_rate", "NULL")]),
        ),
        (
            "machine cost missing with a machine",
            operation(&[("machine_cost", "NULL")]),
        ),
        (
            "machine cost without a machine",
            operation(&[
                ("machine_id", "NULL"),
                ("machine_rate_id", "NULL"),
                ("machine_hourly_rate", "NULL"),
                ("machine_depreciation_per_hour", "NULL"),
                ("machine_energy_per_hour", "NULL"),
                ("machine_maintenance_per_hour", "NULL"),
                ("machine_effective_from", "NULL"),
            ]),
        ),
        (
            "machine rate missing with a machine and run minutes",
            operation(&[
                ("machine_rate_id", "NULL"),
                ("machine_hourly_rate", "NULL"),
                ("machine_depreciation_per_hour", "NULL"),
                ("machine_energy_per_hour", "NULL"),
                ("machine_maintenance_per_hour", "NULL"),
                ("machine_effective_from", "NULL"),
            ]),
        ),
        (
            "machine rate id without the machine rate data",
            operation(&[("machine_energy_per_hour", "NULL")]),
        ),
        (
            "machine rate without a machine",
            operation(&[("machine_id", "NULL"), ("machine_cost", "NULL")]),
        ),
        (
            "negative labor hourly rate in snapshot",
            operation(&[("labor_hourly_rate", "-30")]),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);

    let delete_tenant = format!("DELETE FROM tenants WHERE id = '{tenant_a}'");
    checks.push((
        "tenant removal cascades through headers, snapshots and lines".to_owned(),
        !constraint_rejects(&mut transaction, &delete_tenant).await?,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

// --- Production (Ciclo 20, ADR-023, migration 0026) ---

const PRODUCTION_AUDIT_ACTIONS: [&str; 6] = [
    "production.order.created",
    "production.order.updated",
    "production.order.specification_refreshed",
    "production.order.planned",
    "production.order.released",
    "production.order.cancelled",
];

/// Referências de um tenant para os testes de Production: as de Costing mais um custo padrão
/// vigente da variante principal.
struct ProductionReferences {
    costing: CostingReferences,
    standard: Uuid,
}

async fn insert_production_references(
    transaction: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    user_id: Uuid,
) -> TestResult<ProductionReferences> {
    let costing = insert_costing_references(transaction, tenant_id, user_id).await?;
    let standard = insert_costing_snapshot(transaction, tenant_id, &costing, user_id).await?;
    Ok(ProductionReferences { costing, standard })
}

/// Valores padrão de uma ordem em rascunho do tenant.
fn production_order_defaults(
    tenant_id: Uuid,
    references: &ProductionReferences,
    user_id: Uuid,
    order_id: Uuid,
    number: i32,
) -> Vec<(&'static str, String)> {
    vec![
        ("id", format!("'{order_id}'")),
        ("tenant_id", format!("'{tenant_id}'")),
        ("number", number.to_string()),
        ("variant_id", format!("'{}'", references.costing.variant)),
        (
            "specification_version_id",
            format!("'{}'", references.costing.version),
        ),
        ("specification_version_number", "1".to_owned()),
        ("quantity", "50".to_owned()),
        ("status", "'draft'".to_owned()),
        ("revision", "1".to_owned()),
        ("standard_cost_id", "NULL".to_owned()),
        ("idempotency_key", "gen_random_uuid()".to_owned()),
        ("created_by_user_id", format!("'{user_id}'")),
    ]
}

/// Insere uma ordem em rascunho e devolve o id.
async fn insert_production_order(
    transaction: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    references: &ProductionReferences,
    user_id: Uuid,
    number: i32,
) -> TestResult<Uuid> {
    let order_id = Uuid::new_v4();
    let defaults = production_order_defaults(tenant_id, references, user_id, order_id, number);
    sqlx::query(AssertSqlSafe(costing_insert(
        "production_orders",
        &defaults,
        &[],
    )))
    .execute(&mut **transaction)
    .await?;
    Ok(order_id)
}

fn production_material_defaults(
    tenant_id: Uuid,
    order_id: Uuid,
    material_id: Uuid,
    position: i32,
) -> Vec<(&'static str, String)> {
    vec![
        ("tenant_id", format!("'{tenant_id}'")),
        ("order_id", format!("'{order_id}'")),
        ("position", position.to_string()),
        ("material_id", format!("'{material_id}'")),
        ("kind", "'direct_material'".to_owned()),
        ("base_quantity", "1.25".to_owned()),
        ("base_unit_code", "'m'".to_owned()),
        ("planned_loss_percent", "5".to_owned()),
        ("required_quantity", "65.625".to_owned()),
    ]
}

fn production_operation_defaults(
    tenant_id: Uuid,
    order_id: Uuid,
    center: Uuid,
    machine: Option<Uuid>,
    sequence: i32,
) -> Vec<(&'static str, String)> {
    vec![
        ("id", "gen_random_uuid()".to_owned()),
        ("tenant_id", format!("'{tenant_id}'")),
        ("order_id", format!("'{order_id}'")),
        ("sequence", sequence.to_string()),
        ("name", "'Costura'".to_owned()),
        ("work_center_id", format!("'{center}'")),
        (
            "machine_id",
            machine.map_or_else(|| "NULL".to_owned(), |machine| format!("'{machine}'")),
        ),
        ("setup_minutes", "20".to_owned()),
        ("per_unit_minutes", "12".to_owned()),
        ("planned_minutes", "620".to_owned()),
        ("status", "'pending'".to_owned()),
    ]
}

fn reservation_defaults(
    tenant_id: Uuid,
    origin_id: Uuid,
    material_id: Uuid,
    user_id: Uuid,
) -> Vec<(&'static str, String)> {
    vec![
        ("id", "gen_random_uuid()".to_owned()),
        ("tenant_id", format!("'{tenant_id}'")),
        ("material_id", format!("'{material_id}'")),
        ("origin_kind", "'production_order'".to_owned()),
        ("origin_id", format!("'{origin_id}'")),
        ("quantity", "65.625".to_owned()),
        ("status", "'active'".to_owned()),
        ("created_by_user_id", format!("'{user_id}'")),
    ]
}

#[tokio::test]
async fn production_migration_creates_tables_indexes_and_extends_audit() {
    let result = with_isolated_resources_schema(verify_production_migration).await;
    assert_resources_checks(result, 5);
}

async fn verify_production_migration(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, manager_id) = insert_resources_tenants(&mut transaction).await?;
    let mut checks = Vec::new();

    let mut audit_accepted = true;
    for action in PREVIOUS_AUDIT_ACTIONS
        .iter()
        .chain(RESOURCES_AUDIT_ACTIONS.iter())
        .chain(ENGINEERING_AUDIT_ACTIONS.iter())
        .chain(COSTING_AUDIT_ACTIONS.iter())
        .chain(PRODUCTION_AUDIT_ACTIONS.iter())
    {
        let statement = format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', '{manager_id}', '{action}', 'production_order', \
             gen_random_uuid())"
        );
        audit_accepted &= !constraint_rejects(&mut transaction, &statement).await?;
    }
    for entity_type in PREVIOUS_AUDIT_ENTITY_TYPES
        .iter()
        .chain(RESOURCES_AUDIT_ENTITY_TYPES.iter())
        .chain(["specification_version"].iter())
        .chain(COSTING_AUDIT_ENTITY_TYPES.iter())
        .chain(["production_order"].iter())
    {
        let statement = format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', '{manager_id}', 'team.member.removed', '{entity_type}', \
             gen_random_uuid())"
        );
        audit_accepted &= !constraint_rejects(&mut transaction, &statement).await?;
    }
    for statement in [
        format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', '{manager_id}', 'production.order.exploded', \
             'production_order', gen_random_uuid())"
        ),
        format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', '{manager_id}', 'production.order.created', \
             'material_reservation', gen_random_uuid())"
        ),
    ] {
        audit_accepted &= constraint_rejects(&mut transaction, &statement).await?;
    }
    checks.push((
        "production audit actions and entity type (previous values still accepted)".to_owned(),
        audit_accepted,
    ));

    let mut tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables \
         WHERE table_schema = current_schema() \
         AND (table_name LIKE 'production\\_%' OR table_name = 'inventory_material_reservations')",
    )
    .fetch_all(&mut *transaction)
    .await?;
    tables.sort();
    // Tabelas do Ciclo 20, as de execução do Ciclo 21 (0027) e as entregas do Ciclo 22 (0028).
    checks.push((
        format!("production tables: {tables:?}"),
        tables
            == [
                "inventory_material_reservations",
                "production_labor_entries",
                "production_machine_entries",
                "production_material_consumptions",
                "production_material_losses",
                "production_order_counters",
                "production_order_materials",
                "production_order_operations",
                "production_order_pauses",
                "production_orders",
                "production_outputs",
                "production_scrap_entries",
            ],
    ));

    let indexes: Vec<(String, String)> = sqlx::query_as(
        "SELECT indexname::text, indexdef::text FROM pg_indexes \
         WHERE schemaname = current_schema() \
         AND (tablename LIKE 'production\\_%' OR tablename = 'inventory_material_reservations')",
    )
    .fetch_all(&mut *transaction)
    .await?;
    let expected_indexes = [
        "production_order_counters_pkey",
        "production_orders_tenant_id_unique",
        "production_orders_tenant_number_unique",
        "production_orders_tenant_idempotency_unique",
        "production_orders_tenant_status_idx",
        "production_orders_tenant_variant_idx",
        "production_orders_tenant_due_date_idx",
        "production_order_materials_pkey",
        "production_order_materials_material_unique",
        "production_order_operations_pkey",
        "production_order_operations_tenant_id_unique",
        "inventory_material_reservations_origin_material_unique",
        "inventory_material_reservations_active_idx",
    ];
    checks.push((
        format!("production indexes: {indexes:?}"),
        expected_indexes
            .iter()
            .all(|index| indexes.iter().any(|(actual, _)| actual == index)),
    ));
    checks.push((
        "every production and reservation index except the id primary keys starts with tenant_id"
            .to_owned(),
        indexes.iter().all(|(name, definition)| {
            name == "production_orders_pkey"
                || name == "inventory_material_reservations_pkey"
                || definition.contains("(tenant_id")
        }),
    ));
    let active_index_is_partial = indexes.iter().any(|(name, definition)| {
        name == "inventory_material_reservations_active_idx"
            && definition.contains("(tenant_id, material_id)")
            && definition.contains("WHERE (status = 'active'::text)")
    });
    checks.push((
        "active reservations have a partial (tenant_id, material_id) index".to_owned(),
        active_index_is_partial,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn production_references_enforce_tenant_scope_uniqueness_and_restrict_removal() {
    let result = with_isolated_resources_schema(verify_production_reference_constraints).await;
    assert_resources_checks(result, 20);
}

async fn verify_production_reference_constraints(
    database: PgPool,
) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let a = insert_production_references(&mut transaction, tenant_a, user_id).await?;
    let b = insert_production_references(&mut transaction, tenant_b, user_id).await?;
    let order = insert_production_order(&mut transaction, tenant_a, &a, user_id, 1).await?;
    let mut checks = Vec::new();

    // Linhas coerentes: snapshot de material, operação com máquina e reserva ativa.
    for statement in [
        costing_insert(
            "production_order_materials",
            &production_material_defaults(tenant_a, order, a.costing.material, 1),
            &[],
        ),
        costing_insert(
            "production_order_operations",
            &production_operation_defaults(
                tenant_a,
                order,
                a.costing.center,
                Some(a.costing.machine),
                10,
            ),
            &[],
        ),
        costing_insert(
            "inventory_material_reservations",
            &reservation_defaults(tenant_a, order, a.costing.material, user_id),
            &[],
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    checks.push((
        "a coherent order, snapshot line, operation and reservation are accepted".to_owned(),
        true,
    ));

    let order_defaults = production_order_defaults(tenant_a, &a, user_id, Uuid::new_v4(), 2);
    let new_order = |overrides: &[(&str, &str)]| {
        costing_insert("production_orders", &order_defaults, overrides)
    };
    let b_variant = format!("'{}'", b.costing.variant);
    let b_version = format!("'{}'", b.costing.version);
    let b_standard = format!("'{}'", b.standard);
    let other_variant = format!("'{}'", a.costing.other_variant);
    let a_standard = format!("'{}'", a.standard);
    let b_material = b.costing.material;
    let material = |material_id: Uuid, position: i32| {
        costing_insert(
            "production_order_materials",
            &production_material_defaults(tenant_a, order, material_id, position),
            &[],
        )
    };
    let operation = |center: Uuid, machine: Option<Uuid>, sequence: i32| {
        costing_insert(
            "production_order_operations",
            &production_operation_defaults(tenant_a, order, center, machine, sequence),
            &[],
        )
    };
    let reservation = |origin: Uuid, material_id: Uuid| {
        costing_insert(
            "inventory_material_reservations",
            &reservation_defaults(tenant_a, origin, material_id, user_id),
            &[],
        )
    };
    let rejected = vec![
        (
            "order rejects a variant of another tenant",
            new_order(&[("variant_id", &b_variant)]),
        ),
        (
            "order rejects a specification version of another tenant",
            new_order(&[("specification_version_id", &b_version)]),
        ),
        (
            "order rejects a version of another variant",
            new_order(&[("variant_id", &other_variant)]),
        ),
        (
            "order rejects a standard cost of another tenant",
            new_order(&[("standard_cost_id", &b_standard)]),
        ),
        (
            "order rejects a standard cost of another variant",
            new_order(&[
                ("variant_id", &other_variant),
                ("standard_cost_id", &a_standard),
            ]),
        ),
        (
            "snapshot rejects a material of another tenant",
            material(b_material, 2),
        ),
        (
            "operation rejects a work center of another tenant",
            operation(b.costing.center, None, 20),
        ),
        (
            "operation rejects a machine of another tenant",
            operation(a.costing.center, Some(b.costing.machine), 30),
        ),
        (
            "reservation rejects a material of another tenant",
            reservation(Uuid::new_v4(), b_material),
        ),
        (
            "a repeated order number in the tenant is rejected",
            new_order(&[("number", "1")]),
        ),
        (
            "a repeated idempotency key in the tenant is rejected",
            format!(
                "INSERT INTO production_orders \
                 (id, tenant_id, number, variant_id, specification_version_id, \
                  specification_version_number, quantity, status, revision, idempotency_key, \
                  created_by_user_id) \
                 SELECT gen_random_uuid(), tenant_id, 99, variant_id, specification_version_id, \
                  specification_version_number, quantity, status, revision, idempotency_key, \
                  created_by_user_id FROM production_orders WHERE id = '{order}'"
            ),
        ),
        (
            "the same material twice in an order snapshot is rejected",
            material(a.costing.material, 2),
        ),
        (
            "a second reservation of the same origin and material is rejected",
            reservation(order, a.costing.material),
        ),
        (
            "a variant used by an order cannot be removed on its own",
            format!(
                "DELETE FROM catalog_variants WHERE id = '{}'",
                a.costing.variant
            ),
        ),
        (
            "a specification version used by an order cannot be removed on its own",
            format!(
                "DELETE FROM engineering_specification_versions WHERE id = '{}'",
                a.costing.version
            ),
        ),
        (
            "a material used by a snapshot or reservation cannot be removed on its own",
            format!("DELETE FROM materials WHERE id = '{}'", a.costing.material),
        ),
        (
            "a work center used by an operation cannot be removed on its own",
            format!(
                "DELETE FROM resources_work_centers WHERE id = '{}'",
                a.costing.center
            ),
        ),
        (
            "a machine used by an operation cannot be removed on its own",
            format!(
                "DELETE FROM resources_machines WHERE id = '{}'",
                a.costing.machine
            ),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);

    // Um material usado só por uma reserva (sem snapshot) também não pode ser removido.
    sqlx::query(AssertSqlSafe(reservation(
        Uuid::new_v4(),
        a.costing.other_material,
    )))
    .execute(&mut *transaction)
    .await?;
    checks.push((
        "a material used only by a reservation cannot be removed on its own".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!(
                "DELETE FROM materials WHERE id = '{}'",
                a.costing.other_material
            ),
        )
        .await?,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn tenant_removal_cascades_through_production_and_reservations() {
    let result = with_isolated_resources_schema(verify_production_tenant_removal).await;
    assert_resources_checks(result, 2);
}

async fn verify_production_tenant_removal(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let a = insert_production_references(&mut transaction, tenant_a, user_id).await?;
    let order = insert_production_order(&mut transaction, tenant_a, &a, user_id, 1).await?;
    for statement in [
        format!(
            "INSERT INTO production_order_counters (tenant_id, next_number) \
             VALUES ('{tenant_a}', 2)"
        ),
        costing_insert(
            "production_order_materials",
            &production_material_defaults(tenant_a, order, a.costing.material, 1),
            &[],
        ),
        costing_insert(
            "production_order_operations",
            &production_operation_defaults(tenant_a, order, a.costing.center, None, 10),
            &[],
        ),
        costing_insert(
            "inventory_material_reservations",
            &reservation_defaults(tenant_a, order, a.costing.material, user_id),
            &[],
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    let mut checks = Vec::new();
    sqlx::query("SAVEPOINT production_tenant_removal")
        .execute(&mut *transaction)
        .await?;
    let removed = sqlx::query("DELETE FROM tenants WHERE id = $1")
        .bind(tenant_a)
        .execute(&mut *transaction)
        .await;
    checks.push((
        format!("tenant removal cascades through production: {removed:?}"),
        removed.is_ok(),
    ));
    let mut remaining = 0_i64;
    if removed.is_ok() {
        for table in [
            "production_order_counters",
            "production_orders",
            "production_order_materials",
            "production_order_operations",
            "inventory_material_reservations",
        ] {
            let count: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
                "SELECT count(*) FROM {table} WHERE tenant_id = '{tenant_a}'"
            )))
            .fetch_one(&mut *transaction)
            .await?;
            remaining += count;
        }
    } else {
        remaining = -1;
    }
    checks.push((
        "no production or reservation rows remain after tenant removal".to_owned(),
        remaining == 0,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

/// Valores padrão com colunas substituídas ou acrescentadas (o `costing_insert` só substitui
/// colunas já presentes).
fn with_columns(
    defaults: &[(&'static str, String)],
    extra: &[(&'static str, String)],
) -> Vec<(&'static str, String)> {
    let mut columns: Vec<(&'static str, String)> = defaults
        .iter()
        .filter(|(column, _)| !extra.iter().any(|(name, _)| name == column))
        .cloned()
        .collect();
    columns.extend(extra.iter().cloned());
    columns
}

#[tokio::test]
async fn production_orders_and_snapshot_enforce_checks_and_triggers() {
    let result = with_isolated_resources_schema(verify_production_order_constraints).await;
    assert_resources_checks(result, 56);
}

async fn verify_production_order_constraints(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let a = insert_production_references(&mut transaction, tenant_a, user_id).await?;
    let draft = insert_production_order(&mut transaction, tenant_a, &a, user_id, 1).await?;
    let user = format!("'{user_id}'");
    let planned_stamp = [
        ("planned_by_user_id", user.clone()),
        ("planned_at", "now()".to_owned()),
    ];
    let planned_id = Uuid::new_v4();
    let planned_defaults = with_columns(
        &production_order_defaults(tenant_a, &a, user_id, planned_id, 2),
        &[
            ("status", "'planned'".to_owned()),
            planned_stamp[0].clone(),
            planned_stamp[1].clone(),
        ],
    );
    let cancelled_id = Uuid::new_v4();
    let cancelled_defaults = with_columns(
        &production_order_defaults(tenant_a, &a, user_id, cancelled_id, 3),
        &[
            ("status", "'cancelled'".to_owned()),
            ("cancelled_by_user_id", user.clone()),
            ("cancelled_at", "now()".to_owned()),
            ("cancellation_reason", "'Desistência'".to_owned()),
        ],
    );
    for statement in [
        costing_insert("production_orders", &planned_defaults, &[]),
        costing_insert("production_orders", &cancelled_defaults, &[]),
        costing_insert(
            "production_order_materials",
            &production_material_defaults(tenant_a, planned_id, a.costing.material, 1),
            &[],
        ),
        costing_insert(
            "production_order_operations",
            &production_operation_defaults(tenant_a, planned_id, a.costing.center, None, 10),
            &[],
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    // Segunda versão (rascunho) da mesma variante: a FK aceita, só o gatilho recusa a troca.
    let second_version = insert_engineering_version(
        &mut transaction,
        tenant_a,
        a.costing.variant,
        2,
        "draft",
        user_id,
    )
    .await?;
    let mut checks = Vec::new();

    let order_defaults = production_order_defaults(tenant_a, &a, user_id, Uuid::new_v4(), 10);
    let new_order = |extra: &[(&'static str, &str)]| {
        let extra: Vec<(&'static str, String)> = extra
            .iter()
            .map(|(column, value)| (*column, (*value).to_owned()))
            .collect();
        costing_insert(
            "production_orders",
            &with_columns(&order_defaults, &extra),
            &[],
        )
    };
    let long_note = format!("'{}'", "x".repeat(1_001));
    let material = |overrides: &[(&str, &str)]| {
        costing_insert(
            "production_order_materials",
            &production_material_defaults(tenant_a, draft, a.costing.material, 1),
            overrides,
        )
    };
    let operation = |overrides: &[(&str, &str)]| {
        costing_insert(
            "production_order_operations",
            &production_operation_defaults(tenant_a, draft, a.costing.center, None, 10),
            overrides,
        )
    };
    let long_name = format!("'{}'", "x".repeat(101));
    let update_planned =
        |set: &str| format!("UPDATE production_orders SET {set} WHERE id = '{planned_id}'");
    let other_variant = a.costing.other_variant;
    let rejected = vec![
        (
            "specification version number below 1",
            new_order(&[("specification_version_number", "0")]),
        ),
        ("quantity 0", new_order(&[("quantity", "0")])),
        (
            "quantity above 1,000,000",
            new_order(&[("quantity", "1000001")]),
        ),
        (
            "due date before 2000",
            new_order(&[("due_date", "'1999-12-31'")]),
        ),
        ("empty note", new_order(&[("note", "''")])),
        (
            "note with surrounding spaces",
            new_order(&[("note", "' nota'")]),
        ),
        (
            "note above 1,000 characters",
            new_order(&[("note", &long_note)]),
        ),
        (
            "unknown order status",
            new_order(&[("status", "'archived'")]),
        ),
        ("revision below 1", new_order(&[("revision", "0")])),
        (
            "planned author without instant",
            new_order(&[("planned_by_user_id", &user)]),
        ),
        (
            "released author without instant",
            new_order(&[("released_by_user_id", &user)]),
        ),
        (
            "cancellation data on a non-cancelled order",
            new_order(&[
                ("cancelled_by_user_id", &user),
                ("cancelled_at", "now()"),
                ("cancellation_reason", "'Motivo'"),
            ]),
        ),
        (
            "cancelled order without cancellation data",
            new_order(&[("status", "'cancelled'")]),
        ),
        (
            "counter below 1",
            format!(
                "INSERT INTO production_order_counters (tenant_id, next_number) \
                 VALUES ('{tenant_a}', 0)"
            ),
        ),
        (
            "quantity of a planned order cannot change",
            update_planned("quantity = 51"),
        ),
        (
            "due date of a planned order cannot change",
            update_planned("due_date = '2027-01-31'"),
        ),
        (
            "note of a planned order cannot change",
            update_planned("note = 'Outra'"),
        ),
        (
            "specification version number of a planned order cannot change",
            update_planned("specification_version_number = 2"),
        ),
        (
            "specification version of a planned order cannot change",
            update_planned(&format!("specification_version_id = '{second_version}'")),
        ),
        (
            "variant of a planned order cannot change",
            update_planned(&format!("variant_id = '{other_variant}'")),
        ),
        (
            "draft → released is not a valid transition",
            format!(
                "UPDATE production_orders SET status = 'released', released_by_user_id = {user}, \
                 released_at = now(), standard_cost_id = '{}' WHERE id = '{draft}'",
                a.standard
            ),
        ),
        (
            "cancelled → draft is not a valid transition",
            format!(
                "UPDATE production_orders SET status = 'draft', cancelled_by_user_id = NULL, \
                 cancelled_at = NULL, cancellation_reason = NULL WHERE id = '{cancelled_id}'"
            ),
        ),
        (
            "an order cannot be deleted",
            format!("DELETE FROM production_orders WHERE id = '{draft}'"),
        ),
        ("material position 0", material(&[("position", "0")])),
        (
            "material position above 200",
            material(&[("position", "201")]),
        ),
        ("empty base unit", material(&[("base_unit_code", "''")])),
        ("base quantity 0", material(&[("base_quantity", "0")])),
        (
            "base quantity with 7 places",
            material(&[("base_quantity", "1.0000001")]),
        ),
        (
            "planned loss 100%",
            material(&[("planned_loss_percent", "100")]),
        ),
        (
            "negative planned loss",
            material(&[("planned_loss_percent", "-1")]),
        ),
        (
            "planned loss with 5 places",
            material(&[("planned_loss_percent", "1.00001")]),
        ),
        (
            "required quantity 0",
            material(&[("required_quantity", "0")]),
        ),
        (
            "required quantity with 7 places",
            material(&[("required_quantity", "1.0000001")]),
        ),
        ("unknown material kind", material(&[("kind", "'labor'")])),
        ("operation sequence 0", operation(&[("sequence", "0")])),
        (
            "operation sequence above 9999",
            operation(&[("sequence", "10000")]),
        ),
        ("empty operation name", operation(&[("name", "''")])),
        (
            "operation name with surrounding spaces",
            operation(&[("name", "' Corte'")]),
        ),
        (
            "operation name above 100 characters",
            operation(&[("name", &long_name)]),
        ),
        (
            "negative setup minutes",
            operation(&[("setup_minutes", "-1")]),
        ),
        (
            "setup minutes with 7 places",
            operation(&[("setup_minutes", "1.0000001")]),
        ),
        (
            "negative per unit minutes",
            operation(&[("per_unit_minutes", "-1")]),
        ),
        (
            "negative planned minutes",
            operation(&[("planned_minutes", "-1")]),
        ),
        (
            "planned minutes with 7 places",
            operation(&[("planned_minutes", "1.0000001")]),
        ),
        (
            "unknown operation status",
            operation(&[("status", "'done'")]),
        ),
        (
            "snapshot materials cannot be updated",
            format!(
                "UPDATE production_order_materials SET required_quantity = 70 \
                 WHERE order_id = '{planned_id}'"
            ),
        ),
        (
            "snapshot materials cannot be deleted",
            format!("DELETE FROM production_order_materials WHERE order_id = '{planned_id}'"),
        ),
        (
            "operations cannot be deleted",
            format!("DELETE FROM production_order_operations WHERE order_id = '{planned_id}'"),
        ),
        (
            "operation columns other than status cannot change",
            format!(
                "UPDATE production_order_operations SET name = 'Outra' \
                 WHERE order_id = '{planned_id}'"
            ),
        ),
        (
            "operation pending → completed is not a valid transition",
            format!(
                "UPDATE production_order_operations SET status = 'completed' \
                 WHERE order_id = '{planned_id}'"
            ),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);

    let accepted = [
        (
            "a draft accepts editing its fields",
            format!(
                "UPDATE production_orders SET quantity = 60, due_date = '2027-01-31', \
                 note = 'Lote', revision = 2 WHERE id = '{draft}'"
            ),
        ),
        (
            "draft → planned is accepted",
            format!(
                "UPDATE production_orders SET status = 'planned', planned_by_user_id = {user}, \
                 planned_at = now() WHERE id = '{draft}'"
            ),
        ),
        (
            "planned → cancelled is accepted",
            update_planned(&format!(
                "status = 'cancelled', cancelled_by_user_id = {user}, cancelled_at = now(), \
                 cancellation_reason = 'Desistência'"
            )),
        ),
        (
            "operation pending → in_progress with its start stamp is accepted",
            format!(
                "UPDATE production_order_operations SET status = 'in_progress', \
                 started_by_user_id = {user}, started_at = now(), \
                 status_changed_by_user_id = {user}, status_changed_at = now() \
                 WHERE order_id = '{planned_id}'"
            ),
        ),
        (
            "a planned order accepts a new revision",
            update_planned("revision = 5"),
        ),
        (
            "an order with a due date in range and a valid note is accepted",
            new_order(&[("due_date", "'2027-12-31'"), ("note", "'Coleção'")]),
        ),
    ];
    for (label, statement) in accepted {
        checks.push((
            label.to_owned(),
            !constraint_rejects(&mut transaction, &statement).await?,
        ));
    }
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn production_reservations_and_release_enforce_checks_and_triggers() {
    let result = with_isolated_resources_schema(verify_reservation_constraints).await;
    assert_resources_checks(result, 18);
}

async fn verify_reservation_constraints(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let a = insert_production_references(&mut transaction, tenant_a, user_id).await?;
    let other_standard =
        insert_costing_snapshot(&mut transaction, tenant_a, &a.costing, user_id).await?;
    let user = format!("'{user_id}'");
    let standard = format!("'{}'", a.standard);
    let released_stamp = |status: &'static str, standard: &str| {
        let mut stamp = vec![
            ("status", format!("'{status}'")),
            ("planned_by_user_id", user.clone()),
            ("planned_at", "now()".to_owned()),
            ("released_by_user_id", user.clone()),
            ("released_at", "now()".to_owned()),
            ("standard_cost_id", standard.to_owned()),
        ];
        // Da execução em diante a ordem tem autor e instante do início (migration 0027).
        if status != "released" {
            stamp.push(("started_by_user_id", user.clone()));
            stamp.push(("started_at", "now()".to_owned()));
        }
        stamp
    };
    let released_id = Uuid::new_v4();
    let planned_id = Uuid::new_v4();
    let active_origin = Uuid::new_v4();
    let released_origin = Uuid::new_v4();
    for statement in [
        costing_insert(
            "production_orders",
            &with_columns(
                &production_order_defaults(tenant_a, &a, user_id, released_id, 1),
                &released_stamp("released", &standard),
            ),
            &[],
        ),
        costing_insert(
            "production_orders",
            &with_columns(
                &production_order_defaults(tenant_a, &a, user_id, planned_id, 2),
                &[
                    ("status", "'planned'".to_owned()),
                    ("planned_by_user_id", user.clone()),
                    ("planned_at", "now()".to_owned()),
                ],
            ),
            &[],
        ),
        costing_insert(
            "inventory_material_reservations",
            &reservation_defaults(tenant_a, active_origin, a.costing.material, user_id),
            &[],
        ),
        costing_insert(
            "inventory_material_reservations",
            &with_columns(
                &reservation_defaults(tenant_a, released_origin, a.costing.material, user_id),
                &[
                    ("status", "'released'".to_owned()),
                    ("released_by_user_id", user.clone()),
                    ("released_at", "now()".to_owned()),
                    ("release_reason", "'Ordem cancelada'".to_owned()),
                ],
            ),
            &[],
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    let mut checks = Vec::new();

    let reservation_defaults_a =
        reservation_defaults(tenant_a, Uuid::new_v4(), a.costing.other_material, user_id);
    let reservation = |extra: &[(&'static str, &str)]| {
        let extra: Vec<(&'static str, String)> = extra
            .iter()
            .map(|(column, value)| (*column, (*value).to_owned()))
            .collect();
        costing_insert(
            "inventory_material_reservations",
            &with_columns(&reservation_defaults_a, &extra),
            &[],
        )
    };
    let long_reason = format!("'{}'", "x".repeat(501));
    let order = |status: &'static str, number: i32, standard: &str| {
        costing_insert(
            "production_orders",
            &with_columns(
                &production_order_defaults(tenant_a, &a, user_id, Uuid::new_v4(), number),
                &released_stamp(status, standard),
            ),
            &[],
        )
    };
    let rejected = vec![
        ("reservation quantity 0", reservation(&[("quantity", "0")])),
        (
            "negative reservation quantity",
            reservation(&[("quantity", "-1")]),
        ),
        (
            "reservation quantity with 7 places",
            reservation(&[("quantity", "1.0000001")]),
        ),
        (
            "unknown origin kind",
            reservation(&[("origin_kind", "'purchase'")]),
        ),
        (
            "unknown reservation status",
            reservation(&[("status", "'cancelled'")]),
        ),
        (
            "active reservation with release data",
            reservation(&[
                ("released_by_user_id", &user),
                ("released_at", "now()"),
                ("release_reason", "'Motivo'"),
            ]),
        ),
        (
            "released reservation without release data",
            reservation(&[("status", "'released'")]),
        ),
        (
            "release reason above 500 characters",
            reservation(&[
                ("status", "'released'"),
                ("released_by_user_id", &user),
                ("released_at", "now()"),
                ("release_reason", &long_reason),
            ]),
        ),
        (
            "released → active is not allowed",
            format!(
                "UPDATE inventory_material_reservations SET status = 'active', \
                 released_by_user_id = NULL, released_at = NULL, release_reason = NULL \
                 WHERE origin_id = '{released_origin}'"
            ),
        ),
        (
            "reservation quantity cannot change",
            format!(
                "UPDATE inventory_material_reservations SET quantity = 1 \
                 WHERE origin_id = '{active_origin}'"
            ),
        ),
        (
            "a reservation cannot be deleted",
            format!(
                "DELETE FROM inventory_material_reservations WHERE origin_id = '{active_origin}'"
            ),
        ),
        (
            "released order without standard cost",
            order("released", 10, "NULL"),
        ),
        (
            "order in progress without standard cost",
            order("in_progress", 11, "NULL"),
        ),
        (
            "closed order without standard cost",
            order("closed", 12, "NULL"),
        ),
        (
            "the frozen standard cost cannot change",
            format!(
                "UPDATE production_orders SET standard_cost_id = '{other_standard}' \
                 WHERE id = '{released_id}'"
            ),
        ),
        (
            "the frozen standard cost cannot be cleared",
            format!(
                "UPDATE production_orders SET standard_cost_id = NULL WHERE id = '{released_id}'"
            ),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);

    let accepted = [
        (
            "active → released with release data is accepted",
            format!(
                "UPDATE inventory_material_reservations SET status = 'released', \
                 released_by_user_id = {user}, released_at = now(), \
                 release_reason = 'Ordem cancelada' WHERE origin_id = '{active_origin}'"
            ),
        ),
        (
            "planned → released freezing the standard cost is accepted",
            format!(
                "UPDATE production_orders SET status = 'released', \
                 released_by_user_id = {user}, released_at = now(), \
                 standard_cost_id = {standard} WHERE id = '{planned_id}'"
            ),
        ),
    ];
    for (label, statement) in accepted {
        checks.push((
            label.to_owned(),
            !constraint_rejects(&mut transaction, &statement).await?,
        ));
    }
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn production_cancellation_and_release_reasons_are_clean_text() {
    let result = with_isolated_resources_schema(verify_cancellation_constraints).await;
    assert_resources_checks(result, 11);
}

async fn verify_cancellation_constraints(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let a = insert_production_references(&mut transaction, tenant_a, user_id).await?;
    let user = format!("'{user_id}'");
    let started = |status: &'static str, order_id: Uuid, number: i32| {
        let mut columns = vec![
            ("status", format!("'{status}'")),
            ("planned_by_user_id", user.clone()),
            ("planned_at", "now()".to_owned()),
            ("released_by_user_id", user.clone()),
            ("released_at", "now()".to_owned()),
            ("standard_cost_id", format!("'{}'", a.standard)),
        ];
        // Ordem em produção tem autor e instante do início (migration 0027).
        if status != "released" {
            columns.push(("started_by_user_id", user.clone()));
            columns.push(("started_at", "now()".to_owned()));
        }
        costing_insert(
            "production_orders",
            &with_columns(
                &production_order_defaults(tenant_a, &a, user_id, order_id, number),
                &columns,
            ),
            &[],
        )
    };
    let released_id = Uuid::new_v4();
    let in_progress_id = Uuid::new_v4();
    for statement in [
        started("released", released_id, 1),
        started("in_progress", in_progress_id, 2),
        costing_insert(
            "inventory_material_reservations",
            &reservation_defaults(tenant_a, released_id, a.costing.material, user_id),
            &[],
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    let mut checks = Vec::new();
    let cancel = |order_id: Uuid, reason: &str| {
        format!(
            "UPDATE production_orders SET status = 'cancelled', cancelled_by_user_id = {user}, \
             cancelled_at = now(), cancellation_reason = {reason} WHERE id = '{order_id}'"
        )
    };
    let release_reservation = |reason: &str| {
        format!(
            "UPDATE inventory_material_reservations SET status = 'released', \
             released_by_user_id = {user}, released_at = now(), release_reason = {reason} \
             WHERE origin_id = '{released_id}'"
        )
    };
    let long = format!("'{}'", "x".repeat(501));
    let rejected = vec![
        ("empty cancellation reason", cancel(released_id, "''")),
        ("blank cancellation reason", cancel(released_id, "'   '")),
        (
            "cancellation reason with surrounding spaces",
            cancel(released_id, "' motivo '"),
        ),
        (
            "cancellation reason above 500 characters",
            cancel(released_id, &long),
        ),
        ("empty release reason", release_reservation("''")),
        ("blank release reason", release_reservation("'   '")),
        (
            "release reason with surrounding spaces",
            release_reservation("'motivo '"),
        ),
        (
            "release reason above 500 characters",
            release_reservation(&long),
        ),
        (
            "in_progress → cancelled is not allowed",
            cancel(in_progress_id, "'Motivo'"),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);

    // released → cancelled com as reservas liberadas na mesma transação.
    sqlx::query("SAVEPOINT production_cancel_released")
        .execute(&mut *transaction)
        .await?;
    let reservations = sqlx::query(AssertSqlSafe(release_reservation("'Cliente cancelou'")))
        .execute(&mut *transaction)
        .await;
    let order = sqlx::query(AssertSqlSafe(cancel(released_id, "'Cliente cancelou'")))
        .execute(&mut *transaction)
        .await;
    checks.push((
        format!("released reservations are accepted: {reservations:?}"),
        reservations.is_ok(),
    ));
    checks.push((
        format!("released → cancelled is accepted: {order:?}"),
        order.is_ok(),
    ));
    sqlx::query("ROLLBACK TO SAVEPOINT production_cancel_released")
        .execute(&mut *transaction)
        .await?;
    transaction.rollback().await?;
    Ok(checks)
}

// --- Execução da produção (Ciclo 21, ADR-023, migration 0027) ---

const EXECUTION_AUDIT_ACTIONS: [&str; 17] = [
    "production.order.started",
    "production.order.paused",
    "production.order.resumed",
    "production.operation.started",
    "production.operation.paused",
    "production.operation.resumed",
    "production.operation.completed",
    "production.material_consumption.recorded",
    "production.material_consumption.reversed",
    "production.material_loss.recorded",
    "production.material_loss.reversed",
    "production.labor_entry.recorded",
    "production.labor_entry.reversed",
    "production.machine_entry.recorded",
    "production.machine_entry.reversed",
    "production.scrap_entry.recorded",
    "production.scrap_entry.reversed",
];

const EXECUTION_AUDIT_ENTITY_TYPES: [&str; 6] = [
    "production_operation",
    "production_material_consumption",
    "production_material_loss",
    "production_labor_entry",
    "production_machine_entry",
    "production_scrap_entry",
];

/// Ordem em produção, outra ordem em produção, operações, colaborador, segundo centro e
/// movimentos de saída de produção de um tenant.
struct ExecutionFixture {
    references: ProductionReferences,
    order: Uuid,
    /// Operação da `order` no centro `references.costing.center`.
    operation: Uuid,
    /// Operação de uma segunda ordem em produção do mesmo tenant.
    other_operation: Uuid,
    other_center: Uuid,
    employee: Uuid,
    movements: [Uuid; 6],
}

fn started_order_columns(user: &str, standard: Uuid) -> Vec<(&'static str, String)> {
    vec![
        ("status", "'in_progress'".to_owned()),
        ("planned_by_user_id", user.to_owned()),
        ("planned_at", "now()".to_owned()),
        ("released_by_user_id", user.to_owned()),
        ("released_at", "now()".to_owned()),
        ("standard_cost_id", format!("'{standard}'")),
        ("started_by_user_id", user.to_owned()),
        ("started_at", "now()".to_owned()),
    ]
}

async fn insert_execution_fixture(
    transaction: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    user_id: Uuid,
) -> TestResult<ExecutionFixture> {
    let references = insert_production_references(transaction, tenant_id, user_id).await?;
    let user = format!("'{user_id}'");
    let order = Uuid::new_v4();
    let other_order = Uuid::new_v4();
    let operation = Uuid::new_v4();
    let other_operation = Uuid::new_v4();
    let other_center = Uuid::new_v4();
    let job_function = Uuid::new_v4();
    let employee = Uuid::new_v4();
    let movements = [(); 6].map(|()| Uuid::new_v4());
    let center = references.costing.center;
    let material = references.costing.material;
    let mut statements = Vec::new();
    for (id, number) in [(order, 1), (other_order, 2)] {
        statements.push(costing_insert(
            "production_orders",
            &with_columns(
                &production_order_defaults(tenant_id, &references, user_id, id, number),
                &started_order_columns(&user, references.standard),
            ),
            &[],
        ));
    }
    for (id, order_id) in [(operation, order), (other_operation, other_order)] {
        statements.push(costing_insert(
            "production_order_operations",
            &with_columns(
                &production_operation_defaults(tenant_id, order_id, center, None, 10),
                &[
                    ("id", format!("'{id}'")),
                    ("status", "'in_progress'".to_owned()),
                    ("started_by_user_id", user.clone()),
                    ("started_at", "now()".to_owned()),
                    ("status_changed_by_user_id", user.clone()),
                    ("status_changed_at", "now()".to_owned()),
                ],
            ),
            &[],
        ));
    }
    statements.push(format!(
        "INSERT INTO resources_work_centers (id, tenant_id, name, code, status) \
         VALUES ('{other_center}', '{tenant_id}', 'Corte', 'CORTE', 'active')"
    ));
    statements.push(format!(
        "INSERT INTO resources_job_functions (id, tenant_id, name, status) \
         VALUES ('{job_function}', '{tenant_id}', 'Costureira', 'active')"
    ));
    statements.push(format!(
        "INSERT INTO resources_employees (id, tenant_id, job_function_id, name, status) \
         VALUES ('{employee}', '{tenant_id}', '{job_function}', 'Ana', 'active')"
    ));
    for movement in movements {
        statements.push(format!(
            "INSERT INTO inventory_material_stock_movements \
             (id, tenant_id, location_id, material_id, movement_type, quantity_delta, \
              input_quantity, unit_code, reason_key, idempotency_key, balance_after, actor_user_id) \
             SELECT '{movement}', '{tenant_id}', id, '{material}', 'outbound', -1, -1, 'm', \
             'production_consumption', gen_random_uuid(), 0, {user} \
             FROM inventory_locations WHERE tenant_id = '{tenant_id}'"
        ));
    }
    for statement in statements {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut **transaction)
            .await?;
    }
    Ok(ExecutionFixture {
        references,
        order,
        operation,
        other_operation,
        other_center,
        employee,
        movements,
    })
}

/// Colunas comuns de um apontamento sem estorno.
fn entry_common(tenant_id: Uuid, order: Uuid, user_id: Uuid) -> Vec<(&'static str, String)> {
    vec![
        ("id", "gen_random_uuid()".to_owned()),
        ("tenant_id", format!("'{tenant_id}'")),
        ("order_id", format!("'{order}'")),
        ("idempotency_key", "gen_random_uuid()".to_owned()),
        ("recorded_by_user_id", format!("'{user_id}'")),
    ]
}

fn consumption_defaults(
    fixture: &ExecutionFixture,
    tenant_id: Uuid,
    user_id: Uuid,
    movement: Uuid,
) -> Vec<(&'static str, String)> {
    with_columns(
        &entry_common(tenant_id, fixture.order, user_id),
        &[
            (
                "material_id",
                format!("'{}'", fixture.references.costing.material),
            ),
            ("input_quantity", "60".to_owned()),
            ("unit_code", "'m'".to_owned()),
            ("base_quantity", "60".to_owned()),
            ("from_reservation_quantity", "55".to_owned()),
            ("over_planned_quantity", "5".to_owned()),
            ("reason", "'Corte refeito'".to_owned()),
            ("is_rework", "false".to_owned()),
            ("movement_id", format!("'{movement}'")),
        ],
    )
}

fn loss_defaults(
    fixture: &ExecutionFixture,
    tenant_id: Uuid,
    user_id: Uuid,
    movement: Uuid,
) -> Vec<(&'static str, String)> {
    with_columns(
        &entry_common(tenant_id, fixture.order, user_id),
        &[
            (
                "material_id",
                format!("'{}'", fixture.references.costing.material),
            ),
            ("input_quantity", "200".to_owned()),
            ("unit_code", "'cm'".to_owned()),
            ("base_quantity", "2".to_owned()),
            ("reason", "'Malha danificada'".to_owned()),
            ("movement_id", format!("'{movement}'")),
        ],
    )
}

fn labor_defaults(
    fixture: &ExecutionFixture,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Vec<(&'static str, String)> {
    with_columns(
        &entry_common(tenant_id, fixture.order, user_id),
        &[
            ("operation_id", format!("'{}'", fixture.operation)),
            ("employee_id", format!("'{}'", fixture.employee)),
            (
                "work_center_id",
                format!("'{}'", fixture.references.costing.center),
            ),
            ("hours", "2.5".to_owned()),
            ("work_date", "'2026-12-17'".to_owned()),
            ("is_rework", "false".to_owned()),
            (
                "labor_rate_id",
                format!("'{}'", fixture.references.costing.labor_rate),
            ),
            ("hourly_rate", "30".to_owned()),
        ],
    )
}

fn machine_defaults(
    fixture: &ExecutionFixture,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Vec<(&'static str, String)> {
    with_columns(
        &entry_common(tenant_id, fixture.order, user_id),
        &[
            ("operation_id", format!("'{}'", fixture.operation)),
            (
                "machine_id",
                format!("'{}'", fixture.references.costing.machine),
            ),
            (
                "work_center_id",
                format!("'{}'", fixture.references.costing.center),
            ),
            ("hours", "1.75".to_owned()),
            ("work_date", "'2026-12-17'".to_owned()),
            ("is_rework", "false".to_owned()),
            (
                "machine_rate_id",
                format!("'{}'", fixture.references.costing.machine_rate),
            ),
            ("hourly_rate", "6".to_owned()),
            ("depreciation_rate", "4".to_owned()),
            ("energy_rate", "1.5".to_owned()),
            ("maintenance_rate", "0.5".to_owned()),
        ],
    )
}

fn scrap_defaults(
    fixture: &ExecutionFixture,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Vec<(&'static str, String)> {
    with_columns(
        &entry_common(tenant_id, fixture.order, user_id),
        &[
            ("operation_id", format!("'{}'", fixture.operation)),
            ("quantity", "3".to_owned()),
            ("reason", "'Costura torta'".to_owned()),
        ],
    )
}

#[tokio::test]
async fn production_execution_migration_extends_reservations_movements_and_audit() {
    let result = with_isolated_resources_schema(verify_execution_migration).await;
    assert_resources_checks(result, 12);
}

async fn verify_execution_migration(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let fixture = insert_execution_fixture(&mut transaction, tenant_a, user_id).await?;
    let a = &fixture.references;
    let user = format!("'{user_id}'");
    let mut checks = Vec::new();

    let mut audit_accepted = true;
    for action in PREVIOUS_AUDIT_ACTIONS
        .iter()
        .chain(RESOURCES_AUDIT_ACTIONS.iter())
        .chain(ENGINEERING_AUDIT_ACTIONS.iter())
        .chain(COSTING_AUDIT_ACTIONS.iter())
        .chain(PRODUCTION_AUDIT_ACTIONS.iter())
        .chain(EXECUTION_AUDIT_ACTIONS.iter())
    {
        let statement = format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', {user}, '{action}', 'production_order', gen_random_uuid())"
        );
        audit_accepted &= !constraint_rejects(&mut transaction, &statement).await?;
    }
    for entity_type in PREVIOUS_AUDIT_ENTITY_TYPES
        .iter()
        .chain(RESOURCES_AUDIT_ENTITY_TYPES.iter())
        .chain(["specification_version"].iter())
        .chain(COSTING_AUDIT_ENTITY_TYPES.iter())
        .chain(["production_order"].iter())
        .chain(EXECUTION_AUDIT_ENTITY_TYPES.iter())
    {
        let statement = format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', {user}, 'team.member.removed', '{entity_type}', \
             gen_random_uuid())"
        );
        audit_accepted &= !constraint_rejects(&mut transaction, &statement).await?;
    }
    checks.push((
        "execution audit actions and entity types (previous values still accepted)".to_owned(),
        audit_accepted,
    ));
    let audit_rejects_unknown = constraint_rejects(
        &mut transaction,
        &format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', {user}, 'production.order.exploded', 'production_order', \
             gen_random_uuid())"
        ),
    )
    .await?
        && constraint_rejects(
            &mut transaction,
            &format!(
                "INSERT INTO audit_events \
                 (tenant_id, actor_user_id, action, entity_type, entity_id) \
                 VALUES ('{tenant_a}', {user}, 'production.order.started', 'production_entry', \
                 gen_random_uuid())"
            ),
        )
        .await?;
    checks.push((
        "unknown audit actions and entity types are still rejected".to_owned(),
        audit_rejects_unknown,
    ));

    // Motivos de movimento: os três de produção somam-se aos vigentes.
    let movement = |reason: &str, movement_type: &str, delta: &str| {
        format!(
            "INSERT INTO inventory_material_stock_movements \
             (tenant_id, location_id, material_id, movement_type, quantity_delta, input_quantity, \
              unit_code, reason_key, idempotency_key, balance_after, actor_user_id) \
             SELECT '{tenant_a}', id, '{}', '{movement_type}', {delta}, {delta}, 'm', '{reason}', \
             gen_random_uuid(), 10, {user} FROM inventory_locations WHERE tenant_id = '{tenant_a}'",
            a.costing.material
        )
    };
    let mut reasons_accepted = true;
    for (reason, movement_type, delta) in [
        ("production_consumption", "outbound", "-1"),
        ("production_loss", "outbound", "-1"),
        ("production_return", "inbound", "1"),
        ("opening_stock", "inbound", "1"),
        ("inventory_count", "adjustment", "1"),
        ("damage", "outbound", "-1"),
        ("loss", "outbound", "-1"),
        ("internal_use", "outbound", "-1"),
        ("return", "inbound", "1"),
        ("purchase_receipt", "inbound", "1"),
    ] {
        reasons_accepted &=
            !constraint_rejects(&mut transaction, &movement(reason, movement_type, delta)).await?;
    }
    checks.push((
        "production movement reasons are accepted and the previous ones still are".to_owned(),
        reasons_accepted,
    ));
    checks.push((
        "an unknown movement reason is rejected".to_owned(),
        constraint_rejects(
            &mut transaction,
            &movement("production_scrap", "outbound", "-1"),
        )
        .await?,
    ));

    // Reserva: `consumed_quantity` entre 0 e a quantidade, com até 6 casas; só muda em
    // reserva ativa.
    let active_origin = fixture.order;
    let released_origin = Uuid::new_v4();
    for statement in [
        costing_insert(
            "inventory_material_reservations",
            &reservation_defaults(tenant_a, active_origin, a.costing.material, user_id),
            &[],
        ),
        costing_insert(
            "inventory_material_reservations",
            &with_columns(
                &reservation_defaults(tenant_a, released_origin, a.costing.material, user_id),
                &[
                    ("status", "'released'".to_owned()),
                    ("released_by_user_id", user.clone()),
                    ("released_at", "now()".to_owned()),
                    ("release_reason", "'Ordem cancelada'".to_owned()),
                ],
            ),
            &[],
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    let consume = |origin: Uuid, value: &str| {
        format!(
            "UPDATE inventory_material_reservations SET consumed_quantity = {value} \
             WHERE origin_id = '{origin}'"
        )
    };
    let default_consumed: rust_decimal::Decimal = sqlx::query_scalar(
        "SELECT consumed_quantity FROM inventory_material_reservations WHERE origin_id = $1",
    )
    .bind(active_origin)
    .fetch_one(&mut *transaction)
    .await?;
    checks.push((
        format!("consumed quantity starts at zero: {default_consumed}"),
        default_consumed.is_zero(),
    ));
    let rejected = vec![
        ("negative consumed quantity", consume(active_origin, "-1")),
        (
            "consumed quantity above the reserved quantity",
            consume(active_origin, "65.625001"),
        ),
        (
            "consumed quantity with 7 places",
            consume(active_origin, "1.0000001"),
        ),
        (
            "a released reservation does not change its consumed quantity",
            consume(released_origin, "1"),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);
    let accepted = [
        (
            "an active reservation records its consumed quantity",
            consume(active_origin, "60"),
        ),
        (
            "an active reservation restores its consumed quantity",
            consume(active_origin, "5.625"),
        ),
        (
            "active → released is still accepted",
            format!(
                "UPDATE inventory_material_reservations SET status = 'released', \
                 released_by_user_id = {user}, released_at = now(), \
                 release_reason = 'Ordem cancelada' WHERE origin_id = '{active_origin}'"
            ),
        ),
    ];
    for (label, statement) in accepted {
        checks.push((
            label.to_owned(),
            !constraint_rejects(&mut transaction, &statement).await?,
        ));
    }
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn production_execution_orders_operations_and_pauses_enforce_checks_and_triggers() {
    let result = with_isolated_resources_schema(verify_execution_state_constraints).await;
    assert_resources_checks(result, 22);
}

async fn verify_execution_state_constraints(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let fixture = insert_execution_fixture(&mut transaction, tenant_a, user_id).await?;
    let a = &fixture.references;
    let user = format!("'{user_id}'");
    let released_id = Uuid::new_v4();
    sqlx::query(AssertSqlSafe(costing_insert(
        "production_orders",
        &with_columns(
            &production_order_defaults(tenant_a, a, user_id, released_id, 3),
            &[
                ("status", "'released'".to_owned()),
                ("planned_by_user_id", user.clone()),
                ("planned_at", "now()".to_owned()),
                ("released_by_user_id", user.clone()),
                ("released_at", "now()".to_owned()),
                ("standard_cost_id", format!("'{}'", a.standard)),
            ],
        ),
        &[],
    )))
    .execute(&mut *transaction)
    .await?;
    let pending_operation = Uuid::new_v4();
    sqlx::query(AssertSqlSafe(costing_insert(
        "production_order_operations",
        &with_columns(
            &production_operation_defaults(tenant_a, fixture.order, a.costing.center, None, 20),
            &[("id", format!("'{pending_operation}'"))],
        ),
        &[],
    )))
    .execute(&mut *transaction)
    .await?;
    let mut checks = Vec::new();
    let order = fixture.order;
    let new_order = |number: i32, extra: &[(&'static str, String)]| {
        costing_insert(
            "production_orders",
            &with_columns(
                &with_columns(
                    &production_order_defaults(tenant_a, a, user_id, Uuid::new_v4(), number),
                    &started_order_columns(&user, a.standard),
                ),
                extra,
            ),
            &[],
        )
    };
    let operation = |id: Uuid, set: &str| {
        format!("UPDATE production_order_operations SET {set} WHERE id = '{id}'")
    };
    let pause = |order_id: Uuid, reason: &str| {
        format!(
            "INSERT INTO production_order_pauses (id, tenant_id, order_id, paused_by_user_id, \
             reason) VALUES (gen_random_uuid(), '{tenant_a}', '{order_id}', {user}, {reason})"
        )
    };
    let long_reason = format!("'{}'", "x".repeat(501));
    let rejected = vec![
        (
            "an order in progress without its start",
            new_order(
                10,
                &[
                    ("started_by_user_id", "NULL".to_owned()),
                    ("started_at", "NULL".to_owned()),
                ],
            ),
        ),
        (
            "a start author without the instant",
            new_order(11, &[("started_at", "NULL".to_owned())]),
        ),
        (
            "released → in_progress without the start stamp",
            format!(
                "UPDATE production_orders SET status = 'in_progress' WHERE id = '{released_id}'"
            ),
        ),
        (
            "the start of an order cannot change",
            format!(
                "UPDATE production_orders SET started_at = now() - interval '1 day' \
                 WHERE id = '{order}'"
            ),
        ),
        (
            "a start stamp cannot be set outside released → in_progress",
            format!(
                "UPDATE production_orders SET started_by_user_id = {user}, started_at = now() \
                 WHERE id = '{released_id}'"
            ),
        ),
        (
            "a started operation without its start stamp",
            operation(
                pending_operation,
                &format!(
                    "status = 'in_progress', status_changed_by_user_id = {user}, \
                     status_changed_at = now()"
                ),
            ),
        ),
        (
            "an operation start cannot change",
            operation(fixture.operation, "started_at = now() - interval '1 day'"),
        ),
        (
            "a completed operation without the completion stamp",
            operation(fixture.operation, "status = 'completed'"),
        ),
        (
            "completion data on an operation in progress",
            operation(
                fixture.operation,
                &format!("completed_by_user_id = {user}, completed_at = now()"),
            ),
        ),
        (
            "execution columns of an operation do not change without a transition",
            operation(
                fixture.operation,
                "status_changed_at = now() + interval '1 hour'",
            ),
        ),
        ("a pause without reason", pause(order, "NULL")),
        ("an empty pause reason", pause(order, "''")),
        (
            "a pause reason with surrounding spaces",
            pause(order, "' parada '"),
        ),
        (
            "a pause reason above 500 characters",
            pause(order, &long_reason),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);

    let accepted = [
        (
            "released → in_progress with the start stamp is accepted",
            format!(
                "UPDATE production_orders SET status = 'in_progress', started_by_user_id = {user}, \
                 started_at = now() WHERE id = '{released_id}'"
            ),
        ),
        (
            "in_progress → completed with the completion stamp is accepted",
            operation(
                fixture.operation,
                &format!(
                    "status = 'completed', completed_by_user_id = {user}, completed_at = now(), \
                     status_changed_by_user_id = {user}, status_changed_at = now()"
                ),
            ),
        ),
        (
            "a pause with a reason is accepted",
            pause(order, "'Falta de energia'"),
        ),
    ];
    for (label, statement) in accepted {
        checks.push((
            label.to_owned(),
            !constraint_rejects(&mut transaction, &statement).await?,
        ));
    }
    sqlx::query(AssertSqlSafe(pause(order, "'Falta de energia'")))
        .execute(&mut *transaction)
        .await?;
    let resume = format!(
        "UPDATE production_order_pauses SET resumed_by_user_id = {user}, resumed_at = now() \
         WHERE order_id = '{order}'"
    );
    let rejected = vec![
        (
            "a second open pause of the same order",
            pause(order, "'Outra parada'"),
        ),
        (
            "a resume author without the instant",
            format!(
                "UPDATE production_order_pauses SET resumed_by_user_id = {user} \
                 WHERE order_id = '{order}'"
            ),
        ),
        (
            "a pause reason cannot change",
            format!(
                "UPDATE production_order_pauses SET reason = 'Outra' WHERE order_id = '{order}'"
            ),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);
    sqlx::query(AssertSqlSafe(resume.clone()))
        .execute(&mut *transaction)
        .await?;
    let rejected = vec![
        ("a pause is resumed only once", resume),
        (
            "a pause cannot be deleted",
            format!("DELETE FROM production_order_pauses WHERE order_id = '{order}'"),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn production_entries_are_immutable_reversed_once_and_tenant_scoped() {
    let result = with_isolated_resources_schema(verify_entry_constraints).await;
    assert_resources_checks(result, 74);
}

async fn verify_entry_constraints(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let fixture = insert_execution_fixture(&mut transaction, tenant_a, user_id).await?;
    let foreign = insert_execution_fixture(&mut transaction, tenant_b, user_id).await?;
    let user = format!("'{user_id}'");
    let mut checks = Vec::new();

    // Um apontamento coerente de cada tipo.
    let ids = [(); 5].map(|()| Uuid::new_v4());
    let tables = [
        "production_material_consumptions",
        "production_material_losses",
        "production_labor_entries",
        "production_machine_entries",
        "production_scrap_entries",
    ];
    let defaults = [
        consumption_defaults(&fixture, tenant_a, user_id, fixture.movements[0]),
        loss_defaults(&fixture, tenant_a, user_id, fixture.movements[1]),
        labor_defaults(&fixture, tenant_a, user_id),
        machine_defaults(&fixture, tenant_a, user_id),
        scrap_defaults(&fixture, tenant_a, user_id),
    ];
    for ((table, columns), id) in tables.iter().zip(&defaults).zip(ids) {
        let statement = costing_insert(
            table,
            &with_columns(columns, &[("id", format!("'{id}'"))]),
            &[],
        );
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    checks.push(("a coherent entry of each kind is accepted".to_owned(), true));

    let consumption = |overrides: &[(&str, &str)]| {
        costing_insert(
            "production_material_consumptions",
            &consumption_defaults(&fixture, tenant_a, user_id, fixture.movements[2]),
            overrides,
        )
    };
    let loss = |overrides: &[(&str, &str)]| {
        costing_insert(
            "production_material_losses",
            &loss_defaults(&fixture, tenant_a, user_id, fixture.movements[3]),
            overrides,
        )
    };
    let labor = |overrides: &[(&str, &str)]| {
        costing_insert(
            "production_labor_entries",
            &labor_defaults(&fixture, tenant_a, user_id),
            overrides,
        )
    };
    let machine = |overrides: &[(&str, &str)]| {
        costing_insert(
            "production_machine_entries",
            &machine_defaults(&fixture, tenant_a, user_id),
            overrides,
        )
    };
    let scrap = |overrides: &[(&str, &str)]| {
        costing_insert(
            "production_scrap_entries",
            &scrap_defaults(&fixture, tenant_a, user_id),
            overrides,
        )
    };
    let quoted = |id: Uuid| format!("'{id}'");
    let b_material = quoted(foreign.references.costing.material);
    let b_movement = quoted(foreign.movements[0]);
    let b_operation = quoted(foreign.operation);
    let b_employee = quoted(foreign.employee);
    let b_machine = quoted(foreign.references.costing.machine);
    let b_labor_rate = quoted(foreign.references.costing.labor_rate);
    let b_machine_rate = quoted(foreign.references.costing.machine_rate);
    let other_operation = quoted(fixture.other_operation);
    let other_center = quoted(fixture.other_center);
    let other_material = quoted(fixture.references.costing.other_material);
    let long_reason = format!("'{}'", "x".repeat(501));
    let rejected = vec![
        // Consumo.
        (
            "consumption input quantity 0",
            consumption(&[("input_quantity", "0")]),
        ),
        (
            "consumption base quantity with 7 places",
            consumption(&[("base_quantity", "60.0000001")]),
        ),
        (
            "negative quantity from the reservation",
            consumption(&[
                ("from_reservation_quantity", "-1"),
                ("over_planned_quantity", "61"),
            ]),
        ),
        (
            "reservation plus over-planned different from the base quantity",
            consumption(&[("over_planned_quantity", "6")]),
        ),
        (
            "over-planned consumption without a reason",
            consumption(&[("reason", "NULL")]),
        ),
        (
            "an empty consumption reason",
            consumption(&[("reason", "''")]),
        ),
        (
            "a consumption reason above 500 characters",
            consumption(&[("reason", &long_reason)]),
        ),
        (
            "consumption of a material of another tenant",
            consumption(&[("material_id", &b_material)]),
        ),
        (
            "consumption in a unit not enabled for the material",
            consumption(&[("material_id", &other_material), ("unit_code", "'cm'")]),
        ),
        (
            "consumption pointing to a movement of another tenant",
            consumption(&[("movement_id", &b_movement)]),
        ),
        (
            "return movement without a reversal",
            costing_insert(
                "production_material_consumptions",
                &with_columns(
                    &consumption_defaults(&fixture, tenant_a, user_id, fixture.movements[2]),
                    &[("return_movement_id", quoted(fixture.movements[4]))],
                ),
                &[],
            ),
        ),
        // Perda.
        ("loss without reason", loss(&[("reason", "NULL")])),
        ("loss base quantity 0", loss(&[("base_quantity", "0")])),
        (
            "loss of a material of another tenant",
            loss(&[("material_id", &b_material)]),
        ),
        // Mão de obra.
        ("labor hours 0", labor(&[("hours", "0")])),
        ("labor hours above 24", labor(&[("hours", "24.0001")])),
        ("labor hours with 5 places", labor(&[("hours", "1.00001")])),
        (
            "labor work date before 2000",
            labor(&[("work_date", "'1999-12-31'")]),
        ),
        (
            "labor rate id without the hourly rate",
            labor(&[("hourly_rate", "NULL")]),
        ),
        (
            "negative labor hourly rate",
            labor(&[("hourly_rate", "-1")]),
        ),
        (
            "labor on an operation of another order",
            labor(&[("operation_id", &other_operation)]),
        ),
        (
            "labor on an operation of another tenant",
            labor(&[("operation_id", &b_operation)]),
        ),
        (
            "labor in a work center other than the operation's",
            labor(&[("work_center_id", &other_center)]),
        ),
        (
            "labor of an employee of another tenant",
            labor(&[("employee_id", &b_employee)]),
        ),
        (
            "labor with a rate of another tenant",
            labor(&[("labor_rate_id", &b_labor_rate)]),
        ),
        // Máquina.
        ("machine hours 0", machine(&[("hours", "0")])),
        (
            "machine rate components that do not add up",
            machine(&[("energy_rate", "2")]),
        ),
        (
            "machine rate id without the components",
            machine(&[("depreciation_rate", "NULL")]),
        ),
        (
            "machine of another tenant",
            machine(&[("machine_id", &b_machine)]),
        ),
        (
            "machine rate of another tenant",
            machine(&[("machine_rate_id", &b_machine_rate)]),
        ),
        (
            "machine entry in a work center other than the operation's",
            machine(&[("work_center_id", &other_center)]),
        ),
        // Refugo.
        ("scrap quantity 0", scrap(&[("quantity", "0")])),
        (
            "scrap quantity above 1,000,000",
            scrap(&[("quantity", "1000001")]),
        ),
        ("scrap without reason", scrap(&[("reason", "NULL")])),
        (
            "scrap on an operation of another order",
            scrap(&[("operation_id", &other_operation)]),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);
    let accepted = [
        (
            "consumption fully within the reservation needs no reason",
            consumption(&[
                ("from_reservation_quantity", "60"),
                ("over_planned_quantity", "0"),
                ("reason", "NULL"),
            ]),
        ),
        (
            "a labor entry without a rate is accepted",
            labor(&[("labor_rate_id", "NULL"), ("hourly_rate", "NULL")]),
        ),
        (
            "a scrap entry without an operation is accepted",
            scrap(&[("operation_id", "NULL")]),
        ),
    ];
    for (label, statement) in accepted {
        checks.push((
            label.to_owned(),
            !constraint_rejects(&mut transaction, &statement).await?,
        ));
    }

    // Idempotência, imutabilidade e estorno único, para cada tipo.
    for (index, (table, id)) in tables.iter().zip(ids).enumerate() {
        let duplicate = format!("INSERT INTO {table} SELECT * FROM {table} WHERE id = '{id}'");
        let return_movement = if index < 2 {
            format!(", return_movement_id = '{}'", fixture.movements[4 + index])
        } else {
            String::new()
        };
        let reverse = format!(
            "UPDATE {table} SET reversed_by_user_id = {user}, reversed_at = now(), \
             reversal_reason = 'Lançado em duplicidade', \
             reversal_idempotency_key = gen_random_uuid(){return_movement} WHERE id = '{id}'"
        );
        let partial = format!(
            "UPDATE {table} SET reversed_by_user_id = {user}, reversed_at = now() \
             WHERE id = '{id}'"
        );
        let other_column =
            format!("UPDATE {table} SET recorded_at = now() + interval '1 hour' WHERE id = '{id}'");
        let rejected = vec![
            (
                format!("{table}: the same id and idempotency key twice"),
                duplicate,
            ),
            (format!("{table}: a partial reversal block"), partial),
            (
                format!("{table}: other columns cannot change"),
                other_column,
            ),
        ];
        for (label, statement) in rejected {
            checks.push((
                label,
                constraint_rejects(&mut transaction, &statement).await?,
            ));
        }
        checks.push((
            format!("{table}: the reversal block is filled once"),
            !constraint_rejects(&mut transaction, &reverse).await?,
        ));
        sqlx::query(AssertSqlSafe(reverse.clone()))
            .execute(&mut *transaction)
            .await?;
        let rejected = vec![
            (format!("{table}: a second reversal is rejected"), reverse),
            (
                format!("{table}: the reversal cannot be cleared"),
                format!(
                    "UPDATE {table} SET reversed_by_user_id = NULL, reversed_at = NULL, \
                     reversal_reason = NULL, reversal_idempotency_key = NULL WHERE id = '{id}'"
                ),
            ),
            (
                format!("{table}: entries cannot be deleted"),
                format!("DELETE FROM {table} WHERE id = '{id}'"),
            ),
        ];
        for (label, statement) in rejected {
            checks.push((
                label,
                constraint_rejects(&mut transaction, &statement).await?,
            ));
        }
    }
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn tenant_removal_cascades_through_production_execution() {
    let result = with_isolated_resources_schema(verify_execution_tenant_removal).await;
    assert_resources_checks(result, 2);
}

async fn verify_execution_tenant_removal(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let fixture = insert_execution_fixture(&mut transaction, tenant_a, user_id).await?;
    let user = format!("'{user_id}'");
    for statement in [
        costing_insert(
            "production_material_consumptions",
            &consumption_defaults(&fixture, tenant_a, user_id, fixture.movements[0]),
            &[],
        ),
        costing_insert(
            "production_material_losses",
            &loss_defaults(&fixture, tenant_a, user_id, fixture.movements[1]),
            &[],
        ),
        costing_insert(
            "production_labor_entries",
            &labor_defaults(&fixture, tenant_a, user_id),
            &[],
        ),
        costing_insert(
            "production_machine_entries",
            &machine_defaults(&fixture, tenant_a, user_id),
            &[],
        ),
        costing_insert(
            "production_scrap_entries",
            &scrap_defaults(&fixture, tenant_a, user_id),
            &[],
        ),
        format!(
            "INSERT INTO production_order_pauses (id, tenant_id, order_id, paused_by_user_id, \
             reason) VALUES (gen_random_uuid(), '{tenant_a}', '{}', {user}, 'Parada')",
            fixture.order
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    let mut checks = Vec::new();
    let removed = sqlx::query("DELETE FROM tenants WHERE id = $1")
        .bind(tenant_a)
        .execute(&mut *transaction)
        .await;
    checks.push((
        format!("tenant removal cascades through production execution: {removed:?}"),
        removed.is_ok(),
    ));
    let mut remaining = 0_i64;
    if removed.is_ok() {
        for table in [
            "production_order_pauses",
            "production_material_consumptions",
            "production_material_losses",
            "production_labor_entries",
            "production_machine_entries",
            "production_scrap_entries",
        ] {
            let count: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
                "SELECT count(*) FROM {table} WHERE tenant_id = '{tenant_a}'"
            )))
            .fetch_one(&mut *transaction)
            .await?;
            remaining += count;
        }
    } else {
        remaining = -1;
    }
    checks.push((
        "no execution rows remain after tenant removal".to_owned(),
        remaining == 0,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

// ---------------------------------------------------------------------------------------------
// Ciclo 22 (migration 0028): conclusão, encerramento, entregas e snapshot do custo real.
// ---------------------------------------------------------------------------------------------

const COMPLETION_AUDIT_ACTIONS: [&str; 4] = [
    "production.output.recorded",
    "production.output.reversed",
    "production.order.completed",
    "production.order.closed",
];

/// Movimento de variante do tenant na localização padrão.
fn variant_movement(
    tenant_id: Uuid,
    variant: Uuid,
    user_id: Uuid,
    id: &str,
    reason: &str,
    movement_type: &str,
    delta: i64,
) -> String {
    format!(
        "INSERT INTO inventory_stock_movements \
         (id, tenant_id, location_id, variant_id, movement_type, quantity_delta, reason_key, \
          balance_after, actor_user_id, idempotency_key) \
         SELECT {id}, '{tenant_id}', id, '{variant}', '{movement_type}', {delta}, '{reason}', \
         100, '{user_id}', gen_random_uuid() FROM inventory_locations WHERE tenant_id = '{tenant_id}'"
    )
}

/// Fixture do Ciclo 21 mais três movimentos de entrada de acabado da variante da ordem.
struct CompletionFixture {
    execution: ExecutionFixture,
    variant_movements: [Uuid; 3],
}

async fn insert_completion_fixture(
    transaction: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    user_id: Uuid,
) -> TestResult<CompletionFixture> {
    let execution = insert_execution_fixture(transaction, tenant_id, user_id).await?;
    let variant_movements = [(); 3].map(|()| Uuid::new_v4());
    for movement in variant_movements {
        sqlx::query(AssertSqlSafe(variant_movement(
            tenant_id,
            execution.references.costing.variant,
            user_id,
            &format!("'{movement}'"),
            "return",
            "inbound",
            10,
        )))
        .execute(&mut **transaction)
        .await?;
    }
    Ok(CompletionFixture {
        execution,
        variant_movements,
    })
}

fn output_defaults(
    fixture: &CompletionFixture,
    tenant_id: Uuid,
    user_id: Uuid,
    movement: Uuid,
) -> Vec<(&'static str, String)> {
    with_columns(
        &entry_common(tenant_id, fixture.execution.order, user_id),
        &[
            (
                "variant_id",
                format!("'{}'", fixture.execution.references.costing.variant),
            ),
            ("quantity", "10".to_owned()),
            ("movement_id", format!("'{movement}'")),
            ("return_movement_id", "NULL".to_owned()),
        ],
    )
}

fn actual_cost_defaults(
    tenant_id: Uuid,
    references: &ProductionReferences,
    user_id: Uuid,
    id: Uuid,
) -> Vec<(&'static str, String)> {
    vec![
        ("id", format!("'{id}'")),
        ("tenant_id", format!("'{tenant_id}'")),
        ("order_id", "gen_random_uuid()".to_owned()),
        ("order_number", "1".to_owned()),
        ("variant_id", format!("'{}'", references.costing.variant)),
        ("standard_cost_id", format!("'{}'", references.standard)),
        ("planned_quantity", "50".to_owned()),
        ("good_quantity", "40".to_owned()),
        ("scrap_quantity", "2".to_owned()),
        ("completed_at", "now()".to_owned()),
        ("closed_at", "now()".to_owned()),
        ("direct_material_cost", "100".to_owned()),
        ("packaging_cost", "10".to_owned()),
        ("material_loss_cost", "5".to_owned()),
        ("labor_cost", "75".to_owned()),
        ("machine_cost", "10.5".to_owned()),
        ("overhead_cost", "20".to_owned()),
        ("total_cost", "220.5".to_owned()),
        ("unit_cost", "5.5125".to_owned()),
        ("is_complete", "true".to_owned()),
        ("rework_cost", "0".to_owned()),
        ("planned_setup_minutes", "20".to_owned()),
        ("standard_unit_direct_material_cost", "2".to_owned()),
        ("standard_unit_packaging_cost", "0.2".to_owned()),
        ("standard_unit_labor_cost", "1.5".to_owned()),
        ("standard_unit_machine_cost", "0.25".to_owned()),
        ("standard_unit_overhead_cost", "0.4".to_owned()),
        ("standard_unit_total", "4.35".to_owned()),
        ("frozen_by_user_id", format!("'{user_id}'")),
    ]
}

fn actual_cost_line_defaults(
    tenant_id: Uuid,
    actual_cost: Uuid,
    position: i32,
    fixture: &ExecutionFixture,
) -> Vec<(&'static str, String)> {
    vec![
        ("tenant_id", format!("'{tenant_id}'")),
        ("actual_cost_id", format!("'{actual_cost}'")),
        ("position", position.to_string()),
        ("component", "'direct_material'".to_owned()),
        ("source_kind", "'material_consumption'".to_owned()),
        ("source_id", "gen_random_uuid()".to_owned()),
        (
            "material_id",
            format!("'{}'", fixture.references.costing.material),
        ),
        ("movement_id", format!("'{}'", fixture.movements[0])),
        ("base_quantity", "60".to_owned()),
        ("over_planned_quantity", "5".to_owned()),
        ("employee_id", "NULL".to_owned()),
        ("machine_id", "NULL".to_owned()),
        ("hours", "NULL".to_owned()),
        ("work_date", "NULL".to_owned()),
        ("rate_id", "NULL".to_owned()),
        ("rate", "NULL".to_owned()),
        ("is_rework", "false".to_owned()),
        ("value", "100".to_owned()),
    ]
}

#[tokio::test]
async fn production_completion_migration_extends_audit_reasons_and_indexes() {
    let result = with_isolated_resources_schema(verify_completion_migration).await;
    assert_resources_checks(result, 5);
}

async fn verify_completion_migration(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let fixture = insert_execution_fixture(&mut transaction, tenant_a, user_id).await?;
    let variant = fixture.references.costing.variant;
    let user = format!("'{user_id}'");
    let mut checks = Vec::new();

    let mut audit_accepted = true;
    for action in PREVIOUS_AUDIT_ACTIONS
        .iter()
        .chain(RESOURCES_AUDIT_ACTIONS.iter())
        .chain(ENGINEERING_AUDIT_ACTIONS.iter())
        .chain(COSTING_AUDIT_ACTIONS.iter())
        .chain(PRODUCTION_AUDIT_ACTIONS.iter())
        .chain(EXECUTION_AUDIT_ACTIONS.iter())
        .chain(COMPLETION_AUDIT_ACTIONS.iter())
    {
        let statement = format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', {user}, '{action}', 'production_order', gen_random_uuid())"
        );
        audit_accepted &= !constraint_rejects(&mut transaction, &statement).await?;
    }
    for entity_type in PREVIOUS_AUDIT_ENTITY_TYPES
        .iter()
        .chain(RESOURCES_AUDIT_ENTITY_TYPES.iter())
        .chain(["specification_version"].iter())
        .chain(COSTING_AUDIT_ENTITY_TYPES.iter())
        .chain(["production_order"].iter())
        .chain(EXECUTION_AUDIT_ENTITY_TYPES.iter())
        .chain(["production_output"].iter())
    {
        let statement = format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant_a}', {user}, 'team.member.removed', '{entity_type}', \
             gen_random_uuid())"
        );
        audit_accepted &= !constraint_rejects(&mut transaction, &statement).await?;
    }
    checks.push((
        "completion audit actions and entity type (previous values still accepted)".to_owned(),
        audit_accepted,
    ));
    checks.push((
        "unknown audit actions are still rejected".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!(
                "INSERT INTO audit_events \
                 (tenant_id, actor_user_id, action, entity_type, entity_id) \
                 VALUES ('{tenant_a}', {user}, 'production.order.reopened', \
                 'production_order', gen_random_uuid())"
            ),
        )
        .await?,
    ));

    // Motivos de movimento de variante: os dois de produção somam-se aos vigentes.
    let mut reasons_accepted = true;
    for (reason, movement_type, delta) in [
        ("production_output", "inbound", 1),
        ("production_output_reversal", "outbound", -1),
        ("opening_stock", "inbound", 1),
        ("inventory_count", "adjustment", 1),
        ("damage", "outbound", -1),
        ("loss", "outbound", -1),
        ("internal_use", "outbound", -1),
        ("return", "inbound", 1),
    ] {
        let statement = variant_movement(
            tenant_a,
            variant,
            user_id,
            "gen_random_uuid()",
            reason,
            movement_type,
            delta,
        );
        reasons_accepted &= !constraint_rejects(&mut transaction, &statement).await?;
    }
    checks.push((
        "production output reasons are accepted for variants and the previous ones still are"
            .to_owned(),
        reasons_accepted,
    ));
    checks.push((
        "an unknown variant movement reason is rejected".to_owned(),
        constraint_rejects(
            &mut transaction,
            &variant_movement(
                tenant_a,
                variant,
                user_id,
                "gen_random_uuid()",
                "production_scrap",
                "outbound",
                -1,
            ),
        )
        .await?,
    ));

    let indexes: Vec<(String, String)> = sqlx::query_as(
        "SELECT indexname::text, indexdef::text FROM pg_indexes \
         WHERE schemaname = current_schema() \
         AND tablename IN ('production_outputs', 'production_scrap_entries', \
         'costing_actual_costs', 'costing_actual_cost_lines', 'costing_actual_cost_issues')",
    )
    .fetch_all(&mut *transaction)
    .await?;
    let expected = [
        (
            "production_outputs_order_idx",
            "(tenant_id, order_id, recorded_at, id)",
        ),
        (
            "production_outputs_recorded_idx",
            "(tenant_id, recorded_at)",
        ),
        (
            "production_outputs_variant_idx",
            "(tenant_id, variant_id, recorded_at)",
        ),
        (
            "production_scrap_entries_recorded_idx",
            "(tenant_id, recorded_at)",
        ),
        (
            "costing_actual_costs_closed_idx",
            "(tenant_id, closed_at DESC, id)",
        ),
        (
            "costing_actual_costs_variant_idx",
            "(tenant_id, variant_id, closed_at)",
        ),
        ("costing_actual_costs_order_unique", "(tenant_id, order_id)"),
    ];
    checks.push((
        format!("completion indexes start with tenant_id: {indexes:?}"),
        expected.iter().all(|(name, columns)| {
            indexes
                .iter()
                .any(|(actual, definition)| actual == name && definition.contains(columns))
        }) && indexes
            .iter()
            .all(|(_, definition)| definition.contains("(tenant_id")),
    ));
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn production_completion_and_closing_fields_are_written_once() {
    let result = with_isolated_resources_schema(verify_completion_order_constraints).await;
    assert_resources_checks(result, 24);
}

async fn verify_completion_order_constraints(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let fixture = insert_execution_fixture(&mut transaction, tenant_a, user_id).await?;
    let a = &fixture.references;
    let user = format!("'{user_id}'");
    let order = fixture.order;
    let mut checks = Vec::new();
    let new_order = |number: i32, extra: &[(&'static str, String)]| {
        costing_insert(
            "production_orders",
            &with_columns(
                &with_columns(
                    &production_order_defaults(tenant_a, a, user_id, Uuid::new_v4(), number),
                    &started_order_columns(&user, a.standard),
                ),
                extra,
            ),
            &[],
        )
    };
    let update = |set: &str| format!("UPDATE production_orders SET {set} WHERE id = '{order}'");
    let completion = |good: &str, reason: &str| {
        update(&format!(
            "status = 'completed', completed_by_user_id = {user}, completed_at = now(), \
             good_quantity = {good}, completion_reason = {reason}"
        ))
    };
    let long_text = format!("'{}'", "x".repeat(501));
    let rejected = vec![
        (
            "in_progress → completed without the completion stamp",
            update("status = 'completed'"),
        ),
        (
            "completion below the plan without a reason",
            completion("40", "NULL"),
        ),
        (
            "completion with a reason when nothing is missing",
            completion("50", "'Sobra'"),
        ),
        (
            "good quantity above the plan",
            completion("51", "'Excesso'"),
        ),
        ("negative good quantity", completion("-1", "'Negativo'")),
        ("an empty completion reason", completion("40", "''")),
        (
            "a completion reason with surrounding spaces",
            completion("40", "' Faltou malha '"),
        ),
        (
            "a completion reason above 500 characters",
            completion("40", &long_text),
        ),
        (
            "completion data without the transition",
            update(&format!(
                "completed_by_user_id = {user}, completed_at = now(), good_quantity = 50"
            )),
        ),
        (
            "a completed order inserted without the completion stamp",
            new_order(20, &[("status", "'completed'".to_owned())]),
        ),
        (
            "closing data on an order in progress",
            update(&format!("closed_by_user_id = {user}, closed_at = now()")),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);
    let accepted = [
        (
            "in_progress → completed below the plan with a reason is accepted",
            completion("40", "'Faltou malha'"),
        ),
        (
            "an order completed with the planned quantity needs no reason",
            new_order(
                21,
                &[
                    ("status", "'completed'".to_owned()),
                    ("completed_by_user_id", user.clone()),
                    ("completed_at", "now()".to_owned()),
                    ("good_quantity", "50".to_owned()),
                ],
            ),
        ),
    ];
    for (label, statement) in accepted {
        checks.push((
            label.to_owned(),
            !constraint_rejects(&mut transaction, &statement).await?,
        ));
    }
    sqlx::query(AssertSqlSafe(completion("40", "'Faltou malha'")))
        .execute(&mut *transaction)
        .await?;
    let close = |note: &str| {
        update(&format!(
            "status = 'closed', closed_by_user_id = {user}, closed_at = now(), \
             closing_note = {note}"
        ))
    };
    let rejected = vec![
        (
            "the good quantity cannot change after completion",
            update("good_quantity = 39"),
        ),
        (
            "the completion instant cannot change",
            update("completed_at = now() - interval '1 day'"),
        ),
        (
            "the completion reason cannot change",
            update("completion_reason = 'Outro motivo'"),
        ),
        (
            "completed → closed without the closing stamp",
            update("status = 'closed'"),
        ),
        (
            "a closing note on a completed order",
            update("closing_note = 'Nota'"),
        ),
        ("an empty closing note", close("''")),
        ("a closing note above 500 characters", close(&long_text)),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);
    checks.push((
        "completed → closed with the closing stamp and a note is accepted".to_owned(),
        !constraint_rejects(&mut transaction, &close("'Encerrada sem pendências'")).await?,
    ));
    sqlx::query(AssertSqlSafe(close("'Encerrada sem pendências'")))
        .execute(&mut *transaction)
        .await?;
    let rejected = vec![
        (
            "the closing instant cannot change",
            update("closed_at = now() + interval '1 hour'"),
        ),
        (
            "the closing note cannot change",
            update("closing_note = 'Outra'"),
        ),
        (
            "the closing stamp cannot be cleared",
            update("closed_by_user_id = NULL, closed_at = NULL"),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn production_outputs_are_immutable_reversed_once_and_tenant_scoped() {
    let result = with_isolated_resources_schema(verify_output_constraints).await;
    assert_resources_checks(result, 16);
}

async fn verify_output_constraints(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let fixture = insert_completion_fixture(&mut transaction, tenant_a, user_id).await?;
    let foreign = insert_completion_fixture(&mut transaction, tenant_b, user_id).await?;
    let user = format!("'{user_id}'");
    let mut checks = Vec::new();
    let id = Uuid::new_v4();
    sqlx::query(AssertSqlSafe(costing_insert(
        "production_outputs",
        &with_columns(
            &output_defaults(&fixture, tenant_a, user_id, fixture.variant_movements[0]),
            &[("id", format!("'{id}'"))],
        ),
        &[],
    )))
    .execute(&mut *transaction)
    .await?;
    checks.push(("a coherent output is accepted".to_owned(), true));

    let output = |overrides: &[(&str, &str)]| {
        costing_insert(
            "production_outputs",
            &output_defaults(&fixture, tenant_a, user_id, fixture.variant_movements[1]),
            overrides,
        )
    };
    let quoted = |id: Uuid| format!("'{id}'");
    let b_order = quoted(foreign.execution.order);
    let b_variant = quoted(foreign.execution.references.costing.variant);
    let b_movement = quoted(foreign.variant_movements[0]);
    let a_return = quoted(fixture.variant_movements[2]);
    let rejected = vec![
        ("output quantity 0", output(&[("quantity", "0")])),
        (
            "output quantity above 1,000,000",
            output(&[("quantity", "1000001")]),
        ),
        (
            "output of an order of another tenant",
            output(&[("order_id", &b_order)]),
        ),
        (
            "output of a variant of another tenant",
            output(&[("variant_id", &b_variant)]),
        ),
        (
            "output pointing to a movement of another tenant",
            output(&[("movement_id", &b_movement)]),
        ),
        (
            "return movement without a reversal",
            output(&[("return_movement_id", &a_return)]),
        ),
        (
            "the same id and idempotency key twice",
            format!(
                "INSERT INTO production_outputs SELECT * FROM production_outputs WHERE id = '{id}'"
            ),
        ),
        (
            "a partial reversal block",
            format!(
                "UPDATE production_outputs SET reversed_by_user_id = {user}, reversed_at = now() \
                 WHERE id = '{id}'"
            ),
        ),
        (
            "other columns cannot change",
            format!("UPDATE production_outputs SET quantity = 9 WHERE id = '{id}'"),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);
    let reverse = format!(
        "UPDATE production_outputs SET reversed_by_user_id = {user}, reversed_at = now(), \
         reversal_reason = 'Lançada em duplicidade', reversal_idempotency_key = gen_random_uuid(), \
         return_movement_id = {a_return} WHERE id = '{id}'"
    );
    checks.push((
        "the reversal block is filled once".to_owned(),
        !constraint_rejects(&mut transaction, &reverse).await?,
    ));
    sqlx::query(AssertSqlSafe(reverse.clone()))
        .execute(&mut *transaction)
        .await?;
    let rejected = vec![
        ("a second reversal is rejected", reverse),
        (
            "the reversal cannot be cleared",
            format!(
                "UPDATE production_outputs SET reversed_by_user_id = NULL, reversed_at = NULL, \
                 reversal_reason = NULL, reversal_idempotency_key = NULL, \
                 return_movement_id = NULL WHERE id = '{id}'"
            ),
        ),
        (
            "outputs cannot be deleted",
            format!("DELETE FROM production_outputs WHERE id = '{id}'"),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);
    let reversal_key: Uuid =
        sqlx::query_scalar("SELECT reversal_idempotency_key FROM production_outputs WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *transaction)
            .await?;
    let second = Uuid::new_v4();
    sqlx::query(AssertSqlSafe(output(&[("id", &quoted(second))])))
        .execute(&mut *transaction)
        .await?;
    checks.push((
        "the reversal idempotency key is unique per tenant".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!(
                "UPDATE production_outputs SET reversed_by_user_id = {user}, reversed_at = now(), \
                 reversal_reason = 'Repetida', reversal_idempotency_key = '{reversal_key}', \
                 return_movement_id = {a_return} WHERE id = '{second}'"
            ),
        )
        .await?,
    ));
    checks.push((
        "an output of another order of the tenant is accepted".to_owned(),
        !constraint_rejects(&mut transaction, &output(&[])).await?,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn costing_actual_cost_snapshots_enforce_sums_scope_and_immutability() {
    let result = with_isolated_resources_schema(verify_actual_cost_constraints).await;
    assert_resources_checks(result, 33);
}

async fn verify_actual_cost_constraints(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let fixture = insert_execution_fixture(&mut transaction, tenant_a, user_id).await?;
    let foreign = insert_execution_fixture(&mut transaction, tenant_b, user_id).await?;
    let a = &fixture.references;
    let mut checks = Vec::new();
    let actual_id = Uuid::new_v4();
    let order_id = Uuid::new_v4();
    sqlx::query(AssertSqlSafe(costing_insert(
        "costing_actual_costs",
        &with_columns(
            &actual_cost_defaults(tenant_a, a, user_id, actual_id),
            &[("order_id", format!("'{order_id}'"))],
        ),
        &[],
    )))
    .execute(&mut *transaction)
    .await?;
    checks.push((
        "a coherent actual cost snapshot is accepted".to_owned(),
        true,
    ));

    let header = |overrides: &[(&str, &str)]| {
        costing_insert(
            "costing_actual_costs",
            &actual_cost_defaults(tenant_a, a, user_id, Uuid::new_v4()),
            overrides,
        )
    };
    let quoted = |id: Uuid| format!("'{id}'");
    let b_variant = quoted(foreign.references.costing.variant);
    let b_standard = quoted(foreign.references.standard);
    let other_variant = quoted(a.costing.other_variant);
    let same_order = quoted(order_id);
    let rejected = vec![
        (
            "the total differs from the sum of the components",
            header(&[("total_cost", "220.4")]),
        ),
        (
            "a missing total without a missing component",
            header(&[
                ("total_cost", "NULL"),
                ("unit_cost", "NULL"),
                ("is_complete", "false"),
            ]),
        ),
        (
            "a total with a missing component",
            header(&[("labor_cost", "NULL")]),
        ),
        (
            "complete without a total",
            header(&[
                ("labor_cost", "NULL"),
                ("total_cost", "NULL"),
                ("unit_cost", "NULL"),
            ]),
        ),
        (
            "incomplete with a total",
            header(&[("is_complete", "false")]),
        ),
        (
            "good quantity above the plan",
            header(&[("good_quantity", "51")]),
        ),
        ("negative scrap", header(&[("scrap_quantity", "-1")])),
        (
            "a missing unit cost with a total and good pieces",
            header(&[("unit_cost", "NULL")]),
        ),
        (
            "a unit cost without good pieces",
            header(&[("good_quantity", "0")]),
        ),
        (
            "the standard unit total differs from the sum",
            header(&[("standard_unit_total", "4.36")]),
        ),
        (
            "a negative standard unit component",
            header(&[
                ("standard_unit_labor_cost", "-1.5"),
                ("standard_unit_total", "1.35"),
            ]),
        ),
        (
            "a standard cost of another tenant",
            header(&[("standard_cost_id", &b_standard)]),
        ),
        (
            "a standard cost of another variant",
            header(&[("variant_id", &other_variant)]),
        ),
        (
            "a variant of another tenant",
            header(&[("variant_id", &b_variant)]),
        ),
        (
            "a second snapshot of the same order",
            header(&[("order_id", &same_order)]),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);
    let accepted = [
        (
            "an incomplete snapshot keeps the missing component",
            header(&[
                ("labor_cost", "NULL"),
                ("total_cost", "NULL"),
                ("unit_cost", "NULL"),
                ("is_complete", "false"),
            ]),
        ),
        (
            "a snapshot without good pieces has no unit cost",
            header(&[("good_quantity", "0"), ("unit_cost", "NULL")]),
        ),
    ];
    for (label, statement) in accepted {
        checks.push((
            label.to_owned(),
            !constraint_rejects(&mut transaction, &statement).await?,
        ));
    }

    let line = |position: i32, overrides: &[(&str, &str)]| {
        costing_insert(
            "costing_actual_cost_lines",
            &actual_cost_line_defaults(tenant_a, actual_id, position, &fixture),
            overrides,
        )
    };
    sqlx::query(AssertSqlSafe(line(1, &[])))
        .execute(&mut *transaction)
        .await?;
    let employee = quoted(fixture.employee);
    let b_material = quoted(foreign.references.costing.material);
    let b_employee = quoted(foreign.employee);
    let b_movement = quoted(foreign.movements[0]);
    let labor_line = [
        ("component", "'labor'"),
        ("source_kind", "'labor_entry'"),
        ("material_id", "NULL"),
        ("movement_id", "NULL"),
        ("base_quantity", "NULL"),
        ("over_planned_quantity", "NULL"),
        ("hours", "2.5"),
        ("work_date", "'2026-12-17'"),
        ("rate", "30"),
        ("value", "75"),
    ];
    let with = |base: &[(&'static str, &'static str)], extra: &[(&'static str, &str)]| {
        let mut overrides: Vec<(&str, String)> =
            base.iter().map(|(c, v)| (*c, (*v).to_owned())).collect();
        for (column, value) in extra {
            overrides.retain(|(c, _)| c != column);
            overrides.push((column, (*value).to_owned()));
        }
        overrides
    };
    let labor = |position: i32, extra: &[(&'static str, &str)]| {
        let overrides = with(&labor_line, extra);
        let borrowed: Vec<(&str, &str)> = overrides
            .iter()
            .map(|(column, value)| (*column, value.as_str()))
            .collect();
        line(position, &borrowed)
    };
    let rejected = vec![
        (
            "an unknown line component",
            line(2, &[("component", "'freight'")]),
        ),
        (
            "a component incoherent with its source",
            line(2, &[("component", "'labor'")]),
        ),
        (
            "a line of a material of another tenant",
            line(2, &[("material_id", &b_material)]),
        ),
        (
            "a line pointing to a movement of another tenant",
            line(2, &[("movement_id", &b_movement)]),
        ),
        (
            "a labor line of an employee of another tenant",
            labor(2, &[("employee_id", &b_employee)]),
        ),
        ("a duplicate line position", line(1, &[])),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);
    checks.push((
        "a labor line without a rate keeps a missing value".to_owned(),
        !constraint_rejects(
            &mut transaction,
            &labor(
                3,
                &[
                    ("employee_id", &employee),
                    ("rate", "NULL"),
                    ("value", "NULL"),
                ],
            ),
        )
        .await?,
    ));
    let issue = |position: i32, code: &str| {
        format!(
            "INSERT INTO costing_actual_cost_issues \
             (tenant_id, actual_cost_id, position, code, source_id, reference_id, work_date) \
             VALUES ('{tenant_a}', '{actual_id}', {position}, '{code}', gen_random_uuid(), \
             NULL, '2026-12-17')"
        )
    };
    checks.push((
        "an unknown issue code is rejected".to_owned(),
        constraint_rejects(&mut transaction, &issue(1, "price_missing")).await?,
    ));
    let mut issues_accepted = true;
    for (position, code) in [
        "material_without_cost",
        "labor_rate_missing",
        "machine_rate_missing",
        "overhead_rate_missing",
    ]
    .iter()
    .enumerate()
    {
        let statement = issue(i32::try_from(position)? + 1, code);
        issues_accepted &= !constraint_rejects(&mut transaction, &statement).await?;
    }
    checks.push(("every issue code is accepted".to_owned(), issues_accepted));
    sqlx::query(AssertSqlSafe(issue(10, "labor_rate_missing")))
        .execute(&mut *transaction)
        .await?;

    let rejected = vec![
        (
            "an actual cost header cannot change",
            format!("UPDATE costing_actual_costs SET scrap_quantity = 3 WHERE id = '{actual_id}'"),
        ),
        (
            "an actual cost header cannot be deleted",
            format!("DELETE FROM costing_actual_costs WHERE id = '{actual_id}'"),
        ),
        (
            "an actual cost line cannot change",
            format!(
                "UPDATE costing_actual_cost_lines SET value = 1 WHERE actual_cost_id = '{actual_id}'"
            ),
        ),
        (
            "an actual cost line cannot be deleted",
            format!("DELETE FROM costing_actual_cost_lines WHERE actual_cost_id = '{actual_id}'"),
        ),
        (
            "an actual cost issue cannot change",
            format!(
                "UPDATE costing_actual_cost_issues SET work_date = '2026-12-18' \
                 WHERE actual_cost_id = '{actual_id}'"
            ),
        ),
        (
            "an actual cost issue cannot be deleted",
            format!("DELETE FROM costing_actual_cost_issues WHERE actual_cost_id = '{actual_id}'"),
        ),
    ];
    checks.extend(resources_rejections(&mut transaction, rejected).await?);
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn tenant_removal_cascades_through_completion_and_actual_costs() {
    let result = with_isolated_resources_schema(verify_completion_tenant_removal).await;
    assert_resources_checks(result, 2);
}

async fn verify_completion_tenant_removal(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let (tenant_a, _tenant_b, user_id) = insert_resources_tenants(&mut transaction).await?;
    let fixture = insert_completion_fixture(&mut transaction, tenant_a, user_id).await?;
    let actual_id = Uuid::new_v4();
    for statement in [
        costing_insert(
            "production_outputs",
            &output_defaults(&fixture, tenant_a, user_id, fixture.variant_movements[0]),
            &[],
        ),
        costing_insert(
            "costing_actual_costs",
            &actual_cost_defaults(tenant_a, &fixture.execution.references, user_id, actual_id),
            &[],
        ),
        costing_insert(
            "costing_actual_cost_lines",
            &actual_cost_line_defaults(tenant_a, actual_id, 1, &fixture.execution),
            &[],
        ),
        format!(
            "INSERT INTO costing_actual_cost_issues \
             (tenant_id, actual_cost_id, position, code, source_id) \
             VALUES ('{tenant_a}', '{actual_id}', 1, 'machine_rate_missing', gen_random_uuid())"
        ),
        format!(
            "UPDATE production_orders SET status = 'completed', completed_by_user_id = '{user_id}', \
             completed_at = now(), good_quantity = 50 WHERE id = '{}'",
            fixture.execution.order
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    let mut checks = Vec::new();
    let removed = sqlx::query("DELETE FROM tenants WHERE id = $1")
        .bind(tenant_a)
        .execute(&mut *transaction)
        .await;
    checks.push((
        format!("tenant removal cascades through completion and actual costs: {removed:?}"),
        removed.is_ok(),
    ));
    let mut remaining = 0_i64;
    if removed.is_ok() {
        for table in [
            "production_outputs",
            "costing_actual_costs",
            "costing_actual_cost_lines",
            "costing_actual_cost_issues",
        ] {
            let count: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
                "SELECT count(*) FROM {table} WHERE tenant_id = '{tenant_a}'"
            )))
            .fetch_one(&mut *transaction)
            .await?;
            remaining += count;
        }
    } else {
        remaining = -1;
    }
    checks.push((
        "no completion or actual cost rows remain after tenant removal".to_owned(),
        remaining == 0,
    ));
    transaction.rollback().await?;
    Ok(checks)
}
