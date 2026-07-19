//! In-memory per-session workers and child-process handles for agent turns.

use crate::domain::AgentSessionId;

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
    /// Task 013 defines only this post-commit boundary. Worker ownership and
    /// wake-up behavior are intentionally deferred, so this is a no-op until
    /// the runtime dispatcher is implemented.
    pub fn notify_session_has_queued_job(&self, _agent_session_id: AgentSessionId) {}
}
