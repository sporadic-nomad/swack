# T34 — Cover current-schema invariants

**Status:** not started  
**Depends on:** T01–T03

## Goal

Prove that the current persistence baseline and startup boundary are safe.

## Scope

- Test fresh initialization, required constraints, partial indexes, and
  direct-message one-member limits.
- Test existing-database open behavior and concurrent first-run coordination
  through production startup.
- Keep test helpers isolated and aligned with the current schema.

## Acceptance criteria

- Tests fail if the current schema omits a required check or index.
- An existing database remains untouched under the tested production path.
