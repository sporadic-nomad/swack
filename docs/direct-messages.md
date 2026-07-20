---
type: Decision
title: Durable direct messages
description: Each agent can have one private channel-backed direct message with an optional Codex working context.
tags: [backend, frontend, direct-messages, agents]
timestamp: 2026-07-20T00:00:00Z
---

# Decision

A direct message is a private, durable conversation between the local user and
one immutable agent user. It reuses the existing channel transcript, agent
session, job, runtime, retry, and event delivery mechanisms rather than
creating a second message pipeline.

## Identity and persistence

- An agent user has at most one direct message in the workspace.
- The `direct_messages` table maps that agent user to its backing channel and
  requires the agent's matching channel membership and durable session.
- The direct-message channel has exactly that one agent membership. The
  repository and a SQLite trigger both reject later invitations.
- Existing workspace-channel records remain unchanged. `list_channels` returns
  ordinary channels and direct-message summaries separately so the UI never
  shows the backing channel twice.

## Creation and dispatch

Selecting an agent without a direct message opens a focused setup dialog. The
user may choose an existing absolute directory for Codex's working context or
leave it unset for a general conversation; Swack does not silently borrow the
currently selected channel's directory. When unset, Codex runs without a
`--cd` argument but starts in Swack's neutral app-data `general-codex`
directory rather than the desktop launch directory. That directory is not a
sandbox or security boundary. Swack also passes Codex's
`--skip-git-repo-check` flag for every turn, so this neutral direct-message
directory and user-selected non-repository contexts can run.

`create_direct_message` is availability-gated, creates the backing channel,
membership, idle session, and mapping in one transaction, and returns the
existing conversation when the agent already has one. The initial idle session
emits the usual committed session update; no Codex process starts until a
message is posted.

Every direct-message post must explicitly target the mapped agent user. The
backend enforces the exact one-ID target list before appending an event, so a
malformed frontend request cannot create a human-only direct message or target
another agent. The composer supplies that target automatically and has no
mention UI in a direct conversation.

Transcript reads remain available while Codex is unavailable. Direct-message
creation, posting, and retry retain the normal availability gates.

# Related documents

- [Definitions](./definitions.md) - Shared conversation terminology.
- [SQLite repository layer](./repository-layer.md) - Transaction and query
  ownership for durable direct messages.
- [Typed Tauri commands and live-event delivery](./tauri-command-events.md) -
  Command and post-commit notification rules.
- [Durable frontend channel state](./frontend-durable-channel-state.md) - UI
  selection and forced-target behavior.
