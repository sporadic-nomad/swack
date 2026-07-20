# T05 — Model addressed messages and membership events

**Status:** not started  
**Depends on:** T01

## Goal

Replace target-only message metadata with typed activity records.

## Scope

- Rename message recipient metadata to `addressed_agent_user_ids` throughout
  the Rust domain.
- Add validated `member_joined` and `member_left` event payloads and valid
  authorship-shape validation.
- Keep membership activity available to delivery reconciliation while marking
  it non-transcript content.
- Follow T00 for agent-authored addressed IDs; never derive them from text.

## Acceptance criteria

- Domain serialization round-trips all three activity shapes.
- Invalid payloads and stale `target_agent_user_ids` shapes are rejected.
