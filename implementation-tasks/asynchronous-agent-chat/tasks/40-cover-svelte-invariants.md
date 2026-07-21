# T40 — Cover Svelte invariants

**Status:** complete  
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

## Completion note

2026-07-21 — Focused Svelte tests cover public role-summary submission,
reset, backend-error retention, and collaborator rendering; workspace and
direct-message addressing; durable-ID-based mention highlighting; hidden
membership/lifecycle activity; and queued/terminal reconciliation without a
transient message entering the saved transcript. The focused Vitest suite (23
tests) and `npm run check` pass.
