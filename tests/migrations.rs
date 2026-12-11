use fdc_backend::bootstrap::{connect_database, run_migrations};
use std::env;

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
    database.close().await;
}
