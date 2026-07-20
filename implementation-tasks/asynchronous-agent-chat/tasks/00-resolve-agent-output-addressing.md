# T00 — Resolve agent-output addressing

**Status:** complete  
**Depends on:** none

## Goal

Choose an explicit protocol for addressed IDs on agent-authored messages.

## Scope

- Choose one of: a constrained structured provider-output envelope, no agent
  addressing in this prototype, or another typed protocol.
- Document the chosen validation and failure behavior before accepting any
  agent-supplied addressed IDs.
- Until decided, retain the plan's safe default: persist an empty addressed-ID
  list for agent output and never infer recipients from visible text.

## Decision

- **Selected protocol:** Agent-authored provider output is unaddressed in this
  prototype. Each persisted agent-authored message carries an empty
  `addressed_agent_user_ids` list.
- **Owner:** Implementation team.
- **Date:** 2026-07-20.

Local-user messages continue to use frontend-resolved, typed
`addressed_agent_user_ids`; in a direct-message room, a local-user message is
implicitly addressed to that room's sole agent. The backend must never inspect
visible message text to discover recipients. A constrained structured
provider-output envelope is deliberately out of scope for this prototype.

### Validation and failure behavior

- Provider output is accepted only as visible text under the existing provider
  output protocol; it cannot supply addressed-agent IDs.
- The output-commit path always persists an empty addressed-ID list for an
  agent-authored message, regardless of `@`-like text in that message.
- No visible-text parsing, display-name matching, or inferred recipient
  fallback is permitted. Such text remains presentation data only.
- If a future provider integration needs agent-to-agent addressing, it must add
  and validate an explicit typed protocol before the backend accepts any
  provider-supplied IDs; it must not silently infer them from text.

### Decision references

- [Asynchronous agent chat design](../../../docs/asynchronous-agent-chat.md)
  — local-user addressing is resolved to durable IDs and the backend never
  parses text.
- [Implementation plan](../../../ASYNCHRONOUS_AGENT_CHAT_IMPLEMENTATION_PLAN.md#open-question-before-implementation)
  — specifies the safe default of empty agent-output addressing metadata until
  an explicit protocol is chosen.

## Completion note

2026-07-20 — Selected the safe-default unaddressed provider-output protocol;
implementation tasks must preserve empty agent-authored addressed-ID lists and
must not parse visible text.

## Acceptance criteria

- The selected protocol is recorded in this file with its owner and date.
- Subsequent implementation tasks cite the decision rather than parsing `@`
  text or relying on ambiguous display names.
