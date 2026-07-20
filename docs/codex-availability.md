---
type: Decision
title: Launch-scoped Codex availability
description: Swack checks the fixed local Codex CLI through its launch PATH while preserving durable read access when it is unavailable.
tags: [backend, codex, availability, startup]
timestamp: 2026-07-19T00:00:00Z
---

# Decision

Swack treats Codex availability as launch-scoped, in-memory application state.
On startup it opens and migrates SQLite before it checks the local CLI, so an
unavailable CLI never prevents durable channel and transcript reads.

# Discovery and validation

The availability checker captures the desktop process's `PATH` at launch and
considers only a literal `codex` executable (or `codex.exe` on Windows) found
there. It canonicalizes that executable and invokes the fixed argument array
`["--version"]` without a shell. No Tauri command accepts an executable path or
additional provider arguments.

The version command has a short timeout, ignores stderr, and bounds and
validates the reported version before it reaches the frontend DTO. The only
unavailable reasons are `not_found`, `version_check_failed`, and
`version_check_timed_out`; process paths and diagnostics are not serialized or
persisted.

# Rechecks and operation gates

A recheck repeats the same captured-PATH discovery and fixed version check. It
updates only the in-memory `AppState`; it does not alter SQLite records,
including queued jobs.

Services that create runnable channel state or dispatch Codex must first use
the typed availability gate. When unavailable, the gate returns the stable
`unavailable` application error. Channel creation, invitations, message
posting, and job retry use that gate; list and transcript-read operations remain
allowed because they do not depend on the provider executable.

`create_agent_user` is the narrow exception. It validates and persists an
immutable profile without starting Codex or creating a membership, session, or
job, so it remains allowed while Codex is unavailable. Its model is restricted
to the release-managed catalogue `gpt-5.6-luna`, `gpt-5.6-terra`, and
`gpt-5.6-sol`. Availability checks intentionally verify only `codex --version`,
not that the installed CLI recognizes each catalogue value; an older available
CLI can therefore persist a profile but may fail later when a turn uses an
unsupported selected model.

# Related documents

- [Embedded SQLite migrations](./database-migrations.md) - Database startup
  and durable state rules.
- [SQLite repository layer](./repository-layer.md) - Read and write ownership
  for durable channel state.
- [Backend implementation plan](../BACKEND_IMPLEMENTATION_PLAN.md) - The V1
  startup and command contract.
