# T26 — Publish runtime terminal outcomes

**Status:** not started  
**Depends on:** T15, T21, T25

## Goal

Reconcile successful runtime completions and wake only true downstream work.

## Scope

- Replace empty-trim success handling with explicit `VisibleText` and `NoReply`
  outcomes at the runtime/repository boundary.
- After a successful terminal transaction, publish durable events, then wake
  recipient sessions with pending delivery.
- Do not create downstream wakes for silent or cap-suppressed completions.
- Preserve existing tool-event and transient-delta budget/protocol handling.

## Acceptance criteria

- The UI receives canonical reconciliation for each terminal state.
- Runtime publication order is commit, publish, then wake.
