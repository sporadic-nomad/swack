---
type: Decision
title: Codex adapter process boundary
description: Codex turns use AppState's verified executable, fixed V1 argument arrays, app-data diagnostics, and stdin-only prompt delivery.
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

For a new provider session with a selected working context, the exact argument
sequence is:

```text
--sandbox danger-full-access --ask-for-approval never exec \
  --json --model <model> --skip-git-repo-check --cd <canonical-directory> -
```

For a persisted provider session with a selected working context, the exact
sequence is:

```text
--sandbox danger-full-access --ask-for-approval never exec resume \
  --json --model <model> --skip-git-repo-check <provider-session-id> -
```

`exec resume` does not accept `--cd`. Every child therefore uses its selected
canonical channel directory as its operating-system cwd; fresh turns retain
the explicit `--cd` pair as well. A direct message without a selected context
uses Swack's canonical app-data `general-codex` directory instead. This
neutral directory prevents a process from inheriting the desktop launch
directory; it is not a sandbox or security boundary. `--skip-git-repo-check`
is part of every V1 turn because Swack has already validated or selected the
working context and direct-message general chat can intentionally run outside
a Git repository. The trailing `-` selects stdin. The prompt is written to
that stdin pipe and the pipe is explicitly closed after the write. Prompt
text, transcript messages, and profile instructions never appear in the
executable arguments. V1 does not use either
`--dangerously-bypass-approvals-and-sandbox` flag.

When a saved-session resume returns the narrow `SessionUnavailable` category,
the runtime clears that provider-only ID and runs the same durable job through
the new-session command form. It never treats generic process, authentication,
or configuration errors as a rebuild signal.

# Typed runtime handoff

The adapter's typed event channel reserves normalized records for provider
session establishment, text deltas, and tool lifecycle status. The runtime
will decide which records are transient and which compact records become
durable state; raw provider stdout and stderr do not cross this boundary. The
handoff is a fixed-capacity channel. It validates every normalized string,
limits each text delta to 32 KiB, and applies finite per-turn record, text,
and tool-lifecycle budgets. The adapter must emit `PromptAccepted` before any
normalized provider data or terminal marker, then terminate the stream with
exactly one matching completion or failure marker. The runtime rejects a
duplicate, out-of-order, or conflicting terminal sequence as sanitized
`output_invalid`, reaps the supervised child, and does not persist a final
message. Reaching a size or count boundary instead fails the turn with the
sanitized `output_limit_exceeded` category. A pre-ack boundary failure creates
no partial transcript row or frontend output event. The terminal marker must
be followed promptly by its matching adapter completion; a closed stream or a
hanging terminal attempt is cancelled and reaped. A newly established provider
session is persisted only if that event and the result report exactly the same
validated ID, so either one alone cannot alter durable session state.

Before it takes the process pipes, the adapter registers the spawned child
with the current runtime worker through a narrow, generation-bound supervisor
interface. The runtime can then cancel and reap that exact child during
application shutdown. If the worker is already stale or shutting down, the
adapter kills and reaps the child immediately and returns a finite process
failure; it never attaches the child to a newer worker.

# Bounded JSONL output

The adapter starts separate stdout and stderr drains before writing and closing
the stdin prompt, so provider startup output cannot fill a pipe and block the
prompt write. Stdout is read incrementally as JSONL with a 64 KiB line limit
and a 1 MiB total limit.
Malformed JSON, a malformed known event, or either limit becomes the finite
`OutputInvalid` or `OutputLimitExceeded` adapter error; raw lines are discarded
immediately after parsing.

The supported Codex JSONL protocol supplies `thread.started`, `item.*`,
`turn.completed`, `turn.failed`, and `error` records. The adapter keeps only
the bounded session ID and final agent message. It emits text solely as
transient `TextDelta` records, maps supported tool item types to static compact
labels, and emits finite completion/failure categories. It never reads command
text, aggregated tool output, MCP arguments/results, or other provider-only
fields into normalized events. Unknown well-formed event types are
debug-logged and ignored so a compatible newer CLI event cannot fail an
otherwise healthy turn.

Stderr is consumed in fixed-size chunks. It produces only a fixed diagnostic
summary for debug logging and a finite error category; no stderr excerpt,
normalized tail, or arbitrary token is kept, persisted, or sent to the
frontend. For an `exec resume` invocation only, a finite-state matcher
recognizes a nearby missing saved session, thread, or conversation pattern
(rather than generic resume, authentication, or configuration errors) and
returns `SessionUnavailable`, allowing the runtime to rebuild the provider
session on the next task. The same provider text from a new `exec` invocation
remains `ProcessFailed`.

Swack writes app logs to `logs/swack.log` under Tauri's app-data directory.
Adapter diagnostics in that file include stable IDs, finite error categories,
process-exit state, and redacted stderr presence summaries; they do not
include prompts, transcript text, raw stdout, raw stderr, command output, or
user-selected paths.

# Citations

- [Codex exec JSONL event schema for version 0.144.5](https://github.com/openai/codex/blob/rust-v0.144.5/codex-rs/exec/src/exec_events.rs)

# Related documents

- [Launch-scoped Codex availability](./codex-availability.md) - Trusted
  executable discovery and rechecks.
- [Prepared-turn context and prompt boundaries](./prepared-turn-context.md) -
  The provider-neutral context rendered for the adapter's stdin.
- [Provider session resume and transcript rebuild](./provider-session-rebuild.md) -
  The running-job transaction and complete-transcript recovery that follow a
  missing saved session.
- [Typed Tauri commands and live-event delivery](./tauri-command-events.md) -
  The frontend and durable-event boundaries that do not own a process.
