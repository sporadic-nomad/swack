# T26 — Publish runtime terminal outcomes

**Status:** complete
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

## Completion note

2026-07-21 — Runtime terminal paths now publish only records returned by the
committed repository transaction. Visible output emits its message, terminal
lifecycle event, and session/job reconciliations before waking exactly the
newly queued recipient sessions. Stale, exact no-reply, and cap-suppressed
successes emit only their terminal reconciliation and never fan out or wake
downstream work. Focused runtime coverage passes.
