# T09 — Add recipient validation and snapshots

**Status:** complete  
**Depends on:** T04, T05, T06

## Goal

Give repositories explicit, text-independent addressing and fan-out queries.

## Scope

- Replace `validate_channel_targets_and_get_session_ids` with addressed-ID
  validation against active membership.
- Enforce the mapped direct-message recipient as the implicit address.
- Add an active-session recipient snapshot query that can exclude an authoring
  session.
- Keep recipient derivation entirely out of visible message text.

## Acceptance criteria

- Unaddressed workspace posts can snapshot every active session.
- Addressing an inactive/nonmember agent fails, and an agent author is excluded
  from its own fan-out.

## Completion note

2026-07-21 — The repository exposes separate, text-independent
`validate_channel_addresses` and `snapshot_active_recipient_session_ids`
operations. Address validation accepts only active channel memberships, mapped
direct-message channels require their sole agent as the exact address, and the
snapshot read excludes an optional authoring session while retaining stable
session order. These operations were introduced with the coalesced-delivery
domain groundwork and are now tracked as complete.
