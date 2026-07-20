# T32 — Render roles, addressing, and hidden activity

**Status:** not started  
**Depends on:** T04, T05, T08

## Goal

Present public coordination information without exposing system activity.

## Scope

- Keep `ChannelTranscript.svelte` limited to canonical message events while
  preserving live-output reconciliation.
- Highlight resolved mentions from durable addressed metadata and the immutable
  display-name directory.
- Show public role summaries in `MembersPanel.svelte` and
  `InviteAgentDialog.svelte`; never render private instructions.

## Acceptance criteria

- Member-joined/left and lifecycle records are absent from the transcript.
- A role summary is visible where collaborators choose or inspect an agent.
