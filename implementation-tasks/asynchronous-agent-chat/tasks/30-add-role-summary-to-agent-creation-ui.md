# T30 — Add role summary to agent creation UI

**Status:** not started  
**Depends on:** T08

## Goal

Collect a required public role summary when creating an agent.

## Scope

- Add a **Public role summary** input to `CreateAgentDialog.svelte` with
  concise explanatory copy and a 160-character UI cap.
- Include it in the details callback and create request.
- Update reset, validation, submission, and error state behavior.
- Treat backend UTF-8-byte validation as authoritative.

## Acceptance criteria

- The dialog cannot submit a blank role summary.
- Successful and failed submissions leave the field in the same predictable
  reset/error state as existing form values.
