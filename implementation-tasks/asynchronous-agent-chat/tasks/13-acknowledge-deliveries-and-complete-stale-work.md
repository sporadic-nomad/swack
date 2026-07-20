# T13 — Acknowledge deliveries and complete stale work

**Status:** complete
**Depends on:** T12

## Goal

Advance durable cursors precisely when a provider accepts prepared activity.

## Scope

- Atomically advance the message cursor only through messages actually
  included in the prepared delivery.
- Advance `last_processed_activity_seq` through the claimed high-water.
- Complete a claim already covered by the activity cursor without starting the
  adapter.
- Preserve lifecycle/audit transitions for accepted and stale deliveries.

## Acceptance criteria

- A membership-only delivery advances no fabricated message cursor.
- Reprocessing an already acknowledged high-water sequence is a successful,
  adapter-free completion.

## Completion note

2026-07-21 — Prompt acknowledgement now advances the message cursor through
the latest message actually quoted to the provider, including non-actionable
joined-session history, while separately advancing activity through the claimed
high-water. A delivery already covered by that activity cursor finishes with
its terminal audit lifecycle and never starts an adapter. Focused runtime tests
cover both boundaries.
