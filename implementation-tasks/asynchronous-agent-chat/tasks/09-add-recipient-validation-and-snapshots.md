# T09 — Add recipient validation and snapshots

**Status:** not started  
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
