# T18 — Invite agents with membership activity

**Status:** not started  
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
