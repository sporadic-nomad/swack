---
type: Decision
title: First-run SQLite schema bootstrap
description: Swack creates the complete current schema only when its normal database file is absent.
tags: [backend, sqlite, schema]
timestamp: 2026-07-20T00:00:00Z
---

# Decision

Swack uses one application database file, `swack.sqlite3`, in its
app-data directory. There is no schema-history table, compatibility layer, or
automatic database cleanup.

The complete current asynchronous-agent-chat schema lives in
`src-tauri/schema/asynchronous-agent-chat.sql`. On first run, Swack atomically
reserves the missing database filename, opens SQLite with the normal safety
pragmas, and executes that source schema in one transaction. This creates the
tables, triggers, and indexes together.

On later runs, Swack opens the existing `swack.sqlite3` as the current schema
and runs its normal startup recovery before sharing the pool with Tauri. A
second process that encounters the short gap between the first process
reserving the file and committing the schema waits briefly for the required
table to appear. It never runs the source schema itself.

Startup does not update an existing schema or remove database data, SQLite
sidecars, generated channel working directories, or unrelated app-data files.

## Manual clean start

An incompatible local database requires a manual clean start while Swack is
stopped:

1. Quit Swack.
2. Delete `swack.sqlite3` and, if present, its `swack.sqlite3-wal` and
   `swack.sqlite3-shm` sidecars from Swack's app-data directory.
3. Start Swack. The absent database file follows the first-run bootstrap path.

This is intentionally an operator action rather than a startup behavior.
If schema creation did not finish, the same manual clean start removes the
unusable empty database before retrying.

## Startup order

1. Prepare the app-owned general Codex working directory.
2. Reserve the normal database file only if it is absent.
3. Open a SQLite pool with foreign keys, WAL journaling, and the busy timeout.
4. Create the complete schema only for the newly reserved file, or wait for
   its creator to commit when another process reserved it first.
5. Recover interrupted delivery work from the current schema.
6. Return the initialized pool and committed recovery records to Tauri.

## Related documents

- [Backend test database helper](./backend-test-database.md) - Temporary
  databases use the same first-run bootstrap path.
- [Definitions](./definitions.md) - Shared backend domain terminology.

## Asynchronous delivery recovery

The current schema stores delivery high-water marks, reason sets, randomized
batch deadlines, bootstrap history boundaries, both session cursors,
participant-directory versions, and the consecutive-agent-message ceiling.
Startup changes only unfinished `starting` or `running` work: one transaction
records a `turn_interrupted` event, marks each job interrupted with the safe
interruption failure, and marks its session failed. Queued deliveries remain
retry-only.
