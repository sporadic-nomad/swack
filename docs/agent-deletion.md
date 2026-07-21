---
type: Decision
title: Agent deletion
description: Deletion deactivates an agent profile, interrupts its active turns, and retains immutable history.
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
  require a provider to accept new work.
- A profile with queued, starting, or running turns can still be deleted. The
  deletion transaction changes every such job to `interrupted`, records its
  system `turn_interrupted` event, marks its affected session `failed`, and
  deactivates the profile together. It also records `member_left` activity for
  every affected channel and queues roster-refresh delivery for remaining
  active participants.
- Once the transaction commits, the command stops and reaps the affected
  in-memory workers and provider processes before it notifies the frontend of
  the committed interruption records.
- Active profile, direct-message, and channel-member reads omit deleted agents.
- New direct messages, channel invitations, message dispatches, and job retries
  reject deleted agents. Existing shared-channel history remains readable.

## UI workflow

The direct-message agent entry opens its context menu on right click or the
keyboard context-menu command. Selecting **Delete agent** opens a native
confirmation dialog bound to that agent's durable ID. The dialog explains that
deletion interrupts active turns rather than asking the user to wait for them.
On success the route invalidates older workspace and transcript reads, clears a
selected direct message for that agent, and reloads canonical workspace
navigation.

# Related documents

- [Durable direct messages](./direct-messages.md) - The hidden direct-message
  record retains the agent's conversation history.
- [Durable frontend channel state](./frontend-durable-channel-state.md) - Route
  reconciliation and stale-response protections.
- [Typed Tauri commands and live-event delivery](./tauri-command-events.md) -
  The frontend command boundary.
- [Per-session runtime worker ownership](./runtime-worker-ownership.md) -
  Worker and provider-process cancellation after durable deactivation.
