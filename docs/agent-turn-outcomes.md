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

## Adapter protocol

For an adapter attempt that reaches the event stream, the runtime enforces a
small state machine: `PromptAccepted` must be first, normalized provider data
may follow it, and exactly one `TurnCompleted` or `TurnFailed` marker ends the
stream. No acknowledgement may repeat and no event may follow a terminal
marker. A successful `TurnResult` is accepted only with `TurnCompleted`; an
acknowledged adapter error is accepted only with one matching finite
`TurnFailed` category. A provider session ID is durable only when the
normalized `SessionEstablished` event and the successful `TurnResult` both
contain the same value; an event-only, result-only, or mismatched ID is an
`output_invalid` turn and is never saved.

After a terminal marker, the adapter has a short bounded interval to return
its matching result. A stream that closes first or a terminal adapter that
continues to hang is cancelled, has its supervised child reaped, and records
one finite `output_invalid` outcome. The built-in Codex adapter emits its
terminal success marker only after its child and readers have already exited.

An adapter that cannot spawn or write its prompt may return its finite error
without opening an event stream. This pre-ack failure leaves the delivery
cursor unchanged. Every malformed or conflicting event stream is instead an
`output_invalid` failure: the runtime cancels and reaps its supervised child,
does not write a final message, and never enters provider-session rebuild.

## Live and durable output

`TextDelta` values are forwarded only through the transient `agent-output`
event after prompt acknowledgement. They are never written to SQLite; a
provider-derived record before acknowledgement is a protocol failure, and a
failed turn has no durable partial text.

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
until an explicit retry. If a queued follow-up already exists, it covers the
failed delivery range and newer activity, so retry keeps the failed predecessor
as its terminal audit and reactivates that successor with the next attempt
count. This preserves the one-queued-job-per-session invariant without
deadlocking the session.

If Codex exits unsuccessfully before stdout contains a `turn.completed` record,
the adapter records the finite `process_failed` category after checking the
process exit state. A successful process whose stdout is malformed, excessive,
or missing the required terminal completion remains `output_invalid` or
`output_limit_exceeded` as appropriate.

The finite `input_limit_exceeded` category records a pre-process refusal when
the newly delivered message backlog cannot fit Swack's bounded prompt-context
budget, or when a legacy durable value fails pre-render validation (including a
selected channel working directory that is missing, non-directory, or
noncanonical). An intentionally unset direct-message context is valid. The
failure contains no transcript excerpt or provider diagnostic.

A missing saved provider session is not a terminal job failure. While an
authorized job is still running, Swack records `session_rebuilt`, clears the
provider session and message cursor, retains the pre-claim activity boundary,
and invokes a fresh provider turn from message-only durable history. The
replacement provider ID reaches this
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

## Silent and ceiling-suppressed success

The exact private no-reply marker is a successful silent completion only when
the delivery has no mandatory visible reply; otherwise it is `output_invalid`.
Before writing visible agent text, the terminal transaction conditionally
increments the channel's ten-message autonomous ceiling. Losing that condition
is a successful suppressed completion: no text, count change, or downstream
delivery is written.

Visible agent output always persists an empty addressed-ID list. Swack never
infers addresses from agent text, and a local-user message resets the ceiling
in its own activity-and-delivery transaction.
