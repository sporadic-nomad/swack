# T15 — Finish silent and cap-suppressed deliveries

**Status:** complete
**Depends on:** T13, T14

## Goal

Handle successful no-output outcomes without violating reply guarantees.

## Scope

- Complete optional no-reply results with only compact terminal lifecycle
  audit data.
- Reject a no-reply result as `output_invalid` when prepared activity requires
  a visible reply.
- When the ceiling conditional update loses, mark the delivery successfully
  cap-suppressed without persisting text or downstream work.

## Acceptance criteria

- Required work cannot disappear through the silence outcome.
- Silent and cap-suppressed completions leave the transcript and agent-message
  count unchanged.

## Completion note

2026-07-21 — Optional exact-marker outcomes now complete with only a terminal
lifecycle record; required addressed activity records `output_invalid` instead.
The runtime turns a lost ten-message conditional update into the same compact
successful terminal boundary, without text, counter changes, or downstream
delivery work. Focused runtime coverage verifies all three outcomes.
