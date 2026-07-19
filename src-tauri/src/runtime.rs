//! In-memory per-session workers and child-process handles for agent turns.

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
}
