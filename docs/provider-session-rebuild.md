---
type: Decision
title: Provider session resume and transcript rebuild
description: A missing saved Codex session is replaced in-process from Swack's durable final-message transcript without replaying interrupted jobs.
tags: [backend, codex, recovery, transcript]
timestamp: 2026-07-19T00:00:00Z
---

# Decision

A non-empty `agent_sessions.provider_session_id` selects Codex's fixed `exec
resume` command for a newly claimed or explicitly retried running job. The
provider ID is an optimization only: Swack's canonical transcript remains the
complete conversation record.

## Missing provider sessions

Only the adapter's finite `SessionUnavailable` result from a resumed attempt,
before a successful completion, permits recovery. Once the prompt was
acknowledged, that result must have exactly one matching `TurnFailed` marker
and no conflicting or post-terminal adapter record; an invalid stream is an
ordinary `output_invalid` failure, never a rebuild. While that same durable job
and session are still `running`, one immediate SQLite transaction:

1. appends a system `session_rebuilt` event containing the session, job, and
   trigger sequence;
2. clears `provider_session_id`; and
3. resets `last_delivered_message_seq` to zero while retaining the pre-claim
   activity cursor, running job, attempt count, and session ownership.

Resetting the message cursor matters when the failed `resume` attempt already
accepted its stdin prompt. A new Codex conversation has none of the old
provider context, so its replacement prompt receives the complete durable
message transcript. The retained activity boundary keeps messages before the
claimed delivery in non-actionable history, while activity from that boundary
through the job high-water remains the current delivery and retains its reply
obligation.

After the transaction commits, Swack emits the rebuild event and updated
session, reloads the prepared turn from the durable rows, and invokes the
adapter again with no provider ID. Normal prompt rendering admits only final
canonical `message` events; tool, failure, lifecycle, and system records,
including `session_rebuilt`, are excluded. Text remains transient and the
replacement provider ID is persisted only by a successful terminal turn.

All other adapter errors remain terminal sanitized failures. Startup recovery
still changes prior-process `starting` or `running` jobs to `interrupted`; it
never invokes this rebuild path or automatically retries work.

## Related concepts

- [Codex adapter process boundary](./codex-adapter-process-boundary.md) - The
  exact resume and fresh `exec` command selection plus the finite unavailable
  category.
- [Prepared-turn context and prompt boundaries](./prepared-turn-context.md) -
  The message-only context reconstructed for the fresh provider session.
- [Durable agent turn outcomes](./agent-turn-outcomes.md) - Cursor
  acknowledgement, transient output, and successful replacement-ID storage.
- [SQLite repository layer](./repository-layer.md) - The guarded immediate
  transaction that preserves running-job ownership during rebuild.
