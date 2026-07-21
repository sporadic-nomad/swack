---
type: Decision
title: Durable direct messages
description: Each agent can have one private channel-backed direct message with an optional Codex working context.
tags: [backend, frontend, direct-messages, agents]
timestamp: 2026-07-21T00:00:00Z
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

Selecting an agent without a direct message creates and opens a general
conversation immediately; Swack does not silently borrow the currently
selected channel's directory. The direct-message header's folder control opens
a native directory picker so the user can select or replace Codex's working
context after the conversation exists. A selected directory is persisted only
for that direct message. When no context is set, Codex runs without a `--cd`
argument for a fresh turn and starts in Swack's neutral app-data
`general-codex` directory rather than the desktop launch directory. Resumed
turns use that directory as their operating-system working directory because
`exec resume` has no `--cd` option. That directory is not a sandbox or security
boundary. Swack also passes Codex's
`--skip-git-repo-check` flag for every turn, so this neutral direct-message
directory and user-selected non-repository contexts can run.

`create_direct_message` is availability-gated, creates the backing channel,
membership, mapping, `member_joined` activity, and queued joined/bootstrap
delivery in one transaction, and returns the existing conversation when the
agent already has one. The service emits committed event, job, and session
updates and wakes the agent after that commit; it does not start Codex
synchronously.

Every direct-message post must explicitly target the mapped agent user. The
backend enforces the exact one-ID target list before appending an event, so a
malformed frontend request cannot create a human-only direct message or target
another agent. The composer supplies that target automatically and has no
mention UI in a direct conversation.

Transcript reads remain available while Codex is unavailable. Direct-message
creation, posting, and retry retain the normal availability gates. Replacing a
saved direct-message working context is a configuration-only write: it remains
available offline, starts no process, and affects later prepared turns rather
than an already running process.

# Related documents

- [Definitions](./definitions.md) - Shared conversation terminology.
- [SQLite repository layer](./repository-layer.md) - Transaction and query
  ownership for durable direct messages.
- [Typed Tauri commands and live-event delivery](./tauri-command-events.md) -
  Command and post-commit notification rules.
- [Durable frontend channel state](./frontend-durable-channel-state.md) - UI
  selection and forced-target behavior.

## Joined delivery and addressing

Creating a direct message atomically creates its membership, `member_joined`
event, joined/bootstrap delivery, and queued session. The agent can therefore
initialize without waiting for an ordinary post. Every local post carries the
sole agent's durable ID as an address, making a visible reply mandatory while
still using the same all-participant delivery model as workspace channels.
