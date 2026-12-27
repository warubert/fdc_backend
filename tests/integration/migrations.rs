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
async fn with_isolated_schema<F, Fut, T>(verify: F) -> TestResult<T>
where
    F: FnOnce(PgPool) -> Fut,
    Fut: std::future::Future<Output = TestResult<T>>,
{
    let _ = dotenvy::dotenv();
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let admin_database = connect_database(&database_url).await?;
    let schema = format!("isolated_test_{}", Uuid::new_v4().simple());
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

/// Insere uma categoria e um insumo em metros com a conversão `cm`; devolve o insumo.
async fn insert_material_with_conversion(
    transaction: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
) -> TestResult<Uuid> {
    let category = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO materials_categories (id, tenant_id, name) VALUES ($1, $2, 'Tecidos')",
    )
    .bind(category)
    .bind(tenant_id)
    .execute(&mut **transaction)
    .await?;
    let material = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO materials (id, tenant_id, category_id, name, base_unit_code, unit_dimension) \
         VALUES ($1, $2, $3, 'Malha', 'm', 'length')",
    )
    .bind(material)
    .bind(tenant_id)
    .bind(category)
    .execute(&mut **transaction)
    .await?;
    sqlx::query(
        "INSERT INTO materials_unit_conversions \
         (tenant_id, material_id, unit_code, unit_dimension, base_unit_code) \
         VALUES ($1, $2, 'cm', 'length', 'm')",
    )
    .bind(tenant_id)
    .bind(material)
    .execute(&mut **transaction)
    .await?;
    Ok(material)
}

/// Remover um tenant apaga em cascata insumos, estoque de insumos e compras que os usam, sem permitir a remoção isolada de um insumo, categoria ou conversão em uso.
#[tokio::test]
async fn tenant_removal_cascades_through_materials_inventory_and_procurement() {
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
    let material = insert_material_with_conversion(&mut transaction, tenant).await?;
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
        "tenant removal cascades through materials, stock and purchases".to_owned(),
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

// --- Simplificação (R1, ADR-027, migration 0029) ---

/// Recursos, ficha técnica, custeio, produção e reservas de insumo deixam de existir: tabelas e
/// funções somem, o papel `production_manager` é recusado e os motivos de movimento de
/// produção também.
#[tokio::test]
async fn simplification_removes_industrial_contexts() {
    let checks = with_isolated_schema(verify_industrial_contexts_removed).await;
    let checks = checks.unwrap_or_else(|error| panic!("simplification must be checkable: {error}"));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, passed)| !passed)
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(
        failed.is_empty(),
        "simplification checks failed: {failed:?}"
    );
    assert_eq!(checks.len(), 6);
}

async fn verify_industrial_contexts_removed(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut checks = Vec::new();
    let industrial_tables: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.tables WHERE table_schema = current_schema() \
         AND (table_name ~ '^(resources|engineering|costing|production)_' \
              OR table_name = 'inventory_material_reservations')",
    )
    .fetch_one(&database)
    .await?;
    checks.push((
        "industrial tables are dropped".to_owned(),
        industrial_tables == 0,
    ));
    let industrial_functions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_proc WHERE pronamespace = current_schema()::regnamespace \
         AND (proname ~ '^(resources|engineering|costing|production)_' \
              OR proname = 'inventory_material_reservations_guard_update')",
    )
    .fetch_one(&database)
    .await?;
    checks.push((
        "industrial functions are dropped".to_owned(),
        industrial_functions == 0,
    ));
    let mut transaction = database.begin().await?;
    let tenant = Uuid::new_v4();
    let user = Uuid::new_v4();
    sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Simplificação', $2)")
        .bind(tenant)
        .bind(format!("simplificacao-{tenant}"))
        .execute(&mut *transaction)
        .await?;
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'test-hash')")
        .bind(user)
        .bind(format!("{user}@example.test"))
        .execute(&mut *transaction)
        .await?;
    checks.push((
        "production_manager membership is rejected".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!(
                "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
                 VALUES ('{user}', '{tenant}', FALSE, 'production_manager')"
            ),
        )
        .await?,
    ));
    let invitation_roles: String = sqlx::query_scalar(
        "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
         WHERE conname = 'team_invitations_role_key_check'",
    )
    .fetch_one(&mut *transaction)
    .await?;
    checks.push((
        "production_manager invitation is rejected".to_owned(),
        !invitation_roles.contains("production_manager"),
    ));
    let variant_reason: String = sqlx::query_scalar(
        "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
         WHERE conname = 'inventory_stock_movements_reason_key_check'",
    )
    .fetch_one(&mut *transaction)
    .await?;
    checks.push((
        "production variant movement reasons are rejected".to_owned(),
        !variant_reason.contains("production_"),
    ));
    let material_reason: String = sqlx::query_scalar(
        "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
         WHERE conname = 'inventory_material_stock_movements_reason_key_check'",
    )
    .fetch_one(&mut *transaction)
    .await?;
    checks.push((
        "production material movement reasons are rejected".to_owned(),
        !material_reason.contains("production_") && material_reason.contains("purchase_receipt"),
    ));
    transaction.rollback().await?;
    Ok(checks)
}
