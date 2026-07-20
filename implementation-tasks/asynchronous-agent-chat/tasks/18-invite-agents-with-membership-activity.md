# T18 — Invite agents with membership activity

**Status:** complete
**Depends on:** T04, T11

## Goal

Create channel invitations as durable join activity and session bootstrap.

## Scope

- Update `invite_agent_to_channel` to create membership, session, and a typed
  `member_joined` event in one transaction.
- Create the new session's joined/bootstrap delivery and coalesce the
  membership change to existing active sessions.
- Preserve availability gates and defer all emission/wake work until commit.

## Acceptance criteria

- Inviting an agent immediately gives it a joined delivery with history.
- Existing agents receive a coalesced roster update, never a pre-commit wake.

## Completion note

2026-07-21 — Invitations now use one immediate transaction to create the
membership and session, append typed `member_joined` activity, queue the new
session's joined/bootstrap delivery, and coalesce a roster refresh to existing
sessions. The service emits the committed event, every affected delivery and
session reconciliation record, and deduplicated worker wakes only after that
transaction commits. Focused service coverage verifies this publication order
and both delivery kinds.
