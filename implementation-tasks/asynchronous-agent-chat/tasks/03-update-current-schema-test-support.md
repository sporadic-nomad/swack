# T03 — Update current-schema database test support

**Status:** complete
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

## Completion note

2026-07-20: Raw-SQL fixtures now insert the required public role summary and
use current dual session cursors and coalesced-delivery columns. Integration
coverage asserts the complete first-run table set, named current indexes,
role-summary and delivery constraints, and preservation of existing data when
reopening a current database. The existing database-module test covers the
concurrent first-launch wait. Timestamp guards now reject nullable SQLite date
parse results and normalized invalid calendar values while accepting SQLx's
valid 3/6/9-digit fractional precision, including trailing zeroes.
