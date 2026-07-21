# T25 — Run prepared deliveries and persist cursors

**Status:** complete
**Depends on:** T12, T13, T23

## Goal

Run adapters only for active work and persist exact acceptance boundaries.

## Scope

- Load a prepared delivery only after its claim reaches an active lifecycle
  state.
- Complete stale work without invoking Codex.
- On `PromptAccepted`, persist the two cursor updates from T13.
- Pass prepared reply obligation and ceiling state into terminal outcome work.

## Acceptance criteria

- The adapter never sees stale/already-accepted activity.
- Membership-only acceptance advances only the activity cursor.

## Completion note

2026-07-21 — The runtime enters the durable `running` lifecycle before it
loads a prepared delivery. It completes a stale delivery through the silent
terminal path without starting an adapter. A `PromptAccepted` event atomically
advances the exact prepared message boundary, when one exists, and the claimed
activity high-water; membership-only input therefore updates only the activity
cursor. The prepared reply obligation remains available to terminal-outcome
handling, while the repository enforces the channel message ceiling at commit
time.
