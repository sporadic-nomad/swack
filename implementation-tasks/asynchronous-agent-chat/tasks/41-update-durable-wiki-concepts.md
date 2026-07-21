# T41 — Update durable wiki concepts

**Status:** complete
**Depends on:** T34–T40

## Goal

Bring durable app knowledge in line with the shipped asynchronous-chat design.

## Scope

- Revise the affected concept documents: database bootstrap, repository layer,
  prepared context, runtime ownership, turn outcomes, direct messages, Tauri
  events, frontend channel state, agent deletion, and UI map.
- Update `docs/index.md` only for added, removed, or renamed concept pages.
- Preserve OKF frontmatter and one-concept-per-file rules.
- Do not overwrite unrelated user wiki changes; reconcile intentionally if the
  same documents have changed during implementation.

## Acceptance criteria

- Documentation describes the implemented behavior, not an intermediate plan.
- Links and frontmatter satisfy the repository wiki conventions.

## Completion note

2026-07-21 — Updated the durable asynchronous-chat concepts to cover
first-run recovery, coalesced deliveries, joined bootstrap work, prompt
sections, terminal outcomes, post-commit notifications, and frontend
reconciliation. The documentation also records the current one-queued-job
retry constraint that leaves a failed session retry-only when a follow-up is
already queued (T36).
