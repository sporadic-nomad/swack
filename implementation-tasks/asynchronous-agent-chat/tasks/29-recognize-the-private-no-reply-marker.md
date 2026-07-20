# T29 — Recognize the private no-reply marker

**Status:** complete
**Depends on:** T27

## Goal

Turn one exact private provider output into a typed optional-silence result.

## Scope

- Define one shared private marker used by the bootstrap renderer and
  `codex_adapter.rs`.
- Return `NoReply` only when final `agent_message` equals that exact standalone
  marker; never emit it as a text delta.
- Keep blank output, surrounding text, malformed JSONL, and inconsistent
  session IDs as existing `output_invalid` failures.
- Leave Codex process construction and stdin-only prompt delivery unchanged.

## Acceptance criteria

- The marker cannot leak into the channel transcript or command arguments.
- Marker recognition is exact, not trim- or substring-based.

## Completion note

2026-07-21 — The adapter and bootstrap renderer share one exact marker. The
adapter returns `TurnOutcome::NoReply` only for that standalone final message;
blank or marker-bearing visible text becomes `output_invalid` before any text
delta is emitted. The runtime consumes the typed outcome, retaining its
required-reply rejection and silent terminal transaction. Focused adapter and
runtime tests pass.
