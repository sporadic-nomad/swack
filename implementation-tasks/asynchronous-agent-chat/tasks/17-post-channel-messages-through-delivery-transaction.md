# T17 — Post messages through the delivery transaction

**Status:** complete
**Depends on:** T09, T10, T14

## Goal

Make every local channel post fan out to current active agent sessions.

## Scope

- Update `PostChannelMessageInput` and channel service to validate addressed
  IDs, persist them as metadata, and snapshot all recipients.
- Use the coalescing helper even when no agent is explicitly addressed.
- Preserve direct-message implicit-address validation and local-message count
  reset in the owning transaction.

## Acceptance criteria

- An unmentioned workspace post creates/coalesces one delivery for every
  active invited agent.
- A resolved mention affects reply obligation but never makes dispatch
  exclusive.

## Completion note

2026-07-21 — Local posts validate their resolved address IDs and direct-message
implicit address inside the same immediate transaction that persists the
message, resets the local-message ceiling, snapshots all active sessions, and
coalesces a `messages` delivery for each recipient. Service coverage verifies
that both an unmentioned post and a single resolved mention fan out to every
active invited agent.
