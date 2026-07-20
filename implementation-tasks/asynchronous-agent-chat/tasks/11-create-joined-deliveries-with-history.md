# T11 — Create joined deliveries with history

**Status:** complete
**Depends on:** T05, T10

## Goal

Initialize joining sessions without treating prior conversation as fresh work.

## Scope

- Capture the channel's latest message sequence immediately before a join
  activity event.
- Store it as `bootstrap_history_through_seq` on the new session's `joined`
  delivery.
- Coalesce later activity normally so it remains newly delivered work.

## Acceptance criteria

- A new agent receives bounded earlier messages as history and no historical
  mention triggers a reply obligation.
- Existing sessions receive the join as membership activity.

## Completion note

2026-07-21 — Joined activity now snapshots the latest preceding message in
the same immediate transaction, stores that sequence on the new session's
`joined` delivery, and sends the roster update only to existing sessions.
Later activity coalesces into the joined delivery while retaining the bootstrap
history boundary, so only post-join work advances its delivery high-water mark.
Focused repository coverage passes.
