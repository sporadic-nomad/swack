//! SQLite connection configuration and embedded migration execution.

use std::{fmt::Display, path::Path, time::Duration};

use sqlx::{
    migrate::Migrator,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
    SqlitePool,
};
use tauri::{AppHandle, Manager};

use crate::{
    domain::{AppError, AppResult},
    repositories,
};

const DATABASE_FILE_NAME: &str = "swack.sqlite3";
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_secs(5);

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// The durable database made available after migrations and startup recovery.
///
/// Startup recovery runs before the pool is managed by Tauri, so its committed
/// records travel with the initialized pool. The application can then publish
/// their best-effort frontend notifications only after all managed state is
/// ready, while a failed recovery prevents initialization altogether.
pub struct InitializedDatabase {
    pub pool: SqlitePool,
    pub startup_recovery: Vec<repositories::StartupRecoveryRecord>,
}

/// Opens Swack's durable database in Tauri's application-data directory.
///
/// The production database path is deliberately fixed here rather than accepted
/// from a command or other UI-facing input.
pub async fn open_app_database(app: &AppHandle) -> AppResult<InitializedDatabase> {
    let app_data_directory = app
        .path()
        .app_data_dir()
        .map_err(|error| database_initialization_error("resolving app-data directory", error))?;

    std::fs::create_dir_all(&app_data_directory)
        .map_err(|error| database_initialization_error("creating app-data directory", error))?;

    open_database_at(&app_data_directory.join(DATABASE_FILE_NAME)).await
}

/// Opens a database at a test-controlled temporary path using production migrations.
///
/// This exists for Rust test support only. Production startup must use
/// [`open_app_database`] so it cannot read a UI-provided database path.
pub async fn open_test_database(database_path: &Path) -> AppResult<SqlitePool> {
    Ok(open_database_at(database_path).await?.pool)
}

/// Opens a test database and retains the committed startup-recovery records.
///
/// This mirrors production initialization for tests that must verify the
/// notifications published after the database transaction has committed.
#[cfg(test)]
pub async fn open_test_database_with_startup_recovery(
    database_path: &Path,
) -> AppResult<InitializedDatabase> {
    open_database_at(database_path).await
}

/// Runs the migrations embedded in this binary against an already configured pool.
pub async fn run_migrations(pool: &SqlitePool) -> AppResult<()> {
    MIGRATOR
        .run(pool)
        .await
        .map_err(|error| database_initialization_error("running database migrations", error))
}

async fn open_database_at(database_path: &Path) -> AppResult<InitializedDatabase> {
    let options = SqliteConnectOptions::new()
        .filename(database_path)
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(SQLITE_BUSY_TIMEOUT);

    let pool = SqlitePoolOptions::new()
        .after_connect(|connection, _metadata| {
            Box::pin(async move {
                sqlx::query("PRAGMA foreign_keys = ON")
                    .execute(&mut *connection)
                    .await?;
                sqlx::query("PRAGMA journal_mode = WAL")
                    .execute(&mut *connection)
                    .await?;
                sqlx::query("PRAGMA busy_timeout = 5000")
                    .execute(&mut *connection)
                    .await?;
                Ok(())
            })
        })
        .connect_with(options)
        .await
        .map_err(|error| database_initialization_error("opening local database", error))?;

    run_migrations(&pool).await?;
    let startup_recovery = repositories::recover_interrupted_jobs_on_startup(&pool)
        .await
        .map_err(|error| database_initialization_error("recovering interrupted jobs", error))?;

    Ok(InitializedDatabase {
        pool,
        startup_recovery,
    })
}

fn database_initialization_error(stage: &'static str, error: impl Display) -> AppError {
    tracing::error!(stage, error = %error, "Local database initialization failed");
    AppError::database_initialization()
}
