# Asynchronous agent chat progress

Source: [ASYNCHRONOUS_AGENT_CHAT_IMPLEMENTATION_PLAN.md](../../ASYNCHRONOUS_AGENT_CHAT_IMPLEMENTATION_PLAN.md)

## How to use this tracker

- Move a task through `not started`, `in progress`, `blocked`, and `complete`.
- Record a short dated note in the task file when its scope, decision, or
  validation result changes.
- A task is complete only when its acceptance criteria are met and its stated
  checks pass. Keep follow-up work as a new task instead of reopening an
  unrelated completed task.
- `T00` is a product decision. The default policy in the source plan—agent
  outputs carry no addressed IDs and the backend never parses visible text—does
  not block the remaining implementation work.

## Task register

| ID | Task | Status | Depends on |
| --- | --- | --- | --- |
| [T00](./tasks/00-resolve-agent-output-addressing.md) | Resolve agent-output addressing | complete | — |
| [T01](./tasks/01-establish-current-schema.md) | Establish the fresh current schema | complete | — |
| [T02](./tasks/02-bootstrap-missing-database.md) | Bootstrap only a missing database | complete | T01 |
| [T03](./tasks/03-update-current-schema-test-support.md) | Update database test support | complete | T01, T02 |
| [T04](./tasks/04-add-public-agent-role-summary.md) | Add public agent role summaries | complete | T01 |
| [T05](./tasks/05-model-addressed-messages-and-membership-events.md) | Model addressed messages and membership events | complete | T01 |
| [T06](./tasks/06-model-coalesced-delivery-types.md) | Model coalesced delivery types | complete | T01 |
| [T07](./tasks/07-update-rust-command-contracts.md) | Update Rust command contracts | complete | T04, T05, T06 |
| [T08](./tasks/08-update-typescript-tauri-contracts.md) | Update TypeScript Tauri contracts | complete | T07 |
| [T09](./tasks/09-add-recipient-validation-and-snapshots.md) | Add recipient validation and snapshots | complete | T04, T05, T06 |
| [T10](./tasks/10-coalesce-activity-deliveries.md) | Coalesce activity deliveries | complete | T06, T09 |
| [T11](./tasks/11-create-joined-deliveries-with-history.md) | Create joined deliveries with history | complete | T05, T10 |
| [T12](./tasks/12-load-bounded-prepared-deliveries.md) | Load bounded prepared deliveries | complete | T04, T05, T06, T11 |
| [T13](./tasks/13-acknowledge-deliveries-and-complete-stale-work.md) | Acknowledge deliveries and complete stale work | complete | T12 |
| [T14](./tasks/14-commit-visible-agent-output-with-ceiling.md) | Commit visible agent output with ceiling | complete | T05, T10, T13 |
| [T15](./tasks/15-finish-silent-and-cap-suppressed-deliveries.md) | Finish silent and cap-suppressed deliveries | complete | T13, T14 |
| [T16](./tasks/16-preserve-delivery-retry-recovery-and-rebuild.md) | Preserve delivery retry, recovery, and rebuild behavior | complete | T06, T13, T15 |
| [T17](./tasks/17-post-channel-messages-through-delivery-transaction.md) | Post messages through the delivery transaction | complete | T09, T10, T14 |
| [T18](./tasks/18-invite-agents-with-membership-activity.md) | Invite agents with membership activity | complete | T04, T11 |
| [T19](./tasks/19-create-direct-messages-with-joined-deliveries.md) | Create direct messages with joined deliveries | complete | T04, T09, T11 |
| [T20](./tasks/20-deactivate-agents-through-channel-activity.md) | Deactivate agents through channel activity | complete | T05, T10, T15 |
| [T21](./tasks/21-publish-post-commit-delivery-changes.md) | Publish post-commit delivery changes | complete | T10, T14, T15 |
| [T22](./tasks/22-keep-commands-as-typed-delegation.md) | Keep commands as typed delegation | complete | T07, T17, T18, T19, T20, T21 |
| [T23](./tasks/23-claim-only-eligible-deliveries.md) | Claim only eligible deliveries | complete | T06, T16 |
| [T24](./tasks/24-wait-for-deadlines-or-wakes.md) | Wait for deadlines or wakes | complete | T21, T23 |
| [T25](./tasks/25-run-prepared-deliveries-and-persist-cursors.md) | Run prepared deliveries and persist cursors | complete | T12, T13, T23 |
| [T26](./tasks/26-publish-runtime-terminal-outcomes.md) | Publish runtime terminal outcomes | complete | T15, T21, T25 |
| [T27](./tasks/27-render-one-time-session-bootstrap.md) | Render one-time session bootstrap | complete | T04, T06 |
| [T28](./tasks/28-render-escaped-delivery-envelopes.md) | Render escaped delivery envelopes | complete | T05, T06, T12, T27 |
| [T29](./tasks/29-recognize-the-private-no-reply-marker.md) | Recognize the private no-reply marker | complete | T27 |
| [T30](./tasks/30-add-role-summary-to-agent-creation-ui.md) | Add role summary to agent creation UI | complete | T08 |
| [T31](./tasks/31-update-composer-addressing-semantics.md) | Update composer addressing semantics | complete | T08 |
| [T32](./tasks/32-render-roles-addressing-and-hidden-activity.md) | Render roles, addressing, and hidden activity | complete | T04, T05, T08 |
| [T33](./tasks/33-reconcile-quiet-window-job-state-in-page.md) | Reconcile quiet-window job state in the page | complete | T08, T21, T26 |
| [T34](./tasks/34-cover-current-schema-invariants.md) | Cover current-schema invariants | complete | T01–T03 |
| [T35](./tasks/35-cover-agent-domain-and-recipient-invariants.md) | Cover agent, domain, and recipient invariants | complete | T04–T09, T14 |
| [T36](./tasks/36-cover-delivery-repository-invariants.md) | Cover delivery repository invariants | complete | T10–T16 |
| [T37](./tasks/37-cover-channel-service-invariants.md) | Cover channel-service invariants | complete | T17–T22 |
| [T38](./tasks/38-cover-runtime-invariants.md) | Cover runtime invariants | complete | T23–T26 |
| [T39](./tasks/39-cover-prompt-and-adapter-invariants.md) | Cover prompt and adapter invariants | complete | T27–T29 |
| [T40](./tasks/40-cover-svelte-invariants.md) | Cover Svelte invariants | complete | T30–T33 |
| [T41](./tasks/41-update-durable-wiki-concepts.md) | Update durable wiki concepts | complete | T34–T40 |
| [T42](./tasks/42-run-full-validation-and-desktop-smoke-test.md) | Run full validation and desktop smoke test | in progress | T34–T41 |

## Implementation notes

- 2026-07-20 — T01/T02 are archived under their original identifiers and now
  record the implemented first-run behavior. The application uses an
  normal `swack.sqlite3` and creates the complete current schema only
  when that file is absent. Database deletion is manual while Swack is stopped;
  startup does not alter an existing database or its sidecars.
- 2026-07-21 — T13–T41 are implemented. Deliveries are coalesced and
  deadline-gated, joined/direct-message/deactivation membership activity is
  transactional, terminal output fans out only after commit, and the durable
  wiki now reflects the asynchronous-chat contract. Full frontend, Rust, and
  packaged-desktop validation has passed; resumed Codex turns use the process
  working directory because `exec resume` does not accept `--cd`.
- 2026-07-21 — T36 is complete. Rebuilds preserve the pre-claim activity
  boundary while restarting message delivery for a fresh provider, queued
  follow-ups resume when retry unblocks a failed session, and canonical
  transcript lifecycle events supersede cached frontend job state. Automated
  frontend and Rust validation passes; T42 remains in progress until the
  packaged desktop smoke scenario is repeated for these regressions.

## Milestones

| Milestone | Exit condition | Status |
| --- | --- | --- |
| Persistence and contracts | T01–T08 complete | complete |
| Durable delivery engine | T09–T16 complete | complete |
| Services and runtime | T17–T26 complete | complete |
| Prompt and UI | T27–T33 complete | complete |
| Verification and documentation | T34–T42 complete | in progress (T42) |
