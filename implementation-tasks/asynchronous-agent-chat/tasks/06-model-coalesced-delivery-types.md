# T06 — Model coalesced delivery types

**Status:** complete
**Depends on:** T01

## Goal

Define typed Rust representations for coalesced delivery work.

## Scope

- Add the closed `DeliveryReason` set and validated `DeliveryReasons` union.
- Replace trigger-event job fields with `delivery_through_seq`,
  `eligible_at`, reasons, and optional bootstrap-history boundary.
- Add both session cursors, participant-directory data, and `PreparedDelivery`
  with separated historical and newly delivered activity.
- Include direct-message mode, reply obligation, ranges, roster version, and
  autonomous-message count in the prepared model.

## Acceptance criteria

- No current domain or DTO type exposes `trigger_event_seq` as a compatibility
  alias.
- Constructors and deserializers reject unknown delivery reasons and invalid
  cursor/range states.

## Implementation notes

- 2026-07-21 — Added the closed delivery-reason set, coalesced-delivery job
  fields, dual session cursors, prepared-delivery ranges/activity data, and
  focused validation coverage. Focused delivery-model checks passed.
