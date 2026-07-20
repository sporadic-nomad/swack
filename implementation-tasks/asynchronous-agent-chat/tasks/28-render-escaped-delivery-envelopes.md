# T28 — Render escaped delivery envelopes

**Status:** complete
**Depends on:** T05, T06, T12, T27

## Goal

Render current delivery data as bounded, lower-authority quoted content.

## Scope

- Add `render_delivery_envelope` for channel/mode/working context, participant
  directory/version, delivery reasons/ranges/ceiling, membership activity,
  history, and new messages with addressed IDs.
- Explicitly label historical context as non-actionable.
- Escape and byte-bound every dynamic value, including transcript text, role
  summaries, display names, IDs, and membership changes.

## Acceptance criteria

- Dynamic data cannot override bootstrap authority or forge the marker.
- The envelope reflects only the prepared delivery's bounded data.

## Completion note

- 2026-07-21 — `render_delivery_envelope` now renders the bounded prepared
  delivery's channel mode/context, reason set, history and activity ranges,
  participant-directory version, automatic-reply ceiling, typed membership
  changes, non-actionable history, and addressed current messages. Dynamic
  text and identifiers are escaped; bracket encoding prevents quoted data from
  reproducing the private exact no-reply marker. Public participant summaries
  are revalidated and directory cardinality is capped before prompt rendering.
- Focused prompt coverage verifies each delivery section and adversarial text,
  role-summary, display-name, and marker handling.
