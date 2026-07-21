# T12 — Load bounded prepared deliveries

**Status:** complete
**Depends on:** T04, T05, T06, T11

## Goal

Load exactly the durable context covered by a claimed delivery.

## Scope

- Read historical messages only through the bootstrap boundary.
- Read new messages strictly after `last_delivered_message_seq` and no later
  than the claimed high-water sequence.
- Load typed membership activity in canonical order and the current active
  participant directory with public role summaries.
- Apply existing row, byte, and per-message bounds independently to history
  and current activity.

## Acceptance criteria

- Prepared deliveries separate historical and new activity and expose an
  accurate visible-reply requirement.
- Rows beyond the claimed high-water or configured bounds cannot enter a
  provider prompt.

## Completion note

2026-07-21 — Prepared-delivery loading now reads the claimed durable job and
session, quotes joined-session history separately from current bounded activity,
and excludes bootstrap history from reply-obligation checks. Current activity
is capped by the delivery high-water sequence and includes typed membership
changes in canonical order. SQLite enforces row, per-message, and aggregate
message-byte limits separately for history and current activity before message
JSON is exposed to Rust. Focused turn-context tests pass.
