---
type: Decision
title: Prepared delivery context and prompt boundaries
description: Each agent delivery loads bounded historical and current activity beneath fixed Swack, profile, and per-delivery participation instructions.
tags: [backend, agents, context, prompt-safety]
timestamp: 2026-07-21T00:00:00Z
---

# Decision

`turn_context::load_prepared_delivery` builds an internal, provider-neutral
`PreparedDelivery` from the durable session, claimed delivery job, channel,
persistent agent user, participant directory, and canonical transcript. It
receives durable session and job IDs, reloads both rows, and verifies that they
belong together and share an active `starting` or `running` lifecycle state.
The activity cursor and delivery high-water therefore never come from a
caller-owned DTO.

## Delivery sections

A joined delivery may contain two separately bounded sections:

- **Historical messages** are final canonical `message` events at or before
  `bootstrap_history_through_seq`. They establish context for a new provider
  session but are explicitly non-actionable: historical address metadata never
  creates a reply obligation.
- **Current activity** contains final messages and typed `member_joined` or
  `member_left` events in ascending canonical order. It begins strictly after
  the session's activity cursor and, for a joined delivery, after the bootstrap
  boundary; it never exceeds the claimed delivery high-water sequence.

Tool and turn lifecycle events are not context. The current public participant
directory, including immutable role summaries, is read alongside the claimed
delivery. A visible reply is required only for a current message that addresses
the receiving agent, or for a current local-user message in that agent's
direct-message channel.

If a saved provider session is rebuilt, the runtime resets its message cursor
but retains the activity cursor captured before the claimed turn. The fresh
provider receives earlier final messages as non-actionable history and only
the claimed range after that boundary as current activity. This preserves the
complete canonical transcript without allowing an old address or direct-message
post to create a reply obligation for unrelated current membership work. The
message-only queries still exclude the rebuild audit and every tool, failure,
and system event.

Before rendering, each historical and current section asks SQLite for at most
1,025 ascending candidates: 1,024 rows plus one overflow row. SQLite measures
each message text field as UTF-8 bytes before returning the associated JSON to
Rust and exposes it only when the row is within the 32 KiB per-message and
256 KiB aggregate source budgets. The row, per-message, and aggregate limits
apply independently to historical messages and current activity. This leaves
room for escaped prompt markup while ensuring an undelivered backlog or legacy
oversized row cannot allocate an unbounded stdin prompt. If either section
exceeds its budget, no Codex process is started; the runtime records the finite
`input_limit_exceeded` turn failure instead of exposing the transcript data.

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

A fresh provider session receives fixed Swack instructions and the immutable
private agent profile. Every provider request, including a resumed session,
then receives fixed per-delivery participation guidance followed by the quoted
delivery envelope. The repeated guidance directs each agent to analyze every
new update and explains that an address makes a response mandatory only for
its recipient; it does not make other agents ineligible to contribute. This
allows a participation-policy refinement to reach active resumed sessions
without repeating private profile instructions. Rebuilding an unavailable
provider session uses the fresh-session form again.

The delivery envelope contains quoted channel metadata, the participant
directory, bounds and reasons for the claimed delivery, and a
sequence- and author-labelled transcript. Every dynamic field is
markup-escaped before interpolation. The renderer never places raw event JSON,
provider diagnostics, tool output, or stderr in the prompt. Process command
construction remains in the provider adapter boundary.

# Related documents

- [SQLite repository layer](./repository-layer.md) - The bounded,
  high-water-capped repository reads used to assemble a prepared delivery.
- [Typed Tauri commands and live-event delivery](./tauri-command-events.md) -
  Durable transcript events and transient delivery responsibilities.
- [Provider session resume and transcript rebuild](./provider-session-rebuild.md) -
  Why a fresh provider turn resets its durable delivery cursor.

## Asynchronous prepared deliveries

`PreparedDelivery` separates bounded pre-join message history from newly
delivered `message`, `member_joined`, and `member_left` activity through the
claimed high-water. It also carries current public participant roles, delivery
reasons, the channel mode, the autonomous-message count, and whether a visible
reply is required. History is explicitly non-actionable.

The message cursor advances only through delivered messages; the activity
cursor advances through membership-only work too. SQLite applies independent
row, per-message-byte, and aggregate-byte bounds before text reaches Rust.
