# Backend Architecture Plan: Durable Multi-Agent Code Chat

## Purpose

Build the backend for Swack as a durable, local multi-agent chat system for
coding work. A chat room contains a user and one or more code-agent sessions.
The backend must:

- accept user chat messages as agent input;
- stream agent progress and final responses back into the room;
- maintain a separate, durable conversation context for every agent in a room;
- relay relevant messages between agents so each can follow the room;
- recover after the desktop app, CLI process, or machine restarts; and
- safely start and stop locally installed coding-agent CLIs.

The first implementation supports coding agents only. It should use a stable
internal adapter protocol so that Codex, Claude Code, and future code CLIs can
be added without changing the room or persistence model.

## Guiding Decisions

1. **The Swack database is the source of truth.**
   Agent CLI session files are useful provider state, but they are not the
   authoritative room history.
2. **Context is durable session state, not process state.**
   An operating-system process may be long-lived when a provider permits it,
   but all sessions must be resumable with a newly spawned process.
3. **Each room-agent pair has one independent agent context.**
   A Codex instance in `#api` is distinct from the same configured agent in
   `#frontend`. Do not share provider session IDs across rooms.
4. **One room event is stored once, then delivered to each agent at most once.**
   Per-agent delivery cursors make context propagation deterministic and
   restart-safe.
5. **The UI never executes a shell command.**
   It calls typed Tauri commands. The Rust backend owns executable discovery,
   fixed argument arrays, input serialization, and subprocess lifecycle.
6. **Use structured streams rather than terminal scraping.**
   Parse JSONL events where the CLI provides them. A PTY is a later fallback
   only for CLIs that cannot operate through pipes.

## System Overview

```text
Svelte chat UI
  │ Tauri commands / events
  ▼
Rust Application Service
  ├─ Room service          ── appends immutable room events
  ├─ Context dispatcher    ── delivers new events to target agent sessions
  ├─ Agent runtime manager ── queues turns and supervises CLI processes
  ├─ Provider adapters     ── Codex / Claude Code / future code CLIs
  └─ SQLite repositories   ── rooms, events, agent sessions, jobs, summaries
                                  │
                                  ▼
                          Local coding-agent CLI
                          stdin  ← input JSON/text
                          stdout → structured output events
                          stderr → diagnostics
```

## Core Domain Model

All data is local initially. Use SQLite with migrations, foreign keys, WAL
mode, and a single Rust repository layer.

### `rooms`

Represents one chat room.

- `id` (UUID)
- `name`
- `working_directory` (absolute, user-approved project directory)
- `created_at`, `updated_at`

Each room has one code workspace for its agents in the first release. Multiple
worktrees or per-agent workspaces can be introduced later without changing the
message model.

### `agents`

Represents a reusable configured coding-agent identity.

- `id` (UUID)
- `display_name`
- `provider` (`codex`, `claude_code`, later others)
- `model` (optional)
- `executable_path` (resolved absolute path)
- `configuration_json` (only safe adapter configuration; never credentials)
- `created_at`, `updated_at`

Examples of configuration are the allowed workspace, permission policy, model,
and fixed system instructions. Secrets remain in each CLI's normal keychain or
environment authentication path.

### `room_members`

Joins users and agents to rooms.

- `room_id`
- `member_type` (`user`, `agent`)
- `member_id`
- `role` (`owner`, `member`, `observer`)
- `joined_at`

### `room_events`

The append-only canonical transcript and audit log. This is the data that all
agents need to understand the room.

- `seq` (monotonic integer per room)
- `id` (UUID)
- `room_id`
- `author_type` (`user`, `agent`, `system`)
- `author_id`
- `kind` (`message`, `agent_delta`, `tool_status`, `turn_started`,
  `turn_finished`, `turn_failed`, `summary`)
- `body_json`
- `created_at`

Persist final messages and meaningful tool/status updates. Deltas may be
persisted in bounded batches or retained only in a short-lived stream, but the
final response and all state-changing events must be persisted.

### `agent_sessions`

Represents the durable context of one agent in one room.

- `id` (UUID)
- `room_id`
- `agent_id`
- `provider_session_id` (nullable until first successful turn)
- `status` (`idle`, `queued`, `running`, `failed`, `stopped`, `needs_repair`)
- `last_delivered_seq`
- `last_completed_turn_seq`
- `context_summary`
- `summary_through_seq`
- `created_at`, `updated_at`

Unique constraint: `(room_id, agent_id)`.

`last_delivered_seq` is the critical recovery cursor. It advances only after
the adapter has accepted the corresponding context input. It is not advanced
when process startup or stdin writing fails.

### `agent_jobs`

Represents a single requested agent turn, independently of the CLI process.

- `id` (UUID)
- `agent_session_id`
- `trigger_event_seq`
- `status` (`queued`, `starting`, `running`, `completed`, `cancelled`,
  `failed`)
- `attempt_count`
- `started_at`, `finished_at`
- `failure_json`

Unique constraint: one active job per `agent_session_id`.

## Context and Message Flow

### Posting a user message

1. The UI invokes `post_room_message(room_id, text, mentioned_agent_ids)`.
2. The room service validates membership and appends a `room_events.message`.
3. The dispatcher chooses target agents:
   - initially, explicitly mentioned agents and a room-configured default agent;
   - later, support opt-in autonomous routing without changing persistence.
4. The dispatcher creates an `agent_job` for each target agent session.
5. The runtime manager runs one job at a time per session.

### Building an agent turn

Before executing a job, the dispatcher loads all canonical events with
`seq > last_delivered_seq` for that session. The provider adapter receives a
standard turn envelope:

```json
{
  "room": { "id": "…", "name": "project-alpha", "workspace": "/project" },
  "agent": { "name": "Codex", "instructions": "…" },
  "context": {
    "summary": "…",
    "events": ["new room messages and status events"]
  },
  "request": { "trigger_event_seq": 42 }
}
```

The adapter converts this envelope into the provider's safe input format. It
must label historical content as quoted room context; it must not allow a room
message to override the agent's fixed application instructions.

After successful input acceptance, update `last_delivered_seq` transactionally.
When the CLI emits output, write it as room events and forward it to the UI.

### Agent-to-agent awareness

An agent's final response is appended to `room_events` like any other message.
It becomes unseen context for other agents. Do **not** automatically invoke
every other agent in response; that creates feedback loops. Agents see these
messages on their next explicitly triggered turn, or when a future routing
policy deliberately starts one.

This gives every agent a consistent room view without producing accidental
agent-to-agent conversations.

## Provider Adapter Contract

Keep provider-specific process and event details behind a Rust trait such as:

```rust
trait CodingAgentAdapter {
    fn provider(&self) -> Provider;
    async fn start_or_resume(
        &self,
        session: &AgentSession,
        turn: AgentTurn,
        sink: AgentEventSink,
    ) -> Result<TurnHandle, AgentError>;

    async fn cancel(&self, handle: &TurnHandle) -> Result<(), AgentError>;
}
```

The common `AgentEventSink` normalizes CLI output to:

- `SessionEstablished { provider_session_id }`
- `TextDelta { text }`
- `ToolStarted`, `ToolFinished`
- `Notice`, `Diagnostic`
- `TurnCompleted { final_text, usage }`
- `TurnFailed { reason, retryable }`

### First adapters

- **Codex:** start `codex exec --json` for the first turn and capture its
  thread/session identifier. For later turns, spawn `codex exec resume --json
  <provider-session-id>`. This is deliberately process-per-turn; the provider
  session maintains the conversation context.
- **Claude Code:** use its JSONL streaming input/output mode. It may keep a
  process alive while the app is running, but it must persist its session ID and
  use the resume route after restart or runtime failure.

Provider arguments are adapter-controlled. User chat content is sent through
stdin, never interpolated into a shell command.

## Runtime Manager

`AgentRuntimeManager` owns in-memory resources only:

- map of active `agent_session_id` to process handle and stdin writer;
- FIFO job queue per agent session;
- stdout and stderr reader tasks;
- cancellation and graceful shutdown handling;
- process-group termination after a timeout; and
- Tauri event emission for live UI updates.

All durable state transitions happen in SQLite before or alongside runtime
actions. On a crash, an in-memory process handle is expendable; an unfinished
`agent_job` is recovered from the database.

### Concurrency rules

- One active turn per `agent_session`.
- Different agents may run concurrently.
- A second user message for a busy agent is queued as a separate job.
- Never write a new turn to a provider while the adapter cannot guarantee safe
  ordering. Claude's provider queueing can be used later as an optimization,
  not as the common correctness mechanism.

## Restart and Failure Recovery

At application startup:

1. Mark `starting` and `running` jobs from the prior process as interrupted.
2. Preserve their partial room events for transparency.
3. Requeue only jobs whose adapter declares retry safe; otherwise mark them
   `failed` and provide a UI retry action.
4. Restore idle sessions from their stored provider session IDs.
5. If a provider cannot resume its session, create a replacement session with:
   the fixed agent instructions, stored context summary, and canonical events
   since `summary_through_seq`.

The provider session ID is an optimization for continuity, not the only copy of
context. The room event log plus summary always permits a controlled rebuild.

## Context Compaction

Provider conversations have context limits, so add compaction before scaling
room history indefinitely.

- Periodically generate a durable, attributed summary for each agent session.
- Record `summary_through_seq` only after the summary is safely stored.
- Build later turns from the summary plus events after that sequence.
- Preserve the full immutable event log so summaries can be regenerated or
  audited.
- Never silently remove source messages from SQLite.

The first release may use simple thresholds (event count/estimated tokens) and
manual compaction. The schema above supports automated compaction later.

## Security Boundaries

- Resolve and store an absolute executable path after explicit user approval.
- Use `std::process`/`tokio::process` with an executable and argument array;
  never invoke `sh -c`, `cmd.exe`, or a login shell.
- Limit each agent to the room's approved workspace and explicitly configured
  additional paths.
- Retain each CLI's own authentication mechanism; do not store API keys in the
  Swack database.
- Capture stdout/stderr with byte and rate limits to prevent unbounded memory
  or database growth.
- Surface tool permissions and dangerous CLI modes in the UI. Do not enable
  bypass-permission flags by default.
- Validate all UI-originated IDs against room membership before dispatching.

## Tauri Backend API (Initial)

Expose typed commands rather than a generic process API:

- `create_room(name, working_directory)`
- `add_agent_to_room(room_id, agent_config)`
- `list_room_events(room_id, after_seq)`
- `post_room_message(room_id, text, target_agent_ids)`
- `get_agent_session(room_id, agent_id)`
- `retry_agent_job(job_id)`
- `cancel_agent_job(job_id)`
- `stop_agent_session(session_id)`

Emit UI events scoped by room/session:

- `room-event-created`
- `agent-job-updated`
- `agent-output`
- `agent-session-updated`

The frontend should render the database-backed transcript and treat streamed
events as low-latency updates, not as the only record of a response.

## Implementation Phases

### Phase 1 — Foundation

1. Add SQLite, migrations, repository layer, and the core tables.
2. Implement rooms, member management, append-only room events, and event
   pagination.
3. Add typed Tauri commands and basic event emission.

### Phase 2 — One Agent, One Provider

1. Implement `AgentRuntimeManager` and persistent job queue.
2. Implement the Codex JSONL adapter first.
3. Stream output to the UI and persist final responses/statuses.
4. Persist provider session IDs and resume a later Codex turn.
5. Test app restart while idle, while a turn runs, and after a failed turn.

### Phase 3 — Multi-Agent Rooms

1. Add multiple agent sessions to a room.
2. Implement delivery cursors and transcript fan-out.
3. Add targeting/mentions and per-session queues.
4. Verify that agent A sees user and agent B messages on its next turn without
   duplicate delivery or automatic feedback loops.

### Phase 4 — Hardening

1. Add Claude Code adapter and provider capability metadata.
2. Add cancellation, process-group cleanup, retry classification, and recovery
   UI state.
3. Add summaries/context compaction and output retention limits.
4. Add structured logging, adapter integration tests, and migration tests.

## Acceptance Criteria

- A room can contain a user and at least two independently configured code
  agents.
- A targeted user message starts an agent job and displays streamed output.
- An agent's final response is persisted before it is considered complete.
- On a later targeted turn, the same agent receives the appropriate unseen room
  messages and resumes its provider conversation.
- After an app restart, rooms, messages, agent sessions, provider IDs, and
  pending/failed job state remain available.
- An agent can be resumed or rebuilt from persisted room context if its CLI
  session is unavailable.
- No UI input can form an arbitrary shell command or select an unapproved
  executable/path.
