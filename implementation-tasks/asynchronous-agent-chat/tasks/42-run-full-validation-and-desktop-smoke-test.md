# T42 — Run full validation and desktop smoke test

**Status:** blocked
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

## Blocked note

2026-07-21 — T42 remains blocked because T36 is blocked. Its unresolved
retry-with-follow-up queue-model conflict means the full implementation does
not yet meet the dependency condition for final acceptance, even though the
available automated checks and packaged-app build pass. After an explicit
queue-model decision resolves T36, rerun this validation from a clean
dependency install and repeat the isolated two-agent desktop smoke scenario.
