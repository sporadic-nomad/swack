---
type: Decision
title: Embedded SQLite migrations
description: The active V2 asynchronous-chat migration set is embedded and runs before database recovery.
tags: [backend, sqlite, migrations]
timestamp: 2026-07-20T00:00:00Z
---

# Decision

The active SQLite migration set lives in src-tauri/migrations-v2/ and is
embedded in the desktop binary with SQLx. Production opens
swack-asynchronous-chat-v2.sqlite3 in the app-data directory, runs the
embedded migrations, then performs startup recovery before exposing the pool
to repositories.

The former src-tauri/migrations/ set and `swack.sqlite3` are V1 prototype
data. On production startup, Swack performs the explicit one-way clean reset
requested on 2026-07-20: it removes only the exact app-data files
`swack.sqlite3`, `swack.sqlite3-wal`, and `swack.sqlite3-shm` before opening
the V2 database. When the legacy main path is a regular file, Swack opens it
without creating it and attempts a bounded SQLite exclusive transaction around
that cleanup pass. If SQLite reports a conflicting lock, initialization fails
with a database-initialization error before that pass renames or deletes a
target. An idle process or a process without a conflicting SQLite lock does not
by itself prevent cleanup.

Before the first target is renamed, the reset no-follow-preflights every exact
candidate. It accepts only regular files and symbolic links, then stages valid
targets under the deterministic private app-data namespace
`.swack-v1-reset-staging/` with only those same three filenames. Every later
production startup validates that namespace and finishes deleting its exact
staged files before it considers current V1 paths. Unknown entries, a symlinked
or non-directory namespace, a directory/special reset target, or any cleanup
failure stops startup and is surfaced as a database-initialization error.
Symbolic links are removed or renamed as links; their targets are never opened,
inspected, or traversed. Missing main files do not have a V1 SQLite owner, so
the same exact-sidecar cleanup can safely handle orphaned WAL and SHM entries.

Filesystem rename and unlink operations are not transactional. Preflight,
deterministic staging, best-effort restoration of not-yet-deleted targets after
a current-pass failure, and restart-time staged cleanup minimize partial-reset
failures; they do not make a reset atomic. A crash can therefore leave a subset
of exact V1 files removed or staged, but the next reset retries only the fixed
main/WAL/SHM paths and never recursively removes app-data.

The reset does not recurse into app data. In particular, it does not delete or
traverse generated channel directories, a user-selected working directory, or
any non-exact neighboring filename.

Cargo watches migrations-v2, so adding or editing an active migration rebuilds
the binary with the current embedded migration set.

# Migration sequence

- 0001_asynchronous_agent_chat.sql is the complete fresh baseline for the
  incompatible asynchronous-chat schema.

Migration versions are ordered and never reused after release. A V2 database
records each embedded migration once; rerunning initialization validates the
same baseline idempotently.

# Startup order

Database initialization keeps this order:

1. exclusively lock and remove the exact V1 database reset files from app data;
2. prepare the app-owned general Codex working directory;
3. open a SQLite pool with foreign keys, WAL journaling, and the busy timeout;
4. run embedded V2 migrations;
5. verify that no active V2 delivery needs recovery; and
6. return the initialized pool and committed recovery records to Tauri.

The delivery-specific recovery semantics are defined with the asynchronous
delivery implementation. Until then, startup does not reinterpret a V2
coalesced delivery as a V1 target-only job. The ordering prevents repositories
from observing a pre-migration database.

# Related documents

- [Backend test database helper](./backend-test-database.md) - Temporary
  databases use the same embedded migration set.
- [Definitions](./definitions.md) - Shared backend domain terminology.
