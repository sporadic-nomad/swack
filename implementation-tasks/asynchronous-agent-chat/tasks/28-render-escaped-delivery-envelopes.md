# T28 — Render escaped delivery envelopes

**Status:** not started  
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
