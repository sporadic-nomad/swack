---
type: Decision
title: Agent deletion
description: Deletion removes an inactive agent profile from active workspace use while retaining immutable history.
tags: [agents, deletion, sqlite, frontend]
timestamp: 2026-07-20T00:00:00Z
---

# Decision

Deleting an agent is a durable deactivation, rather than a physical removal of
its `agent_users` row. Immutable channel messages, sessions, and direct-message
records can therefore retain their foreign-key references without rewriting or
discarding history.

## Contract

- `delete_agent_user` accepts an agent-user ID and returns that ID after the
  profile is deactivated.
- The operation remains available when Codex is unavailable because it does not
  start a process or create runnable state.
- A profile with a queued, starting, or running turn is rejected with the safe
  `The agent has an active turn.` conflict until that turn reaches a terminal
  state.
- Active profile, direct-message, and channel-member reads omit deleted agents.
- New direct messages, channel invitations, message dispatches, and job retries
  reject deleted agents. Existing shared-channel history remains readable.

## UI workflow

The direct-message agent entry opens its context menu on right click or the
keyboard context-menu command. Selecting **Delete agent** opens a native
confirmation dialog bound to that agent's durable ID. On success the route
invalidates older workspace and transcript reads, clears a selected direct
message for that agent, and reloads canonical workspace navigation.

# Related documents

- [Durable direct messages](./direct-messages.md) - The hidden direct-message
  record retains the agent's conversation history.
- [Durable frontend channel state](./frontend-durable-channel-state.md) - Route
  reconciliation and stale-response protections.
- [Typed Tauri commands and live-event delivery](./tauri-command-events.md) -
  The frontend command boundary.

## Membership activity

When the profile has no active work, deactivation appends a `member_left` event
for every affected channel, increments its participant-directory version, and
coalesces roster-refresh deliveries for remaining active agents. The command
publishes those committed records and wakes only the recipients after commit.
The deactivated profile stays in immutable history but is excluded from future
recipient snapshots and public participant reads.
