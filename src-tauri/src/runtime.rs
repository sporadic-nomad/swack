//! In-memory per-session workers for durable agent-turn jobs.
//!
//! SQLite remains the only queue and execution-lock authority. This module
//! owns only worker-task handles, active child-process handles, and coalesced
//! wake generations. A discarded [`RuntimeManager`] therefore has no job state
//! to recover: application startup reconstructs the truth from durable job
//! rows.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};

use sqlx::SqlitePool;
use tokio::task::JoinHandle;

use crate::{
    codex_adapter::{
        ActiveAgentProcess, ActiveProcessRegistration, AgentError, AgentEvent, AgentEventSink,
        CodingAgentAdapter, TurnProcessSupervisor,
    },
    domain::{AgentFailureCode, AgentSessionId, AppError, AppResult, SanitizedFailure, Timestamp},
    events::{
        AgentJobUpdatedEvent, AgentOutputEvent, AgentSessionUpdatedEvent, ChannelEventCreatedEvent,
        FrontendEventEmitter,
    },
    repositories::{self, AgentToolLifecycle, ClaimedAgentJob},
    turn_context,
};

/// Receives a post-commit signal that a session has queued work.
///
/// This boundary is intentionally narrower than worker ownership. A notifier
/// may wake an existing worker or arrange one worker for an idle session, but
/// it must never create a second worker for a session that is already busy.
/// The durable database remains the job queue and source of truth.
pub trait WorkerNotifier: Send + Sync {
    /// Wakes the worker responsible for exactly this agent session.
    fn notify_session_has_queued_job(&self, agent_session_id: AgentSessionId);
}

/// The process-local dispatcher for independent per-session workers.
///
/// `RuntimeManager` deliberately holds no durable job queue. Its state retains
/// only one Tokio task and one active child process per session, and it gives
/// each worker a unique generation so stale tasks cannot mutate replacements.
#[derive(Clone)]
pub struct RuntimeManager {
    inner: Arc<RuntimeInner>,
}

struct RuntimeInner {
    dependencies: WorkerDependencies,
    state: Mutex<RuntimeState>,
}

#[derive(Clone)]
struct WorkerDependencies {
    pool: SqlitePool,
    adapter: Arc<dyn CodingAgentAdapter>,
    frontend_event_emitter: Arc<dyn FrontendEventEmitter>,
}

/// All process-local runtime ownership. No durable data belongs here.
struct RuntimeState {
    accepting_wakes: bool,
    next_worker_generation: u64,
    next_process_generation: u64,
    workers: HashMap<AgentSessionId, WorkerEntry>,
    active_processes: HashMap<AgentSessionId, ActiveProcessEntry>,
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            accepting_wakes: true,
            next_worker_generation: 1,
            next_process_generation: 1,
            workers: HashMap::new(),
            active_processes: HashMap::new(),
        }
    }
}

/// Immutable identity for one spawned worker, not a durable job identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WorkerIdentity {
    agent_session_id: AgentSessionId,
    generation: u64,
}

/// One task slot plus its post-spawn wake generation and immutable owner.
struct WorkerEntry {
    owner: WorkerIdentity,
    wake_generation: u64,
    task: Option<JoinHandle<()>>,
}

/// A supervised child tied to exactly one worker and one registration.
struct ActiveProcessEntry {
    worker: WorkerIdentity,
    generation: u64,
    process: Arc<dyn ActiveAgentProcess>,
}

impl RuntimeManager {
    /// Creates an empty in-memory dispatcher from application-owned dependencies.
    pub fn new(
        pool: SqlitePool,
        adapter: Arc<dyn CodingAgentAdapter>,
        frontend_event_emitter: Arc<dyn FrontendEventEmitter>,
    ) -> Self {
        Self {
            inner: Arc::new(RuntimeInner {
                dependencies: WorkerDependencies {
                    pool,
                    adapter,
                    frontend_event_emitter,
                },
                state: Mutex::new(RuntimeState::default()),
            }),
        }
    }

    /// Returns the number of in-memory worker slots currently owned.
    #[cfg(test)]
    fn worker_count(&self) -> usize {
        self.inner
            .state
            .lock()
            .expect("runtime state lock must not be poisoned")
            .workers
            .len()
    }

    fn start_worker(&self, worker: WorkerIdentity) {
        let dependencies = self.inner.dependencies.clone();
        let inner = Arc::downgrade(&self.inner);
        let task = match tokio::runtime::Handle::try_current() {
            Ok(handle) => handle.spawn(async move {
                worker_loop(dependencies, inner, worker).await;
            }),
            Err(_) => {
                tracing::warn!(
                    agent_session_id = %worker.agent_session_id,
                    "Queued agent worker wake arrived without a Tokio runtime"
                );
                let mut state = self
                    .inner
                    .state
                    .lock()
                    .expect("runtime state lock must not be poisoned");
                remove_worker_entry_if_current(&mut state, worker);
                return;
            }
        };
        self.attach_worker_task(worker, task);
    }

    /// Associates a spawned task only with the exact worker that reserved it.
    fn attach_worker_task(&self, worker: WorkerIdentity, task: JoinHandle<()>) {
        let mut state = self
            .inner
            .state
            .lock()
            .expect("runtime state lock must not be poisoned");
        let attached = state
            .workers
            .get_mut(&worker.agent_session_id)
            .is_some_and(|entry| entry.owner == worker && entry.task.is_none());
        if attached {
            state
                .workers
                .get_mut(&worker.agent_session_id)
                .expect("matching worker entry should still exist")
                .task = Some(task);
        } else {
            task.abort();
        }
    }

    /// Stops scheduling, cancels workers, and reaps every registered child.
    pub async fn shutdown(&self) {
        let (tasks, processes) = detach_all_runtime_ownership(&self.inner);
        for task in &tasks {
            task.abort();
        }
        for task in tasks {
            let _ = task.await;
        }
        for process in processes {
            process.terminate_and_reap().await;
        }
    }
}

impl Drop for RuntimeManager {
    fn drop(&mut self) {
        if Arc::strong_count(&self.inner) != 1 {
            return;
        }

        let (tasks, processes) = detach_all_runtime_ownership(&self.inner);
        for task in tasks {
            task.abort();
        }
        if !processes.is_empty() {
            match tokio::runtime::Handle::try_current() {
                Ok(handle) => {
                    handle.spawn(async move {
                        for process in processes {
                            process.terminate_and_reap().await;
                        }
                    });
                }
                Err(_) => drop(processes),
            }
        }
    }
}

impl WorkerNotifier for RuntimeManager {
    /// Coalesces a committed queued-job wake into one per-session task.
    fn notify_session_has_queued_job(&self, agent_session_id: AgentSessionId) {
        let worker_to_start = {
            let mut state = self
                .inner
                .state
                .lock()
                .expect("runtime state lock must not be poisoned");
            if !state.accepting_wakes {
                return;
            }
            match state.workers.get_mut(&agent_session_id) {
                Some(entry) => {
                    entry.wake_generation = entry.wake_generation.wrapping_add(1);
                    None
                }
                None => {
                    let worker = WorkerIdentity {
                        agent_session_id,
                        generation: next_generation(&mut state.next_worker_generation),
                    };
                    state.workers.insert(
                        agent_session_id,
                        WorkerEntry {
                            owner: worker,
                            wake_generation: 0,
                            task: None,
                        },
                    );
                    Some(worker)
                }
            }
        };

        if let Some(worker) = worker_to_start {
            self.start_worker(worker);
        }
    }
}

async fn worker_loop(
    dependencies: WorkerDependencies,
    inner: Weak<RuntimeInner>,
    worker: WorkerIdentity,
) {
    let mut observed_wake_generation = 0;

    loop {
        if !worker_is_current(&inner, worker) {
            return;
        }
        let claim = match claim_next_job(&dependencies.pool, worker.agent_session_id).await {
            Ok(claim) => claim,
            Err(error) => {
                tracing::warn!(
                    agent_session_id = %worker.agent_session_id,
                    error_code = ?error.code,
                    "Unable to claim queued agent work"
                );
                remove_worker(&inner, worker).await;
                return;
            }
        };

        let Some(claim) = claim else {
            if exit_or_recheck_after_idle(&inner, worker, &mut observed_wake_generation) {
                return;
            }
            continue;
        };

        if !worker_is_current(&inner, worker) {
            return;
        }
        publish_lifecycle_update(&dependencies, &claim);
        let Some(claim) = mark_claim_running(&dependencies.pool, claim).await else {
            remove_worker(&inner, worker).await;
            return;
        };
        if !worker_is_current(&inner, worker) {
            return;
        }
        publish_lifecycle_update(&dependencies, &claim);

        match invoke_adapter(&dependencies, &inner, worker, claim).await {
            Ok(TurnDisposition::Completed) => {
                // A completed turn returns the session to idle in the same
                // transaction that writes its final message. Continue so the
                // same per-session worker claims the next durable FIFO job.
                continue;
            }
            Ok(TurnDisposition::Failed) => {
                // A failed session deliberately keeps later jobs queued until
                // explicit retry; do not silently bypass the failed FIFO row.
                remove_worker(&inner, worker).await;
                return;
            }
            Err(error) => {
                tracing::warn!(
                    agent_session_id = %worker.agent_session_id,
                    error_code = ?error.code,
                    "Unable to persist an agent turn terminal outcome"
                );
                remove_worker(&inner, worker).await;
                return;
            }
        }
    }
}

async fn claim_next_job(
    pool: &SqlitePool,
    agent_session_id: AgentSessionId,
) -> AppResult<Option<ClaimedAgentJob>> {
    repositories::claim_oldest_queued_agent_job(pool, agent_session_id, Timestamp::now()?).await
}

async fn mark_claim_running(pool: &SqlitePool, claim: ClaimedAgentJob) -> Option<ClaimedAgentJob> {
    match repositories::mark_claimed_agent_job_running(pool, claim, Timestamp::now().ok()?).await {
        Ok(claim) => claim,
        Err(error) => {
            tracing::warn!(error_code = ?error.code, "Unable to mark claimed agent job running");
            None
        }
    }
}

fn publish_lifecycle_update(dependencies: &WorkerDependencies, claim: &ClaimedAgentJob) {
    let _ = dependencies
        .frontend_event_emitter
        .emit_agent_job_updated(AgentJobUpdatedEvent {
            channel_id: claim.session.channel_id,
            job: claim.job.clone(),
        });
    let _ = dependencies
        .frontend_event_emitter
        .emit_agent_session_updated(AgentSessionUpdatedEvent {
            session: claim.session.clone(),
        });
}

/// The terminal durable disposition of one worker-owned job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TurnDisposition {
    Completed,
    Failed,
}

/// The result of one provider invocation while the durable job remains running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AdapterAttemptDisposition {
    Completed,
    Failed(AgentFailureCode),
    SessionUnavailable,
}

async fn invoke_adapter(
    dependencies: &WorkerDependencies,
    inner: &Weak<RuntimeInner>,
    worker: WorkerIdentity,
    claim: ClaimedAgentJob,
) -> AppResult<TurnDisposition> {
    let mut claim = claim;
    loop {
        match invoke_adapter_attempt(dependencies, inner, worker, &claim).await? {
            AdapterAttemptDisposition::Completed => return Ok(TurnDisposition::Completed),
            AdapterAttemptDisposition::Failed(failure_code) => {
                persist_turn_failure(dependencies, &claim, failure_code).await?;
                return Ok(TurnDisposition::Failed);
            }
            AdapterAttemptDisposition::SessionUnavailable => {
                let rebuilt = match repositories::rebuild_running_agent_session(
                    &dependencies.pool,
                    &claim,
                    Timestamp::now()?,
                )
                .await
                {
                    Ok(rebuilt) => rebuilt,
                    Err(error) => {
                        tracing::warn!(
                            agent_session_id = %claim.session.id,
                            error_code = ?error.code,
                            "Unable to prepare a fresh provider session after resume failure"
                        );
                        persist_turn_failure(dependencies, &claim, AgentFailureCode::Internal)
                            .await?;
                        return Ok(TurnDisposition::Failed);
                    }
                };
                publish_session_rebuilt(dependencies, &rebuilt);
                claim = ClaimedAgentJob {
                    job: rebuilt.job,
                    session: rebuilt.session,
                };
            }
        }
    }
}

/// Executes one provider attempt for a durable running job.
///
/// A saved provider session can fail without invalidating the durable job. In
/// that one case the caller records a rebuild and runs this function again
/// with the provider ID and delivery cursor reset. Every other finite adapter
/// outcome remains a normal terminal turn failure.
async fn invoke_adapter_attempt(
    dependencies: &WorkerDependencies,
    inner: &Weak<RuntimeInner>,
    worker: WorkerIdentity,
    claim: &ClaimedAgentJob,
) -> AppResult<AdapterAttemptDisposition> {
    let turn =
        match turn_context::load_prepared_turn(&dependencies.pool, claim.session.id, claim.job.id)
            .await
        {
            Ok(turn) => turn,
            Err(error) => {
                tracing::warn!(
                    agent_session_id = %claim.session.id,
                    error_code = ?error.code,
                    "Unable to load a running agent turn"
                );
                return Ok(AdapterAttemptDisposition::Failed(
                    AgentFailureCode::Internal,
                ));
            }
        };
    let (sink, mut events) = AgentEventSink::channel();
    let process_supervisor: Arc<dyn TurnProcessSupervisor> =
        Arc::new(RuntimeTurnProcessSupervisor {
            inner: inner.clone(),
            worker,
        });
    let expected_last_delivered_seq = turn.message_range.after_sequence;
    let highest_delivered_seq = turn.highest_delivered_seq;
    let run_turn = dependencies
        .adapter
        .run_turn(&claim.session, turn, sink, process_supervisor);
    tokio::pin!(run_turn);

    // The receiver stays open until every adapter sender drops. This lets the
    // runtime commit ordered tool events that were already emitted when the
    // provider future resolves, while the prompt acknowledgement advances the
    // cursor during process execution rather than after terminal completion.
    let mut result = None;
    let mut prompt_accepted = false;
    let mut runtime_failure = None;
    let mut reported_failure = None;
    let mut reported_completion = false;
    let mut reported_provider_session_id = None;
    let mut pending_text_deltas = Vec::new();
    let mut pending_tool_lifecycle = Vec::new();
    loop {
        tokio::select! {
            adapter_result = &mut run_turn, if result.is_none() => {
                result = Some(adapter_result);
            }
            Some(event) = events.recv() => {
                match event {
                    AgentEvent::PromptAccepted => {
                        if prompt_accepted {
                            runtime_failure.get_or_insert(AgentFailureCode::Internal);
                            continue;
                        }
                        match repositories::accept_running_agent_turn_input(
                            &dependencies.pool,
                            &claim,
                            expected_last_delivered_seq,
                            highest_delivered_seq,
                            Timestamp::now()?,
                        ).await {
                            Ok(accepted) => {
                                prompt_accepted = true;
                                if let Some(accepted) = accepted {
                                    let _ = dependencies.frontend_event_emitter.emit_agent_session_updated(
                                        AgentSessionUpdatedEvent { session: accepted.session },
                                    );
                                }
                                for delta in std::mem::take(&mut pending_text_deltas) {
                                    emit_transient_text_delta(dependencies, &claim, delta);
                                }
                                for lifecycle in std::mem::take(&mut pending_tool_lifecycle) {
                                    if persist_tool_lifecycle(dependencies, &claim, lifecycle).await.is_err() {
                                        runtime_failure.get_or_insert(AgentFailureCode::Internal);
                                        break;
                                    }
                                }
                            }
                            Err(error) => {
                                tracing::warn!(
                                    agent_session_id = %claim.session.id,
                                    error_code = ?error.code,
                                    "Unable to acknowledge accepted agent prompt"
                                );
                                runtime_failure.get_or_insert(AgentFailureCode::Internal);
                            }
                        }
                    }
                    AgentEvent::SessionEstablished { provider_session_id } => {
                        if reported_provider_session_id
                            .as_ref()
                            .is_some_and(|existing| existing != &provider_session_id)
                        {
                            runtime_failure.get_or_insert(AgentFailureCode::OutputInvalid);
                        } else {
                            reported_provider_session_id = Some(provider_session_id);
                        }
                    }
                    AgentEvent::TextDelta { text } => {
                        if prompt_accepted {
                            emit_transient_text_delta(dependencies, &claim, text);
                        } else {
                            // A provider can write startup output while stdin
                            // is still being written. Do not expose it unless
                            // the prompt acknowledgement commits; failed
                            // startup text is discarded with the turn.
                            pending_text_deltas.push(text);
                        }
                    }
                    AgentEvent::ToolStarted { tool_name, label } => {
                        let lifecycle = AgentToolLifecycle::Started { tool_name, label };
                        if prompt_accepted {
                            if persist_tool_lifecycle(dependencies, &claim, lifecycle).await.is_err() {
                                runtime_failure.get_or_insert(AgentFailureCode::Internal);
                            }
                        } else {
                            pending_tool_lifecycle.push(lifecycle);
                        }
                    }
                    AgentEvent::ToolFinished { tool_name, label, outcome } => {
                        let lifecycle = AgentToolLifecycle::Finished { tool_name, label, outcome };
                        if prompt_accepted {
                            if persist_tool_lifecycle(dependencies, &claim, lifecycle).await.is_err() {
                                runtime_failure.get_or_insert(AgentFailureCode::Internal);
                            }
                        } else {
                            pending_tool_lifecycle.push(lifecycle);
                        }
                    }
                    AgentEvent::TurnCompleted => {
                        reported_completion = true;
                    }
                    AgentEvent::TurnFailed { failure_code } => {
                        reported_failure.get_or_insert(failure_code);
                    }
                }
            }
            else => break,
        }
    }

    let result = result.ok_or_else(AppError::internal)?;
    let adapter_reported_session_unavailable =
        matches!(&result, Err(AgentError::SessionUnavailable));
    let may_rebuild_provider_session = claim.session.provider_session_id.is_some()
        && adapter_reported_session_unavailable
        && runtime_failure.is_none()
        && !reported_completion
        && reported_failure
            .is_none_or(|failure_code| failure_code == AgentFailureCode::SessionUnavailable);
    if may_rebuild_provider_session {
        return Ok(AdapterAttemptDisposition::SessionUnavailable);
    }
    let failure_code = runtime_failure
        .or(reported_failure)
        .or_else(|| result.as_ref().err().map(|error| error.failure_code()))
        .or_else(|| (!prompt_accepted).then_some(AgentFailureCode::Internal));
    if let Some(failure_code) = failure_code {
        return Ok(AdapterAttemptDisposition::Failed(failure_code));
    }

    let turn_result = result.expect("a non-failed adapter result should be present");
    if turn_result.final_text.trim().is_empty() {
        return Ok(AdapterAttemptDisposition::Failed(
            AgentFailureCode::OutputInvalid,
        ));
    }
    if turn_result
        .provider_session_id
        .as_ref()
        .zip(reported_provider_session_id.as_ref())
        .is_some_and(|(result_id, reported_id)| result_id != reported_id)
    {
        return Ok(AdapterAttemptDisposition::Failed(
            AgentFailureCode::OutputInvalid,
        ));
    }
    let provider_session_id = turn_result
        .provider_session_id
        .or(reported_provider_session_id);
    match repositories::complete_running_agent_turn(
        &dependencies.pool,
        &claim,
        turn_result.final_text,
        provider_session_id,
        Timestamp::now()?,
    )
    .await
    {
        Ok(completed) => {
            let _ = dependencies
                .frontend_event_emitter
                .emit_channel_event_created(ChannelEventCreatedEvent {
                    event: completed.message,
                });
            let _ = dependencies
                .frontend_event_emitter
                .emit_channel_event_created(ChannelEventCreatedEvent {
                    event: completed.turn_finished,
                });
            let _ =
                dependencies
                    .frontend_event_emitter
                    .emit_agent_job_updated(AgentJobUpdatedEvent {
                        channel_id: completed.session.channel_id,
                        job: completed.job,
                    });
            let _ = dependencies
                .frontend_event_emitter
                .emit_agent_session_updated(AgentSessionUpdatedEvent {
                    session: completed.session,
                });
            Ok(AdapterAttemptDisposition::Completed)
        }
        Err(error) => {
            tracing::warn!(
                agent_session_id = %claim.session.id,
                error_code = ?error.code,
                "Unable to persist a successful turn; recording a safe failure"
            );
            Ok(AdapterAttemptDisposition::Failed(
                AgentFailureCode::Internal,
            ))
        }
    }
}

/// Publishes the compact rebuild audit only after its transaction commits.
fn publish_session_rebuilt(
    dependencies: &WorkerDependencies,
    rebuilt: &repositories::RebuiltRunningAgentSession,
) {
    let _ = dependencies
        .frontend_event_emitter
        .emit_channel_event_created(ChannelEventCreatedEvent {
            event: rebuilt.event.clone(),
        });
    let _ = dependencies
        .frontend_event_emitter
        .emit_agent_session_updated(AgentSessionUpdatedEvent {
            session: rebuilt.session.clone(),
        });
}

/// Forwards one acknowledged live delta without making it durable state.
fn emit_transient_text_delta(
    dependencies: &WorkerDependencies,
    claim: &ClaimedAgentJob,
    delta: String,
) {
    let _ = dependencies
        .frontend_event_emitter
        .emit_agent_output(AgentOutputEvent {
            channel_id: claim.session.channel_id,
            agent_session_id: claim.session.id,
            delta,
        });
}

/// Writes one compact tool event and notifies listeners only after commit.
async fn persist_tool_lifecycle(
    dependencies: &WorkerDependencies,
    claim: &ClaimedAgentJob,
    lifecycle: AgentToolLifecycle,
) -> AppResult<()> {
    let event = repositories::append_running_agent_tool_lifecycle(
        &dependencies.pool,
        claim,
        lifecycle,
        Timestamp::now()?,
    )
    .await?;
    let _ = dependencies
        .frontend_event_emitter
        .emit_channel_event_created(ChannelEventCreatedEvent { event });
    Ok(())
}

/// Writes one finite failure outcome and publishes only its committed records.
async fn persist_turn_failure(
    dependencies: &WorkerDependencies,
    claim: &ClaimedAgentJob,
    failure_code: AgentFailureCode,
) -> AppResult<()> {
    let failed = repositories::fail_running_agent_turn(
        &dependencies.pool,
        claim,
        SanitizedFailure::new(failure_code),
        Timestamp::now()?,
    )
    .await?;
    let _ = dependencies
        .frontend_event_emitter
        .emit_channel_event_created(ChannelEventCreatedEvent {
            event: failed.turn_failed,
        });
    let _ = dependencies
        .frontend_event_emitter
        .emit_agent_job_updated(AgentJobUpdatedEvent {
            channel_id: failed.session.channel_id,
            job: failed.job,
        });
    let _ = dependencies
        .frontend_event_emitter
        .emit_agent_session_updated(AgentSessionUpdatedEvent {
            session: failed.session,
        });
    Ok(())
}

fn exit_or_recheck_after_idle(
    inner: &Weak<RuntimeInner>,
    worker: WorkerIdentity,
    observed_wake_generation: &mut u64,
) -> bool {
    let Some(inner) = inner.upgrade() else {
        return true;
    };
    let mut state = inner
        .state
        .lock()
        .expect("runtime state lock must not be poisoned");
    if !state.accepting_wakes {
        remove_worker_entry_if_current(&mut state, worker);
        return true;
    }
    let Some(entry) = state.workers.get(&worker.agent_session_id) else {
        return true;
    };
    if entry.owner != worker {
        return true;
    }
    if entry.wake_generation != *observed_wake_generation {
        *observed_wake_generation = entry.wake_generation;
        return false;
    }

    remove_worker_entry_if_current(&mut state, worker);
    true
}

async fn remove_worker(inner: &Weak<RuntimeInner>, worker: WorkerIdentity) {
    let orphaned_process = inner.upgrade().and_then(|inner| {
        let mut state = inner
            .state
            .lock()
            .expect("runtime state lock must not be poisoned");
        remove_worker_entry_if_current(&mut state, worker)
    });
    if let Some(process) = orphaned_process {
        process.terminate_and_reap().await;
    }
}

fn worker_is_current(inner: &Weak<RuntimeInner>, worker: WorkerIdentity) -> bool {
    inner.upgrade().is_some_and(|inner| {
        let state = inner
            .state
            .lock()
            .expect("runtime state lock must not be poisoned");
        state.accepting_wakes
            && state
                .workers
                .get(&worker.agent_session_id)
                .is_some_and(|entry| entry.owner == worker)
    })
}

/// Removes only the matching worker and a child registered by that worker.
fn remove_worker_entry_if_current(
    state: &mut RuntimeState,
    worker: WorkerIdentity,
) -> Option<Arc<dyn ActiveAgentProcess>> {
    if !state
        .workers
        .get(&worker.agent_session_id)
        .is_some_and(|entry| entry.owner == worker)
    {
        return None;
    }

    state.workers.remove(&worker.agent_session_id);
    if state
        .active_processes
        .get(&worker.agent_session_id)
        .is_some_and(|entry| entry.worker == worker)
    {
        return state
            .active_processes
            .remove(&worker.agent_session_id)
            .map(|entry| entry.process);
    }
    None
}

fn next_generation(next: &mut u64) -> u64 {
    let generation = *next;
    *next = next.wrapping_add(1);
    if generation == 0 {
        next_generation(next)
    } else {
        generation
    }
}

fn detach_all_runtime_ownership(
    inner: &RuntimeInner,
) -> (Vec<JoinHandle<()>>, Vec<Arc<dyn ActiveAgentProcess>>) {
    let mut state = inner
        .state
        .lock()
        .expect("runtime state lock must not be poisoned");
    state.accepting_wakes = false;
    let tasks = state
        .workers
        .drain()
        .filter_map(|(_, mut entry)| entry.task.take())
        .collect();
    let processes = state
        .active_processes
        .drain()
        .map(|(_, entry)| entry.process)
        .collect();
    (tasks, processes)
}

/// The adapter-visible process-registration endpoint for one worker identity.
#[derive(Clone)]
struct RuntimeTurnProcessSupervisor {
    inner: Weak<RuntimeInner>,
    worker: WorkerIdentity,
}

impl TurnProcessSupervisor for RuntimeTurnProcessSupervisor {
    fn register_active_process(
        &self,
        process: Arc<dyn ActiveAgentProcess>,
    ) -> ActiveProcessRegistration {
        let Some(inner) = self.inner.upgrade() else {
            return ActiveProcessRegistration::rejected();
        };
        let process_generation = {
            let mut state = inner
                .state
                .lock()
                .expect("runtime state lock must not be poisoned");
            if !state.accepting_wakes
                || !state
                    .workers
                    .get(&self.worker.agent_session_id)
                    .is_some_and(|entry| entry.owner == self.worker)
                || state
                    .active_processes
                    .contains_key(&self.worker.agent_session_id)
            {
                return ActiveProcessRegistration::rejected();
            }

            let process_generation = next_generation(&mut state.next_process_generation);
            state.active_processes.insert(
                self.worker.agent_session_id,
                ActiveProcessEntry {
                    worker: self.worker,
                    generation: process_generation,
                    process,
                },
            );
            process_generation
        };
        let inner = Arc::downgrade(&inner);
        let worker = self.worker;
        ActiveProcessRegistration::registered(move || {
            let Some(inner) = inner.upgrade() else {
                return;
            };
            let mut state = inner
                .state
                .lock()
                .expect("runtime state lock must not be poisoned");
            if state
                .active_processes
                .get(&worker.agent_session_id)
                .is_some_and(|entry| {
                    entry.worker == worker && entry.generation == process_generation
                })
            {
                state.active_processes.remove(&worker.agent_session_id);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{HashMap, VecDeque},
        future::Future,
        path::PathBuf,
        pin::Pin,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc, Mutex,
        },
        time::Duration,
    };

    use tempfile::TempDir;
    use tokio::sync::{oneshot, Notify};

    use super::*;
    use crate::{
        codex_adapter::{AgentError, TurnResult},
        domain::{
            AgentFailureCode, AgentJobId, AgentJobStatus, AgentSession, AgentSessionId,
            AgentSessionStatus, AgentUser, AgentUserId, Channel, ChannelEventId,
            ChannelEventPayload, ChannelId, EventAuthorType, MessageEventPayload, Provider,
            SanitizedFailure, ToolStartedEventPayload, TurnFailedEventPayload,
        },
        events::{ChannelEventCreatedEvent, FrontendEventEmission, FrontendEventEmitter},
        repositories::{
            self, AgentSessionTransition, CanonicalWorkingDirectory, NewAgentInvitation,
            NewChannel, NewChannelEvent, NewQueuedAgentJob,
        },
    };

    #[derive(Default)]
    struct RecordingEmitter {
        channel_events: Mutex<Vec<ChannelEventCreatedEvent>>,
        job_updates: Mutex<Vec<AgentJobUpdatedEvent>>,
        outputs: Mutex<Vec<AgentOutputEvent>>,
        session_updates: Mutex<Vec<AgentSessionUpdatedEvent>>,
    }

    impl FrontendEventEmitter for RecordingEmitter {
        fn emit_channel_event_created(
            &self,
            payload: ChannelEventCreatedEvent,
        ) -> FrontendEventEmission {
            self.channel_events.lock().unwrap().push(payload);
            FrontendEventEmission::Emitted
        }

        fn emit_agent_job_updated(&self, payload: AgentJobUpdatedEvent) -> FrontendEventEmission {
            self.job_updates.lock().unwrap().push(payload);
            FrontendEventEmission::Emitted
        }

        fn emit_agent_output(&self, payload: AgentOutputEvent) -> FrontendEventEmission {
            self.outputs.lock().unwrap().push(payload);
            FrontendEventEmission::Emitted
        }

        fn emit_agent_session_updated(
            &self,
            payload: AgentSessionUpdatedEvent,
        ) -> FrontendEventEmission {
            self.session_updates.lock().unwrap().push(payload);
            FrontendEventEmission::Emitted
        }
    }

    struct BlockingAdapter {
        calls: Mutex<Vec<AgentSessionId>>,
        started: Arc<Notify>,
        release_receivers: Mutex<HashMap<AgentSessionId, oneshot::Receiver<()>>>,
    }

    impl BlockingAdapter {
        fn new(release_receivers: HashMap<AgentSessionId, oneshot::Receiver<()>>) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                started: Arc::new(Notify::new()),
                release_receivers: Mutex::new(release_receivers),
            }
        }

        async fn wait_for_calls(&self, expected: usize) {
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    // Register before inspecting the predicate. `Notify` does
                    // not retain `notify_waiters` calls for future listeners,
                    // so reversing these two lines can lose a test wake.
                    let notified = self.started.notified();
                    if self.calls.lock().unwrap().len() >= expected {
                        return;
                    }
                    notified.await;
                }
            })
            .await
            .expect("adapter calls should begin promptly");
        }
    }

    impl CodingAgentAdapter for BlockingAdapter {
        fn run_turn<'a>(
            &'a self,
            session: &'a AgentSession,
            _turn: crate::domain::PreparedTurn,
            _sink: AgentEventSink,
            _process_supervisor: Arc<dyn TurnProcessSupervisor>,
        ) -> Pin<Box<dyn Future<Output = Result<TurnResult, AgentError>> + Send + 'a>> {
            let session_id = session.id;
            Box::pin(async move {
                self.calls.lock().unwrap().push(session_id);
                self.started.notify_waiters();
                let receiver = self
                    .release_receivers
                    .lock()
                    .unwrap()
                    .remove(&session_id)
                    .expect("each test session should run once");
                let _ = receiver.await;
                Ok(TurnResult::default())
            })
        }
    }

    /// A deterministic fake that can emit normalized records before it is
    /// released to return its terminal result. This makes cursor timing and
    /// post-commit event ordering observable without starting a process.
    struct ScriptedAdapter {
        calls: Mutex<Vec<AgentSessionId>>,
        observed_calls: Mutex<Vec<ObservedAdapterCall>>,
        plans: Mutex<HashMap<AgentSessionId, VecDeque<ScriptedTurn>>>,
        started: Arc<Notify>,
    }

    #[derive(Clone, Debug)]
    struct ObservedAdapterCall {
        provider_session_id: Option<String>,
        turn: crate::domain::PreparedTurn,
    }

    struct ScriptedTurn {
        events: Vec<AgentEvent>,
        result: Result<TurnResult, AgentError>,
        finish_receiver: Option<oneshot::Receiver<()>>,
    }

    impl ScriptedAdapter {
        fn new(plans: HashMap<AgentSessionId, VecDeque<ScriptedTurn>>) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                observed_calls: Mutex::new(Vec::new()),
                plans: Mutex::new(plans),
                started: Arc::new(Notify::new()),
            }
        }

        async fn wait_for_calls(&self, expected: usize) {
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let notified = self.started.notified();
                    if self.calls.lock().unwrap().len() >= expected {
                        return;
                    }
                    notified.await;
                }
            })
            .await
            .expect("scripted adapter calls should begin promptly");
        }
    }

    impl CodingAgentAdapter for ScriptedAdapter {
        fn run_turn<'a>(
            &'a self,
            session: &'a AgentSession,
            turn: crate::domain::PreparedTurn,
            sink: AgentEventSink,
            _process_supervisor: Arc<dyn TurnProcessSupervisor>,
        ) -> Pin<Box<dyn Future<Output = Result<TurnResult, AgentError>> + Send + 'a>> {
            let session_id = session.id;
            self.calls.lock().unwrap().push(session_id);
            self.observed_calls
                .lock()
                .unwrap()
                .push(ObservedAdapterCall {
                    provider_session_id: session.provider_session_id.clone(),
                    turn,
                });
            let plan = self
                .plans
                .lock()
                .unwrap()
                .get_mut(&session_id)
                .and_then(VecDeque::pop_front)
                .expect("a scripted turn should exist for every adapter invocation");
            let started = self.started.clone();
            Box::pin(async move {
                for event in plan.events {
                    sink.emit(event)?;
                }
                started.notify_waiters();
                if let Some(receiver) = plan.finish_receiver {
                    let _ = receiver.await;
                }
                plan.result
            })
        }
    }

    struct RecordingProcess {
        terminate_calls: AtomicUsize,
    }

    impl RecordingProcess {
        fn new() -> Self {
            Self {
                terminate_calls: AtomicUsize::new(0),
            }
        }
    }

    impl ActiveAgentProcess for RecordingProcess {
        fn terminate_and_reap<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
            Box::pin(async move {
                self.terminate_calls.fetch_add(1, Ordering::SeqCst);
            })
        }
    }

    struct DropMarker(Arc<AtomicUsize>);

    impl Drop for DropMarker {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn duplicate_wakes_coalesce_to_one_running_worker_and_durable_claim() {
        let fixture = RuntimeFixture::new().await;
        let (_release, release_receiver) = oneshot::channel();
        let adapter = Arc::new(BlockingAdapter::new(HashMap::from([(
            fixture.session.id,
            release_receiver,
        )])));
        let emitter = Arc::new(RecordingEmitter::default());
        let runtime = RuntimeManager::new(fixture.pool.clone(), adapter.clone(), emitter.clone());
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        runtime.notify_session_has_queued_job(fixture.session.id);
        runtime.notify_session_has_queued_job(fixture.session.id);
        adapter.wait_for_calls(1).await;

        assert_eq!(
            adapter.calls.lock().unwrap().as_slice(),
            &[fixture.session.id]
        );
        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .unwrap()
                .status,
            AgentJobStatus::Running
        );
        assert_eq!(
            repositories::get_agent_session_by_id(&fixture.pool, fixture.session.id)
                .await
                .unwrap()
                .status,
            AgentSessionStatus::Running
        );
        assert_eq!(
            emitter
                .job_updates
                .lock()
                .unwrap()
                .iter()
                .map(|payload| payload.job.status)
                .collect::<Vec<_>>(),
            vec![AgentJobStatus::Starting, AgentJobStatus::Running]
        );
        assert_eq!(runtime.worker_count(), 1);
    }

    #[tokio::test]
    async fn a_wake_after_an_idle_worker_exits_starts_a_fresh_worker() {
        let fixture = RuntimeFixture::new().await;
        let (_release, release_receiver) = oneshot::channel();
        let adapter = Arc::new(BlockingAdapter::new(HashMap::from([(
            fixture.session.id,
            release_receiver,
        )])));
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            adapter.clone(),
            Arc::new(RecordingEmitter::default()),
        );

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_worker_count(&runtime, 0).await;
        let job = fixture.queue_job(fixture.session.id, 1).await;
        runtime.notify_session_has_queued_job(fixture.session.id);
        adapter.wait_for_calls(1).await;

        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .unwrap()
                .status,
            AgentJobStatus::Running
        );
    }

    #[tokio::test]
    async fn forced_idle_exit_rechecks_a_wake_before_removing_its_worker_slot() {
        let fixture = RuntimeFixture::new().await;
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            Arc::new(BlockingAdapter::new(HashMap::new())),
            Arc::new(RecordingEmitter::default()),
        );
        let worker = reserve_worker_for_test(&runtime, fixture.session.id);
        let weak = Arc::downgrade(&runtime.inner);
        {
            let mut state = runtime.inner.state.lock().unwrap();
            state
                .workers
                .get_mut(&fixture.session.id)
                .unwrap()
                .wake_generation = 1;
        }

        let mut observed_wake_generation = 0;
        assert!(
            !exit_or_recheck_after_idle(&weak, worker, &mut observed_wake_generation),
            "the forced concurrent wake must make the idle worker recheck SQLite"
        );
        assert_eq!(observed_wake_generation, 1);
        assert_eq!(runtime.worker_count(), 1);
        assert!(exit_or_recheck_after_idle(
            &weak,
            worker,
            &mut observed_wake_generation
        ));
        assert_eq!(runtime.worker_count(), 0);
    }

    #[tokio::test]
    async fn stale_task_attachment_cannot_replace_a_newer_worker_slot() {
        let fixture = RuntimeFixture::new().await;
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            Arc::new(BlockingAdapter::new(HashMap::new())),
            Arc::new(RecordingEmitter::default()),
        );
        let stale_worker = reserve_worker_for_test(&runtime, fixture.session.id);
        {
            let mut state = runtime.inner.state.lock().unwrap();
            state.workers.remove(&fixture.session.id);
        }
        let replacement_worker = reserve_worker_for_test(&runtime, fixture.session.id);
        let dropped = Arc::new(AtomicUsize::new(0));
        let marker = dropped.clone();
        let (started_sender, started_receiver) = oneshot::channel();
        let stale_task = tokio::spawn(async move {
            let _marker = DropMarker(marker);
            let _ = started_sender.send(());
            std::future::pending::<()>().await;
        });
        started_receiver
            .await
            .expect("the stale task should be running before attachment");

        runtime.attach_worker_task(stale_worker, stale_task);
        tokio::time::timeout(Duration::from_secs(1), async {
            while dropped.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the stale task should be aborted instead of attached");

        let state = runtime.inner.state.lock().unwrap();
        let replacement = state.workers.get(&fixture.session.id).unwrap();
        assert_eq!(replacement.owner, replacement_worker);
        assert!(replacement.task.is_none());
    }

    #[tokio::test]
    async fn shutdown_reaps_only_the_process_registered_by_the_current_worker() {
        let fixture = RuntimeFixture::new().await;
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            Arc::new(BlockingAdapter::new(HashMap::new())),
            Arc::new(RecordingEmitter::default()),
        );
        let worker = reserve_worker_for_test(&runtime, fixture.session.id);
        let supervisor = RuntimeTurnProcessSupervisor {
            inner: Arc::downgrade(&runtime.inner),
            worker,
        };
        let process = Arc::new(RecordingProcess::new());
        let registration = supervisor.register_active_process(process.clone());
        assert!(registration.is_registered());

        runtime.shutdown().await;

        assert_eq!(process.terminate_calls.load(Ordering::SeqCst), 1);
        assert_eq!(runtime.worker_count(), 0);
        assert!(runtime
            .inner
            .state
            .lock()
            .unwrap()
            .active_processes
            .is_empty());
        drop(registration);
        runtime.notify_session_has_queued_job(fixture.session.id);
        assert_eq!(runtime.worker_count(), 0, "shutdown rejects new wakes");
    }

    #[tokio::test]
    async fn one_session_claims_its_oldest_job_and_never_runs_a_second_job_concurrently() {
        let fixture = RuntimeFixture::new().await;
        let (_release, release_receiver) = oneshot::channel();
        let adapter = Arc::new(BlockingAdapter::new(HashMap::from([(
            fixture.session.id,
            release_receiver,
        )])));
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            adapter.clone(),
            Arc::new(RecordingEmitter::default()),
        );
        let first = fixture.queue_job(fixture.session.id, 1).await;
        let second = fixture.queue_job(fixture.session.id, 2).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        adapter.wait_for_calls(1).await;
        tokio::time::sleep(Duration::from_millis(30)).await;

        assert_eq!(
            repositories::get_agent_job(&fixture.pool, first.id)
                .await
                .unwrap()
                .status,
            AgentJobStatus::Running
        );
        assert_eq!(
            repositories::get_agent_job(&fixture.pool, second.id)
                .await
                .unwrap()
                .status,
            AgentJobStatus::Queued,
            "the second FIFO job cannot start while the first owns the durable slot"
        );
        assert_eq!(adapter.calls.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn independent_sessions_run_in_parallel_without_a_global_cap() {
        let fixture = RuntimeFixture::new().await;
        let second_session = fixture.create_second_session().await;
        let (_first_release, first_receiver) = oneshot::channel();
        let (_second_release, second_receiver) = oneshot::channel();
        let adapter = Arc::new(BlockingAdapter::new(HashMap::from([
            (fixture.session.id, first_receiver),
            (second_session.id, second_receiver),
        ])));
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            adapter.clone(),
            Arc::new(RecordingEmitter::default()),
        );
        fixture.queue_job(fixture.session.id, 1).await;
        fixture.queue_job(second_session.id, 2).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        runtime.notify_session_has_queued_job(second_session.id);
        adapter.wait_for_calls(2).await;

        let calls = adapter.calls.lock().unwrap().clone();
        assert!(calls.contains(&fixture.session.id));
        assert!(calls.contains(&second_session.id));
        for session_id in [fixture.session.id, second_session.id] {
            assert_eq!(
                repositories::get_agent_session_by_id(&fixture.pool, session_id)
                    .await
                    .unwrap()
                    .status,
                AgentSessionStatus::Running
            );
        }
    }

    #[tokio::test]
    async fn runtime_rebuilds_only_workers_from_the_database_after_restart() {
        let fixture = RuntimeFixture::new().await;
        let (release, release_receiver) = oneshot::channel();
        let first_adapter = Arc::new(BlockingAdapter::new(HashMap::from([(
            fixture.session.id,
            release_receiver,
        )])));
        let first_runtime = RuntimeManager::new(
            fixture.pool.clone(),
            first_adapter.clone(),
            Arc::new(RecordingEmitter::default()),
        );
        let job = fixture.queue_job(fixture.session.id, 1).await;
        let later_job = fixture.queue_job(fixture.session.id, 2).await;
        first_runtime.notify_session_has_queued_job(fixture.session.id);
        first_adapter.wait_for_calls(1).await;
        drop(first_runtime);
        drop(release);

        let reopening_path = fixture.database_path.clone();
        fixture.pool.close().await;
        let reopened_pool = crate::database::open_test_database(&reopening_path)
            .await
            .expect("reopening should run durable interrupted-work recovery");
        let recovered_job = repositories::get_agent_job(&reopened_pool, job.id)
            .await
            .expect("the original durable job should remain readable");
        assert_eq!(recovered_job.status, AgentJobStatus::Interrupted);
        assert!(
            repositories::list_queued_agent_jobs(&reopened_pool, fixture.session.id)
                .await
                .unwrap()
                .iter()
                .map(|queued_job| queued_job.id)
                .eq([later_job.id]),
            "the durable queue survives independently of discarded runtime workers"
        );
        let restart_adapter = Arc::new(ScriptedAdapter::new(HashMap::new()));
        let restart_runtime = RuntimeManager::new(
            reopened_pool.clone(),
            restart_adapter.clone(),
            Arc::new(RecordingEmitter::default()),
        );
        restart_runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_worker_count(&restart_runtime, 0).await;
        assert!(
            restart_adapter.calls.lock().unwrap().is_empty(),
            "startup-interrupted work remains retry-only even when its session receives a wake"
        );
        reopened_pool.close().await;
    }

    #[tokio::test]
    async fn accepted_prompt_advances_cursor_before_final_message_and_persists_ordered_outcomes() {
        let fixture = RuntimeFixture::new().await;
        let (finish_sender, finish_receiver) = oneshot::channel();
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![
                    AgentEvent::SessionEstablished {
                        provider_session_id: "safe-provider-session".to_owned(),
                    },
                    AgentEvent::PromptAccepted,
                    AgentEvent::TextDelta {
                        text: "Final answer".to_owned(),
                    },
                    AgentEvent::ToolStarted {
                        tool_name: "command".to_owned(),
                        label: "Running command".to_owned(),
                    },
                    AgentEvent::ToolFinished {
                        tool_name: "command".to_owned(),
                        label: "Running command".to_owned(),
                        outcome: crate::domain::ToolOutcome::Completed,
                    },
                    AgentEvent::TurnCompleted,
                ],
                result: Ok(TurnResult {
                    provider_session_id: Some("safe-provider-session".to_owned()),
                    final_text: "Final answer".to_owned(),
                }),
                finish_receiver: Some(finish_receiver),
            }]),
        )])));
        let emitter = Arc::new(RecordingEmitter::default());
        let runtime = RuntimeManager::new(fixture.pool.clone(), adapter.clone(), emitter.clone());
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        adapter.wait_for_calls(1).await;
        wait_for_delivery_cursor(&fixture.pool, fixture.session.id, 1).await;
        wait_for_channel_event_count(&fixture.pool, fixture.channel.id, 3).await;

        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .unwrap()
                .status,
            AgentJobStatus::Running,
            "the prompt acknowledgement commits while the provider is still running"
        );
        let before_completion = repositories::list_channel_event_page(
            &fixture.pool,
            fixture.channel.id,
            &crate::domain::EventPageRequest {
                cursor: None,
                direction: crate::domain::EventPageDirection::After,
                limit: Some(10),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            before_completion
                .events
                .iter()
                .map(crate::domain::ChannelEvent::event_type)
                .collect::<Vec<_>>(),
            vec![
                crate::domain::ChannelEventType::Message,
                crate::domain::ChannelEventType::ToolStarted,
                crate::domain::ChannelEventType::ToolFinished,
            ],
            "live text is not durable before terminal completion"
        );
        assert_eq!(emitter.outputs.lock().unwrap().as_slice().len(), 1);

        drop(finish_sender);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Completed).await;

        let session = repositories::get_agent_session_by_id(&fixture.pool, fixture.session.id)
            .await
            .unwrap();
        assert_eq!(session.status, AgentSessionStatus::Idle);
        assert_eq!(session.last_delivered_seq, 1);
        assert_eq!(session.last_completed_turn_seq, Some(job.trigger_event_seq));
        assert_eq!(
            session.provider_session_id.as_deref(),
            Some("safe-provider-session")
        );
        let completed_events = repositories::list_channel_event_page(
            &fixture.pool,
            fixture.channel.id,
            &crate::domain::EventPageRequest {
                cursor: None,
                direction: crate::domain::EventPageDirection::After,
                limit: Some(10),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            completed_events
                .events
                .iter()
                .map(crate::domain::ChannelEvent::event_type)
                .collect::<Vec<_>>(),
            vec![
                crate::domain::ChannelEventType::Message,
                crate::domain::ChannelEventType::ToolStarted,
                crate::domain::ChannelEventType::ToolFinished,
                crate::domain::ChannelEventType::Message,
                crate::domain::ChannelEventType::TurnFinished,
            ]
        );
        assert!(matches!(
            &completed_events.events[3].payload,
            ChannelEventPayload::Message(MessageEventPayload { text, target_agent_user_ids })
                if text == "Final answer" && target_agent_user_ids.is_empty()
        ));
        assert_eq!(
            emitter
                .channel_events
                .lock()
                .unwrap()
                .iter()
                .map(|event| event.event.event_type())
                .collect::<Vec<_>>(),
            vec![
                crate::domain::ChannelEventType::ToolStarted,
                crate::domain::ChannelEventType::ToolFinished,
                crate::domain::ChannelEventType::Message,
                crate::domain::ChannelEventType::TurnFinished,
            ],
            "each durable runtime event is emitted only after its transaction commits"
        );
    }

    #[tokio::test]
    async fn unavailable_resumed_session_rebuilds_from_only_final_messages_and_saves_replacement_id(
    ) {
        let fixture = RuntimeFixture::new().await;
        let history = fixture.append_local_message("durable history").await;
        fixture
            .set_saved_provider_session_and_cursor("missing-provider-session", history.seq)
            .await;
        fixture.append_tool_started_event().await;
        fixture.append_turn_failed_event().await;
        let job = fixture.queue_job(fixture.session.id, u64::MAX).await;

        let replacement_provider_session_id = "replacement-provider-session";
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([
                ScriptedTurn {
                    events: vec![
                        AgentEvent::PromptAccepted,
                        AgentEvent::TextDelta {
                            text: "resume partial delta".to_owned(),
                        },
                        AgentEvent::TurnFailed {
                            failure_code: AgentFailureCode::SessionUnavailable,
                        },
                    ],
                    result: Err(AgentError::SessionUnavailable),
                    finish_receiver: None,
                },
                ScriptedTurn {
                    events: vec![
                        AgentEvent::PromptAccepted,
                        AgentEvent::SessionEstablished {
                            provider_session_id: replacement_provider_session_id.to_owned(),
                        },
                        AgentEvent::TextDelta {
                            text: "fresh final response".to_owned(),
                        },
                        AgentEvent::TurnCompleted,
                    ],
                    result: Ok(TurnResult {
                        provider_session_id: Some(replacement_provider_session_id.to_owned()),
                        final_text: "fresh final response".to_owned(),
                    }),
                    finish_receiver: None,
                },
            ]),
        )])));
        let emitter = Arc::new(RecordingEmitter::default());
        let runtime = RuntimeManager::new(fixture.pool.clone(), adapter.clone(), emitter.clone());

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Completed).await;

        let observed_calls = adapter.observed_calls.lock().unwrap().clone();
        assert_eq!(observed_calls.len(), 2);
        assert_eq!(
            observed_calls[0].provider_session_id.as_deref(),
            Some("missing-provider-session"),
            "a session with a saved provider ID selects the resume adapter path"
        );
        assert_eq!(
            observed_calls[1].provider_session_id, None,
            "the rebuilt attempt must use a fresh exec path rather than resume"
        );
        assert_eq!(
            observed_calls[0]
                .turn
                .messages
                .iter()
                .map(|message| message.text.as_str())
                .collect::<Vec<_>>(),
            vec!["message 1"],
            "the original resume receives only its normal incremental context"
        );
        assert_eq!(
            observed_calls[1]
                .turn
                .messages
                .iter()
                .map(|message| message.text.as_str())
                .collect::<Vec<_>>(),
            vec!["durable history", "message 1"],
            "the fresh provider receives the complete durable message transcript"
        );

        let session = repositories::get_agent_session_by_id(&fixture.pool, fixture.session.id)
            .await
            .unwrap();
        assert_eq!(session.status, AgentSessionStatus::Idle);
        assert_eq!(session.last_delivered_seq, job.trigger_event_seq);
        assert_eq!(
            session.provider_session_id.as_deref(),
            Some(replacement_provider_session_id),
            "only the successful fresh attempt replaces the unavailable provider ID"
        );

        let transcript = repositories::list_channel_event_page(
            &fixture.pool,
            fixture.channel.id,
            &crate::domain::EventPageRequest {
                cursor: None,
                direction: crate::domain::EventPageDirection::After,
                limit: Some(20),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            transcript
                .events
                .iter()
                .map(crate::domain::ChannelEvent::event_type)
                .collect::<Vec<_>>(),
            vec![
                crate::domain::ChannelEventType::Message,
                crate::domain::ChannelEventType::ToolStarted,
                crate::domain::ChannelEventType::TurnFailed,
                crate::domain::ChannelEventType::Message,
                crate::domain::ChannelEventType::SessionRebuilt,
                crate::domain::ChannelEventType::Message,
                crate::domain::ChannelEventType::TurnFinished,
            ],
            "the compact rebuild audit commits before the fresh turn's terminal records"
        );
        assert!(matches!(
            &transcript.events[4].payload,
            ChannelEventPayload::SessionRebuilt(payload)
                if payload.agent_session_id == fixture.session.id
                    && payload.agent_job_id == job.id
                    && payload.trigger_event_seq == job.trigger_event_seq
        ));
        assert_eq!(
            emitter
                .channel_events
                .lock()
                .unwrap()
                .iter()
                .map(|event| event.event.event_type())
                .collect::<Vec<_>>(),
            vec![
                crate::domain::ChannelEventType::SessionRebuilt,
                crate::domain::ChannelEventType::Message,
                crate::domain::ChannelEventType::TurnFinished,
            ],
            "the audit and replacement response are emitted only after their commits"
        );
        assert_eq!(
            emitter
                .outputs
                .lock()
                .unwrap()
                .iter()
                .map(|output| output.delta.as_str())
                .collect::<Vec<_>>(),
            vec!["resume partial delta", "fresh final response"],
            "both acknowledged attempts may stream transient output"
        );
        assert!(
            !format!("{:?}", transcript.events).contains("resume partial delta"),
            "a failed resume never turns its transient output into canonical history"
        );
    }

    #[tokio::test]
    async fn only_the_specific_session_unavailable_error_allows_a_rebuild() {
        let fixture = RuntimeFixture::new().await;
        fixture
            .set_saved_provider_session_and_cursor("saved-provider-session", 0)
            .await;
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![AgentEvent::PromptAccepted],
                result: Err(AgentError::ProcessFailed),
                finish_receiver: None,
            }]),
        )])));
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            adapter.clone(),
            Arc::new(RecordingEmitter::default()),
        );
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Failed).await;

        assert_eq!(adapter.calls.lock().unwrap().len(), 1);
        let session = repositories::get_agent_session_by_id(&fixture.pool, fixture.session.id)
            .await
            .unwrap();
        assert_eq!(
            session.provider_session_id.as_deref(),
            Some("saved-provider-session")
        );
        let transcript = repositories::list_channel_event_page(
            &fixture.pool,
            fixture.channel.id,
            &crate::domain::EventPageRequest {
                cursor: None,
                direction: crate::domain::EventPageDirection::After,
                limit: Some(10),
            },
        )
        .await
        .unwrap();
        assert!(
            transcript
                .events
                .iter()
                .all(|event| event.event_type() != crate::domain::ChannelEventType::SessionRebuilt),
            "ordinary process failures remain terminal and never trigger a fresh execution"
        );
    }

    #[tokio::test]
    async fn adapter_failure_keeps_unsent_cursor_and_discards_partial_text_from_transcript() {
        let fixture = RuntimeFixture::new().await;
        let private_partial_text = "private partial response that must not persist";
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![AgentEvent::TextDelta {
                    text: private_partial_text.to_owned(),
                }],
                result: Err(AgentError::ProcessFailed),
                finish_receiver: None,
            }]),
        )])));
        let emitter = Arc::new(RecordingEmitter::default());
        let runtime = RuntimeManager::new(fixture.pool.clone(), adapter.clone(), emitter.clone());
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Failed).await;

        let failed_job = repositories::get_agent_job(&fixture.pool, job.id)
            .await
            .unwrap();
        assert_eq!(
            failed_job.failure,
            Some(SanitizedFailure::new(AgentFailureCode::ProcessFailed))
        );
        let session = repositories::get_agent_session_by_id(&fixture.pool, fixture.session.id)
            .await
            .unwrap();
        assert_eq!(session.status, AgentSessionStatus::Failed);
        assert_eq!(session.last_delivered_seq, 0, "stdin was never accepted");
        let transcript = repositories::list_channel_event_page(
            &fixture.pool,
            fixture.channel.id,
            &crate::domain::EventPageRequest {
                cursor: None,
                direction: crate::domain::EventPageDirection::After,
                limit: Some(10),
            },
        )
        .await
        .unwrap();
        assert_eq!(transcript.events.len(), 2);
        assert!(matches!(
            &transcript.events[1].payload,
            ChannelEventPayload::TurnFailed(payload)
                if payload.failure == SanitizedFailure::new(AgentFailureCode::ProcessFailed)
        ));
        let durable_debug = format!("{:?}", transcript.events);
        assert!(!durable_debug.contains(private_partial_text));
        assert!(
            emitter.outputs.lock().unwrap().is_empty(),
            "partial output before a failed stdin acknowledgement is discarded"
        );
    }

    #[tokio::test]
    async fn failed_oldest_job_keeps_later_queue_work_undispatched_until_retry() {
        let fixture = RuntimeFixture::new().await;
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![AgentEvent::PromptAccepted],
                result: Err(AgentError::OutputInvalid),
                finish_receiver: None,
            }]),
        )])));
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            adapter.clone(),
            Arc::new(RecordingEmitter::default()),
        );
        let first = fixture.queue_job(fixture.session.id, 1).await;
        let second = fixture.queue_job(fixture.session.id, 2).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, first.id, AgentJobStatus::Failed).await;

        assert_eq!(
            adapter.calls.lock().unwrap().as_slice(),
            &[fixture.session.id]
        );
        assert_eq!(
            repositories::get_agent_job(&fixture.pool, second.id)
                .await
                .unwrap()
                .status,
            AgentJobStatus::Queued
        );
        assert_eq!(
            repositories::get_agent_session_by_id(&fixture.pool, fixture.session.id)
                .await
                .unwrap()
                .status,
            AgentSessionStatus::Failed
        );
        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_worker_count(&runtime, 0).await;
        assert_eq!(
            adapter.calls.lock().unwrap().len(),
            1,
            "a wake cannot bypass the failed oldest row while the session is failed"
        );
    }

    struct RuntimeFixture {
        _temporary_directory: TempDir,
        database_path: PathBuf,
        pool: SqlitePool,
        channel: Channel,
        session: AgentSession,
        next_sequence: AtomicUsize,
    }

    async fn wait_for_worker_count(runtime: &RuntimeManager, expected: usize) {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if runtime.worker_count() == expected {
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("worker count should reach the expected value");
    }

    async fn wait_for_job_status(pool: &SqlitePool, job_id: AgentJobId, status: AgentJobStatus) {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if repositories::get_agent_job(pool, job_id)
                    .await
                    .is_ok_and(|job| job.status == status)
                {
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("job should reach the expected durable status");
    }

    async fn wait_for_delivery_cursor(pool: &SqlitePool, session_id: AgentSessionId, cursor: u64) {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if repositories::get_agent_session_by_id(pool, session_id)
                    .await
                    .is_ok_and(|session| session.last_delivered_seq == cursor)
                {
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("accepted prompt should advance its delivery cursor");
    }

    async fn wait_for_channel_event_count(pool: &SqlitePool, channel_id: ChannelId, count: usize) {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let page = repositories::list_channel_event_page(
                    pool,
                    channel_id,
                    &crate::domain::EventPageRequest {
                        cursor: None,
                        direction: crate::domain::EventPageDirection::After,
                        limit: Some(100),
                    },
                )
                .await;
                if page.is_ok_and(|page| page.events.len() >= count) {
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("runtime should persist the expected canonical events");
    }

    fn reserve_worker_for_test(
        runtime: &RuntimeManager,
        agent_session_id: AgentSessionId,
    ) -> WorkerIdentity {
        let mut state = runtime.inner.state.lock().unwrap();
        let worker = WorkerIdentity {
            agent_session_id,
            generation: next_generation(&mut state.next_worker_generation),
        };
        state.workers.insert(
            agent_session_id,
            WorkerEntry {
                owner: worker,
                wake_generation: 0,
                task: None,
            },
        );
        worker
    }

    impl RuntimeFixture {
        async fn new() -> Self {
            let temporary_directory = tempfile::tempdir().unwrap();
            let database_path = temporary_directory.path().join("runtime.sqlite3");
            let pool = crate::database::open_test_database(&database_path)
                .await
                .unwrap();
            let channel = Channel {
                id: ChannelId::new(),
                name: "Runtime test".to_owned(),
                working_directory: temporary_directory.path().to_string_lossy().into_owned(),
                created_at: Timestamp::now().unwrap(),
                updated_at: Timestamp::now().unwrap(),
            };
            repositories::insert_channel(
                &pool,
                &NewChannel {
                    id: channel.id,
                    name: channel.name.clone(),
                    working_directory: CanonicalWorkingDirectory::from_canonicalized_path(
                        temporary_directory.path(),
                    )
                    .unwrap(),
                    created_at: channel.created_at.clone(),
                    updated_at: channel.updated_at.clone(),
                },
            )
            .await
            .unwrap();
            let agent = AgentUser {
                id: AgentUserId::new(),
                display_name: "Runtime agent".to_owned(),
                provider: Provider::Codex,
                model: "gpt-5-codex".to_owned(),
                instructions: "Run tests.".to_owned(),
                created_at: Timestamp::now().unwrap(),
            };
            repositories::insert_agent_user(&pool, &agent)
                .await
                .unwrap();
            let session = repositories::invite_agent_to_channel(
                &pool,
                &NewAgentInvitation {
                    channel_id: channel.id,
                    agent_user_id: agent.id,
                    agent_session_id: AgentSessionId::new(),
                    joined_at: Timestamp::now().unwrap(),
                },
            )
            .await
            .unwrap()
            .session;

            Self {
                _temporary_directory: temporary_directory,
                database_path,
                pool,
                channel,
                session,
                next_sequence: AtomicUsize::new(1),
            }
        }

        async fn create_second_session(&self) -> AgentSession {
            let agent = AgentUser {
                id: AgentUserId::new(),
                display_name: "Parallel agent".to_owned(),
                provider: Provider::Codex,
                model: "gpt-5-codex".to_owned(),
                instructions: "Run tests.".to_owned(),
                created_at: Timestamp::now().unwrap(),
            };
            repositories::insert_agent_user(&self.pool, &agent)
                .await
                .unwrap();
            repositories::invite_agent_to_channel(
                &self.pool,
                &NewAgentInvitation {
                    channel_id: self.channel.id,
                    agent_user_id: agent.id,
                    agent_session_id: AgentSessionId::new(),
                    joined_at: Timestamp::now().unwrap(),
                },
            )
            .await
            .unwrap()
            .session
        }

        async fn append_local_message(&self, text: &str) -> crate::domain::ChannelEvent {
            repositories::append_channel_event_atomically(
                &self.pool,
                &NewChannelEvent {
                    id: ChannelEventId::new(),
                    channel_id: self.channel.id,
                    author_type: EventAuthorType::LocalUser,
                    author_agent_user_id: None,
                    payload: ChannelEventPayload::Message(MessageEventPayload {
                        text: text.to_owned(),
                        target_agent_user_ids: Vec::new(),
                    }),
                    created_at: Timestamp::now().unwrap(),
                },
            )
            .await
            .unwrap()
        }

        async fn append_tool_started_event(&self) {
            repositories::append_channel_event_atomically(
                &self.pool,
                &NewChannelEvent {
                    id: ChannelEventId::new(),
                    channel_id: self.channel.id,
                    author_type: EventAuthorType::System,
                    author_agent_user_id: None,
                    payload: ChannelEventPayload::ToolStarted(ToolStartedEventPayload {
                        agent_session_id: self.session.id,
                        agent_job_id: AgentJobId::new(),
                        tool_name: "command".to_owned(),
                        label: "Running command".to_owned(),
                    }),
                    created_at: Timestamp::now().unwrap(),
                },
            )
            .await
            .unwrap();
        }

        async fn append_turn_failed_event(&self) {
            repositories::append_channel_event_atomically(
                &self.pool,
                &NewChannelEvent {
                    id: ChannelEventId::new(),
                    channel_id: self.channel.id,
                    author_type: EventAuthorType::System,
                    author_agent_user_id: None,
                    payload: ChannelEventPayload::TurnFailed(TurnFailedEventPayload {
                        agent_session_id: self.session.id,
                        agent_job_id: AgentJobId::new(),
                        trigger_event_seq: 1,
                        failure: SanitizedFailure::new(AgentFailureCode::ProcessFailed),
                    }),
                    created_at: Timestamp::now().unwrap(),
                },
            )
            .await
            .unwrap();
        }

        async fn set_saved_provider_session_and_cursor(
            &self,
            provider_session_id: &str,
            last_delivered_seq: u64,
        ) {
            let session = repositories::get_agent_session_by_id(&self.pool, self.session.id)
                .await
                .unwrap();
            let updated_at = Timestamp::now().unwrap();
            let mut transaction = self.pool.begin().await.unwrap();
            assert!(repositories::transition_agent_session(
                &mut transaction,
                session.id,
                &AgentSessionTransition {
                    expected_status: session.status,
                    next_status: session.status,
                    provider_session_id: Some(provider_session_id.to_owned()),
                    last_completed_turn_seq: session.last_completed_turn_seq,
                    updated_at: updated_at.clone(),
                },
            )
            .await
            .unwrap());
            if last_delivered_seq != 0 {
                assert!(repositories::advance_agent_session_delivery_cursor(
                    &mut transaction,
                    session.id,
                    session.last_delivered_seq,
                    last_delivered_seq,
                    &updated_at,
                )
                .await
                .unwrap());
            }
            transaction.commit().await.unwrap();
        }

        async fn queue_job(
            &self,
            session_id: AgentSessionId,
            trigger_sequence: u64,
        ) -> crate::domain::AgentJob {
            let mut transaction = self.pool.begin().await.unwrap();
            let sequence = self.next_sequence.fetch_add(1, Ordering::SeqCst) as u64;
            let event = repositories::append_channel_event(
                &mut transaction,
                &NewChannelEvent {
                    id: ChannelEventId::new(),
                    channel_id: self.channel.id,
                    author_type: EventAuthorType::LocalUser,
                    author_agent_user_id: None,
                    payload: ChannelEventPayload::Message(MessageEventPayload {
                        text: format!("message {sequence}"),
                        target_agent_user_ids: Vec::new(),
                    }),
                    created_at: Timestamp::now().unwrap(),
                },
            )
            .await
            .unwrap();
            let job = repositories::insert_queued_agent_job(
                &mut transaction,
                &NewQueuedAgentJob {
                    id: AgentJobId::new(),
                    agent_session_id: session_id,
                    trigger_event_seq: trigger_sequence.min(event.seq),
                    created_at: Timestamp::now().unwrap(),
                },
            )
            .await
            .unwrap();
            transaction.commit().await.unwrap();
            job
        }
    }
}
