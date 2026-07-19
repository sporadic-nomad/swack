---
type: Decision
title: Typed Tauri commands and live-event delivery
description: Swack exposes typed commands with stable errors and emits durable state only after commit while treating agent text deltas as transient.
tags: [backend, tauri, commands, events]
timestamp: 2026-07-19T00:00:00Z
---

# Decision

The frontend reaches the backend through typed Tauri commands and typed Tauri
event envelopes. There is no generic process-execution command. Each handler
deserializes its request type, reads managed application state, delegates once,
and returns a typed response.

# Command results

Every command returns either its response DTO or the serialized `AppError`
shape:

```json
{
  "code": "unavailable",
  "message": "Codex is currently unavailable."
}
```

`code` is a finite, snake-case application error category and `message` is an
application-owned safe string. Database, filesystem, process, and provider
diagnostics never cross this boundary.

The initial commands use empty, unknown-field-rejecting request objects:

- `get_codex_availability` returns the in-memory availability snapshot without
  starting a process.
- `recheck_codex_availability` repeats only the fixed Codex availability
  check; it does not accept an executable path or arguments and does not alter
  durable records.

## Immutable agent-user commands

The V1 agent-user command surface has exactly two operations:

- `create_agent_user` accepts only `display_name`, `model`, and
  `instructions`. It removes surrounding Unicode whitespace, preserves all
  interior text, validates that each value remains nonblank, then assigns the
  UUID, UTC creation timestamp, and fixed `codex` provider in Rust. It requires
  current Codex availability before the repository write.
- `list_agent_users` accepts an empty request and returns persisted agent users
  in creation-time order with UUID tie-breaking. It remains available while
  Codex is unavailable because it is read-only.

Both requests reject unknown fields, so the frontend cannot inject provider,
identity, or timestamp values. V1 intentionally exposes no agent-user edit or
delete command.

# Live events

`src-tauri/src/events.rs` is the single Rust source of truth for these names
and their serialized envelopes:

| Event name | Envelope | Delivery rule |
| --- | --- | --- |
| `channel-event-created` | `ChannelEventCreatedEvent` containing a durable `ChannelEvent` | Emit only after its database transaction commits. |
| `agent-job-updated` | `AgentJobUpdatedEvent` containing its channel ID and durable `AgentJob` | Emit only after its database transaction commits. |
| `agent-session-updated` | `AgentSessionUpdatedEvent` containing a durable `AgentSession` | Emit only after its database transaction commits. |
| `agent-output` | `AgentOutputEvent` containing a channel ID, session ID, and text delta | Transient only; never persist or replay it. |

The events helper provides explicitly named post-commit functions for durable
notifications. Emission is best-effort: once a database transaction has
committed, an event-delivery failure is safely logged with only the stable event
name, its payload is not logged, and the command must still report the durable
operation as successful. The helpers return a local `FrontendEventEmission`
receipt (`Emitted` or `Dropped`) for telemetry and tests, but callers must not
turn `Dropped` into an `AppError`, retry the committed transaction, or otherwise
alter its result.

`agent-output` follows the same best-effort rule. A failed transient delta is
simply dropped: it is not persisted, replayed, retried as a durable event, or
reported as a command failure. Listeners that reconnect or restart reload the
canonical SQLite transcript and durable job/session state; they must discard
any prior `agent-output` deltas.

# Related documents

- [Launch-scoped Codex availability](./codex-availability.md) - Fixed CLI
  discovery and the recheck state managed by the initial commands.
- [Backend implementation plan](../BACKEND_IMPLEMENTATION_PLAN.md) - V1
  command responsibilities and event semantics.
