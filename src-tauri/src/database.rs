//! SQLite connection configuration and first-run schema bootstrap.

use std::{
    fmt::Display,
    fs::OpenOptions,
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
    SqlitePool,
};
use tauri::{AppHandle, Manager};
use tokio::time::{sleep, Instant};

use crate::{
    domain::{AppError, AppResult},
    repositories,
};

/// Normal application database filename. Removing it is a deliberate manual
/// reset performed outside Swack before the next launch.
const DATABASE_FILE_NAME: &str = "swack.sqlite3";
const GENERAL_CODEX_WORKING_DIRECTORY_NAME: &str = "general-codex";
/// Stable app-data subdirectory for generated workspace channel contexts.
pub const GENERATED_CHANNEL_WORKING_DIRECTORY_ROOT_NAME: &str = "channel-contexts";
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// Bounded wait for another process that has just reserved a missing database
/// path to commit the complete first-run schema.
const FIRST_RUN_SCHEMA_WAIT_TIMEOUT: Duration = Duration::from_secs(5);
const FIRST_RUN_SCHEMA_POLL_INTERVAL: Duration = Duration::from_millis(25);
const ASYNCHRONOUS_AGENT_CHAT_SCHEMA: &str = include_str!("../schema/asynchronous-agent-chat.sql");

/// The durable database made available after first-run bootstrap and recovery.
///
/// Startup recovery runs before the pool is managed by Tauri, so its committed
/// records travel with the initialized pool. The application can then publish
/// their best-effort frontend notifications only after all managed state is
/// ready, while a failed recovery prevents initialization altogether.
pub struct InitializedDatabase {
    pub pool: SqlitePool,
    pub startup_recovery: Vec<repositories::StartupRecoveryRecord>,
    /// Canonical app-owned cwd for Codex turns without a selected project.
    pub general_codex_working_directory: PathBuf,
}

/// Opens Swack's durable database in Tauri's application-data directory.
///
/// The production database path is deliberately fixed here rather than accepted
/// from a command or other UI-facing input. If the database file is absent,
/// this function creates the current schema. Any existing file is assumed to
/// already contain that schema. A concurrent launch may briefly wait for the
/// first creator to commit that schema; startup never changes, renames, or
/// deletes a database.
pub async fn open_app_database(app: &AppHandle) -> AppResult<InitializedDatabase> {
    let app_data_directory = app
        .path()
        .app_data_dir()
        .map_err(|error| database_initialization_error("resolving app-data directory", error))?;

    std::fs::create_dir_all(&app_data_directory)
        .map_err(|error| database_initialization_error("creating app-data directory", error))?;

    open_app_database_in_directory(&app_data_directory).await
}

/// Opens the fixed application database beneath a test-controlled app-data directory.
///
/// Production reaches this helper only through [`open_app_database`]. Keeping
/// it private ensures the UI cannot choose a database path.
async fn open_app_database_in_directory(
    app_data_directory: &Path,
) -> AppResult<InitializedDatabase> {
    open_database_at(&app_data_directory.join(DATABASE_FILE_NAME)).await
}

/// Resolves the durable app-owned root for generated workspace directories.
///
/// The command layer calls this only for a channel whose user omitted a working
/// directory. Directory creation stays in the channel service, after request
/// validation and immediately before the generated child directory is needed.
pub fn generated_channel_working_directory_root(app: &AppHandle) -> AppResult<PathBuf> {
    app.path()
        .app_data_dir()
        .map(|app_data_directory| {
            app_data_directory.join(GENERATED_CHANNEL_WORKING_DIRECTORY_ROOT_NAME)
        })
        .map_err(|_| AppError::internal())
}

/// Opens a database at a test-controlled temporary path using first-run bootstrap.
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

/// Reserves a missing database path so only its creator bootstraps the schema.
///
/// `create_new` is atomic. A concurrent process that creates the file first
/// is treated as opening an existing current database instead of receiving a
/// second schema script. This helper intentionally performs no cleanup: a
/// database reset is always a manual operation outside application startup.
fn reserve_database_path(database_path: &Path) -> AppResult<DatabasePathState> {
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(database_path)
    {
        Ok(_) => Ok(DatabasePathState::Created),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            Ok(DatabasePathState::Existing)
        }
        Err(error) => Err(database_initialization_error(
            "reserving the local database path",
            error,
        )),
    }
}

/// Whether this startup created the database file and must install its schema.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DatabasePathState {
    Created,
    Existing,
}

async fn open_database_at(database_path: &Path) -> AppResult<InitializedDatabase> {
    let general_codex_working_directory = prepare_general_codex_working_directory(database_path)?;
    let database_path_state = reserve_database_path(database_path)?;
    let pool = open_database_pool(database_path).await?;

    if database_path_state == DatabasePathState::Created {
        bootstrap_new_database(&pool).await?;
    } else {
        wait_for_first_run_schema(&pool).await?;
    }

    let startup_recovery = repositories::recover_interrupted_jobs_on_startup(&pool)
        .await
        .map_err(|error| database_initialization_error("recovering interrupted jobs", error))?;

    Ok(InitializedDatabase {
        pool,
        startup_recovery,
        general_codex_working_directory,
    })
}

/// Waits for the only concurrent first-run state: a just-created empty file.
///
/// The process that wins [`reserve_database_path`] executes the source schema
/// in one transaction. A second process therefore observes either the full
/// schema or an empty database, never a partial schema. It polls only for the
/// required table's presence and does not apply, compare, or record a schema
/// revision. If the creator fails, the bounded wait returns an initialization
/// error; the operator must manually remove the unusable database before
/// retrying.
async fn wait_for_first_run_schema(pool: &SqlitePool) -> AppResult<()> {
    let deadline = Instant::now() + FIRST_RUN_SCHEMA_WAIT_TIMEOUT;

    loop {
        let schema_ready = sqlx::query_scalar::<_, i64>(
            "SELECT EXISTS(\
                 SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'agent_jobs'\
             )",
        )
        .fetch_one(pool)
        .await
        .map_err(|error| {
            database_initialization_error("checking first-run database schema", error)
        })?;

        if schema_ready == 1 {
            return Ok(());
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(database_initialization_error(
                "waiting for concurrent first-run database bootstrap",
                "the schema was not committed before the startup timeout",
            ));
        }

        sleep(FIRST_RUN_SCHEMA_POLL_INTERVAL.min(remaining)).await;
    }
}

/// Installs the complete current schema in the newly reserved database file.
///
/// The source schema is executed in one transaction, so a successful first
/// run exposes every table, trigger, and index together. It is never run for
/// an existing database file.
async fn bootstrap_new_database(pool: &SqlitePool) -> AppResult<()> {
    let mut transaction = pool.begin().await.map_err(|error| {
        database_initialization_error("starting first-run database bootstrap", error)
    })?;
    sqlx::raw_sql(ASYNCHRONOUS_AGENT_CHAT_SCHEMA)
        .execute(&mut *transaction)
        .await
        .map_err(|error| {
            database_initialization_error("creating the first-run database schema", error)
        })?;
    transaction.commit().await.map_err(|error| {
        database_initialization_error("committing the first-run database schema", error)
    })
}

/// Creates the app-owned neutral cwd used by direct messages without a project.
fn prepare_general_codex_working_directory(database_path: &Path) -> AppResult<PathBuf> {
    let app_data_directory = database_path.parent().ok_or_else(|| {
        database_initialization_error(
            "resolving general Codex working directory",
            "the database path has no parent directory",
        )
    })?;
    let directory = app_data_directory.join(GENERAL_CODEX_WORKING_DIRECTORY_NAME);
    std::fs::create_dir_all(&directory).map_err(|error| {
        database_initialization_error("creating general Codex working directory", error)
    })?;
    let canonical_directory = std::fs::canonicalize(&directory).map_err(|error| {
        database_initialization_error("canonicalizing general Codex working directory", error)
    })?;
    if !canonical_directory.is_dir() {
        return Err(database_initialization_error(
            "validating general Codex working directory",
            "the general Codex working directory is not a directory",
        ));
    }

    Ok(canonical_directory)
}

/// Opens a pool with the SQLite configuration used by every database caller.
async fn open_database_pool(database_path: &Path) -> AppResult<SqlitePool> {
    let options = SqliteConnectOptions::new()
        .filename(database_path)
        .create_if_missing(false)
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

    Ok(pool)
}

fn database_initialization_error(stage: &'static str, error: impl Display) -> AppError {
    tracing::error!(stage, error = %error, "Local database initialization failed");
    AppError::database_initialization()
}

#[cfg(test)]
mod tests {
    use sqlx::{query, query_scalar};

    use super::*;

    #[tokio::test]
    async fn first_open_bootstraps_the_current_schema() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let app_data_directory = temporary_directory.path();
        let database_path = app_data_directory.join(DATABASE_FILE_NAME);

        let initialized = open_app_database_in_directory(app_data_directory)
            .await
            .expect("a missing database should bootstrap the current schema");
        assert!(initialized.startup_recovery.is_empty());
        assert!(
            database_path.is_file(),
            "first startup should create the database file"
        );
        assert_eq!(
            query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'agent_jobs'",
            )
            .fetch_one(&initialized.pool)
            .await
            .expect("the current schema should be queryable"),
            1,
            "the first-run schema should include the delivery table"
        );
        initialized.pool.close().await;
    }

    #[tokio::test]
    async fn reopening_an_existing_database_never_replays_the_schema() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let app_data_directory = temporary_directory.path();

        let first_initialized = open_app_database_in_directory(app_data_directory)
            .await
            .expect("the first database startup should succeed");
        query("CREATE TABLE application_sentinel (value TEXT NOT NULL)")
            .execute(&first_initialized.pool)
            .await
            .expect("a current database should accept test data");
        query("INSERT INTO application_sentinel (value) VALUES ('preserve me')")
            .execute(&first_initialized.pool)
            .await
            .expect("test data should insert");
        first_initialized.pool.close().await;

        let second_initialized = open_app_database_in_directory(app_data_directory)
            .await
            .expect("an existing current database should reopen without bootstrap");
        assert!(second_initialized.startup_recovery.is_empty());
        assert_eq!(
            query_scalar::<_, String>("SELECT value FROM application_sentinel")
                .fetch_one(&second_initialized.pool)
                .await
                .expect("startup must retain existing database data"),
            "preserve me"
        );
        second_initialized.pool.close().await;
    }

    #[tokio::test]
    async fn concurrent_first_run_waits_for_the_reserved_database_schema() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let app_data_directory = temporary_directory.path();
        let database_path = app_data_directory.join(DATABASE_FILE_NAME);

        assert_eq!(
            reserve_database_path(&database_path).expect("database path should reserve"),
            DatabasePathState::Created,
            "the test should emulate the small gap between reservation and bootstrap"
        );

        let (waiting_startup, ()) =
            tokio::join!(open_app_database_in_directory(app_data_directory), async {
                sleep(FIRST_RUN_SCHEMA_POLL_INTERVAL * 2).await;
                let creator_pool = open_database_pool(&database_path)
                    .await
                    .expect("the first creator should open its reserved database");
                bootstrap_new_database(&creator_pool)
                    .await
                    .expect("the first creator should install the current schema");
                creator_pool.close().await;
            });

        let initialized =
            waiting_startup.expect("a concurrent startup should wait for the first-run schema");
        assert!(initialized.startup_recovery.is_empty());
        assert_eq!(
            query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'agent_jobs'",
            )
            .fetch_one(&initialized.pool)
            .await
            .expect("the concurrent startup should receive the complete schema"),
            1
        );
        initialized.pool.close().await;
    }

    #[tokio::test]
    async fn startup_recovery_queries_the_bootstrapped_delivery_schema() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let pool = open_test_database(&temporary_directory.path().join("test.sqlite3"))
            .await
            .expect("the test database should bootstrap");

        assert!(
            repositories::list_jobs_requiring_startup_recovery(&pool)
                .await
                .expect("recovery should query the current delivery schema")
                .is_empty(),
            "a fresh database has no active delivery to recover"
        );
        pool.close().await;
    }
}
