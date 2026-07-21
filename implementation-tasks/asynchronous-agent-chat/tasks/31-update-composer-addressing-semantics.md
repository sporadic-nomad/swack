# T31 — Update composer addressing semantics

**Status:** complete

**Depends on:** T08

## Goal

Make mention UI describe addressing rather than exclusive dispatch.

## Scope

- Retain resolved mention suggestions and IDs in `MessageComposer.svelte`.
- Rename local variables and callback parameters from target to addressed.
- Update workspace copy to say all invited agents receive activity and an `@`
  mention requires a visible reply.
- Keep direct messages implicitly addressed and without mention UI.

## Acceptance criteria

- Posting a normal workspace message sends an empty addressed-ID list, not an
  empty delivery-recipient list.
- The composer never infers IDs from manually typed ambiguous display names.

## Implementation note

Completed on 2026-07-21. The composer records only IDs selected from invited
agent suggestions as addresses; delivery remains channel-wide and direct
messages remain implicitly addressed.
