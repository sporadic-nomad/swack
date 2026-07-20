# T25 — Run prepared deliveries and persist cursors

**Status:** not started  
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
