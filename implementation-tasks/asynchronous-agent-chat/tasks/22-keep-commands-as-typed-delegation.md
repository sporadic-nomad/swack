# T22 — Keep commands as typed delegation

**Status:** complete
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

## Completion note

2026-07-21 — The typed `post_channel_message`, `invite_agent_to_channel`,
`create_direct_message`, and `delete_agent_user` handlers pass only their
managed Tauri dependencies and typed requests to the appropriate service.
Those services own the transaction, validation, post-commit records, and
deduplicated runtime wakeups; command handlers contain no SQL or delivery
lifecycle decisions.
