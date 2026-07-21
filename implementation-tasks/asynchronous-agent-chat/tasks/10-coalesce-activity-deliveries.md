# T10 — Coalesce activity deliveries

**Status:** complete
**Depends on:** T06, T09

## Goal

Persist one debounced pending delivery per recipient session.

## Scope

- Implement an in-transaction `append_activity_and_coalesce_deliveries`
  repository helper.
- Snapshot recipients, insert or update queued deliveries, union reasons,
  advance high-water sequence, and set `eligible_at` to supplied activity time
  plus one second.
- Return canonical jobs and affected sessions for post-commit publication.
- Accept caller-supplied timestamps/deadlines for deterministic tests.

## Acceptance criteria

- Rapid activity produces one queued job per session with a unioned reason set
  and the latest deadline.
- The helper performs no notification or runtime wake before its transaction
  commits.

## Completion note

2026-07-21 — `append_activity_and_coalesce_deliveries` now snapshots active
recipient sessions within its caller-owned transaction and returns each
canonical queued job with the reconciled session state needed for post-commit
publication. It coalesces rapid message and membership activity by preserving
one queued row per session, unioning delivery reasons, advancing its high-water
sequence, and resetting the deterministic one-second deadline. Focused
repository coverage verifies coalescing and rollback isolation.
