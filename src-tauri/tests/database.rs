mod support {
    pub mod database;
}

use sqlx::{query_scalar, SqliteConnection, SqlitePool};

use support::database::open_test_database;

#[tokio::test]
async fn fresh_temporary_database_runs_embedded_migrations_idempotently() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");

    assert_eq!(
        applied_migration_versions(&test_database.pool).await,
        vec![1],
        "a fresh database should receive the embedded bootstrap migration"
    );

    swack_lib::database::run_migrations(&test_database.pool)
        .await
        .expect("running embedded migrations a second time should succeed");
    assert_eq!(
        applied_migration_versions(&test_database.pool).await,
        vec![1],
        "rerunning migrations should not record the bootstrap migration twice"
    );

    test_database.pool.close().await;
    let reopened_pool = swack_lib::database::open_test_database(&test_database.database_path)
        .await
        .expect("opening an already migrated temporary database should succeed");
    assert_eq!(
        applied_migration_versions(&reopened_pool).await,
        vec![1],
        "reopening a migrated database should not reapply migrations"
    );
    reopened_pool.close().await;
}

#[tokio::test]
async fn each_pool_connection_has_required_sqlite_pragmas() {
    let test_database = open_test_database()
        .await
        .expect("temporary database should open");

    let mut first_connection = test_database
        .pool
        .acquire()
        .await
        .expect("first pool connection should open");
    let mut second_connection = test_database
        .pool
        .acquire()
        .await
        .expect("second pool connection should open");

    assert_connection_pragmas(&mut first_connection)
        .await
        .expect("first pool connection should have required pragmas");
    assert_connection_pragmas(&mut second_connection)
        .await
        .expect("second pool connection should have required pragmas");
}

async fn assert_connection_pragmas(connection: &mut SqliteConnection) -> Result<(), sqlx::Error> {
    let foreign_keys: i64 = query_scalar("PRAGMA foreign_keys")
        .fetch_one(&mut *connection)
        .await?;
    let journal_mode: String = query_scalar("PRAGMA journal_mode")
        .fetch_one(&mut *connection)
        .await?;
    let busy_timeout: i64 = query_scalar("PRAGMA busy_timeout")
        .fetch_one(&mut *connection)
        .await?;

    assert_eq!(foreign_keys, 1);
    assert_eq!(journal_mode, "wal");
    assert_eq!(busy_timeout, 5_000);

    Ok(())
}

async fn applied_migration_versions(pool: &SqlitePool) -> Vec<i64> {
    query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
        .fetch_all(pool)
        .await
        .expect("applied migration versions should be readable")
}
