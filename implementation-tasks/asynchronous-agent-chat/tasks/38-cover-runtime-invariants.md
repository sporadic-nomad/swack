# T38 — Cover runtime invariants

**Status:** not started  
**Depends on:** T23–T26

## Goal

Prove workers obey delivery deadlines, cursors, and terminal publication order.

## Scope

- Test no claim before deadline, wake-based deadline extension, and independent
  session concurrency.
- Test stale work bypasses Codex, cursor acknowledgement boundaries, and
  required/optional no-reply results.
- Test cap suppression, retry/restart/rebuild execution, and commit-publish-
  wake ordering.

## Acceptance criteria

- Tests control clock/wake generation deterministically.
- No test permits an early provider invocation or a downstream wake from a
  silent/cap-suppressed delivery.
