# T35 — Cover agent, domain, and recipient invariants

**Status:** not started  
**Depends on:** T04–T09, T14

## Goal

Prove typed metadata and recipient selection follow durable IDs and membership.

## Scope

- Test role-summary trimming, nonblank/160-byte rejection, immutability, and
  public/private visibility.
- Test typed membership/message payload validation and legacy wire rejection.
- Test active recipient snapshots, author exclusion, and direct-message
  implicit address validation.
- Test the [T00](./00-resolve-agent-output-addressing.md) invariant that every
  agent-authored final output persists an empty `addressed_agent_user_ids`
  list and the backend never parses visible agent output text to infer
  addresses.

## Acceptance criteria

- Tests establish that display text is never used to derive addressed agents.
- Tests establish the T00 agent-output policy: no agent-authored final output
  persists addressed IDs in this prototype.
- Invalid wire/domain states fail at the layer that receives them.
