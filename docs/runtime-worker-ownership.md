---
type: Decision
title: Per-session runtime worker ownership
description: Swack uses one in-memory worker per agent session while SQLite remains the durable FIFO queue and execution authority.
tags: [backend, runtime, jobs, concurrency]
timestamp: 2026-07-19T00:00:00Z
---

# Decision

`RuntimeManager` owns only process-local worker task handles, active child
process handles, and a coalesced wake generation for each agent session. It
never stores jobs, messages, or provider state as a second queue. Restart
recovery therefore reconstructs truth entirely from SQLite and marks
unfinished `starting` or `running` work interrupted before a new runtime
exists.

## Claiming a turn

After a channel service transaction commits a queued job, its post-commit
notifier asks the runtime to wake that job's session. Duplicate wakes share
the existing worker. The worker uses one SQLite immediate transaction to claim
the oldest queued job, then commits the durable `starting` state for both the
job and its session. It next commits their `running` state and emits the
corresponding post-commit job and session notifications before invoking the
adapter.

SQLite's partial unique index on executing jobs is the final protection that
only one job per session can be `starting` or `running`, even if an unexpected
runtime race occurs. Separate session workers have no global semaphore and may
run concurrently.

## Idle exit and wakes

An idle worker checks its wake generation while holding the same map lock used
by notification. A concurrent wake either increments the generation before
the worker removes its slot, causing another durable queue check, or observes
the removed slot and starts a fresh worker. No wake is silently lost in the
worker-exit race.

Each spawned worker also receives a distinct in-memory generation. Task
attachment, idle removal, and adapter child-process registration require that
generation to still match the session slot. A delayed old worker can therefore
never attach to, remove, or unregister a newer worker's state.

## Active child supervision and shutdown

After the adapter spawns its fixed Codex command, it must register a
runtime-owned, cancellable child handle for that worker generation. The
registration is RAII-scoped to the adapter turn and is rejected when shutdown
or a worker replacement has already occurred. Application shutdown first
stops new wakes, then cancels worker tasks and kills/reaps all registered
children. This cleanup intentionally does not write a terminal job outcome;
durable startup recovery remains the authority for work interrupted by process
shutdown.

## Targeted cancellation

Workspace-channel deletion resolves that channel's durable session IDs and
cancels their workers before removing the channel rows. Agent deletion first
commits its profile deactivation and terminal `interrupted` job outcomes, so
new work can no longer be posted or claimed, then supplies the affected session
IDs to the runtime for cancellation. In both cases the runtime aborts the
matching worker tasks and kills/reaps every registered provider process. A
stale worker cannot commit a later lifecycle update because the durable job and
session no longer satisfy its guarded claim.

## Related concepts

- [SQLite repository layer](./repository-layer.md) - Durable FIFO job reads,
  guarded lifecycle updates, and the executing-job partial index.
- [Typed Tauri commands and live-event delivery](./tauri-command-events.md) -
  Service notifications occur only after queued jobs commit.
- [Codex adapter process boundary](./codex-adapter-process-boundary.md) - The
  narrow, fakeable provider invocation boundary used by a running worker.
- [Durable agent turn outcomes](./agent-turn-outcomes.md) - Prompt acceptance,
  transient output, and the terminal transactions a worker commits.

## Quiet windows and follow-up work

Workers claim only when a delivery's durable `eligible_at` deadline has passed.
Before then a worker waits for that deadline or a newer wake generation and
rereads SQLite. Queued work behind a failed session remains durable until an
explicit retry returns that session to `queued`.

There is one queued-job slot per session. When a running job fails after
activity has filled that slot, retry resumes the queued follow-up because its
high-water already covers the failed delivery. The failed predecessor remains a
terminal audit record, and the worker is woken only after the retry transaction
commits the successor and session state.

Visible output commits the message, ceiling increment, terminal state, and
downstream deliveries together. The runtime publishes committed records and
then wakes each recipient. Stale, silent, and ceiling-suppressed completions
create no downstream wake.
