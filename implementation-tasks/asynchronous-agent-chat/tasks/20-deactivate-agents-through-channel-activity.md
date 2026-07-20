# T20 — Deactivate agents through channel activity

**Status:** not started  
**Depends on:** T05, T10, T15

## Goal

Turn global agent deactivation into channel-aware durable membership changes.

## Scope

- Retain the active-work rejection guard before deactivation.
- Append `member_left` activity for each active membership and deactivate the
  memberships without rewriting historical messages or deleting profiles.
- Exclude the agent from subsequent recipient snapshots and participant reads.
- Coalesce directory updates to remaining active sessions.

## Acceptance criteria

- A successful deactivation refreshes every affected roster after commit.
- Historical transcript authorship remains intact and inactive agents receive
  no future delivery.
