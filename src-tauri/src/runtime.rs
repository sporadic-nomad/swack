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
        ActiveAgentProcess, ActiveProcessRegistration, AgentEventSink, CodingAgentAdapter,
        TurnProcessSupervisor,
    },
    domain::{AgentSessionId, AppResult, Timestamp},
    events::{AgentJobUpdatedEvent, AgentSessionUpdatedEvent, FrontendEventEmitter},
    repositories::{self, ClaimedAgentJob},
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

        if let Err(error) = invoke_adapter(&dependencies, &inner, worker, claim).await {
            // Task 020 owns durable cursor advancement plus terminal success
            // and failure persistence. Until then this worker must not invent
            // a completion state or discard the truthful running row.
            tracing::warn!(
                agent_session_id = %worker.agent_session_id,
                error_code = ?error.code,
                "Agent adapter turn ended before terminal lifecycle persistence"
            );
        }

        // Task 020 owns terminal persistence. Do not claim another FIFO job
        // while this running row still owns SQLite's execution slot.
        remove_worker(&inner, worker).await;
        return;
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

async fn invoke_adapter(
    dependencies: &WorkerDependencies,
    inner: &Weak<RuntimeInner>,
    worker: WorkerIdentity,
    claim: ClaimedAgentJob,
) -> AppResult<()> {
    let turn = turn_context::load_prepared_turn(&dependencies.pool, claim.session.id, claim.job.id)
        .await?;
    let (sink, mut events) = AgentEventSink::channel();
    let process_supervisor: Arc<dyn TurnProcessSupervisor> =
        Arc::new(RuntimeTurnProcessSupervisor {
            inner: inner.clone(),
            worker,
        });
    let run_turn = dependencies
        .adapter
        .run_turn(&claim.session, turn, sink, process_supervisor);
    tokio::pin!(run_turn);

    // The normalized event receiver must remain open while the adapter runs.
    // Task 020 will map its values to transient output and durable lifecycle
    // records. For task 019 we deliberately drain and discard them instead of
    // retaining an in-memory shadow transcript or letting an unbounded sender
    // accumulate them.
    let result = loop {
        tokio::select! {
            result = &mut run_turn => break result,
            Some(_event) = events.recv() => {}
        }
    };
    result.map(|_| ()).map_err(|error| {
        tracing::debug!(failure_code = ?error.failure_code(), "Agent adapter returned an error");
        crate::domain::AppError::internal()
    })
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
        collections::HashMap,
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
            AgentJobId, AgentJobStatus, AgentSession, AgentSessionId, AgentSessionStatus,
            AgentUser, AgentUserId, Channel, ChannelEventId, ChannelEventPayload, ChannelId,
            EventAuthorType, MessageEventPayload, Provider,
        },
        events::{ChannelEventCreatedEvent, FrontendEventEmission, FrontendEventEmitter},
        repositories::{
            self, CanonicalWorkingDirectory, NewAgentInvitation, NewChannel, NewChannelEvent,
            NewQueuedAgentJob,
        },
    };

    #[derive(Default)]
    struct RecordingEmitter {
        job_updates: Mutex<Vec<AgentJobUpdatedEvent>>,
        session_updates: Mutex<Vec<AgentSessionUpdatedEvent>>,
    }

    impl FrontendEventEmitter for RecordingEmitter {
        fn emit_channel_event_created(
            &self,
            _payload: ChannelEventCreatedEvent,
        ) -> FrontendEventEmission {
            FrontendEventEmission::Emitted
        }

        fn emit_agent_job_updated(&self, payload: AgentJobUpdatedEvent) -> FrontendEventEmission {
            self.job_updates.lock().unwrap().push(payload);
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
        reopened_pool.close().await;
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
