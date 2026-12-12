use fdc_backend::bootstrap::{connect_database, run_migrations};
use fdc_backend::identity::{
    infrastructure::PgIdentityRepository, recovery::PasswordRecoveryRepository,
};
use std::{
    env,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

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
