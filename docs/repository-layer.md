---
type: Decision
title: SQLite repository layer
description: Swack keeps durable agent, channel, invitation, transcript, session, and job SQL inside one Rust repository boundary.
tags: [backend, sqlite, repositories]
timestamp: 2026-07-21T00:00:00Z
---

# Decision

All application-owned SQL belongs in `src-tauri/src/repositories.rs` (or a
future focused repository submodule). Commands, services, runtime workers, and
the Codex adapter compose typed repository calls instead of issuing their own
database queries.

# Repository contract

The repository can insert private immutable global agent profiles and list only
their public summaries, create and list channels with complete invited-agent
summaries, and invite an existing agent user to an existing channel. Public
summaries include the agent's immutable display name, provider, model, and
coordination role summary, but never private provider-session instructions.
The private profile lookup is reserved for runtime/provider context assembly.
It also atomically creates or reopens one private channel-backed direct message
per agent. Channel,
direct-message, and member lists use stable creation or invitation time order
with UUID tie-breakers.

An invitation through the channel service is one immediate transaction: it
verifies the active agent user and workspace channel, inserts the immutable
membership and matching session, appends `member_joined`, and advances the
participant-directory version. If the channel already has a local-user
message, it also creates the joining agent's bootstrap job plus roster-refresh
deliveries for the existing recipients. Otherwise the sessions remain idle
until the first local-user message. If any part fails, the membership is rolled
back. Duplicate invitations return the stable conflict application error. The
repository only writes SQLite; the service publishes committed records and
wakes recipients only for queued work.

Workspace-channel creation may include a list of active agent-user IDs. It uses
one immediate transaction to insert the channel and then apply each selected
invitation with its `member_joined` activity. Because a new channel has no
local-user message, these sessions remain idle until the user posts.
If any selected profile is missing or any write fails, the entire transaction
rolls back, including the new channel. The service removes an app-generated
working directory after such a failed transaction and publishes all resulting
events, sessions, jobs, and worker wakes only after a successful commit. The
creation result re-reads the channel after the final membership event has
updated its timestamp, and returns canonical final initial jobs and sessions
rather than intermediate values that a later invitation may have coalesced.

A direct-message transaction serializes by agent user with `BEGIN IMMEDIATE`.
It returns an existing mapping unchanged or creates a channel named from the
immutable agent display name, its sole membership and idle session, the
mapping, and the `member_joined` activity together. The first local-user post
starts its normal required delivery. Normal channel listing excludes mapped
direct-message channels,
while the direct-message query returns the same trusted member and session
summary. The two navigation collections are read from one SQLite snapshot, so
a concurrent direct-message creation cannot duplicate its backing channel in
the response. A mapped channel rejects further invitations.

Direct-message working-context updates use a separate immediate transaction.
It verifies the channel has a direct-message mapping, replaces only its
canonical optional directory and `updated_at` value, then returns the updated
channel. It rejects workspace channels and does not create events, jobs, or
runtime wakeups.

Channel insertion takes a `CanonicalWorkingDirectory` value rather than a raw
frontend request string. `ChannelService` owns filesystem existence,
directory, and canonicalization checks before it constructs that repository
input.

# Transcript, session, and job contract

Canonical event appends receive a typed `NewChannelEvent` without a sequence.
The repository validates and serializes its closed payload type, then uses one
SQLite `INSERT ... SELECT ... RETURNING` statement inside the caller-owned
transaction to allocate and insert the next per-channel sequence. A convenience
wrapper opens that transaction when an append is the only write. This prevents
an allocation/read race between concurrent channel writers.

Transcript reads use `seq` keysets only. `before` pages are newest-first and
strictly precede their cursor; `after` pages are oldest-first and strictly
follow it. They request one extra record to report a continuation and never
use offset pagination. Prepared-delivery reads use the claimed job's
high-water sequence: a joined delivery reads message-only history through its
bootstrap boundary, while current activity reads messages plus typed membership
events after the effective activity cursor. Both sections are ascending,
bounded independently by row count, per-message bytes, and aggregate message
bytes before JSON crosses into Rust. Lifecycle and tool events cannot become
Codex context.

Channel transcript reads first validate the channel, so a valid channel with no
events is distinguishable from an unknown channel. They also load the active
invited-member summaries for that channel in stable invitation order, providing
the UI with trusted agent identities and session summaries instead of relying
on event payloads to reconstruct authors. A separate public historical-agent
directory includes deactivated memberships so saved author labels and resolved
mentions remain stable without returning those agents as active members or
exposing their private instructions.

The repository exposes stable FIFO reads for a session's queued jobs, session
lookup by its invited `(channel, agent user)` pair or durable session ID, job
lookup by durable job ID, and startup recovery for `starting` and `running`
jobs. Recovery uses one immediate SQLite transaction to mark every such job
`interrupted`, retain its original start time and attempt count, add the safe
interrupted failure and finish time, append its typed `turn_interrupted` event,
and mark its session `failed`. It deliberately leaves queued jobs untouched
and never dispatches them.

Explicit retry also uses an immediate transaction. Only a `failed` or
`interrupted` job can be retried. With no queued successor, the same durable
row retains its `created_at` FIFO key and delivery high-water, increments its
attempt count, clears failure/start/finish fields, and returns its session to
`queued`. If new activity already created the one allowed queued follow-up,
that successor covers the failed range; retry increments its attempt count and
returns it with the session to `queued`, while retaining the predecessor as a
terminal audit. All other job states return the stable conflict error.

Posting a local-user message starts a SQLite immediate write transaction before
it validates the channel and every explicit target agent against
`agent_sessions`. This serializes concurrent posts before any validation read
can become stale. Only after all targets resolve to invitations does it append
the typed `message` payload and insert one `queued` job for each resolved
session. The resolved session IDs retain the request's target order; an empty
target list still validates the channel and writes an ordinary human-only
message.

Before target-session lookup, direct-message posts require the exact one-item
target list for the mapped agent. This keeps a direct conversation from
accepting a human-only message or dispatching to another agent even when a
frontend client is malformed.

Lifecycle updates are explicit guarded operations. A job or session transition
sets the complete requested durable state only when its expected prior status
matches and returns whether it did. Job failures use the typed
`SanitizedFailure` JSON value; provider-session IDs and timestamps are bound as
typed values. Delivery-cursor advancement is a separate guarded update: the
target must be a later, existing `message` event in that session's channel, so
callers cannot advance a cursor to a tool or lifecycle event. Prompt acceptance
advances that message cursor only to the latest message actually quoted to the
provider, including joined-session history, and advances the separate activity
cursor through the claimed high-water. A membership-only delivery consequently
advances no fabricated message cursor. A running claim already covered by its
activity cursor completes with its terminal audit lifecycle without starting a
provider.

For a running turn, the repository also owns three guarded immediate
transactions: prompt-acceptance cursor advancement, compact normalized tool
lifecycle appends, and terminal success or failure. Terminal success inserts
the final agent message before `turn_finished`, then commits job completion and
an idle session together. Terminal failure inserts only `turn_failed` with a
fixed `SanitizedFailure`, then commits failed job and session states; it never
receives live delta text or provider diagnostics.

When a running resumed turn receives the finite unavailable-session category,
the repository owns one additional guarded immediate transaction. It appends
the typed `session_rebuilt` audit event, clears the provider session ID, and
resets the delivery cursor to zero while leaving the job and session `running`.
The runtime can then reload a complete message-only prepared turn for a fresh
provider process without requeuing or incrementing the job.

# Related documents

- [First-run SQLite schema bootstrap](./database-bootstrap.md) - The schema
  and storage validation used by repository queries.
- [Backend test database helper](./backend-test-database.md) - Isolated,
  current-schema SQLite instances for repository tests.
- [Provider session resume and transcript rebuild](./provider-session-rebuild.md) -
  Provider-only context recovery under the running-job guard.

## Asynchronous delivery contract

The repository allocates canonical message and membership sequences and
coalesces each activity into at most one queued delivery per active session,
but only after a channel has a local-user message. This durable gate applies to
join and leave activity as well as joining-session bootstrap work.
Each job has a high-water sequence, canonical reason set, optional joined
history boundary, and durable `eligible_at` deadline. The first activity starts
a randomized one-to-three-second batch window. Later activity before delivery
advances that row and unions reasons without extending the deadline; activity
during a running turn creates one future queued delivery instead.

Invitation, first direct-message creation, and agent deactivation each commit
their membership event and any eligible recipient deliveries in the same
transaction. The service publishes returned records and wakes recipients only
after commit.
