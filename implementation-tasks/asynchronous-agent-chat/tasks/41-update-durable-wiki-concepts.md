# T41 — Update durable wiki concepts

**Status:** not started  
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
