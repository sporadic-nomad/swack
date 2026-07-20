# T03 — Update current-schema database test support

**Status:** not started  
**Depends on:** T01, T02

## Goal

Align database helpers and fixtures with the first-run current-schema bootstrap.

## Scope

- Update `src-tauri/tests/database.rs`, test database support, and raw-SQL
  fixtures to initialize a missing temporary database from the current schema.
- Cover current-schema, index, and constraint assertions.
- Cover first-run bootstrap and reopening a current database without replaying
  the schema.

## Acceptance criteria

- Backend tests create isolated current-schema databases by default.
- Bootstrap tests prove that an existing database is reopened without schema
  replay and that a concurrent first launch waits for the complete schema.

## Archive note

2026-07-20: This task covers only the current first-run schema source. An
existing database is assumed current; tests must not expect startup to update
or delete it.
