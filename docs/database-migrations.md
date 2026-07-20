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
made available to application repositories, then transactionally recovers any
jobs left `starting` or `running` by the prior desktop process.

Cargo watches the migration directory, so adding or editing a migration causes
the binary to be rebuilt with the current embedded migration set.

# Migration sequence

- `0001_database_bootstrap.sql` reserves the initial migration version without
  adding application-domain tables. It provides a durable, testable migration
  baseline.
- The core identity and channel schema is deliberately the subsequent
  `0002_core_identity_and_channels.sql` migration from task 004.
- `0003_transcript_sessions_and_jobs.sql` adds the canonical channel-event
  transcript, one membership-backed session per invited agent/channel pair,
  and durable agent jobs. It includes the partial execution-slot index that
  permits one `starting` or `running` job per session while retaining an
  unlimited FIFO queue.
- `0004_normalize_agent_user_models.sql` updates every `agent_users.model`
  value outside `gpt-5.6-luna`, `gpt-5.6-terra`, and `gpt-5.6-sol` to
  `gpt-5.6-terra`. It changes no schema, ID, membership, session, job, or
  transcript record; only the legacy model selection is replaced.
- `0005_direct_messages.sql` adds the one-agent-to-one-channel direct-message
  mapping, requires its matching durable session, and rejects any additional
  agent membership in a mapped direct message.
- `0006_optional_direct_message_working_directory.sql` rebuilds `channels`
  without the directory `NOT NULL` constraint so a direct message may begin as
  a general conversation; non-null directory values retain the canonical-path
  storage guard. SQLite must disable foreign-key enforcement for this parent
  table rebuild, so the database initializer runs this one embedded script on
  a single connection outside SQLx 0.8.6's otherwise transactional SQLite
  migration runner, records the normal SQLx checksum afterward, and verifies
  the complete embedded migration set.

Migration versions are ordered and never reused after release. A migrated
database records each embedded migration once; rerunning initialization is
idempotent. Recovery does not replay work: it marks active prior-process jobs
`interrupted`, records one compact `turn_interrupted` event per job, marks the
associated sessions `failed`, and leaves queued jobs untouched for explicit
retry. Only after that transaction commits does initialization return the
recovered records to Tauri setup, which best-effort emits the normal durable
event, job, and session notifications. Recovery never wakes a worker.

The 0004 model normalization is intentionally one-way. Application rollback
can restore earlier code but cannot recover an individual pre-normalization
model value without a database backup. The migration runs before repositories
and prepared-turn validation consume durable agent profiles, keeping existing
profiles compatible with the current closed model catalogue.

# Schema validation boundaries

The core identity and channel migration validates UUID text as lowercase
hyphenated `8-4-4-4-12` hexadecimal values. The canonical database timestamp
representation is the format emitted by SQLx 0.8's typed
`chrono::DateTime<Utc>` SQLite bind: `YYYY-MM-DDTHH:MM:SS+00:00`, with an
optional nonzero `3`, `6`, or `9`-digit fractional part before `+00:00`.
SQLite checks Gregorian calendar validity, including leap years, rather than
relying on its permissive date conversion; it also permits Chrono's `:60`
leap-second representation.

V1 persists years `0000` through `9999` inclusive. The domain `Timestamp`
wrapper enforces that range when timestamps enter command or repository APIs,
because Chrono itself also permits extended signed years outside this schema
range. Frontend DTO Serde remains Chrono's UTC representation, which uses `Z`
instead of the database's `+00:00` suffix; repositories bind the contained
`DateTime<Utc>` directly so SQLx owns the storage formatting.

The transcript and job migration applies that same UUID and timestamp contract
to every new identifier and lifecycle timestamp. Its JSON columns use SQLite's
`json_valid` check for text storage only; Rust validates the closed,
application-specific channel-event and sanitized-failure payload types before
they are written.

The non-null `channels.working_directory` constraint is only a
platform-neutral syntactic storage guard. It accepts normalized-looking POSIX
absolute paths and the verbatim drive and UNC path forms that
`std::fs::canonicalize` emits on Windows, while rejecting relative paths and
obvious `.` and `..` segments. A null value is reserved for a direct message
without a selected project context; workspace channels persist either a
user-selected canonical path or Swack's generated app-owned directory. SQL
cannot establish that a non-null path exists, is a directory, has been
canonicalized by the filesystem, or does not traverse a symlink. The
channel-creation service must perform those filesystem checks before storing a
channel.

# Related documents

- [Backend test database helper](./backend-test-database.md) - Temporary
  databases use this same embedded migration sequence.
- [Definitions](./definitions.md) - Shared backend domain terminology.
