# T07 — Update Rust command contracts

**Status:** not started  
**Depends on:** T04, T05, T06

## Goal

Expose the new backend model through strict, typed Tauri requests and results.

## Scope

- Require `role_summary` in `CreateAgentUserRequest`.
- Replace post-message target IDs with `addressed_agent_user_ids`.
- Update job and session response DTOs for delivery and cursor fields.
- Retain `#[serde(deny_unknown_fields)]` and update command deserialization
  tests to reject legacy target-only request shapes.

## Acceptance criteria

- The Rust command surface has no target-only compatibility field.
- A stale client request fails clearly instead of silently changing dispatch.
