# T16 — Preserve delivery retry, recovery, and rebuild behavior

**Status:** complete  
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

## Completion note

2026-07-21 — Explicit retry retains the durable delivery row's original FIFO
key, high-water sequence, reason set, history boundary, and deadline while
clearing only terminal attempt fields. Startup recovery turns only `starting`
and `running` deliveries into interrupted work, leaving queued deliveries
behind the explicitly retried row. A resumed provider-session miss records a
`session_rebuilt` audit event, clears the provider ID and both delivery
cursors, then reloads the bounded canonical message history for a fresh
provider turn. Focused rebuild and startup-recovery tests pass.
