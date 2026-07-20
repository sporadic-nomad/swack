# T21 — Publish post-commit delivery changes

**Status:** not started  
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
