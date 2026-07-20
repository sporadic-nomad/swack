# T16 — Preserve delivery retry, recovery, and rebuild behavior

**Status:** not started  
**Depends on:** T06, T13, T15

## Goal

Keep delivery ordering and session rebuild semantics correct across failures.

## Scope

- Retain a failed delivery's high-water, reason set, and ranges when retrying.
- Preserve FIFO so later queued work remains behind the retried delivery.
- Update startup recovery for new job states and fields.
- Reset both cursors and provider ID during a session rebuild, then rebuild
  from bounded canonical history.

## Acceptance criteria

- Retry/restart cannot skip activity or let a later queued delivery overtake
  it.
- Rebuild starts a fresh provider session with no stale cursor or provider ID.
