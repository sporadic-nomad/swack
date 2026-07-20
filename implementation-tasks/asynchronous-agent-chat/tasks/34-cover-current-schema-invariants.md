# T34 — Cover current-schema invariants

**Status:** complete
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

## Completion note

2026-07-21: Verified the current-schema boundary with the focused Rust
database suite. The integration tests prove fresh bootstrap, raw-SQL
constraints, all required partial and FIFO indexes, and the one-agent
direct-message guard. The production-startup unit tests verify the first-run
transaction, an existing database with a sentinel table, and the concurrent
first-run wait path. `cargo test --manifest-path src-tauri/Cargo.toml --test
database` (15 tests) and `cargo test --manifest-path src-tauri/Cargo.toml
database::tests` (4 tests) pass.
