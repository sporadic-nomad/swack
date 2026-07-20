# T01 — Create the V2 baseline migration

**Status:** complete
**Depends on:** none

## Goal

Create one clean, fresh SQLx migration for the asynchronous-chat database.

## Scope

- Add `src-tauri/migrations-v2/0001_asynchronous_agent_chat.sql`.
- Preserve existing UUID, timestamp, foreign-key, and direct-message
  constraints from the active schema.
- Define all V2 fields and checks: immutable nonblank role summaries, channel
  message-count and directory-version fields, addressed messages and typed
  membership events, both session cursors, and delivery job fields.
- Add the partial uniqueness and eligibility/FIFO indexes required for one
  active and one queued delivery per session.

## Acceptance criteria

- A new database can be initialized solely from this migration.
- The migration rejects invalid role summaries, invalid count ranges, and
  invalid delivery/session shapes at the database boundary.

## Completion note

2026-07-20: Added the self-contained V2 baseline at
`src-tauri/migrations-v2/0001_asynchronous_agent_chat.sql`. It carries forward
the V1 UUID, UTC timestamp, foreign-key, working-directory, and direct-message
guards, while adding immutable public role summaries, channel counters and
directory versions, dual session cursors, and coalesced delivery state. A
fresh SQLite database was initialized from this file and focused raw-SQL checks
confirmed the expected role, count, cursor, delivery, partial-index, and
direct-message constraint rejections; `PRAGMA foreign_key_check` and
`git diff --check` passed.

2026-07-20 (review follow-up): Tightened delivery reasons to an exact,
duplicate-free JSON set enforced on inserts and updates; coupled non-null
positive bootstrap history boundaries to `joined` deliveries and made them
strictly precede the delivery high-water. Restored the V1/V6 UNC share-root
exception and made job failure/timestamp shapes exclusive to their appropriate
lifecycle states. Fresh migration initialization plus focused SQLite insert and
update checks covered the added invariants; `git diff --check` passed.
