# T23 — Claim only eligible deliveries

**Status:** not started  
**Depends on:** T06, T16

## Goal

Make runtime claims respect the durable quiet-window deadline.

## Scope

- Replace the immediate oldest-queued claim with an atomic query restricted to
  `eligible_at <= now`.
- Preserve FIFO among eligible work and the existing queued-to-starting-to-
  running execution lock.
- Add a query for the earliest queued deadline for a session.

## Acceptance criteria

- A delivery cannot be claimed before its recorded deadline, including after a
  restart.
- Sessions still allow at most one starting/running delivery each.
