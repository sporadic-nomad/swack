# T40 — Cover Svelte invariants

**Status:** not started  
**Depends on:** T30–T33

## Goal

Prove frontend behavior reflects durable addressing and delivery outcomes.

## Scope

- Test role-summary submission, reset, and backend-error handling.
- Test ordinary posts send addressed metadata without exclusive dispatch;
  direct messages remain implicit.
- Test role rendering, metadata-based mention highlighting, hidden membership
  activity, and silent/cap-suppressed page reconciliation.

## Acceptance criteria

- Tests never use display-name text parsing as an addressing oracle.
- Queued quiet-window and terminal reconciliation states are user-visible and
  do not create persistent transient messages.
