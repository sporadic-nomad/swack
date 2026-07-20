# T36 — Cover delivery repository invariants

**Status:** blocked
**Depends on:** T10–T16

## Goal

Prove durable coalescing, cursor, terminal, and recovery behavior.

## Scope

- Test quiet-window reset, reason union, activity during a running delivery,
  joined history boundary, prepared-delivery bounds, and stale completion.
- Test message/activity cursor acceptance, required no-reply rejection, and
  conditional ten-message ceiling races.
- Test retry FIFO, startup recovery, and both-cursor/provider-ID rebuild reset.

## Acceptance criteria

- Tests use explicit timestamps/deadlines rather than timing sleeps.
- Each result asserts durable jobs, sessions, channel events, and counters.

## Blocked note

2026-07-21 — Focused repository coverage now verifies quiet-window coalescing,
activity during a running delivery, joined-history boundaries, prepared-query
bounds, message/activity cursors, stale terminal guards, ceiling races,
supported retry row retention, startup recovery, and provider-session rebuild
resets. The remaining retry-with-follow-up invariant is blocked by a durable
model conflict: a failed job can coexist with the single queued follow-up job
created while it was running, but the partial unique index permits only one
`queued` job per session. Retrying the failed row therefore returns the stable
conflict error instead of retaining the original row ahead of the follow-up.
Resolving this requires an explicit queue-model decision; this test task does
not change that model.
