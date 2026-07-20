# T27 — Render one-time session bootstrap

**Status:** not started  
**Depends on:** T04, T06

## Goal

Establish a fixed, one-time provider-session instruction layer.

## Scope

- Refactor `turn_context.rs` to expose `render_session_bootstrap`.
- Include fixed Swack rules, private exact no-reply marker, private persona
  instructions, authority boundary, addressing rule, self-loop avoidance, and
  autonomous-conversation ceiling rule.
- Concatenate it only when creating or rebuilding a provider session.

## Acceptance criteria

- A resumed provider session receives no repeated bootstrap.
- A rebuilt session receives the same fixed rules and the agent's private
  instructions before any historical or current channel data.
