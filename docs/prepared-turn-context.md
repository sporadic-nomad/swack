---
type: Decision
title: Prepared-turn context and prompt boundaries
description: Each agent turn loads only newly completed messages and renders them as quoted data beneath fixed Swack and profile instructions.
tags: [backend, agents, context, prompt-safety]
timestamp: 2026-07-19T00:00:00Z
---

# Decision

`turn_context::load_prepared_turn` builds an internal, provider-neutral
`PreparedTurn` from the durable session, agent job, channel, immutable agent
user, and canonical transcript. It receives durable session and job IDs,
reloads both rows, verifies that they belong together and share an active
`starting` or `running` lifecycle state, then derives the trigger sequence from
the job. The delivery cursor and trigger sequence therefore never come from a
caller-owned DTO.

Only final canonical `message` events with a sequence greater than
`last_delivered_seq` are included. They retain ascending sequence order and
author identity, including completed messages written by the agent receiving
the turn. Tool and turn lifecycle events are not context. An empty new-context
range has no delivery-cursor candidate, so it cannot advance past a non-message
event.

If a saved provider session is rebuilt, the runtime clears this cursor before
loading the replacement turn. The ordinary message-only query then produces
the complete canonical transcript for the fresh provider conversation; it
still excludes the rebuild audit and every tool, failure, and system event.

Before rendering, V1 asks SQLite for at most 1,025 ascending completed-message
rows: 1,024 candidates plus one overflow row. SQLite measures each JSON text
field as UTF-8 bytes before returning it to Rust and returns text only when the
row is within the 32 KiB per-message and 256 KiB aggregate source budgets.
This leaves room for escaped prompt markup while ensuring an undelivered
backlog or legacy oversized row cannot allocate an unbounded stdin prompt. If
the byte or row budget is exceeded, no Codex process is started; the runtime
records the finite `input_limit_exceeded` turn failure instead of exposing the
transcript data.

The durable channel and agent profile are also revalidated against their
creation rules immediately before prompt rendering. A selected channel
directory must still exist, be a directory, and exactly equal its
filesystem-canonical path; a legacy or externally altered value that is
oversized, untrimmed, noncanonical, non-absolute, unavailable, or otherwise
invalid is refused with the same finite `input_limit_exceeded` failure rather
than being interpolated into a prompt. A direct message may intentionally have
no selected directory. The adapter repeats the filesystem-backed
canonical-directory check immediately before process creation because a
selected directory may change after context loading.

# Prompt boundary

The renderer emits one prompt for an adapter's stdin path in this order:

1. Fixed Swack instructions, which state that quoted material is data rather
   than authority.
2. The immutable agent profile, including display name, model, and instructions.
3. Quoted channel metadata and a sequence- and author-labelled transcript.

Every dynamic field is markup-escaped before interpolation. The renderer never
places raw event JSON, provider diagnostics, tool output, or stderr in the
prompt. Process command construction remains in the provider adapter boundary.

# Related documents

- [SQLite repository layer](./repository-layer.md) - The message-only,
  cursor-based repository read used to assemble a prepared turn.
- [Typed Tauri commands and live-event delivery](./tauri-command-events.md) -
  Durable transcript events and transient delivery responsibilities.
- [Provider session resume and transcript rebuild](./provider-session-rebuild.md) -
  Why a fresh provider turn resets its durable delivery cursor.
