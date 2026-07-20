# T42 — Run full validation and desktop smoke test

**Status:** not started  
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
