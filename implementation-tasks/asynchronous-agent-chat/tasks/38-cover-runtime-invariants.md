# T38 — Cover runtime invariants

**Status:** complete  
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

## Completion note

2026-07-21 — Runtime coverage verifies deadline-gated claims, wake-driven
deadline extension, independent session workers, cursor acknowledgement,
required and optional no-reply outcomes, cap suppression, recovery/retry, and
provider-session rebuild behavior. Quiet-window coverage uses a controlled UTC
clock and explicit worker wake observations rather than wall-clock sleeps.
