# T39 — Cover prompt and adapter invariants

**Status:** complete
**Depends on:** T27–T29

## Goal

Prove the provider protocol keeps fixed instructions authoritative.

## Scope

- Test bootstrap-once and bootstrap-on-rebuild behavior.
- Test historical mentions remain non-actionable and all adversarial dynamic
  role, name, membership, and transcript values are escaped.
- Test exact marker invisibility, marker-forging rejection, and marker
  rejection when a reply is required.

## Acceptance criteria

- Tests distinguish exact marker output from blank, surrounding, and malformed
  provider results.
- Dynamic data cannot alter bootstrap rules in rendered prompt assertions.

## Completion note

- 2026-07-21 — Prompt and adapter coverage proves the fixed bootstrap occurs
  exactly once for new sessions, is restored identically after a saved-session
  rebuild, and is absent for a normal resume. Renderer assertions cover hostile
  profile, role, name, membership, and transcript data without allowing block
  or marker forgery. Adapter and runtime coverage distinguish exact private
  marker output from blank, surrounding, and malformed output, and reject the
  marker when the durable delivery requires a visible reply.
