# T21 — Publish post-commit delivery changes

**Status:** complete
**Depends on:** T10, T14, T15

## Goal

Extend post-commit bookkeeping for durable asynchronous delivery work.

## Scope

- Extend `PostCommitChanges` for inserted/coalesced jobs, queued sessions,
  membership events, and deduplicated affected-session wakes.
- Publish durable channel, job, and session reconciliation events only after
  the owning transaction commits.
- Ensure one runtime wake per affected session and no wake for silent or
  cap-suppressed completions without downstream work.

## Acceptance criteria

- Transaction rollback leaves no frontend event or worker wake behind.
- Coalesced changes are observable by the UI and runtime after commit.

## Completion note

2026-07-21 — `PostCommitChanges` now collects canonical channel events,
coalesced job and session reconciliation records, and first-seen queued
sessions before publishing them only after a successful owning transaction.
The collector preserves event → job → session → deduplicated worker-wake
ordering. Focused service coverage confirms committed fan-out, membership
delivery publication, and that a rolled-back post produces neither frontend
notifications nor worker wakes.
