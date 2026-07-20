# T19 — Create direct messages with joined deliveries

**Status:** not started  
**Depends on:** T04, T09, T11

## Goal

Apply the membership-activity model to one-agent direct-message rooms.

## Scope

- Update `create_direct_message` to create membership-backed sessions and a
  joined delivery in its durable transaction.
- Keep the one-agent constraint and implicit-address semantics intact.
- Preserve availability gates and post-commit notifications/wakes.

## Acceptance criteria

- Creating a direct message initializes its agent without needing a first
  ordinary post.
- Local posts in that room are always required work for its sole agent.
