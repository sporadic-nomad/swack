# T33 — Reconcile quiet-window job state in the page

**Status:** complete
**Depends on:** T08, T21, T26

## Goal

Make page-level state reflect debounced deliveries and non-visible outcomes.

## Scope

- Update `src/routes/+page.svelte` for renamed job/session fields and durable
  delivery events.
- Keep queued work visible during its one-second quiet window.
- Reconcile silent and cap-suppressed terminal events without leaving stale
  live text, while treating durable events as reconciliation hints.

## Acceptance criteria

- A queued delivery remains visible until canonical completion/reconciliation.
- No transient output is persisted as a replacement for durable transcript
  state.

## Completion note

2026-07-21 — The page retains queued jobs during their durable quiet window,
uses durable lifecycle records as terminal job-state fallbacks, and schedules a
canonical transcript refresh before clearing transient output. Silent and
cap-suppressed completions therefore remove stale live state without creating a
replacement chat message.
