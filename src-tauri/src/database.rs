//! SQLite connection configuration and embedded migration execution.

use std::{
    fmt::Display,
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use sqlx::{
    migrate::Migrator,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
    Connection, SqliteConnection, SqlitePool,
};
use tauri::{AppHandle, Manager};

use crate::{
    domain::{AppError, AppResult},
    repositories,
};

/// Versioned database file for the incompatible asynchronous-chat schema.
const DATABASE_FILE_NAME: &str = "swack-asynchronous-chat-v2.sqlite3";
/// Exact V1 database filename removed during the one-way asynchronous-chat reset.
const LEGACY_DATABASE_FILE_NAME: &str = "swack.sqlite3";
/// Private, deterministic sibling namespace for an interrupted legacy reset.
const LEGACY_DATABASE_STAGING_DIRECTORY_NAME: &str = ".swack-v1-reset-staging";
const GENERAL_CODEX_WORKING_DIRECTORY_NAME: &str = "general-codex";
/// Stable app-data subdirectory for generated workspace channel contexts.
pub const GENERATED_CHANNEL_WORKING_DIRECTORY_ROOT_NAME: &str = "channel-contexts";
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// The reset does not wait indefinitely for a V1 process to release SQLite locks.
const LEGACY_RESET_BUSY_TIMEOUT: Duration = Duration::from_millis(250);
const LEGACY_RESET_BUSY_TIMEOUT_MILLISECONDS: u64 = 250;

static MIGRATOR: Migrator = sqlx::migrate!("./migrations-v2");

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

    open_app_database_in_directory(&app_data_directory).await
}

/// Applies the production-only V1 reset before opening the fixed V2 database.
///
/// The caller owns `app_data_directory`; it is never derived from UI input.
/// Tests use this helper with a temporary directory to exercise the same reset
/// path without accessing a real application-data location.
async fn open_app_database_in_directory(
    app_data_directory: &Path,
) -> AppResult<InitializedDatabase> {
    remove_legacy_database_files(app_data_directory).await?;
    open_database_at(&app_data_directory.join(DATABASE_FILE_NAME)).await
}

/// Removes only the obsolete V1 database and SQLite sidecars from app data.
///
/// The asynchronous-chat schema is intentionally incompatible with V1. This
/// one-way reset never descends into the app-data directory, so generated
/// channel contexts and every non-exact filename are left untouched. A missing
/// file is normal; any other cleanup failure stops startup rather than risking
/// an unreported cleanup failure. Filesystem rename and unlink operations are
/// not transactional, so a process or power failure can leave a partially
/// completed reset. The next startup first finishes the deterministic staging
/// namespace, then removes any remaining exact V1 paths.
///
/// For a real legacy main database, the cleanup holds a SQLite exclusive
/// transaction from the guarded preflight until the staged files are removed.
/// If SQLite reports a conflicting lock within the bounded timeout, no target
/// in that cleanup pass is renamed or deleted. An idle process or a process
/// without a conflicting SQLite lock does not by itself prevent cleanup.
async fn remove_legacy_database_files(app_data_directory: &Path) -> AppResult<()> {
    finish_interrupted_legacy_database_reset(app_data_directory).await?;
    remove_current_legacy_database_files(app_data_directory).await
}

/// Returns the exact V1 SQLite database files owned by the reset policy.
fn legacy_database_paths(app_data_directory: &Path) -> [PathBuf; 3] {
    let legacy_database_path = app_data_directory.join(LEGACY_DATABASE_FILE_NAME);
    [
        legacy_database_path.clone(),
        app_data_directory.join(format!("{LEGACY_DATABASE_FILE_NAME}-wal")),
        app_data_directory.join(format!("{LEGACY_DATABASE_FILE_NAME}-shm")),
    ]
}

/// Returns the fixed directory reserved only for legacy-reset staging files.
fn legacy_database_staging_directory(app_data_directory: &Path) -> PathBuf {
    app_data_directory.join(LEGACY_DATABASE_STAGING_DIRECTORY_NAME)
}

/// Returns the exact legacy filenames while they are inside the staging namespace.
fn legacy_database_staging_paths(app_data_directory: &Path) -> [PathBuf; 3] {
    let staging_directory = legacy_database_staging_directory(app_data_directory);
    [
        staging_directory.join(LEGACY_DATABASE_FILE_NAME),
        staging_directory.join(format!("{LEGACY_DATABASE_FILE_NAME}-wal")),
        staging_directory.join(format!("{LEGACY_DATABASE_FILE_NAME}-shm")),
    ]
}

/// Classifies an exact legacy target without following a symbolic link.
///
/// A symbolic link is a removable directory entry, not a legacy database to
/// open. Treating it separately keeps reset cleanup from traversing into a
/// target outside app data.
fn legacy_database_path_kind(path: &Path) -> io::Result<LegacyDatabasePathKind> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Ok(LegacyDatabasePathKind::Symlink),
        Ok(metadata) if metadata.is_file() => Ok(LegacyDatabasePathKind::RegularFile),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "legacy reset target is not a regular file or symbolic link: {}",
                path.display()
            ),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(LegacyDatabasePathKind::Missing)
        }
        Err(error) => Err(error),
    }
}

/// No-follow target categories accepted by the exact legacy reset policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LegacyDatabasePathKind {
    Missing,
    RegularFile,
    Symlink,
}

/// A reset target atomically moved aside before permanent removal.
///
/// Renaming never follows `original_path` when it is a symbolic link, so a
/// symlink target is not inspected, removed, or otherwise traversed.
#[derive(Debug)]
struct StagedLegacyDatabaseFile {
    original_path: PathBuf,
    staged_path: PathBuf,
}

/// Finishes a reset that was interrupted after a V1 file entered the exact staging namespace.
///
/// Staged files are deliberately finished rather than restored: the one-way
/// reset has already decided that each exact V1 path is obsolete. A later pass
/// will remove any V1 sidecars that had not yet been staged when the process
/// stopped. The namespace preflight rejects symlinks, directories, special
/// files, and unknown entries before this function removes anything. Exact
/// staged symlinks are allowed and are unlinked without traversing their targets.
async fn finish_interrupted_legacy_database_reset(app_data_directory: &Path) -> AppResult<()> {
    preflight_legacy_database_staging_namespace(app_data_directory)?;
    let staged_main_database_path = &legacy_database_staging_paths(app_data_directory)[0];
    let staged_main_database_kind =
        legacy_database_path_kind(staged_main_database_path).map_err(|error| {
            database_initialization_error(
                "inspecting the interrupted legacy database reset target",
                error,
            )
        })?;
    let legacy_lock = if staged_main_database_kind == LegacyDatabasePathKind::RegularFile {
        Some(acquire_legacy_database_cleanup_lock(staged_main_database_path).await?)
    } else {
        None
    };

    let cleanup_result = preflight_legacy_database_staging_namespace(app_data_directory)
        .and_then(|staging_paths| finish_staged_legacy_database_files(&staging_paths))
        .and_then(|()| remove_empty_legacy_database_staging_directory(app_data_directory));
    let unlock_result = release_optional_legacy_database_cleanup_lock(legacy_lock).await;

    cleanup_result?;
    unlock_result.map_err(|error| {
        database_initialization_error("releasing the legacy database reset lock", error)
    })
}

/// Removes a newly observed set of V1 reset files under an optional SQLite lock.
async fn remove_current_legacy_database_files(app_data_directory: &Path) -> AppResult<()> {
    let legacy_main_database_path = app_data_directory.join(LEGACY_DATABASE_FILE_NAME);
    let legacy_main_database_kind =
        legacy_database_path_kind(&legacy_main_database_path).map_err(|error| {
            database_initialization_error("inspecting the legacy database reset target", error)
        })?;
    let legacy_lock = if legacy_main_database_kind == LegacyDatabasePathKind::RegularFile {
        Some(acquire_legacy_database_cleanup_lock(&legacy_main_database_path).await?)
    } else {
        None
    };

    // The definitive decision is made only after a regular legacy main file is
    // locked. A missing main database has no SQLite owner, so orphaned sidecars
    // can still be cleaned up after the same no-follow preflight.
    let cleanup_result = stage_and_remove_legacy_database_files(app_data_directory);
    let unlock_result = release_optional_legacy_database_cleanup_lock(legacy_lock).await;

    cleanup_result?;
    unlock_result.map_err(|error| {
        database_initialization_error("releasing the legacy database reset lock", error)
    })
}

/// Acquires the V1 database's SQLite lock without creating a missing file.
///
/// `PRAGMA locking_mode = EXCLUSIVE` retains the strongest SQLite lock this
/// connection can acquire, and `BEGIN EXCLUSIVE` obtains it before the reset
/// makes its filesystem decision. In WAL mode `BEGIN EXCLUSIVE` has the same
/// writer-conflict behavior as `BEGIN IMMEDIATE`, while the exclusive locking
/// mode prevents new SQLite users from sharing this connection's database.
/// Busy lock acquisition is bounded so startup fails safely instead of waiting
/// indefinitely for a running V1 application.
async fn acquire_legacy_database_cleanup_lock(
    legacy_database_path: &Path,
) -> AppResult<SqliteConnection> {
    let options = SqliteConnectOptions::new()
        .filename(legacy_database_path)
        .create_if_missing(false)
        // V1 used WAL. Retaining that mode avoids a connection-open pragma
        // checkpointing or removing the exact sidecars before preflight.
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(LEGACY_RESET_BUSY_TIMEOUT);
    let mut connection = SqliteConnection::connect_with(&options)
        .await
        .map_err(|error| {
            database_initialization_error("opening the legacy database for reset locking", error)
        })?;

    let lock_result = async {
        sqlx::query(&format!(
            "PRAGMA busy_timeout = {LEGACY_RESET_BUSY_TIMEOUT_MILLISECONDS}"
        ))
        .execute(&mut connection)
        .await?;
        sqlx::query("PRAGMA locking_mode = EXCLUSIVE")
            .execute(&mut connection)
            .await?;
        sqlx::query("BEGIN EXCLUSIVE")
            .execute(&mut connection)
            .await
    }
    .await;
    if let Err(error) = lock_result {
        let _ = connection.close().await;
        return Err(database_initialization_error(
            "acquiring the legacy database reset lock",
            error,
        ));
    }

    Ok(connection)
}

/// Releases the SQLite transaction that guards the legacy reset window.
async fn release_legacy_database_cleanup_lock(
    mut connection: SqliteConnection,
) -> Result<(), sqlx::Error> {
    let rollback_result = sqlx::query("ROLLBACK").execute(&mut connection).await;
    let close_result = connection.close().await;

    rollback_result?;
    close_result
}

/// Releases an optional reset lock after its filesystem cleanup pass finishes.
async fn release_optional_legacy_database_cleanup_lock(
    connection: Option<SqliteConnection>,
) -> Result<(), sqlx::Error> {
    match connection {
        Some(connection) => release_legacy_database_cleanup_lock(connection).await,
        None => Ok(()),
    }
}

/// Performs no-follow validation, staged renames, and final exact-file removal.
///
/// All existing candidates are validated before the first rename. The files
/// move into a deterministic, exact staging namespace so a future startup can
/// finish cleanup after a crash. If moving a later target fails, Swack makes a
/// best-effort rollback of entries not yet deleted. Once every target is
/// staged, permanent removal cannot traverse a symbolic link because
/// `remove_file` removes the staged link itself.
fn stage_and_remove_legacy_database_files(app_data_directory: &Path) -> AppResult<()> {
    let staged_files = preflight_legacy_database_files(app_data_directory)?;
    if staged_files.is_empty() {
        return Ok(());
    }

    create_legacy_database_staging_directory(app_data_directory)?;
    stage_legacy_database_files(&staged_files)?;
    remove_staged_legacy_database_files(&staged_files)?;
    remove_empty_legacy_database_staging_directory(app_data_directory)
}

/// Validates every exact reset candidate before any candidate is renamed.
fn preflight_legacy_database_files(
    app_data_directory: &Path,
) -> AppResult<Vec<StagedLegacyDatabaseFile>> {
    let legacy_paths = legacy_database_paths(app_data_directory);
    let staging_paths = legacy_database_staging_paths(app_data_directory);
    let mut staged_files = Vec::new();
    for (legacy_path, staged_path) in legacy_paths.into_iter().zip(staging_paths) {
        match legacy_database_path_kind(&legacy_path).map_err(|error| {
            database_initialization_error("validating legacy database reset targets", error)
        })? {
            LegacyDatabasePathKind::Missing => {}
            LegacyDatabasePathKind::RegularFile | LegacyDatabasePathKind::Symlink => {
                staged_files.push(StagedLegacyDatabaseFile {
                    original_path: legacy_path,
                    staged_path,
                });
            }
        }
    }

    for staged_file in &staged_files {
        match std::fs::symlink_metadata(&staged_file.staged_path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Ok(_) => {
                return Err(database_initialization_error(
                    "reserving legacy database reset staging paths",
                    format!(
                        "staging path already exists: {}",
                        staged_file.staged_path.display()
                    ),
                ));
            }
            Err(error) => {
                return Err(database_initialization_error(
                    "reserving legacy database reset staging paths",
                    error,
                ));
            }
        }
    }

    Ok(staged_files)
}

/// Validates the deterministic staging namespace without traversing unknown paths.
///
/// Unknown child names make startup fail before any reset file is removed. This
/// reserved namespace may therefore never be used as a general temporary
/// directory, and cleanup remains limited to the three exact SQLite names.
fn preflight_legacy_database_staging_namespace(
    app_data_directory: &Path,
) -> AppResult<Vec<PathBuf>> {
    let staging_directory = legacy_database_staging_directory(app_data_directory);
    match std::fs::symlink_metadata(&staging_directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => {
            return Err(database_initialization_error(
                "validating the legacy database reset staging namespace",
                format!(
                    "staging namespace is not a directory: {}",
                    staging_directory.display()
                ),
            ));
        }
        Err(error) => {
            return Err(database_initialization_error(
                "validating the legacy database reset staging namespace",
                error,
            ));
        }
    }

    let staging_paths = legacy_database_staging_paths(app_data_directory);
    let directory_entries = std::fs::read_dir(&staging_directory).map_err(|error| {
        database_initialization_error("reading the legacy database reset staging namespace", error)
    })?;
    for entry in directory_entries {
        let entry = entry.map_err(|error| {
            database_initialization_error(
                "reading the legacy database reset staging namespace",
                error,
            )
        })?;
        let entry_name = entry.file_name();
        if !staging_paths
            .iter()
            .any(|staging_path| staging_path.file_name() == Some(entry_name.as_os_str()))
        {
            return Err(database_initialization_error(
                "validating the legacy database reset staging namespace",
                format!(
                    "staging namespace contains an unowned entry: {}",
                    entry_name.to_string_lossy()
                ),
            ));
        }
    }

    let mut existing_paths = Vec::new();
    for staging_path in staging_paths {
        match legacy_database_path_kind(&staging_path).map_err(|error| {
            database_initialization_error("validating legacy database staged reset targets", error)
        })? {
            LegacyDatabasePathKind::Missing => {}
            LegacyDatabasePathKind::RegularFile | LegacyDatabasePathKind::Symlink => {
                existing_paths.push(staging_path);
            }
        }
    }

    Ok(existing_paths)
}

/// Creates the only directory that may contain deterministic reset staging files.
fn create_legacy_database_staging_directory(app_data_directory: &Path) -> AppResult<()> {
    let staging_directory = legacy_database_staging_directory(app_data_directory);
    std::fs::create_dir(&staging_directory).map_err(|error| {
        database_initialization_error(
            "creating the legacy database reset staging namespace",
            error,
        )
    })
}

/// Removes the reserved namespace only after it contains no files at all.
fn remove_empty_legacy_database_staging_directory(app_data_directory: &Path) -> AppResult<()> {
    let staging_directory = legacy_database_staging_directory(app_data_directory);
    match std::fs::remove_dir(&staging_directory) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(database_initialization_error(
            "removing the empty legacy database reset staging namespace",
            error,
        )),
    }
}

/// Atomically moves each validated target aside, rolling back on the first error.
fn stage_legacy_database_files(staged_files: &[StagedLegacyDatabaseFile]) -> AppResult<()> {
    let mut staged_count = 0;
    for staged_file in staged_files {
        if let Err(error) = std::fs::rename(&staged_file.original_path, &staged_file.staged_path) {
            let rollback_error =
                restore_staged_legacy_database_files(&staged_files[..staged_count]).err();
            return Err(database_initialization_error(
                "staging legacy database reset files",
                cleanup_error_with_rollback(error, rollback_error),
            ));
        }
        staged_count += 1;
    }

    Ok(())
}

/// Removes fully staged exact reset candidates without following symbolic links.
fn remove_staged_legacy_database_files(staged_files: &[StagedLegacyDatabaseFile]) -> AppResult<()> {
    for (index, staged_file) in staged_files.iter().enumerate() {
        if let Err(error) = std::fs::remove_file(&staged_file.staged_path) {
            let rollback_error = restore_staged_legacy_database_files(&staged_files[index..]).err();
            return Err(database_initialization_error(
                "deleting staged legacy database reset files",
                cleanup_error_with_rollback(error, rollback_error),
            ));
        }
    }

    Ok(())
}

/// Finishes a prior reset by unlinking only its preflighted exact staged paths.
///
/// There is no rollback here because the reset already committed to deleting
/// these obsolete V1 paths before it stopped. A later startup retries any
/// failed exact unlink; an unrelated namespace entry is rejected by preflight
/// and is never removed.
fn finish_staged_legacy_database_files(staging_paths: &[PathBuf]) -> AppResult<()> {
    for staging_path in staging_paths {
        std::fs::remove_file(staging_path).map_err(|error| {
            database_initialization_error("finishing staged legacy database reset files", error)
        })?;
    }

    Ok(())
}

/// Restores targets that have been staged but not permanently deleted.
///
/// The no-replace check refuses to overwrite a path recreated by another
/// process. Keeping a staged file is safer than replacing new app-data.
fn restore_staged_legacy_database_files(
    staged_files: &[StagedLegacyDatabaseFile],
) -> io::Result<()> {
    for staged_file in staged_files.iter().rev() {
        match std::fs::symlink_metadata(&staged_file.original_path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!(
                        "cannot restore staged legacy target because its original path exists: {}",
                        staged_file.original_path.display()
                    ),
                ));
            }
            Err(error) => return Err(error),
        }
        std::fs::rename(&staged_file.staged_path, &staged_file.original_path)?;
    }

    Ok(())
}

/// Includes rollback trouble in the logged initialization failure without
/// masking the original filesystem error that made cleanup unsafe.
fn cleanup_error_with_rollback(error: io::Error, rollback_error: Option<io::Error>) -> String {
    match rollback_error {
        Some(rollback_error) => format!("{error}; rollback also failed: {rollback_error}"),
        None => error.to_string(),
    }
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
    MIGRATOR.run(pool).await.map_err(|error| {
        database_initialization_error("running embedded V2 database migrations", error)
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
/// Migrations remain separate so every caller uses the same configured pool
/// before applying the embedded V2 migration set.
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

fn database_initialization_error(stage: &'static str, error: impl Display) -> AppError {
    tracing::error!(stage, error = %error, "Local database initialization failed");
    AppError::database_initialization()
}

#[cfg(test)]
mod tests {
    use sqlx::{query, query_scalar};

    use super::*;

    #[tokio::test]
    async fn production_reset_removes_only_exact_legacy_database_files() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let app_data_directory = temporary_directory.path();
        let legacy_paths = legacy_database_paths(app_data_directory);
        create_legacy_database(&legacy_paths[0], "obsolete V1 database sentinel").await;
        std::fs::write(&legacy_paths[1], b"obsolete V1 WAL sentinel")
            .expect("legacy WAL sentinel should be written");
        std::fs::write(&legacy_paths[2], b"obsolete V1 SHM sentinel")
            .expect("legacy SHM sentinel should be written");
        let unrelated_file = app_data_directory.join("swack.sqlite3-wal-backup");
        std::fs::write(&unrelated_file, b"must remain")
            .expect("unrelated sentinel should be written");
        let generated_context_file = app_data_directory
            .join(GENERATED_CHANNEL_WORKING_DIRECTORY_ROOT_NAME)
            .join("unchanged.txt");
        std::fs::create_dir_all(
            generated_context_file
                .parent()
                .expect("generated context sentinel should have a parent"),
        )
        .expect("generated context directory should be created");
        std::fs::write(&generated_context_file, b"must remain")
            .expect("generated context sentinel should be written");

        let initialized = open_app_database_in_directory(app_data_directory)
            .await
            .expect("the production reset path should initialize a fresh V2 database");
        assert!(
            initialized.startup_recovery.is_empty(),
            "a clean V2 reset must have no V1 active work to recover"
        );
        assert_eq!(
            query_scalar::<_, i64>(
                "SELECT version FROM _sqlx_migrations WHERE success = TRUE ORDER BY version",
            )
            .fetch_all(&initialized.pool)
            .await
            .expect("applied V2 migration versions should be readable"),
            vec![1],
            "only the fresh V2 baseline should be embedded"
        );
        initialized.pool.close().await;

        for legacy_path in &legacy_paths {
            assert!(
                !legacy_path.exists(),
                "the exact legacy reset target should be removed: {}",
                legacy_path.display()
            );
        }
        assert_eq!(
            std::fs::read(&unrelated_file).expect("unrelated file should remain readable"),
            b"must remain"
        );
        assert_eq!(
            std::fs::read(&generated_context_file)
                .expect("generated channel context should remain readable"),
            b"must remain"
        );
        assert!(
            app_data_directory.join(DATABASE_FILE_NAME).is_file(),
            "the V2 database should be created after exact legacy cleanup"
        );
    }

    #[tokio::test]
    async fn production_reset_initialization_is_idempotent() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let app_data_directory = temporary_directory.path();

        let first_initialized = open_app_database_in_directory(app_data_directory)
            .await
            .expect("the first V2 initialization should succeed");
        assert!(first_initialized.startup_recovery.is_empty());
        first_initialized.pool.close().await;

        let second_initialized = open_app_database_in_directory(app_data_directory)
            .await
            .expect("reopening the V2 database should succeed");
        assert!(second_initialized.startup_recovery.is_empty());
        assert_eq!(
            query_scalar::<_, i64>(
                "SELECT version FROM _sqlx_migrations WHERE success = TRUE ORDER BY version",
            )
            .fetch_all(&second_initialized.pool)
            .await
            .expect("applied V2 migration versions should be readable"),
            vec![1],
            "reopening must not record the V2 baseline twice"
        );
        second_initialized.pool.close().await;
    }

    #[tokio::test]
    async fn v2_startup_recovery_selection_uses_the_delivery_sequence_column() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let pool = open_test_database(&temporary_directory.path().join("v2-test.sqlite3"))
            .await
            .expect("the V2 test database should initialize");

        assert!(
            repositories::list_jobs_requiring_startup_recovery(&pool)
                .await
                .expect(
                    "V2 recovery selection should not query the removed trigger_event_seq column"
                )
                .is_empty(),
            "a fresh V2 database has no active delivery to recover"
        );
        pool.close().await;
    }

    #[tokio::test]
    async fn production_reset_keeps_every_target_when_a_later_target_is_a_directory() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let app_data_directory = temporary_directory.path();
        let legacy_paths = legacy_database_paths(app_data_directory);
        create_legacy_database(&legacy_paths[0], "keep the legacy main database").await;
        std::fs::write(&legacy_paths[1], b"keep the legacy WAL")
            .expect("legacy WAL sentinel should be written");
        std::fs::create_dir(&legacy_paths[2])
            .expect("later legacy SHM target directory should be created");
        let directory_sentinel = legacy_paths[2].join("sentinel");
        std::fs::write(&directory_sentinel, b"keep the later directory")
            .expect("directory sentinel should be written");

        let error = remove_legacy_database_files(app_data_directory)
            .await
            .expect_err("a later directory target must abort cleanup before any deletion");
        assert_eq!(error, AppError::database_initialization());
        assert_legacy_database_content(&legacy_paths[0], "keep the legacy main database").await;
        assert_eq!(
            std::fs::read(&legacy_paths[1]).expect("legacy WAL should remain readable"),
            b"keep the legacy WAL"
        );
        assert_eq!(
            std::fs::read(&directory_sentinel).expect("legacy SHM directory should remain intact"),
            b"keep the later directory"
        );
        assert!(
            !app_data_directory.join(DATABASE_FILE_NAME).exists(),
            "failed cleanup must not start opening the V2 database"
        );
    }

    #[tokio::test]
    async fn production_reset_keeps_legacy_files_when_exclusive_lock_is_contended() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let app_data_directory = temporary_directory.path();
        let legacy_paths = legacy_database_paths(app_data_directory);
        create_legacy_database(&legacy_paths[0], "locked legacy database").await;

        let mut locking_connection = open_existing_legacy_database(&legacy_paths[0]).await;
        query("BEGIN EXCLUSIVE")
            .execute(&mut locking_connection)
            .await
            .expect("test connection should hold the legacy SQLite exclusive lock");

        let error = remove_legacy_database_files(app_data_directory)
            .await
            .expect_err("contended SQLite ownership must prevent any filesystem cleanup");
        assert_eq!(error, AppError::database_initialization());
        assert_eq!(
            legacy_database_path_kind(&legacy_paths[0])
                .expect("legacy main path should remain inspectable"),
            LegacyDatabasePathKind::RegularFile,
            "lock contention must stop cleanup before the main database is renamed or deleted"
        );

        query("ROLLBACK")
            .execute(&mut locking_connection)
            .await
            .expect("test lock transaction should roll back");
        locking_connection
            .close()
            .await
            .expect("test lock connection should close");

        assert_legacy_database_content(&legacy_paths[0], "locked legacy database").await;
    }

    #[tokio::test]
    async fn production_reset_removes_orphaned_legacy_sidecars_when_the_main_file_is_missing() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let app_data_directory = temporary_directory.path();
        let legacy_paths = legacy_database_paths(app_data_directory);
        std::fs::write(&legacy_paths[1], b"orphaned WAL")
            .expect("orphaned WAL sentinel should be written");
        std::fs::write(&legacy_paths[2], b"orphaned SHM")
            .expect("orphaned SHM sentinel should be written");

        remove_legacy_database_files(app_data_directory)
            .await
            .expect("orphaned exact sidecars should be removable without a main database");

        assert!(
            !legacy_paths[1].exists() && !legacy_paths[2].exists(),
            "only the exact orphaned sidecars should be removed"
        );
    }

    #[tokio::test]
    async fn production_reset_finishes_a_deterministic_interrupted_stage_before_opening_v2() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let app_data_directory = temporary_directory.path();
        let legacy_paths = legacy_database_paths(app_data_directory);
        let staging_directory = legacy_database_staging_directory(app_data_directory);
        let staged_paths = legacy_database_staging_paths(app_data_directory);
        std::fs::create_dir(&staging_directory)
            .expect("deterministic staging namespace should be created");
        create_legacy_database(&staged_paths[0], "interrupted staged legacy database").await;
        std::fs::write(&legacy_paths[1], b"legacy WAL not yet staged")
            .expect("remaining legacy sidecar should be written");

        let initialized = open_app_database_in_directory(app_data_directory)
            .await
            .expect("startup should finish the interrupted reset before opening V2");
        assert!(initialized.startup_recovery.is_empty());
        initialized.pool.close().await;

        for legacy_path in legacy_paths.iter().chain(staged_paths.iter()) {
            assert!(
                !legacy_path.exists(),
                "all exact legacy reset paths should be gone after recovery: {}",
                legacy_path.display()
            );
        }
        assert!(
            !staging_directory.exists(),
            "the deterministic staging namespace should not remain after recovery"
        );
        assert!(
            app_data_directory.join(DATABASE_FILE_NAME).is_file(),
            "V2 should open only after exact staged cleanup completes"
        );
    }

    #[tokio::test]
    async fn production_reset_rejects_unowned_staging_entries_without_touching_them() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let app_data_directory = temporary_directory.path();
        let staging_directory = legacy_database_staging_directory(app_data_directory);
        std::fs::create_dir(&staging_directory)
            .expect("deterministic staging namespace should be created");
        let unowned_path = staging_directory.join("must-not-be-removed");
        std::fs::write(&unowned_path, b"unowned staging entry")
            .expect("unowned staging entry should be written");

        let error = match open_app_database_in_directory(app_data_directory).await {
            Ok(_) => panic!("an unowned staging entry must stop reset cleanup"),
            Err(error) => error,
        };
        assert_eq!(error, AppError::database_initialization());
        assert_eq!(
            std::fs::read(&unowned_path).expect("unowned staging entry should remain readable"),
            b"unowned staging entry"
        );
        assert!(
            !app_data_directory.join(DATABASE_FILE_NAME).exists(),
            "V2 must not open after a staging namespace validation failure"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn production_reset_removes_a_legacy_symlink_without_touching_its_target() {
        use std::os::unix::fs::symlink;

        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let app_data_directory = temporary_directory.path();
        let legacy_main_path = app_data_directory.join(LEGACY_DATABASE_FILE_NAME);
        let symlink_target = app_data_directory.join("must-not-be-followed.sqlite3");
        std::fs::write(&symlink_target, b"external target must remain")
            .expect("symlink target sentinel should be written");
        symlink(&symlink_target, &legacy_main_path)
            .expect("legacy main database symlink should be created");

        remove_legacy_database_files(app_data_directory)
            .await
            .expect("the legacy symlink itself should be removable");

        assert!(
            std::fs::symlink_metadata(&legacy_main_path).is_err(),
            "the legacy symlink directory entry should be removed"
        );
        assert_eq!(
            std::fs::read(&symlink_target).expect("symlink target should remain readable"),
            b"external target must remain"
        );
    }

    async fn create_legacy_database(database_path: &Path, sentinel: &str) {
        let mut connection = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(database_path)
                .create_if_missing(true),
        )
        .await
        .expect("legacy test database should open");
        query("CREATE TABLE legacy_sentinel (value TEXT NOT NULL)")
            .execute(&mut connection)
            .await
            .expect("legacy sentinel table should be created");
        query("INSERT INTO legacy_sentinel (value) VALUES (?)")
            .bind(sentinel)
            .execute(&mut connection)
            .await
            .expect("legacy sentinel should be inserted");
        connection
            .close()
            .await
            .expect("legacy test database should close");
    }

    async fn open_existing_legacy_database(database_path: &Path) -> SqliteConnection {
        SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(database_path)
                .create_if_missing(false)
                .journal_mode(SqliteJournalMode::Wal),
        )
        .await
        .expect("existing legacy test database should open")
    }

    async fn assert_legacy_database_content(database_path: &Path, expected_value: &str) {
        let mut connection = open_existing_legacy_database(database_path).await;
        let actual_value: String = query_scalar("SELECT value FROM legacy_sentinel")
            .fetch_one(&mut connection)
            .await
            .expect("legacy sentinel should remain readable");
        assert_eq!(actual_value, expected_value);
        connection
            .close()
            .await
            .expect("legacy test database should close");
    }
}
