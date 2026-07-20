# T13 — Acknowledge deliveries and complete stale work

**Status:** not started  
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
