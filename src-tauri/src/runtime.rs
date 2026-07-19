//! In-memory per-session workers and child-process handles for agent turns.

use crate::domain::AgentSessionId;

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

/// Placeholder managed state for task 008.
///
/// Future runtime work owns process and worker handles here. It is intentionally
/// in-memory and does not change durable jobs during application startup.
#[derive(Default)]
pub struct RuntimeManager;

impl RuntimeManager {
    /// Creates an empty runtime manager without starting a worker.
    pub const fn new() -> Self {
        Self
    }

    /// Notifies the runtime that a committed queued job is available for a session.
    ///
    /// This compatibility entry point delegates to the injectable notification
    /// interface used by services. Task 019 will give the runtime concrete
    /// worker ownership; until then it intentionally starts no process.
    pub fn notify_session_has_queued_job(&self, agent_session_id: AgentSessionId) {
        <Self as WorkerNotifier>::notify_session_has_queued_job(self, agent_session_id);
    }
}

impl WorkerNotifier for RuntimeManager {
    /// Notifies the runtime that a committed queued job is available for a session.
    ///
    /// Task 013 defines only this post-commit boundary. Worker ownership and
    /// wake-up behavior are intentionally deferred, so this is a no-op until
    /// the runtime dispatcher is implemented.
    fn notify_session_has_queued_job(&self, _agent_session_id: AgentSessionId) {}
}
