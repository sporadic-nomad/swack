//! Codex-only process invocation behind a narrow, provider-neutral boundary.
//!
//! This module owns the fixed V1 process shape. It receives only durable turn
//! state and a typed event sink; neither a Tauri command nor a service can
//! select an executable or append arbitrary Codex arguments.

use std::{
    ffi::OsString,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    process::Stdio,
    sync::{Arc, Mutex as StdMutex},
};

use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    sync::{mpsc, watch, Mutex},
};

use crate::{
    app_state::{AppState, VerifiedCodexExecutable},
    domain::{AgentFailureCode, AgentSession, PreparedDelivery, ToolOutcome},
    turn_context::{render_delivery_envelope, render_session_bootstrap, NO_REPLY_MARKER},
};

const CODEX_SANDBOX_ARGUMENT: &str = "--sandbox";
const CODEX_SANDBOX_MODE: &str = "danger-full-access";
const CODEX_APPROVAL_ARGUMENT: &str = "--ask-for-approval";
const CODEX_APPROVAL_MODE: &str = "never";
const CODEX_EXEC_ARGUMENT: &str = "exec";
const CODEX_RESUME_ARGUMENT: &str = "resume";
const CODEX_JSON_ARGUMENT: &str = "--json";
const CODEX_MODEL_ARGUMENT: &str = "--model";
const CODEX_SKIP_GIT_REPO_CHECK_ARGUMENT: &str = "--skip-git-repo-check";
const CODEX_DIRECTORY_ARGUMENT: &str = "--cd";
const STDIN_PROMPT_ARGUMENT: &str = "-";
const MAX_MODEL_LENGTH: usize = 256;
const MAX_PROVIDER_SESSION_ID_LENGTH: usize = 512;
const MAX_STDOUT_LINE_BYTES: usize = 64 * 1024;
const MAX_STDOUT_TOTAL_BYTES: usize = 1024 * 1024;
/// The largest UTF-8 payload allowed in one provider-neutral live delta.
///
/// This mirrors the durable message size because an adapter implementation is
/// not trusted to have passed through the JSONL normalizer first.
pub(crate) const MAX_AGENT_TEXT_DELTA_BYTES: usize = 32 * 1024;
/// The fixed number of normalized records that may wait for the runtime.
pub(crate) const MAX_AGENT_EVENT_QUEUE_CAPACITY: usize = 128;
/// The maximum normalized records an adapter may report for one attempt.
pub(crate) const MAX_AGENT_EVENTS_PER_TURN: usize = 2_048;
/// The maximum text records and aggregate text bytes for one attempt.
pub(crate) const MAX_AGENT_TEXT_DELTAS_PER_TURN: usize = 512;
pub(crate) const MAX_AGENT_TEXT_DELTA_BYTES_PER_TURN: usize = 256 * 1024;
/// Tool records are compact transcript events, so their count is bounded too.
pub(crate) const MAX_AGENT_TOOL_LIFECYCLE_EVENTS_PER_TURN: usize = 512;
/// Before stdin acknowledgement, output must stay in a much smaller temporary
/// buffer. These limits protect startup from a misbehaving adapter.
pub(crate) const MAX_PRE_ACK_AGENT_EVENTS: usize = 64;
pub(crate) const MAX_PRE_ACK_TEXT_DELTAS: usize = 16;
pub(crate) const MAX_PRE_ACK_TEXT_DELTA_BYTES: usize = 128 * 1024;
pub(crate) const MAX_PRE_ACK_TOOL_LIFECYCLE_EVENTS: usize = 32;
pub(crate) const MAX_COMPACT_TOOL_EVENT_TEXT_BYTES: usize = 160;
const STDERR_READ_BUFFER_BYTES: usize = 4096;
const SESSION_UNAVAILABLE_TOKEN_GAP: u8 = 6;

/// The provider-neutral stream records an adapter can publish while a turn runs.
///
/// Task 018 maps bounded Codex JSONL records to these variants. Their typed
/// form keeps provider stdout out of service and frontend boundaries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentEvent {
    /// The adapter has successfully written and closed the prepared prompt.
    ///
    /// This is an internal runtime acknowledgement rather than provider
    /// output. The runtime advances its durable delivery cursor only after
    /// receiving it, so spawn and stdin failures cannot acknowledge context
    /// that Codex never accepted.
    PromptAccepted,
    SessionEstablished {
        provider_session_id: String,
    },
    TextDelta {
        text: String,
    },
    ToolStarted {
        tool_name: String,
        label: String,
    },
    ToolFinished {
        tool_name: String,
        label: String,
        outcome: ToolOutcome,
    },
    TurnCompleted,
    TurnFailed {
        failure_code: AgentFailureCode,
    },
}

/// The typed sender for live adapter events.
///
/// The runtime owns the receiving side and decides which normalized records
/// become transient output or durable lifecycle events. Closing the receiver
/// is an internal runtime failure, never a provider diagnostic.
#[derive(Clone, Debug)]
pub struct AgentEventSink {
    sender: mpsc::Sender<AgentEvent>,
    state: Arc<AgentEventSinkState>,
}

#[derive(Debug)]
struct AgentEventSinkState {
    budget: StdMutex<AgentEventBudget>,
    failure: StdMutex<Option<AgentError>>,
    failure_notifier: tokio::sync::Notify,
}

#[derive(Debug, Default)]
struct AgentEventBudget {
    prompt_accepted_emitted: bool,
    event_count: usize,
    text_delta_count: usize,
    text_delta_bytes: usize,
    tool_lifecycle_count: usize,
    pre_ack_event_count: usize,
    pre_ack_text_delta_count: usize,
    pre_ack_text_delta_bytes: usize,
    pre_ack_tool_lifecycle_count: usize,
}

/// Observes a sink failure without retaining a sender or keeping its channel
/// open. The runtime uses this to cancel a nonconforming adapter that ignores
/// a rejected `emit` call.
#[derive(Clone, Debug)]
pub struct AgentEventSinkMonitor {
    state: Arc<AgentEventSinkState>,
}

impl AgentEventSink {
    /// Creates an in-memory typed adapter-event channel for one running turn.
    pub fn channel() -> (Self, mpsc::Receiver<AgentEvent>) {
        let (sender, receiver) = mpsc::channel(MAX_AGENT_EVENT_QUEUE_CAPACITY);
        let state = Arc::new(AgentEventSinkState {
            budget: StdMutex::new(AgentEventBudget::default()),
            failure: StdMutex::new(None),
            failure_notifier: tokio::sync::Notify::new(),
        });
        (Self { sender, state }, receiver)
    }

    /// Delivers one normalized event to the owning runtime.
    pub fn emit(&self, event: AgentEvent) -> Result<(), AgentError> {
        if let Some(failure) = self.monitor().failure_code() {
            return Err(failure);
        }

        let mut budget = self
            .state
            .budget
            .lock()
            .expect("agent event budget lock must not be poisoned");
        if let Err(error) = validate_and_reserve_agent_event(&mut budget, &event) {
            drop(budget);
            self.record_failure(error);
            return Err(error);
        }
        match self.sender.try_send(event) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => {
                drop(budget);
                self.record_failure(AgentError::OutputLimitExceeded);
                Err(AgentError::OutputLimitExceeded)
            }
            Err(mpsc::error::TrySendError::Closed(_)) => Err(AgentError::EventSinkClosed),
        }
    }

    /// Returns a sender-free handle for supervising a failed event boundary.
    pub fn monitor(&self) -> AgentEventSinkMonitor {
        AgentEventSinkMonitor {
            state: self.state.clone(),
        }
    }

    fn record_failure(&self, error: AgentError) {
        let mut failure = self
            .state
            .failure
            .lock()
            .expect("agent event failure lock must not be poisoned");
        if failure.is_none() {
            *failure = Some(error);
            self.state.failure_notifier.notify_waiters();
        }
    }
}

impl AgentEventSinkMonitor {
    /// Returns the first finite boundary failure, if one has occurred.
    pub fn failure_code(&self) -> Option<AgentError> {
        *self
            .state
            .failure
            .lock()
            .expect("agent event failure lock must not be poisoned")
    }

    /// Resolves when the event boundary rejects malformed or excessive data.
    pub async fn wait_for_failure(&self) -> AgentError {
        loop {
            let notified = self.state.failure_notifier.notified();
            if let Some(failure) = self.failure_code() {
                return failure;
            }
            notified.await;
        }
    }
}

/// Validates a provider-neutral event before the runtime stores or emits it.
///
/// The receiver repeats this check defensively, so a future adapter boundary
/// change cannot turn a malformed in-memory event into transcript state.
pub(crate) fn validate_agent_event(event: &AgentEvent) -> Result<(), AgentError> {
    match event {
        AgentEvent::SessionEstablished {
            provider_session_id,
        } => validate_event_provider_session_id(provider_session_id),
        AgentEvent::TextDelta { text } => (text.len() <= MAX_AGENT_TEXT_DELTA_BYTES)
            .then_some(())
            .ok_or(AgentError::OutputLimitExceeded),
        AgentEvent::ToolStarted { tool_name, label }
        | AgentEvent::ToolFinished {
            tool_name, label, ..
        } => {
            validate_compact_tool_event_text(tool_name)?;
            validate_compact_tool_event_text(label)
        }
        AgentEvent::PromptAccepted | AgentEvent::TurnCompleted | AgentEvent::TurnFailed { .. } => {
            Ok(())
        }
    }
}

fn validate_event_provider_session_id(value: &str) -> Result<(), AgentError> {
    if value.len() > MAX_PROVIDER_SESSION_ID_LENGTH {
        return Err(AgentError::OutputLimitExceeded);
    }
    if value.is_empty()
        || value != value.trim()
        || value.starts_with('-')
        || value.chars().any(char::is_control)
    {
        return Err(AgentError::OutputInvalid);
    }
    Ok(())
}

fn validate_compact_tool_event_text(value: &str) -> Result<(), AgentError> {
    if value.len() > MAX_COMPACT_TOOL_EVENT_TEXT_BYTES {
        return Err(AgentError::OutputLimitExceeded);
    }
    if value.trim().is_empty() || value.chars().any(char::is_control) {
        return Err(AgentError::OutputInvalid);
    }
    Ok(())
}

fn validate_and_reserve_agent_event(
    budget: &mut AgentEventBudget,
    event: &AgentEvent,
) -> Result<(), AgentError> {
    validate_agent_event(event)?;
    if budget.event_count >= MAX_AGENT_EVENTS_PER_TURN {
        return Err(AgentError::OutputLimitExceeded);
    }
    budget.event_count += 1;

    let before_prompt_accepted = !budget.prompt_accepted_emitted;
    if before_prompt_accepted && !matches!(event, AgentEvent::PromptAccepted) {
        if budget.pre_ack_event_count >= MAX_PRE_ACK_AGENT_EVENTS {
            return Err(AgentError::OutputLimitExceeded);
        }
        budget.pre_ack_event_count += 1;
    }

    match event {
        AgentEvent::PromptAccepted => {
            budget.prompt_accepted_emitted = true;
        }
        AgentEvent::TextDelta { text } => {
            reserve_count_and_bytes(
                &mut budget.text_delta_count,
                &mut budget.text_delta_bytes,
                text.len(),
                MAX_AGENT_TEXT_DELTAS_PER_TURN,
                MAX_AGENT_TEXT_DELTA_BYTES_PER_TURN,
            )?;
            if before_prompt_accepted {
                reserve_count_and_bytes(
                    &mut budget.pre_ack_text_delta_count,
                    &mut budget.pre_ack_text_delta_bytes,
                    text.len(),
                    MAX_PRE_ACK_TEXT_DELTAS,
                    MAX_PRE_ACK_TEXT_DELTA_BYTES,
                )?;
            }
        }
        AgentEvent::ToolStarted { .. } | AgentEvent::ToolFinished { .. } => {
            reserve_count(
                &mut budget.tool_lifecycle_count,
                MAX_AGENT_TOOL_LIFECYCLE_EVENTS_PER_TURN,
            )?;
            if before_prompt_accepted {
                reserve_count(
                    &mut budget.pre_ack_tool_lifecycle_count,
                    MAX_PRE_ACK_TOOL_LIFECYCLE_EVENTS,
                )?;
            }
        }
        AgentEvent::SessionEstablished { .. }
        | AgentEvent::TurnCompleted
        | AgentEvent::TurnFailed { .. } => {}
    }
    Ok(())
}

fn reserve_count(count: &mut usize, maximum: usize) -> Result<(), AgentError> {
    if *count >= maximum {
        return Err(AgentError::OutputLimitExceeded);
    }
    *count += 1;
    Ok(())
}

fn reserve_count_and_bytes(
    count: &mut usize,
    bytes: &mut usize,
    additional_bytes: usize,
    maximum_count: usize,
    maximum_bytes: usize,
) -> Result<(), AgentError> {
    if *count >= maximum_count || additional_bytes > maximum_bytes.saturating_sub(*bytes) {
        return Err(AgentError::OutputLimitExceeded);
    }
    *count += 1;
    *bytes += additional_bytes;
    Ok(())
}

/// A live provider process that can be stopped by the runtime which owns its turn.
///
/// The adapter creates this only after a fixed command has successfully spawned.
/// The runtime retains it in memory solely to make application shutdown cancel
/// and reap an active child; it never exposes a command, PID, or output.
pub trait ActiveAgentProcess: Send + Sync {
    fn terminate_and_reap<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}

/// Registers an adapter-owned process with the runtime that owns its worker.
///
/// A supervisor instance is scoped to one worker generation. A registration
/// that arrives after that worker was replaced or shut down is rejected, so a
/// stale adapter cannot attach a child to a newer session worker.
pub trait TurnProcessSupervisor: Send + Sync {
    fn register_active_process(
        &self,
        process: Arc<dyn ActiveAgentProcess>,
    ) -> ActiveProcessRegistration;
}

/// RAII removal for one active-process registration.
///
/// The runtime validates both the worker and process generation when this is
/// dropped. Consequently an old adapter completion cannot remove a newer
/// worker's process entry.
pub struct ActiveProcessRegistration {
    registered: bool,
    unregister: Option<Box<dyn FnOnce() + Send + 'static>>,
}

impl ActiveProcessRegistration {
    /// Creates a rejected registration for a worker that is no longer current.
    pub fn rejected() -> Self {
        Self {
            registered: false,
            unregister: None,
        }
    }

    /// Creates a live registration whose closure removes exactly its own entry.
    pub fn registered(unregister: impl FnOnce() + Send + 'static) -> Self {
        Self {
            registered: true,
            unregister: Some(Box::new(unregister)),
        }
    }

    /// Whether the runtime accepted ownership of the child process.
    pub const fn is_registered(&self) -> bool {
        self.registered
    }
}

impl Drop for ActiveProcessRegistration {
    fn drop(&mut self) {
        if let Some(unregister) = self.unregister.take() {
            unregister();
        }
    }
}

/// The safe, finite errors an adapter may return to the runtime.
///
/// No variant retains an operating-system error, executable path, provider
/// stderr, prompt, or command output. The runtime maps these values to the
/// existing durable [`AgentFailureCode`] categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentError {
    ProviderUnavailable,
    InvalidTurn,
    InvalidModel,
    InvalidWorkingDirectory,
    InvalidProviderSessionId,
    ProcessStartFailed,
    PromptWriteFailed,
    ProcessFailed,
    OutputInvalid,
    OutputLimitExceeded,
    SessionUnavailable,
    EventSinkClosed,
}

impl AgentError {
    /// Maps a runtime-only error to the finite failure category safe to persist.
    pub const fn failure_code(self) -> AgentFailureCode {
        match self {
            Self::ProviderUnavailable => AgentFailureCode::ProviderUnavailable,
            Self::SessionUnavailable => AgentFailureCode::SessionUnavailable,
            Self::ProcessStartFailed | Self::PromptWriteFailed | Self::ProcessFailed => {
                AgentFailureCode::ProcessFailed
            }
            Self::OutputInvalid => AgentFailureCode::OutputInvalid,
            Self::OutputLimitExceeded => AgentFailureCode::OutputLimitExceeded,
            Self::InvalidTurn
            | Self::InvalidModel
            | Self::InvalidWorkingDirectory
            | Self::InvalidProviderSessionId
            | Self::EventSinkClosed => AgentFailureCode::Internal,
        }
    }
}

/// The bounded terminal provider outcome a runtime needs to finalize one turn.
///
/// It is extracted only from a bounded `agent_message` JSONL item, never raw
/// stdout. The adapter recognizes the private no-reply protocol token here so
/// downstream code cannot accidentally persist it as a visible message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnResult {
    pub provider_session_id: Option<String>,
    pub outcome: TurnOutcome,
}

/// The only successful terminal provider outcomes Swack accepts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnOutcome {
    /// A bounded visible agent response that may become a channel message.
    VisibleText(String),
    /// The exact private marker authorizes optional silence.
    NoReply,
}

impl Default for TurnOutcome {
    fn default() -> Self {
        Self::VisibleText(String::new())
    }
}

/// Provider-neutral execution boundary used by the per-session runtime.
///
/// Implementations are object-safe so the runtime can substitute a fake in its
/// FIFO and state-transition tests without starting Codex.
pub trait CodingAgentAdapter: Send + Sync {
    fn run_turn<'a>(
        &'a self,
        session: &'a AgentSession,
        turn: PreparedDelivery,
        sink: AgentEventSink,
        process_supervisor: Arc<dyn TurnProcessSupervisor>,
    ) -> Pin<Box<dyn Future<Output = Result<TurnResult, AgentError>> + Send + 'a>>;
}

/// V1's only provider adapter.
///
/// The adapter retains a clone of launch-scoped [`AppState`], whose shared
/// locks preserve the availability result while preventing an executable path
/// from entering the Tauri or service surfaces.
#[derive(Clone)]
pub struct CodexAdapter {
    app_state: AppState,
    general_codex_working_directory: PathBuf,
}

impl CodexAdapter {
    /// Creates the adapter from Tauri's shared launch state and app-owned cwd.
    pub(crate) fn new(app_state: AppState, general_codex_working_directory: PathBuf) -> Self {
        Self {
            app_state,
            general_codex_working_directory,
        }
    }

    async fn command_spec(
        &self,
        session: &AgentSession,
        turn: &PreparedDelivery,
    ) -> Result<CodexCommandSpec, AgentError> {
        let executable = self
            .app_state
            .verified_codex_executable()
            .await
            .ok_or(AgentError::ProviderUnavailable)?;

        build_codex_command_spec(executable, session, turn)
    }

    async fn spawn_turn(
        &self,
        session: &AgentSession,
        turn: &PreparedDelivery,
    ) -> Result<Child, AgentError> {
        tracing::debug!(
            agent_session_id = %session.id,
            channel_id = %turn.channel.id,
            is_resume = session.provider_session_id.is_some(),
            has_working_directory = turn.channel.working_directory.is_some(),
            model = %turn.agent.model,
            "Spawning Codex turn"
        );
        let command_spec = self.command_spec(session, turn).await?;
        let mut command = command_spec.into_command();
        self.configure_child_process(&mut command, turn);

        command.spawn().map_err(|error| {
            tracing::debug!(
                agent_session_id = %session.id,
                error = %error,
                "Codex process spawn failed"
            );
            AgentError::ProcessStartFailed
        })
    }

    /// Applies fixed process configuration after command arguments are built.
    ///
    /// `codex exec resume` has no `--cd` option, so the process working
    /// directory carries the durable channel context for resumed turns. Fresh
    /// turns also use it as a defense-in-depth match for their `--cd` argument.
    fn configure_child_process(&self, command: &mut Command, turn: &PreparedDelivery) {
        let working_directory = turn
            .channel
            .working_directory
            .as_deref()
            .map(Path::new)
            .unwrap_or(&self.general_codex_working_directory);
        command.current_dir(working_directory);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
    }
}

impl CodingAgentAdapter for CodexAdapter {
    fn run_turn<'a>(
        &'a self,
        session: &'a AgentSession,
        turn: PreparedDelivery,
        sink: AgentEventSink,
        process_supervisor: Arc<dyn TurnProcessSupervisor>,
    ) -> Pin<Box<dyn Future<Output = Result<TurnResult, AgentError>> + Send + 'a>> {
        Box::pin(async move {
            let prompt = render_turn_prompt(session, &turn);
            let is_resumed_session = session.provider_session_id.is_some();
            let child = Arc::new(ManagedCodexChild::new(
                self.spawn_turn(session, &turn).await?,
            ));
            let registration = process_supervisor.register_active_process(child.clone());
            if !registration.is_registered() {
                child.terminate_and_reap().await;
                return Err(AgentError::ProcessFailed);
            }
            // Begin draining both output pipes before writing stdin. Codex can
            // report startup diagnostics before it has consumed the prompt;
            // delaying either drain could fill a pipe and deadlock the write.
            let Some((stdout, stderr)) = child.take_output_pipes().await else {
                child.terminate_and_reap().await;
                return Err(AgentError::ProcessFailed);
            };
            // Completion is deliberately retained by the stdout normalizer
            // until both readers and the process itself have succeeded.
            // The reader drains immediately, but waits before publishing its
            // first event so a fast Codex process cannot beat the durable
            // stdin acknowledgement below.
            let (prompt_accepted_sender, prompt_accepted_receiver) = watch::channel(false);
            let stdout_task = tokio::spawn(consume_codex_stdout(
                stdout,
                sink.clone(),
                is_resumed_session,
                prompt_accepted_receiver,
            ));
            let stderr_task = tokio::spawn(consume_codex_stderr(stderr, is_resumed_session));

            let Some(mut stdin) = child.take_stdin().await else {
                drop(prompt_accepted_sender);
                let stderr_diagnostic =
                    abort_child_and_join_readers(&child, stdout_task, stderr_task).await;
                stderr_diagnostic.log_failure_summary();
                return Err(
                    stderr_diagnostic.prefer_session_unavailable(AgentError::PromptWriteFailed)
                );
            };

            if let Err(error) = write_and_close_prompt(&mut stdin, &prompt).await {
                drop(stdin);
                drop(prompt_accepted_sender);
                let stderr_diagnostic =
                    abort_child_and_join_readers(&child, stdout_task, stderr_task).await;
                stderr_diagnostic.log_failure_summary();
                return Err(stderr_diagnostic.prefer_session_unavailable(error));
            }
            drop(stdin);
            if let Err(error) = sink.emit(AgentEvent::PromptAccepted) {
                drop(prompt_accepted_sender);
                let stderr_diagnostic =
                    abort_child_and_join_readers(&child, stdout_task, stderr_task).await;
                stderr_diagnostic.log_failure_summary();
                return Err(stderr_diagnostic.prefer_session_unavailable(error));
            }
            // Signal only after the acknowledgement has entered the same
            // bounded event queue that the runtime observes. This preserves
            // the protocol ordering even when Codex emits `thread.started`
            // before its stdin close has returned to this task.
            let _ = prompt_accepted_sender.send(true);

            let normalized_output = match await_reader_task(stdout_task).await {
                Ok(normalized_output) => normalized_output,
                Err(error) => {
                    tracing::debug!(
                        agent_session_id = %session.id,
                        error = ?error,
                        "Codex stdout normalization failed"
                    );
                    let stderr_diagnostic = abort_child_and_join_stderr(&child, stderr_task).await;
                    stderr_diagnostic.log_failure_summary();
                    return Err(stderr_diagnostic.prefer_session_unavailable(error));
                }
            };

            let stderr_diagnostic = match await_reader_task(stderr_task).await {
                Ok(stderr_diagnostic) => stderr_diagnostic,
                Err(error) => {
                    child.terminate_and_reap().await;
                    return Err(error);
                }
            };
            let process_succeeded = match child.wait_for_exit().await {
                Ok(process_succeeded) => process_succeeded,
                Err(_) => {
                    child.terminate_and_reap().await;
                    return Err(AgentError::ProcessFailed);
                }
            };
            tracing::debug!(
                agent_session_id = %session.id,
                process_succeeded,
                "Codex process exited"
            );
            finalize_turn_after_process_exit(
                normalized_output,
                stderr_diagnostic,
                process_succeeded,
                &sink,
            )
        })
    }
}

/// Renders the sole stdin prompt for one provider invocation.
///
/// A durable provider-session ID means Codex resumes an already bootstrapped
/// conversation. Every turn still begins with static participation guidance,
/// followed by fresh quoted delivery data. Clearing that ID during recovery
/// deliberately takes the new-session path and establishes the fixed bootstrap
/// before the same per-delivery guidance and durable activity.
fn render_turn_prompt(session: &AgentSession, turn: &PreparedDelivery) -> String {
    if session.provider_session_id.is_some() {
        render_delivery_envelope(turn)
    } else {
        format!(
            "{}\n{}",
            render_session_bootstrap(turn),
            render_delivery_envelope(turn)
        )
    }
}

/// A child whose ownership is shared safely between the adapter and runtime.
///
/// Pipe handles are detached under a short lock, while the process remains in
/// this object until it has been reaped. That lets runtime shutdown take the
/// same lock to kill and reap the exact active child instead of merely aborting
/// the worker task and hoping a detached process exits.
struct ManagedCodexChild {
    child: Mutex<Child>,
}

impl ManagedCodexChild {
    fn new(child: Child) -> Self {
        Self {
            child: Mutex::new(child),
        }
    }

    async fn take_output_pipes(&self) -> Option<(ChildStdout, ChildStderr)> {
        let mut child = self.child.lock().await;
        if child.stdout.is_none() || child.stderr.is_none() {
            return None;
        }
        Some((child.stdout.take()?, child.stderr.take()?))
    }

    async fn take_stdin(&self) -> Option<ChildStdin> {
        self.child.lock().await.stdin.take()
    }

    async fn wait_for_exit(&self) -> Result<bool, ()> {
        self.child
            .lock()
            .await
            .wait()
            .await
            .map(|status| status.success())
            .map_err(|_| ())
    }

    async fn terminate_and_reap(&self) {
        let mut child = self.child.lock().await;
        if child.try_wait().ok().flatten().is_none() {
            let _ = child.kill().await;
        }
        let _ = child.wait().await;
    }
}

impl ActiveAgentProcess for ManagedCodexChild {
    fn terminate_and_reap<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            self.terminate_and_reap().await;
        })
    }
}

/// Stops a child before joining both output readers, preventing either pipe
/// from holding the process open after a prompt-write failure.
async fn abort_child_and_join_readers(
    child: &ManagedCodexChild,
    stdout_task: tokio::task::JoinHandle<Result<NormalizedTurnOutput, AgentError>>,
    stderr_task: tokio::task::JoinHandle<Result<StderrDiagnostic, AgentError>>,
) -> StderrDiagnostic {
    child.terminate_and_reap().await;
    let _ = await_reader_task(stdout_task).await;
    await_reader_task(stderr_task).await.unwrap_or_default()
}

/// Stops a child before joining its remaining stderr reader after stdout has
/// already failed and stopped consuming input.
async fn abort_child_and_join_stderr(
    child: &ManagedCodexChild,
    stderr_task: tokio::task::JoinHandle<Result<StderrDiagnostic, AgentError>>,
) -> StderrDiagnostic {
    child.terminate_and_reap().await;
    await_reader_task(stderr_task).await.unwrap_or_default()
}

/// Reads Codex's stdout as a bounded JSONL stream and emits only normalized data.
///
/// The reader owns a fixed-size read buffer, one bounded line, and one bounded
/// terminal result. Raw lines are parsed and immediately discarded.
async fn consume_codex_stdout<R>(
    mut reader: R,
    sink: AgentEventSink,
    is_resumed_session: bool,
    mut prompt_accepted: watch::Receiver<bool>,
) -> Result<NormalizedTurnOutput, AgentError>
where
    R: AsyncRead + Unpin,
{
    let mut read_buffer = [0_u8; STDERR_READ_BUFFER_BYTES];
    let mut line = Vec::new();
    let mut total_bytes = 0_usize;
    let mut output = NormalizedTurnOutput::default();

    loop {
        let read = reader
            .read(&mut read_buffer)
            .await
            .map_err(|_| AgentError::ProcessFailed)?;
        if read == 0 {
            break;
        }

        for byte in &read_buffer[..read] {
            total_bytes = total_bytes.saturating_add(1);
            if total_bytes > MAX_STDOUT_TOTAL_BYTES {
                return Err(AgentError::OutputLimitExceeded);
            }

            if *byte == b'\n' {
                wait_for_prompt_acceptance(&mut prompt_accepted).await?;
                normalize_stdout_line(&line, &mut output, &sink, is_resumed_session)?;
                line.clear();
                continue;
            }

            if line.len() >= MAX_STDOUT_LINE_BYTES {
                return Err(AgentError::OutputLimitExceeded);
            }
            line.push(*byte);
        }
    }

    if !line.is_empty() {
        wait_for_prompt_acceptance(&mut prompt_accepted).await?;
        normalize_stdout_line(&line, &mut output, &sink, is_resumed_session)?;
    }

    Ok(output)
}

/// Holds streamed provider records until the runtime has acknowledged stdin.
///
/// The stdout task is already reading before this wait, so Codex diagnostics
/// cannot block prompt delivery. The wait occurs immediately before the first
/// line is normalized and emitted, which keeps `PromptAccepted` first in the
/// runtime event protocol without advancing a durable cursor before stdin
/// closes successfully.
async fn wait_for_prompt_acceptance(
    prompt_accepted: &mut watch::Receiver<bool>,
) -> Result<(), AgentError> {
    while !*prompt_accepted.borrow() {
        prompt_accepted
            .changed()
            .await
            .map_err(|_| AgentError::ProcessFailed)?;
    }
    Ok(())
}

/// Holds the only bounded data retained from parsed stdout for a successful turn.
#[derive(Default)]
struct NormalizedTurnOutput {
    provider_session_id: Option<String>,
    final_outcome: Option<TurnOutcome>,
    completed: bool,
}

impl NormalizedTurnOutput {
    fn into_turn_result(self) -> Result<TurnResult, AgentError> {
        if !self.completed {
            return Err(AgentError::OutputInvalid);
        }

        let Some(outcome) = self.final_outcome else {
            return Err(AgentError::OutputInvalid);
        };

        Ok(TurnResult {
            provider_session_id: self.provider_session_id,
            outcome,
        })
    }
}

/// Emits terminal completion only after every process success condition holds.
///
/// The stdout reader retains the parsed `turn.completed` state but does not
/// publish it. This final barrier runs only after stdout and stderr readers
/// have completed and after the child has been reaped, preventing a terminal
/// success event from contradicting malformed trailing JSONL or a nonzero
/// process exit.
fn finalize_turn_after_process_exit(
    output: NormalizedTurnOutput,
    stderr_diagnostic: StderrDiagnostic,
    process_succeeded: bool,
    sink: &AgentEventSink,
) -> Result<TurnResult, AgentError> {
    if !process_succeeded {
        stderr_diagnostic.log_failure_summary();
        return Err(stderr_diagnostic.failure_error());
    }
    if !output.completed {
        tracing::debug!("Codex stdout ended without a turn.completed event.");
    }

    let turn_result = output.into_turn_result()?;
    sink.emit(AgentEvent::TurnCompleted)?;
    Ok(turn_result)
}

/// Parses one complete JSONL line, dropping the parsed provider record after normalization.
fn normalize_stdout_line(
    line: &[u8],
    output: &mut NormalizedTurnOutput,
    sink: &AgentEventSink,
    is_resumed_session: bool,
) -> Result<(), AgentError> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.is_empty() {
        return Err(AgentError::OutputInvalid);
    }

    let event: serde_json::Value =
        serde_json::from_slice(line).map_err(|_| AgentError::OutputInvalid)?;
    normalize_codex_event(&event, output, sink, is_resumed_session)
}

/// Normalizes a known Codex JSONL event without retaining provider-only fields.
fn normalize_codex_event(
    event: &serde_json::Value,
    output: &mut NormalizedTurnOutput,
    sink: &AgentEventSink,
    is_resumed_session: bool,
) -> Result<(), AgentError> {
    let event_type = required_string(event, "type")?;

    match event_type {
        "thread.started" => {
            let provider_session_id = required_string(event, "thread_id")?;
            validate_provider_session_id(provider_session_id)
                .map_err(|_| AgentError::OutputInvalid)?;
            let provider_session_id = provider_session_id.to_owned();

            if let Some(existing) = &output.provider_session_id {
                if existing != &provider_session_id {
                    return Err(AgentError::OutputInvalid);
                }
                return Ok(());
            }

            sink.emit(AgentEvent::SessionEstablished {
                provider_session_id: provider_session_id.clone(),
            })?;
            output.provider_session_id = Some(provider_session_id);
        }
        "turn.started" => {}
        "turn.completed" => {
            validate_turn_completed_event(event)?;
            if output.completed {
                return Err(AgentError::OutputInvalid);
            }
            output.completed = true;
        }
        "turn.failed" | "error" => {
            let failure = codex_failure_from_event(event, event_type, is_resumed_session)?;
            sink.emit(AgentEvent::TurnFailed {
                failure_code: failure.failure_code(),
            })?;
            return Err(failure);
        }
        "item.started" => normalize_item_event(event, output, sink, ItemEventKind::Started)?,
        "item.completed" => normalize_item_event(event, output, sink, ItemEventKind::Completed)?,
        // Version 0.144.5 uses this for todo-list changes. It contains no
        // assistant text or durable lifecycle state that Swack needs.
        "item.updated" => normalize_item_event(event, output, sink, ItemEventKind::Updated)?,
        _ => tracing::debug!("Ignoring an unknown Codex JSONL event."),
    }

    Ok(())
}

/// Extracts a safe failure category without exposing a provider error message.
fn codex_failure_from_event(
    event: &serde_json::Value,
    event_type: &str,
    is_resumed_session: bool,
) -> Result<AgentError, AgentError> {
    let message = match event_type {
        "turn.failed" => event
            .get("error")
            .and_then(serde_json::Value::as_object)
            .and_then(|error| error.get("message"))
            .and_then(serde_json::Value::as_str)
            .ok_or(AgentError::OutputInvalid)?,
        "error" => required_string(event, "message")?,
        _ => return Err(AgentError::OutputInvalid),
    };

    Ok(
        if is_resumed_session && identifies_session_unavailable(message) {
            AgentError::SessionUnavailable
        } else {
            AgentError::ProcessFailed
        },
    )
}

/// The known item event variants emitted by `codex exec --json`.
#[derive(Clone, Copy)]
enum ItemEventKind {
    Started,
    Updated,
    Completed,
}

/// Validates a known item and forwards only the compact fields Swack uses.
///
/// Validation deliberately happens before normalization. That means a malformed
/// `item.updated` cannot be mistaken for a harmless future event, while an
/// entirely unknown item type remains forward-compatible and is ignored.
fn normalize_item_event(
    event: &serde_json::Value,
    output: &mut NormalizedTurnOutput,
    sink: &AgentEventSink,
    event_kind: ItemEventKind,
) -> Result<(), AgentError> {
    let item = required_object(event, "item")?;
    let item_type = required_object_string(item, "type")?;

    if matches!(event_kind, ItemEventKind::Updated) {
        // Updates are provider progress snapshots. Swack neither renders nor
        // persists them, and recent Codex versions may omit the terminal-only
        // fields from an in-progress agent-message update. Retain only the
        // universal identifier/type validation before dropping the snapshot.
        validate_item(item, event_kind)?;
        return Ok(());
    }

    validate_item(item, event_kind)?;

    if matches!(event_kind, ItemEventKind::Completed) && item_type == "agent_message" {
        let text = required_object_string(item, "text")?;
        if text.len() > MAX_AGENT_TEXT_DELTA_BYTES {
            return Err(AgentError::OutputLimitExceeded);
        }
        let text = text.to_owned();
        let outcome = if text == NO_REPLY_MARKER {
            // Optional silence is an exact private protocol token. It is never
            // a transient delta, so it cannot flash in the UI or enter a
            // transcript.
            TurnOutcome::NoReply
        } else {
            // Blank output is not an implicit silence outcome. A marker in
            // otherwise visible text is also invalid, rather than allowing a
            // private control token to leak into transient or durable output.
            if text.trim().is_empty() || text.contains(NO_REPLY_MARKER) {
                return Err(AgentError::OutputInvalid);
            }
            sink.emit(AgentEvent::TextDelta { text: text.clone() })?;
            TurnOutcome::VisibleText(text)
        };
        output.final_outcome = Some(outcome);
        return Ok(());
    }

    normalize_tool_item(item, sink, event_kind)
}

/// Maps known tool item types to static, safe labels and never forwards tool
/// input, command text, paths, arguments, results, or output fields.
fn normalize_tool_item(
    item: &serde_json::Map<String, serde_json::Value>,
    sink: &AgentEventSink,
    event_kind: ItemEventKind,
) -> Result<(), AgentError> {
    let item_type = required_object_string(item, "type")?;
    let Some((tool_name, label)) = compact_tool_details(item_type) else {
        return Ok(());
    };

    match event_kind {
        ItemEventKind::Started => {
            validate_started_tool_status(item_type, item)?;
            sink.emit(AgentEvent::ToolStarted {
                tool_name: tool_name.to_owned(),
                label: label.to_owned(),
            })
        }
        ItemEventKind::Completed => sink.emit(AgentEvent::ToolFinished {
            tool_name: tool_name.to_owned(),
            label: label.to_owned(),
            outcome: completed_tool_outcome(item_type, item)?,
        }),
        ItemEventKind::Updated => Ok(()),
    }
}

/// Returns a trusted compact tool name and label for each supported JSONL tool item.
fn compact_tool_details(item_type: &str) -> Option<(&'static str, &'static str)> {
    match item_type {
        "command_execution" => Some(("command", "Running command")),
        "file_change" => Some(("file_change", "Changing files")),
        "mcp_tool_call" => Some(("mcp_tool", "Calling MCP tool")),
        "collab_tool_call" => Some(("collaboration", "Running collaboration task")),
        "web_search" => Some(("web_search", "Searching the web")),
        _ => None,
    }
}

/// Requires the in-progress state the CLI emits when a stateful tool starts.
fn validate_started_tool_status(
    item_type: &str,
    item: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), AgentError> {
    if item_type == "web_search" {
        return Ok(());
    }

    matches!(required_object_string(item, "status")?, "in_progress")
        .then_some(())
        .ok_or(AgentError::OutputInvalid)
}

/// Converts only terminal provider tool statuses to finite lifecycle outcomes.
fn completed_tool_outcome(
    item_type: &str,
    item: &serde_json::Map<String, serde_json::Value>,
) -> Result<ToolOutcome, AgentError> {
    if item_type == "web_search" {
        return Ok(ToolOutcome::Completed);
    }

    match required_object_string(item, "status")? {
        "completed" => Ok(ToolOutcome::Completed),
        "failed" | "declined" => Ok(ToolOutcome::Failed),
        _ => Err(AgentError::OutputInvalid),
    }
}

/// Checks the required terminal usage record even though Swack does not retain it.
fn validate_turn_completed_event(event: &serde_json::Value) -> Result<(), AgentError> {
    let usage = required_object(event, "usage")?;
    for field in [
        "input_tokens",
        "cached_input_tokens",
        "output_tokens",
        "reasoning_output_tokens",
    ] {
        required_object_i64(usage, field)?;
    }
    Ok(())
}

/// Validates the v0.144.5 item shape without copying provider fields into a
/// normalized event. Unknown item types are intentionally ignored after their
/// universally required `id` and `type` are structurally checked.
fn validate_item(
    item: &serde_json::Map<String, serde_json::Value>,
    event_kind: ItemEventKind,
) -> Result<(), AgentError> {
    required_object_string(item, "id")?;
    let item_type = required_object_string(item, "type")?;

    match item_type {
        "agent_message" | "reasoning" if matches!(event_kind, ItemEventKind::Completed) => {
            required_object_string(item, "text")?;
        }
        "agent_message" | "reasoning" => optional_object_string(item, "text")?,
        "error" => {
            required_object_string(item, "message")?;
        }
        "command_execution" => {
            required_object_string(item, "command")?;
            required_object_string(item, "aggregated_output")?;
            optional_object_i64(item, "exit_code")?;
            require_enum(
                required_object_string(item, "status")?,
                &["in_progress", "completed", "failed", "declined"],
            )?;
        }
        "file_change" => {
            let changes = required_object_array(item, "changes")?;
            for change in changes {
                let change = change.as_object().ok_or(AgentError::OutputInvalid)?;
                required_object_string(change, "path")?;
                require_enum(
                    required_object_string(change, "kind")?,
                    &["add", "delete", "update"],
                )?;
            }
            require_enum(
                required_object_string(item, "status")?,
                &["in_progress", "completed", "failed"],
            )?;
        }
        "mcp_tool_call" => validate_mcp_tool_call_item(item)?,
        "collab_tool_call" => validate_collab_tool_call_item(item)?,
        "web_search" => validate_web_search_item(item)?,
        "todo_list" => {
            for todo in required_object_array(item, "items")? {
                let todo = todo.as_object().ok_or(AgentError::OutputInvalid)?;
                required_object_string(todo, "text")?;
                todo.get("completed")
                    .filter(|value| value.is_boolean())
                    .ok_or(AgentError::OutputInvalid)?;
            }
        }
        _ => {}
    }

    Ok(())
}

fn validate_mcp_tool_call_item(
    item: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), AgentError> {
    required_object_string(item, "server")?;
    required_object_string(item, "tool")?;
    require_enum(
        required_object_string(item, "status")?,
        &["in_progress", "completed", "failed"],
    )?;

    if let Some(result) = optional_object(item, "result")? {
        required_object_array(result, "content")?;
    }
    if let Some(error) = optional_object(item, "error")? {
        required_object_string(error, "message")?;
    }
    // `arguments` has `#[serde(default)]` in the CLI schema, so any valid JSON
    // value or an omitted field is structurally valid and intentionally unused.
    Ok(())
}

fn validate_collab_tool_call_item(
    item: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), AgentError> {
    require_enum(
        required_object_string(item, "tool")?,
        &["spawn_agent", "send_input", "wait", "close_agent"],
    )?;
    required_object_string(item, "sender_thread_id")?;
    for receiver_thread_id in required_object_array(item, "receiver_thread_ids")? {
        receiver_thread_id
            .as_str()
            .ok_or(AgentError::OutputInvalid)?;
    }
    optional_object_string(item, "prompt")?;

    let agent_states = required_object_object(item, "agents_states")?;
    for state in agent_states.values() {
        let state = state.as_object().ok_or(AgentError::OutputInvalid)?;
        require_enum(
            required_object_string(state, "status")?,
            &[
                "pending_init",
                "running",
                "interrupted",
                "completed",
                "errored",
                "shutdown",
                "not_found",
            ],
        )?;
        optional_object_string(state, "message")?;
    }
    require_enum(
        required_object_string(item, "status")?,
        &["in_progress", "completed", "failed"],
    )
}

fn validate_web_search_item(
    item: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), AgentError> {
    required_object_string(item, "id")?;
    required_object_string(item, "query")?;
    let action = required_object_object(item, "action")?;
    // `WebSearchAction` deliberately accepts future action tags as `Other`.
    // Its discriminator is still required to be a string in a JSON object.
    required_object_string(action, "type")?;
    Ok(())
}

fn require_enum(value: &str, allowed: &[&str]) -> Result<(), AgentError> {
    allowed
        .contains(&value)
        .then_some(())
        .ok_or(AgentError::OutputInvalid)
}

fn required_object<'a>(
    value: &'a serde_json::Value,
    key: &str,
) -> Result<&'a serde_json::Map<String, serde_json::Value>, AgentError> {
    value
        .get(key)
        .and_then(serde_json::Value::as_object)
        .ok_or(AgentError::OutputInvalid)
}

fn required_string<'a>(value: &'a serde_json::Value, key: &str) -> Result<&'a str, AgentError> {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .ok_or(AgentError::OutputInvalid)
}

fn required_object_string<'a>(
    value: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<&'a str, AgentError> {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .ok_or(AgentError::OutputInvalid)
}

fn required_object_i64(
    value: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<i64, AgentError> {
    value
        .get(key)
        .and_then(serde_json::Value::as_i64)
        .ok_or(AgentError::OutputInvalid)
}

fn required_object_array<'a>(
    value: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<&'a [serde_json::Value], AgentError> {
    value
        .get(key)
        .and_then(serde_json::Value::as_array)
        .map(Vec::as_slice)
        .ok_or(AgentError::OutputInvalid)
}

fn required_object_object<'a>(
    value: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<&'a serde_json::Map<String, serde_json::Value>, AgentError> {
    value
        .get(key)
        .and_then(serde_json::Value::as_object)
        .ok_or(AgentError::OutputInvalid)
}

/// Returns an absent or JSON-null optional object as `None`.
fn optional_object<'a>(
    value: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<Option<&'a serde_json::Map<String, serde_json::Value>>, AgentError> {
    match value.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => value.as_object().map(Some).ok_or(AgentError::OutputInvalid),
    }
}

fn optional_object_i64(
    value: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<(), AgentError> {
    match value.get(key) {
        None | Some(serde_json::Value::Null) => Ok(()),
        Some(value) if value.as_i64().is_some() => Ok(()),
        Some(_) => Err(AgentError::OutputInvalid),
    }
}

fn optional_object_string(
    value: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<(), AgentError> {
    match value.get(key) {
        None | Some(serde_json::Value::Null) => Ok(()),
        Some(value) if value.as_str().is_some() => Ok(()),
        Some(_) => Err(AgentError::OutputInvalid),
    }
}

/// Reads stderr without retaining it. The resulting diagnostic has fixed, redacted summaries only.
async fn consume_codex_stderr<R>(
    mut reader: R,
    is_resumed_session: bool,
) -> Result<StderrDiagnostic, AgentError>
where
    R: AsyncRead + Unpin,
{
    let mut read_buffer = [0_u8; STDERR_READ_BUFFER_BYTES];
    let mut diagnostic = StderrDiagnostic::default();
    let mut session_detector = SessionUnavailableDetector::default();

    loop {
        let read = reader
            .read(&mut read_buffer)
            .await
            .map_err(|_| AgentError::ProcessFailed)?;
        if read == 0 {
            break;
        }

        diagnostic.saw_output = true;
        session_detector.consume(&read_buffer[..read]);
    }

    session_detector.finish();
    diagnostic.session_unavailable = is_resumed_session && session_detector.session_unavailable;
    Ok(diagnostic)
}

/// A redacted, in-memory-only stderr observation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct StderrDiagnostic {
    saw_output: bool,
    session_unavailable: bool,
}

impl StderrDiagnostic {
    /// Returns a fixed safe summary, deliberately never a provider stderr excerpt.
    const fn summary(self) -> Option<&'static str> {
        if self.saw_output {
            Some("Codex wrote diagnostic output.")
        } else {
            None
        }
    }

    fn log_failure_summary(self) {
        if let Some(summary) = self.summary() {
            tracing::debug!(
                diagnostic_summary = summary,
                "Codex process wrote diagnostic output."
            );
        }
    }

    const fn failure_error(self) -> AgentError {
        if self.session_unavailable {
            AgentError::SessionUnavailable
        } else {
            AgentError::ProcessFailed
        }
    }

    const fn prefer_session_unavailable(self, fallback: AgentError) -> AgentError {
        if self.session_unavailable {
            AgentError::SessionUnavailable
        } else {
            fallback
        }
    }
}

/// Bounded scanner used only to recognize a missing saved session, thread, or
/// conversation in stderr. It never saves a normalized stderr tail, token, or
/// substring: the matcher retains only finite keyword and distance state.
#[derive(Debug, Default)]
struct SessionUnavailableDetector {
    token_matcher: KeywordMatcher,
    target_age: Option<u8>,
    unavailable_age: Option<u8>,
    pending_not_age: Option<u8>,
    pending_does_age: Option<u8>,
    pending_does_not_age: Option<u8>,
    pending_no_age: Option<u8>,
    session_unavailable: bool,
}

impl SessionUnavailableDetector {
    fn consume(&mut self, bytes: &[u8]) {
        if self.session_unavailable {
            return;
        }

        for byte in bytes {
            if byte.is_ascii_alphanumeric() {
                self.token_matcher.consume(*byte);
            } else if let Some(keyword) = self.token_matcher.finish_token() {
                self.observe(keyword);
            } else {
                self.observe(Keyword::Other);
            }

            if self.session_unavailable {
                return;
            }
        }
    }

    fn finish(&mut self) {
        if self.session_unavailable {
            return;
        }
        if let Some(keyword) = self.token_matcher.finish_token() {
            self.observe(keyword);
        }
    }

    fn observe(&mut self, keyword: Keyword) {
        advance_age(&mut self.target_age);
        advance_age(&mut self.unavailable_age);
        advance_age(&mut self.pending_not_age);
        advance_age(&mut self.pending_does_age);
        advance_age(&mut self.pending_does_not_age);
        advance_age(&mut self.pending_no_age);

        let unavailable = matches!(
            keyword,
            Keyword::Missing | Keyword::Unavailable | Keyword::Expired
        ) || (matches!(keyword, Keyword::Found)
            && self.pending_not_age.is_some())
            || (matches!(keyword, Keyword::Exist) && self.pending_does_not_age.is_some())
            || (matches!(keyword, Keyword::Such) && self.pending_no_age.is_some());

        if matches!(keyword, Keyword::Target) {
            self.target_age = Some(0);
            if self.unavailable_age.is_some() {
                self.session_unavailable = true;
            }
        }
        if unavailable {
            self.unavailable_age = Some(0);
            if self.target_age.is_some() {
                self.session_unavailable = true;
            }
        }

        self.pending_not_age = matches!(keyword, Keyword::Not).then_some(0);
        self.pending_does_not_age = matches!(keyword, Keyword::Not).then(|| {
            self.pending_does_age
                .unwrap_or(SESSION_UNAVAILABLE_TOKEN_GAP)
        });
        self.pending_does_age = matches!(keyword, Keyword::Does).then_some(0);
        self.pending_no_age = matches!(keyword, Keyword::No).then_some(0);
    }
}

/// Increments a bounded word-distance marker, clearing it once a phrase is too
/// far apart to describe the same saved-session failure.
fn advance_age(age: &mut Option<u8>) {
    *age = age.and_then(|value| {
        let next = value.saturating_add(1);
        (next <= SESSION_UNAVAILABLE_TOKEN_GAP).then_some(next)
    });
}

/// The only words the detector can identify. `Other` is deliberately the
/// default for every arbitrary provider token.
#[derive(Clone, Copy, Debug)]
enum Keyword {
    Target,
    Missing,
    Unavailable,
    Expired,
    Not,
    Found,
    Does,
    Exist,
    No,
    Such,
    Other,
}

const KEYWORD_LITERALS: &[(&str, Keyword)] = &[
    ("session", Keyword::Target),
    ("thread", Keyword::Target),
    ("conversation", Keyword::Target),
    ("missing", Keyword::Missing),
    ("unavailable", Keyword::Unavailable),
    ("expired", Keyword::Expired),
    ("not", Keyword::Not),
    ("found", Keyword::Found),
    ("does", Keyword::Does),
    ("exist", Keyword::Exist),
    ("no", Keyword::No),
    ("such", Keyword::Such),
];

/// Recognizes one fixed keyword without retaining the token currently being
/// scanned. The candidate bitset and length are independent of provider data.
#[derive(Debug)]
struct KeywordMatcher {
    candidates: u16,
    length: u8,
    active: bool,
}

impl Default for KeywordMatcher {
    fn default() -> Self {
        Self {
            candidates: (1_u16 << KEYWORD_LITERALS.len()) - 1,
            length: 0,
            active: false,
        }
    }
}

impl KeywordMatcher {
    fn consume(&mut self, byte: u8) {
        let byte = byte.to_ascii_lowercase();
        let mut candidates = 0_u16;
        for (index, (literal, _)) in KEYWORD_LITERALS.iter().enumerate() {
            let candidate = 1_u16 << index;
            if self.candidates & candidate != 0
                && literal.as_bytes().get(usize::from(self.length)) == Some(&byte)
            {
                candidates |= candidate;
            }
        }
        self.candidates = candidates;
        self.length = self.length.saturating_add(1);
        self.active = true;
    }

    fn finish_token(&mut self) -> Option<Keyword> {
        if !self.active {
            return None;
        }

        let mut keyword = Keyword::Other;
        for (index, (literal, value)) in KEYWORD_LITERALS.iter().enumerate() {
            let candidate = 1_u16 << index;
            if self.candidates & candidate != 0 && literal.len() == usize::from(self.length) {
                keyword = *value;
                break;
            }
        }
        *self = Self::default();
        Some(keyword)
    }
}

/// Identifies the finite provider condition that requires a new provider
/// session. Generic resume, authentication, or configuration failures lack a
/// nearby saved-session/thread/conversation absence pattern and remain process
/// failures.
fn identifies_session_unavailable(message: &str) -> bool {
    let mut detector = SessionUnavailableDetector::default();
    detector.consume(message.as_bytes());
    detector.finish();
    detector.session_unavailable
}

async fn await_reader_task<T>(
    task: tokio::task::JoinHandle<Result<T, AgentError>>,
) -> Result<T, AgentError> {
    task.await.map_err(|_| AgentError::ProcessFailed)?
}

/// The pre-spawn, fixed Codex process description.
///
/// This deliberately stores arguments independently from Tokio's opaque
/// [`Command`] representation, making the security-sensitive arrays directly
/// unit-testable without creating a child process.
#[derive(Debug)]
struct CodexCommandSpec {
    executable: VerifiedCodexExecutable,
    arguments: Vec<OsString>,
}

impl CodexCommandSpec {
    fn into_command(self) -> Command {
        let mut command = self.executable.new_command();
        command.args(self.arguments);
        command
    }

    #[cfg(test)]
    fn arguments(&self) -> &[OsString] {
        &self.arguments
    }
}

/// Builds the only Codex V1 command shapes after revalidating durable values.
///
/// New sessions use `exec`; persisted provider sessions use `exec resume`.
/// The prompt marker is fixed and the prompt itself is intentionally absent
/// from this function: it reaches Codex only through stdin.
fn build_codex_command_spec(
    executable: VerifiedCodexExecutable,
    session: &AgentSession,
    turn: &PreparedDelivery,
) -> Result<CodexCommandSpec, AgentError> {
    if session.id != turn.session_id {
        return Err(AgentError::InvalidTurn);
    }

    let model = validate_model(&turn.agent.model)?;
    let working_directory = turn
        .channel
        .working_directory
        .as_deref()
        .map(validate_canonical_working_directory)
        .transpose()?;
    let provider_session_id = session
        .provider_session_id
        .as_deref()
        .map(validate_provider_session_id)
        .transpose()?;

    let mut arguments = vec![
        OsString::from(CODEX_SANDBOX_ARGUMENT),
        OsString::from(CODEX_SANDBOX_MODE),
        OsString::from(CODEX_APPROVAL_ARGUMENT),
        OsString::from(CODEX_APPROVAL_MODE),
        OsString::from(CODEX_EXEC_ARGUMENT),
    ];

    if let Some(provider_session_id) = provider_session_id {
        arguments.push(OsString::from(CODEX_RESUME_ARGUMENT));
        // `codex exec resume` does not support `--cd`; `configure_child_process`
        // applies the same validated context as the process working directory.
        arguments.extend(turn_arguments(model, None));
        arguments.push(provider_session_id);
    } else {
        arguments.extend(turn_arguments(model, working_directory));
    }
    arguments.push(OsString::from(STDIN_PROMPT_ARGUMENT));

    Ok(CodexCommandSpec {
        executable,
        arguments,
    })
}

fn turn_arguments(model: String, working_directory: Option<PathBuf>) -> Vec<OsString> {
    let mut arguments = vec![
        OsString::from(CODEX_JSON_ARGUMENT),
        OsString::from(CODEX_MODEL_ARGUMENT),
        OsString::from(model),
        OsString::from(CODEX_SKIP_GIT_REPO_CHECK_ARGUMENT),
    ];
    if let Some(working_directory) = working_directory {
        arguments.push(OsString::from(CODEX_DIRECTORY_ARGUMENT));
        arguments.push(working_directory.into_os_string());
    }
    arguments
}

fn validate_model(value: &str) -> Result<String, AgentError> {
    if value.is_empty()
        || value.len() > MAX_MODEL_LENGTH
        || value != value.trim()
        || value.starts_with('-')
        || value.chars().any(char::is_control)
    {
        return Err(AgentError::InvalidModel);
    }

    Ok(value.to_owned())
}

fn validate_canonical_working_directory(value: &str) -> Result<PathBuf, AgentError> {
    let path = Path::new(value);
    if !path.is_absolute() {
        return Err(AgentError::InvalidWorkingDirectory);
    }

    let canonical_path =
        std::fs::canonicalize(path).map_err(|_| AgentError::InvalidWorkingDirectory)?;
    let metadata =
        std::fs::metadata(&canonical_path).map_err(|_| AgentError::InvalidWorkingDirectory)?;
    if !metadata.is_dir() || canonical_path != path {
        return Err(AgentError::InvalidWorkingDirectory);
    }

    Ok(canonical_path)
}

fn validate_provider_session_id(value: &str) -> Result<OsString, AgentError> {
    if value.is_empty()
        || value.len() > MAX_PROVIDER_SESSION_ID_LENGTH
        || value != value.trim()
        || value.starts_with('-')
        || value.chars().any(char::is_control)
    {
        return Err(AgentError::InvalidProviderSessionId);
    }

    Ok(OsString::from(value))
}

/// Writes exactly one prompt and explicitly closes stdin so Codex can begin.
async fn write_and_close_prompt<W>(writer: &mut W, prompt: &str) -> Result<(), AgentError>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    writer
        .write_all(prompt.as_bytes())
        .await
        .map_err(|_| AgentError::PromptWriteFailed)?;
    writer
        .shutdown()
        .await
        .map_err(|_| AgentError::PromptWriteFailed)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;
    use crate::{
        app_state::AppState,
        domain::{
            AgentSessionId, AgentSessionStatus, AgentUserId, ChannelId, DeliveryReason,
            DeliveryReasons, ParticipantDirectory, PreparedDeliveryActivity,
            PreparedDeliveryActivityRange, PreparedDeliveryAgent, PreparedDeliveryChannel,
            PreparedDeliveryMessage, PreparedDeliveryMessageAuthor, PreparedDeliveryMessageRange,
            Timestamp,
        },
        turn_context::render_prepared_delivery_prompt,
    };

    #[tokio::test]
    async fn new_turn_uses_the_exact_v1_argument_array_without_launching_a_process() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let working_directory = canonical_directory(temporary_directory.path());
        let app_state = available_app_state();
        let executable = app_state
            .verified_codex_executable()
            .await
            .expect("the test state should contain a verified executable");
        let session = session(None);
        let turn = turn(
            session.id,
            &working_directory,
            "prompt text must not be an argument",
        );

        let command_spec = build_codex_command_spec(executable, &session, &turn)
            .expect("validated durable values should build a command spec");

        assert_eq!(
            command_spec_arguments(&command_spec),
            vec![
                "--sandbox",
                "danger-full-access",
                "--ask-for-approval",
                "never",
                "exec",
                "--json",
                "--model",
                "gpt-5-codex",
                "--skip-git-repo-check",
                "--cd",
                working_directory.as_str(),
                "-",
            ]
        );
        assert_prompt_is_not_an_argument(&command_spec, &turn);
    }

    #[tokio::test]
    async fn resumed_turn_uses_the_exact_v1_argument_array_without_launching_a_process() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let working_directory = canonical_directory(temporary_directory.path());
        let app_state = available_app_state();
        let executable = app_state
            .verified_codex_executable()
            .await
            .expect("the test state should contain a verified executable");
        let session = session(Some("0197e716-6578-74a0-b1d1-17f5f961ed3a"));
        let turn = turn(session.id, &working_directory, "a private prompt payload");

        let command_spec = build_codex_command_spec(executable, &session, &turn)
            .expect("validated durable values should build a command spec");

        assert_eq!(
            command_spec_arguments(&command_spec),
            vec![
                "--sandbox",
                "danger-full-access",
                "--ask-for-approval",
                "never",
                "exec",
                "resume",
                "--json",
                "--model",
                "gpt-5-codex",
                "--skip-git-repo-check",
                "0197e716-6578-74a0-b1d1-17f5f961ed3a",
                "-",
            ]
        );
        assert_prompt_is_not_an_argument(&command_spec, &turn);
    }

    #[test]
    fn session_bootstrap_is_emitted_once_for_new_and_rebuilt_sessions() {
        let new_session = session(None);
        let resumed_session = session(Some("0197e716-6578-74a0-b1d1-17f5f961ed3a"));
        // Recovery clears only the provider-owned ID. It must therefore take
        // the same bootstrap path as a genuinely new provider session.
        let mut rebuilt_session = resumed_session.clone();
        rebuilt_session.provider_session_id = None;
        let mut turn = turn(
            new_session.id,
            "/workspace/project",
            "current channel activity",
        );
        turn.historical_message_range = PreparedDeliveryMessageRange {
            after_sequence: 0,
            first_message_seq: Some(1),
            last_message_seq: Some(1),
        };
        turn.historical_messages = vec![PreparedDeliveryMessage {
            sequence: 1,
            author: PreparedDeliveryMessageAuthor::LocalUser,
            text: "historical channel activity".to_owned(),
            addressed_agent_user_ids: Vec::new(),
        }];

        let fresh_prompt = render_turn_prompt(&new_session, &turn);
        let bootstrap = fresh_prompt
            .find("<swack-fixed-instructions>")
            .expect("a fresh provider session needs fixed Swack instructions");
        let persona = fresh_prompt
            .find("Review the change carefully.")
            .expect("a fresh provider session needs the private persona");
        let historical = fresh_prompt
            .find("historical channel activity")
            .expect("a rebuilt session retains quoted durable history");
        let current = fresh_prompt
            .find("current channel activity")
            .expect("a rebuilt session retains current quoted activity");
        assert!(bootstrap < persona && persona < historical && historical < current);
        assert!(fresh_prompt.contains(NO_REPLY_MARKER));
        assert!(fresh_prompt.contains("<swack-delivery-guidance>"));
        assert_eq!(
            fresh_prompt.matches("<swack-fixed-instructions>").count(),
            1,
            "a fresh provider prompt contains its fixed authority layer exactly once"
        );

        let rebuilt_prompt = render_turn_prompt(&rebuilt_session, &turn);
        assert_eq!(
            rebuilt_prompt, fresh_prompt,
            "a cleared saved-session ID rebuilds the same fixed provider context"
        );

        let resumed_prompt = render_turn_prompt(&resumed_session, &turn);
        assert!(resumed_prompt.contains("historical channel activity"));
        assert!(resumed_prompt.contains("current channel activity"));
        assert!(resumed_prompt.contains("<swack-delivery-guidance>"));
        assert!(resumed_prompt.contains("other agents ineligible to contribute"));
        assert!(!resumed_prompt.contains("<swack-fixed-instructions>"));
        assert!(!resumed_prompt.contains("Review the change carefully."));
        assert!(!resumed_prompt.contains(NO_REPLY_MARKER));
    }

    #[tokio::test]
    async fn turn_without_a_working_context_omits_the_cd_argument() {
        let app_state = available_app_state();
        let executable = app_state
            .verified_codex_executable()
            .await
            .expect("the test state should contain a verified executable");
        let session = session(None);
        let mut turn = turn(session.id, "/workspace/project", "general prompt");
        turn.channel.working_directory = None;

        let command_spec = build_codex_command_spec(executable, &session, &turn)
            .expect("a general direct message should not need a working directory");

        assert_eq!(
            command_spec_arguments(&command_spec),
            vec![
                "--sandbox",
                "danger-full-access",
                "--ask-for-approval",
                "never",
                "exec",
                "--json",
                "--model",
                "gpt-5-codex",
                "--skip-git-repo-check",
                "-",
            ]
        );
    }

    #[test]
    fn turn_without_a_working_context_uses_the_app_owned_general_directory() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let adapter = CodexAdapter::new(
            available_app_state(),
            temporary_directory.path().to_path_buf(),
        );
        let session = session(None);
        let mut turn = turn(session.id, "/workspace/project", "general prompt");
        turn.channel.working_directory = None;
        let mut command = Command::new("codex");

        adapter.configure_child_process(&mut command, &turn);

        assert_eq!(
            command.as_std().get_current_dir(),
            Some(temporary_directory.path()),
            "folderless direct messages must not inherit Swack's launch directory"
        );
    }

    #[test]
    fn resumed_turn_uses_the_validated_channel_context_as_its_process_directory() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let working_directory = canonical_directory(temporary_directory.path());
        let adapter = CodexAdapter::new(
            available_app_state(),
            PathBuf::from("/unused-general-codex-directory"),
        );
        let session = session(Some("0197e716-6578-74a0-b1d1-17f5f961ed3a"));
        let turn = turn(session.id, &working_directory, "general prompt");
        let mut command = Command::new("codex");

        adapter.configure_child_process(&mut command, &turn);

        assert_eq!(
            command.as_std().get_current_dir(),
            Some(Path::new(&working_directory)),
            "resumed turns use their channel context without an unsupported --cd argument"
        );
    }

    #[tokio::test]
    async fn command_spec_rejects_tampered_durable_values_before_process_creation() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let working_directory = canonical_directory(temporary_directory.path());
        let app_state = available_app_state();
        let executable = app_state
            .verified_codex_executable()
            .await
            .expect("the test state should contain a verified executable");
        let mut session = session(Some("provider-session"));
        let mut turn = turn(session.id, &working_directory, "prompt");

        turn.agent.model = "bad\nmodel".to_owned();
        assert_eq!(
            build_codex_command_spec(executable.clone(), &session, &turn).unwrap_err(),
            AgentError::InvalidModel
        );

        turn.agent.model = "--sandbox=read-only".to_owned();
        assert_eq!(
            build_codex_command_spec(executable.clone(), &session, &turn).unwrap_err(),
            AgentError::InvalidModel
        );

        turn.agent.model = "gpt-5-codex".to_owned();
        turn.channel.working_directory = Some("relative-directory".to_owned());
        assert_eq!(
            build_codex_command_spec(executable.clone(), &session, &turn).unwrap_err(),
            AgentError::InvalidWorkingDirectory
        );

        turn.channel.working_directory = Some(working_directory);
        session.provider_session_id = Some("bad\nprovider-session".to_owned());
        assert_eq!(
            build_codex_command_spec(executable.clone(), &session, &turn).unwrap_err(),
            AgentError::InvalidProviderSessionId
        );

        session.provider_session_id = Some("--dangerous-flag".to_owned());
        assert_eq!(
            build_codex_command_spec(executable, &session, &turn).unwrap_err(),
            AgentError::InvalidProviderSessionId
        );
    }

    #[tokio::test]
    async fn prompt_writer_closes_stdin_after_writing_without_starting_a_process() {
        let (mut writer, mut reader) = tokio::io::duplex(128);

        write_and_close_prompt(&mut writer, "stdin-only prompt")
            .await
            .expect("the in-memory stdin writer should accept and close the prompt");

        let mut received = String::new();
        reader
            .read_to_string(&mut received)
            .await
            .expect("the closed in-memory reader should finish");
        assert_eq!(received, "stdin-only prompt");
    }

    #[tokio::test]
    async fn fast_stdout_waits_for_prompt_acknowledgement_before_emitting_events() {
        let fixture = include_bytes!("../tests/fixtures/codex-jsonl/successful-turn.jsonl");
        let (mut writer, reader) = tokio::io::duplex(fixture.len().saturating_add(1));
        writer
            .write_all(fixture)
            .await
            .expect("the fixture writer should accept the JSONL records");
        writer
            .shutdown()
            .await
            .expect("the fixture writer should close");

        let (sink, mut receiver) = AgentEventSink::channel();
        let (prompt_accepted_sender, prompt_accepted_receiver) = watch::channel(false);
        let stdout_task = tokio::spawn(consume_codex_stdout(
            reader,
            sink,
            false,
            prompt_accepted_receiver,
        ));

        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), receiver.recv())
                .await
                .is_err(),
            "a fast provider must not publish before the durable prompt acknowledgement"
        );

        prompt_accepted_sender
            .send(true)
            .expect("the stdout task should still wait for acknowledgement");
        let output = stdout_task
            .await
            .expect("the stdout task should not panic")
            .expect("the valid fixture should normalize after acknowledgement");
        assert!(output.completed);
        assert!(
            matches!(
                receiver.recv().await,
                Some(AgentEvent::SessionEstablished { .. })
            ),
            "the first normalized provider event is released only after acknowledgement"
        );
    }

    #[tokio::test]
    async fn known_jsonl_fixture_extracts_only_bounded_safe_runtime_events() {
        let fixture = include_bytes!("../tests/fixtures/codex-jsonl/successful-turn.jsonl");
        let (result, events) = consume_jsonl_fixture(fixture, false).await;

        assert_eq!(
            result.expect("the known successful fixture should normalize"),
            TurnResult {
                provider_session_id: Some("0197e716-6578-74a0-b1d1-17f5f961ed3a".to_owned()),
                outcome: TurnOutcome::VisibleText("Implemented the requested change.".to_owned()),
            }
        );
        assert_eq!(
            events,
            vec![
                AgentEvent::SessionEstablished {
                    provider_session_id: "0197e716-6578-74a0-b1d1-17f5f961ed3a".to_owned(),
                },
                AgentEvent::ToolStarted {
                    tool_name: "command".to_owned(),
                    label: "Running command".to_owned(),
                },
                AgentEvent::ToolFinished {
                    tool_name: "command".to_owned(),
                    label: "Running command".to_owned(),
                    outcome: ToolOutcome::Completed,
                },
                AgentEvent::TextDelta {
                    text: "Implemented the requested change.".to_owned(),
                },
                AgentEvent::TurnCompleted,
            ]
        );

        let normalized = format!("{events:?}");
        assert!(!normalized.contains("aggregated_output"));
        assert!(!normalized.contains("<redacted>"));
    }

    #[tokio::test]
    async fn mapped_tool_fixture_uses_correct_start_and_terminal_statuses() {
        let fixture = include_bytes!("../tests/fixtures/codex-jsonl/mapped-tool-lifecycle.jsonl");
        let (result, events) = consume_jsonl_fixture(fixture, false).await;

        assert_eq!(result, Err(AgentError::OutputInvalid));
        assert_eq!(
            events,
            vec![
                AgentEvent::SessionEstablished {
                    provider_session_id: "0197e716-6578-74a0-b1d1-17f5f961ed3a".to_owned(),
                },
                AgentEvent::ToolStarted {
                    tool_name: "command".to_owned(),
                    label: "Running command".to_owned(),
                },
                AgentEvent::ToolFinished {
                    tool_name: "command".to_owned(),
                    label: "Running command".to_owned(),
                    outcome: ToolOutcome::Completed,
                },
                AgentEvent::ToolFinished {
                    tool_name: "file_change".to_owned(),
                    label: "Changing files".to_owned(),
                    outcome: ToolOutcome::Failed,
                },
                AgentEvent::ToolStarted {
                    tool_name: "mcp_tool".to_owned(),
                    label: "Calling MCP tool".to_owned(),
                },
                AgentEvent::ToolFinished {
                    tool_name: "mcp_tool".to_owned(),
                    label: "Calling MCP tool".to_owned(),
                    outcome: ToolOutcome::Completed,
                },
                AgentEvent::ToolStarted {
                    tool_name: "collaboration".to_owned(),
                    label: "Running collaboration task".to_owned(),
                },
                AgentEvent::ToolFinished {
                    tool_name: "collaboration".to_owned(),
                    label: "Running collaboration task".to_owned(),
                    outcome: ToolOutcome::Completed,
                },
                AgentEvent::ToolStarted {
                    tool_name: "web_search".to_owned(),
                    label: "Searching the web".to_owned(),
                },
                AgentEvent::ToolFinished {
                    tool_name: "web_search".to_owned(),
                    label: "Searching the web".to_owned(),
                    outcome: ToolOutcome::Completed,
                },
            ]
        );

        let normalized = format!("{events:?}");
        for provider_only_value in [
            "provider command is never forwarded",
            "provider output is never forwarded",
            "never-forwarded",
            "private query",
            "private-path",
        ] {
            assert!(!normalized.contains(provider_only_value));
        }
    }

    #[tokio::test]
    async fn unknown_well_formed_jsonl_events_do_not_fail_a_healthy_turn() {
        let fixture = include_bytes!("../tests/fixtures/codex-jsonl/unknown-event-tolerance.jsonl");
        let (result, events) = consume_jsonl_fixture(fixture, false).await;

        assert_eq!(
            result.expect("unknown events should be ignored"),
            TurnResult {
                provider_session_id: Some("0197e716-6578-74a0-b1d1-17f5f961ed3a".to_owned()),
                outcome: TurnOutcome::VisibleText("Healthy after an unknown event.".to_owned()),
            }
        );
        assert_eq!(events.len(), 3);
        assert!(matches!(events[2], AgentEvent::TurnCompleted));
    }

    #[tokio::test]
    async fn in_progress_agent_message_snapshots_without_text_are_ignored() {
        let fixture = br#"{"type":"thread.started","thread_id":"0197e716-6578-74a0-b1d1-17f5f961ed3a"}
{"type":"turn.started"}
{"type":"item.started","item":{"id":"item_0","type":"agent_message"}}
{"type":"item.updated","item":{"id":"item_0","type":"agent_message"}}
{"type":"item.completed","item":{"id":"item_0","type":"agent_message","text":"[[SWACK_NO_REPLY_4b78790c]]"}}
{"type":"turn.completed","usage":{"input_tokens":1,"cached_input_tokens":0,"output_tokens":1,"reasoning_output_tokens":0}}
"#;
        let (result, events) = consume_jsonl_fixture(fixture, false).await;

        assert_eq!(
            result.expect("progress snapshots must not invalidate a completed turn"),
            TurnResult {
                provider_session_id: Some("0197e716-6578-74a0-b1d1-17f5f961ed3a".to_owned()),
                outcome: TurnOutcome::NoReply,
            }
        );
        assert_eq!(
            events,
            vec![
                AgentEvent::SessionEstablished {
                    provider_session_id: "0197e716-6578-74a0-b1d1-17f5f961ed3a".to_owned(),
                },
                AgentEvent::TurnCompleted,
            ],
            "unrendered progress records must not produce transcript output"
        );
    }

    #[tokio::test]
    async fn blank_or_marker_bearing_final_text_is_rejected_without_a_delta() {
        for final_text in [
            String::new(),
            format!(" {NO_REPLY_MARKER}"),
            format!("{NO_REPLY_MARKER} "),
            format!("A visible reply must not contain {NO_REPLY_MARKER}."),
        ] {
            let final_item = serde_json::json!({
                "type": "item.completed",
                "item": {
                    "id": "item_0",
                    "type": "agent_message",
                    "text": final_text,
                },
            });
            let fixture = [
                "{\"type\":\"thread.started\",\"thread_id\":\"0197e716-6578-74a0-b1d1-17f5f961ed3a\"}",
                "{\"type\":\"turn.started\"}",
                &final_item.to_string(),
                "{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":1,\"cached_input_tokens\":0,\"output_tokens\":1,\"reasoning_output_tokens\":0}}",
            ]
            .join("\n");
            let (result, events) = consume_jsonl_fixture(fixture.as_bytes(), false).await;

            assert_eq!(result, Err(AgentError::OutputInvalid));
            assert!(
                events
                    .iter()
                    .all(|event| !matches!(event, AgentEvent::TextDelta { .. })),
                "invalid marker-like text must not reach the transient output stream"
            );
            assert!(
                !format!("{events:?}").contains(NO_REPLY_MARKER),
                "the private marker must not leak through a failed turn"
            );
        }
    }

    #[tokio::test]
    async fn malformed_jsonl_is_categorized_without_emitting_provider_data() {
        let (result, events) = consume_jsonl_fixture(b"{not-valid-json}\n", false).await;

        assert_eq!(result, Err(AgentError::OutputInvalid));
        assert!(events.is_empty());
    }

    #[tokio::test]
    async fn empty_stdout_with_failed_exit_is_a_process_failure() {
        let (sink, mut receiver) = AgentEventSink::channel();
        let output = consume_jsonl_output_fixture(b"", sink.clone(), false)
            .await
            .expect("empty stdout is finalized after process status is known");

        let result = finalize_turn_after_process_exit(
            output,
            StderrDiagnostic {
                saw_output: true,
                session_unavailable: false,
            },
            false,
            &sink,
        );

        assert_eq!(result, Err(AgentError::ProcessFailed));
        drop(sink);
        assert!(receiver.recv().await.is_none());
    }

    #[tokio::test]
    async fn completed_record_followed_by_malformed_jsonl_does_not_emit_completion() {
        let fixture =
            include_bytes!("../tests/fixtures/codex-jsonl/completed-then-malformed.jsonl");
        let (result, events) = consume_jsonl_fixture(fixture, false).await;

        assert_eq!(result, Err(AgentError::OutputInvalid));
        assert!(events.is_empty());
    }

    #[tokio::test]
    async fn completed_record_followed_by_provider_failure_does_not_emit_completion() {
        let fixture = include_bytes!("../tests/fixtures/codex-jsonl/completed-then-failed.jsonl");
        let (result, events) = consume_jsonl_fixture(fixture, false).await;

        assert_eq!(result, Err(AgentError::ProcessFailed));
        assert_eq!(
            events,
            vec![AgentEvent::TurnFailed {
                failure_code: AgentFailureCode::ProcessFailed,
            }]
        );
        assert!(!events
            .iter()
            .any(|event| matches!(event, AgentEvent::TurnCompleted)));
    }

    #[tokio::test]
    async fn completed_record_is_not_emitted_when_the_process_exits_nonzero() {
        let fixture = include_bytes!("../tests/fixtures/codex-jsonl/successful-turn.jsonl");
        let (sink, mut receiver) = AgentEventSink::channel();
        let output = consume_jsonl_output_fixture(fixture, sink.clone(), false)
            .await
            .expect("valid stdout should retain the terminal completion state");

        let result =
            finalize_turn_after_process_exit(output, StderrDiagnostic::default(), false, &sink);
        assert_eq!(result, Err(AgentError::ProcessFailed));

        drop(sink);
        let mut events = Vec::new();
        while let Some(event) = receiver.recv().await {
            events.push(event);
        }
        assert!(!events
            .iter()
            .any(|event| matches!(event, AgentEvent::TurnCompleted)));
    }

    #[tokio::test]
    async fn malformed_known_events_are_rejected_before_normalization() {
        for fixture in [
            include_bytes!("../tests/fixtures/codex-jsonl/malformed-known-command-status.jsonl")
                .as_slice(),
            include_bytes!("../tests/fixtures/codex-jsonl/malformed-known-completed-status.jsonl")
                .as_slice(),
            include_bytes!("../tests/fixtures/codex-jsonl/malformed-known-turn-usage.jsonl")
                .as_slice(),
        ] {
            let (result, events) = consume_jsonl_fixture(fixture, false).await;
            assert_eq!(result, Err(AgentError::OutputInvalid));
            assert!(events.is_empty());
        }
    }

    #[tokio::test]
    async fn oversized_jsonl_line_and_total_output_are_categorized() {
        let oversized_line = format!(
            "{{\"type\":\"future.event\",\"padding\":\"{}\"}}\n",
            "x".repeat(MAX_STDOUT_LINE_BYTES)
        );
        let (line_result, _) = consume_jsonl_fixture(oversized_line.as_bytes(), false).await;
        assert_eq!(line_result, Err(AgentError::OutputLimitExceeded));

        let oversized_total = "{\"type\":\"future.event\"}\n"
            .repeat((MAX_STDOUT_TOTAL_BYTES / "{\"type\":\"future.event\"}\n".len()) + 1);
        let (total_result, _) = consume_jsonl_fixture(oversized_total.as_bytes(), false).await;
        assert_eq!(total_result, Err(AgentError::OutputLimitExceeded));
    }

    #[tokio::test]
    async fn saved_session_resume_failure_is_dedicated_and_emits_only_its_category() {
        let fixture = include_bytes!("../tests/fixtures/codex-jsonl/session-unavailable.jsonl");
        let (result, events) = consume_jsonl_fixture(fixture, true).await;

        assert_eq!(result, Err(AgentError::SessionUnavailable));
        assert_eq!(
            events,
            vec![
                AgentEvent::SessionEstablished {
                    provider_session_id: "0197e716-6578-74a0-b1d1-17f5f961ed3a".to_owned(),
                },
                AgentEvent::TurnFailed {
                    failure_code: AgentFailureCode::SessionUnavailable,
                },
            ]
        );
    }

    #[tokio::test]
    async fn new_session_with_saved_session_absence_text_is_a_process_failure() {
        let fixture = include_bytes!("../tests/fixtures/codex-jsonl/session-unavailable.jsonl");
        let (result, events) = consume_jsonl_fixture(fixture, false).await;

        assert_eq!(result, Err(AgentError::ProcessFailed));
        assert_eq!(
            events,
            vec![
                AgentEvent::SessionEstablished {
                    provider_session_id: "0197e716-6578-74a0-b1d1-17f5f961ed3a".to_owned(),
                },
                AgentEvent::TurnFailed {
                    failure_code: AgentFailureCode::ProcessFailed,
                },
            ]
        );
    }

    #[tokio::test]
    async fn stderr_diagnostic_is_redacted_and_only_marks_resumed_session_unavailability() {
        let secret = ["synthetic", "secret", "value"].join("-");
        let stderr = format!(
            "token={secret}; could not resume saved session because the session was not found"
        );
        let resumed_diagnostic = consume_stderr_fixture(stderr.as_bytes(), true).await;
        let new_session_diagnostic = consume_stderr_fixture(stderr.as_bytes(), false).await;

        assert_eq!(
            resumed_diagnostic.summary(),
            Some("Codex wrote diagnostic output.")
        );
        assert_eq!(
            resumed_diagnostic.failure_error(),
            AgentError::SessionUnavailable
        );
        assert_eq!(
            new_session_diagnostic.failure_error(),
            AgentError::ProcessFailed
        );
        assert!(!format!("{resumed_diagnostic:?}").contains(&secret));
        assert!(!format!("{new_session_diagnostic:?}").contains(&secret));
    }

    #[test]
    fn session_unavailable_detector_matches_segmented_saved_session_absence_only() {
        let secret = "segmented-secret-that-must-not-be-retained";
        let mut detector = SessionUnavailableDetector::default();
        detector.consume(format!("token={secret}; could not resume saved se").as_bytes());
        detector.consume(b"ssion because the session was not found");
        detector.finish();

        assert!(detector.session_unavailable);
        assert!(!format!("{detector:?}").contains(secret));

        for generic_failure in [
            "could not resume because authentication failed",
            "resume failed due to an invalid configuration",
            "could not resume after the provider denied access",
            "the configuration is missing",
        ] {
            assert!(
                !identifies_session_unavailable(generic_failure),
                "generic failure was incorrectly treated as a missing saved session: {generic_failure}"
            );
        }
        assert!(identifies_session_unavailable(
            "saved conversation does not exist and cannot be resumed"
        ));
    }

    fn available_app_state() -> AppState {
        AppState::with_availability_for_testing(crate::domain::CodexAvailability::Available {
            version: "codex 1.0.0".to_owned(),
        })
    }

    fn session(provider_session_id: Option<&str>) -> AgentSession {
        let timestamp = Timestamp::now().expect("the test timestamp should be valid");
        AgentSession {
            id: AgentSessionId::new(),
            channel_id: ChannelId::new(),
            agent_user_id: AgentUserId::new(),
            provider_session_id: provider_session_id.map(str::to_owned),
            status: AgentSessionStatus::Running,
            last_delivered_message_seq: 4,
            last_processed_activity_seq: 4,
            last_completed_turn_seq: Some(3),
            created_at: timestamp.clone(),
            updated_at: timestamp,
        }
    }

    fn turn(
        session_id: AgentSessionId,
        working_directory: &str,
        prompt_text: &str,
    ) -> PreparedDelivery {
        PreparedDelivery {
            session_id,
            channel: PreparedDeliveryChannel {
                id: ChannelId::new(),
                name: "Project alpha".to_owned(),
                working_directory: Some(working_directory.to_owned()),
            },
            agent: PreparedDeliveryAgent {
                id: AgentUserId::new(),
                display_name: "Review agent".to_owned(),
                model: "gpt-5-codex".to_owned(),
                instructions: "Review the change carefully.".to_owned(),
            },
            delivery_through_seq: 5,
            delivery_reasons: DeliveryReasons::single(DeliveryReason::Messages),
            bootstrap_history_through_seq: None,
            historical_message_range: PreparedDeliveryMessageRange {
                after_sequence: 0,
                first_message_seq: None,
                last_message_seq: None,
            },
            delivered_activity_range: PreparedDeliveryActivityRange {
                after_sequence: 4,
                through_sequence: 5,
                first_activity_seq: Some(5),
                last_activity_seq: Some(5),
            },
            historical_messages: Vec::new(),
            delivered_activity: vec![PreparedDeliveryActivity::Message(PreparedDeliveryMessage {
                sequence: 5,
                author: PreparedDeliveryMessageAuthor::LocalUser,
                text: prompt_text.to_owned(),
                addressed_agent_user_ids: Vec::new(),
            })],
            participant_directory: ParticipantDirectory {
                version: 0,
                participants: Vec::new(),
            },
            is_direct_message: false,
            requires_visible_reply: false,
            consecutive_agent_message_count: 0,
        }
    }

    fn canonical_directory(path: &Path) -> String {
        std::fs::canonicalize(path)
            .expect("temporary directory should canonicalize")
            .to_string_lossy()
            .into_owned()
    }

    fn command_spec_arguments(command_spec: &CodexCommandSpec) -> Vec<&str> {
        command_spec
            .arguments()
            .iter()
            .map(|argument| argument.to_str().expect("test arguments should be UTF-8"))
            .collect()
    }

    fn assert_prompt_is_not_an_argument(
        command_spec: &CodexCommandSpec,
        delivery: &PreparedDelivery,
    ) {
        let prompt = render_prepared_delivery_prompt(delivery);
        let PreparedDeliveryActivity::Message(message) = &delivery.delivered_activity[0] else {
            panic!("test delivery must contain a message");
        };
        assert!(prompt.contains(&message.text));
        assert!(command_spec
            .arguments()
            .iter()
            .all(|argument| !argument.to_string_lossy().contains(&prompt)));
        assert!(command_spec
            .arguments()
            .iter()
            .all(|argument| !argument.to_string_lossy().contains(&message.text)));
        assert!(command_spec
            .arguments()
            .iter()
            .all(|argument| !argument.to_string_lossy().contains(NO_REPLY_MARKER)));
    }

    async fn consume_jsonl_fixture(
        input: &[u8],
        is_resumed_session: bool,
    ) -> (Result<TurnResult, AgentError>, Vec<AgentEvent>) {
        let (sink, mut receiver) = AgentEventSink::channel();
        let output = consume_jsonl_output_fixture(input, sink.clone(), is_resumed_session).await;
        let result = output.and_then(|output| {
            finalize_turn_after_process_exit(output, StderrDiagnostic::default(), true, &sink)
        });
        drop(sink);
        let mut events = Vec::new();
        while let Some(event) = receiver.recv().await {
            events.push(event);
        }
        (result, events)
    }

    async fn consume_jsonl_output_fixture(
        input: &[u8],
        sink: AgentEventSink,
        is_resumed_session: bool,
    ) -> Result<NormalizedTurnOutput, AgentError> {
        let (mut writer, reader) = tokio::io::duplex(input.len().saturating_add(1));
        writer
            .write_all(input)
            .await
            .expect("the in-memory fixture writer should accept the fixture");
        writer
            .shutdown()
            .await
            .expect("the in-memory fixture writer should close");

        let (_prompt_accepted_sender, prompt_accepted_receiver) = watch::channel(true);
        consume_codex_stdout(reader, sink, is_resumed_session, prompt_accepted_receiver).await
    }

    async fn consume_stderr_fixture(input: &[u8], is_resumed_session: bool) -> StderrDiagnostic {
        let (mut writer, reader) = tokio::io::duplex(input.len().saturating_add(1));
        writer
            .write_all(input)
            .await
            .expect("the in-memory stderr writer should accept the fixture");
        writer
            .shutdown()
            .await
            .expect("the in-memory stderr writer should close");

        consume_codex_stderr(reader, is_resumed_session)
            .await
            .expect("the in-memory stderr reader should succeed")
    }
}
