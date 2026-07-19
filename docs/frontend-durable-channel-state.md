---
type: Decision
title: Durable frontend channel state
description: The Svelte channel UI reads canonical Tauri command data, reconciles durable notifications, and keeps live agent output transient.
tags: [frontend, svelte, tauri, channels, events]
timestamp: 2026-07-19T00:00:00Z
---

# Decision

The channel page uses [`src/lib/tauri-client.ts`](../src/lib/tauri-client.ts)
as its only Tauri boundary. The module mirrors every implemented Rust command,
DTO, safe application error, and frontend event envelope. Page components do
not issue raw `invoke` calls or accept unvalidated event payloads.

# Canonical read model

On first mount, browser reconnect, and return to a visible window, the page
loads all of the following independently of Codex availability:

- the launch-scoped availability snapshot;
- the durable channel list and the global agent-user list;
- the locally remembered selected durable channel, if it still exists;
- its newest transcript page, an older-page keyset cursor, invited-agent
  summaries, and each channel member's explicit durable session.

The selected-channel preference only identifies which already-durable channel
to reopen. SQLite command responses remain the source of truth for the sidebar,
members, sessions, and transcript. The page sorts the keyset transcript by its
canonical `seq` before rendering it. Its accessible “Load earlier messages”
control requests the next `before` page using the oldest received sequence,
then de-duplicates and merges it by durable event ID before display.

# Event reconciliation

The page listens for the four event names in
[Typed Tauri commands and live-event delivery](./tauri-command-events.md).
It filters every event by the selected channel. Durable channel-event, job, and
session notifications are reconciliation hints: the page reloads the canonical
transcript and sessions instead of treating notification ordering as history.

`agent-output` remains intentionally separate from the durable transcript. It
is shown only as a temporary live delta when both its channel and session match
the selected channel's known invited session. It is cleared on reconnect,
canonical transcript reload, or channel switch. It is never merged into a
persisted message.

# Dispatch and availability

Posting a message always sends an explicit list of selected invited agent IDs.
The UI defaults that list to the selected channel's invitations and lets the
user remove or restore each target; refreshed membership automatically adds
new invitations and drops removed ones while retaining the user's exclusions.
An empty list deliberately creates a human-only message according to the typed
command contract.

When Codex is unavailable, history and member browsing remain enabled. The
composer and target controls are disabled, and the page exposes a recheck
control that calls only `recheck_codex_availability`. Safe backend command
errors are rendered without exposing raw Tauri, SQLite, filesystem, or process
diagnostics.

# Related documents

- [Typed Tauri commands and live-event delivery](./tauri-command-events.md) -
  Command and notification contracts implemented by the frontend client.
- [Launch-scoped Codex availability](./codex-availability.md) - Read-only
  behavior and the fixed availability recheck policy.
- [Definitions](./definitions.md) - Shared durable channel and agent terms.
