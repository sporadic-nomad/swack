---
type: Decision
title: Durable agent turn outcomes
description: Swack acknowledges delivered prompt context separately from atomic terminal agent-turn success or failure transactions.
tags: [backend, runtime, transcript, recovery]
timestamp: 2026-07-19T00:00:00Z
---

# Decision

Each running agent turn has three distinct durable boundaries:

1. The runtime moves `queued -> starting -> running` before the adapter is
   invoked.
2. The adapter emits an internal `PromptAccepted` acknowledgement only after
   it has written and closed the prepared prompt stdin. If the prepared turn
   contained messages, the runtime then advances the session delivery cursor
   in a guarded immediate transaction. Spawn and stdin failures leave it
   unchanged.
3. The runtime commits exactly one terminal outcome after the adapter ends.

The acknowledgement is intentionally not provider output and is not a channel
event. It makes durable context delivery restart-safe without claiming that a
provider response has succeeded.

## Live and durable output

`TextDelta` values are forwarded only through the transient `agent-output`
event after prompt acknowledgement. They are never written to SQLite; startup
text from a prompt that is never acknowledged is discarded, and a failed turn
has no durable partial text.

Normalized tool lifecycle records contain only static tool names, labels, and
finite outcomes. While the job and session are still running, each one commits
as a system transcript event before Swack notifies the frontend. Provider
commands, arguments, results, stdout, and stderr remain outside the transcript.

## Terminal transactions

A successful turn commits all of the following together:

- one final agent-authored `message` event;
- one system `turn_finished` event following that message;
- a newly reported, validated provider session ID when one exists;
- `last_completed_turn_seq`;
- job `completed`; and
- session `idle`.

A process, parse, provider, or runtime failure instead commits one system
`turn_failed` event and a fixed `SanitizedFailure`, then marks the job and
session `failed`. Later jobs remain durable `queued` rows but cannot be claimed
until an explicit retry requeues the failed or interrupted oldest job. This
preserves per-session FIFO order.

A missing saved provider session is not a terminal job failure. While an
authorized job is still running, Swack records `session_rebuilt`, clears only
the provider session and delivery cursor, and invokes a fresh provider turn
from message-only durable history. The replacement provider ID reaches this
same terminal-success transaction only after that fresh turn succeeds.

## Related concepts

- [Per-session runtime worker ownership](./runtime-worker-ownership.md) -
  In-memory worker and child-process supervision.
- [Codex adapter process boundary](./codex-adapter-process-boundary.md) -
  The bounded adapter signal and provider-data filtering boundary.
- [SQLite repository layer](./repository-layer.md) -
  The guarded transactions that own transcript and lifecycle writes.
- [Provider session resume and transcript rebuild](./provider-session-rebuild.md) -
  The narrow in-process exception to terminal provider failures.
