---
type: Decision
title: Durable frontend channel state
description: The Svelte channel UI reads canonical Tauri command data, reconciles durable notifications, and keeps live agent output transient.
tags: [frontend, svelte, tauri, channels, events]
timestamp: 2026-07-21T00:00:00Z
---

# Decision

The channel page uses [`src/lib/tauri-client.ts`](../src/lib/tauri-client.ts)
as its only Tauri boundary. The module mirrors every implemented Rust command,
DTO, safe application error, and frontend event envelope. Page components do
not issue raw `invoke` calls or accept unvalidated event payloads.

`src/routes/+page.svelte` is the stateful coordinator for that boundary and
for channel-selection, reconciliation, and command lifecycle state. Its
workspace navigation, channel header, transcript, composer, member panel, and
focused creation and invitation dialogs live in components under
[`src/lib/components/chat/`](../src/lib/components/chat/). Components receive
typed display data and callbacks; command dispatch and durable-state
reconciliation remain in the route coordinator.

# Canonical read model

On first mount, browser reconnect, and return to a visible window, the page
loads all of the following independently of Codex availability:

- the launch-scoped availability snapshot;
- the durable channel list, direct-message summaries, and global agent-user
  list;
- the locally remembered selected durable channel, if it still exists;
- its newest transcript page, an older-page keyset cursor, invited-agent
  summaries, and each channel member's explicit durable session.

The selected-channel preference identifies the backing channel of either a
workspace channel or already-durable direct message. SQLite command responses
remain the source of truth for the sidebar, members, sessions, and transcript.
When neither the current nor remembered ID resolves to a durable conversation,
the route keeps the selection empty and renders its separate welcome surface;
an untouched first launch may select the first available conversation, but an
explicit Home choice remains on the welcome surface across workspace refreshes.
Returning Home clears the remembered selection.
The page sorts the keyset transcript by its canonical `seq` before retaining it
for reconciliation. The transcript view renders only canonical user and agent
`message` events; runtime tool, turn, failure, interruption, and session-rebuild
records remain available to the route for session and job state, but do not add
noise to the conversation. Its accessible “Load earlier messages” control
requests the next `before` page using the oldest received sequence, then
de-duplicates and merges it by durable event ID before display.

While a selected channel's existing transcript is reconciled, the UI keeps its
keyed message nodes mounted rather than replacing them with loading copy. The
loading state is shown only for an initial empty read. This prevents ordinary
durable updates from flashing the main pane or resetting its scroll position.
When the reader is already at the bottom, transient agent output and working
indicators remain pinned as they grow so they cannot make the later durable
reply appear off-screen. A reader who has scrolled up remains in place.

# Device-local unread state

The sidebar displays a numeric badge only for unread agent-authored messages
in workspace channels. It never uses membership totals as activity counts.
The page stores each channel's highest viewed event sequence in local storage,
marks the visible selected channel read after its current transcript page
loads, and asks `get_channel_unread_count` for the canonical count after each
device-local cursor. A new agent message event increments an unselected
workspace channel's badge immediately. A reply for the selected channel is
read immediately only while the desktop window is visible; a hidden selected
channel receives the same unread increment and retains it until a visible
transcript refresh. The next workspace read reconciles every count from
SQLite. Read cursors are deliberately per desktop and do not modify the shared
durable channel transcript.

# Event reconciliation

The page listens for the four event names in
[Typed Tauri commands and live-event delivery](./tauri-command-events.md).
It filters every event by the selected channel. Durable channel-event, job, and
session notifications are reconciliation hints: the page reloads the canonical
transcript and sessions instead of treating notification ordering as history.

`agent-output` remains intentionally separate from the durable transcript. It
is shown only as a temporary live delta when both its channel and session match
the selected channel's known invited session. It is cleared on reconnect or a
channel switch. A terminal event keeps only its session's live output mounted
until the canonical transcript read it schedules has applied, then removes it
in the same UI update as the saved replacement; ordinary canonical reloads
preserve concurrent sessions' live output.
It is never merged into a persisted message. The client measures UTF-8 bytes,
accepts at most 32 KiB per delta, and caps each session's accumulated visible
live output at the same 32 KiB byte limit. If its WebView cannot provide the
standard `TextEncoder` byte encoder, it rejects dynamic output rather than
falling back to UTF-16 code-unit counting. Malformed or repeated notifications
therefore cannot grow UI state without bound.

# Dispatch and availability

Posting a message always sends an explicit list of addressed invited agent IDs. The
composer derives that list from `@Display name` mentions in the submitted
draft: it offers invited-agent suggestions while the user types `@`, resolves
only complete display-name matches, preserves their first appearance order,
and sends each matching agent once. The typed request remains authoritative to
the backend; the service does not parse message text. A message with no
matching mention is an unaddressed local-user message; it is still delivered
to every active session in the channel.

Once a display name resolves, it is rendered as a distinct composer token and
is no longer treated as an active mention query after a separator or subsequent
prose. This keeps invitation-only matching feedback focused on unfinished
mentions while preserving the plain-text message sent to the backend.

When Codex is unavailable, history and member browsing remain enabled. The
composer is disabled, and the page exposes a recheck control that calls only
`recheck_codex_availability`. Safe backend command errors are rendered without
exposing raw Tauri, SQLite, filesystem, or process diagnostics. The client
accepts command errors and persisted failure messages only when their finite
code and application-owned fixed message match; any other error envelope falls
back to generic safe copy.

# V1 workspace and turn controls

The sidebar's accessible **Create agent** control opens the focused
`CreateAgentDialog`. At the `<=680px` compact sidebar width it remains the
first agent-user action before the agent avatars. Its local form collects a
display name, public role summary, private persona instructions, and one fixed
model choice:
`gpt-5.6-luna`, `gpt-5.6-terra`, or `gpt-5.6-sol`; `gpt-5.6-sol` is the
initial selection. The dialog has no Tauri import. It reports creation intent
to the route, shows safe route-owned errors, resets when reopened, and blocks
close, Escape dismissal, and duplicate submission while a creation request is
in flight.

Agent-profile creation is the deliberate availability exception. When Codex is
unavailable, the dialog presents an advisory but leaves the form enabled: the
typed command persists only a profile and does not start Codex or
make runnable channel state. On success, the route first invalidates all
workspace reads that began before the write, appends the returned canonical
agent to `agentUsers`, and starts a non-blocking successor workspace read. This
ordering prevents a late `list_agent_users` response from erasing the new
sidebar entry while the successor read remains responsible for clearing the
loading state. The dialog resets and closes after that successful result; a
safe failure instead leaves it open with its entered values for correction.

Agent avatar colours are a device-local presentation preference stored in
local storage by the route, not part of the durable agent profile. Existing
assignments are retained across workspace reloads. When an active agent is
created, Swack selects an unused avatar-palette colour when one is available;
after the palette is exhausted, it selects a least-used colour. The same
assignment is passed to the sidebar, member controls, transcript, and mention
menu so each active agent retains one recognizable colour throughout the UI.

Each full-width sidebar agent entry also reveals an accessible pencil control
on hover or keyboard focus. It opens `EditAgentInstructionsDialog`, whose
route-owned read loads only that active profile's private instructions. The
editor retains its draft on a safe validation failure and never adds those
instructions to `agentUsers`, channel summaries, or frontend events. Saving is
also available while Codex is unavailable because it changes only durable
profile text; the saved version is used when a future provider session
bootstraps.

The sidebar's accessible **Create channel** control sits beside the **Channels**
heading and opens a focused `CreateChannelDialog`. Its availability-gated form
collects a channel name, an optional existing absolute working-directory path,
and zero or more active agents. Its agent-name filter only changes the visible
options; checkbox selections are submitted as durable agent-user IDs.
When left blank, Swack creates an app-owned working folder for that channel;
the UI explicitly calls a selected directory Codex's **working context**, not
a sandbox or security boundary. The backend creates the channel and every
selected membership, session, and joined delivery atomically, so a failure
leaves no partially configured channel. Its typed response contains the final
post-membership channel timestamp plus canonical initial jobs and sessions.
The route treats that response as a handoff snapshot: it selects the new
channel from the following workspace read, seeds its activity indicator, and
holds bounded live output and durable job/session updates received during the
creation-to-selection gap. The first canonical detail read then reconciles the
seed rather than trusting it as history. The form shows safe route-owned
validation errors, resets when reopened, and blocks close, Escape dismissal,
and duplicate submission while a creation request is in flight.

An **Invite agent** control appears in each workspace-channel header (never a
direct message). It opens a separate availability-gated dialog bound to that
specific channel. The dialog has an agent-name filter and presents only
existing, not-yet-invited agents beneath it. Selecting an agent creates its
membership, joined/bootstrap delivery, and queued session atomically; safe
backend errors appear beside the agent list. The subsequent runtime wake occurs
only after that transaction commits. This remains useful for adding further
participants after creation; the channel-creation form uses the same durable
membership setup for its initial selected agents.

Selecting an agent in the **Direct messages** sidebar either opens its existing
private conversation or creates and opens a folderless one immediately. It
never implicitly reuses another conversation's directory. A folderless
conversation starts Codex in Swack's neutral app-owned general-chat directory
rather than inheriting the desktop launch directory. The direct-message
header's accessible folder control opens a native directory picker to select
or replace that conversation's optional working context. Its callback remains
bound to the direct-message channel that opened the picker, replaces route
state with the returned canonical channel, and starts a successor workspace
read so stale navigation data cannot restore the old path. This configuration
write remains available offline and does not start or interrupt Codex. A
direct-message composer does not offer mentions and sends the mapped agent's
one explicit target ID on every post. The backend validates that target again.
The UI does not provide V1 actions for calls, attachments, editing, or
direct-message deletion. Workspace-channel deletion is a separate,
confirmation-gated action described in
[Workspace channel deletion](./workspace-channel-deletion.md).

The composer has no separate target picker. Typing `@` opens an invited-agent
suggestion menu, and choosing a suggestion inserts that agent's display-name
mention into the draft. The submitted mentions determine the explicit target
ID list; repeated mentions do not create duplicate jobs. A draft without a
matching mention is an intentional unaddressed local-user message and still
creates the normal all-participant delivery activity.

Posting captures both the selected channel and the submitted draft before its
asynchronous command begins. The response clears the draft and reloads the
canonical transcript only when that same channel remains selected and the user
has not changed the draft in the meantime; a late response can therefore never
overwrite another channel's composer. In-flight posting is likewise scoped to
the requested channel rather than disabling a newly selected channel.

The member panel shows durable session state only. Live job notifications and
transcript lifecycle events maintain a small in-memory activity projection for
the transcript's working indicator; they are not rendered as job history and
the UI provides no job retry control. Each full canonical transcript reload
prunes inactive cached jobs and replaces a cached lifecycle state with its
durable transcript equivalent, so a missed terminal notification cannot leave
an agent working indicator active. Terminal lifecycle/job events discard only
their session's transient partial output after their scheduled canonical transcript
reconciliation applies. Routine
same-channel transcript reconciliations retain live output for other active
sessions, while switching channels, reconnecting, and loading a new workspace
context clear all transient output.

# Related documents

- [Typed Tauri commands and live-event delivery](./tauri-command-events.md) -
  Command and notification contracts implemented by the frontend client.
- [Launch-scoped Codex availability](./codex-availability.md) - Read-only
  behavior and the fixed availability recheck policy.
- [Definitions](./definitions.md) - Shared durable channel and agent terms.
- [Workspace channel deletion](./workspace-channel-deletion.md) - Permanent
  workspace-channel removal boundaries and frontend behavior.

## Asynchronous delivery reconciliation

The frontend mirrors delivery high-water fields, reason sets, quiet-window
deadlines, bootstrap boundaries, and both session cursors. A queued job remains
visible during its one-second debounce window. Durable membership and lifecycle
events are reconciliation hints only: transcript rendering remains limited to
canonical message events, and terminal reconciliation clears transient output
without manufacturing a persistent message for silent or suppressed outcomes.
