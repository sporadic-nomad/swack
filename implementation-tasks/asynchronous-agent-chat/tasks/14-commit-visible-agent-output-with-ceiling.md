# T14 — Commit visible agent output with ceiling

**Status:** complete

**Depends on:** T05, T10, T13

## Goal

Atomically persist valid agent text and enforce the ten-message ceiling.

## Scope

- In one immediate transaction, conditionally verify the channel count is
  below ten, append the agent message, increment the count, fan out to all
  current recipients except the author, and finish the job/session.
- Follow [T00](./00-resolve-agent-output-addressing.md): in this prototype,
  every agent-authored final visible message persists
  `addressed_agent_user_ids` as an empty list. The backend must never parse
  visible agent output text to infer addresses; accepting agent-supplied IDs
  requires a separately approved typed protocol.
- Reset the count to zero in the transaction that appends any local-user
  message and schedules its recipients.
- Ensure system and suppressed outcomes never increment the counter.

## Acceptance criteria

- Concurrent completions cannot persist an eleventh consecutive agent message.
- A visible agent output produces downstream coalesced delivery only after its
  commit succeeds.
- Every persisted agent-authored final output has an empty
  `addressed_agent_user_ids` list, with no address inferred from its visible
  text. Any future agent-supplied addressed IDs are handled only through a
  separately approved typed protocol.

## Implementation note

Completed on 2026-07-21. The terminal output transaction enforces the
consecutive-agent-message ceiling atomically and writes empty addressed-ID
metadata for every visible agent response.
