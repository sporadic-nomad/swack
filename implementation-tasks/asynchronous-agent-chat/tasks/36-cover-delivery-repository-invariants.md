# T36 — Cover delivery repository invariants

**Status:** complete
**Depends on:** T10–T16

## Goal

Prove durable coalescing, cursor, terminal, and recovery behavior.

## Scope

- Test quiet-window reset, reason union, activity during a running delivery,
  joined history boundary, prepared-delivery bounds, and stale completion.
- Test message/activity cursor acceptance, required no-reply rejection, and
  conditional ten-message ceiling races.
- Test retry FIFO, queued-follow-up recovery, startup recovery, and
  provider-session rebuild cursor boundaries.

## Acceptance criteria

- Tests use explicit timestamps/deadlines rather than timing sleeps.
- Each result asserts durable jobs, sessions, channel events, and counters.

## Completion note

2026-07-21 — Focused repository and runtime coverage now verifies quiet-window
coalescing, activity during a running delivery, joined and rebuild-history
boundaries, prepared-query bounds, message/activity cursors, stale terminal
guards, ceiling races, startup recovery, and retry behavior with and without a
queued successor. Retrying a failed predecessor resumes its coalesced queued
follow-up, while preserving the predecessor's terminal audit. A rebuilt
provider sees pre-claim activity as non-actionable history, so an old address
cannot reject a valid no-reply result for current unaddressed work.
