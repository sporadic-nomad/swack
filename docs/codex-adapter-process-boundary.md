---
type: Decision
title: Codex adapter process boundary
description: Codex turns use AppState's verified executable, fixed V1 argument arrays, and stdin-only prompt delivery.
tags: [backend, codex, process-safety, runtime]
timestamp: 2026-07-19T00:00:00Z
---

# Decision

`codex_adapter::CodexAdapter` is the only V1 boundary that creates a Codex
process command. It receives a durable `AgentSession`, a provider-neutral
`PreparedTurn`, and a typed runtime event sink. Services and Tauri commands do
not select an executable, build Codex arguments, or send user chat content to
a process.

The adapter holds a clone of launch-scoped `AppState`. When Codex is available,
`AppState` supplies an opaque executable handle created from its already
canonicalized launch-PATH discovery and fixed `--version` check. The handle can
create a Tokio process command but does not expose a path string or a way to
replace the executable. An unavailable state returns a safe
`AgentError::ProviderUnavailable` before process creation.

# Fixed command forms

The adapter validates the stored model, canonical channel directory, and
optional provider session ID again before it creates a command. It uses no
shell and accepts no caller-owned extra arguments.

For a new provider session, the exact argument sequence is:

```text
--sandbox danger-full-access --ask-for-approval never exec \
  --json --model <model> --cd <canonical-directory> -
```

For a persisted provider session, the exact sequence is:

```text
--sandbox danger-full-access --ask-for-approval never exec resume \
  --json --model <model> --cd <canonical-directory> <provider-session-id> -
```

The trailing `-` selects stdin. The prompt is written to that stdin pipe and
the pipe is explicitly closed after the write. Prompt text, transcript
messages, and profile instructions never appear in the executable arguments.
V1 does not use either `--dangerously-bypass-approvals-and-sandbox` flag.

# Typed runtime handoff

The adapter's typed event channel reserves normalized records for provider
session establishment, text deltas, and tool lifecycle status. The runtime
will decide which records are transient and which compact records become
durable state; raw provider stdout and stderr do not cross this boundary.

# Related documents

- [Launch-scoped Codex availability](./codex-availability.md) - Trusted
  executable discovery and rechecks.
- [Prepared-turn context and prompt boundaries](./prepared-turn-context.md) -
  The provider-neutral context rendered for the adapter's stdin.
- [Typed Tauri commands and live-event delivery](./tauri-command-events.md) -
  The frontend and durable-event boundaries that do not own a process.
