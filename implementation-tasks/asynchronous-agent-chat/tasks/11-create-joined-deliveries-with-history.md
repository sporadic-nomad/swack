# T11 — Create joined deliveries with history

**Status:** not started  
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
