---
type: Decision
title: Embedded SQLite migrations
description: Ordered SQLx migrations are compiled into Swack and run before repositories access SQLite.
tags: [backend, sqlite, migrations]
timestamp: 2026-07-19T00:00:00Z
---

# Decision

SQLite migrations live in `src-tauri/migrations/` and are embedded in the
desktop binary with SQLx. Database initialization runs them before the pool is
made available to application repositories.

Cargo watches the migration directory, so adding or editing a migration causes
the binary to be rebuilt with the current embedded migration set.

# Migration sequence

- `0001_database_bootstrap.sql` reserves the initial migration version without
  adding application-domain tables. It provides a durable, testable migration
  baseline.
- The core identity and channel schema is deliberately the subsequent
  `0002_core_identity_and_channels.sql` migration from task 004.

Migration versions are ordered and never reused after release. A migrated
database records each embedded migration once; rerunning initialization is
idempotent.

# Related documents

- [Backend test database helper](./backend-test-database.md) - Temporary
  databases use this same embedded migration sequence.
- [Definitions](./definitions.md) - Shared backend domain terminology.
