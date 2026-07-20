# T39 — Cover prompt and adapter invariants

**Status:** not started  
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
