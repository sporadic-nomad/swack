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
channels and direct-message entries. Workspace persistence and multi-workspace
support are planned, not implemented.

## Channel

A named conversation space for messages shared with its members. The current
UI displays example channels such as `team-chat` and `project-alpha`; messages
are currently held in local Svelte component state.

## Room

The backend domain term for a durable conversation. A room contains the user,
its configured agent sessions, and an ordered event history. A UI channel is
expected to map to a room when the backend is implemented.

## Direct message

A private conversation entry associated with an individual person in the UI.
Direct-message behavior is currently visual prototype data.

## Room event

An immutable, ordered record of activity in a room, such as a user message,
agent progress update, or agent response. Room events are planned to be the
source from which agent context and UI history are rebuilt.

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
