//! In-memory per-session workers for durable agent-turn jobs.
//!
//! SQLite remains the only queue and execution-lock authority. This module
//! owns only worker-task handles, active child-process handles, and coalesced
//! wake generations. A discarded [`RuntimeManager`] therefore has no job state
//! to recover: application startup reconstructs the truth from durable job
//! rows.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use sqlx::SqlitePool;
use tokio::{sync::Notify, task::JoinHandle};

use crate::{
    codex_adapter::{
        validate_agent_event, ActiveAgentProcess, ActiveProcessRegistration, AgentError,
        AgentEvent, AgentEventSink, CodingAgentAdapter, TurnOutcome, TurnProcessSupervisor,
    },
    domain::{
        AgentFailureCode, AgentSessionId, AppError, AppResult, ChannelId, SanitizedFailure,
        Timestamp, MAX_MESSAGE_TEXT_LENGTH,
    },
    events::{
        AgentJobUpdatedEvent, AgentOutputEvent, AgentSessionUpdatedEvent, ChannelEventCreatedEvent,
        FrontendEventEmitter,
    },
    repositories::{self, AgentToolLifecycle, ClaimedAgentJob},
    turn_context,
};

/// An adapter that has emitted a terminal record has already finished all
/// provider work. It must return its matching adapter completion promptly;
/// keeping a worker or supervised child alive past this bound is a protocol
/// failure.
///
/// The built-in Codex adapter emits `TurnCompleted` only after its child and
/// both output readers have completed, so normal process shutdown does not
/// consume this allowance.
const TERMINAL_COMPLETION_TIMEOUT: Duration = Duration::from_secs(1);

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
    clock: Arc<dyn RuntimeClock>,
}

/// Supplies the wall-clock timestamps written to durable runtime records.
///
/// Tokio owns waiting, but queue eligibility is persisted in UTC. Keeping this
/// small boundary separate lets runtime tests advance that durable clock and
/// wake a worker without relying on wall-clock sleeps.
trait RuntimeClock: Send + Sync {
    /// Returns the current timestamp used for one durable runtime operation.
    fn now(&self) -> AppResult<Timestamp>;
}

/// The production clock delegates to the validated system UTC timestamp.
struct SystemRuntimeClock;

impl RuntimeClock for SystemRuntimeClock {
    fn now(&self) -> AppResult<Timestamp> {
        Timestamp::now()
    }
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
    wake_notifier: Arc<Notify>,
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
        Self::with_clock(
            pool,
            adapter,
            frontend_event_emitter,
            Arc::new(SystemRuntimeClock),
        )
    }

    /// Creates a runtime with an explicit UTC clock.
    fn with_clock(
        pool: SqlitePool,
        adapter: Arc<dyn CodingAgentAdapter>,
        frontend_event_emitter: Arc<dyn FrontendEventEmitter>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            inner: Arc::new(RuntimeInner {
                dependencies: WorkerDependencies {
                    pool,
                    adapter,
                    frontend_event_emitter,
                    clock,
                },
                state: Mutex::new(RuntimeState::default()),
            }),
        }
    }

    /// Creates a runtime whose durable clock is controlled by a test.
    #[cfg(test)]
    fn new_with_clock(
        pool: SqlitePool,
        adapter: Arc<dyn CodingAgentAdapter>,
        frontend_event_emitter: Arc<dyn FrontendEventEmitter>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self::with_clock(pool, adapter, frontend_event_emitter, clock)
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

    /// Cancels and reaps every worker currently owned by one workspace channel.
    ///
    /// The workspace check occurs before runtime ownership is touched, so a
    /// rejected direct-message deletion cannot interrupt its private turn.
    /// A subsequent deletion transaction removes the now-unowned job records.
    pub async fn cancel_workspace_channel(&self, channel_id: ChannelId) -> AppResult<()> {
        let session_ids = repositories::list_workspace_channel_agent_session_ids(
            &self.inner.dependencies.pool,
            channel_id,
        )
        .await?;
        self.cancel_agent_sessions(&session_ids).await;
        Ok(())
    }

    /// Cancels and reaps workers for the supplied durable agent sessions.
    ///
    /// Callers must establish the durable mutation boundary first. Agent
    /// deletion passes already-interrupted sessions; workspace deletion passes
    /// confirmed channel sessions and deletes their rows immediately after
    /// cancellation. Both paths make a stale worker unable to claim or
    /// complete later work.
    pub async fn cancel_agent_sessions(&self, session_ids: &[AgentSessionId]) {
        let session_ids = session_ids.iter().copied().collect::<HashSet<_>>();
        if session_ids.is_empty() {
            return;
        }
        let (tasks, processes) = detach_runtime_ownership_for_sessions(&self.inner, &session_ids);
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
        let (worker_to_start, wake_notifier) = {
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
                    (None, Some(entry.wake_notifier.clone()))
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
                            wake_notifier: Arc::new(Notify::new()),
                            task: None,
                        },
                    );
                    (Some(worker), None)
                }
            }
        };

        // `notify_one` retains a permit when the worker has not yet entered
        // its wait. The generation check remains authoritative and coalesces
        // duplicate activity into one durable SQLite reread.
        if let Some(wake_notifier) = wake_notifier {
            wake_notifier.notify_one();
        }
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
        let claim = match claim_next_job(&dependencies, worker.agent_session_id).await {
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
            if wait_for_deadline_or_wake(
                &dependencies,
                &inner,
                worker,
                &mut observed_wake_generation,
            )
            .await
            {
                return;
            }
            continue;
        };

        if !worker_is_current(&inner, worker) {
            return;
        }
        publish_lifecycle_update(&dependencies, &claim);
        let Some(claim) = mark_claim_running(&dependencies, claim).await else {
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

/// Waits until the next durable batch deadline or observes a newer coalesced
/// wake. SQLite is always reread after either path because the eligible claim
/// remains the final guard.
async fn wait_for_deadline_or_wake(
    dependencies: &WorkerDependencies,
    inner: &Weak<RuntimeInner>,
    worker: WorkerIdentity,
    observed_wake_generation: &mut u64,
) -> bool {
    let deadline = match repositories::earliest_queued_delivery_deadline(
        &dependencies.pool,
        worker.agent_session_id,
    )
    .await
    {
        Ok(deadline) => deadline,
        Err(_) => return true,
    };
    let Some(deadline) = deadline else {
        return exit_or_recheck_after_idle(inner, worker, observed_wake_generation);
    };
    let now = match dependencies.clock.now() {
        Ok(now) => now,
        Err(_) => return true,
    };
    let remaining = deadline
        .as_datetime()
        .signed_duration_since(*now.as_datetime())
        .to_std()
        .unwrap_or(Duration::ZERO);
    let wake_notifier = {
        let Some(runtime) = inner.upgrade() else {
            return true;
        };
        let state = runtime
            .state
            .lock()
            .expect("runtime state lock must not be poisoned");
        let Some(entry) = state.workers.get(&worker.agent_session_id) else {
            return true;
        };
        if !state.accepting_wakes || entry.owner != worker {
            return true;
        }
        if entry.wake_generation != *observed_wake_generation {
            *observed_wake_generation = entry.wake_generation;
            return false;
        }
        entry.wake_notifier.clone()
    };

    // A notification is cheaper than periodic polling and retains a permit
    // when it arrives just before this select begins. Either branch returns to
    // the worker loop, which reruns the durable claim and then rereads SQLite
    // if the delivery is still ineligible.
    tokio::select! {
        _ = wake_notifier.notified() => false,
        _ = tokio::time::sleep(remaining) => false,
    }
}

async fn claim_next_job(
    dependencies: &WorkerDependencies,
    agent_session_id: AgentSessionId,
) -> AppResult<Option<ClaimedAgentJob>> {
    repositories::claim_oldest_queued_agent_job(
        &dependencies.pool,
        agent_session_id,
        dependencies.clock.now()?,
    )
    .await
}

async fn mark_claim_running(
    dependencies: &WorkerDependencies,
    claim: ClaimedAgentJob,
) -> Option<ClaimedAgentJob> {
    match repositories::mark_claimed_agent_job_running(
        &dependencies.pool,
        claim,
        dependencies.clock.now().ok()?,
    )
    .await
    {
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

/// The strict event ordering owned by one runtime adapter attempt.
///
/// Provider records are untrusted until the adapter has confirmed it wrote and
/// closed the prompt. Once acknowledged, exactly one terminal marker must end
/// the stream. Keeping this state separate from persistence makes malformed
/// event streams fail before their result can become a canonical message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AdapterProtocolState {
    AwaitingPromptAccepted,
    Streaming,
    Terminated(AdapterTerminal),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AdapterTerminal {
    Completed,
    Failed(AgentFailureCode),
}

impl AdapterProtocolState {
    fn observe(&mut self, event: &AgentEvent) -> Result<(), AgentError> {
        match (*self, event) {
            (Self::AwaitingPromptAccepted, AgentEvent::PromptAccepted) => {
                *self = Self::Streaming;
                Ok(())
            }
            (Self::AwaitingPromptAccepted, _) => Err(AgentError::OutputInvalid),
            (Self::Streaming, AgentEvent::PromptAccepted) => Err(AgentError::OutputInvalid),
            (Self::Streaming, AgentEvent::TurnCompleted) => {
                *self = Self::Terminated(AdapterTerminal::Completed);
                Ok(())
            }
            (Self::Streaming, AgentEvent::TurnFailed { failure_code }) => {
                *self = Self::Terminated(AdapterTerminal::Failed(*failure_code));
                Ok(())
            }
            (Self::Streaming, _) => Ok(()),
            (Self::Terminated(_), _) => Err(AgentError::OutputInvalid),
        }
    }

    const fn prompt_accepted(self) -> bool {
        !matches!(self, Self::AwaitingPromptAccepted)
    }

    const fn terminal(self) -> Option<AdapterTerminal> {
        match self {
            Self::Terminated(terminal) => Some(terminal),
            Self::AwaitingPromptAccepted | Self::Streaming => None,
        }
    }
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
                    dependencies.clock.now()?,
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
    // A coalesced job can become redundant if a prior successful delivery
    // advanced this session past its high-water before this worker claimed it.
    // Complete it without invoking Codex: stale delivery must never create a
    // provider turn or a visible message.
    if claim.job.delivery_through_seq <= claim.session.last_processed_activity_seq {
        return match repositories::complete_running_agent_turn_silently(
            &dependencies.pool,
            claim,
            None,
            dependencies.clock.now()?,
        )
        .await
        {
            Ok(completed) => {
                publish_silent_completion(dependencies, completed);
                Ok(AdapterAttemptDisposition::Completed)
            }
            Err(_) => Ok(AdapterAttemptDisposition::Failed(
                AgentFailureCode::Internal,
            )),
        };
    }
    let delivery = match turn_context::load_prepared_delivery(
        &dependencies.pool,
        claim.session.id,
        claim.job.id,
    )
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
                prepared_turn_load_failure_code(error),
            ));
        }
    };
    let requires_visible_reply = delivery.requires_visible_reply;
    let (sink, mut events) = AgentEventSink::channel();
    let sink_monitor = sink.monitor();
    let process_supervisor: Arc<dyn TurnProcessSupervisor> =
        Arc::new(RuntimeTurnProcessSupervisor {
            inner: inner.clone(),
            worker,
        });
    let expected_last_delivered_seq = claim.session.last_delivered_message_seq;
    // Every message quoted to the provider is eligible for acknowledgement.
    // Joined-session history is non-actionable but still reaches the provider,
    // so it must advance the durable message cursor alongside current activity.
    // Ignore messages at or below the established cursor: they need no second
    // write and the guarded repository helper accepts only a later message.
    let highest_delivered_message_seq = delivery
        .historical_messages
        .iter()
        .map(|message| message.sequence)
        .chain(
            delivery
                .delivered_activity
                .iter()
                .filter_map(|activity| match activity {
                    crate::domain::PreparedDeliveryActivity::Message(message) => {
                        Some(message.sequence)
                    }
                    crate::domain::PreparedDeliveryActivity::MemberJoined { .. }
                    | crate::domain::PreparedDeliveryActivity::MemberLeft { .. } => None,
                }),
        )
        .filter(|sequence| *sequence > expected_last_delivered_seq)
        .max();
    // The receiver stays open until every adapter sender drops. This lets the
    // runtime commit ordered tool events that were already emitted when the
    // provider future resolves, while the prompt acknowledgement advances the
    // cursor during process execution rather than after terminal completion.
    // The scope intentionally drops the adapter future immediately when the
    // bounded sink rejects an event, closes before its result, or keeps a
    // terminal event open without returning. Each path first reaps a live
    // supervised child.
    let (result, runtime_failure, protocol_state, reported_provider_session_id) = {
        let run_turn =
            dependencies
                .adapter
                .run_turn(&claim.session, delivery, sink, process_supervisor);
        tokio::pin!(run_turn);
        let sink_failure = sink_monitor.wait_for_failure();
        tokio::pin!(sink_failure);

        let mut result = None;
        let mut runtime_failure = None;
        let mut reported_provider_session_id = None;
        let mut protocol_state = AdapterProtocolState::AwaitingPromptAccepted;
        // The sleep is reset only after a terminal event. A distant initial
        // deadline keeps the select branch inert while normal streaming is in
        // progress without allocating a new timer for every event.
        let mut terminal_completion_timeout =
            Box::pin(tokio::time::sleep(Duration::from_secs(24 * 60 * 60)));
        loop {
            tokio::select! {
                biased;
                event = events.recv() => {
                    let Some(event) = event else {
                        // A normal adapter may drop its last sender in the
                        // same scheduler turn that it resolves. Give that
                        // already-ready result precedence; otherwise a closed
                        // event stream before completion is a finite protocol
                        // violation rather than an unbounded wait.
                        if result.is_none() {
                            tokio::select! {
                                biased;
                                adapter_result = &mut run_turn => {
                                    result = Some(adapter_result);
                                }
                                _ = tokio::task::yield_now() => {
                                    terminate_active_worker_process(inner, worker).await;
                                    runtime_failure = Some(AgentFailureCode::OutputInvalid);
                                    result = Some(Err(AgentError::OutputInvalid));
                                }
                            }
                        }
                        break;
                    };
                    if let Err(error) = validate_agent_event(&event) {
                        terminate_active_worker_process(inner, worker).await;
                        runtime_failure.get_or_insert(error.failure_code());
                        result = Some(Err(error));
                        break;
                    }
                    if protocol_state.observe(&event).is_err() {
                        terminate_active_worker_process(inner, worker).await;
                        runtime_failure = Some(AgentFailureCode::OutputInvalid);
                        result = Some(Err(AgentError::OutputInvalid));
                        break;
                    }

                    match event {
                        AgentEvent::PromptAccepted => {
                            match repositories::accept_running_agent_turn_input(
                                &dependencies.pool,
                                &claim,
                                expected_last_delivered_seq,
                                highest_delivered_message_seq,
                                claim.job.delivery_through_seq,
                                dependencies.clock.now()?,
                            ).await {
                                Ok(accepted) => {
                                    if let Some(accepted) = accepted {
                                        let _ = dependencies.frontend_event_emitter.emit_agent_session_updated(
                                            AgentSessionUpdatedEvent { session: accepted.session },
                                        );
                                    }
                                }
                                Err(error) => {
                                    tracing::warn!(
                                        agent_session_id = %claim.session.id,
                                        error_code = ?error.code,
                                        "Unable to acknowledge accepted agent prompt"
                                    );
                                    terminate_active_worker_process(inner, worker).await;
                                    runtime_failure = Some(AgentFailureCode::Internal);
                                    result = Some(Err(AgentError::EventSinkClosed));
                                    break;
                                }
                            }
                        }
                        AgentEvent::SessionEstablished { provider_session_id } => {
                            if reported_provider_session_id
                                .as_ref()
                                .is_some_and(|existing| existing != &provider_session_id)
                            {
                                terminate_active_worker_process(inner, worker).await;
                                runtime_failure = Some(AgentFailureCode::OutputInvalid);
                                result = Some(Err(AgentError::OutputInvalid));
                                break;
                            } else {
                                reported_provider_session_id = Some(provider_session_id);
                            }
                        }
                        AgentEvent::TextDelta { text } => {
                            emit_transient_text_delta(dependencies, &claim, text);
                        }
                        AgentEvent::ToolStarted { tool_name, label } => {
                            let lifecycle = AgentToolLifecycle::Started { tool_name, label };
                            if persist_tool_lifecycle(dependencies, &claim, lifecycle).await.is_err() {
                                terminate_active_worker_process(inner, worker).await;
                                runtime_failure = Some(AgentFailureCode::Internal);
                                result = Some(Err(AgentError::EventSinkClosed));
                                break;
                            }
                        }
                        AgentEvent::ToolFinished { tool_name, label, outcome } => {
                            let lifecycle = AgentToolLifecycle::Finished { tool_name, label, outcome };
                            if persist_tool_lifecycle(dependencies, &claim, lifecycle).await.is_err() {
                                terminate_active_worker_process(inner, worker).await;
                                runtime_failure = Some(AgentFailureCode::Internal);
                                result = Some(Err(AgentError::EventSinkClosed));
                                break;
                            }
                        }
                        AgentEvent::TurnCompleted | AgentEvent::TurnFailed { .. } => {
                            terminal_completion_timeout.as_mut().reset(
                                tokio::time::Instant::now() + TERMINAL_COMPLETION_TIMEOUT,
                            );
                        }
                    }
                }
                adapter_result = &mut run_turn, if result.is_none() => {
                    result = Some(adapter_result);
                    // Preserve every normalized event already queued by the
                    // adapter's final poll, then force the receiver closed so
                    // an accidental retained sender cannot make result
                    // validation wait forever.
                    events.close();
                }
                sink_error = &mut sink_failure, if result.is_none() => {
                    terminate_active_worker_process(inner, worker).await;
                    runtime_failure.get_or_insert(sink_error.failure_code());
                    result = Some(Err(sink_error));
                    break;
                }
                _ = &mut terminal_completion_timeout,
                    if result.is_none() && protocol_state.terminal().is_some() => {
                    terminate_active_worker_process(inner, worker).await;
                    runtime_failure = Some(AgentFailureCode::OutputInvalid);
                    result = Some(Err(AgentError::OutputInvalid));
                    break;
                }
            }
        }
        (
            result,
            runtime_failure,
            protocol_state,
            reported_provider_session_id,
        )
    };

    let sink_boundary_failure = sink_monitor.failure_code().map(AgentError::failure_code);
    if let Some(failure_code) = runtime_failure.or(sink_boundary_failure) {
        return Ok(AdapterAttemptDisposition::Failed(failure_code));
    }

    let Some(result) = result else {
        terminate_active_worker_process(inner, worker).await;
        return Ok(AdapterAttemptDisposition::Failed(
            AgentFailureCode::OutputInvalid,
        ));
    };

    let turn_result = match result {
        Ok(turn_result) => {
            if protocol_state.terminal() != Some(AdapterTerminal::Completed) {
                terminate_active_worker_process(inner, worker).await;
                return Ok(AdapterAttemptDisposition::Failed(
                    AgentFailureCode::OutputInvalid,
                ));
            }
            turn_result
        }
        Err(error) => {
            // An adapter can fail before it writes the prompt (for example,
            // while spawning the provider). That path has no provider event
            // stream and therefore no terminal record to validate. Once a
            // prompt acknowledgement exists, however, an error is coherent
            // only when one matching `TurnFailed` terminates the stream.
            if protocol_state.prompt_accepted()
                && protocol_state.terminal() != Some(AdapterTerminal::Failed(error.failure_code()))
            {
                terminate_active_worker_process(inner, worker).await;
                return Ok(AdapterAttemptDisposition::Failed(
                    AgentFailureCode::OutputInvalid,
                ));
            }

            if error == AgentError::SessionUnavailable
                && claim.session.provider_session_id.is_some()
            {
                return Ok(AdapterAttemptDisposition::SessionUnavailable);
            }
            return Ok(AdapterAttemptDisposition::Failed(error.failure_code()));
        }
    };

    // A provider session ID becomes durable only when two independent
    // adapter outputs corroborate it exactly. This rejects an ID appearing in
    // only the event stream, only the result, or with a different value.
    if turn_result.provider_session_id.as_ref() != reported_provider_session_id.as_ref() {
        terminate_active_worker_process(inner, worker).await;
        return Ok(AdapterAttemptDisposition::Failed(
            AgentFailureCode::OutputInvalid,
        ));
    }
    if matches!(&turn_result.outcome, TurnOutcome::NoReply) {
        if requires_visible_reply {
            return Ok(AdapterAttemptDisposition::Failed(
                AgentFailureCode::OutputInvalid,
            ));
        }
        return match repositories::complete_running_agent_turn_silently(
            &dependencies.pool,
            &claim,
            turn_result.provider_session_id,
            dependencies.clock.now()?,
        )
        .await
        {
            Ok(completed) => {
                publish_silent_completion(dependencies, completed);
                Ok(AdapterAttemptDisposition::Completed)
            }
            Err(_) => Ok(AdapterAttemptDisposition::Failed(
                AgentFailureCode::Internal,
            )),
        };
    }
    let final_text = match turn_result.outcome {
        TurnOutcome::VisibleText(text) => text,
        TurnOutcome::NoReply => unreachable!("the no-reply outcome already returned"),
    };
    if final_text.trim().is_empty() {
        terminate_active_worker_process(inner, worker).await;
        return Ok(AdapterAttemptDisposition::Failed(
            AgentFailureCode::OutputInvalid,
        ));
    }
    let provider_session_id = turn_result.provider_session_id;
    match repositories::complete_running_agent_turn(
        &dependencies.pool,
        &claim,
        final_text,
        provider_session_id.clone(),
        dependencies.clock.now()?,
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
            for delivery in completed.downstream_deliveries {
                let _ = dependencies.frontend_event_emitter.emit_agent_job_updated(
                    AgentJobUpdatedEvent {
                        channel_id: delivery.session.channel_id,
                        job: delivery.job,
                    },
                );
                let _ = dependencies
                    .frontend_event_emitter
                    .emit_agent_session_updated(AgentSessionUpdatedEvent {
                        session: delivery.session.clone(),
                    });
                notify_queued_delivery(inner, delivery.session.id);
            }
            Ok(AdapterAttemptDisposition::Completed)
        }
        Err(error) => {
            // The repository's conditional increment is the race-safe output
            // ceiling. Losing only that race is a valid no-message turn, not
            // a provider failure that should become retryable.
            if matches!(
                repositories::get_channel_delivery_state(
                    &dependencies.pool,
                    claim.session.channel_id
                )
                .await,
                Ok((_, 10))
            ) {
                return match repositories::complete_running_agent_turn_silently(
                    &dependencies.pool,
                    claim,
                    provider_session_id,
                    dependencies.clock.now()?,
                )
                .await
                {
                    Ok(completed) => {
                        publish_silent_completion(dependencies, completed);
                        Ok(AdapterAttemptDisposition::Completed)
                    }
                    Err(_) => Ok(AdapterAttemptDisposition::Failed(
                        AgentFailureCode::Internal,
                    )),
                };
            }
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

/// Publishes an already-committed silent terminal boundary.
fn publish_silent_completion(
    dependencies: &WorkerDependencies,
    completed: repositories::CompletedSilentAgentTurn,
) {
    let _ = dependencies
        .frontend_event_emitter
        .emit_channel_event_created(ChannelEventCreatedEvent {
            event: completed.turn_finished,
        });
    let _ = dependencies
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
}

/// Wakes a recipient only after its delivery job and queued session state have
/// committed. The manager remains process-local; the database remains the
/// sole source of queue ownership.
fn notify_queued_delivery(inner: &Weak<RuntimeInner>, agent_session_id: AgentSessionId) {
    if let Some(runtime) = inner.upgrade() {
        RuntimeManager { inner: runtime }.notify_session_has_queued_job(agent_session_id);
    }
}

fn prepared_turn_load_failure_code(error: AppError) -> AgentFailureCode {
    if error == AppError::prepared_turn_context_limit() {
        AgentFailureCode::InputLimitExceeded
    } else {
        AgentFailureCode::Internal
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
    if delta.len() > MAX_MESSAGE_TEXT_LENGTH {
        tracing::warn!(
            agent_session_id = %claim.session.id,
            "Discarding an oversized transient agent-output delta"
        );
        return;
    }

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
        dependencies.clock.now()?,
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
        dependencies.clock.now()?,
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

/// Reaps only the process registered by this generation without removing its
/// worker slot. An event-boundary failure still needs that worker to record its
/// finite durable terminal outcome, but it must not leave a nonconforming
/// adapter's child running while that outcome is written.
async fn terminate_active_worker_process(inner: &Weak<RuntimeInner>, worker: WorkerIdentity) {
    let process = inner.upgrade().and_then(|inner| {
        let mut state = inner
            .state
            .lock()
            .expect("runtime state lock must not be poisoned");
        if state
            .active_processes
            .get(&worker.agent_session_id)
            .is_some_and(|entry| entry.worker == worker)
        {
            state
                .active_processes
                .remove(&worker.agent_session_id)
                .map(|entry| entry.process)
        } else {
            None
        }
    });
    if let Some(process) = process {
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

/// Detaches only workers and child processes belonging to the supplied sessions.
fn detach_runtime_ownership_for_sessions(
    inner: &RuntimeInner,
    session_ids: &HashSet<AgentSessionId>,
) -> (Vec<JoinHandle<()>>, Vec<Arc<dyn ActiveAgentProcess>>) {
    let mut state = inner
        .state
        .lock()
        .expect("runtime state lock must not be poisoned");
    let workers = std::mem::take(&mut state.workers);
    let mut tasks = Vec::new();
    for (session_id, mut entry) in workers {
        if session_ids.contains(&session_id) {
            if let Some(task) = entry.task.take() {
                tasks.push(task);
            }
        } else {
            state.workers.insert(session_id, entry);
        }
    }
    let processes = std::mem::take(&mut state.active_processes);
    let mut detached_processes = Vec::new();
    for (session_id, entry) in processes {
        if session_ids.contains(&session_id) {
            detached_processes.push(entry.process);
        } else {
            state.active_processes.insert(session_id, entry);
        }
    }
    (tasks, detached_processes)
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
        codex_adapter::{AgentError, TurnOutcome, TurnResult},
        domain::{
            AgentFailureCode, AgentJobId, AgentJobStatus, AgentSession, AgentSessionId,
            AgentSessionStatus, AgentUser, AgentUserId, Channel, ChannelEventId,
            ChannelEventPayload, ChannelId, DeliveryReason, EventAuthorType, MessageEventPayload,
            Provider, SanitizedFailure, ToolStartedEventPayload, TurnFailedEventPayload,
        },
        events::{ChannelEventCreatedEvent, FrontendEventEmission, FrontendEventEmitter},
        repositories::{
            self, AgentSessionTransition, CanonicalWorkingDirectory, NewAgentInvitation,
            NewChannel, NewChannelEvent,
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

    /// A test-owned UTC clock advanced only by a test's explicit wake steps.
    ///
    /// Delivery eligibility is durable UTC data rather than Tokio time. The
    /// observation signal lets a test wait until a worker has reread it
    /// without sleeping for a host-dependent interval.
    struct ControlledRuntimeClock {
        now: Mutex<Timestamp>,
        observations: AtomicUsize,
        observed: Notify,
    }

    impl ControlledRuntimeClock {
        fn new(now: Timestamp) -> Self {
            Self {
                now: Mutex::new(now),
                observations: AtomicUsize::new(0),
                observed: Notify::new(),
            }
        }

        fn current(&self) -> Timestamp {
            self.now
                .lock()
                .expect("test clock lock should not be poisoned")
                .clone()
        }

        fn advance(&self, duration: Duration) {
            let duration =
                chrono::Duration::from_std(duration).expect("test duration should fit in Chrono");
            let mut now = self
                .now
                .lock()
                .expect("test clock lock should not be poisoned");
            *now = Timestamp::try_from(*now.as_datetime() + duration)
                .expect("advanced test timestamp should remain persistable");
        }

        async fn wait_for_observations(&self, expected: usize) {
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let notified = self.observed.notified();
                    if self.observations.load(Ordering::SeqCst) >= expected {
                        return;
                    }
                    notified.await;
                }
            })
            .await
            .expect("the worker should read the controlled clock");
        }
    }

    impl RuntimeClock for ControlledRuntimeClock {
        fn now(&self) -> AppResult<Timestamp> {
            self.observations.fetch_add(1, Ordering::SeqCst);
            self.observed.notify_waiters();
            Ok(self.current())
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
            _turn: crate::domain::PreparedDelivery,
            sink: AgentEventSink,
            _process_supervisor: Arc<dyn TurnProcessSupervisor>,
        ) -> Pin<Box<dyn Future<Output = Result<TurnResult, AgentError>> + Send + 'a>> {
            let session_id = session.id;
            Box::pin(async move {
                // A real adapter owns its sender until it resolves. Keeping
                // the fake's sender too makes closed-stream tests exercise a
                // genuine protocol violation rather than an implementation
                // detail of the fixture.
                let _sink = sink;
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
        turn: crate::domain::PreparedDelivery,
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
            turn: crate::domain::PreparedDelivery,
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
                let _sink = sink;
                started.notify_waiters();
                if let Some(receiver) = plan.finish_receiver {
                    let _ = receiver.await;
                }
                plan.result
            })
        }
    }

    /// A fake that keeps a runtime-supervised process registered after sending
    /// a malformed terminal stream. The runtime must reap it before dropping
    /// the nonconforming adapter future.
    struct ProcessHoldingProtocolViolationAdapter {
        process: Arc<RecordingProcess>,
    }

    impl CodingAgentAdapter for ProcessHoldingProtocolViolationAdapter {
        fn run_turn<'a>(
            &'a self,
            _session: &'a AgentSession,
            _turn: crate::domain::PreparedDelivery,
            sink: AgentEventSink,
            process_supervisor: Arc<dyn TurnProcessSupervisor>,
        ) -> Pin<Box<dyn Future<Output = Result<TurnResult, AgentError>> + Send + 'a>> {
            let process = self.process.clone();
            Box::pin(async move {
                let _registration = process_supervisor.register_active_process(process);
                sink.emit(AgentEvent::PromptAccepted)?;
                sink.emit(AgentEvent::TurnCompleted)?;
                sink.emit(AgentEvent::TurnCompleted)?;
                std::future::pending::<Result<TurnResult, AgentError>>().await
            })
        }
    }

    /// Emits a valid terminal event then never completes. It can either retain
    /// the event sink (exercising the terminal-result deadline) or drop it
    /// first (exercising immediate closed-stream handling). In both cases the
    /// registered process must be reaped before the finite failure is stored.
    struct TerminalThenHangingAdapter {
        process: Arc<RecordingProcess>,
        retain_event_sink: bool,
    }

    impl CodingAgentAdapter for TerminalThenHangingAdapter {
        fn run_turn<'a>(
            &'a self,
            _session: &'a AgentSession,
            _turn: crate::domain::PreparedDelivery,
            sink: AgentEventSink,
            process_supervisor: Arc<dyn TurnProcessSupervisor>,
        ) -> Pin<Box<dyn Future<Output = Result<TurnResult, AgentError>> + Send + 'a>> {
            let process = self.process.clone();
            let retain_event_sink = self.retain_event_sink;
            Box::pin(async move {
                let registration = process_supervisor.register_active_process(process);
                if !registration.is_registered() {
                    return Err(AgentError::ProcessFailed);
                }
                sink.emit(AgentEvent::PromptAccepted)?;
                sink.emit(AgentEvent::TurnCompleted)?;

                if retain_event_sink {
                    // Keep both the sender and the process registration alive
                    // for the pending future, just as a stuck child-backed
                    // adapter would.
                    let _retained_sink = sink;
                    let _retained_registration = registration;
                    std::future::pending::<Result<TurnResult, AgentError>>().await
                } else {
                    drop(sink);
                    let _retained_registration = registration;
                    std::future::pending::<Result<TurnResult, AgentError>>().await
                }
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
    async fn a_wake_that_observes_a_later_durable_deadline_never_starts_the_provider_early() {
        let fixture = RuntimeFixture::new().await;
        let (release_sender, release_receiver) = oneshot::channel();
        let adapter = Arc::new(BlockingAdapter::new(HashMap::from([(
            fixture.session.id,
            release_receiver,
        )])));
        let clock = Arc::new(ControlledRuntimeClock::new(Timestamp::now().unwrap()));
        let runtime = RuntimeManager::new_with_clock(
            fixture.pool.clone(),
            adapter.clone(),
            Arc::new(RecordingEmitter::default()),
            clock.clone(),
        );
        let job = fixture.queue_job(fixture.session.id, 1).await;
        let initial_deadline =
            Timestamp::try_from(*clock.current().as_datetime() + chrono::Duration::seconds(30))
                .unwrap();
        sqlx::query("UPDATE agent_jobs SET eligible_at = ? WHERE id = ?")
            .bind(initial_deadline.as_datetime())
            .bind(job.id.to_string())
            .execute(&fixture.pool)
            .await
            .unwrap();

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_worker_count(&runtime, 1).await;
        clock.wait_for_observations(2).await;

        // This simulates a durable deadline update followed by a post-commit
        // wake. The worker must always reread SQLite before it can claim.
        clock.advance(Duration::from_secs(10));
        let extended_deadline =
            Timestamp::try_from(*clock.current().as_datetime() + chrono::Duration::seconds(60))
                .unwrap();
        sqlx::query("UPDATE agent_jobs SET eligible_at = ? WHERE id = ?")
            .bind(extended_deadline.as_datetime())
            .bind(job.id.to_string())
            .execute(&fixture.pool)
            .await
            .unwrap();
        runtime.notify_session_has_queued_job(fixture.session.id);
        clock.wait_for_observations(4).await;

        // Advance the durable clock past the original deadline, then wake the
        // worker so it rereads SQLite. A worker that retained the old deadline
        // would invoke the provider here. No host-time wait is involved.
        clock.advance(Duration::from_secs(20));
        runtime.notify_session_has_queued_job(fixture.session.id);
        clock.wait_for_observations(6).await;
        assert!(
            adapter.calls.lock().unwrap().is_empty(),
            "the provider must wait for the extended durable deadline"
        );

        clock.advance(Duration::from_secs(40));
        runtime.notify_session_has_queued_job(fixture.session.id);
        adapter.wait_for_calls(1).await;
        release_sender
            .send(())
            .expect("the blocking adapter should still await release");
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn workspace_channel_cancellation_stops_its_active_worker() {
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
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        adapter.wait_for_calls(1).await;
        runtime
            .cancel_workspace_channel(fixture.channel.id)
            .await
            .expect("workspace worker cancellation should succeed");

        assert_eq!(runtime.worker_count(), 0);
        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .expect("cancellation precedes durable deletion")
                .status,
            AgentJobStatus::Running
        );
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
            first.id, second.id,
            "rapid activity coalesces into one queued delivery"
        );
        assert_eq!(
            repositories::get_agent_job(&fixture.pool, second.id)
                .await
                .unwrap()
                .status,
            AgentJobStatus::Running,
            "the coalesced delivery owns the single session worker"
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
        first_runtime.notify_session_has_queued_job(fixture.session.id);
        first_adapter.wait_for_calls(1).await;
        let later_job = fixture.queue_job(fixture.session.id, 2).await;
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
                    AgentEvent::PromptAccepted,
                    AgentEvent::SessionEstablished {
                        provider_session_id: "safe-provider-session".to_owned(),
                    },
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
                    outcome: TurnOutcome::VisibleText("Final answer".to_owned()),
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
        wait_for_recorded_channel_event_count(&emitter, 4).await;

        let session = repositories::get_agent_session_by_id(&fixture.pool, fixture.session.id)
            .await
            .unwrap();
        assert_eq!(session.status, AgentSessionStatus::Idle);
        assert_eq!(session.last_delivered_message_seq, 1);
        assert_eq!(
            session.last_completed_turn_seq,
            Some(job.delivery_through_seq)
        );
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
            ChannelEventPayload::Message(MessageEventPayload { text, addressed_agent_user_ids })
                if text == "Final answer" && addressed_agent_user_ids.is_empty()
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
    async fn joined_history_acknowledgement_advances_the_message_cursor_through_quoted_history() {
        let fixture = RuntimeFixture::new().await;
        let historical_message = fixture
            .append_local_message("Earlier context for the joining agent.")
            .await;
        let joining_agent = AgentUser {
            id: AgentUserId::new(),
            display_name: "Joining runtime agent".to_owned(),
            provider: Provider::Codex,
            model: "gpt-5.6-terra".to_owned(),
            role_summary: "Verifies delivery acknowledgement boundaries.".to_owned(),
            instructions: "Review the quoted context.".to_owned(),
            created_at: Timestamp::now().unwrap(),
        };
        repositories::insert_agent_user(&fixture.pool, &joining_agent)
            .await
            .unwrap();
        let joined = repositories::invite_agent_to_channel_with_joined_delivery(
            &fixture.pool,
            &NewAgentInvitation {
                channel_id: fixture.channel.id,
                agent_user_id: joining_agent.id,
                agent_session_id: AgentSessionId::new(),
                joined_at: Timestamp::now().unwrap(),
            },
            Timestamp::now().unwrap(),
        )
        .await
        .unwrap();
        let joined_job = joined
            .activity
            .jobs
            .iter()
            .find(|job| job.agent_session_id == joined.session.id)
            .cloned()
            .expect("joining session should receive a joined delivery");
        let eligible_at = Timestamp::now().unwrap();
        sqlx::query("UPDATE agent_jobs SET eligible_at = ? WHERE id = ?")
            .bind(eligible_at.as_datetime())
            .bind(joined_job.id.to_string())
            .execute(&fixture.pool)
            .await
            .unwrap();

        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            joined.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![AgentEvent::PromptAccepted, AgentEvent::TurnCompleted],
                result: Ok(TurnResult {
                    provider_session_id: None,
                    outcome: TurnOutcome::NoReply,
                }),
                finish_receiver: None,
            }]),
        )])));
        let emitter = Arc::new(RecordingEmitter::default());
        let runtime = RuntimeManager::new(fixture.pool.clone(), adapter.clone(), emitter.clone());

        runtime.notify_session_has_queued_job(joined.session.id);
        wait_for_job_status(&fixture.pool, joined_job.id, AgentJobStatus::Completed).await;

        let acknowledged = repositories::get_agent_session_by_id(&fixture.pool, joined.session.id)
            .await
            .unwrap();
        assert_eq!(
            acknowledged.last_delivered_message_seq, historical_message.seq,
            "history quoted to a joining provider advances the message cursor"
        );
        assert_eq!(
            acknowledged.last_processed_activity_seq, joined.activity.event.seq,
            "the membership high-water remains the independent activity cursor"
        );
        let observed_turn = adapter
            .observed_calls
            .lock()
            .unwrap()
            .first()
            .cloned()
            .expect("the joining delivery should invoke the adapter once");
        assert_eq!(
            observed_turn
                .turn
                .historical_messages
                .iter()
                .map(|message| message.sequence)
                .collect::<Vec<_>>(),
            vec![historical_message.seq]
        );
        assert!(observed_turn
            .turn
            .delivered_activity
            .iter()
            .all(|activity| {
                !matches!(
                    activity,
                    crate::domain::PreparedDeliveryActivity::Message(_)
                )
            }));
        let (_, autonomous_message_count) =
            repositories::get_channel_delivery_state(&fixture.pool, fixture.channel.id)
                .await
                .unwrap();
        assert_eq!(
            autonomous_message_count, 0,
            "an optional no-reply result must not consume an autonomous-message slot"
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
                .all(|event| event.author_type != EventAuthorType::AgentUser),
            "the private no-reply marker must not become a visible agent message"
        );
        assert_eq!(
            emitter
                .channel_events
                .lock()
                .unwrap()
                .iter()
                .map(|event| event.event.event_type())
                .collect::<Vec<_>>(),
            vec![crate::domain::ChannelEventType::TurnFinished],
            "silent completion publishes only its compact terminal audit"
        );

        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn membership_only_acceptance_advances_only_the_activity_cursor() {
        let fixture = RuntimeFixture::new().await;
        let starting_message = fixture.append_local_message("Start this channel.").await;
        sqlx::query(
            "UPDATE agent_sessions SET last_delivered_message_seq = ?, last_processed_activity_seq = ? WHERE id = ?",
        )
        .bind(i64::try_from(starting_message.seq).unwrap())
        .bind(i64::try_from(starting_message.seq).unwrap())
        .bind(fixture.session.id.to_string())
        .execute(&fixture.pool)
        .await
        .unwrap();
        let joining_session = fixture.create_second_session().await;
        let activity = repositories::append_member_joined_activity(
            &fixture.pool,
            fixture.channel.id,
            joining_session.agent_user_id,
            joining_session.id,
            Timestamp::now().unwrap(),
        )
        .await
        .unwrap();
        let job = activity
            .jobs
            .iter()
            .find(|job| job.agent_session_id == fixture.session.id)
            .cloned()
            .expect("existing session should receive the membership delivery");
        let eligible_at = Timestamp::now().unwrap();
        sqlx::query("UPDATE agent_jobs SET eligible_at = ? WHERE id = ?")
            .bind(eligible_at.as_datetime())
            .bind(job.id.to_string())
            .execute(&fixture.pool)
            .await
            .unwrap();

        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![AgentEvent::PromptAccepted, AgentEvent::TurnCompleted],
                result: Ok(TurnResult {
                    provider_session_id: None,
                    outcome: TurnOutcome::NoReply,
                }),
                finish_receiver: None,
            }]),
        )])));
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            adapter.clone(),
            Arc::new(RecordingEmitter::default()),
        );

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Completed).await;

        let accepted = repositories::get_agent_session_by_id(&fixture.pool, fixture.session.id)
            .await
            .unwrap();
        assert_eq!(
            accepted.last_delivered_message_seq, starting_message.seq,
            "membership activity must not advance the acknowledged message cursor"
        );
        assert_eq!(
            accepted.last_processed_activity_seq, activity.event.seq,
            "the accepted membership high-water advances the activity cursor"
        );
        let observed_turn = adapter
            .observed_calls
            .lock()
            .unwrap()
            .first()
            .cloned()
            .expect("the membership delivery should invoke the adapter once");
        assert!(observed_turn.turn.historical_messages.is_empty());
        assert!(matches!(
            observed_turn.turn.delivered_activity.as_slice(),
            [crate::domain::PreparedDeliveryActivity::MemberJoined { .. }]
        ));

        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn no_reply_marker_fails_when_addressed_activity_requires_a_visible_reply() {
        let fixture = RuntimeFixture::new().await;
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![AgentEvent::PromptAccepted, AgentEvent::TurnCompleted],
                result: Ok(TurnResult {
                    provider_session_id: None,
                    outcome: TurnOutcome::NoReply,
                }),
                finish_receiver: None,
            }]),
        )])));
        let emitter = Arc::new(RecordingEmitter::default());
        let runtime = RuntimeManager::new(fixture.pool.clone(), adapter, emitter.clone());
        let job = fixture.queue_required_reply_job().await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Failed).await;

        let failed_job = repositories::get_agent_job(&fixture.pool, job.id)
            .await
            .unwrap();
        assert_eq!(
            failed_job.failure,
            Some(SanitizedFailure::new(AgentFailureCode::OutputInvalid)),
            "an explicitly addressed local message cannot be completed silently"
        );
        assert_eq!(
            repositories::get_channel_delivery_state(&fixture.pool, fixture.channel.id)
                .await
                .unwrap(),
            (0, 0),
            "the rejected marker must not alter the agent-message ceiling"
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
        assert_eq!(
            transcript
                .events
                .iter()
                .map(crate::domain::ChannelEvent::event_type)
                .collect::<Vec<_>>(),
            vec![
                crate::domain::ChannelEventType::Message,
                crate::domain::ChannelEventType::TurnFailed,
            ],
            "required work records a typed failure instead of disappearing"
        );
        assert!(
            !format!("{:?}", transcript.events).contains(turn_context::NO_REPLY_MARKER),
            "the marker must never enter durable channel history"
        );
        assert_eq!(
            emitter
                .channel_events
                .lock()
                .unwrap()
                .iter()
                .map(|event| event.event.event_type())
                .collect::<Vec<_>>(),
            vec![crate::domain::ChannelEventType::TurnFailed]
        );

        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn ceiling_suppresses_visible_output_without_writing_text_or_downstream_activity() {
        let fixture = RuntimeFixture::new().await;
        let second_session = fixture.create_second_session().await;
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![AgentEvent::PromptAccepted, AgentEvent::TurnCompleted],
                result: Ok(TurnResult {
                    provider_session_id: None,
                    outcome: TurnOutcome::VisibleText("This reply exceeds the ceiling.".to_owned()),
                }),
                finish_receiver: None,
            }]),
        )])));
        let emitter = Arc::new(RecordingEmitter::default());
        let runtime = RuntimeManager::new(fixture.pool.clone(), adapter, emitter.clone());
        let job = fixture.queue_job(fixture.session.id, 1).await;
        let downstream_before =
            repositories::get_oldest_queued_agent_job(&fixture.pool, second_session.id)
                .await
                .unwrap()
                .expect("the local activity should already have queued the other recipient");

        sqlx::query("UPDATE channels SET consecutive_agent_message_count = 10 WHERE id = ?")
            .bind(fixture.channel.id.to_string())
            .execute(&fixture.pool)
            .await
            .unwrap();

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Completed).await;

        assert_eq!(
            repositories::get_channel_delivery_state(&fixture.pool, fixture.channel.id)
                .await
                .unwrap(),
            (0, 10),
            "a cap-suppressed turn preserves the ceiling state"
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
        assert_eq!(
            transcript
                .events
                .iter()
                .map(crate::domain::ChannelEvent::event_type)
                .collect::<Vec<_>>(),
            vec![
                crate::domain::ChannelEventType::Message,
                crate::domain::ChannelEventType::TurnFinished,
            ],
            "cap suppression writes only the compact terminal lifecycle event"
        );
        let downstream_after =
            repositories::get_oldest_queued_agent_job(&fixture.pool, second_session.id)
                .await
                .unwrap()
                .expect("the pre-existing recipient delivery should remain queued");
        assert_eq!(
            downstream_after.delivery_through_seq, downstream_before.delivery_through_seq,
            "the suppressed output must not create or coalesce downstream delivery work"
        );
        assert!(emitter.outputs.lock().unwrap().is_empty());
        assert_eq!(
            emitter
                .channel_events
                .lock()
                .unwrap()
                .iter()
                .map(|event| event.event.event_type())
                .collect::<Vec<_>>(),
            vec![crate::domain::ChannelEventType::TurnFinished],
            "only the committed terminal audit is published"
        );

        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn already_acknowledged_delivery_completes_with_audit_without_invoking_an_adapter() {
        let fixture = RuntimeFixture::new().await;
        let job = fixture.queue_job(fixture.session.id, 1).await;
        let session = repositories::get_agent_session_by_id(&fixture.pool, fixture.session.id)
            .await
            .unwrap();
        let acknowledged_at = Timestamp::now().unwrap();
        let mut transaction = fixture.pool.begin().await.unwrap();
        assert!(repositories::advance_agent_session_delivery_cursor(
            &mut transaction,
            session.id,
            session.last_delivered_message_seq,
            job.delivery_through_seq,
            &acknowledged_at,
        )
        .await
        .unwrap());
        transaction.commit().await.unwrap();

        let adapter = Arc::new(BlockingAdapter::new(HashMap::new()));
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            adapter.clone(),
            Arc::new(RecordingEmitter::default()),
        );
        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Completed).await;

        assert!(
            adapter.calls.lock().unwrap().is_empty(),
            "a delivery at or below the activity cursor must not reach a provider"
        );
        let completed_session = repositories::get_agent_session_by_id(&fixture.pool, session.id)
            .await
            .unwrap();
        assert_eq!(completed_session.status, AgentSessionStatus::Idle);
        assert_eq!(
            completed_session.last_completed_turn_seq,
            Some(job.delivery_through_seq)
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
        assert_eq!(
            transcript
                .events
                .iter()
                .map(crate::domain::ChannelEvent::event_type)
                .collect::<Vec<_>>(),
            vec![
                crate::domain::ChannelEventType::Message,
                crate::domain::ChannelEventType::TurnFinished,
            ],
            "stale completion keeps the terminal lifecycle audit without a visible reply"
        );

        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn oversized_transient_adapter_text_is_not_forwarded_to_the_frontend() {
        let fixture = RuntimeFixture::new().await;
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![
                    AgentEvent::PromptAccepted,
                    AgentEvent::TextDelta {
                        text: "x".repeat(MAX_MESSAGE_TEXT_LENGTH + 1),
                    },
                    AgentEvent::TurnCompleted,
                ],
                result: Ok(TurnResult {
                    provider_session_id: None,
                    outcome: TurnOutcome::VisibleText("Safe final answer.".to_owned()),
                }),
                finish_receiver: None,
            }]),
        )])));
        let emitter = Arc::new(RecordingEmitter::default());
        let runtime = RuntimeManager::new(fixture.pool.clone(), adapter, emitter.clone());
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Completed).await;

        assert!(emitter.outputs.lock().unwrap().is_empty());
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn oversized_pre_ack_delta_fails_without_transient_or_durable_partial_output() {
        let fixture = RuntimeFixture::new().await;
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![AgentEvent::TextDelta {
                    text: "x".repeat(crate::codex_adapter::MAX_AGENT_TEXT_DELTA_BYTES + 1),
                }],
                result: Ok(TurnResult {
                    provider_session_id: None,
                    outcome: TurnOutcome::VisibleText("must not complete".to_owned()),
                }),
                finish_receiver: None,
            }]),
        )])));
        let emitter = Arc::new(RecordingEmitter::default());
        let runtime = RuntimeManager::new(fixture.pool.clone(), adapter, emitter.clone());
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Failed).await;

        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .unwrap()
                .failure,
            Some(SanitizedFailure::new(AgentFailureCode::OutputLimitExceeded))
        );
        assert!(emitter.outputs.lock().unwrap().is_empty());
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
            transcript.events.iter().all(|event| event.event_type()
                != crate::domain::ChannelEventType::ToolStarted
                && event.event_type() != crate::domain::ChannelEventType::ToolFinished),
            "a rejected startup delta must not create a partial transcript"
        );
        assert!(
            !format!("{:?}", transcript.events).contains("must not complete"),
            "the adapter result must not be persisted after the boundary failure"
        );
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn tool_event_before_prompt_acknowledgement_fails_before_any_lifecycle_is_persisted() {
        let fixture = RuntimeFixture::new().await;
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![AgentEvent::ToolStarted {
                    tool_name: "command".to_owned(),
                    label: "Running command".to_owned(),
                }],
                result: Ok(TurnResult {
                    provider_session_id: None,
                    outcome: TurnOutcome::VisibleText("must not complete".to_owned()),
                }),
                finish_receiver: None,
            }]),
        )])));
        let emitter = Arc::new(RecordingEmitter::default());
        let runtime = RuntimeManager::new(fixture.pool.clone(), adapter, emitter.clone());
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Failed).await;

        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .unwrap()
                .failure,
            Some(SanitizedFailure::new(AgentFailureCode::OutputInvalid))
        );
        assert!(emitter.outputs.lock().unwrap().is_empty());
        assert!(
            emitter
                .channel_events
                .lock()
                .unwrap()
                .iter()
                .all(|event| event.event.event_type()
                    != crate::domain::ChannelEventType::ToolStarted),
            "a pre-ack tool record must not become durable lifecycle history"
        );
        let transcript = repositories::list_channel_event_page(
            &fixture.pool,
            fixture.channel.id,
            &crate::domain::EventPageRequest {
                cursor: None,
                direction: crate::domain::EventPageDirection::After,
                limit: Some(100),
            },
        )
        .await
        .unwrap();
        assert!(
            transcript
                .events
                .iter()
                .all(|event| event.event_type() != crate::domain::ChannelEventType::ToolStarted),
            "a pre-ack tool record must never become durable lifecycle history"
        );
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn acknowledged_events_flush_in_order_after_a_valid_acknowledgement() {
        let fixture = RuntimeFixture::new().await;
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![
                    AgentEvent::PromptAccepted,
                    AgentEvent::TextDelta {
                        text: "startup delta".to_owned(),
                    },
                    AgentEvent::ToolStarted {
                        tool_name: "command".to_owned(),
                        label: "Running command".to_owned(),
                    },
                    AgentEvent::TextDelta {
                        text: "post-ack delta".to_owned(),
                    },
                    AgentEvent::ToolFinished {
                        tool_name: "command".to_owned(),
                        label: "Running command".to_owned(),
                        outcome: crate::domain::ToolOutcome::Completed,
                    },
                    AgentEvent::TurnCompleted,
                ],
                result: Ok(TurnResult {
                    provider_session_id: None,
                    outcome: TurnOutcome::VisibleText("final answer".to_owned()),
                }),
                finish_receiver: None,
            }]),
        )])));
        let emitter = Arc::new(RecordingEmitter::default());
        let runtime = RuntimeManager::new(fixture.pool.clone(), adapter, emitter.clone());
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Completed).await;

        assert_eq!(
            emitter
                .outputs
                .lock()
                .unwrap()
                .iter()
                .map(|event| event.delta.as_str())
                .collect::<Vec<_>>(),
            vec!["startup delta", "post-ack delta"]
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
        assert_eq!(
            transcript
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
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn missing_terminal_event_rejects_success_without_persisting_its_final_message() {
        let fixture = RuntimeFixture::new().await;
        let final_text = "must not become a durable message";
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![AgentEvent::PromptAccepted],
                result: Ok(TurnResult {
                    provider_session_id: None,
                    outcome: TurnOutcome::VisibleText(final_text.to_owned()),
                }),
                finish_receiver: None,
            }]),
        )])));
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            adapter,
            Arc::new(RecordingEmitter::default()),
        );
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Failed).await;

        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .unwrap()
                .failure,
            Some(SanitizedFailure::new(AgentFailureCode::OutputInvalid))
        );
        assert_eq!(
            repositories::get_agent_session_by_id(&fixture.pool, fixture.session.id)
                .await
                .unwrap()
                .last_delivered_message_seq,
            1,
            "a valid prompt acknowledgement may advance only the delivery cursor"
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
            !format!("{:?}", transcript.events).contains(final_text),
            "a result without TurnCompleted must not persist a final message"
        );
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn duplicate_terminal_reaps_the_supervised_process_and_rejects_the_attempt() {
        let fixture = RuntimeFixture::new().await;
        let process = Arc::new(RecordingProcess::new());
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            Arc::new(ProcessHoldingProtocolViolationAdapter {
                process: process.clone(),
            }),
            Arc::new(RecordingEmitter::default()),
        );
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Failed).await;

        assert_eq!(process.terminate_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .unwrap()
                .failure,
            Some(SanitizedFailure::new(AgentFailureCode::OutputInvalid))
        );
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn terminal_event_without_a_result_reaps_the_supervised_process_after_the_bound() {
        let fixture = RuntimeFixture::new().await;
        let process = Arc::new(RecordingProcess::new());
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            Arc::new(TerminalThenHangingAdapter {
                process: process.clone(),
                retain_event_sink: true,
            }),
            Arc::new(RecordingEmitter::default()),
        );
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Failed).await;

        assert_eq!(process.terminate_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .unwrap()
                .failure,
            Some(SanitizedFailure::new(AgentFailureCode::OutputInvalid))
        );
        runtime.shutdown().await;
        assert_eq!(
            process.terminate_calls.load(Ordering::SeqCst),
            1,
            "the timed-out attempt is reaped exactly once"
        );
    }

    #[tokio::test]
    async fn closed_event_stream_before_adapter_result_reaps_and_fails_without_waiting_for_timeout()
    {
        let fixture = RuntimeFixture::new().await;
        let process = Arc::new(RecordingProcess::new());
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            Arc::new(TerminalThenHangingAdapter {
                process: process.clone(),
                retain_event_sink: false,
            }),
            Arc::new(RecordingEmitter::default()),
        );
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        tokio::time::timeout(Duration::from_millis(500), async {
            wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Failed).await;
        })
        .await
        .expect("a closed event stream must not wait for the terminal deadline");

        assert_eq!(process.terminate_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .unwrap()
                .failure,
            Some(SanitizedFailure::new(AgentFailureCode::OutputInvalid))
        );
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn terminal_result_may_arrive_shortly_after_its_terminal_event() {
        let fixture = RuntimeFixture::new().await;
        let (release_sender, release_receiver) = oneshot::channel();
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![AgentEvent::PromptAccepted, AgentEvent::TurnCompleted],
                result: Ok(TurnResult {
                    provider_session_id: None,
                    outcome: TurnOutcome::VisibleText(
                        "a deliberately delayed valid result".to_owned(),
                    ),
                }),
                finish_receiver: Some(release_receiver),
            }]),
        )])));
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            adapter.clone(),
            Arc::new(RecordingEmitter::default()),
        );
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        adapter.wait_for_calls(1).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        release_sender
            .send(())
            .expect("the delayed adapter should still be waiting to return");
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Completed).await;

        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn terminal_before_prompt_acknowledgement_is_invalid_and_keeps_the_cursor_unsent() {
        let fixture = RuntimeFixture::new().await;
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![AgentEvent::TurnCompleted, AgentEvent::PromptAccepted],
                result: Ok(TurnResult {
                    provider_session_id: None,
                    outcome: TurnOutcome::VisibleText("must not complete".to_owned()),
                }),
                finish_receiver: None,
            }]),
        )])));
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            adapter,
            Arc::new(RecordingEmitter::default()),
        );
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Failed).await;

        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .unwrap()
                .failure,
            Some(SanitizedFailure::new(AgentFailureCode::OutputInvalid))
        );
        assert_eq!(
            repositories::get_agent_session_by_id(&fixture.pool, fixture.session.id)
                .await
                .unwrap()
                .last_delivered_message_seq,
            0
        );
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn conflicting_terminal_failures_reject_a_saved_session_rebuild() {
        let fixture = RuntimeFixture::new().await;
        fixture
            .set_saved_provider_session_and_cursor("saved-provider-session", 0)
            .await;
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![
                    AgentEvent::PromptAccepted,
                    AgentEvent::TurnFailed {
                        failure_code: AgentFailureCode::SessionUnavailable,
                    },
                    AgentEvent::TurnFailed {
                        failure_code: AgentFailureCode::ProcessFailed,
                    },
                ],
                result: Err(AgentError::SessionUnavailable),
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
        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .unwrap()
                .failure,
            Some(SanitizedFailure::new(AgentFailureCode::OutputInvalid))
        );
        assert_eq!(
            repositories::get_agent_session_by_id(&fixture.pool, fixture.session.id)
                .await
                .unwrap()
                .provider_session_id
                .as_deref(),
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
        assert!(transcript.events.iter().all(|event| {
            event.event_type() != crate::domain::ChannelEventType::SessionRebuilt
        }));
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn a_returned_error_must_match_its_single_terminal_failure_code() {
        let fixture = RuntimeFixture::new().await;
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![
                    AgentEvent::PromptAccepted,
                    AgentEvent::TurnFailed {
                        failure_code: AgentFailureCode::ProcessFailed,
                    },
                ],
                result: Err(AgentError::OutputInvalid),
                finish_receiver: None,
            }]),
        )])));
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            adapter,
            Arc::new(RecordingEmitter::default()),
        );
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Failed).await;

        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .unwrap()
                .failure,
            Some(SanitizedFailure::new(AgentFailureCode::OutputInvalid))
        );
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn one_acknowledged_completion_is_a_valid_adapter_protocol_control() {
        let fixture = RuntimeFixture::new().await;
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([ScriptedTurn {
                events: vec![AgentEvent::PromptAccepted, AgentEvent::TurnCompleted],
                result: Ok(TurnResult {
                    provider_session_id: None,
                    outcome: TurnOutcome::VisibleText("valid final answer".to_owned()),
                }),
                finish_receiver: None,
            }]),
        )])));
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            adapter,
            Arc::new(RecordingEmitter::default()),
        );
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Completed).await;

        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .unwrap()
                .status,
            AgentJobStatus::Completed
        );
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn provider_session_id_requires_exact_event_and_result_corroboration() {
        let matching_provider_session_id = "corroborated-provider-session";
        let cases = [
            // The no-provider-ID control remains valid for an adapter that
            // does not establish a provider session on this turn.
            (None, None, AgentJobStatus::Completed),
            // An ID from either source alone is never durable state.
            (
                Some("event-only-provider-session"),
                None,
                AgentJobStatus::Failed,
            ),
            (
                None,
                Some("result-only-provider-session"),
                AgentJobStatus::Failed,
            ),
            // Two values must agree byte-for-byte.
            (
                Some("event-provider-session"),
                Some("different-result-provider-session"),
                AgentJobStatus::Failed,
            ),
            // The positive provider-session control requires both sources.
            (
                Some(matching_provider_session_id),
                Some(matching_provider_session_id),
                AgentJobStatus::Completed,
            ),
        ];

        for (event_provider_session_id, result_provider_session_id, expected_status) in cases {
            let fixture = RuntimeFixture::new().await;
            let mut events = vec![AgentEvent::PromptAccepted];
            if let Some(provider_session_id) = event_provider_session_id {
                events.push(AgentEvent::SessionEstablished {
                    provider_session_id: provider_session_id.to_owned(),
                });
            }
            events.push(AgentEvent::TurnCompleted);

            let final_text = "untrusted provider-session final text";
            let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
                fixture.session.id,
                VecDeque::from([ScriptedTurn {
                    events,
                    result: Ok(TurnResult {
                        provider_session_id: result_provider_session_id.map(str::to_owned),
                        outcome: TurnOutcome::VisibleText(final_text.to_owned()),
                    }),
                    finish_receiver: None,
                }]),
            )])));
            let runtime = RuntimeManager::new(
                fixture.pool.clone(),
                adapter,
                Arc::new(RecordingEmitter::default()),
            );
            let job = fixture.queue_job(fixture.session.id, 1).await;

            runtime.notify_session_has_queued_job(fixture.session.id);
            wait_for_job_status(&fixture.pool, job.id, expected_status).await;

            let session = repositories::get_agent_session_by_id(&fixture.pool, fixture.session.id)
                .await
                .unwrap();
            match expected_status {
                AgentJobStatus::Completed => {
                    assert_eq!(
                        session.provider_session_id.as_deref(),
                        result_provider_session_id
                    );
                }
                AgentJobStatus::Failed => {
                    assert_eq!(
                        repositories::get_agent_job(&fixture.pool, job.id)
                            .await
                            .unwrap()
                            .failure,
                        Some(SanitizedFailure::new(AgentFailureCode::OutputInvalid))
                    );
                    assert_eq!(
                        session.provider_session_id, None,
                        "an uncorroborated provider ID must never become durable session state"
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
                        !format!("{:?}", transcript.events).contains(final_text),
                        "a rejected provider ID must not commit its final message"
                    );
                }
                _ => unreachable!("the table contains only terminal statuses"),
            }

            runtime.shutdown().await;
        }
    }

    #[tokio::test]
    async fn legacy_noncanonical_directory_fails_before_adapter_process_invocation() {
        let fixture = RuntimeFixture::new().await;
        let working_directory = PathBuf::from(
            fixture
                .channel
                .working_directory
                .as_deref()
                .expect("the fixture channel should have a working directory"),
        );
        let directory_name = working_directory
            .file_name()
            .expect("the test working directory should have a final component");
        let legacy_noncanonical_path = working_directory
            .join("..")
            .join(directory_name)
            .to_string_lossy()
            .into_owned();
        let mut connection = fixture
            .pool
            .acquire()
            .await
            .expect("test database connection should open");
        sqlx::query("PRAGMA ignore_check_constraints = ON")
            .execute(&mut *connection)
            .await
            .expect("test may temporarily emulate a legacy unchecked row");
        sqlx::query("UPDATE channels SET working_directory = ? WHERE id = ?")
            .bind(&legacy_noncanonical_path)
            .bind(fixture.channel.id.to_string())
            .execute(&mut *connection)
            .await
            .expect("test may emulate a legacy noncanonical channel row");
        sqlx::query("PRAGMA ignore_check_constraints = OFF")
            .execute(&mut *connection)
            .await
            .expect("test should restore channel constraints");

        let adapter = Arc::new(ScriptedAdapter::new(HashMap::new()));
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            adapter.clone(),
            Arc::new(RecordingEmitter::default()),
        );
        let job = fixture.queue_job(fixture.session.id, 1).await;

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Failed).await;

        assert!(
            adapter.calls.lock().unwrap().is_empty(),
            "the rejected directory must not be rendered or passed to an adapter process"
        );
        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .expect("failed job should remain readable")
                .failure,
            Some(SanitizedFailure::new(AgentFailureCode::InputLimitExceeded))
        );
        runtime.shutdown().await;
    }

    #[test]
    fn prepared_turn_backlog_limit_becomes_a_finite_durable_failure_category() {
        assert_eq!(
            prepared_turn_load_failure_code(AppError::prepared_turn_context_limit()),
            AgentFailureCode::InputLimitExceeded
        );
        assert_eq!(
            prepared_turn_load_failure_code(AppError::internal()),
            AgentFailureCode::Internal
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
                        outcome: TurnOutcome::VisibleText("fresh final response".to_owned()),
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
                .delivered_activity
                .iter()
                .filter_map(|activity| match activity {
                    crate::domain::PreparedDeliveryActivity::Message(message) => {
                        Some(message.text.as_str())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>(),
            vec!["message 1"],
            "the original resume receives only its normal incremental context"
        );
        assert_eq!(
            observed_calls[1]
                .turn
                .historical_messages
                .iter()
                .map(|message| message.text.as_str())
                .collect::<Vec<_>>(),
            vec!["durable history"],
            "the rebuilt provider receives prior transcript only as non-actionable history"
        );
        assert_eq!(
            observed_calls[1]
                .turn
                .delivered_activity
                .iter()
                .filter_map(|activity| match activity {
                    crate::domain::PreparedDeliveryActivity::Message(message) => {
                        Some(message.text.as_str())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>(),
            vec!["message 1"],
            "only the claimed incremental range remains current activity after rebuild"
        );

        let session = repositories::get_agent_session_by_id(&fixture.pool, fixture.session.id)
            .await
            .unwrap();
        assert_eq!(session.status, AgentSessionStatus::Idle);
        assert_eq!(session.last_delivered_message_seq, job.delivery_through_seq);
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
                    && payload.delivery_through_seq == job.delivery_through_seq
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
    async fn rebuilt_history_address_does_not_reject_no_reply_for_current_unaddressed_activity() {
        let fixture = RuntimeFixture::new().await;
        let historical_address = repositories::append_channel_event_atomically(
            &fixture.pool,
            &NewChannelEvent {
                id: ChannelEventId::new(),
                channel_id: fixture.channel.id,
                author_type: EventAuthorType::LocalUser,
                author_agent_user_id: None,
                payload: ChannelEventPayload::Message(MessageEventPayload {
                    text: "Earlier addressed request".to_owned(),
                    addressed_agent_user_ids: vec![fixture.session.agent_user_id],
                }),
                created_at: Timestamp::now().unwrap(),
            },
        )
        .await
        .unwrap();
        fixture
            .set_saved_provider_session_and_cursor(
                "missing-provider-session",
                historical_address.seq,
            )
            .await;
        let job = fixture.queue_job(fixture.session.id, u64::MAX).await;

        let replacement_provider_session_id = "replacement-provider-session";
        let adapter = Arc::new(ScriptedAdapter::new(HashMap::from([(
            fixture.session.id,
            VecDeque::from([
                ScriptedTurn {
                    events: vec![
                        AgentEvent::PromptAccepted,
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
                        AgentEvent::TurnCompleted,
                    ],
                    result: Ok(TurnResult {
                        provider_session_id: Some(replacement_provider_session_id.to_owned()),
                        outcome: TurnOutcome::NoReply,
                    }),
                    finish_receiver: None,
                },
            ]),
        )])));
        let runtime = RuntimeManager::new(
            fixture.pool.clone(),
            adapter.clone(),
            Arc::new(RecordingEmitter::default()),
        );

        runtime.notify_session_has_queued_job(fixture.session.id);
        wait_for_job_status(&fixture.pool, job.id, AgentJobStatus::Completed).await;

        let observed_calls = adapter.observed_calls.lock().unwrap().clone();
        assert_eq!(observed_calls.len(), 2);
        assert_eq!(
            observed_calls[1]
                .turn
                .historical_messages
                .iter()
                .map(|message| message.sequence)
                .collect::<Vec<_>>(),
            vec![historical_address.seq]
        );
        assert!(
            !observed_calls[1].turn.requires_visible_reply,
            "only the current unaddressed message is actionable after rebuild"
        );
        assert_eq!(
            repositories::get_agent_job(&fixture.pool, job.id)
                .await
                .unwrap()
                .failure,
            None,
            "the valid no-reply outcome must not become output_invalid"
        );
        runtime.shutdown().await;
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
                events: vec![
                    AgentEvent::PromptAccepted,
                    AgentEvent::TurnFailed {
                        failure_code: AgentFailureCode::ProcessFailed,
                    },
                ],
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
            Some(SanitizedFailure::new(AgentFailureCode::OutputInvalid))
        );
        let session = repositories::get_agent_session_by_id(&fixture.pool, fixture.session.id)
            .await
            .unwrap();
        assert_eq!(session.status, AgentSessionStatus::Failed);
        assert_eq!(
            session.last_delivered_message_seq, 0,
            "stdin was never accepted"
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
        assert_eq!(transcript.events.len(), 2);
        assert!(matches!(
            &transcript.events[1].payload,
            ChannelEventPayload::TurnFailed(payload)
                if payload.failure == SanitizedFailure::new(AgentFailureCode::OutputInvalid)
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
                events: vec![
                    AgentEvent::PromptAccepted,
                    AgentEvent::TurnFailed {
                        failure_code: AgentFailureCode::OutputInvalid,
                    },
                ],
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
            first.id, second.id,
            "rapid activity coalesces before dispatch"
        );
        assert_eq!(
            repositories::get_agent_job(&fixture.pool, second.id)
                .await
                .unwrap()
                .status,
            AgentJobStatus::Failed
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
                    .is_ok_and(|session| session.last_delivered_message_seq == cursor)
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

    async fn wait_for_recorded_channel_event_count(emitter: &RecordingEmitter, count: usize) {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if emitter.channel_events.lock().unwrap().len() >= count {
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("runtime should emit the expected post-commit events");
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
                wake_notifier: Arc::new(Notify::new()),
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
            let working_directory = std::fs::canonicalize(temporary_directory.path()).unwrap();
            let channel = Channel {
                id: ChannelId::new(),
                name: "Runtime test".to_owned(),
                working_directory: Some(working_directory.to_string_lossy().into_owned()),
                created_at: Timestamp::now().unwrap(),
                updated_at: Timestamp::now().unwrap(),
            };
            repositories::insert_channel(
                &pool,
                &NewChannel {
                    id: channel.id,
                    name: channel.name.clone(),
                    working_directory: Some(
                        CanonicalWorkingDirectory::from_canonicalized_path(&working_directory)
                            .unwrap(),
                    ),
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
                model: "gpt-5.6-terra".to_owned(),
                role_summary: "Runtime test agent".to_owned(),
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
                model: "gpt-5.6-terra".to_owned(),
                role_summary: "Parallel runtime test agent".to_owned(),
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
                        addressed_agent_user_ids: Vec::new(),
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
                        delivery_through_seq: 1,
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
            last_delivered_message_seq: u64,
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
            if last_delivered_message_seq != 0 {
                assert!(repositories::advance_agent_session_delivery_cursor(
                    &mut transaction,
                    session.id,
                    session.last_delivered_message_seq,
                    last_delivered_message_seq,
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
            _trigger_sequence: u64,
        ) -> crate::domain::AgentJob {
            self.queue_job_with_addressed_agents(session_id, Vec::new())
                .await
        }

        async fn queue_required_reply_job(&self) -> crate::domain::AgentJob {
            self.queue_job_with_addressed_agents(self.session.id, vec![self.session.agent_user_id])
                .await
        }

        async fn queue_job_with_addressed_agents(
            &self,
            session_id: AgentSessionId,
            addressed_agent_user_ids: Vec<AgentUserId>,
        ) -> crate::domain::AgentJob {
            let mut transaction = self.pool.begin().await.unwrap();
            let sequence = self.next_sequence.fetch_add(1, Ordering::SeqCst) as u64;
            let created_at = Timestamp::now().unwrap();
            let event = repositories::append_channel_event(
                &mut transaction,
                &NewChannelEvent {
                    id: ChannelEventId::new(),
                    channel_id: self.channel.id,
                    author_type: EventAuthorType::LocalUser,
                    author_agent_user_id: None,
                    payload: ChannelEventPayload::Message(MessageEventPayload {
                        text: format!("message {sequence}"),
                        addressed_agent_user_ids,
                    }),
                    created_at: created_at.clone(),
                },
            )
            .await
            .unwrap();
            let jobs = repositories::append_activity_and_coalesce_deliveries(
                &mut transaction,
                &event,
                DeliveryReason::Messages,
                &created_at,
                None,
                None,
            )
            .await
            .unwrap();
            let delivery = jobs
                .into_iter()
                .find(|delivery| delivery.job.agent_session_id == session_id)
                .unwrap();
            sqlx::query("UPDATE agent_jobs SET eligible_at = ? WHERE id = ?")
                .bind(created_at.as_datetime())
                .bind(delivery.job.id.to_string())
                .execute(&mut *transaction)
                .await
                .unwrap();
            transaction.commit().await.unwrap();
            crate::domain::AgentJob {
                eligible_at: created_at,
                ..delivery.job
            }
        }
    }
}
