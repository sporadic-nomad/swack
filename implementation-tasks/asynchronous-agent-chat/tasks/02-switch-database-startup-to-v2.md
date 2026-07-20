# T02 — Switch database startup to V2

**Status:** complete  
**Depends on:** T01

## Goal

Make production startup reset the legacy V1 database and use the new V2 database.

## Scope

- Change `DATABASE_FILE_NAME` to a versioned asynchronous-chat filename.
- Point `sqlx::migrate!` at `migrations-v2` and remove the old special-case
  migration path from active initialization.
- Retain connection pragmas, app-data working-directory preparation, and
  startup recovery order.
- Before opening V2 in production, delete only the exact legacy
  `swack.sqlite3`, `swack.sqlite3-wal`, and `swack.sqlite3-shm` files in app
  data when present.
- Do not recursively delete or traverse a channel working directory, and do
  not remove unrelated app-data files.

## Acceptance criteria

- Startup uses only the V2 filename and normal idempotent migration flow.
- Startup removes the exact legacy SQLite database files and preserves adjacent
  unrelated files and directories.
- A fresh V2 startup can run its empty recovery query and repeated startup is
  safe.

## Validation note

2026-07-20: The user explicitly overrode this task's former V1-file-retention
criterion. "Reset" now means deleting the legacy Swack database and its exact
SQLite WAL/SHM sidecars from app data. This does not authorize recursive
deletion or deletion of any channel working directory.

2026-07-20: Reset safety is complete. The reset uses the deterministic exact
`.swack-v1-reset-staging/` namespace, finishes only its staged main/WAL/SHM
files on the next production startup, and then removes any remaining exact V1
paths. Namespace validation rejects unowned entries without touching them. A
bounded SQLite lock blocks cleanup only when SQLite reports a conflicting lock;
an idle file handle is not presented as a lock guarantee. Rename/unlink cleanup
is best effort rather than transactional, and failures are surfaced before V2
opens. Focused T02 checks passed: `cargo fmt --check`, `cargo check`,
`cargo test --manifest-path src-tauri/Cargo.toml database::tests -- --nocapture`,
and `git diff --check`. These focused startup checks do not replace the broader
V2 raw-SQL fixture and repository-test alignment deferred to T03.
