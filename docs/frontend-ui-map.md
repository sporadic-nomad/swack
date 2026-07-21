---
type: Guide
title: Frontend UI map
description: A navigation guide to the Swack Svelte chat UI, its component boundaries, and the safe path for common changes.
tags: [frontend, svelte, ui, agents]
timestamp: 2026-07-21T00:00:00Z
---

# Purpose

Use this guide to orient yourself before changing Swack's visible chat UI.
The route and components deliberately separate durable application behavior
from local rendering and interaction concerns.

# Entry points

| Location | Responsibility | Change here when… |
| --- | --- | --- |
| [`src/routes/+page.svelte`](../src/routes/+page.svelte) | Owns Tauri calls, canonical channel state, selected-channel persistence, frontend-event reconciliation, and request ordering. | Adding a backend command, changing durable read/reload behavior, or changing cross-component request state. |
| [`src/lib/tauri-client.ts`](../src/lib/tauri-client.ts) | The only frontend Tauri boundary; defines request/result DTOs and sanitizes application errors/events. | Adding or changing a typed Tauri command or frontend event contract. |
| [`src/routes/chat.css`](../src/routes/chat.css) | Route-local visual styles shared by the chat components. | Changing chat layout, responsive behavior, colors, or component presentation. |
| [`src/lib/components/chat/`](../src/lib/components/chat/) | Focused UI regions and small presentation helpers. | Changing the interaction or markup of one UI region without changing durable orchestration. |

# Component map

| Component | Owns | Receives from the route |
| --- | --- | --- |
| `ChatSidebar.svelte` | Workspace and direct-message navigation, local channel/direct-message section collapse state, Home welcome reset, unread agent-message badges, accessible channel and agent creation entries, a hover-revealed agent-instructions edit control, workspace-channel and agent context menus, a keyboard-operable desktop resize control, and compact-width navigation layout. | Channel/direct-message/agent summaries, device-local unread counts, the local sidebar width, and selection/create-channel/create-agent/direct-message/edit-agent/delete-agent/delete-channel/resize callbacks. |
| `ChannelHeader.svelte` | Conversation title, availability indicator, channel invitation, direct-message working-context folder picker, and panel controls. | Selected-channel summary, direct-message identity, availability snapshot, and callbacks. |
| `ChannelTranscript.svelte` | Rendering canonical chat messages and portable inline formatting, already-validated live output, and transient agent-working indicators while omitting runtime lifecycle records; it follows new messages and growing live agent activity only while the reader is already at the bottom. | Read-only transcript and activity data plus load/recheck callbacks. |
| `MessageComposer.svelte` | Rich-text draft editing, inline-format controls, mention-menu selection, keyboard navigation, resolved-mention highlighting, and mention-to-agent-ID resolution. | Invited members, direct-message forced target, dispatch state, and one typed submit callback. |
| `MembersPanel.svelte` | Invited-agent identity and current session-status presentation. | Member and session data plus a close callback. |
| `WelcomeScreen.svelte` | The unselected workspace landing state with setup actions. | Workspace loading/error state and create-channel/create-agent callbacks. |
| `CreateAgentDialog.svelte` | Local persona fields, the fixed model selector, offline advisory, instructions-file loading, and native dialog synchronization. | Availability, route-owned creation/error state, and typed close/create callbacks. |
| `EditAgentInstructionsDialog.svelte` | The focused private-instructions edit form and native dialog synchronization. | Bound agent summary, route-loaded private text, route-owned request/error state, and typed close/save callbacks. |
| `CreateChannelDialog.svelte` | Local channel name and Codex working-context fields, a native folder picker, and a name-filtered multi-select list of initial agents, plus native dialog synchronization. | Availability, active agent summaries, route-owned creation/error state, and typed close/create callbacks. |
| `DeleteChannelDialog.svelte` | Focused irreversible-deletion confirmation for one workspace channel. | Bound channel summary, route-owned deletion/error state, and typed close/delete callbacks. |
| `DeleteAgentDialog.svelte` | Focused deactivation confirmation for one agent profile; deletion interrupts any active turns. | Bound agent profile, route-owned deletion/error state, and typed close/delete callbacks. |
| `InviteAgentDialog.svelte` | Name-filtered invitations for the one workspace channel that opened it, plus native dialog synchronization. | Bound channel summary, availability, safe errors, available agents, and typed invite callbacks. |
| `chat-ui.ts` / `chat-types.ts` | Device-local avatar-colour allocation, stable avatar helpers, and UI-specific job activity projection. | Shared by components; neither accesses Tauri. |

# Data-flow rules

1. Keep all `tauriClient` calls in `+page.svelte`. Components must receive
   typed values and callbacks instead of importing raw Tauri command APIs.
   A focused component may import the native dialog plugin for its own folder
   picker lifecycle.
2. Treat command responses as canonical. Frontend events notify the route to
   reconcile state; they do not form a replacement event log.
3. Keep `agent-output` transient. It must never be inserted into the durable
   transcript and must retain the route's session and UTF-8 byte-limit checks.
4. Derive agent-working indicators from selected-channel jobs in `queued`,
   `starting`, or `running` state. They are transient activity feedback, not
   transcript records, and must clear when the job reaches a terminal state.
5. Keep new state in the narrowest owner possible. Draft cursor/menu state and
   dialog-form input state belong to their respective components; selected
   channel, sessions, jobs, availability, and request lifecycles belong to the
   route.
6. Preserve asynchronous guards. A late request for an old channel must never
   replace a newer snapshot or clear a composer now associated with another
   channel. After a successful agent creation, invalidate older workspace reads
   before applying the returned agent, then issue a successor reconciliation
   read so an earlier `list_agent_users` response cannot remove it.
7. When no durable conversation is selected, render `WelcomeScreen` instead of
   a channel header, transcript, composer, or member panel. Home clears the
   stored selection with an explicit preference, so workspace refreshes stay
   on the welcome screen rather than auto-selecting a channel.

# Common changes

## Add a display-only control

Place its markup and local interaction state in the closest component. Add a
callback prop only if it changes route-owned state. Update `chat.css` for its
styles and keep its accessible name or visible label.

## Add a durable action

First mirror the command in `tauri-client.ts`. Add the asynchronous action and
safe error handling in `+page.svelte`, then pass a typed callback into the
component. Reconcile canonical state after success when the command changes
the channel, transcript, member list, session, or job data.

An action's availability behavior is part of its command contract. In
particular, `CreateAgentDialog` shows an advisory but remains enabled when
Codex is unavailable because `create_agent_user` persists only a profile; the
focused private-instructions editor is also available offline. Channel creation, direct-message creation, and invitations remain
unavailable in that state. The direct-message header's working-context picker
is also available offline because it only changes saved configuration and does
not wake or interrupt a provider process.

Workspace-channel deletion is an exception to availability-gated writes: it
removes only local durable data, so it remains available offline. The sidebar
channel context menu must bind its confirmation dialog to the channel name that
opened it, including an unselected channel; the header control binds to the
currently selected channel. Invalidate old detail reads after success, clear
local selected-channel state when applicable, and reload canonical workspace
navigation. Never offer this action for a direct message.

## Change mentioning or dispatch

Start in `MessageComposer.svelte`, but retain the requirement that it submits
an ordered, duplicate-free list of explicit agent-user IDs. The route must
capture the channel ID before awaiting the post command and return whether the
composer may safely clear the submitted draft. For a direct message, hide
mention interaction and submit the conversation's sole agent ID instead.

## Change message formatting

The composer is a native editable rich-text surface: selected text visibly
becomes bold, italic, underlined, or struck through without exposing marker
characters. It keeps the backend's text-only message contract by serializing
those safe inline formats into lightweight markers: `**bold**`, `_italic_`,
`__underline__`, and `~~strikethrough~~`. The transcript renders only those
markers as semantic text styles; it must never inject message text as HTML.
Formatting a resolved mention invalidates that explicit address instead of
guessing an agent ID from altered text, so users should reselect the mention
when a required reply is intended.

# Related documents

- [Durable frontend channel state](./frontend-durable-channel-state.md) -
  Canonical state, event reconciliation, availability, and activity invariants.
- [Typed Tauri commands and live-event delivery](./tauri-command-events.md) -
  Backend command and event contracts consumed by the UI.
- [Definitions](./definitions.md) - Domain terminology used by UI labels and
  command data.

## Asynchronous chat presentation

`CreateAgentDialog.svelte` requires a public role summary (160-character UI
cap). `MembersPanel.svelte` and `InviteAgentDialog.svelte` display that public
summary but never private instructions. `EditAgentInstructionsDialog.svelte`
receives private text only after the route explicitly loads the selected active
profile; a sidebar pencil appears within its direct-message row on hover and is revealed by keyboard focus.
`MessageComposer.svelte` records
resolved IDs as addresses: every invited agent receives workspace activity,
while an `@` address requires a visible reply. `ChannelTranscript.svelte`
renders only canonical messages and highlights addresses from durable ID
metadata, never by parsing visible text.
