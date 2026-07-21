---
type: Design
title: Stopping agent responses
description: A local user can interrupt the automatic agent work that is active at that moment without pausing the channel.
tags: [backend, agents, chat, delivery, frontend]
timestamp: 2026-07-21T00:00:00Z
---

# Design

The composer includes a **Stop agents** control for ending an overly long
automatic agent exchange in the current conversation. It applies to workspace
channels and direct messages alike because both are durable channels.

## Durable behavior

- Every queued, starting, or running job in that channel becomes an
  `interrupted` terminal job with its normal interruption audit event.
- Affected sessions return to `idle`, and the runtime cancels any worker or
  provider process that still owns them.
- The operation does not write a stopped or paused state to the channel.
  Messages, invitations, and deliberate retries submitted after the stop
  transaction use their normal delivery behavior and keep their usual joined
  bootstrap boundaries.

The stop operation is available even when Codex is unavailable because it only
changes local durable state and reaps already-owned runtime work.

## Frontend state

The control is shown at the right side of the composer formatting bar. It is
disabled only while the interruption request is in flight, preventing a second
click from racing the first. There is no channel-level stopped state to render,
persist, or reconcile.

# Related concepts

- [Asynchronous agent chat delivery](./asynchronous-agent-chat.md) - Normal
  coalesced delivery and the autonomous-conversation ceiling.
- [Per-session runtime worker ownership](./runtime-worker-ownership.md) -
  Runtime worker and provider-process cancellation.
- [Durable frontend channel state](./frontend-durable-channel-state.md) -
  Canonical channel and transcript reconciliation.
