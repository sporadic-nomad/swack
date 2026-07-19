---
type: Decision
title: SQLite repository layer
description: Swack keeps durable agent, channel, invitation, transcript, session, and job SQL inside one Rust repository boundary.
tags: [backend, sqlite, repositories]
timestamp: 2026-07-19T00:00:00Z
---

# Decision

All application-owned SQL belongs in `src-tauri/src/repositories.rs` (or a
future focused repository submodule). Commands, services, runtime workers, and
the Codex adapter compose typed repository calls instead of issuing their own
database queries.

# Initial repository contract

The repository can insert and list immutable global agent users, create and
list channels with complete invited-agent summaries, and invite an existing
agent user to an existing channel. Channel and member lists use stable creation
or invitation time order with UUID tie-breakers.

An invitation is one transaction: it verifies the agent user and channel,
inserts the immutable membership, and creates the matching idle agent session
with a delivery cursor of zero. It has no runtime or Codex-process side effect.
If session creation fails, the membership is rolled back. Duplicate invitations
return the stable conflict application error.

Channel insertion takes a `CanonicalWorkingDirectory` value rather than a raw
frontend request string. The future channel service owns filesystem existence,
directory, and canonicalization checks before it constructs that repository
input.

# Related documents

- [Embedded SQLite migrations](./database-migrations.md) - The schema and
  storage validation used by repository queries.
- [Backend test database helper](./backend-test-database.md) - Isolated,
  migrated SQLite instances for repository tests.
