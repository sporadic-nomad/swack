---
okf_version: "0.1"
---

# Swack Knowledge Wiki

This directory contains the durable, agent-readable knowledge base for the
Swack application. It describes the product, its domain language, and the
decisions that should remain discoverable across implementation work.

## Foundations

* [Definitions](./definitions.md) - Shared terms and domain concepts used by
  the Swack application and its planned multi-agent backend.
* [Backend test database helper](./backend-test-database.md) - Location and
  isolation rules for SQLite helpers used by Rust backend tests.
* [First-run SQLite schema bootstrap](./database-bootstrap.md) - Creation and
  clean-start rules for the durable SQLite database.
* [SQLite repository layer](./repository-layer.md) - SQL ownership and the
  durable agent, channel, and invitation repository contract.
* [Durable direct messages](./direct-messages.md) - One private,
  channel-backed conversation per agent with an optional Codex working
  context.
* [Launch-scoped Codex availability](./codex-availability.md) - Fixed Codex
  discovery, rechecks, and read-only behavior when the CLI is unavailable.
* [Typed Tauri commands and live-event delivery](./tauri-command-events.md) -
  Stable command results plus post-commit durable and transient event rules.
* [Local diagnostics](./local-diagnostics.md) - Redacted app-data log file
  location and diagnostic content boundaries.
* [Prepared-turn context and prompt boundaries](./prepared-turn-context.md) -
  Provider-neutral context assembly and fixed prompt authority boundaries.
* [Asynchronous agent chat delivery](./asynchronous-agent-chat.md) -
  Coalesced all-participant delivery, one-time session prompts, addressing,
  public roles, and autonomous-chat limits.
* [Interrupting active agent work](./agent-response-stop.md) - A local user can
  interrupt current automatic turns without pausing the channel.
* [Codex adapter process boundary](./codex-adapter-process-boundary.md) -
  Verified executable ownership, fixed V1 process arguments, and stdin-only
  prompt delivery.
* [Provider session resume and transcript rebuild](./provider-session-rebuild.md) -
  In-process recovery from an unavailable saved Codex session using only the
  durable final-message transcript.
* [Per-session runtime worker ownership](./runtime-worker-ownership.md) -
  In-memory worker wake coalescing with SQLite-backed FIFO job claims and
  independent session concurrency.
* [Durable agent turn outcomes](./agent-turn-outcomes.md) - Prompt-delivery
  acknowledgement plus atomic durable success, tool lifecycle, and failure
  transitions.
* [Durable frontend channel state](./frontend-durable-channel-state.md) -
  Typed Tauri client boundaries, availability-aware setup and dispatch, and
  canonical transcript/live-turn reconciliation.
* [Agent deletion](./agent-deletion.md) - Durable agent deactivation,
  active-turn interruption, and sidebar confirmation behavior.
* [Workspace channel deletion](./workspace-channel-deletion.md) - Permanent
  workspace-channel deletion, active-turn cancellation, and reconciliation.
* [Frontend UI map](./frontend-ui-map.md) - Component ownership, data-flow
  rules, and the safe path for common Svelte UI changes.
* [Frontend iconography](./frontend-iconography.md) - Shared Lucide icon-set
  decision and accessible UI-icon conventions.
* [Desktop window configuration](./desktop-window-configuration.md) - Native
  launch-window defaults, including Swack's maximized startup behavior.
