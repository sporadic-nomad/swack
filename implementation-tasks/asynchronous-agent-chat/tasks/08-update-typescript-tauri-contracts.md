# T08 — Update TypeScript Tauri contracts

**Status:** complete
**Depends on:** T07

## Goal

Mirror the Rust Tauri contract exactly in the frontend client boundary.

## Scope

- Update `src/lib/tauri-client.ts` request, event, job, session, agent, and
  channel-event types.
- Rename target-only data to addressed metadata with no compatibility alias.
- Require role summaries in create-agent calls and expose public summaries to
  consumers.

## Acceptance criteria

- Strict TypeScript checking catches all outdated call sites.
- Client serialization matches the strict Rust request fields.

## Completion note

2026-07-21 — The client now mirrors public agent-role summaries, addressed
message metadata, membership activity, coalesced-delivery jobs, and distinct
message/activity session cursors. Legacy target-only and trigger-sequence
shapes have no frontend compatibility aliases; updated callers pass strict
Rust request fields and `npm run check` passes.
