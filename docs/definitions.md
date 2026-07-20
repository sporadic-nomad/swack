---
type: Reference
title: Swack Definitions
description: Shared terms and domain concepts used by the Swack application.
tags: [swack, terminology, domain]
timestamp: 2026-07-18T00:00:00Z
---

# Purpose

This document defines the vocabulary used across the Swack UI, native
application layer, and planned durable multi-agent backend. Terms describe the
current prototype unless explicitly marked as planned.

# Terms

## Swack

The desktop team-chat application prototype. Swack is intended to provide a
local chat workspace where a user can communicate with one or more coding
agents.

## Workspace

The top-level Swack environment shown in the desktop UI. A workspace contains
durable channels and direct-message entries. Multi-workspace support is
planned, not implemented.

## Channel

A named durable conversation space for messages shared with its invited
agents.

## Room

The backend domain term for a durable conversation. A room contains the user,
its configured agent sessions, and an ordered event history. A UI workspace
channel or direct message maps to one durable room.

## Direct message

A private, durable conversation between the local user and one agent. It has
one backing channel, one agent session, an optional Codex working context, and
the same ordered event history as a workspace channel.

## Room event

An immutable, ordered record of activity in a room, such as a user message,
agent progress update, or agent response. Room events are the durable source
from which agent context and UI history are rebuilt.

Message events carry frontend-resolved `addressed_agent_user_ids` alongside
their visible text; those IDs describe reply obligations and are never inferred
from text. `member_joined` and `member_left` are typed system-authored activity
events. They remain available to delivery reconciliation while staying out of
the visible message transcript.

## Agent

A configured coding-agent participant that can receive room context and
produce progress or final responses. The first implementation is intended to
support multiple provider CLIs through a common adapter contract.

## Agent session

The durable context and runtime state for one agent in one room. Sessions are
independent even when the same provider or agent configuration is used in
multiple rooms.

## Provider adapter

A backend boundary that translates Swack's internal agent protocol to a
specific coding-agent CLI, such as Codex or Claude Code. Provider-specific
process details should not leak into room or persistence logic.

## Tauri command

A typed operation exposed by the Rust application layer for the Svelte UI to
invoke. The UI should use Tauri commands/events for native and backend work
rather than executing shell commands directly.

## Knowledge wiki

The OKF-formatted Markdown bundle in [`docs/index.md`](./index.md). Each
non-reserved Markdown file is a concept document with YAML frontmatter and a
required `type`; `index.md` provides progressive disclosure for the directory.

# Related documents

- [Backend architecture plan](../BACKEND_ARCHITECTURE.md) - Detailed design
  for durable rooms, agent sessions, event delivery, and provider adapters.
