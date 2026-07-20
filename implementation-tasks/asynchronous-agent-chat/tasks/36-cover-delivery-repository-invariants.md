# T36 — Cover delivery repository invariants

**Status:** not started  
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
