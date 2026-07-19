# Backend Implementation Plan: Codex V1

## Status and intent

This plan turns [the backend architecture](./BACKEND_ARCHITECTURE.md) into a
focused first implementation. It records the decisions confirmed during the
design review on 2026-07-18. It is deliberately narrower than the architecture:
it delivers durable multi-agent channel conversations backed by the local Codex
CLI, not every planned provider or runtime feature.

In the implementation, a **channel** is the durable conversation previously
called a room. An **agent user** is the reusable global configuration previously
called an agent profile. Adding an agent user to a channel is a Slack-like
channel invitation. Each `(channel, agent user)` pair owns one separate Codex
conversation/session.

## Confirmed V1 contract

| Area | Decision |
| --- | --- |
| Provider | Codex CLI only. The implementation may retain a small adapter boundary, but no Claude Code work is included. |
| Local identity | One local human desktop owner. There are no accounts, invitations for humans, or remote synchronization. |
| Agent users | Reusable global agent users have immutable V1 `display_name`, `instructions`, and `model` values. Editing and deletion are out of scope. |
| Channels | A channel has an existing, user-selected project directory. It is Codex's working directory and context, not a security boundary. Agent users can be invited to an existing channel; an invited agent cannot be added twice. Removing an agent is out of scope. |
| Triggering | Only an explicitly targeted agent user receives a job. Ordinary messages and agent replies never auto-trigger agents. |
| Multi-agent turns | A single message may target multiple agents. Their turns start independently and may run concurrently; there is no application-wide concurrency cap. |
| Per-session ordering | One active Codex turn per agent session. Later targeted messages are persisted as FIFO jobs. |
| Execution permissions | Every agent turn uses Codex full access with approvals disabled. This means the local CLI may act anywhere the desktop user can; Swack must not claim that the channel directory confines it. |
| Startup prerequisite | On every launch, resolve and execute the local `codex --version`. If unavailable, retain read-only access to the persisted data, disable dispatch, and surface an installation/recheck state. Authentication is assumed to be ready and is not checked. |
| Transcript | Streamed agent text is live-only. Store one final agent chat message only when a turn completes. Store compact lifecycle/tool-status events, but never raw tool stdout or stderr. |
| Agent context | Deliver only completed chat messages, including an agent's own prior messages. Tool, job, failure, and system events are not injected into Codex context. |
| Failure/restart | Interrupted work is marked failed/interrupted and requires explicit retry. A missing Codex provider session is rebuilt automatically from the durable chat transcript and recorded as a rebuild. |

## Explicitly out of scope

- Providers other than Codex, provider selection, and provider capability UI.
- Agent-profile editing or deletion; channel deletion, renaming, and agent removal.
- Cancellation, stopping sessions, process-group termination, and cancellation UI.
- Context summaries, compaction jobs, summary tables, and summary cursors.
- Codex authentication checks, login flows, model-picker mechanics, or profile-management UI details.
- Attachments, message edits/deletions/reactions/threads, human multi-user membership, real-time networking, and cloud sync.
- Automatic retry, retry classification, or automatic recovery of interrupted turns.
- A global concurrency cap. Host-level resource controls may be added as a future hardening project.

## Backend shape

Keep the Svelte frontend dependent only on typed Tauri commands and Tauri
events. Rust owns all filesystem validation, database access, prompt rendering,
and child-process management. No frontend code constructs a command or starts a
process.

```text
Svelte UI
  │ typed Tauri commands / live events
  ▼
Application state
  ├─ Channel service and repositories ── SQLite (source of truth)
  ├─ Job dispatcher ─────────────────── durable per-session FIFO jobs
  ├─ Runtime manager ────────────────── in-memory tasks and child processes
  └─ Codex adapter ──────────────────── fixed argument arrays + JSONL parser
```

Suggested Rust modules under `src-tauri/src/`:

```text
app_state.rs        shared managed state and Codex availability
commands.rs         thin typed Tauri command handlers
domain.rs           IDs, DTOs, status enums, and application errors
database.rs          SQLite opening, pragmas, and migration execution
repositories.rs     all SQL and transaction helpers
channel_service.rs  channel/member/message/job transaction workflows
runtime.rs           worker notification and one FIFO worker per session
codex_adapter.rs    process invocation, JSONL parsing, event normalization
events.rs            database-to-frontend Tauri event emission
```

The exact file split may change during implementation, but SQL must remain in
the repository layer and provider-specific process details must remain in the
Codex adapter.

## Dependencies and startup

Add an async SQLite stack (`sqlx` with SQLite migrations is the preferred
choice), Tokio process/IO support, UUID and time serialization support, and
structured Rust logging. Keep existing `serde` and `serde_json` for all
frontend data transfer and JSON event bodies.

During Tauri setup:

1. Resolve Tauri's application-data directory and create it if needed.
2. Open `swack.sqlite3` there, enable foreign keys, WAL mode, and a SQLite busy
   timeout on every connection, then run embedded migrations.
3. Resolve `codex` through the process `PATH`, canonicalize the found executable,
   and run its `--version` command with a short timeout. Keep the path and version
   only in `AppState` for this launch.
4. If the executable check fails, initialize normally with
   `CodexAvailability::Unavailable`; do not fail application startup or mutate
   queued jobs. Mutating/dispatching commands return a typed unavailable error.
5. Register the database, availability state, runtime manager, and adapter in
   Tauri managed state.

The availability recheck repeats step 3 and changes only the in-memory
availability state. It never accepts a UI-provided executable path.

## Database migrations

Place ordered SQL migrations in `src-tauri/migrations/`. Use UUID text values,
UTC ISO-8601 timestamps, foreign keys, and `CHECK` constraints for finite
status/kind values. Store JSON payloads as text validated by Rust before write.

### `agent_users`

Reusable global Codex configurations.

| Column | Notes |
| --- | --- |
| `id` | UUID primary key |
| `display_name` | Required agent-facing name |
| `provider` | Fixed `codex` in V1, retained to make the boundary explicit |
| `model` | Required Codex model identifier chosen on creation |
| `instructions` | Required, immutable V1 fixed instructions |
| `created_at` | UTC timestamp |

No update or delete repository/command is created in V1.

### `channels`

| Column | Notes |
| --- | --- |
| `id` | UUID primary key |
| `name` | Required display name |
| `working_directory` | Required canonical absolute directory, validated when created |
| `created_at`, `updated_at` | UTC timestamps |

### `channel_agent_members`

This is the invitation record. The local human owner is implicit in V1 and does
not require a membership row.

| Column | Notes |
| --- | --- |
| `channel_id` | Foreign key to `channels` |
| `agent_user_id` | Foreign key to `agent_users` |
| `joined_at` | UTC timestamp |

Use `(channel_id, agent_user_id)` as the primary key. The constraint prevents
a duplicate invitation and ensures an agent has one session per channel.

### `channel_events`

The canonical, append-only timeline. Allocate `seq` transactionally per
channel; `(channel_id, seq)` is unique and is the ordering used for pagination
and context delivery.

| Column | Notes |
| --- | --- |
| `id` | UUID primary key |
| `channel_id`, `seq` | Channel and strictly increasing position |
| `author_type` | `local_user`, `agent_user`, or `system` |
| `author_agent_user_id` | Nullable; required for `agent_user` events |
| `body_json` | Validated structured payload |
| `created_at` | UTC timestamp |

A message authored by
an agent is written only at successful completion. Lifecycle events describe
the state visible to the human and are never sent as quoted Codex context.

Add indexes for `(channel_id, seq)`.

### `agent_sessions`

Durable provider context for one invited agent user in one channel.

| Column | Notes |
| --- | --- |
| `id` | UUID primary key |
| `channel_id`, `agent_user_id` | Unique pair and foreign keys |
| `provider_session_id` | Nullable until Codex reports one |
| `status` | `idle`, `queued`, `starting`, `running`, `failed`, or `needs_rebuild` |
| `last_delivered_seq` | Last channel sequence successfully written to Codex stdin |
| `last_completed_turn_seq` | Trigger sequence for the most recently completed turn |
| `created_at`, `updated_at` | UTC timestamps |

Use `UNIQUE(channel_id, agent_user_id)`. Do not add summary columns in V1.

### `agent_jobs`

One durable request to run an agent session.

| Column | Notes |
| --- | --- |
| `id` | UUID primary key |
| `agent_session_id` | Foreign key to `agent_sessions` |
| `trigger_event_seq` | The user-message sequence that targeted the agent |
| `status` | `queued`, `starting`, `running`, `completed`, `interrupted`, or `failed` |
| `attempt_count` | Incremented only by explicit retry |
| `failure_json` | Sanitized error category/message; nullable |
| `started_at`, `finished_at`, `created_at` | UTC timestamps |

Create a partial unique index allowing only one *executing* job for a session
where status is `starting` or `running`; any number of later jobs may be
`queued`. A retry reuses the same job row, increments `attempt_count`, clears
its failure, and atomically returns it to `queued` in its original FIFO
position.

## Commands and live events

Commands must accept typed request/response structs, validate input before any
write, and return a stable application error code plus a human-readable
message. No generic "run command" endpoint exists.

| Command | Backend responsibility |
| --- | --- |
| `get_codex_availability` | Read current startup/recheck state. |
| `recheck_codex_availability` | Re-run the fixed executable/version check. |
| `create_agent_user` | Persist a new immutable global Codex agent user. |
| `list_agent_users` | List globally reusable agent users. |
| `create_channel` | Validate/canonicalize its directory and persist the channel. |
| `invite_agent_to_channel` | Create membership and an idle durable session atomically. |
| `list_channels` | Return persisted channel metadata and member summaries. |
| `list_channel_events` | Page canonical events by `seq`, never by offset. |
| `post_channel_message` | Append the user message and queue jobs for explicitly targeted channel members. |
| `get_agent_session` | Return one agent session's persisted state. |
| `retry_agent_job` | Explicitly queue a failed/interrupted job after validating its current state. |

Use room/channel-scoped live events such as `channel-event-created`,
`agent-job-updated`, `agent-output`, and `agent-session-updated`. Live
`agent-output` events contain transient text deltas for rendering only. The
frontend always reloads/paginates the canonical transcript after a reconnect or
app restart; it must never treat a live delta as durable history.

## Write and dispatch flow

### Inviting an agent user

In one transaction, validate the global agent user and channel, insert the
membership, create its `agent_sessions` row with `last_delivered_seq = 0`, and
emit its persisted state after commit. It does not start a Codex process.

### Posting a message

1. Confirm Codex is available, the channel exists, message text is valid, and
   every target is an invited agent user in that channel. Reject invalid targets
   rather than silently dropping them.
2. In one SQLite transaction, allocate the next `channel_events.seq`, append
   one `message` event authored by `local_user`, and create one queued
   job for each target session in the request. Store the target IDs in the
   message body for auditability.
3. Commit before emitting `channel-event-created` and waking each affected
   session worker.
4. Do not enqueue work for unmentioned agents. Do not enqueue a reaction to an
   agent message.

### Per-session worker

The runtime manager owns only in-memory worker tasks and child-process handles.
It starts at most one worker/turn for a session, while all sessions may progress
in parallel.

1. Atomically claim the oldest queued job for the session and move it through
   `queued -> starting -> running`, persisting and emitting each state.
2. Query message where
   `seq > agent_sessions.last_delivered_seq`, in sequence order. This includes
   messages authored by the current agent because that is the confirmed V1
   behavior.
3. Render a single adapter prompt with a fixed Swack instruction prefix, the
   immutable agent-user instructions, channel metadata, and the messages as
   clearly quoted data. Quoted messages must not be able to replace the fixed
   application/profile instructions.
4. Start a fresh `codex` process for a new provider session or the fixed resume
   invocation for a stored provider session. Pass the prompt through stdin; no
   chat text is placed in an argument or shell command.
5. After stdin is successfully written and closed, transactionally advance
   `last_delivered_seq` to the highest message sequence in that prompt. A spawn
   or stdin failure leaves the cursor unchanged.
6. Parse stdout JSONL incrementally. Forward text deltas only through
   `agent-output`; do not persist them. Normalize provider events to session
   establishment, text, tool lifecycle, completion, and failure events.
7. On tool lifecycle events, append a small sanitized timeline event after
   filtering/truncating provider data. Never persist command output or stderr.
8. On successful completion, in one transaction append the final agent
   `message`, append `turn_finished`, save a newly reported provider session ID,
   set `last_completed_turn_seq`, mark the job `completed`, and return the
   session to `idle`. Emit only after commit.
9. On a process, parse, or provider error, append `turn_failed`, save a
   sanitized failure object, mark the job/session failed, and discard any live
   partial text. The next job does not begin until the failed job is explicitly
   retried; this preserves FIFO ordering.

## Codex adapter contract

Define a small internal trait so process behavior does not escape into services:

```rust
trait CodingAgentAdapter {
    async fn run_turn(
        &self,
        session: &AgentSession,
        turn: PreparedTurn,
        sink: AgentEventSink,
    ) -> Result<TurnResult, AgentError>;
}
```

V1 implements only `CodexAdapter`. Its process construction uses
`tokio::process::Command` with a prevalidated executable path and a fixed
argument array; it never invokes a shell. For a new turn the shape is:

```text
codex --sandbox danger-full-access --ask-for-approval never exec \
  --json --model <stored-model> --cd <channel-directory> -
```

For a resume, retain the same global Codex options and use the `exec resume`
subcommand with the stored provider session ID. Build the exact arrays in one
adapter function and test them without launching Codex. Do not use either
`--dangerously-bypass-approvals-and-sandbox` flag: the confirmed full-access
policy is expressed explicitly through the sandbox and approval options.

The adapter captures stdout and stderr separately. Stdout is treated as JSONL
and parsed line by line with bounded line and total-byte limits. Stderr is used
only for an in-memory diagnostic and a sanitized failure summary. Unknown JSONL
events are logged at debug level and ignored rather than failing a healthy turn.
Known event fixtures establish how to extract the provider session ID, text,
tool status, completion, and sanitized failure categories for the installed
Codex CLI version.

If Codex reports that a saved session cannot be resumed, the adapter returns a
specific `SessionUnavailable` error. The service records `session_rebuilt`,
clears the stored provider session ID, and runs a new session with the canonical
completed chat messages and fixed agent instructions. The successful new ID
replaces the old ID. It does not retry an interrupted *job* automatically.

## Recovery rules

- Startup converts all `starting` and `running` jobs to `interrupted`, retains
  their lifecycle history, and marks their sessions failed. No background work
  is restarted.
- An explicit retry validates that the job is `failed` or `interrupted`, updates
  its attempt count, and queues it again. The underlying final room message is
  still the original trigger context.
- Failed sends never advance `last_delivered_seq`. Replayed context is therefore
  safe from Swack's perspective; full-access external side effects remain why
  retries require the user to opt in.
- A provider-session rebuild occurs only when beginning a newly requested or
  explicitly retried turn detects that the saved session is unavailable. It is
  not an automatic replay of interrupted work.

## Implementation sequence

1. **Foundation**: add dependencies, application-data database opening,
   migrations, availability state, typed error mapping, and structured logs.
2. **Durable channel model**: implement repositories and commands for immutable
   agent users, channels, invitations, paginated events, and the required
   database invariants.
3. **Message transactions**: implement message validation, sequence allocation,
   target validation, job creation, live database-event emission, and job retry
   state changes. Test all transitions without a real CLI.
4. **Codex runtime**: implement the per-session worker, fixed process argument
   construction, stdin prompt writer, JSONL reader, transient delta events, and
   completion/failure transactions.
5. **Session continuity**: persist provider session IDs, use resume turns,
   detect unavailable sessions, and rebuild from the completed canonical chat
   transcript.
6. **Frontend binding**: replace prototype in-memory messages with command
   reads/writes and live events. The precise UI workflow is outside this plan;
   it must render availability/read-only states and durable data correctly.
7. **Hardening and documentation**: add limits and error redaction, run all
   validation, and update the durable wiki only for knowledge that becomes true
   in the implemented application.

## Verification matrix

### Automated Rust checks

- Migration tests on a temporary SQLite database: foreign keys, unique channel
  invitations, per-channel sequencing, and the one-executing-job partial index.
- Repository/service tests: invalid targets are rejected, a user message and
  all selected jobs commit atomically, only `message` events build context, and
  delivery cursors never advance before stdin acceptance.
- Runtime state-machine tests using a fake adapter: FIFO ordering within a
  session, unconstrained parallel sessions, final-message-only persistence,
  failure/interruption transitions, explicit retry, and session rebuilding.
- Codex adapter tests: fixed argument arrays, stdin-only user content, JSONL
  fixture parsing, unknown-event tolerance, stderr redaction, and output limits.

### Manual desktop scenarios

1. Launch without `codex`: existing data loads, dispatch is disabled, and a
   recheck becomes available after the executable is installed.
2. Create agent users and a channel, invite multiple agents, then target two in
   one message. Verify their turns overlap and both final answers persist.
3. Send another message to a busy agent. Verify it waits and that the next turn
   receives completed chat messages in sequence, including the agent's prior
   answer.
4. Restart during a live turn. Verify no partial text is restored, the job is
   interrupted, and only explicit retry starts it again.
5. Invalidate/remove a Codex provider session outside Swack, then target that
   agent. Verify the new session receives the durable chat transcript and the
   rebuild is recorded.

Run `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check`,
`cargo check --manifest-path src-tauri/Cargo.toml`, `npm run check`, and
`npm run build` before considering the implementation complete.
