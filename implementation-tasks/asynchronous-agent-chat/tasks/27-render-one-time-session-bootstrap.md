# T27 — Render one-time session bootstrap

**Status:** complete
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

## Completion note

- 2026-07-21 — `render_session_bootstrap` renders the fixed authority layer,
  exact private no-reply marker, and private immutable agent profile. The
  adapter sends it only for a new or rebuilt session (no durable provider
  session ID), ahead of the escaped delivery envelope. Focused adapter prompt
  coverage passes with `cargo test --manifest-path src-tauri/Cargo.toml
  codex_adapter::tests::session_bootstrap_is_emitted_once_and_precedes_all_quoted_delivery_data`.
