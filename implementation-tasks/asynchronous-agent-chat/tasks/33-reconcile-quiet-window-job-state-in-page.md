# T33 — Reconcile quiet-window job state in the page

**Status:** not started  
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
