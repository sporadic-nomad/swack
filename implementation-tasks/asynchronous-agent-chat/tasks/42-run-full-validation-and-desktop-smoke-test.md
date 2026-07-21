# T42 — Run full validation and desktop smoke test

**Status:** in progress
**Depends on:** T34–T41

## Goal

Verify the complete asynchronous-agent-chat feature across frontend, backend,
and desktop UI.

## Scope

- Run `npm run check`, `npm test -- --run`, `npm run build`, `cargo fmt
  --manifest-path src-tauri/Cargo.toml -- --check`, `cargo test --manifest-path
  src-tauri/Cargo.toml`, and `cargo check --manifest-path src-tauri/Cargo.toml`.
- Smoke test two agents with distinct roles in a workspace channel: unmentioned
  fan-out, addressed reply, optional silence, and the ten-message ceiling
  reset by a local post.

## Acceptance criteria

- All checks pass from a clean dependency state or every environment-only
  exception is recorded with reproduction details.
- The smoke test confirms one quiet-window delivery per recipient session and
  no eleventh autonomous message.

## Validation record

2026-07-21 — All checks passed from the checkout's installed dependency state:
`npm run check`, `npm test -- --run` (40
tests), `npm run build`, `cargo fmt --manifest-path src-tauri/Cargo.toml --
--check`, `cargo check --manifest-path src-tauri/Cargo.toml`, `cargo test
--manifest-path src-tauri/Cargo.toml` (174 library tests and 15 database
integration tests), and `npm run tauri build`.

An isolated packaged-app smoke build used a separate Tauri identifier and
fresh local app-data directory, leaving normal Swack data unchanged. Two
agents with distinct roles completed their joined quiet-window deliveries;
an unmentioned post fanned out once to both sessions and completed silently;
an addressed post resolved both durable agent IDs and produced both required
visible replies. The desktop run also found and fixed the resumed-turn command
shape: `codex exec resume` rejects `--cd`, so resumed turns now use the
validated channel directory as their process cwd. The automated ceiling tests
prove exactly one concurrent tenth output commits, the eleventh is suppressed,
and a local post resets the ceiling atomically with its delivery snapshot.

## Progress note

2026-07-21 — T36 is complete: retry now resumes a queued coalesced follow-up
instead of deadlocking behind the one queued-job slot. The regression patch
passes `npm run check`, `npm test -- --run` (42 tests), `npm run build`,
`cargo fmt --manifest-path src-tauri/Cargo.toml -- --check`, `cargo check
--manifest-path src-tauri/Cargo.toml`, and `cargo test --manifest-path
src-tauri/Cargo.toml` (178 library tests and 15 database integration tests).
The packaged desktop smoke scenario still needs to be repeated for this
updated queue and rebuild behavior before final acceptance.
