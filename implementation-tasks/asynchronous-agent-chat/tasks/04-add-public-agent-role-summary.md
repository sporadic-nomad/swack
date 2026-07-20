# T04 — Add public agent role summaries

**Status:** complete

**Depends on:** T01

## Goal

Make each agent's short, public coordination role durable and immutable.

## Scope

- Add `role_summary` to Rust agent-user domain types, summaries, persistence,
  and `agent_user_service.rs` creation validation.
- Require trimmed, nonempty content of at most 160 UTF-8 bytes; preserve
  private `instructions` as a separate value.
- Include only the public summary in channel participant data; do not add a
  profile-update path for this prototype.

## Acceptance criteria

- Creation rejects blank and over-byte-limit summaries before persistence.
- Reads expose role summaries in public agent summaries, never another
  agent's private instructions.

## Completion note

2026-07-20: Agent users now persist an immutable `role_summary`, which is
trimmed and validated as required text up to 160 UTF-8 bytes before writing.
Channel and direct-message member summaries expose that public role without
including the agent's private persona instructions.
