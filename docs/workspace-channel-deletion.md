---
type: Decision
title: Workspace channel deletion
description: Workspace channels can be permanently removed only after explicit confirmation and when no agent turn is active.
tags: [channels, deletion, frontend, sqlite]
timestamp: 2026-07-20T00:00:00Z
---

# Decision

Swack supports permanent deletion of **workspace channels**. Direct messages
are deliberately excluded: their private one-agent mapping has a separate
durable lifecycle and the UI does not offer a delete control for them.

Each workspace channel name in the sidebar exposes an accessible context menu
through right-click, the Context Menu key, or Shift+F10. Its **Delete channel**
action opens a focused native confirmation dialog bound to that channel's
identity, so it can safely target an unselected channel and switching selection
cannot retarget a dialog already open. The channel-header control provides the
same confirmation for the currently selected workspace channel. The dialog
clearly states that deletion cannot be undone and does not close by Escape or
another dismissal action while the request is in flight.

# Durable behavior

`delete_channel` is a typed Tauri command whose request contains only the
workspace channel ID. It is available even when Codex is unavailable because
it removes local records and neither starts nor wakes a provider runtime.

The repository owns one immediate SQLite transaction. It first confirms that
the ID belongs to a workspace channel, then rejects deletion with the standard
safe conflict message, “The channel has an active agent turn,” while any
related job is `queued`, `starting`, or `running`. This prevents a runtime
worker from later updating deleted records.

For an inactive workspace channel, the transaction removes its jobs, immutable
events, sessions, invitations, and finally the channel. All dependent rows are
removed explicitly because the schema uses restrictive foreign keys. Agent
profiles are global reusable data and are not deleted.

# Frontend reconciliation

After success, the route invalidates outstanding transcript reads, clears the
selected-channel preference and local per-channel state, then reloads the
canonical workspace navigation. The normal selection policy chooses a remaining
conversation when one exists; otherwise the main pane returns to its empty
state.

# Related documents

- [Durable frontend channel state](./frontend-durable-channel-state.md) -
  Selection, command, and reconciliation ownership.
- [Durable direct messages](./direct-messages.md) - Private conversation
  identity and retention rules.
- [SQLite repository layer](./repository-layer.md) - SQL ownership and
  durable repository contracts.
