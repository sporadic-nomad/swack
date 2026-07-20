# T24 — Wait for deadlines or wakes

**Status:** complete
**Depends on:** T21, T23

## Goal

Make idle workers wait efficiently and correctly for coalesced activity.

## Scope

- When no job is eligible, wait for the earliest queued deadline or a changed
  wake generation.
- Re-read SQLite after every wake because new activity may have extended the
  deadline.
- Retain generation guards so an old worker cannot alter a replacement worker
  slot.

## Acceptance criteria

- A wake that moves the deadline later never causes an early provider call.
- Independent session workers retain their existing concurrency behavior.

## Implementation notes

- The worker slot now owns a notification primitive alongside its generation.
  Idle workers wait on that notification or the durable `eligible_at` deadline
  without periodic polling, then re-run the SQLite claim path after either
  wake.
- A notification retains a permit for a worker that has not entered its wait,
  while the generation check preserves the existing stale-worker guard.
