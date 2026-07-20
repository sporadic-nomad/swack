# T08 — Update TypeScript Tauri contracts

**Status:** not started  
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
