---
type: Decision
title: Typed Tauri commands and live-event delivery
description: Swack exposes typed commands with stable errors and emits durable state only after commit while treating agent text deltas as transient.
tags: [backend, tauri, commands, events]
timestamp: 2026-07-21T00:00:00Z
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

## Agent-user commands

The agent-user command surface has five operations:

- `create_agent_user` accepts only `display_name`, `model`, `role_summary`,
  and `instructions`. It removes surrounding Unicode whitespace, preserves all
  interior text, validates that each value remains nonblank, and accepts the
  model only when it is exactly `gpt-5.6-luna`, `gpt-5.6-terra`, or
  `gpt-5.6-sol`. Rust then assigns the UUID, UTC creation timestamp, and fixed
  `codex` provider. This profile write is intentionally allowed while
  Codex is unavailable: it does not start Codex or create a channel membership,
  session, job, or frontend event. V1 bounds display names and public role
  summaries to 160 UTF-8 bytes, model identifiers to 256 bytes, and
  instructions to 32 KiB before either persistence or prompt rendering.
  Unsupported or malformed models return the existing safe `validation` error
  and do not write a row. The short `role_summary` is the public
  coordination-oriented value included in channel participant summaries;
  detailed `instructions` are omitted from every frontend-facing create or
  list response and reserved for that agent's provider-session setup.
- `list_agent_users` accepts an empty request and returns public summaries in
  creation-time order with UUID tie-breaking. It remains available while Codex
  is unavailable because it is read-only.
- `get_agent_user_instructions` accepts one active agent-user ID and returns
  only that profile's private instructions to the focused local editor. It is
  the sole read command that exposes this text to the desktop; the create and
  list responses, channel summaries, participant directories, transcript
  reads, and frontend events continue to omit it.
- `update_agent_user_instructions` accepts one active agent-user ID and its
  replacement text. It applies the same Unicode-trimming, nonblank, and 32 KiB
  validation as creation, remains available while Codex is unavailable, and
  changes no membership, job, session, or frontend event. An existing provider
  session retains the instructions from its bootstrap; a new provider session
  reads the saved replacement.
- `delete_agent_user` accepts an agent-user ID and deactivates that profile
  without rewriting its history. It remains available while Codex is
  unavailable. In one immediate SQLite transaction it converts every queued,
  starting, or running turn for that agent to `interrupted`, records the
  corresponding system events, marks affected sessions `failed`, appends
  `member_left` records, and queues roster-refresh deliveries for remaining
  participants. After commit, the command cancels and reaps matching workers
  and provider processes, then best-effort emits the committed event, job, and
  session envelopes and wakes those recipient sessions.

All requests reject unknown fields, so the frontend cannot inject provider,
identity, timestamp, or other server-owned profile data. Only the private
instructions field is editable; public identity, model, and role summary stay
immutable.

## Channel commands

The V1 channel command surface has exactly these operations:

- `create_channel` accepts a nonblank `name` and an optional existing absolute
  `working_directory`. Rust verifies and canonicalizes a selected path. The
  current creation dialog always omits the optional path, so Rust creates a
  unique folder for the assigned channel UUID under Swack's durable
  application-data directory and persists its canonical path. V1 bounds and
  normalizes the name before any filesystem work, and bounds incoming path text
  to 32 KiB before filesystem work. It requires Codex availability before its
  write.
- `delete_channel` accepts only a workspace `channel_id` and permanently
  removes that channel's events, jobs, sessions, and invitations in one
  transaction. It first cancels and reaps every active channel worker and
  provider process, then removes jobs regardless of their durable state. It
  remains available while Codex is unavailable because it never starts or
  wakes a runtime worker. Direct messages are rejected without interrupting
  their private turns.
- `list_channels` accepts an empty request and returns one consistent SQLite
  snapshot of each persisted channel with every invited agent's identity and
  current durable session summary, plus direct-message summaries separately.
  It remains readable while Codex is unavailable.
- `get_channel_unread_count` accepts a channel ID and a device-local
  `after_seq` read cursor, then returns the number of agent-authored messages
  after that sequence. The cursor remains frontend-owned because a shared
  channel has no shared local-user read state; the command reads only the
  canonical SQLite transcript and remains available while Codex is unavailable.
- `invite_agent_to_channel` accepts typed channel and agent-user UUIDs. It
  atomically creates the membership and session, a `member_joined` event, the
  joining session's queued bootstrap delivery, and roster-refresh deliveries
  for active existing members only when the channel has a local-user message.
  Otherwise it leaves the new and existing sessions idle until that first post.
  It rejects unknown IDs and duplicate invitations through stable errors and
  requires Codex availability before writing. The service emits and wakes only
  after commit; it does not start Codex in the command handler.
- `create_direct_message` accepts an agent-user UUID and an optional existing
  absolute working directory. It atomically creates the agent's one private
  channel, matching membership and idle session, and `member_joined` event, or
  returns that agent's existing direct message. The user must post before its
  first delivery is queued. A missing directory represents a general
  conversation and uses Swack's neutral app-data directory as the child process
  working directory. It requires Codex availability before writing; the service
  wakes its recipient only after eligible work commits and does not start Codex
  in the command handler.
- `set_direct_message_working_directory` accepts a direct-message channel UUID
  and an optional existing absolute working directory. It verifies and stores
  the canonical path (or clears the context for a general conversation) in one
  immediate transaction and returns the updated channel. Workspace channels
  are rejected. This configuration write remains available while Codex is
  unavailable, emits no event, and does not wake or interrupt a runtime worker.

The offline write exceptions are limited to profile persistence and private
instruction updates, agent deletion, workspace-channel deletion, and
direct-message working-context updates. Channel creation, direct-message
creation, invitation, message posting, and job retry retain their
Codex-availability gates because they create or operate runnable channel state.

The frontend must describe a selected direct-message working directory as
**Codex's working context, not a sandbox or security boundary**. Codex is
launched with the desktop user's configured full access, so choosing a directory
does not confine what the agent can read or change. Workspace channels always
receive an app-managed directory; direct messages may omit one. V1 intentionally
has no channel rename or direct-message deletion command.

## Message-post command

`post_channel_message` accepts only a typed `channel_id`, `text`, and explicit
`addressed_agent_user_ids`. The frontend resolves composer `@Display name`
mentions into that ID list before dispatch; the service treats the typed list
as authoritative and never parses message text. It checks Codex availability
before any other validation. The service removes surrounding Unicode whitespace
from text, preserves interior text, and rejects an empty result. Duplicate
addressed IDs are rejected rather than silently normalized, so the audit record
always reflects the accepted request exactly.

In one SQLite transaction it validates the channel and every addressed
invitation, appends a `local_user` `message` event containing the typed
addressed-ID list, and coalesces delivery for every active channel session.
An empty addressed list is valid and creates no reply obligation, but does not
narrow that channel-wide delivery snapshot. Unknown or non-invited addresses
roll back the whole request; the service never infers addresses from message
text or enqueues work in response to an agent message.

When the channel is a direct message, the addressed list must contain exactly
its mapped agent user. This prevents human-only and wrong-agent direct-message
writes even when the frontend is malformed.

After that transaction commits, the channel service's post-commit collector
best-effort emits the durable channel-event and job-update envelopes and
notifies each affected runtime session. The notification boundary does not
start a Codex process itself.

## Explicit job retry

`retry_agent_job` accepts only a typed `job_id`. It checks Codex availability
before reading SQLite, so unavailable Codex leaves durable jobs and sessions
unchanged. A job can be retried only when its durable state is `failed` or
`interrupted`; all other states return the stable conflict error. Retry reuses
the same row, increments `attempt_count`, clears its safe failure and lifecycle
timestamps, preserves its delivery high-water, causes, deadline, and FIFO
order, and returns it and its session as `queued`.

The current schema permits only one queued job for a session. If a failed or
interrupted job already has a queued follow-up from activity received during
its earlier run, requeueing the older job returns the same safe conflict error.
The service does not let the follow-up run past the failed session. This known
queue-model limitation is tracked by T36.

The returned job exposes its `delivery_through_seq`, `delivery_reasons`,
optional `bootstrap_history_through_seq`, and `eligible_at` deadline. The
returned session exposes both `last_delivered_message_seq` and
`last_processed_activity_seq`; clients must not expect the removed
`trigger_event_seq` field.

After that transaction commits, the channel service's post-commit collector
best-effort emits the job and session update envelopes and notifies only the
retried job's session. The notifier does not itself construct or replay a Codex
process.

## Transcript and session read commands

`list_channels` keeps ordinary channel and direct-message summaries separate
so the UI can render private conversations without duplicating their backing
channels in workspace navigation.

`list_channel_events` accepts a channel ID and a keyset page request. It
returns canonical persisted events, active invited-member summaries containing
the trusted agent identity and session summary needed for controls, and a
separate public historical-agent directory. The historical directory retains
the immutable display name and role for deactivated agents so saved authors and
resolved `@` mentions remain readable without treating those agents as active
participants. Neither directory exposes persona instructions. The command
never returns transient `agent-output` deltas or reconstructs identities from
event payloads. The page's `cursor` is an event sequence, not an offset:

- The default `before` direction returns newest-first events strictly before a
  supplied cursor; with no cursor it starts at the latest event.
- The `after` direction returns oldest-first events strictly after a supplied
  cursor.
- A page defaults to 50 events and accepts at most 100. A response reports
  `has_more` and supplies the last returned sequence as `next_cursor` when a
  continuation exists.

The command validates the channel even when it has no events, so an empty
persisted transcript returns an empty page while an unknown channel returns the
stable `not_found` error. It remains available while Codex is unavailable.

`get_agent_session` accepts the explicit `(channel_id, agent_user_id)` pair for
one invitation and returns its durable session state. This pairing prevents a
global agent identity from being resolved in the wrong channel. It too is a
read-only SQLite command and remains available when Codex is unavailable.
Its session DTO includes the distinct message-delivery and activity-processing
cursors so clients can reconcile membership-only activity without treating it
as a chat message.

# Live events

`src-tauri/src/events.rs` is the single Rust source of truth for these names
and their serialized envelopes. `ChannelService` collects the canonical DTOs
as it performs a transaction, then delivers them through the injectable
`FrontendEventEmitter` only after a successful commit:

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
reported as a command failure. A frontend listener treats every durable event
as a reconciliation hint rather than an authority to create or alter history.
On reconnect or restart it must call the transcript and session read commands,
merge the canonical SQLite results by sequence/ID, and discard every prior
`agent-output` delta.

# Related documents

- [Launch-scoped Codex availability](./codex-availability.md) - Fixed CLI
  discovery and the recheck state managed by the initial commands.
- [SQLite repository layer](./repository-layer.md) - Atomic channel invitation
  and coalesced-delivery persistence semantics.
- [Durable direct messages](./direct-messages.md) - Private one-agent channel
  creation and forced target semantics.
- [Backend implementation plan](../BACKEND_IMPLEMENTATION_PLAN.md) - V1
  command responsibilities and event semantics.

## Asynchronous delivery notifications

Post, invite, direct-message creation, retry, and agent deactivation delegate
to services that collect durable event, job, and session changes. Commands do
not issue SQL or make lifecycle decisions. After the owning transaction
commits, services emit canonical reconciliation records and deduplicate worker
wakes by recipient session. Runtime terminal work follows the same order:
commit, publish, then wake true downstream recipients.
