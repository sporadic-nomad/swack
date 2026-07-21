# Asynchronous agent chat implementation plan

## Purpose

Implement the design in [asynchronous-agent-chat.md](docs/asynchronous-agent-chat.md): every active agent in a channel receives coalesced activity, addressing requires a reply without making dispatch exclusive, and autonomous agent conversation is durably capped at ten consecutive agent messages.

This is a deliberately incompatible prototype change. It replaces the current target-only job queue rather than attempting to preserve old jobs, profiles, or provider sessions.

## Confirmed replacement points

| Current behavior | Replacement |
| --- | --- |
| `post_channel_message` creates one job per explicit `target_agent_user_ids`; an empty list creates no jobs. | It writes `addressed_agent_user_ids` as message metadata, then schedules/coalesces a delivery for every active channel session. |
| `AgentJob.trigger_event_seq` represents one explicitly requested turn. | A delivery job has a durable activity high-water sequence, eligibility deadline, reason set, and optional bootstrap-history boundary. |
| Workers immediately claim the oldest queued job. | Workers claim only eligible deliveries and sleep until the durable quiet-window deadline or a newer wake. |
| `PreparedTurn` has one incremental message list and a repeated prompt. | `PreparedDelivery` has bootstrap state, bounded history when needed, newly delivered activity, a participant directory, reply obligation, and ceiling state. |
| A successful turn always writes an agent message. | A successful delivery can write a message, complete silently using the reserved marker, or be cap-suppressed. |
| Agent users have private `instructions` only. | They additionally have immutable, public `role_summary` data used in participant directories. |

The main affected files are `src-tauri/src/{database,domain,repositories,channel_service,runtime,turn_context,codex_adapter,commands,agent_user_service}.rs`, the current-schema source, `src/lib/tauri-client.ts`, `src/routes/+page.svelte`, and the chat components/tests.

## Implementation decisions

1. **Use a manually reset, unversioned first-run database.** To reset this incompatible prototype, manually delete `swack.sqlite3` and any `-wal`/`-shm` sidecars while Swack is stopped. Production continues to use that normal filename and creates the complete asynchronous-chat schema only when the database file is absent. Startup does not migrate, version, inspect for compatibility with, rename, delete, or otherwise alter an existing database or its sidecars; an existing database is assumed to be current. Test helpers use the same first-run schema source.
2. **Retain the `agent_jobs` name for UI continuity, but change its semantics to one coalesced delivery.** Rename domain fields and wire DTOs from `trigger_event_seq` to `delivery_through_seq`; do not keep a misleading compatibility alias in the new database/API.
3. **Persist both cursors.** `last_delivered_message_seq` remains the source of truth for canonical messages accepted by the provider. Add `last_processed_activity_seq` so a membership-only update can be recognized as already accepted without pretending it is a message.
4. **Represent coalesced causes as a closed set, not one lossy enum.** Store a validated set of `messages`, `membership_changed`, and `joined` on each delivery. Coalescing unions that set, advances the high-water sequence, and resets `eligible_at` to one second after the newest activity.
5. **Persist membership changes as typed, non-message channel events.** Add `member_joined` and `member_left` payloads. They are visible to the prompt loader and event reconciliation but remain hidden by `ChannelTranscript`, like existing lifecycle records.

## Ordered implementation work

### 1. Establish the manual-reset, first-run current schema

This section is implemented by [T01 — Establish the fresh current schema](implementation-tasks/asynchronous-agent-chat/tasks/01-establish-current-schema.md), [T02 — Bootstrap only a missing database](implementation-tasks/asynchronous-agent-chat/tasks/02-bootstrap-missing-database.md), and [T03 — Update current-schema database test support](implementation-tasks/asynchronous-agent-chat/tasks/03-update-current-schema-test-support.md).

1. Retain the normal `swack.sqlite3` production filename. A reset is a manual deletion of that file and any `-wal`/`-shm` sidecars while the application is stopped; neither startup nor application code performs the deletion.
2. In `src-tauri/src/database.rs`, keep connection pragmas, app-data working-directory preparation, and startup-recovery sequencing intact. Atomically reserve a missing database path, then execute `src-tauri/schema/asynchronous-agent-chat.sql` once in a transaction. A concurrent first launch waits for that transaction to expose the schema. Do not use SQLx migration bookkeeping, schema versions, or compatibility branches.
3. Use `src-tauri/schema/asynchronous-agent-chat.sql` as the complete clean first-run schema. It preserves UUID/timestamp/FK constraints from the prior schema and introduces the following durable fields.

   | Table | Current-schema additions / changes |
   | --- | --- |
   | `agent_users` | Required immutable `role_summary`, with a nonblank and 160 UTF-8-byte bound enforced by Rust and a nonblank database check. |
   | `channels` | `consecutive_agent_message_count` (0–10) and a monotonically increasing `participant_directory_version`. |
   | `channel_events` | `message.addressed_agent_user_ids`; typed `member_joined` and `member_left` payloads; retain only valid authorship shapes. |
   | `agent_sessions` | `last_delivered_message_seq`, `last_processed_activity_seq`, provider ID, and lifecycle state. |
   | `agent_jobs` | `delivery_through_seq`, `delivery_reasons`, optional `bootstrap_history_through_seq`, durable `eligible_at`, normal lifecycle/audit fields, and attempt count. |
   | indexes | One partial unique index for `starting`/`running` work per session, one partial unique index for a single `queued` delivery per session, and eligibility/FIFO lookup indexes. |

4. Update `src-tauri/tests/database.rs`, `src-tauri/tests/support/database.rs`, and raw-SQL test fixtures to initialize an absent temporary database from the current schema and assert its constraints/indexes. Cover first-run bootstrap, reopening an existing current database without replaying the schema, and concurrent first-run coordination. Do not test or implement automatic deletion, upgrades, compatibility, migration history, or version checks.

### 2. Replace domain and command contracts atomically

1. In `src-tauri/src/domain.rs`, add `role_summary` to `AgentUser` and the public `AgentUserSummary`; add typed membership event payloads; rename message recipient metadata to `addressed_agent_user_ids`; and allow an agent-authored message to carry only provider-produced, validated addressing metadata when that protocol is defined (see **Open question** below).
2. Add `DeliveryReason`, `DeliveryReasons`, `AgentDelivery`/updated `AgentJob`, participant-directory structs, and `PreparedDelivery` types. `PreparedDelivery` needs separate `historical_messages` and `delivered_messages` collections, message/activity ranges, current roster/version, direct-message flag, `requires_visible_reply`, and current autonomous-message count.
3. Update all typed requests/responses: `CreateAgentUserRequest` requires `role_summary`; `PostChannelMessageRequest` sends `addressed_agent_user_ids`; job/session DTOs use new delivery/cursor fields. Maintain `#[serde(deny_unknown_fields)]` on requests.
4. Mirror that exact surface in `src/lib/tauri-client.ts`. Update the Tauri command tests in `commands.rs` so stale target-only wire shapes are rejected rather than silently accepted.

### 3. Implement repository-owned activity and coalescing transactions

Refactor `src-tauri/src/repositories.rs` before changing runtime behavior. Repository APIs should accept explicit timestamps/deadlines from their caller, which keeps the one-second window deterministic in tests.

1. Replace `validate_channel_targets_and_get_session_ids` with two operations:

   - validate explicitly addressed IDs against active membership (and enforce the mapped direct-message recipient); and
   - snapshot all active recipient sessions in the channel, optionally excluding the authoring session.

   The backend must never parse visible text to derive either list.
2. Add an in-transaction `append_activity_and_coalesce_deliveries` helper. Given a persisted message or membership event, it snapshots recipients, performs a queued-delivery insert-or-update per session, unions reasons, sets `delivery_through_seq` to the new canonical sequence, and moves `eligible_at` to `activity_at + 1 second`. It returns canonical jobs and sessions for post-commit notifications.
3. For a new membership, store the last existing message sequence before the membership event as `bootstrap_history_through_seq` on that agent's `joined` delivery. Earlier messages load as historical context only, while messages coalesced after that point remain ordinary delivered activity. The initial prompt can therefore advance the message cursor without treating a historical mention as required work.
4. Add prepared-delivery reads bounded by the claimed job's high-water sequence. Read historical messages only up to the bootstrap boundary, newly delivered messages strictly after the session cursor, current active members/role summaries, and typed membership changes in canonical order. Preserve existing byte, row, and per-message limits; apply them separately to history and current activity so both are explicitly bounded.
5. Make prompt acceptance atomically advance only the message cursor actually included and `last_processed_activity_seq` through the claimed high-water. If a claimed delivery is already at or below the activity cursor, complete it without starting the adapter.
6. Replace terminal persistence with three guarded, immediate transactions:

   - visible output: recheck the channel count below 10, append the agent `message`, increment the count, fan out/coalesce deliveries to every current active recipient except the author, then finish the job/session;
   - optional no-reply: reject it as `output_invalid` when the prepared delivery required a reply; otherwise finish the job/session and write only the compact terminal lifecycle audit;
   - cap suppression: if the conditional count update loses the concurrent race, do not append the text, finish the job/session as a successful suppressed delivery, and do not create downstream work.

   A local-user message resets the count to zero in the same transaction that appends it and schedules recipients. Ensure the counter is never incremented by a system or suppressed message.
7. Preserve retry and startup-recovery FIFO guarantees with the new fields. Retrying a failed delivery retains its high-water/range; a later queued delivery remains behind it. Session rebuild resets both cursors and the provider ID, then rebuilds from bounded canonical history.

### 4. Move channel membership and posting onto the new transaction boundary

1. In `src-tauri/src/channel_service.rs`, update `PostChannelMessageInput` to validate addressed IDs but always call recipient-snapshot fan-out. A message with no mention now queues every active channel participant rather than becoming human-only.
2. Change `invite_agent_to_channel` and `create_direct_message` to append a membership activity event, create the membership-backed session, and create a `joined` delivery immediately. Existing active sessions receive the membership-change delivery; the new session receives bootstrap/history. Both paths keep their availability gates and post-commit-only emissions/wakes.
3. Route global agent deactivation through a channel-aware service operation. It already rejects active work; after that check, append `member_left` activity for each active membership, exclude the deactivated agent from later recipient snapshots and participant reads, and coalesce directory updates for remaining sessions. Do not rewrite historical messages or delete the profile row.
4. Extend `PostCommitChanges` to record newly inserted and coalesced job updates, sessions changed to `queued`, typed membership events, and one wake per affected session. No frontend event or wake may occur before the owning transaction commits.
5. Update `src-tauri/src/commands.rs` only as a typed delegation layer. It must pass the runtime notifier for invite/direct-message/deactivation flows that now create durable delivery work.

### 5. Make the runtime deadline-aware and delivery-aware

1. In `src-tauri/src/runtime.rs`, replace immediate `claim_oldest_queued_agent_job` behavior with an eligibility-aware claim. It atomically selects only `queued` rows whose `eligible_at <= now`, preserves FIFO order among eligible rows, and retains the existing `queued -> starting -> running` execution lock.
2. When no delivery is eligible, read the earliest queued deadline for that session. The worker waits for either that deadline or its coalesced wake generation to change; a wake always re-reads SQLite because it may have pushed the deadline later. Preserve generation checks so an old worker cannot remove or modify a new worker slot.
3. Load the prepared delivery only after the claim reaches its active state. Complete stale/already-accepted work without invoking Codex. On `PromptAccepted`, persist the two cursors; on a membership-only delivery, no message cursor is fabricated.
4. Replace the `final_text.trim().is_empty()` success rule with an explicit provider result outcome: `VisibleText` or `NoReply`. Hand the outcome and `requires_visible_reply` flag to the repository terminal transaction. Keep tool events and transient deltas subject to the existing protocol/budgets.
5. After every successful terminal transaction, publish durable channel/job/session notifications and then wake only recipient sessions that now have a pending delivery. A cap-suppressed or silent completion wakes no downstream recipient.

### 6. Split prompt rendering and recognize the silence marker

1. Refactor `src-tauri/src/turn_context.rs` into:

   - `render_session_bootstrap`: fixed Swack rules, the reserved exact no-reply marker, agent private instructions, authority boundary, addressing rule, self-loop avoidance, and autonomous-conversation rule; and
   - `render_delivery_envelope`: quoted current channel data, mode/working context, participant directory/version, delivery reasons/ranges/ceiling, typed membership updates, historical context (explicitly non-actionable), and newly delivered messages with author/display-name/addressed-ID data.

   Concatenate the bootstrap only when no provider session exists. A rebuilt session is bootstrap again; a resumed session gets only the dynamic envelope.
2. Keep every dynamic field escaped, byte-bounded, and lower authority. Add prompt tests for adversarial role summaries, display names, member changes, transcript text, and marker-forging attempts.
3. In `src-tauri/src/codex_adapter.rs`, define one private exact marker shared with the bootstrap renderer. When the final `agent_message` is exactly that standalone marker, return `NoReply` and never emit it as a `TextDelta`. Any surrounding text, a blank result, malformed JSONL, or inconsistent session ID remains `output_invalid` under the existing event protocol.
4. Keep Codex process construction and stdin delivery unchanged. The adapter remains the only process boundary; no prompt, role summary, recipient ID, or marker reaches command-line arguments.

### 7. Update the Svelte contract and chat behavior

1. Update `src/routes/+page.svelte` and `src/lib/tauri-client.ts` call sites for renamed message/job/session fields and required role summary. Continue treating durable events as reconciliation hints and transient output as non-persistent state.
2. In `CreateAgentDialog.svelte`, add a required **Public role summary** field with explanatory copy, a 160-character UI cap, form reset/error behavior, and an extended details callback. Backend UTF-8-byte validation remains authoritative.
3. Keep `MessageComposer.svelte` mention suggestions and resolved IDs, but rename local variables/callback parameters to “addressed”. Update channel copy to say all invited agents receive the activity and an `@` mention requires a visible reply. Direct messages retain their one implicit address and no mention UI.
4. Update `ChannelTranscript.svelte` to hide membership/lifecycle events while rendering canonical messages, continue reconciliation of concurrent live outputs, and visually mark resolved mentions using durable metadata plus the immutable display-name directory. Update `MembersPanel.svelte` and `InviteAgentDialog.svelte` to show the public role summary, never private instructions.
5. Adjust page-level job activity/retry presentation for quiet-window queued deliveries. A queued status remains visible while the one-second debounce is pending; a silent or cap-suppressed completion removes live output only after the canonical reconciliation it triggers.

### 8. Test the invariants at the layer that owns them

Add or replace tests rather than weakening the current safety tests.

| Layer | Required coverage |
| --- | --- |
| current-schema/database tests | Fresh first-run initialization; reopening an existing current database without schema replay; role/count/cursor/index constraints; direct-message one-member constraints. |
| agent-user/domain tests | Role-summary trimming, nonblank/160-byte rejection, immutable DTO persistence, typed event/message validation. |
| repository tests | Recipient snapshots, author exclusion, direct-message implicit address, joined history boundary, coalescing/deadline reset, a second delivery while one runs, stale-job completion, and conditional ten-message cap races. |
| channel-service tests | Unmentioned local post wakes every invited session; metadata—not visible text—makes a reply mandatory; join/leave wakes the right sessions; no pre-commit event/wake. |
| runtime tests | No claim before deadline, wake extends deadline, independent session concurrency, cursor acknowledgement boundaries, no-reply required/optional outcomes, cap suppression, retry/restart/rebuild behavior. |
| prompt/adapter tests | Bootstrap is sent once per provider session; rebuild reboots it; historical mentions are non-actionable; dynamic values are escaped; exact marker is invisible; marker with required work is rejected. |
| Svelte/Vitest tests | Role-summary submission/reset/error state; ordinary posts send addressed metadata but no longer imply exclusive dispatch; direct messages remain implicit; role rendering and mention highlighting; route reconciliation for silent/cap-suppressed terminal events. |

Run the complete checks after implementation:

```sh
npm run check
npm test -- --run
npm run build
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo test --manifest-path src-tauri/Cargo.toml
cargo check --manifest-path src-tauri/Cargo.toml
```

Finish with a desktop smoke test: create two agents with different role summaries, invite both to a workspace channel, post an unmentioned message, verify one quiet-window delivery per session, verify an addressed reply, exercise a silent optional update, and verify that ten agent messages halt automatic replies until the next local-user message.

## Documentation updates when implementing

After the code lands, revise the durable concept documents that this design supersedes: `database-bootstrap.md` (to record the manual-reset, no-migration behavior), `repository-layer.md`, `prepared-turn-context.md`, `runtime-worker-ownership.md`, `agent-turn-outcomes.md`, `direct-messages.md`, `tauri-command-events.md`, `frontend-durable-channel-state.md`, `agent-deletion.md`, and `frontend-ui-map.md`. Keep `docs/index.md` accurate. Do not edit the user’s current uncommitted wiki changes as part of planning.

## Open question before implementation

The design says an agent-to-agent `@` mention is subject to the autonomous conversation ceiling, but the current provider returns only plain final text and the design also forbids the backend from parsing message text. The plan therefore needs a decision on how an agent-authored message can carry resolved `addressed_agent_user_ids`:

- add a constrained structured provider-output envelope for text plus IDs;
- declare agent outputs unaddressed in this prototype (they still fan out to every other agent); or
- adopt another explicit typed protocol.

Until this is chosen, implement local-user and direct-message addressing fully and keep agent-authored recipient metadata empty rather than parsing text.
