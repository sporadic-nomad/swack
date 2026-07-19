//! Codex-only process invocation, JSONL parsing, and provider event normalization.

/// Placeholder for the fixed-argument Codex adapter added by later runtime work.
///
/// Task 008 manages this state at startup but deliberately does not expose a
/// generic command-execution surface or start any provider process beyond the
/// fixed availability check.
#[derive(Default)]
pub struct CodexAdapter;

impl CodexAdapter {
    /// Creates the adapter without spawning Codex.
    pub const fn new() -> Self {
        Self
    }
}
