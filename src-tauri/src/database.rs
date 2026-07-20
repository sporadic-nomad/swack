//! SQLite connection configuration and embedded migration execution.

use std::{
    borrow::Cow,
    fmt::Display,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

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
const GENERAL_CODEX_WORKING_DIRECTORY_NAME: &str = "general-codex";
/// Stable app-data subdirectory for generated workspace channel contexts.
pub const GENERATED_CHANNEL_WORKING_DIRECTORY_ROOT_NAME: &str = "channel-contexts";
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const OPTIONAL_DIRECT_MESSAGE_WORKING_DIRECTORY_MIGRATION_VERSION: i64 = 6;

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
    /// Canonical app-owned cwd for Codex turns without a selected project.
    pub general_codex_working_directory: PathBuf,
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
    if !optional_direct_message_working_directory_migration_is_applied(pool).await? {
        transactional_migrations_before_optional_direct_message_working_directory()
            .run(pool)
            .await
            .map_err(|error| {
                database_initialization_error("running transactional database migrations", error)
            })?;
        apply_optional_direct_message_working_directory_migration(pool).await?;
    }

    MIGRATOR.run(pool).await.map_err(|error| {
        database_initialization_error("validating embedded database migrations", error)
    })
}

async fn open_database_at(database_path: &Path) -> AppResult<InitializedDatabase> {
    let general_codex_working_directory = prepare_general_codex_working_directory(database_path)?;
    let pool = open_database_pool(database_path).await?;

    run_migrations(&pool).await?;
    let startup_recovery = repositories::recover_interrupted_jobs_on_startup(&pool)
        .await
        .map_err(|error| database_initialization_error("recovering interrupted jobs", error))?;

    Ok(InitializedDatabase {
        pool,
        startup_recovery,
        general_codex_working_directory,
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

/// Opens a connection pool with the production SQLite pragma configuration.
///
/// Migrations are intentionally separate so tests can build a populated V5
/// database before exercising an upgrade.
async fn open_database_pool(database_path: &Path) -> AppResult<SqlitePool> {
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

    Ok(pool)
}

/// Builds the normal SQLx migrator without migration 0006.
///
/// SQLx 0.8.6's SQLite driver always starts a transaction for a migration,
/// ignoring a migration's `no_tx` flag. Migration 0006 must temporarily turn
/// foreign keys off while it rebuilds their parent table, so it runs through a
/// dedicated single-connection path below instead.
fn transactional_migrations_before_optional_direct_message_working_directory() -> Migrator {
    Migrator {
        migrations: Cow::Owned(
            MIGRATOR
                .iter()
                .filter(|migration| {
                    migration.version < OPTIONAL_DIRECT_MESSAGE_WORKING_DIRECTORY_MIGRATION_VERSION
                })
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    }
}

/// Returns whether the V6 migration has a successful SQLx migration record.
async fn optional_direct_message_working_directory_migration_is_applied(
    pool: &SqlitePool,
) -> AppResult<bool> {
    let migrations_table_exists: Option<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_optional(pool)
    .await
    .map_err(|error| database_initialization_error("checking database migration state", error))?;
    if migrations_table_exists.is_none() {
        return Ok(false);
    }

    let applied_version: Option<i64> = sqlx::query_scalar(
        "SELECT version FROM _sqlx_migrations WHERE version = ? AND success = TRUE",
    )
    .bind(OPTIONAL_DIRECT_MESSAGE_WORKING_DIRECTORY_MIGRATION_VERSION)
    .fetch_optional(pool)
    .await
    .map_err(|error| database_initialization_error("checking database migration state", error))?;

    Ok(applied_version.is_some())
}

/// Applies V6 outside a transaction, then records the normal SQLx checksum.
///
/// The migration's `PRAGMA foreign_keys = OFF` is connection-local and SQLite
/// ignores it when a transaction is open. Running this script directly on one
/// pool connection lets the table rebuild preserve populated child tables.
async fn apply_optional_direct_message_working_directory_migration(
    pool: &SqlitePool,
) -> AppResult<()> {
    let migration = MIGRATOR
        .iter()
        .find(|migration| {
            migration.version == OPTIONAL_DIRECT_MESSAGE_WORKING_DIRECTORY_MIGRATION_VERSION
        })
        .ok_or_else(|| {
            database_initialization_error(
                "locating optional direct-message working-directory migration",
                "embedded migration 0006 is missing",
            )
        })?;
    let mut connection = pool.acquire().await.map_err(|error| {
        database_initialization_error("acquiring database migration connection", error)
    })?;
    let started_at = Instant::now();

    if let Err(error) = sqlx::query(&migration.sql).execute(&mut *connection).await {
        // Do not return a connection with foreign-key enforcement disabled if
        // the non-transactional rebuild itself fails.
        let _ = sqlx::query("ROLLBACK").execute(&mut *connection).await;
        let _ = sqlx::query("PRAGMA foreign_keys = ON")
            .execute(&mut *connection)
            .await;
        return Err(database_initialization_error(
            "rebuilding channels for optional direct-message working directories",
            error,
        ));
    }

    let elapsed = started_at.elapsed();
    #[allow(clippy::cast_possible_truncation)]
    let execution_time = elapsed.as_nanos() as i64;
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
         VALUES (?, ?, TRUE, ?, ?)",
    )
    .bind(migration.version)
    .bind(&*migration.description)
    .bind(&*migration.checksum)
    .bind(execution_time)
    .execute(&mut *connection)
    .await
    .map_err(|error| {
        database_initialization_error(
            "recording optional direct-message working-directory migration",
            error,
        )
    })?;

    Ok(())
}

fn database_initialization_error(stage: &'static str, error: impl Display) -> AppError {
    tracing::error!(stage, error = %error, "Local database initialization failed");
    AppError::database_initialization()
}

#[cfg(test)]
mod tests {
    use sqlx::{query, query_scalar};

    use super::*;

    const CHANNEL_ID: &str = "00000000-0000-4000-8000-000000000001";
    const AGENT_USER_ID: &str = "00000000-0000-4000-8000-000000000002";
    const AGENT_SESSION_ID: &str = "00000000-0000-4000-8000-000000000003";
    const CHANNEL_EVENT_ID: &str = "00000000-0000-4000-8000-000000000004";
    const TIMESTAMP: &str = "2026-07-20T00:00:00+00:00";

    #[tokio::test]
    async fn optional_direct_message_context_migrates_a_populated_v5_database() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let pool = open_database_pool(&temporary_directory.path().join("v5.sqlite3"))
            .await
            .expect("test pool should open");
        transactional_migrations_before_optional_direct_message_working_directory()
            .run(&pool)
            .await
            .expect("V5 migrations should apply");

        insert_populated_v5_direct_message(&pool).await;

        run_migrations(&pool)
            .await
            .expect("a populated V5 database should upgrade to V6");

        let working_directory: Option<String> =
            query_scalar("SELECT working_directory FROM channels WHERE id = ?")
                .bind(CHANNEL_ID)
                .fetch_one(&pool)
                .await
                .expect("channel should remain readable after rebuild");
        assert_eq!(working_directory.as_deref(), Some("/projects/swack"));

        for table in [
            "channel_agent_members",
            "agent_sessions",
            "channel_events",
            "direct_messages",
        ] {
            let count: i64 = query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(&pool)
                .await
                .expect("child records should remain readable after rebuild");
            assert_eq!(count, 1, "the {table} row should survive the rebuild");
        }

        let foreign_key_violations: Vec<String> =
            query_scalar("SELECT \"table\" FROM pragma_foreign_key_check")
                .fetch_all(&pool)
                .await
                .expect("foreign-key check should run");
        assert!(foreign_key_violations.is_empty());

        let foreign_keys_enabled: i64 = query_scalar("PRAGMA foreign_keys")
            .fetch_one(&pool)
            .await
            .expect("foreign-key setting should remain readable");
        assert_eq!(foreign_keys_enabled, 1);

        run_migrations(&pool)
            .await
            .expect("the recorded V6 migration should remain idempotent");
    }

    async fn insert_populated_v5_direct_message(pool: &SqlitePool) {
        query(
            "INSERT INTO channels (id, name, working_directory, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(CHANNEL_ID)
        .bind("Direct message")
        .bind("/projects/swack")
        .bind(TIMESTAMP)
        .bind(TIMESTAMP)
        .execute(pool)
        .await
        .expect("V5 channel should insert");
        query(
            "INSERT INTO agent_users (id, display_name, provider, model, instructions, created_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(AGENT_USER_ID)
        .bind("Review agent")
        .bind("codex")
        .bind("gpt-5.6-terra")
        .bind("Review requested work.")
        .bind(TIMESTAMP)
        .execute(pool)
        .await
        .expect("V5 agent should insert");
        query(
            "INSERT INTO channel_agent_members (channel_id, agent_user_id, joined_at) \
             VALUES (?, ?, ?)",
        )
        .bind(CHANNEL_ID)
        .bind(AGENT_USER_ID)
        .bind(TIMESTAMP)
        .execute(pool)
        .await
        .expect("V5 membership should insert");
        query(
            "INSERT INTO agent_sessions ( \
                 id, channel_id, agent_user_id, provider_session_id, status, \
                 last_delivered_seq, last_completed_turn_seq, created_at, updated_at \
             ) VALUES (?, ?, ?, NULL, 'idle', 0, NULL, ?, ?)",
        )
        .bind(AGENT_SESSION_ID)
        .bind(CHANNEL_ID)
        .bind(AGENT_USER_ID)
        .bind(TIMESTAMP)
        .bind(TIMESTAMP)
        .execute(pool)
        .await
        .expect("V5 session should insert");
        query(
            "INSERT INTO channel_events ( \
                 id, channel_id, seq, author_type, author_agent_user_id, body_json, created_at \
             ) VALUES (?, ?, 1, 'local_user', NULL, ?, ?)",
        )
        .bind(CHANNEL_EVENT_ID)
        .bind(CHANNEL_ID)
        .bind("{\"type\":\"message\",\"text\":\"hello\",\"target_agent_user_ids\":[]}")
        .bind(TIMESTAMP)
        .execute(pool)
        .await
        .expect("V5 event should insert");
        query("INSERT INTO direct_messages (channel_id, agent_user_id) VALUES (?, ?)")
            .bind(CHANNEL_ID)
            .bind(AGENT_USER_ID)
            .execute(pool)
            .await
            .expect("V5 direct-message mapping should insert");
    }
}
