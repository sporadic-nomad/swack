# T02 — Bootstrap only a missing database

**Status:** complete  
**Depends on:** T01

## Goal

Create the current schema only for a missing production database.

## Scope

- Use the normal `swack.sqlite3` filename.
- Run `src-tauri/schema/asynchronous-agent-chat.sql` only after atomically
  reserving a missing database path.
- Retain connection pragmas, app-data working-directory preparation, and
  startup recovery order.
- When another process has just reserved the missing file, wait for its
  all-or-nothing schema transaction rather than running the schema again.
- Do not alter an existing database, its sidecars, a channel working directory,
  or unrelated app-data files.

## Acceptance criteria

- A missing database receives the complete current schema exactly once.
- A concurrent first launch opens only after the creator commits that schema.
- An existing database is opened without a schema write, and its adjacent files
  and directories remain untouched.

## Completion note

2026-07-20: Startup uses the normal `swack.sqlite3` database and creates
the complete current schema only when that exact file is absent. The winning
first-launch process reserves the file and commits the schema in one SQLite
transaction. A concurrent process waits for the required table to appear and
then continues through normal recovery. Startup does not modify an existing
database or remove sidecars, working directories, or other app data.

## Archive note

This task records the manual-database-deletion decision. The application
provides no automatic cleanup or existing-schema upgrade behavior.
