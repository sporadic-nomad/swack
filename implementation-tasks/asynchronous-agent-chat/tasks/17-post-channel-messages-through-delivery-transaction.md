# T17 — Post messages through the delivery transaction

**Status:** not started  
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
