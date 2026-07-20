# Implementation Tasks - add-agent-persona

## Progress

- [x] T-001 - Add failing acceptance and characterization tests
- [ ] T-002 - Build the focused create-agent dialog and sidebar affordance
- [ ] T-003 - Coordinate offline creation and stale-read reconciliation in the route
- [ ] T-004 - Enforce the durable model catalogue and normalize existing profiles
- [ ] T-005 - Document the delivered agent-persona contract and verify the feature

## Parallelization Notes

T-001 establishes the shared frontend test wiring and the intended failing behavior, so it must finish first. T-002 and T-004 may then proceed in parallel: their conflict paths are respectively the frontend dialog/sidebar/CSS and the Rust service/command/migration/fixtures. After T-002, T-003 may run alongside T-004 because it changes only the route. T-005 follows all implementation tasks so its documentation and manual verification describe the delivered behavior.

## Task Structure Rules

- Task structure may not change during implementation without user approval.
- Adding, deleting, reordering, rescoping, or changing dependencies or acceptance checks requires user approval.
- Execution notes and completion checkboxes are updated by the implement phase.
