# T22 — Keep commands as typed delegation

**Status:** not started  
**Depends on:** T07, T17, T18, T19, T20, T21

## Goal

Keep Tauri command handlers thin while routing new delivery work correctly.

## Scope

- Update `commands.rs` to delegate typed post, invite, direct-message, and
  deactivation inputs to services.
- Pass the runtime notifier into flows that now create durable delivery work.
- Keep business transactions, validation, and post-commit collection in the
  service/repository layers.

## Acceptance criteria

- Commands contain no direct SQL or delivery lifecycle decisions.
- Every new delivery-producing command can publish committed changes and wake
  the relevant runtime workers.
