# T01 — Establish the fresh current schema

**Status:** complete
**Depends on:** none

## Goal

Provide the complete current schema used to create a missing
asynchronous-agent-chat database.

## Scope

- Add `src-tauri/schema/asynchronous-agent-chat.sql`.
- Preserve UUID, timestamp, foreign-key, and direct-message
  constraints from the active schema.
- Define all current fields and checks: immutable nonblank role summaries, channel
  message-count and directory-version fields, addressed messages and typed
  membership events, both session cursors, and delivery job fields.
- Add the partial uniqueness and eligibility/FIFO indexes required for one
  active and one queued delivery per session.

## Acceptance criteria

- A new database can be initialized solely from this schema source.
- The schema rejects invalid role summaries, invalid count ranges, and
  invalid delivery/session shapes at the database boundary.

## Completion note

2026-07-20: Added the self-contained current schema at
`src-tauri/schema/asynchronous-agent-chat.sql`. It defines immutable public
role summaries, channel counters and directory state, dual session cursors,
and coalesced delivery state alongside the UUID, UTC timestamp, foreign-key,
working-directory, and direct-message guards. A fresh SQLite database is
created directly from this source; focused raw-SQL checks covered role, count,
cursor, delivery, partial-index, and direct-message constraints.

2026-07-20 (review follow-up): Tightened delivery reasons to an exact,
duplicate-free JSON set enforced on inserts and updates; coupled non-null
positive bootstrap history boundaries to `joined` deliveries and made them
strictly precede the delivery high-water. The schema also allows a verbatim UNC
share root and makes job failure/timestamp shapes exclusive to their
appropriate lifecycle states.

## Archive note

This task records the implemented first-run schema source. It does not
introduce a database upgrade path or modify an existing database.
