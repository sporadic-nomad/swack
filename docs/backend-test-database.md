---
type: Decision
title: Backend test database helper
description: Location and isolation rules for SQLite helpers used by Rust backend tests.
tags: [backend, testing, sqlite]
timestamp: 2026-07-19T00:00:00Z
---

# Decision

Shared Rust integration-test helpers that create a bootstrapped SQLite database
belong in `src-tauri/tests/support/database.rs`. Each integration test that
needs it imports the support module locally.

# Constraints

- The helper must create a unique temporary database for each test and remove
  it through the test's temporary-directory lifecycle.
- It must use the same first-run schema bootstrap as production startup.
- It must create the database file at a previously missing temporary path;
  reopening that path exercises the existing-current-database path without
  replaying the schema.
- It must never resolve Tauri application-data directories or use
  `swack.sqlite3`, so tests cannot read or mutate a user's local data.

# Related documents

- [Definitions](./definitions.md) - Shared backend terminology.
