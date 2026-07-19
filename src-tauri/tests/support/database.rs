use std::path::PathBuf;

use sqlx::SqlitePool;
use tempfile::TempDir;

pub struct TestDatabase {
    pub pool: SqlitePool,
    pub database_path: PathBuf,
    _temporary_directory: TempDir,
}

pub async fn open_test_database() -> Result<TestDatabase, Box<dyn std::error::Error>> {
    let temporary_directory = tempfile::tempdir()?;
    let database_path = temporary_directory.path().join("test.sqlite3");
    let pool = swack_lib::database::open_test_database(&database_path).await?;

    Ok(TestDatabase {
        pool,
        database_path,
        _temporary_directory: temporary_directory,
    })
}
