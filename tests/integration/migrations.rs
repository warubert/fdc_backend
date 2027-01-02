use fdc_backend::bootstrap::{connect_database, run_migrations};
use fdc_backend::{
    catalog::{
        Category, CategoryId, Price, Product, ProductId, ProductVariant, VariantId,
        application::{CatalogRepository, CatalogRepositoryError, ProductChanges},
        infrastructure::PgCatalogRepository,
    },
    identity::{
        TenantId, infrastructure::PgIdentityRepository, recovery::PasswordRecoveryRepository,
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
         'inventory_material_low_stock_thresholds', 'procurement_purchase_orders', \
         'procurement_purchase_order_items', 'procurement_receipts', 'procurement_receipt_items')",
    )
    .fetch_all(&database)
    .await
    .unwrap_or_else(|_| panic!("tenant foreign keys must be queryable"));
    assert_eq!(cascading_tenant_tables.len(), 9);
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
            "INSERT INTO catalog_variants \
             (id, tenant_id, product_id, sku, option_signature, name, price) \
             VALUES ($1, $2, $3, $4, $5, $4, 10.00)",
        )
        .bind(variant_id)
        .bind(tenant_id)
        .bind(product_id)
        .bind(sku)
        .bind(signature)
        .execute(&mut *transaction)
        .await?;
    }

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
            "INSERT INTO catalog_variants (id, tenant_id, product_id, name, sku, option_signature) VALUES ('{}', '{}', '{}', 'Variant', ' sku-1 ', 'color:blue')",
            Uuid::new_v4(),
            tenant_a,
            product_a2
        ),
        format!(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, name, sku, option_signature) VALUES ('{}', '{}', '{}', 'Variant', 'SKU-2', 'color:red')",
            Uuid::new_v4(),
            tenant_a,
            product_a
        ),
        format!(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, name, sku, option_signature) VALUES ('{}', '{}', '{}', 'Variant', 'SKU-3', 'color:green')",
            Uuid::new_v4(),
            tenant_a,
            product_b
        ),
        // ADR-027 (R3): preços em BRL não negativos com até duas casas, nome e descrição
        // sem espaços nas pontas.
        format!(
            "UPDATE catalog_variants SET price = -1.00 WHERE tenant_id = '{}' AND id = '{}'",
            tenant_a, variant_a
        ),
        format!(
            "UPDATE catalog_variants SET price = 1.001 WHERE tenant_id = '{}' AND id = '{}'",
            tenant_a, variant_a
        ),
        format!(
            "UPDATE catalog_variants SET name = ' ' WHERE tenant_id = '{}' AND id = '{}'",
            tenant_a, variant_a
        ),
        format!(
            "UPDATE catalog_products SET price = -0.01 WHERE tenant_id = '{}' AND id = '{}'",
            tenant_a, product_a
        ),
        format!(
            "UPDATE catalog_products SET description = ' padded ' WHERE tenant_id = '{}' AND id = '{}'",
            tenant_a, product_a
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

    let variant = ProductVariant::new(
        VariantId(Uuid::new_v4()),
        "Repository variant",
        "REPO-SKU",
        Vec::new(),
        None,
    )?;
    let variant_id = variant.id();
    catalog
        .create_variant(tenant_id, product_id, variant, Vec::new())
        .await?;
    catalog
        .update_variant(
            tenant_id,
            product_id,
            ProductVariant::new(
                variant_id,
                "Blue",
                "REPO-SKU-UPDATED",
                vec![fdc_backend::catalog::VariantOption::new("color", "blue")],
                None,
            )?,
            Vec::new(),
        )
        .await?;
    let listed_variants = catalog.list_variants(tenant_id, product_id, 25, 0).await?;
    assert_eq!(listed_variants.len(), 1);
    assert_eq!(listed_variants[0].sku, "REPO-SKU-UPDATED");
    assert_eq!(listed_variants[0].options[0].value(), "blue");
    assert_eq!(listed_variants[0].name, "Blue");
    assert_eq!(listed_variants[0].effective_price, None);

    assert_eq!(
        catalog.activate_product(tenant_id, product_id).await,
        Err(CatalogRepositoryError::ProductNeedsPrice)
    );
    let product_price = Price::new(rust_decimal::Decimal::new(1299, 2))?;
    catalog
        .update_product(
            tenant_id,
            product_id,
            ProductChanges {
                name: "Updated name".to_owned(),
                slug: Some("updated-name".to_owned()),
                description: Some("Repository description".to_owned()),
                price: Some(product_price),
                requires_height: true,
                package: None,
            },
        )
        .await?;
    let listed_variants = catalog.list_variants(tenant_id, product_id, 25, 0).await?;
    assert_eq!(listed_variants[0].price, None);
    assert_eq!(listed_variants[0].effective_price, Some(product_price));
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

    let price_amount: Option<rust_decimal::Decimal> =
        sqlx::query_scalar("SELECT price FROM catalog_products WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.0)
            .bind(product_id.0)
            .fetch_one(database)
            .await?;
    assert_eq!(price_amount, Some(rust_decimal::Decimal::new(1299, 2)));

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
    let preserved_price: Option<rust_decimal::Decimal> =
        sqlx::query_scalar("SELECT price FROM catalog_products WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.0)
            .bind(product_id.0)
            .fetch_one(database)
            .await?;
    assert_eq!(preserved_price, Some(rust_decimal::Decimal::new(1299, 2)));
    assert!(matches!(
        catalog
            .create_variant(
                tenant_id,
                product_id,
                ProductVariant::new(
                    VariantId(Uuid::new_v4()),
                    "Duplicate",
                    "repo-sku-updated",
                    vec![fdc_backend::catalog::VariantOption::new("color", "blue")],
                    None,
                )?,
                Vec::new(),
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

// --- Simplificação (R2, ADR-027, migration 0030) ---

/// A valorização do estoque some (colunas, tabelas e eventos de auditoria) e o material ganha
/// um custo unitário opcional, não negativo e com até 6 casas.
#[tokio::test]
async fn simplification_removes_stock_valuation_and_adds_material_unit_cost() {
    let checks = with_isolated_schema(verify_valuation_removed).await;
    let checks =
        checks.unwrap_or_else(|error| panic!("valuation removal must be checkable: {error}"));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, passed)| !passed)
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(
        failed.is_empty(),
        "valuation removal checks failed: {failed:?}"
    );
    assert_eq!(checks.len(), 6);
}

async fn verify_valuation_removed(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut checks = Vec::new();
    let valuation_tables: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.tables WHERE table_schema = current_schema() \
         AND table_name LIKE '%valuations'",
    )
    .fetch_one(&database)
    .await?;
    checks.push((
        "valuation tables are dropped".to_owned(),
        valuation_tables == 0,
    ));
    let valuation_columns: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.columns WHERE table_schema = current_schema() \
         AND table_name ~ '^inventory_(material_)?stock_(balances|movements)$' \
         AND column_name IN ('stock_value', 'average_unit_cost', 'unit_cost', 'value_delta', \
             'stock_value_after', 'average_unit_cost_after', 'input_unit_cost')",
    )
    .fetch_one(&database)
    .await?;
    checks.push((
        "valuation columns are dropped".to_owned(),
        valuation_columns == 0,
    ));
    let audit_actions: String = sqlx::query_scalar(
        "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
         WHERE conname = 'audit_events_action_check'",
    )
    .fetch_one(&database)
    .await?;
    checks.push((
        "valuation audit actions are removed".to_owned(),
        !audit_actions.contains("valued") && !audit_actions.contains("revalued"),
    ));
    let mut transaction = database.begin().await?;
    let tenant = Uuid::new_v4();
    sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Custo', $2)")
        .bind(tenant)
        .bind(format!("custo-{tenant}"))
        .execute(&mut *transaction)
        .await?;
    let material = insert_material_with_conversion(&mut transaction, tenant).await?;
    let unit_cost: Option<rust_decimal::Decimal> =
        sqlx::query_scalar("SELECT unit_cost FROM materials WHERE id = $1")
            .bind(material)
            .fetch_one(&mut *transaction)
            .await?;
    checks.push((
        "material starts without unit cost".to_owned(),
        unit_cost.is_none(),
    ));
    checks.push((
        "negative material unit cost is rejected".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!("UPDATE materials SET unit_cost = -1 WHERE id = '{material}'"),
        )
        .await?,
    ));
    checks.push((
        "material unit cost with seven places is rejected".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!("UPDATE materials SET unit_cost = 1.1234567 WHERE id = '{material}'"),
        )
        .await?,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn simplification_moves_prices_into_the_catalog() {
    let checks = with_empty_isolated_schema(verify_prices_moved_into_catalog).await;
    let checks =
        checks.unwrap_or_else(|error| panic!("price migration must be checkable: {error}"));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, passed)| !passed)
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(
        failed.is_empty(),
        "price migration checks failed: {failed:?}"
    );
    assert_eq!(checks.len(), 7);
}

/// Schema isolado sem migrations aplicadas, para testar a conversão de dados de uma migration.
async fn with_empty_isolated_schema<F, Fut, T>(verify: F) -> TestResult<T>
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
    let result = verify(database.clone()).await;
    database.close().await;
    sqlx::query(AssertSqlSafe(format!("DROP SCHEMA \"{schema}\" CASCADE")))
        .execute(&admin_database)
        .await?;
    admin_database.close().await;
    result
}

/// Executa, em ordem, os scripts de `migrations/` cujo número está no intervalo.
async fn apply_migration_scripts(
    database: &PgPool,
    versions: std::ops::RangeInclusive<u32>,
) -> TestResult<()> {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut scripts = std::fs::read_dir(directory)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "sql"))
        .filter_map(|path| {
            let version = path
                .file_name()?
                .to_str()?
                .split('_')
                .next()?
                .parse::<u32>()
                .ok()?;
            versions.contains(&version).then_some((version, path))
        })
        .collect::<Vec<_>>();
    scripts.sort();
    for (_, path) in scripts {
        let script = std::fs::read_to_string(&path)?;
        sqlx::raw_sql(AssertSqlSafe(script))
            .execute(database)
            .await?;
    }
    Ok(())
}

async fn verify_prices_moved_into_catalog(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    apply_migration_scripts(&database, 1..=30).await?;
    let tenant = Uuid::new_v4();
    sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Preço', $2)")
        .bind(tenant)
        .bind(format!("preco-{tenant}"))
        .execute(&database)
        .await?;
    // Produto ativo com preço na variante e produto ativo sem preço (permitido antes do R3).
    let (priced_product, unpriced_product) = (Uuid::new_v4(), Uuid::new_v4());
    let (priced_variant, unpriced_variant) = (Uuid::new_v4(), Uuid::new_v4());
    for (product, variant, slug, sku) in [
        (priced_product, priced_variant, "com-preco", "SKU-COM"),
        (unpriced_product, unpriced_variant, "sem-preco", "SKU-SEM"),
    ] {
        sqlx::query(
            "INSERT INTO catalog_products (id, tenant_id, name, slug, status) \
             VALUES ($1, $2, 'Produto', $3, 'active')",
        )
        .bind(product)
        .bind(tenant)
        .bind(slug)
        .execute(&database)
        .await?;
        sqlx::query(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) \
             VALUES ($1, $2, $3, $4, '')",
        )
        .bind(variant)
        .bind(tenant)
        .bind(product)
        .bind(sku)
        .execute(&database)
        .await?;
    }
    sqlx::query(
        "INSERT INTO pricing_product_prices (tenant_id, variant_id, amount, currency) \
         VALUES ($1, $2, 49.90, 'BRL')",
    )
    .bind(tenant)
    .bind(priced_variant)
    .execute(&database)
    .await?;

    apply_migration_scripts(&database, 31..=31).await?;

    let mut checks = Vec::new();
    let pricing_tables: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.tables WHERE table_schema = current_schema() \
         AND table_name LIKE 'pricing_%'",
    )
    .fetch_one(&database)
    .await?;
    checks.push(("pricing table is dropped".to_owned(), pricing_tables == 0));
    let (name, price): (String, Option<rust_decimal::Decimal>) =
        sqlx::query_as("SELECT name, price FROM catalog_variants WHERE id = $1")
            .bind(priced_variant)
            .fetch_one(&database)
            .await?;
    checks.push((
        "variant name starts as its SKU".to_owned(),
        name == "SKU-COM",
    ));
    checks.push((
        "variant keeps its previous price".to_owned(),
        price == Some(rust_decimal::Decimal::new(4990, 2)),
    ));
    let statuses: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, status FROM catalog_products WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_all(&database)
            .await?;
    checks.push((
        "priced active product stays active".to_owned(),
        statuses.contains(&(priced_product, "active".to_owned())),
    ));
    checks.push((
        "active product without price returns to draft".to_owned(),
        statuses.contains(&(unpriced_product, "draft".to_owned())),
    ));
    let mut transaction = database.begin().await?;
    checks.push((
        "variant name is required".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!(
                "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature) \
                 VALUES ('{}', '{tenant}', '{priced_product}', 'SKU-NOVO', 'novo')",
                Uuid::new_v4()
            ),
        )
        .await?,
    ));
    checks.push((
        "product price with three places is rejected".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!("UPDATE catalog_products SET price = 1.001 WHERE id = '{priced_product}'"),
        )
        .await?,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

/// A foto do material (ADR-027, ciclo R8) fica em colunas do próprio material: todas preenchidas
/// ou todas nulas, com formato e tamanho válidos e chave de objeto única.
#[tokio::test]
async fn material_photo_columns_are_complete_validated_and_unique() {
    let checks = with_isolated_schema(|database| async move {
        let mut transaction = database.begin().await?;
        let tenant_id = Uuid::new_v4();
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Fotos', $2)")
            .bind(tenant_id)
            .bind(format!("fotos-{tenant_id}"))
            .execute(&mut *transaction)
            .await?;
        let first = insert_material_with_conversion(&mut transaction, tenant_id).await?;
        let second: Uuid = sqlx::query_scalar(
            "INSERT INTO materials (tenant_id, category_id, name, base_unit_code, unit_dimension) \
             SELECT tenant_id, category_id, 'Botão', 'm', 'length' FROM materials WHERE id = $1 \
             RETURNING id",
        )
        .bind(first)
        .fetch_one(&mut *transaction)
        .await?;
        let key = format!(
            "tenants/{tenant_id}/materials/{first}/photo/{}",
            Uuid::new_v4()
        );
        let photo = |material: Uuid, key: &str, content_type: &str, size: &str| {
            format!(
                "UPDATE materials SET photo_storage_key = '{key}', \
                 photo_content_type = {content_type}, photo_size_bytes = {size}, \
                 photo_updated_at = now() WHERE id = '{material}'"
            )
        };
        let accepted = sqlx::query(AssertSqlSafe(photo(first, &key, "'image/png'", "1024")))
            .execute(&mut *transaction)
            .await
            .is_ok();
        let incomplete =
            format!("UPDATE materials SET photo_storage_key = 'other-key' WHERE id = '{second}'");
        let checks = vec![
            accepted,
            constraint_rejects(&mut transaction, &incomplete).await?,
            constraint_rejects(&mut transaction, &photo(second, "k2", "NULL", "10")).await?,
            constraint_rejects(&mut transaction, &photo(second, "k2", "'image/gif'", "10")).await?,
            constraint_rejects(&mut transaction, &photo(second, "k2", "'image/png'", "0")).await?,
            constraint_rejects(
                &mut transaction,
                &photo(second, "k2", "'image/png'", "5242881"),
            )
            .await?,
            constraint_rejects(&mut transaction, &photo(second, &key, "'image/png'", "10")).await?,
        ];
        transaction.rollback().await?;
        Ok(checks)
    })
    .await
    .unwrap_or_else(|error| panic!("material photo constraints must be enforceable: {error}"));
    assert_eq!(checks, vec![true; 7]);
}

/// A foto do produto (ADR-027, ciclo R8) segue as regras da foto do material: colunas do próprio
/// produto, todas preenchidas ou todas nulas, com formato, tamanho e chave única.
#[tokio::test]
async fn product_photo_columns_are_complete_validated_and_unique() {
    let checks = with_isolated_schema(|database| async move {
        let mut transaction = database.begin().await?;
        let tenant_id = Uuid::new_v4();
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Fotos', $2)")
            .bind(tenant_id)
            .bind(format!("fotos-produto-{tenant_id}"))
            .execute(&mut *transaction)
            .await?;
        let mut products = Vec::new();
        for slug in ["camisa", "vestido"] {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO catalog_products (tenant_id, name, slug) VALUES ($1, $2, $2) \
                 RETURNING id",
            )
            .bind(tenant_id)
            .bind(slug)
            .fetch_one(&mut *transaction)
            .await?;
            products.push(id);
        }
        let (first, second) = (products[0], products[1]);
        let key = format!(
            "tenants/{tenant_id}/catalog/products/{first}/photo/{}",
            Uuid::new_v4()
        );
        let photo = |product: Uuid, key: &str, content_type: &str, size: &str| {
            format!(
                "UPDATE catalog_products SET photo_storage_key = '{key}', \
                 photo_content_type = {content_type}, photo_size_bytes = {size}, \
                 photo_updated_at = now() WHERE id = '{product}'"
            )
        };
        let accepted = sqlx::query(AssertSqlSafe(photo(first, &key, "'image/webp'", "2048")))
            .execute(&mut *transaction)
            .await
            .is_ok();
        let incomplete = format!(
            "UPDATE catalog_products SET photo_storage_key = 'other-key' WHERE id = '{second}'"
        );
        let checks = vec![
            accepted,
            constraint_rejects(&mut transaction, &incomplete).await?,
            constraint_rejects(&mut transaction, &photo(second, "k2", "NULL", "10")).await?,
            constraint_rejects(&mut transaction, &photo(second, "k2", "'image/gif'", "10")).await?,
            constraint_rejects(&mut transaction, &photo(second, "k2", "'image/png'", "0")).await?,
            constraint_rejects(
                &mut transaction,
                &photo(second, "k2", "'image/png'", "5242881"),
            )
            .await?,
            constraint_rejects(&mut transaction, &photo(second, &key, "'image/png'", "10")).await?,
        ];
        transaction.rollback().await?;
        Ok(checks)
    })
    .await
    .unwrap_or_else(|error| panic!("product photo constraints must be enforceable: {error}"));
    assert_eq!(checks, vec![true; 7]);
}

// --- Parte 2, Ciclo 1: conteúdo e vitrine (ADR-028, migration 0037) ---

#[tokio::test]
async fn storefront_content_constraints_enforce_states_uniqueness_and_tenant_scope() {
    let checks = with_isolated_schema(verify_storefront_constraints).await;
    let checks = checks.unwrap_or_else(|error| panic!("storefront must be checkable: {error}"));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, passed)| !passed)
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(failed.is_empty(), "storefront checks failed: {failed:?}");
    assert_eq!(checks.len(), 30);
}

async fn verify_storefront_constraints(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let tenant = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let user = Uuid::new_v4();
    let product = Uuid::new_v4();
    let foreign_product = Uuid::new_v4();
    let collection = Uuid::new_v4();
    let foreign_collection = Uuid::new_v4();
    let section = Uuid::new_v4();
    let text_section = Uuid::new_v4();
    let page = Uuid::new_v4();
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'test-hash')")
        .bind(user)
        .bind(format!("{user}@example.test"))
        .execute(&mut *transaction)
        .await?;
    for statement in [
        format!(
            "INSERT INTO tenants (id, name, slug) VALUES ('{tenant}', 'A', 'a-{tenant}'), \
             ('{foreign}', 'B', 'b-{foreign}')"
        ),
        format!(
            "INSERT INTO catalog_products (id, tenant_id, name, slug, status) VALUES \
             ('{product}', '{tenant}', 'P', 'p', 'active'), \
             ('{foreign_product}', '{foreign}', 'P', 'p', 'active')"
        ),
        format!(
            "INSERT INTO content_store_information_versions \
             (tenant_id, version_kind, display_name, updated_by_user_id) \
             VALUES ('{tenant}', 'draft', 'Loja', '{user}')"
        ),
        format!("INSERT INTO content_store_information (tenant_id) VALUES ('{tenant}')"),
        format!(
            "INSERT INTO content_pages (id, tenant_id, slug, status) \
             VALUES ('{page}', '{tenant}', 'sobre', 'draft')"
        ),
        format!(
            "INSERT INTO content_page_versions (page_id, tenant_id, version_kind, title, body) \
             VALUES ('{page}', '{tenant}', 'draft', 'Sobre', 'Texto')"
        ),
        format!(
            "INSERT INTO content_pages (id, tenant_id, slug, status) \
             VALUES (gen_random_uuid(), '{foreign}', 'sobre', 'draft')"
        ),
        format!(
            "INSERT INTO storefront_settings (tenant_id, is_open, timezone, updated_by_user_id) \
             VALUES ('{tenant}', TRUE, 'America/Sao_Paulo', '{user}')"
        ),
        format!(
            "INSERT INTO storefront_domains (id, tenant_id, hostname, created_by_user_id) \
             VALUES (gen_random_uuid(), '{tenant}', 'loja.example.com', '{user}')"
        ),
        format!(
            "INSERT INTO storefront_collections (id, tenant_id, name, slug, status) VALUES \
             ('{collection}', '{tenant}', 'Verão', 'verao', 'draft'), \
             ('{foreign_collection}', '{foreign}', 'Verão', 'verao', 'draft')"
        ),
        format!(
            "INSERT INTO storefront_collection_products \
             (tenant_id, collection_id, product_id, position) \
             VALUES ('{tenant}', '{collection}', '{product}', 0)"
        ),
        format!(
            "INSERT INTO storefront_homepages (tenant_id, status) VALUES ('{tenant}', 'draft')"
        ),
        format!(
            "INSERT INTO storefront_homepage_sections \
             (id, tenant_id, version_kind, position, kind, collection_id) \
             VALUES ('{section}', '{tenant}', 'draft', 0, 'featured_collection', '{collection}')"
        ),
        format!(
            "INSERT INTO storefront_homepage_sections \
             (id, tenant_id, version_kind, position, kind) \
             VALUES ('{text_section}', '{tenant}', 'draft', 1, 'featured_products')"
        ),
        format!(
            "INSERT INTO storefront_homepage_section_products \
             (tenant_id, section_id, product_id, position) \
             VALUES ('{tenant}', '{text_section}', '{product}', 0)"
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }

    let mut checks = Vec::new();
    for (name, statement) in [
        (
            "page slug is unique per tenant",
            format!(
                "INSERT INTO content_pages (id, tenant_id, slug, status) \
                 VALUES (gen_random_uuid(), '{tenant}', 'sobre', 'draft')"
            ),
        ),
        (
            "scheduled page requires a start",
            format!(
                "UPDATE content_pages SET status = 'scheduled', published_at = now(), \
                 published_by_user_id = '{user}' WHERE id = '{page}'"
            ),
        ),
        (
            "schedule end must follow start",
            format!(
                "UPDATE content_pages SET status = 'scheduled', published_at = now(), \
                 published_by_user_id = '{user}', scheduled_start_at = now(), \
                 scheduled_end_at = now() WHERE id = '{page}'"
            ),
        ),
        (
            "published page requires publisher",
            format!("UPDATE content_pages SET status = 'published' WHERE id = '{page}'"),
        ),
        (
            "banner placement is closed",
            format!(
                "INSERT INTO content_banners (id, tenant_id, placement, sort_order, status) \
                 VALUES (gen_random_uuid(), '{tenant}', 'footer', 0, 'draft')"
            ),
        ),
        (
            "store header is not a homepage placement",
            format!(
                "UPDATE storefront_homepage_sections SET kind = 'hero_banners', \
                 collection_id = NULL, banner_placement = 'store_header' WHERE id = '{section}'"
            ),
        ),
        (
            "announcement text is not empty",
            format!(
                "UPDATE content_store_information_versions SET announcement_text = '' \
                 WHERE tenant_id = '{tenant}'"
            ),
        ),
        (
            "announcement text is bounded",
            format!(
                "UPDATE content_store_information_versions \
                 SET announcement_text = repeat('x', 121) WHERE tenant_id = '{tenant}'"
            ),
        ),
        (
            "announcement link requires a text",
            format!(
                "UPDATE content_store_information_versions \
                 SET announcement_target_url = '/x' WHERE tenant_id = '{tenant}'"
            ),
        ),
        (
            "banner sort order is bounded",
            format!(
                "INSERT INTO content_banners (id, tenant_id, placement, sort_order, status) \
                 VALUES (gen_random_uuid(), '{tenant}', 'home_hero', 1001, 'draft')"
            ),
        ),
        (
            "city requires state",
            format!(
                "UPDATE content_store_information_versions SET address_city = 'Recife' \
                 WHERE tenant_id = '{tenant}'"
            ),
        ),
        (
            "social links require https",
            format!(
                "UPDATE content_store_information_versions SET instagram_url = 'http://x.com' \
                 WHERE tenant_id = '{tenant}'"
            ),
        ),
        (
            "currency is BRL",
            format!("UPDATE storefront_settings SET currency = 'USD' WHERE tenant_id = '{tenant}'"),
        ),
        (
            "hostname is globally unique",
            format!(
                "INSERT INTO storefront_domains (id, tenant_id, hostname, created_by_user_id) \
                 VALUES (gen_random_uuid(), '{foreign}', 'loja.example.com', '{user}')"
            ),
        ),
        (
            "hostname is lowercase",
            format!(
                "INSERT INTO storefront_domains (id, tenant_id, hostname, created_by_user_id) \
                 VALUES (gen_random_uuid(), '{foreign}', 'Outra.example.com', '{user}')"
            ),
        ),
        (
            "collection slug is unique per tenant",
            format!(
                "INSERT INTO storefront_collections (id, tenant_id, name, slug, status) \
                 VALUES (gen_random_uuid(), '{tenant}', 'V', 'verao', 'draft')"
            ),
        ),
        (
            "collection refuses a foreign product",
            format!(
                "INSERT INTO storefront_collection_products \
                 (tenant_id, collection_id, product_id, position) \
                 VALUES ('{tenant}', '{collection}', '{foreign_product}', 1)"
            ),
        ),
        (
            "section refuses a foreign collection",
            format!(
                "UPDATE storefront_homepage_sections SET collection_id = '{foreign_collection}' \
                 WHERE id = '{section}'"
            ),
        ),
        (
            "section refuses a foreign product",
            format!(
                "INSERT INTO storefront_homepage_section_products \
                 (tenant_id, section_id, product_id, position) \
                 VALUES ('{tenant}', '{text_section}', '{foreign_product}', 1)"
            ),
        ),
        (
            "text section requires a body",
            format!(
                "UPDATE storefront_homepage_sections SET kind = 'text' \
                 WHERE id = '{text_section}'"
            ),
        ),
        (
            "referenced product cannot be removed on its own",
            format!("DELETE FROM catalog_products WHERE id = '{product}'"),
        ),
        (
            "referenced collection cannot be removed on its own",
            format!("DELETE FROM storefront_collections WHERE id = '{collection}'"),
        ),
        (
            "unknown audit action is rejected",
            format!(
                "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
                 VALUES ('{tenant}', '{user}', 'content.page.deleted', 'content_page', '{page}')"
            ),
        ),
    ] {
        checks.push((
            name.to_owned(),
            constraint_rejects(&mut transaction, &statement).await?,
        ));
    }
    for (name, statement) in [
        (
            "banner accepts the store header",
            format!(
                "INSERT INTO content_banners (id, tenant_id, placement, sort_order, status) \
                 VALUES (gen_random_uuid(), '{tenant}', 'store_header', 0, 'draft')"
            ),
        ),
        (
            "store information accepts an announcement",
            format!(
                "UPDATE content_store_information_versions \
                 SET announcement_text = repeat('é', 120), announcement_target_url = '/x' \
                 WHERE tenant_id = '{tenant}'"
            ),
        ),
    ] {
        let accepted = sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await
            .is_ok();
        checks.push((name.to_owned(), accepted));
    }
    for (action, entity) in [
        ("content.page.published", "content_page"),
        ("content.banner.scheduled", "banner"),
        ("storefront.homepage.published", "homepage"),
        ("storefront.domain.registered", "store_domain"),
    ] {
        let accepted = sqlx::query(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ($1, $2, $3, $4, $1)",
        )
        .bind(tenant)
        .bind(user)
        .bind(action)
        .bind(entity)
        .execute(&mut *transaction)
        .await
        .is_ok();
        checks.push((format!("audit accepts {action}"), accepted));
    }
    let removed = sqlx::query("DELETE FROM tenants WHERE id = $1")
        .bind(tenant)
        .execute(&mut *transaction)
        .await
        .is_ok();
    checks.push((
        "tenant removal cascades through content and storefront".to_owned(),
        removed,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

// --- Parte 2, Ciclo 2: imagens de conteúdo (ADR-029, migration 0038) ---

#[tokio::test]
async fn content_images_are_validated_tenant_scoped_and_required_by_published_banners() {
    let checks = with_isolated_schema(verify_content_image_constraints)
        .await
        .unwrap_or_else(|error| panic!("content_images must be checkable: {error}"));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, passed)| !passed)
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(
        failed.is_empty(),
        "content_images checks failed: {failed:?}"
    );
    assert_eq!(checks.len(), 9);
}

async fn verify_content_image_constraints(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let tenant = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let user = Uuid::new_v4();
    let image = Uuid::new_v4();
    let foreign_image = Uuid::new_v4();
    let banner = Uuid::new_v4();
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'test-hash')")
        .bind(user)
        .bind(format!("{user}@example.test"))
        .execute(&mut *transaction)
        .await?;
    let insert_image = |id: Uuid, tenant: Uuid, key: &str, content_type: &str, size: i64| {
        format!(
            "INSERT INTO content_images \
             (id, tenant_id, storage_key, content_type, size_bytes, created_by_user_id) \
             VALUES ('{id}', '{tenant}', '{key}', '{content_type}', {size}, '{user}')"
        )
    };
    for statement in [
        format!(
            "INSERT INTO tenants (id, name, slug) VALUES ('{tenant}', 'A', 'a-{tenant}'), \
             ('{foreign}', 'B', 'b-{foreign}')"
        ),
        insert_image(image, tenant, "k1", "image/png", 10),
        insert_image(foreign_image, foreign, "k2", "image/webp", 10),
        format!(
            "INSERT INTO content_banners (id, tenant_id, placement, sort_order, status) \
             VALUES ('{banner}', '{tenant}', 'home_hero', 0, 'draft')"
        ),
        format!(
            "INSERT INTO content_banner_versions \
             (banner_id, tenant_id, version_kind, title, image_id) \
             VALUES ('{banner}', '{tenant}', 'draft', 'Promo', '{image}')"
        ),
        format!(
            "INSERT INTO content_store_information_versions \
             (tenant_id, version_kind, display_name, updated_by_user_id, logo_image_id) \
             VALUES ('{tenant}', 'draft', 'Loja', '{user}', '{image}')"
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    let mut checks = Vec::new();
    for (name, statement) in [
        (
            "content type is closed",
            insert_image(Uuid::new_v4(), tenant, "k3", "image/gif", 10),
        ),
        (
            "size is positive",
            insert_image(Uuid::new_v4(), tenant, "k4", "image/png", 0),
        ),
        (
            "size is bounded",
            insert_image(Uuid::new_v4(), tenant, "k5", "image/png", 5_242_881),
        ),
        (
            "storage key is unique",
            insert_image(Uuid::new_v4(), tenant, "k1", "image/png", 10),
        ),
        (
            "banner refuses a foreign image",
            format!(
                "UPDATE content_banner_versions SET image_id = '{foreign_image}' \
                 WHERE banner_id = '{banner}'"
            ),
        ),
        (
            "logo refuses a foreign image",
            format!(
                "UPDATE content_store_information_versions SET logo_image_id = '{foreign_image}' \
                 WHERE tenant_id = '{tenant}'"
            ),
        ),
        (
            "published banner requires an image",
            format!(
                "INSERT INTO content_banner_versions (banner_id, tenant_id, version_kind, title) \
                 VALUES ('{banner}', '{tenant}', 'published', 'Promo')"
            ),
        ),
        (
            "referenced image cannot be removed",
            format!("DELETE FROM content_images WHERE id = '{image}'"),
        ),
    ] {
        checks.push((
            name.to_owned(),
            constraint_rejects(&mut transaction, &statement).await?,
        ));
    }
    let removed = sqlx::query("DELETE FROM tenants WHERE id = $1")
        .bind(tenant)
        .execute(&mut *transaction)
        .await
        .is_ok();
    checks.push((
        "tenant removal cascades through referenced images".to_owned(),
        removed,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

// --- Parte 2, Ciclo 3: publicação de produto na vitrine (ADR-030, migration 0039) ---

#[tokio::test]
async fn product_publications_are_tenant_scoped_audited_and_searchable_without_accents() {
    let checks = with_isolated_schema(verify_product_publications)
        .await
        .unwrap_or_else(|error| panic!("product publications must be checkable: {error}"));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, passed)| !passed)
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(
        failed.is_empty(),
        "product publication checks failed: {failed:?}"
    );
    assert_eq!(checks.len(), 10);
}

async fn verify_product_publications(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let tenant = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let user = Uuid::new_v4();
    let product = Uuid::new_v4();
    let foreign_product = Uuid::new_v4();
    let mut checks = Vec::new();

    let primary_key: Vec<String> = sqlx::query_scalar(
        "SELECT a.attname::text FROM pg_index i \
         JOIN unnest(i.indkey) WITH ORDINALITY AS k(attnum, position) ON TRUE \
         JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = k.attnum \
         WHERE i.indrelid = to_regclass('storefront_product_publications') AND i.indisprimary \
         ORDER BY k.position",
    )
    .fetch_all(&mut *transaction)
    .await?;
    checks.push((
        "primary key is (tenant_id, product_id)".to_owned(),
        primary_key == ["tenant_id", "product_id"],
    ));
    let indexed: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_indexes WHERE schemaname = current_schema() \
         AND tablename = 'storefront_product_publications' \
         AND indexdef LIKE '%(tenant_id, published_at DESC, product_id DESC)')",
    )
    .fetch_one(&mut *transaction)
    .await?;
    checks.push(("publication order is indexed".to_owned(), indexed));
    let plain: String = sqlx::query_scalar("SELECT public.unaccent('Ação')")
        .fetch_one(&mut *transaction)
        .await?;
    checks.push(("unaccent is available".to_owned(), plain == "Acao"));

    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'test-hash')")
        .bind(user)
        .bind(format!("{user}@example.test"))
        .execute(&mut *transaction)
        .await?;
    for statement in [
        format!(
            "INSERT INTO tenants (id, name, slug) VALUES ('{tenant}', 'A', 'a-{tenant}'), \
             ('{foreign}', 'B', 'b-{foreign}')"
        ),
        format!(
            "INSERT INTO catalog_products (id, tenant_id, name, slug) VALUES \
             ('{product}', '{tenant}', 'P', 'p'), ('{foreign_product}', '{foreign}', 'Q', 'q')"
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    let publish = |tenant: Uuid, product: Uuid, user: &str| {
        format!(
            "INSERT INTO storefront_product_publications \
             (tenant_id, product_id, published_by_user_id) \
             VALUES ('{tenant}', '{product}', {user})"
        )
    };
    let actor = format!("'{user}'");
    checks.push((
        "another tenant's product is refused".to_owned(),
        constraint_rejects(&mut transaction, &publish(tenant, foreign_product, &actor)).await?,
    ));
    checks.push((
        "actor is required".to_owned(),
        constraint_rejects(&mut transaction, &publish(tenant, product, "NULL")).await?,
    ));
    sqlx::query(AssertSqlSafe(publish(tenant, product, &actor)))
        .execute(&mut *transaction)
        .await?;
    let instant: bool =
        sqlx::query_scalar("SELECT published_at IS NOT NULL FROM storefront_product_publications")
            .fetch_one(&mut *transaction)
            .await?;
    checks.push(("publication instant is recorded".to_owned(), instant));
    checks.push((
        "a product is published once".to_owned(),
        constraint_rejects(&mut transaction, &publish(tenant, product, &actor)).await?,
    ));
    for action in [
        "storefront.product.published",
        "storefront.product.unpublished",
    ] {
        let accepted = sqlx::query(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ($1, $2, $3, 'product', $4)",
        )
        .bind(tenant)
        .bind(user)
        .bind(action)
        .bind(product)
        .execute(&mut *transaction)
        .await
        .is_ok();
        checks.push((format!("audit accepts {action}"), accepted));
    }
    let removed = sqlx::query("DELETE FROM tenants WHERE id = $1")
        .bind(tenant)
        .execute(&mut *transaction)
        .await
        .is_ok();
    checks.push(("tenant removal cascades".to_owned(), removed));
    transaction.rollback().await?;
    Ok(checks)
}

#[tokio::test]
async fn product_publications_migration_refuses_unaccent_outside_public() {
    let refusal = with_empty_isolated_schema(migrate_with_unaccent_outside_public)
        .await
        .unwrap_or_else(|error| panic!("the unaccent check must be checkable: {error}"));
    let message = refusal.unwrap_or_else(|| {
        panic!("migration 0039 must fail when unaccent lives outside schema public")
    });
    assert!(
        message.contains("unaccent") && message.contains("public"),
        "the failure must name the extension and the schema: {message}"
    );
}

/// Aplica a 0039 com o `unaccent` em outro schema, numa transação desfeita ao final para não
/// afetar o banco compartilhado; devolve o erro da migration, se houver.
async fn migrate_with_unaccent_outside_public(database: PgPool) -> TestResult<Option<String>> {
    apply_migration_scripts(&database, 1..=38).await?;
    let schema: String = sqlx::query_scalar("SELECT current_schema()")
        .fetch_one(&database)
        .await?;
    let script = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("migrations/0039_storefront_product_publications.sql"),
    )?;
    let mut transaction = database.begin().await?;
    sqlx::raw_sql(AssertSqlSafe(format!(
        "CREATE EXTENSION IF NOT EXISTS unaccent WITH SCHEMA public; \
         ALTER EXTENSION unaccent SET SCHEMA \"{schema}\""
    )))
    .execute(&mut *transaction)
    .await?;
    let outcome = sqlx::raw_sql(AssertSqlSafe(script))
        .execute(&mut *transaction)
        .await;
    transaction.rollback().await?;
    Ok(outcome.err().map(|error| error.to_string()))
}

// --- Parte 2, Ciclo 4: conta do consumidor (ADR-031, migration 0040) ---

#[tokio::test]
async fn consumer_accounts_are_tenant_scoped_and_unlinked_from_admin_identity() {
    let checks = with_isolated_schema(verify_consumer_accounts)
        .await
        .unwrap_or_else(|error| panic!("consumer accounts must be checkable: {error}"));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, passed)| !passed)
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(
        failed.is_empty(),
        "consumer account checks failed: {failed:?}"
    );
    assert_eq!(checks.len(), 26);
}

async fn verify_consumer_accounts(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let tenant = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let customer = Uuid::new_v4();
    let other_customer = Uuid::new_v4();
    let third_customer = Uuid::new_v4();
    let foreign_customer = Uuid::new_v4();
    let account = Uuid::new_v4();
    let mut checks = Vec::new();

    for statement in [
        format!(
            "INSERT INTO tenants (id, name, slug) VALUES ('{tenant}', 'A', 'a-{tenant}'), \
             ('{foreign}', 'B', 'b-{foreign}')"
        ),
        format!(
            "INSERT INTO customers (id, tenant_id, name) VALUES ('{customer}', '{tenant}', 'C'), \
             ('{other_customer}', '{tenant}', 'D'), ('{third_customer}', '{tenant}', 'E'), \
             ('{foreign_customer}', '{foreign}', 'F')"
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }

    let insert_account = |tenant: Uuid, customer: Uuid, id: Uuid, email: &str, hash: &str| {
        format!(
            "INSERT INTO consumer_accounts (id, tenant_id, customer_id, email, password_hash) \
             VALUES ('{id}', '{tenant}', '{customer}', '{email}', {hash})"
        )
    };
    sqlx::query(AssertSqlSafe(insert_account(
        tenant,
        customer,
        account,
        "ana@example.test",
        "'hash'",
    )))
    .execute(&mut *transaction)
    .await?;
    for (name, statement) in [
        (
            "e-mail is unique per tenant ignoring case",
            insert_account(
                tenant,
                other_customer,
                Uuid::new_v4(),
                "ANA@example.test",
                "'hash'",
            ),
        ),
        (
            "another tenant's customer is refused",
            insert_account(
                tenant,
                foreign_customer,
                Uuid::new_v4(),
                "b@example.test",
                "'hash'",
            ),
        ),
        (
            "a customer has at most one account",
            insert_account(tenant, customer, Uuid::new_v4(), "c@example.test", "'hash'"),
        ),
        (
            "password hash is required",
            insert_account(
                tenant,
                other_customer,
                Uuid::new_v4(),
                "d@example.test",
                "NULL",
            ),
        ),
        (
            "e-mail requires an at sign",
            insert_account(tenant, other_customer, Uuid::new_v4(), "invalid", "'hash'"),
        ),
    ] {
        checks.push((
            name.to_owned(),
            constraint_rejects(&mut transaction, &statement).await?,
        ));
    }
    sqlx::query(AssertSqlSafe(insert_account(
        foreign,
        foreign_customer,
        Uuid::new_v4(),
        "ana@example.test",
        "'hash'",
    )))
    .execute(&mut *transaction)
    .await?;
    checks.push((
        "the same e-mail is accepted in another tenant".to_owned(),
        true,
    ));

    for table in ["consumer_sessions", "consumer_password_reset_tokens"] {
        let insert = |tenant: Uuid, account: Uuid, hash: &str, expires: &str| {
            format!(
                "INSERT INTO {table} (id, tenant_id, account_id, token_hash, expires_at) \
                 VALUES ('{}', '{tenant}', '{account}', {hash}, {expires})",
                Uuid::new_v4()
            )
        };
        let hash = "decode(repeat('ab', 32), 'hex')";
        sqlx::query(AssertSqlSafe(insert(tenant, account, hash, "now()")))
            .execute(&mut *transaction)
            .await?;
        for (name, statement) in [
            (
                "token hash must have 32 bytes",
                insert(tenant, account, "decode('abcd', 'hex')", "now()"),
            ),
            (
                "token hash is unique",
                insert(tenant, account, hash, "now()"),
            ),
            (
                "another tenant's account is refused",
                insert(foreign, account, "decode(repeat('cd', 32), 'hex')", "now()"),
            ),
            (
                "expiry is required",
                insert(tenant, account, "decode(repeat('ef', 32), 'hex')", "NULL"),
            ),
        ] {
            checks.push((
                format!("{table}: {name}"),
                constraint_rejects(&mut transaction, &statement).await?,
            ));
        }
    }

    let administrative: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_constraint c \
         JOIN pg_class source ON source.oid = c.conrelid \
         JOIN pg_class target ON target.oid = c.confrelid \
         WHERE c.contype = 'f' AND source.relnamespace = current_schema()::regnamespace \
           AND source.relname LIKE 'consumer\\_%' \
           AND target.relname IN ('users', 'memberships', 'auth_sessions', 'auth_refresh_tokens', \
                                  'team_invitations', 'roles', 'permissions')",
    )
    .fetch_one(&mut *transaction)
    .await?;
    checks.push((
        "no foreign key to administrative identity".to_owned(),
        administrative == 0,
    ));
    let columns: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.columns \
         WHERE table_schema = current_schema() AND table_name LIKE 'consumer\\_%' \
           AND (column_name LIKE '%user%' OR column_name LIKE '%role%' \
                OR column_name LIKE '%permission%' OR column_name LIKE '%membership%')",
    )
    .fetch_one(&mut *transaction)
    .await?;
    checks.push(("no administrative columns".to_owned(), columns == 0));

    let insert_address = |columns: &str, values: &str| {
        format!(
            "INSERT INTO customers_addresses (tenant_id, customer_id, label, street, city, region, \
             postal_code, country_code{columns}) VALUES ('{tenant}', '{customer}', 'Casa', 'Rua', \
             'Cidade', 'SP', '01310100', 'BR'{values})"
        )
    };
    let optional: bool = sqlx::query_scalar(AssertSqlSafe(format!(
        "{} RETURNING recipient_name IS NULL AND number IS NULL AND district IS NULL \
         AND NOT is_default",
        insert_address("", "")
    )))
    .fetch_one(&mut *transaction)
    .await?;
    checks.push((
        "new address columns are optional and not default".to_owned(),
        optional,
    ));
    for (column, limit) in [("recipient_name", 120), ("number", 20), ("district", 120)] {
        let blank = constraint_rejects(
            &mut transaction,
            &insert_address(&format!(", {column}"), ", '  '"),
        )
        .await?;
        let long = constraint_rejects(
            &mut transaction,
            &insert_address(
                &format!(", {column}"),
                &format!(", repeat('a', {})", limit + 1),
            ),
        )
        .await?;
        checks.push((format!("{column} refuses blank"), blank));
        checks.push((format!("{column} is limited to {limit}"), long));
    }
    sqlx::query(AssertSqlSafe(insert_address(", is_default", ", TRUE")))
        .execute(&mut *transaction)
        .await?;
    checks.push((
        "only one default address per customer".to_owned(),
        constraint_rejects(&mut transaction, &insert_address(", is_default", ", TRUE")).await?,
    ));

    sqlx::query("DELETE FROM consumer_accounts WHERE id = $1")
        .bind(account)
        .execute(&mut *transaction)
        .await?;
    let orphans: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM consumer_sessions) \
              + (SELECT count(*) FROM consumer_password_reset_tokens)",
    )
    .fetch_one(&mut *transaction)
    .await?;
    checks.push((
        "removing the account removes sessions and tokens".to_owned(),
        orphans == 0,
    ));
    sqlx::query("DELETE FROM tenants WHERE id = $1")
        .bind(foreign)
        .execute(&mut *transaction)
        .await?;
    let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM consumer_accounts")
        .fetch_one(&mut *transaction)
        .await?;
    checks.push((
        "removing the tenant removes its accounts".to_owned(),
        remaining == 0,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

/// Parte 2, Ciclo 5: carrinhos, linhas e resgates de cupom (data-model.md do 006).
#[tokio::test]
async fn carts_and_coupon_redemptions_are_tenant_scoped_and_constrained() {
    let checks = with_isolated_schema(verify_carts_and_redemptions)
        .await
        .unwrap_or_else(|error| panic!("carts and redemptions must be checkable: {error}"));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, passed)| !passed)
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(failed.is_empty(), "cart schema checks failed: {failed:?}");
    assert_eq!(checks.len(), 31);
}

async fn verify_carts_and_redemptions(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let [tenant, foreign, customer, foreign_customer, account] =
        std::array::from_fn(|_| Uuid::new_v4());
    let [
        user,
        product,
        other_product,
        variant,
        foreign_product,
        foreign_variant,
    ] = std::array::from_fn(|_| Uuid::new_v4());
    let [coupon, foreign_coupon, cart, account_cart] = std::array::from_fn(|_| Uuid::new_v4());
    for statement in [
        format!(
            "INSERT INTO tenants (id, name, slug) VALUES ('{tenant}', 'A', 'a-{tenant}'), \
             ('{foreign}', 'B', 'b-{foreign}')"
        ),
        format!(
            "INSERT INTO users (id, email, password_hash) VALUES ('{user}', '{user}@x.test', 'h')"
        ),
        format!(
            "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) VALUES \
             ('{user}', '{tenant}', TRUE, 'owner'), ('{user}', '{foreign}', TRUE, 'owner')"
        ),
        format!(
            "INSERT INTO customers (id, tenant_id, name) VALUES ('{customer}', '{tenant}', 'C'), \
             ('{foreign_customer}', '{foreign}', 'F')"
        ),
        format!(
            "INSERT INTO consumer_accounts (id, tenant_id, customer_id, email, password_hash) \
             VALUES ('{account}', '{tenant}', '{customer}', 'a@x.test', 'h')"
        ),
        format!(
            "INSERT INTO catalog_products (id, tenant_id, name, slug, status) VALUES \
             ('{product}', '{tenant}', 'P', 'p', 'active'), \
             ('{other_product}', '{tenant}', 'Q', 'q', 'active'), \
             ('{foreign_product}', '{foreign}', 'R', 'r', 'active')"
        ),
        format!(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature, name) \
             VALUES ('{variant}', '{tenant}', '{product}', 'S1', '', 'V'), \
             ('{foreign_variant}', '{foreign}', '{foreign_product}', 'S2', '', 'W')"
        ),
        format!(
            "INSERT INTO promotions_coupons (id, tenant_id, code, discount_type, discount_value, \
             status, created_by_user_id) VALUES \
             ('{coupon}', '{tenant}', 'OFF', 'percentage', 10, 'active', '{user}'), \
             ('{foreign_coupon}', '{foreign}', 'OFF', 'percentage', 10, 'active', '{user}')"
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    let mut checks = Vec::new();

    let hash = |byte: u8| format!("decode(repeat('{byte:02x}', 32), 'hex')");
    let insert_cart = |id: Uuid, token: String, extra_columns: &str, extra_values: String| {
        format!(
            "INSERT INTO sales_carts (id, tenant_id, token_hash, expires_at{extra_columns}) \
             VALUES ('{id}', '{tenant}', {token}, now() + interval '30 days'{extra_values})"
        )
    };
    for statement in [
        insert_cart(cart, hash(1), "", String::new()),
        insert_cart(
            account_cart,
            hash(2),
            ", consumer_account_id",
            format!(", '{account}'"),
        ),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }

    let new_cart = |token: u8, columns: &str, values: String| {
        insert_cart(Uuid::new_v4(), hash(token), columns, values)
    };
    let foreign_account_cart = format!(
        "INSERT INTO sales_carts (id, tenant_id, token_hash, consumer_account_id, expires_at) \
         VALUES ('{}', '{foreign}', {}, '{account}', now() + interval '1 day')",
        Uuid::new_v4(),
        hash(3)
    );
    let self_merge = Uuid::new_v4();
    let item = |cart: Uuid, product: Uuid, variant: Uuid, quantity: i32| {
        format!(
            "INSERT INTO sales_cart_items (tenant_id, cart_id, product_id, variant_id, quantity) \
             VALUES ('{tenant}', '{cart}', '{product}', '{variant}', {quantity})"
        )
    };
    let rejected = [
        (
            "token hash has 32 bytes",
            insert_cart(
                Uuid::new_v4(),
                "decode('00', 'hex')".to_owned(),
                "",
                String::new(),
            ),
        ),
        ("token hash is unique", new_cart(1, "", String::new())),
        ("account of another tenant", foreign_account_cart),
        (
            "one active cart per account",
            new_cart(4, ", consumer_account_id", format!(", '{account}'")),
        ),
        (
            "coupon code is normalized",
            new_cart(5, ", coupon_code", ", 'off'".to_owned()),
        ),
        (
            "coupon code is at most 64 characters",
            new_cart(6, ", coupon_code", format!(", '{}'", "A".repeat(65))),
        ),
        (
            "a cart cannot be merged into itself",
            insert_cart(
                self_merge,
                hash(7),
                ", merged_into_cart_id, merged_at",
                format!(", '{self_merge}', now()"),
            ),
        ),
        (
            "merge time accompanies the target",
            new_cart(8, ", merged_into_cart_id", format!(", '{cart}'")),
        ),
        (
            "a merged cart has no account",
            new_cart(
                9,
                ", merged_into_cart_id, merged_at, consumer_account_id",
                format!(", '{cart}', now(), '{account}'"),
            ),
        ),
        (
            "expiry is after creation",
            format!(
                "INSERT INTO sales_carts (id, tenant_id, token_hash, expires_at) VALUES \
                 ('{}', '{tenant}', {}, now() - interval '1 day')",
                Uuid::new_v4(),
                hash(10)
            ),
        ),
        (
            "variant of another product",
            item(cart, other_product, variant, 1),
        ),
        (
            "variant of another tenant",
            item(cart, foreign_product, foreign_variant, 1),
        ),
        ("quantity zero", item(cart, product, variant, 0)),
        ("quantity above 99", item(cart, product, variant, 100)),
    ];
    for (name, statement) in rejected {
        checks.push((
            name.to_owned(),
            constraint_rejects(&mut transaction, &statement).await?,
        ));
    }
    let merged = new_cart(
        11,
        ", merged_into_cart_id, merged_at",
        format!(", '{account_cart}', now()"),
    );
    checks.push((
        "a merged cart is accepted".to_owned(),
        !constraint_rejects(&mut transaction, &merged).await?,
    ));
    sqlx::query(AssertSqlSafe(item(cart, product, variant, 1)))
        .execute(&mut *transaction)
        .await?;
    checks.push((
        "one line per variant".to_owned(),
        constraint_rejects(&mut transaction, &item(cart, product, variant, 2)).await?,
    ));
    sqlx::query(AssertSqlSafe(format!(
        "DELETE FROM sales_carts WHERE id = '{cart}'"
    )))
    .execute(&mut *transaction)
    .await?;
    let lines: i64 = sqlx::query_scalar("SELECT count(*) FROM sales_cart_items")
        .fetch_one(&mut *transaction)
        .await?;
    checks.push(("deleting the cart deletes its lines".to_owned(), lines == 0));
    sqlx::query(AssertSqlSafe(format!(
        "DELETE FROM consumer_accounts WHERE id = '{account}'"
    )))
    .execute(&mut *transaction)
    .await?;
    let carts: i64 = sqlx::query_scalar("SELECT count(*) FROM sales_carts")
        .fetch_one(&mut *transaction)
        .await?;
    checks.push((
        "deleting the account deletes its cart".to_owned(),
        carts == 0,
    ));

    #[derive(Clone)]
    struct Redemption {
        tenant: Uuid,
        coupon: Uuid,
        customer: Uuid,
        key: &'static str,
        discount: &'static str,
        kind: &'static str,
        value: &'static str,
        currency: &'static str,
    }
    let insert = |row: Redemption| {
        format!(
            "INSERT INTO promotions_coupon_redemptions (id, tenant_id, coupon_id, coupon_code, \
             customer_id, idempotency_key, subtotal_amount, discount_amount, discount_type, \
             discount_value, currency) VALUES ('{}', '{}', '{}', 'OFF', '{}', '{}', 10.00, {}, \
             '{}', {}, '{}')",
            Uuid::new_v4(),
            row.tenant,
            row.coupon,
            row.customer,
            row.key,
            row.discount,
            row.kind,
            row.value,
            row.currency
        )
    };
    let valid = Redemption {
        tenant,
        coupon,
        customer,
        key: "key-1",
        discount: "1.00",
        kind: "percentage",
        value: "10",
        currency: "BRL",
    };
    sqlx::query(AssertSqlSafe(insert(valid.clone())))
        .execute(&mut *transaction)
        .await?;
    let other = Redemption {
        key: "key-2",
        ..valid.clone()
    };
    for (name, row) in [
        ("idempotency key is unique per tenant", valid.clone()),
        (
            "idempotency key format",
            Redemption {
                key: "bad key",
                ..other.clone()
            },
        ),
        (
            "coupon of another tenant",
            Redemption {
                coupon: foreign_coupon,
                ..other.clone()
            },
        ),
        (
            "customer of another tenant",
            Redemption {
                customer: foreign_customer,
                ..other.clone()
            },
        ),
        (
            "negative discount",
            Redemption {
                discount: "-0.01",
                ..other.clone()
            },
        ),
        (
            "discount above the subtotal",
            Redemption {
                discount: "10.01",
                ..other.clone()
            },
        ),
        (
            "currency is BRL",
            Redemption {
                currency: "USD",
                ..other.clone()
            },
        ),
        (
            "discount type is known",
            Redemption {
                kind: "other",
                ..other.clone()
            },
        ),
        (
            "discount value is positive",
            Redemption {
                value: "0",
                ..other.clone()
            },
        ),
        (
            "percentage is at most one hundred",
            Redemption {
                value: "100.01",
                ..other.clone()
            },
        ),
    ] {
        checks.push((
            name.to_owned(),
            constraint_rejects(&mut transaction, &insert(row)).await?,
        ));
    }
    let same_key_elsewhere = insert(Redemption {
        tenant: foreign,
        coupon: foreign_coupon,
        customer: foreign_customer,
        ..valid
    });
    checks.push((
        "the same key is accepted in another tenant".to_owned(),
        !constraint_rejects(&mut transaction, &same_key_elsewhere).await?,
    ));
    checks.push((
        "a redeemed coupon cannot be deleted".to_owned(),
        constraint_rejects(
            &mut transaction,
            &format!("DELETE FROM promotions_coupons WHERE id = '{coupon}'"),
        )
        .await?,
    ));
    // Fixtures e a remoção de uma loja apagam o tenant inteiro, com usos registrados.
    sqlx::query(AssertSqlSafe(format!(
        "DELETE FROM tenants WHERE id = '{tenant}'"
    )))
    .execute(&mut *transaction)
    .await?;
    checks.push((
        "removing the tenant removes its redemptions".to_owned(),
        true,
    ));
    transaction.rollback().await?;
    Ok(checks)
}

/// Parte 2, Ciclo 6 (ADR-033): regras de entrega e cotações com escopo de loja.
#[tokio::test]
async fn shipping_schema_enforces_rules_and_immutable_quote_shape() {
    let checks = with_isolated_schema(verify_shipping_constraints)
        .await
        .unwrap_or_else(|error| panic!("shipping schema must be checkable: {error}"));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, passed)| !passed)
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(failed.is_empty(), "shipping checks failed: {failed:?}");
}

async fn verify_shipping_constraints(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    let user = Uuid::new_v4();
    for id in [tenant, other] {
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Frete', $2)")
            .bind(id)
            .bind(format!("frete-{id}"))
            .execute(&mut *transaction)
            .await?;
    }
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'test-hash')")
        .bind(user)
        .bind(format!("{user}@example.test"))
        .execute(&mut *transaction)
        .await?;
    let cart = Uuid::new_v4();
    let other_cart = Uuid::new_v4();
    for (id, owner, hash) in [(cart, tenant, "11"), (other_cart, other, "22")] {
        sqlx::query(AssertSqlSafe(format!(
            "INSERT INTO sales_carts (id, tenant_id, token_hash, expires_at) \
             VALUES ('{id}', '{owner}', decode(repeat('{hash}', 32), 'hex'), \
             now() + interval '1 day')"
        )))
        .execute(&mut *transaction)
        .await?;
    }
    let region = Uuid::new_v4();
    let other_region = Uuid::new_v4();
    for (owner, id) in [(tenant, region), (other, other_region)] {
        sqlx::query(
            "INSERT INTO shipping_settings \
             (tenant_id, version, preparation_days, updated_at, updated_by_user_id) \
             VALUES ($1, 1, 2, now(), $2)",
        )
        .bind(owner)
        .bind(user)
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "INSERT INTO shipping_regions \
             (tenant_id, id, position, name, postal_code_start, postal_code_end) \
             VALUES ($1, $2, 0, 'Capital', '01000000', '05999999')",
        )
        .bind(owner)
        .bind(id)
        .execute(&mut *transaction)
        .await?;
    }
    sqlx::query(
        "INSERT INTO shipping_methods \
         (tenant_id, region_id, position, name, fee, transit_min_days, transit_max_days) \
         VALUES ($1, $2, 1, 'Padrão', 15, 1, 2)",
    )
    .bind(tenant)
    .bind(region)
    .execute(&mut *transaction)
    .await?;
    let quote = Uuid::new_v4();
    let quote_row = |id: Uuid, cart_id: Uuid, postal: &str, bytes: u8, subtotal: &str, ttl: i32| {
        format!(
            "INSERT INTO shipping_quotes (id, tenant_id, cart_id, postal_code, region_name, \
             region_postal_code_start, region_postal_code_end, preparation_days, rules_version, \
             timezone, utc_offset_minutes, subtotal_after_discount, cart_fingerprint, issued_at, \
             expires_at) VALUES ('{id}', '{tenant}', '{cart_id}', '{postal}', 'Capital', \
             '01000000', '05999999', 2, 1, 'America/Sao_Paulo', -180, {subtotal}, \
             decode(repeat('ab', {bytes}), 'hex'), now(), now() + interval '{ttl} seconds')"
        )
    };
    sqlx::query(AssertSqlSafe(quote_row(
        quote, cart, "01310100", 32, "10.00", 1800,
    )))
    .execute(&mut *transaction)
    .await?;
    let option_row =
        |code: i32, fee: &str, free: bool, min: i32, max: i32, from: &str, to: &str| {
            format!(
                "INSERT INTO shipping_quote_options (tenant_id, quote_id, code, name, \
             configured_fee, fee, free_shipping_applied, transit_min_days, transit_max_days, \
             min_days, max_days, earliest_date, latest_date) VALUES ('{tenant}', '{quote}', \
             {code}, 'Padrão', 15, {fee}, {free}, 1, 2, {min}, {max}, '{from}', '{to}')"
            )
        };
    sqlx::query(AssertSqlSafe(option_row(
        1,
        "15",
        false,
        3,
        4,
        "2027-01-01",
        "2027-01-02",
    )))
    .execute(&mut *transaction)
    .await?;

    let region_insert = |position: i32, name: &str, start: &str, end: &str| {
        format!(
            "INSERT INTO shipping_regions \
             (tenant_id, id, position, name, postal_code_start, postal_code_end) \
             VALUES ('{tenant}', gen_random_uuid(), {position}, '{name}', '{start}', '{end}')"
        )
    };
    let method_insert = |owner_region: Uuid,
                         position: i32,
                         name: &str,
                         fee: &str,
                         free: &str,
                         min: i32,
                         max: i32| {
        format!(
            "INSERT INTO shipping_methods (tenant_id, region_id, position, name, fee, \
             free_shipping_min_subtotal, transit_min_days, transit_max_days) VALUES \
             ('{tenant}', '{owner_region}', {position}, '{name}', {fee}, {free}, {min}, {max})"
        )
    };
    let statements: Vec<(&str, String)> = vec![
        (
            "preparation -1",
            "UPDATE shipping_settings SET preparation_days = -1".to_owned(),
        ),
        (
            "preparation 31",
            "UPDATE shipping_settings SET preparation_days = 31".to_owned(),
        ),
        (
            "version 0",
            "UPDATE shipping_settings SET version = 0".to_owned(),
        ),
        (
            "unknown actor",
            "UPDATE shipping_settings SET updated_by_user_id = gen_random_uuid()".to_owned(),
        ),
        ("short start", region_insert(1, "A", "1234567", "20000000")),
        (
            "lettered end",
            region_insert(1, "A", "10000000", "2000000a"),
        ),
        (
            "inverted range",
            region_insert(1, "A", "20000000", "10000000"),
        ),
        (
            "repeated region name",
            region_insert(1, "Capital", "10000000", "10000000"),
        ),
        (
            "empty region name",
            region_insert(1, "", "10000000", "10000000"),
        ),
        (
            "untrimmed region name",
            region_insert(1, " A", "10000000", "10000000"),
        ),
        (
            "repeated region position",
            region_insert(0, "A", "10000000", "10000000"),
        ),
        (
            "foreign region",
            method_insert(other_region, 2, "X", "1", "NULL", 1, 1),
        ),
        (
            "method position 0",
            method_insert(region, 0, "X", "1", "NULL", 1, 1),
        ),
        (
            "method position 6",
            method_insert(region, 6, "X", "1", "NULL", 1, 1),
        ),
        (
            "repeated method name",
            method_insert(region, 2, "Padrão", "1", "NULL", 1, 1),
        ),
        (
            "negative fee",
            method_insert(region, 2, "X", "-0.01", "NULL", 1, 1),
        ),
        (
            "negative minimum",
            method_insert(region, 2, "X", "1", "-0.01", 1, 1),
        ),
        (
            "transit min above max",
            method_insert(region, 2, "X", "1", "NULL", 2, 1),
        ),
        (
            "transit 61",
            method_insert(region, 2, "X", "1", "NULL", 1, 61),
        ),
        (
            "foreign cart",
            quote_row(Uuid::new_v4(), other_cart, "01310100", 32, "1", 60),
        ),
        (
            "short postal code",
            quote_row(Uuid::new_v4(), cart, "0131010", 32, "1", 60),
        ),
        (
            "short fingerprint",
            quote_row(Uuid::new_v4(), cart, "01310100", 31, "1", 60),
        ),
        (
            "expiry not after issue",
            quote_row(Uuid::new_v4(), cart, "01310100", 32, "1", 0),
        ),
        (
            "negative subtotal",
            quote_row(Uuid::new_v4(), cart, "01310100", 32, "-1", 60),
        ),
        (
            "option code 0",
            option_row(0, "15", false, 3, 4, "2027-01-01", "2027-01-02"),
        ),
        (
            "option code 11",
            option_row(11, "15", false, 3, 4, "2027-01-01", "2027-01-02"),
        ),
        (
            "repeated option code",
            option_row(1, "15", false, 3, 4, "2027-01-01", "2027-01-02"),
        ),
        (
            "paid free shipping",
            option_row(2, "15", true, 3, 4, "2027-01-01", "2027-01-02"),
        ),
        (
            "days inverted",
            option_row(2, "15", false, 4, 3, "2027-01-01", "2027-01-02"),
        ),
        (
            "dates inverted",
            option_row(2, "15", false, 3, 4, "2027-01-02", "2027-01-01"),
        ),
    ];
    let mut checks = Vec::new();
    for (name, statement) in statements {
        let rejected = constraint_rejects(&mut transaction, &statement).await?;
        checks.push((name.to_owned(), rejected));
    }
    // O mesmo nome de região vale em outra loja: já foi inserido nas duas acima.

    let counts = "SELECT (SELECT count(*) FROM shipping_regions WHERE tenant_id = $1) \
         + (SELECT count(*) FROM shipping_methods WHERE tenant_id = $1)";
    sqlx::query("SAVEPOINT settings_cascade")
        .execute(&mut *transaction)
        .await?;
    sqlx::query("DELETE FROM shipping_settings WHERE tenant_id = $1")
        .bind(tenant)
        .execute(&mut *transaction)
        .await?;
    let left: i64 = sqlx::query_scalar(counts)
        .bind(tenant)
        .fetch_one(&mut *transaction)
        .await?;
    checks.push(("settings cascade".to_owned(), left == 0));
    sqlx::query("ROLLBACK TO SAVEPOINT settings_cascade")
        .execute(&mut *transaction)
        .await?;

    let quotes = "SELECT (SELECT count(*) FROM shipping_quotes) \
         + (SELECT count(*) FROM shipping_quote_options)";
    sqlx::query("SAVEPOINT cart_cascade")
        .execute(&mut *transaction)
        .await?;
    sqlx::query("DELETE FROM sales_carts WHERE id = $1")
        .bind(cart)
        .execute(&mut *transaction)
        .await?;
    let left: i64 = sqlx::query_scalar(quotes)
        .fetch_one(&mut *transaction)
        .await?;
    checks.push(("cart cascade".to_owned(), left == 0));
    sqlx::query("ROLLBACK TO SAVEPOINT cart_cascade")
        .execute(&mut *transaction)
        .await?;

    checks.push((
        "audit action".to_owned(),
        sqlx::query(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ($1, $2, 'shipping.settings.updated', 'shipping_settings', $1)",
        )
        .bind(tenant)
        .bind(user)
        .execute(&mut *transaction)
        .await
        .is_ok(),
    ));
    if checks.last().is_some_and(|(_, passed)| *passed) {
        sqlx::query("DELETE FROM audit_events WHERE tenant_id = $1")
            .bind(tenant)
            .execute(&mut *transaction)
            .await?;
        sqlx::query("DELETE FROM tenants WHERE id = $1")
            .bind(tenant)
            .execute(&mut *transaction)
            .await?;
        let left: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM shipping_settings WHERE tenant_id = $1) \
             + (SELECT count(*) FROM shipping_quotes WHERE tenant_id = $1) \
             + (SELECT count(*) FROM shipping_quote_options WHERE tenant_id = $1)",
        )
        .bind(tenant)
        .fetch_one(&mut *transaction)
        .await?;
        checks.push(("tenant cascade".to_owned(), left == 0));
    }
    transaction.rollback().await?;
    Ok(checks)
}

// --- Parte 2, Ciclo 7: pedidos e reservas (ADR-034, migration 0043) ---

#[tokio::test]
async fn orders_and_reservations_are_constrained_and_tenant_scoped() {
    let checks = with_isolated_schema(verify_orders_and_reservations)
        .await
        .unwrap_or_else(|error| panic!("order constraints must be checkable: {error}"));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, passed)| !passed)
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(failed.is_empty(), "order checks failed: {failed:?}");
}

/// Colunas de um pedido de convidado válido, como literais SQL que cada caso sobrescreve.
fn order_columns(tenant: Uuid, id: Uuid, number: i64) -> Vec<(&'static str, String)> {
    let hash = |id: Uuid| format!("decode('{}{}', 'hex')", id.simple(), id.simple());
    vec![
        ("id", format!("'{id}'")),
        ("tenant_id", format!("'{tenant}'")),
        ("number", number.to_string()),
        ("status", "'awaiting_payment'".into()),
        ("payment_status", "'pending'".into()),
        ("customer_id", "NULL".into()),
        ("consumer_account_id", "NULL".into()),
        ("guest_cart_token_hash", hash(Uuid::new_v4())),
        ("guest_access_token_hash", hash(id)),
        ("idempotency_key", format!("'key-{}'", id.simple())),
        ("request_fingerprint", hash(id)),
        ("contact_name", "'Ana'".into()),
        ("contact_email", "'ana@example.test'".into()),
        ("contact_phone", "NULL".into()),
        ("ship_recipient_name", "'Ana'".into()),
        ("ship_street", "'Rua'".into()),
        ("ship_number", "'1'".into()),
        ("ship_complement", "NULL".into()),
        ("ship_district", "'Centro'".into()),
        ("ship_city", "'São Paulo'".into()),
        ("ship_state", "'SP'".into()),
        ("ship_postal_code", "'01310100'".into()),
        ("ship_country", "'BR'".into()),
        ("delivery_method_name", "'Padrão'".into()),
        ("delivery_fee", "10.00".into()),
        ("delivery_earliest_date", "DATE '2027-01-01'".into()),
        ("delivery_latest_date", "DATE '2027-01-02'".into()),
        ("delivery_estimate_only", "TRUE".into()),
        ("delivery_quote_id", format!("'{}'", Uuid::new_v4())),
        ("coupon_code", "NULL".into()),
        ("coupon_discount_type", "NULL".into()),
        ("coupon_discount_value", "NULL".into()),
        ("currency", "'BRL'".into()),
        ("subtotal", "20.00".into()),
        ("discount", "0.00".into()),
        ("total", "30.00".into()),
        ("created_at", "TIMESTAMPTZ '2026-01-01 00:00Z'".into()),
        ("expires_at", "TIMESTAMPTZ '2026-01-04 00:00Z'".into()),
        ("cancelled_at", "NULL".into()),
        ("cancel_reason", "NULL".into()),
    ]
}

fn insert_statement(table: &str, columns: &[(&'static str, String)]) -> String {
    let names: Vec<&str> = columns.iter().map(|(name, _)| *name).collect();
    let values: Vec<&str> = columns.iter().map(|(_, value)| value.as_str()).collect();
    format!(
        "INSERT INTO {table} ({}) VALUES ({})",
        names.join(", "),
        values.join(", ")
    )
}

fn with_columns(
    mut columns: Vec<(&'static str, String)>,
    changes: &[(&str, &str)],
) -> Vec<(&'static str, String)> {
    for (name, value) in changes {
        for column in &mut columns {
            if column.0 == *name {
                column.1 = (*value).to_owned();
            }
        }
    }
    columns
}

async fn verify_orders_and_reservations(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let mut checks: Vec<(String, bool)> = Vec::new();
    let [
        tenant,
        foreign,
        product,
        other_product,
        variant,
        other_variant,
        foreign_product,
        foreign_variant,
        customer,
        foreign_customer,
        account,
    ] = std::array::from_fn(|_| Uuid::new_v4());
    let setup = [
        format!(
            "INSERT INTO tenants (id, name, slug) VALUES ('{tenant}', 'A', 'a-{tenant}'), \
             ('{foreign}', 'B', 'b-{foreign}')"
        ),
        format!(
            "INSERT INTO catalog_products (id, tenant_id, name, slug) VALUES \
             ('{product}', '{tenant}', 'P', 'p-{product}'), \
             ('{other_product}', '{tenant}', 'Q', 'q-{other_product}'), \
             ('{foreign_product}', '{foreign}', 'R', 'r-{foreign_product}')"
        ),
        format!(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature, name) \
             VALUES ('{variant}', '{tenant}', '{product}', 's1', '1', 'P'), \
             ('{other_variant}', '{tenant}', '{other_product}', 's2', '2', 'P'), \
             ('{foreign_variant}', '{foreign}', '{foreign_product}', 's3', '3', 'P')"
        ),
        format!(
            "INSERT INTO customers (id, tenant_id, name) VALUES ('{customer}', '{tenant}', 'C'), \
             ('{foreign_customer}', '{foreign}', 'F')"
        ),
    ];
    for statement in setup {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    let required: bool = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT requires_height FROM catalog_products WHERE id = '{product}'"
    )))
    .fetch_one(&mut *transaction)
    .await?;
    checks.push(("requires_height defaults to true".into(), required));

    let mut rejected: Vec<(String, String)> = Vec::new();
    let order = Uuid::new_v4();
    let valid = order_columns(tenant, order, 1);
    let guest_hash = valid
        .iter()
        .find(|(name, _)| *name == "guest_access_token_hash")
        .map(|(_, value)| value.clone())
        .unwrap_or_default();
    sqlx::query(AssertSqlSafe(insert_statement("sales_orders", &valid)))
        .execute(&mut *transaction)
        .await?;
    let case = |changes: &[(&str, &str)]| {
        insert_statement(
            "sales_orders",
            &with_columns(order_columns(tenant, Uuid::new_v4(), 2), changes),
        )
    };
    let quoted_account = format!("'{account}'");
    let quoted_customer = format!("'{customer}'");
    let quoted_foreign_customer = format!("'{foreign_customer}'");
    let key = format!("'key-{}'", order.simple());
    let order_cases: Vec<(&str, Vec<(&str, &str)>)> = vec![
        ("number below one", vec![("number", "0")]),
        ("number repeated", vec![("number", "1")]),
        ("unknown status", vec![("status", "'paid'")]),
        ("unknown payment status", vec![("payment_status", "'paid'")]),
        (
            "awaiting with cancelled payment",
            vec![("payment_status", "'cancelled'")],
        ),
        (
            "cancelled with pending payment",
            vec![
                ("status", "'cancelled'"),
                ("cancelled_at", "now()"),
                ("cancel_reason", "'consumer_requested'"),
            ],
        ),
        (
            "cancelled_at while awaiting",
            vec![("cancelled_at", "now()"), ("cancel_reason", "'expired'")],
        ),
        (
            "cancelled without instant",
            vec![("status", "'cancelled'"), ("payment_status", "'cancelled'")],
        ),
        (
            "expired with consumer reason",
            vec![
                ("status", "'expired'"),
                ("payment_status", "'cancelled'"),
                ("cancelled_at", "now()"),
                ("cancel_reason", "'consumer_requested'"),
            ],
        ),
        (
            "cancelled with expired reason",
            vec![
                ("status", "'cancelled'"),
                ("payment_status", "'cancelled'"),
                ("cancelled_at", "now()"),
                ("cancel_reason", "'expired'"),
            ],
        ),
        (
            "customer without account",
            vec![("customer_id", &quoted_customer)],
        ),
        (
            "authenticated with guest hashes",
            vec![
                ("customer_id", &quoted_customer),
                ("consumer_account_id", &quoted_account),
            ],
        ),
        (
            "foreign customer",
            vec![
                ("customer_id", &quoted_foreign_customer),
                ("consumer_account_id", &quoted_account),
                ("guest_cart_token_hash", "NULL"),
                ("guest_access_token_hash", "NULL"),
            ],
        ),
        (
            "guest without cart hash",
            vec![("guest_cart_token_hash", "NULL")],
        ),
        (
            "guest without access hash",
            vec![("guest_access_token_hash", "NULL")],
        ),
        (
            "short cart hash",
            vec![("guest_cart_token_hash", "decode('ab', 'hex')")],
        ),
        (
            "short access hash",
            vec![("guest_access_token_hash", "decode('ab', 'hex')")],
        ),
        (
            "access hash repeated",
            vec![("guest_access_token_hash", &guest_hash)],
        ),
        ("malformed key", vec![("idempotency_key", "'a b'")]),
        ("key repeated", vec![("idempotency_key", &key)]),
        (
            "short fingerprint",
            vec![("request_fingerprint", "decode('ab', 'hex')")],
        ),
        ("email without at", vec![("contact_email", "'invalid'")]),
        ("lower case state", vec![("ship_state", "'sp'")]),
        ("short postal code", vec![("ship_postal_code", "'0131010'")]),
        ("foreign country", vec![("ship_country", "'AR'")]),
        ("foreign currency", vec![("currency", "'USD'")]),
        (
            "negative fee",
            vec![("delivery_fee", "-1"), ("total", "19.00")],
        ),
        (
            "inverted window",
            vec![("delivery_latest_date", "DATE '2026-12-01'")],
        ),
        (
            "discount above subtotal",
            vec![("discount", "21.00"), ("total", "9.00")],
        ),
        (
            "negative discount",
            vec![("discount", "-1.00"), ("total", "31.00")],
        ),
        ("wrong total", vec![("total", "29.99")]),
        (
            "expiry before creation",
            vec![("expires_at", "TIMESTAMPTZ '2025-01-01 00:00Z'")],
        ),
        ("coupon code alone", vec![("coupon_code", "'X'")]),
    ];
    for (name, changes) in &order_cases {
        rejected.push(((*name).to_owned(), case(changes)));
    }
    let other_tenant = insert_statement("sales_orders", &order_columns(foreign, Uuid::new_v4(), 1));
    checks.push((
        "the same number is accepted in another tenant".into(),
        !constraint_rejects(&mut transaction, &other_tenant).await?,
    ));

    let item = |changes: &[(&str, &str)]| {
        let columns = vec![
            ("tenant_id", format!("'{tenant}'")),
            ("order_id", format!("'{order}'")),
            ("position", "2".to_owned()),
            ("product_id", format!("'{other_product}'")),
            ("variant_id", format!("'{other_variant}'")),
            ("quantity", "2".to_owned()),
            ("product_name", "'P'".to_owned()),
            ("variant_name", "'V'".to_owned()),
            ("sku", "'s'".to_owned()),
            ("options", "'[]'::jsonb".to_owned()),
            ("unit_price", "10.00".to_owned()),
            ("line_subtotal", "20.00".to_owned()),
            ("line_discount", "1.00".to_owned()),
            ("line_total", "19.00".to_owned()),
            ("requires_height", "TRUE".to_owned()),
            ("height_cm", "170".to_owned()),
            ("unit_cost", "4.10".to_owned()),
        ];
        insert_statement("sales_order_items", &with_columns(columns, changes))
    };
    let quoted_product = format!("'{product}'");
    let quoted_variant = format!("'{variant}'");
    let quoted_foreign_product = format!("'{foreign_product}'");
    let quoted_foreign_variant = format!("'{foreign_variant}'");
    sqlx::query(AssertSqlSafe(item(&[
        ("position", "1"),
        ("product_id", &quoted_product),
        ("variant_id", &quoted_variant),
    ])))
    .execute(&mut *transaction)
    .await?;
    // Migration 0047: a variante repete com outra altura, nunca com a mesma nem sem altura.
    let same_variant = |position: &'static str, changes: &[(&'static str, &'static str)]| {
        let mut all = vec![
            ("position", position),
            ("product_id", quoted_product.as_str()),
            ("variant_id", quoted_variant.as_str()),
        ];
        all.extend_from_slice(changes);
        item(&all)
    };
    let without_height = [("requires_height", "FALSE"), ("height_cm", "NULL")];
    for statement in [
        same_variant("48", &[("height_cm", "171")]),
        same_variant("49", &without_height),
        same_variant("47", &[("height_cm", "172"), ("unit_cost", "NULL")]),
    ] {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    rejected.push((
        "variant without height repeated".into(),
        same_variant("2", &without_height),
    ));
    let item_cases: Vec<(&str, Vec<(&str, &str)>)> = vec![
        ("position zero", vec![("position", "0")]),
        ("position above fifty", vec![("position", "51")]),
        ("position repeated", vec![("position", "1")]),
        (
            "quantity zero",
            vec![
                ("quantity", "0"),
                ("line_subtotal", "0"),
                ("line_discount", "0"),
                ("line_total", "0"),
            ],
        ),
        (
            "quantity above 99",
            vec![
                ("quantity", "100"),
                ("line_subtotal", "1000"),
                ("line_total", "999"),
            ],
        ),
        (
            "variant of another product",
            vec![("variant_id", &quoted_variant)],
        ),
        (
            "variant of another tenant",
            vec![
                ("product_id", &quoted_foreign_product),
                ("variant_id", &quoted_foreign_variant),
            ],
        ),
        ("only the product is null", vec![("product_id", "NULL")]),
        (
            "variant and height repeated",
            vec![
                ("product_id", &quoted_product),
                ("variant_id", &quoted_variant),
            ],
        ),
        (
            "wrong line subtotal",
            vec![("line_subtotal", "21.00"), ("line_total", "20.00")],
        ),
        (
            "line discount above subtotal",
            vec![("line_discount", "21.00"), ("line_total", "-1.00")],
        ),
        ("wrong line total", vec![("line_total", "18.00")]),
        ("height below 50", vec![("height_cm", "49")]),
        ("height above 250", vec![("height_cm", "251")]),
        // Migration 0052: peça sem custo é nula, nunca zero.
        ("zero cost", vec![("unit_cost", "0.00")]),
        ("negative cost", vec![("unit_cost", "-0.01")]),
        ("fraction of a cent", vec![("unit_cost", "0.001")]),
        ("required height missing", vec![("height_cm", "NULL")]),
        ("height not required", vec![("requires_height", "FALSE")]),
    ];
    for (name, changes) in &item_cases {
        rejected.push(((*name).to_owned(), item(changes)));
    }

    let reservation = |changes: &[(&str, &str)]| {
        let columns = vec![
            ("id", format!("'{}'", Uuid::new_v4())),
            ("tenant_id", format!("'{tenant}'")),
            ("variant_id", format!("'{variant}'")),
            ("reference_type", "'sales_order'".to_owned()),
            ("reference_id", format!("'{order}'")),
            ("quantity", "2".to_owned()),
            ("created_at", "TIMESTAMPTZ '2026-01-01 00:00Z'".to_owned()),
            ("expires_at", "TIMESTAMPTZ '2026-01-04 00:00Z'".to_owned()),
            ("released_at", "NULL".to_owned()),
            ("release_reason", "NULL".to_owned()),
        ];
        insert_statement(
            "inventory_stock_reservations",
            &with_columns(columns, changes),
        )
    };
    sqlx::query(AssertSqlSafe(reservation(&[])))
        .execute(&mut *transaction)
        .await?;
    let other_reference = format!("'{}'", Uuid::new_v4());
    let reservation_cases: Vec<(&str, Vec<(&str, &str)>)> = vec![
        ("reservation repeated", vec![]),
        (
            "reserved zero",
            vec![("reference_id", &other_reference), ("quantity", "0")],
        ),
        (
            "reserved above 99",
            vec![("reference_id", &other_reference), ("quantity", "100")],
        ),
        (
            "unknown reference",
            vec![
                ("reference_id", &other_reference),
                ("reference_type", "'cart'"),
            ],
        ),
        (
            "release without reason",
            vec![("reference_id", &other_reference), ("released_at", "now()")],
        ),
        (
            "reason without release",
            vec![
                ("reference_id", &other_reference),
                ("release_reason", "'cancelled'"),
            ],
        ),
        (
            "reservation expiry before creation",
            vec![
                ("reference_id", &other_reference),
                ("expires_at", "TIMESTAMPTZ '2025-01-01 00:00Z'"),
            ],
        ),
        (
            "foreign variant reserved",
            vec![
                ("reference_id", &other_reference),
                ("variant_id", &quoted_foreign_variant),
            ],
        ),
    ];
    for (name, changes) in &reservation_cases {
        rejected.push(((*name).to_owned(), reservation(changes)));
    }

    let cart = |id: Uuid, hash: &str, extra: &str, values: &str| {
        format!(
            "INSERT INTO sales_carts (id, tenant_id, token_hash, consumer_account_id, expires_at{extra}) \
             VALUES ('{id}', '{tenant}', decode(repeat('{hash}', 32), 'hex'), '{account}', \
             now() + interval '1 day'{values})"
        )
    };
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO consumer_accounts (id, tenant_id, customer_id, email, password_hash) \
         VALUES ('{account}', '{tenant}', '{customer}', 'a@example.test', 'h')"
    )))
    .execute(&mut *transaction)
    .await?;
    let consumed = Uuid::new_v4();
    sqlx::query(AssertSqlSafe(cart(
        consumed,
        "aa",
        ", checked_out_at, checked_out_order_id",
        &format!(", now(), '{order}'"),
    )))
    .execute(&mut *transaction)
    .await?;
    let active = cart(Uuid::new_v4(), "bb", "", "");
    checks.push((
        "a consumed cart does not block a new one".into(),
        sqlx::query(AssertSqlSafe(active))
            .execute(&mut *transaction)
            .await
            .is_ok(),
    ));
    rejected.push((
        "two active carts".into(),
        cart(Uuid::new_v4(), "cc", "", ""),
    ));
    rejected.push((
        "checkout instant without order".into(),
        format!("UPDATE sales_carts SET checked_out_order_id = NULL WHERE id = '{consumed}'"),
    ));
    rejected.push((
        "consumed cart merged".into(),
        format!(
            "UPDATE sales_carts SET merged_into_cart_id = (SELECT id FROM sales_carts \
             WHERE id <> '{consumed}' LIMIT 1), merged_at = now(), consumer_account_id = NULL \
             WHERE id = '{consumed}'"
        ),
    ));
    for height in [49, 251] {
        rejected.push((
            format!("profile height {height}"),
            format!("UPDATE customers SET height_cm = {height} WHERE id = '{customer}'"),
        ));
    }
    rejected.push((
        "requires_height null".into(),
        format!("UPDATE catalog_products SET requires_height = NULL WHERE id = '{product}'"),
    ));
    rejected.push((
        "counter below one".into(),
        format!("INSERT INTO sales_order_counters (tenant_id, last_number) VALUES ('{tenant}', 0)"),
    ));
    // Um cliente sem conta nem uso de cupom, preso só pelo pedido.
    let customer_with_order = Uuid::new_v4();
    let linked_account = format!("'{}'", Uuid::new_v4());
    let linked_customer = format!("'{customer_with_order}'");
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO customers (id, tenant_id, name) VALUES ('{customer_with_order}', '{tenant}', 'C')"
    )))
    .execute(&mut *transaction)
    .await?;
    sqlx::query(AssertSqlSafe(insert_statement(
        "sales_orders",
        &with_columns(
            order_columns(tenant, Uuid::new_v4(), 7),
            &[
                ("customer_id", &linked_customer),
                ("consumer_account_id", &linked_account),
                ("guest_cart_token_hash", "NULL"),
                ("guest_access_token_hash", "NULL"),
            ],
        ),
    )))
    .execute(&mut *transaction)
    .await?;
    rejected.push((
        "customer with an order is not deleted".into(),
        format!("DELETE FROM customers WHERE id = '{customer_with_order}'"),
    ));
    for (name, statement) in rejected {
        let refused = constraint_rejects(&mut transaction, &statement).await?;
        checks.push((name, refused));
    }

    let released: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.columns \
         WHERE table_schema = current_schema() \
         AND table_name = 'promotions_coupon_redemptions' AND column_name = 'released_at' \
         AND is_nullable = 'YES')",
    )
    .fetch_one(&mut *transaction)
    .await?;
    checks.push(("redemptions can be released".into(), released));

    // Apagar a variante anula só as referências do item.
    sqlx::query(AssertSqlSafe(format!(
        "DELETE FROM catalog_variants WHERE id = '{variant}'"
    )))
    .execute(&mut *transaction)
    .await?;
    let preserved: bool = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT product_id IS NULL AND variant_id IS NULL AND sku = 's' \
         FROM sales_order_items WHERE order_id = '{order}' AND position = 1"
    )))
    .fetch_one(&mut *transaction)
    .await?;
    checks.push(("deleting the variant keeps the snapshot".into(), preserved));

    sqlx::query(AssertSqlSafe(format!(
        "DELETE FROM sales_orders WHERE id = '{order}'"
    )))
    .execute(&mut *transaction)
    .await?;
    let items: i64 = sqlx::query_scalar("SELECT count(*) FROM sales_order_items")
        .fetch_one(&mut *transaction)
        .await?;
    checks.push(("deleting the order deletes its items".into(), items == 0));

    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO sales_order_counters (tenant_id, last_number) VALUES ('{foreign}', 1)"
    )))
    .execute(&mut *transaction)
    .await?;
    sqlx::query(AssertSqlSafe(format!(
        "DELETE FROM tenants WHERE id = '{foreign}'"
    )))
    .execute(&mut *transaction)
    .await?;
    let remaining: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT (SELECT count(*) FROM sales_orders WHERE tenant_id = '{foreign}') \
         + (SELECT count(*) FROM sales_order_counters WHERE tenant_id = '{foreign}')"
    )))
    .fetch_one(&mut *transaction)
    .await?;
    checks.push(("tenant removal cascades to orders".into(), remaining == 0));
    transaction.rollback().await?;
    Ok(checks)
}

// --- Parte 2, Ciclo 8: operação de pedidos, expedição e avisos (migration 0044) ---

#[tokio::test]
async fn order_operations_and_shipments_are_constrained_and_tenant_scoped() {
    let checks = with_isolated_schema(verify_order_operations)
        .await
        .unwrap_or_else(|error| panic!("order operation constraints must be checkable: {error}"));
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, passed)| !passed)
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(
        failed.is_empty(),
        "order operation checks failed: {failed:?}"
    );
}

#[tokio::test]
async fn orders_created_before_the_operations_migration_stay_unfulfilled() {
    let preserved = with_empty_isolated_schema(|database| async move {
        apply_migration_scripts(&database, 1..=43).await?;
        let tenant = Uuid::new_v4();
        sqlx::query(AssertSqlSafe(format!(
            "INSERT INTO tenants (id, name, slug) VALUES ('{tenant}', 'A', 'a-{tenant}')"
        )))
        .execute(&database)
        .await?;
        let order = Uuid::new_v4();
        sqlx::query(AssertSqlSafe(insert_statement(
            "sales_orders",
            &order_columns(tenant, order, 1),
        )))
        .execute(&database)
        .await?;
        apply_migration_scripts(&database, 44..=44).await?;
        let preserved: bool = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT status = 'awaiting_payment' AND payment_status = 'pending' \
             AND fulfillment_status = 'unfulfilled' AND confirmed_at IS NULL \
             AND cancel_note IS NULL FROM sales_orders WHERE id = '{order}'"
        )))
        .fetch_one(&database)
        .await?;
        Ok(preserved)
    })
    .await
    .unwrap_or_else(|error| panic!("previous orders must survive: {error}"));
    assert!(preserved);
}

async fn verify_order_operations(database: PgPool) -> TestResult<Vec<(String, bool)>> {
    let mut transaction = database.begin().await?;
    let mut checks: Vec<(String, bool)> = Vec::new();
    let [
        tenant,
        foreign,
        product,
        variant,
        actor,
        shipment,
        foreign_shipment,
    ] = std::array::from_fn(|_| Uuid::new_v4());
    let setup = [
        format!(
            "INSERT INTO tenants (id, name, slug) VALUES ('{tenant}', 'A', 'a-{tenant}'), \
             ('{foreign}', 'B', 'b-{foreign}')"
        ),
        format!(
            "INSERT INTO users (id, email, password_hash) VALUES ('{actor}', '{actor}@t.test', 'h')"
        ),
        format!(
            "INSERT INTO catalog_products (id, tenant_id, name, slug) VALUES \
             ('{product}', '{tenant}', 'P', 'p-{product}')"
        ),
        format!(
            "INSERT INTO catalog_variants (id, tenant_id, product_id, sku, option_signature, name) \
             VALUES ('{variant}', '{tenant}', '{product}', 's1', '1', 'P')"
        ),
    ];
    for statement in setup {
        sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await?;
    }
    let location: Uuid = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT id FROM inventory_locations WHERE tenant_id = '{tenant}'"
    )))
    .fetch_one(&mut *transaction)
    .await?;

    let mut accepted: Vec<(String, String)> = Vec::new();
    let mut rejected: Vec<(String, String)> = Vec::new();

    // Pedidos.
    let mut number = 0;
    let mut order = |changes: &[(&str, &str)]| {
        number += 1;
        let mut columns = order_columns(tenant, Uuid::new_v4(), number);
        columns.extend([
            ("confirmed_at", "NULL".to_owned()),
            ("cancel_note", "NULL".to_owned()),
            ("fulfillment_status", "'unfulfilled'".to_owned()),
        ]);
        insert_statement("sales_orders", &with_columns(columns, changes))
    };
    let confirmed: [(&str, &str); 2] = [("status", "'confirmed'"), ("confirmed_at", "now()")];
    let cancelled: [(&str, &str); 4] = [
        ("status", "'cancelled'"),
        ("payment_status", "'cancelled'"),
        ("cancelled_at", "now()"),
        ("cancel_reason", "'out_of_stock'"),
    ];
    fn and<'a>(
        base: &[(&'a str, &'a str)],
        more: &[(&'a str, &'a str)],
    ) -> Vec<(&'a str, &'a str)> {
        base.iter().chain(more).copied().collect()
    }
    let long = format!("'{}'", "a".repeat(501));
    accepted.push(("confirmed order".into(), order(&confirmed)));
    for status in ["shipped", "delivered", "returned"] {
        let quoted = format!("'{status}'");
        accepted.push((
            format!("confirmed and {status}"),
            order(&and(&confirmed, &[("fulfillment_status", &quoted)])),
        ));
    }
    accepted.push(("store cancellation".into(), order(&cancelled)));
    accepted.push((
        "cancelled after confirmation".into(),
        order(&and(&cancelled, &[("confirmed_at", "now()")])),
    ));
    for reason in [
        "customer_request",
        "payment_not_received",
        "suspected_fraud",
    ] {
        let quoted = format!("'{reason}'");
        accepted.push((
            format!("reason {reason}"),
            order(&and(&cancelled, &[("cancel_reason", &quoted)])),
        ));
    }
    accepted.push((
        "other with note".into(),
        order(&and(
            &cancelled,
            &[("cancel_reason", "'other'"), ("cancel_note", "'motivo'")],
        )),
    ));
    for (name, changes) in [
        ("confirmed without instant", vec![("status", "'confirmed'")]),
        (
            "confirmed with cancelled payment",
            and(&confirmed, &[("payment_status", "'cancelled'")]),
        ),
        (
            "confirmed with cancellation instant",
            and(
                &confirmed,
                &[("cancelled_at", "now()"), ("cancel_reason", "'other'")],
            ),
        ),
        (
            "awaiting with confirmation",
            vec![("confirmed_at", "now()")],
        ),
        (
            "expired with confirmation",
            and(
                &cancelled,
                &[
                    ("status", "'expired'"),
                    ("cancel_reason", "'expired'"),
                    ("confirmed_at", "now()"),
                ],
            ),
        ),
        (
            "unknown fulfillment",
            and(&confirmed, &[("fulfillment_status", "'lost'")]),
        ),
        (
            "awaiting and shipped",
            vec![("fulfillment_status", "'shipped'")],
        ),
        (
            "cancelled and shipped",
            and(&cancelled, &[("fulfillment_status", "'shipped'")]),
        ),
        ("note while awaiting", vec![("cancel_note", "'x'")]),
        (
            "note with consumer reason",
            and(
                &cancelled,
                &[
                    ("cancel_reason", "'consumer_requested'"),
                    ("cancel_note", "'x'"),
                ],
            ),
        ),
        (
            "other without note",
            and(&cancelled, &[("cancel_reason", "'other'")]),
        ),
        ("blank note", and(&cancelled, &[("cancel_note", "'  '")])),
        ("long note", and(&cancelled, &[("cancel_note", &long)])),
    ] {
        rejected.push((name.to_owned(), order(&changes)));
    }

    // Expedições.
    let shipment_row = |id: Uuid, owner: Uuid, order_id: Uuid, changes: &[(&str, &str)]| {
        let columns = vec![
            ("id", format!("'{id}'")),
            ("tenant_id", format!("'{owner}'")),
            ("order_id", format!("'{order_id}'")),
            ("status", "'shipped'".to_owned()),
            ("carrier", "'Correios'".to_owned()),
            ("tracking_code", "'AA1BR'".to_owned()),
            ("shipped_at", "now()".to_owned()),
            ("created_at", "now()".to_owned()),
        ];
        insert_statement("shipping_shipments", &with_columns(columns, changes))
    };
    let shipped_order = Uuid::new_v4();
    accepted.push((
        "shipment".into(),
        shipment_row(shipment, tenant, shipped_order, &[]),
    ));
    accepted.push((
        "shipment of another store".into(),
        shipment_row(foreign_shipment, foreign, shipped_order, &[]),
    ));
    let long_code = format!("'{}'", "a".repeat(101));
    for (name, order_id, changes) in [
        ("second shipment of the order", shipped_order, vec![]),
        (
            "unknown shipment status",
            Uuid::new_v4(),
            vec![("status", "'lost'")],
        ),
        ("blank carrier", Uuid::new_v4(), vec![("carrier", "' '")]),
        (
            "long tracking code",
            Uuid::new_v4(),
            vec![("tracking_code", long_code.as_str())],
        ),
    ] {
        rejected.push((
            name.to_owned(),
            shipment_row(Uuid::new_v4(), tenant, order_id, &changes),
        ));
    }

    // Eventos.
    let event = |position: i32, kind: &str, changes: &[(&str, &str)]| {
        let columns = vec![
            ("tenant_id", format!("'{tenant}'")),
            ("shipment_id", format!("'{shipment}'")),
            ("position", position.to_string()),
            ("kind", format!("'{kind}'")),
            ("occurred_at", "now()".to_owned()),
            ("recorded_at", "now()".to_owned()),
            ("description", "NULL".to_owned()),
            ("carrier", "NULL".to_owned()),
            ("tracking_code", "NULL".to_owned()),
            ("actor_user_id", format!("'{actor}'")),
            ("idempotency_key", format!("'key-{position}-{kind}'")),
        ];
        insert_statement("shipping_tracking_events", &with_columns(columns, changes))
    };
    accepted.push((
        "first event".into(),
        event(1, "shipped", &[("carrier", "'Correios'")]),
    ));
    accepted.push(("in transit".into(), event(2, "in_transit", &[])));
    accepted.push((
        "correction".into(),
        event(3, "info_corrected", &[("tracking_code", "'BB2BR'")]),
    ));
    let long_description = format!("'{}'", "a".repeat(501));
    for (name, statement) in [
        ("shipped out of first position", event(4, "shipped", &[])),
        ("position repeated", event(2, "delivered", &[])),
        ("position above 200", event(201, "in_transit", &[])),
        ("unknown kind", event(4, "lost", &[])),
        (
            "carrier on transit",
            event(4, "in_transit", &[("carrier", "'X'")]),
        ),
        ("empty correction", event(4, "info_corrected", &[])),
        (
            "blank description",
            event(4, "in_transit", &[("description", "' '")]),
        ),
        (
            "long description",
            event(4, "in_transit", &[("description", &long_description)]),
        ),
        (
            "invalid key",
            event(4, "in_transit", &[("idempotency_key", "'a b'")]),
        ),
        (
            "key repeated in the store",
            event(4, "in_transit", &[("idempotency_key", "'key-1-shipped'")]),
        ),
        (
            "shipment of another store",
            event(
                4,
                "in_transit",
                &[("shipment_id", &format!("'{foreign_shipment}'"))],
            ),
        ),
        (
            "unknown actor",
            event(
                4,
                "in_transit",
                &[("actor_user_id", &format!("'{}'", Uuid::new_v4()))],
            ),
        ),
        (
            "events are not rewritten",
            format!(
                "UPDATE shipping_tracking_events SET description = 'x' \
                 WHERE shipment_id = '{shipment}'"
            ),
        ),
    ] {
        rejected.push((name.to_owned(), statement));
    }

    // Inventory.
    let reservation = |reason: &str| {
        format!(
            "INSERT INTO inventory_stock_reservations (id, tenant_id, variant_id, \
             reference_type, reference_id, quantity, created_at, expires_at, released_at, \
             release_reason) VALUES ('{}', '{tenant}', '{variant}', 'sales_order', '{}', 1, \
             now(), NULL, {})",
            Uuid::new_v4(),
            Uuid::new_v4(),
            if reason.is_empty() {
                "NULL, NULL".to_owned()
            } else {
                format!("now(), '{reason}'")
            }
        )
    };
    accepted.push(("reservation without deadline".into(), reservation("")));
    accepted.push(("fulfilled reservation".into(), reservation("fulfilled")));
    rejected.push(("unknown release reason".into(), reservation("lost")));
    let movement = |changes: &[(&str, &str)]| {
        let columns = vec![
            ("tenant_id", format!("'{tenant}'")),
            ("location_id", format!("'{location}'")),
            ("variant_id", format!("'{variant}'")),
            ("movement_type", "'outbound'".to_owned()),
            ("quantity_delta", "-1".to_owned()),
            ("reason_key", "'sale'".to_owned()),
            ("balance_after", "0".to_owned()),
            ("actor_user_id", format!("'{actor}'")),
            ("idempotency_key", format!("'{}'", Uuid::new_v4())),
            ("reference_type", "'sales_order'".to_owned()),
            ("reference_id", format!("'{shipped_order}'")),
        ];
        insert_statement("inventory_stock_movements", &with_columns(columns, changes))
    };
    accepted.push(("sale movement".into(), movement(&[])));
    let other = format!("'{}'", Uuid::new_v4());
    for (name, changes) in [
        ("sale repeated for the order", vec![]),
        (
            "inbound sale",
            vec![
                ("reference_id", other.as_str()),
                ("movement_type", "'inbound'"),
                ("quantity_delta", "1"),
            ],
        ),
        (
            "sale without reference",
            vec![("reference_type", "NULL"), ("reference_id", "NULL")],
        ),
        ("only the reference type", vec![("reference_id", "NULL")]),
        (
            "unknown reference type",
            vec![
                ("reference_id", other.as_str()),
                ("reference_type", "'cart'"),
            ],
        ),
        (
            "reference on another reason",
            vec![("reference_id", other.as_str()), ("reason_key", "'loss'")],
        ),
    ] {
        rejected.push((name.to_owned(), movement(&changes)));
    }

    // Avisos e auditoria.
    for (event_type, resource) in [
        ("sales.order_placed", "order"),
        ("sales.order_cancelled", "order"),
    ] {
        accepted.push((
            event_type.to_owned(),
            format!(
                "INSERT INTO admin_notification_events (tenant_id, event_key, event_type, \
                 resource_type, resource_id, title, body) VALUES ('{tenant}', '{event_type}', \
                 '{event_type}', '{resource}', '{shipped_order}', 't', 'b')"
            ),
        ));
    }
    let audit = |action: &str| {
        format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant}', '{actor}', '{action}', 'order', '{shipped_order}')"
        )
    };
    for action in [
        "sales.order.confirmed",
        "sales.order.cancelled",
        "sales.order.shipped",
        "sales.order.tracking_added",
    ] {
        accepted.push((action.to_owned(), audit(action)));
    }
    accepted.push((
        "previous audit action".into(),
        format!(
            "INSERT INTO audit_events (tenant_id, actor_user_id, action, entity_type, entity_id) \
             VALUES ('{tenant}', '{actor}', 'shipping.settings.updated', 'shipping_settings', \
             '{tenant}')"
        ),
    ));
    rejected.push(("unknown order action".into(), audit("sales.order.paid")));

    for (name, statement) in accepted {
        let result = sqlx::query(AssertSqlSafe(statement))
            .execute(&mut *transaction)
            .await;
        if let Err(error) = result {
            return Err(format!("{name} must be accepted: {error}").into());
        }
        checks.push((name, true));
    }
    for (name, statement) in rejected {
        let refused = constraint_rejects(&mut transaction, &statement).await?;
        checks.push((name, refused));
    }

    sqlx::query(AssertSqlSafe(format!(
        "DELETE FROM tenants WHERE id = '{tenant}'"
    )))
    .execute(&mut *transaction)
    .await?;
    let left: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT (SELECT count(*) FROM shipping_shipments WHERE tenant_id = '{tenant}') \
         + (SELECT count(*) FROM shipping_tracking_events WHERE tenant_id = '{tenant}')"
    )))
    .fetch_one(&mut *transaction)
    .await?;
    checks.push(("tenant removal cascades to shipments".into(), left == 0));
    transaction.rollback().await?;
    Ok(checks)
}

// --- Parte 2, Ciclo 9: índices de proteção da loja (migration 0045) ---

/// Índices da 0045: tabela, colunas na ordem e se o índice é parcial.
const HARDENING_INDEXES: [(&str, &str, &str, bool); 6] = [
    (
        "sales_orders_open_buyer_idx",
        "sales_orders",
        "tenant_id, lower(contact_email)",
        true,
    ),
    (
        "sales_orders_open_account_idx",
        "sales_orders",
        "tenant_id, consumer_account_id",
        true,
    ),
    (
        "sales_carts_expiry_idx",
        "sales_carts",
        "tenant_id, expires_at",
        false,
    ),
    (
        "shipping_quotes_expiry_idx",
        "shipping_quotes",
        "tenant_id, expires_at",
        false,
    ),
    (
        "consumer_sessions_expiry_idx",
        "consumer_sessions",
        "tenant_id, expires_at",
        false,
    ),
    (
        "consumer_password_reset_tokens_expiry_idx",
        "consumer_password_reset_tokens",
        "tenant_id, expires_at",
        false,
    ),
];

#[tokio::test]
async fn an_empty_database_reaches_the_hardening_indexes_and_reruns_without_change() {
    with_isolated_schema(|database| async move {
        let history = "SELECT version, installed_on::text FROM _sqlx_migrations \
                       WHERE success ORDER BY version";
        let first: Vec<(i64, String)> = sqlx::query_as(history).fetch_all(&database).await?;
        if first.last().map(|(version, _)| *version) != Some(52) || first.len() != 52 {
            return Err(format!("expected 52 migrations, got {}", first.len()).into());
        }
        for (name, table, columns, partial) in HARDENING_INDEXES {
            let definition: Option<String> = sqlx::query_scalar(
                "SELECT indexdef FROM pg_indexes \
                 WHERE schemaname = current_schema() AND tablename = $1 AND indexname = $2",
            )
            .bind(table)
            .bind(name)
            .fetch_optional(&database)
            .await?;
            let definition = definition.ok_or_else(|| format!("missing index {name}"))?;
            if !definition.contains(&format!("USING btree ({columns})"))
                || definition.contains(" WHERE ") != partial
                || (partial && !definition.contains("'awaiting_payment'"))
            {
                return Err(format!("unexpected index: {definition}").into());
            }
        }
        run_migrations(&database).await?;
        let second: Vec<(i64, String)> = sqlx::query_as(history).fetch_all(&database).await?;
        if first != second {
            return Err("a second run changed the history".into());
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|error| panic!("hardening migrations must be checkable: {error}"));
}

#[tokio::test]
async fn data_written_before_part_two_survives_the_storefront_migrations() {
    with_empty_isolated_schema(|database| async move {
        apply_migration_scripts(&database, 1..=36).await?;
        let (tenant, user) = (Uuid::new_v4(), Uuid::new_v4());
        let (product, variant) = (Uuid::new_v4(), Uuid::new_v4());
        let (customer, coupon) = (Uuid::new_v4(), Uuid::new_v4());
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Anterior', $2)")
            .bind(tenant)
            .bind(format!("anterior-{tenant}"))
            .execute(&database)
            .await?;
        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'x')")
            .bind(user)
            .bind(format!("{user}@example.test"))
            .execute(&database)
            .await?;
        sqlx::query(
            "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
             VALUES ($1, $2, TRUE, 'owner')",
        )
        .bind(user)
        .bind(tenant)
        .execute(&database)
        .await?;
        sqlx::query(
            "INSERT INTO catalog_products (id, tenant_id, name, slug, status, price) \
             VALUES ($1, $2, 'Camiseta', 'camiseta', 'active', 10)",
        )
        .bind(product)
        .bind(tenant)
        .execute(&database)
        .await?;
        sqlx::query(
            "INSERT INTO catalog_variants \
             (id, tenant_id, product_id, sku, option_signature, name) \
             VALUES ($1, $2, $3, 'SKU', '', 'P')",
        )
        .bind(variant)
        .bind(tenant)
        .bind(product)
        .execute(&database)
        .await?;
        sqlx::query(
            "INSERT INTO inventory_stock_balances (tenant_id, location_id, variant_id, quantity) \
             SELECT tenant_id, id, $2, 7 FROM inventory_locations WHERE tenant_id = $1",
        )
        .bind(tenant)
        .bind(variant)
        .execute(&database)
        .await?;
        sqlx::query("INSERT INTO customers (id, tenant_id, name) VALUES ($1, $2, 'Cliente')")
            .bind(customer)
            .bind(tenant)
            .execute(&database)
            .await?;
        sqlx::query(
            "INSERT INTO promotions_coupons (id, tenant_id, code, discount_type, \
             discount_value, status, usage_limit, created_by_user_id) \
             VALUES ($1, $2, 'ANTIGO', 'fixed_brl', 1, 'active', 3, $3)",
        )
        .bind(coupon)
        .bind(tenant)
        .bind(user)
        .execute(&database)
        .await?;

        let snapshot = "SELECT concat_ws('|', p.name, p.price::text, v.sku, v.name, \
                        b.quantity::text, c.name, k.code, k.usage_limit::text) \
                        FROM catalog_products p \
                        JOIN catalog_variants v ON v.product_id = p.id \
                        JOIN inventory_stock_balances b ON b.variant_id = v.id \
                        JOIN customers c ON c.tenant_id = p.tenant_id \
                        JOIN promotions_coupons k ON k.tenant_id = p.tenant_id \
                        WHERE p.tenant_id = $1";
        let before: Vec<String> = sqlx::query_scalar(snapshot)
            .bind(tenant)
            .fetch_all(&database)
            .await?;
        apply_migration_scripts(&database, 37..=52).await?;
        let after: Vec<String> = sqlx::query_scalar(snapshot)
            .bind(tenant)
            .fetch_all(&database)
            .await?;
        if before.len() != 1 || before != after {
            return Err(format!("data changed: {before:?} -> {after:?}").into());
        }
        let indexes: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_indexes \
             WHERE schemaname = current_schema() AND indexname = ANY($1)",
        )
        .bind(HARDENING_INDEXES.map(|index| index.0.to_owned()).to_vec())
        .fetch_one(&database)
        .await?;
        if indexes != 6 {
            return Err(format!("expected the six indexes, got {indexes}").into());
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|error| panic!("previous data must survive: {error}"));
}

/// ADR-039: medidas do produto, SuperFrete da loja e cotação sem região.
#[tokio::test]
async fn superfrete_constraints_keep_packages_connections_and_quotes_whole() {
    with_isolated_schema(async |database| {
        let [tenant, user, product, cart] = [(); 4].map(|()| Uuid::new_v4());
        for setup in [
            format!("INSERT INTO tenants (id, name, slug) VALUES ('{tenant}', 'Loja', 'loja')"),
            format!(
                "INSERT INTO users (id, email, password_hash) VALUES ('{user}', 'a@b.test', 'x')"
            ),
            format!(
                "INSERT INTO catalog_products (id, tenant_id, name, slug, status) \
                 VALUES ('{product}', '{tenant}', 'Camisa', 'camisa', 'draft')"
            ),
            format!(
                "INSERT INTO shipping_settings \
                 (tenant_id, version, preparation_days, updated_at, updated_by_user_id) \
                 VALUES ('{tenant}', 1, 0, now(), '{user}')"
            ),
            format!(
                "INSERT INTO sales_carts (id, tenant_id, token_hash, expires_at) VALUES \
                 ('{cart}', '{tenant}', decode(repeat('ab', 32), 'hex'), now() + interval '1 day')"
            ),
        ] {
            sqlx::query(AssertSqlSafe(setup)).execute(&database).await?;
        }
        let package = |values: &str| {
            format!(
                "UPDATE catalog_products SET (package_weight_grams, package_height_cm, \
                 package_width_cm, package_length_cm) = ({values})"
            )
        };
        let connection = |nonce: u8, ciphertext: u8| {
            format!(
                "INSERT INTO shipping_carrier_connections (tenant_id, id, token_nonce, \
                 token_ciphertext, connected_at, connected_by_user_id) VALUES ('{tenant}', \
                 gen_random_uuid(), decode(repeat('ab', {nonce}), 'hex'), \
                 decode(repeat('ab', {ciphertext}), 'hex'), now(), '{user}')"
            )
        };
        let authorization = |bytes: u8| {
            format!(
                "INSERT INTO shipping_carrier_authorizations \
                 (tenant_id, user_id, state_hash, expires_at) VALUES ('{tenant}', '{user}', \
                 decode(repeat('ab', {bytes}), 'hex'), now())"
            )
        };
        let quote = |region: &str| {
            format!(
                "INSERT INTO shipping_quotes (id, tenant_id, cart_id, postal_code, region_name, \
                 region_postal_code_start, region_postal_code_end, preparation_days, \
                 rules_version, timezone, utc_offset_minutes, subtotal_after_discount, \
                 cart_fingerprint, issued_at, expires_at) VALUES (gen_random_uuid(), '{tenant}', \
                 '{cart}', '01310100', {region}, 0, 1, 'America/Sao_Paulo', -180, 10, \
                 decode(repeat('ab', 32), 'hex'), now(), now() + interval '30 minutes')"
            )
        };
        let settings = |values: &str| format!("UPDATE shipping_settings SET {values}");
        for (accepted, statement) in [
            (true, package("300, 4, 25, 30")),
            (true, package("30000, 200, 200, 200")),
            (true, package("NULL, NULL, NULL, NULL")),
            (false, package("300, 4, 25, NULL")),
            (false, package("NULL, 4, 25, 30")),
            (false, package("0, 4, 25, 30")),
            (false, package("30001, 4, 25, 30")),
            (false, package("300, 201, 25, 30")),
            (false, package("300, 4, 0, 30")),
            (false, settings("carrier_enabled = TRUE")),
            (false, settings("carrier_origin_postal_code = '5000012a'")),
            (
                false,
                settings("carrier_free_shipping_min_subtotal = -0.01"),
            ),
            (
                true,
                settings("carrier_enabled = TRUE, carrier_origin_postal_code = '50000123'"),
            ),
            (false, connection(11, 40)),
            (false, connection(12, 16)),
            (true, connection(12, 40)),
            (false, connection(12, 40)),
            (false, authorization(31)),
            (true, authorization(32)),
            (false, authorization(32)),
            (true, quote("NULL, NULL, NULL")),
            (true, quote("'Capital', '01000000', '05999999'")),
            (false, quote("NULL, '01000000', '05999999'")),
            (false, quote("'Capital', NULL, NULL")),
        ] {
            let result = sqlx::query(AssertSqlSafe(statement.clone()))
                .execute(&database)
                .await;
            if result.is_ok() != accepted {
                return Err(format!("accepted should be {accepted}: {statement}").into());
            }
        }
        // Encerrar a loja leva a credencial junto.
        sqlx::query("DELETE FROM tenants WHERE id = $1")
            .bind(tenant)
            .execute(&database)
            .await?;
        let left: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM shipping_carrier_connections) \
             + (SELECT count(*) FROM shipping_carrier_authorizations)",
        )
        .fetch_one(&database)
        .await?;
        if left != 0 {
            return Err(format!("{left} credentials outlived the store").into());
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|error| panic!("superfrete constraints must hold: {error}"));
}

/// ADR-040: um tom por par opção + valor do produto, sempre `#rrggbb` minúsculo.
#[tokio::test]
async fn option_colors_are_unique_per_product_value_and_tenant_scoped() {
    with_isolated_schema(async |database| {
        let [tenant, other, product] = [(); 3].map(|()| Uuid::new_v4());
        for setup in [
            format!(
                "INSERT INTO tenants (id, name, slug) VALUES \
                 ('{tenant}', 'Loja', 'loja'), ('{other}', 'Outra', 'outra')"
            ),
            format!(
                "INSERT INTO catalog_products (id, tenant_id, name, slug, status) \
                 VALUES ('{product}', '{tenant}', 'Camisa', 'camisa', 'draft')"
            ),
        ] {
            sqlx::query(AssertSqlSafe(setup)).execute(&database).await?;
        }
        let color = |owner: Uuid, name: &str, value: &str, color: &str| {
            format!(
                "INSERT INTO catalog_option_colors \
                 (tenant_id, product_id, option_name_key, option_value_key, color) \
                 VALUES ('{owner}', '{product}', '{name}', '{value}', '{color}')"
            )
        };
        for (accepted, statement) in [
            (true, color(tenant, "cor", "azul", "#1f3a5f")),
            (true, color(tenant, "cor", "verde", "#1f3a5f")),
            (false, color(tenant, "cor", "azul", "#000000")),
            (false, color(tenant, "Cor", "preto", "#000000")),
            (false, color(tenant, "cor", "Preto", "#000000")),
            (false, color(tenant, "", "preto", "#000000")),
            (false, color(tenant, "cor", "preto", "#FFFFFF")),
            (false, color(tenant, "cor", "preto", "#000")),
            (false, color(tenant, "cor", "preto", "preto")),
            (false, color(other, "cor", "preto", "#000000")),
        ] {
            let result = sqlx::query(AssertSqlSafe(statement.clone()))
                .execute(&database)
                .await;
            if result.is_ok() != accepted {
                return Err(format!("accepted should be {accepted}: {statement}").into());
            }
        }
        sqlx::query("DELETE FROM catalog_products WHERE id = $1")
            .bind(product)
            .execute(&database)
            .await?;
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_option_colors")
            .fetch_one(&database)
            .await?;
        if left != 0 {
            return Err("colors must leave with the product".into());
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|error| panic!("option color constraints failed: {error}"));
}

/// ADR-041: as páginas que a loja já mostrava no menu continuam nele; as demais, fora.
#[tokio::test]
async fn pages_already_in_the_store_menu_stay_there_after_the_migration() {
    with_empty_isolated_schema(|database| async move {
        apply_migration_scripts(&database, 1..=50).await?;
        let tenant = Uuid::new_v4();
        sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, 'Loja', $2)")
            .bind(tenant)
            .bind(format!("loja-{tenant}"))
            .execute(&database)
            .await?;
        for slug in ["sobre", "contato", "politicas", "sobre-nos", "trocas"] {
            let page = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO content_pages (id, tenant_id, slug, status) \
                 VALUES ($1, $2, $3, 'draft')",
            )
            .bind(page)
            .bind(tenant)
            .bind(slug)
            .execute(&database)
            .await?;
            sqlx::query(
                "INSERT INTO content_page_versions (page_id, tenant_id, version_kind, title, body) \
                 VALUES ($1, $2, 'draft', 't', 'b'), ($1, $2, 'published', 't', 'b')",
            )
            .bind(page)
            .bind(tenant)
            .execute(&database)
            .await?;
        }
        apply_migration_scripts(&database, 51..=51).await?;
        let in_menu: Vec<String> = sqlx::query_scalar(
            "SELECT p.slug || ':' || v.version_kind FROM content_pages p \
             JOIN content_page_versions v ON v.page_id = p.id \
             WHERE v.show_in_menu ORDER BY 1",
        )
        .fetch_all(&database)
        .await?;
        let expected = [
            "contato:draft",
            "contato:published",
            "politicas:draft",
            "politicas:published",
            "sobre:draft",
            "sobre:published",
        ];
        if in_menu != expected {
            return Err(format!("unexpected menu pages: {in_menu:?}").into());
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|error| panic!("menu pages must survive: {error}"));
}
