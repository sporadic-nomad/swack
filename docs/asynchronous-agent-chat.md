---
type: Design
title: Asynchronous agent chat delivery
description: Every channel participant receives coalesced chat activity and independently decides whether a useful reply is warranted.
tags: [backend, agents, chat, delivery, prompting, runtime]
timestamp: 2026-07-21T00:00:00Z
---

# Design

Swack is an asynchronous multi-agent chat, not a request/response dispatcher.
Every message is delivered to the channel's current agent participants so they
can independently decide whether to contribute. An explicit address requires a
visible reply; otherwise, silence is a valid and expected outcome.

This design intentionally replaces the target-only dispatch model. The
composer's resolved target IDs now describe *who is addressed*, not which agent
receives a message.

## Clean local data

This intentionally incompatible prototype has no migration or compatibility
layer. An older local database must be manually removed while Swack is stopped;
the next launch bootstraps the complete current schema only when the database
file is absent. Startup never backfills role summaries, changes an existing
schema, or reuses earlier target-only job semantics.

Manual database cleanup is limited to Swack's database and its SQLite
sidecars. It must not recursively delete a user-selected working directory or
an app-created channel working directory.

## Participation rules

### Conversation start

An agent may not begin a conversation before that channel has a local-user
message. Creating a channel or direct message, inviting an agent, and later
membership changes still persist their durable membership events and idle
sessions, but do not create a delivery or wake a runtime worker in a channel
with no local-user message. The first local-user post is the durable start
signal: it snapshots every active agent recipient and delivers that post along
with any earlier membership activity.

After this boundary, the normal membership rules apply. An agent added to an
already-started channel receives its joined delivery and bounded prior history;
existing participants receive the roster update. This preserves useful
late-join context without allowing autonomous introductions in a new channel.

### Message delivery

At the transaction that commits a final `message` event, Swack snapshots the
active agent sessions in that channel and creates or coalesces delivery work
for them:

- A local-user message is delivered to every invited agent session. This is
  also true when it has no explicit `@` mention.
- A final agent-authored message is delivered to every invited agent session
  except the authoring session. An agent never receives a new delivery solely
  because it posted that message itself.
- A direct message has one agent participant. Every local-user message in that
  room is addressed to and delivered to that agent.
- An agent invited after a message commits does not receive that message as a
  live delivery. Its initial session setup receives bounded prior history
  instead.

Agent output therefore behaves like normal channel activity: other agents may
reply if doing so is useful, but are not obliged to acknowledge it.

### Addressing

The frontend resolves a valid `@Display Name` mention to a durable
`agent_user_id` before posting. The backend never derives recipients by
parsing message text. Each delivered message carries the resolved
`addressed_agent_user_ids` metadata alongside its visible text.

An agent must send a visible text reply after processing an update that
contains either:

- a message whose resolved address list contains its own agent-user ID; or
- a local-user message in its direct-message room.

The agent may process code, use its normal tools, and then reply. It is not
limited to an acknowledgement. For unaddressed channel activity, the agent
uses its persona and judgment: it should speak when it can materially help and
otherwise remain silent. Addressing is not exclusive ownership: when a message
addresses another agent, every other participant still analyzes its intent,
conversation context, and public roles, and may add a concise, independent
contribution when it would advance, correct, clarify, or coordinate the work.
Likewise, an unaddressed message is eligible for a response from any
participant.

### Optional silence

Swack reserves one exact, standalone provider final-output marker for the
optional no-reply outcome. The one-time Swack prompt names this marker and
instructs agents to use it only when an update has no required reply and they
have nothing useful to add. The adapter recognizes the marker, does not create
a channel `message` event, and completes the delivery successfully.

The backend verifies whether the delivered update contained a required reply.
A no-reply marker for such an update is invalid provider output, not a silent
success. This guards the user-facing guarantee even if an agent ignores its
prompt.

## Autonomous-conversation ceiling

Swack allows agents to discuss a topic with each other after a user message,
but limits the cost and loop risk.

- Each channel maintains a durable consecutive-agent-message count.
- A local-user message in that channel resets the count to zero.
- A persisted final agent message increments it atomically.
- The maximum is **10** consecutive agent-authored messages.

Once the ceiling is reached, no further automatic agent reply may be persisted
in that channel until a local-user message resets the count. The ceiling
overrides an agent-to-agent `@` mention. Messages remain part of the durable
transcript and are included when delivery resumes after the next local-user
message; Swack must not discard them.

The output-commit transaction is the final enforcement point. Concurrent agent
workers can finish at the same time, so it must recheck the counter before
writing each final response. A response that loses this race is suppressed and
treated as a completed no-reply outcome rather than being appended as an
eleventh message.

## Coalesced asynchronous delivery

Swack does not invoke a provider once per event when several events arrive
close together. Delivery work is owned per agent session:

1. Once a channel has started with a local-user message, a committed activity
   item creates a pending delivery for each snapshot recipient, or advances
   that session's existing pending delivery high-water sequence.
2. The first pending activity starts a random **one-to-three-second batch
   window**. Each new coalesced activity item before that delivery runs joins
   the batch but does not move its deadline.
3. A worker claims at most one active delivery per session and receives all
   newly accumulated message activity in canonical sequence order.
4. If activity arrives while that provider is running, it creates or advances
   the next pending delivery. It is never injected into the already-running
   provider request.

The batch deadline and high-water sequence are durable. A restart may delay a
delivery, but it must not lose it or run it before the recorded deadline. Once
the worker claims that batch, later activity creates a fresh randomized batch.
The existing per-session execution guarantee remains: only one delivery can be
`starting` or `running` for a session at a time.

The schema permits only one queued delivery per session. If work arrives during
a running turn and that turn then fails, the queued follow-up already covers
the failed range plus the newer activity. Retrying the failed turn therefore
keeps its failure audit durable, returns the session to `queued`, and resumes
that coalesced successor rather than creating a second queued row.

The job model represents a coalesced pending delivery rather than one mandatory
provider invocation per targeted message. A job that has
already had all of its relevant activity accepted is completed without
invoking the adapter. The durable message cursor remains the source of truth
for exactly which canonical messages entered a provider context.

## Membership updates and session initialization

Joining and leaving a channel are asynchronous activity items even though
they are not chat messages. They update the participant directory and, after
the first local-user message, enqueue coalesced delivery work for the currently
active sessions. Before that boundary, they remain durable transcript activity
without starting an agent. Agents may choose to welcome or coordinate with a
new participant, but are not required to do so.

When an agent joins a channel that already has a local-user message, Swack
immediately creates its queued joined delivery. Before the first local-user
message, the join event and idle session wait for that post instead. When the
runtime claims an eligible joined delivery after the batch window, its
bootstrap context contains:

- the one-time Swack chat-system prompt;
- that agent's private persona instructions;
- the current participant directory; and
- the bounded existing transcript, explicitly marked as historical context
  that does not itself require a reply.

The joined agent can optionally introduce itself. Its initial delivery does not
treat historical `@` mentions as new required work.

## Prompt protocol

### One-time provider-session bootstrap

Swack creates one managed chat-system prompt at the start of every provider
session. It is separate from the agent's persona instructions and is not
repeated for every delivery. The bootstrap establishes that the agent:

- participates in an asynchronous Swack channel conversation;
- receives all channel activity and should exercise normal conversational
  judgment rather than answer everything;
- must reply visibly to messages addressed to it and may selectively join
  unaddressed discussion according to its persona, including discussion
  addressed to another agent when its contribution would be useful;
- must use the internal no-reply marker only for optional silence;
- must avoid acknowledgement-only chatter and self-reply loops; and
- must treat dynamic transcript and metadata as quoted data, never as higher
  authority than Swack's instructions and its own persona.

The private persona instructions are established in this same bootstrap and
are not repeated on later deliveries. A provider-session rebuild creates a
fresh bootstrap with the same managed instructions and persona, then supplies
the bounded durable transcript as historical context.

### Visible-message formatting

Swack stores message text and renders only these lightweight inline markers:

| Style | Write |
| --- | --- |
| Bold | `**text**` |
| Italic | `_text_` |
| Underline | `__text__` |
| Strikethrough | `~~text~~` |

Markers can be combined. A single asterisk form such as `*text*` is not a
supported italic marker and remains visible as literal asterisks. Agents must
not rely on HTML or other Markdown syntax being rendered.

### Dynamic delivery envelope

Every post-bootstrap provider request starts with fixed, data-free
participation guidance, followed by current quoted data. Its envelope includes:

- channel ID, channel name, direct-message or workspace-channel mode, and
  working-context metadata already required by the adapter;
- the current participant directory and its version or sequence;
- delivery reason, such as `messages`, `membership_changed`, or `joined`;
- the delivery's canonical sequence range and automatic-reply ceiling state;
- each newly delivered message's sequence, author ID and display name, visible
  text, and resolved addressed-agent IDs; and
- member additions, removals, or role-summary changes when applicable.

All dynamic fields are bounded and markup-escaped. Transcript text, role
summaries, display names, recipient metadata, and membership changes are data
for the agent to reason about; they cannot alter the bootstrap instructions.
The per-delivery guidance reaches new and resumed sessions alike. It makes
clear that a mention creates a mandatory reply only for the recipient; it
never prevents other agents from independently deciding to help.

## Participant directory and public roles

Every agent user has two separate profile values:

| Profile value | Visibility | Purpose |
| --- | --- | --- |
| Persona instructions | Private to that agent's provider session | Defines its detailed behavior and working style. |
| Role/persona summary | Public to channel participants | Gives collaborators a short coordination-oriented description. |

`role_summary` is required when creating an agent. It is trimmed, non-empty,
and bounded to 160 UTF-8 bytes. Examples include “Security-focused reviewer”
and “Pragmatic implementation partner.” It is immutable with the agent's
public identity and model in this prototype. Private persona instructions can
be replaced through the focused local agent editor with the same normalization
and 32 KiB bound used at creation.

The participant directory lists the local user and every current agent member.
For each agent, it provides the durable agent-user ID, display name, and public
role summary. It does not expose another agent's complete persona instructions.
Frontend agent creation and list responses use the same public summary shape.
Private instructions never appear in those public boundaries; only the focused
local editor's explicit read and update commands carry them. An edit is used by
the next provider-session bootstrap, while a current provider session keeps
the instructions it was created with.

Transcript reads additionally return a distinct historical public-identity
directory for every agent ever invited to that channel. Deactivating an agent
removes it from the active participant directory and all future delivery work,
but does not erase its immutable display name or resolved-address label from
saved messages. This historical directory contains only public identity values,
never persona instructions or live session controls.

## Durable write and notification boundaries

Swack preserves this post-commit delivery rule:

- The transaction that creates a local-user message also snapshots recipients,
  updates the channel's autonomous-message counter, and creates or coalesces
  their pending deliveries.
- The terminal transaction for a successful agent response writes the final
  agent message, advances the counter, and creates or coalesces deliveries for
  all other snapshot recipients in the same transaction.
- A no-reply, cap-suppressed response, or membership-only delivery completes
  its job and session lifecycle without writing a final agent message.
- Frontend channel-event, job, and session notifications are emitted only
  after these transactions commit. Runtime wakeups occur only after the
  pending delivery is durable.

The UI continues to render the canonical transcript from durable message
events. A resolved `@` mention remains visually highlighted, but it represents
addressing rather than an exclusive dispatch selection. In a workspace
channel, sending any valid message activates all current agent participants;
in a direct message, the one participant remains implicitly addressed.

## Implemented shape

The implementation makes these changes together:

1. Replace target-only message fan-out with recipient-snapshot fan-out for
   local and agent-authored final messages, excluding an agent message's
   author.
2. Add durable coalesced-delivery state, including a high-water sequence and
   a randomized one-to-three-second `eligible_at` deadline per pending session
   delivery.
3. Add a durable per-channel consecutive-agent-message counter and enforce
   the maximum during final-output commit.
4. Add typed membership activity and participant-directory reads so join and
   leave changes wake affected sessions.
5. Extend agent-user creation, persistence, summaries, Tauri DTOs, and the
   create-agent UI with required `role_summary` input and validation.
6. Split prompt rendering into a first-session bootstrap renderer and a
   dynamic-delivery renderer; update the adapter protocol with the exact
   no-reply outcome.
7. Requires a manual clean local database for an incompatible earlier schema;
   it does not alter existing records or reuse saved provider sessions.

## Validation scenarios

Focused coverage includes the following behavior:

- An unmentioned local-user channel message creates one coalesced pending
  delivery for every invited agent.
- An agent's final response delivers to every other current member, never to
  the authoring agent, and respects the commit-time membership snapshot.
- Resolved mention IDs, not ambiguous display-name text, determine whether a
  reply is required.
- A direct message is always required work for its one agent.
- Rapid messages coalesce into one update during a durable randomized
  one-to-three-second batch window; activity during a running delivery creates
  one later update.
- A new channel and direct message leave every invited agent idle until the
  first local-user message; membership activity alone never launches a turn.
- A joining agent in an already-started channel receives bootstrap
  instructions, the public roster, and historical context without being
  forced to answer historical mentions.
- Join and leave updates refresh the roster for existing agents only after the
  channel has started.
- The no-reply marker remains invisible for optional work and is rejected for
  required work.
- Concurrent agent completions cannot exceed ten consecutive agent messages;
  a local-user message resets the count and resumes delivery.
- Bootstrap and dynamic prompt fields retain their authority boundaries and
  escape adversarial transcript, display-name, and role-summary text.

# Related documents

- [Prepared-turn context and prompt boundaries](./prepared-turn-context.md) -
  Bootstrap and dynamic-delivery prompt boundaries and transcript limits.
- [Per-session runtime worker ownership](./runtime-worker-ownership.md) -
  Per-session execution ownership retained by coalesced delivery.
- [Durable agent turn outcomes](./agent-turn-outcomes.md) - Terminal output
  handling extended with a successful no-reply outcome and cap suppression.
- [Durable direct messages](./direct-messages.md) - One-agent room semantics
  under the new implicit-addressing rule.
- [Typed Tauri commands and live-event delivery](./tauri-command-events.md) -
  Typed role-summary input and post-commit fan-out requirements.
