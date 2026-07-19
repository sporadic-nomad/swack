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
};

use tokio::{
    io::AsyncWriteExt,
    process::{Child, Command},
    sync::mpsc,
};

use crate::{
    app_state::{AppState, VerifiedCodexExecutable},
    domain::{AgentFailureCode, AgentSession, PreparedTurn, ToolOutcome},
    turn_context::render_prepared_turn_prompt,
};

const CODEX_SANDBOX_ARGUMENT: &str = "--sandbox";
const CODEX_SANDBOX_MODE: &str = "danger-full-access";
const CODEX_APPROVAL_ARGUMENT: &str = "--ask-for-approval";
const CODEX_APPROVAL_MODE: &str = "never";
const CODEX_EXEC_ARGUMENT: &str = "exec";
const CODEX_RESUME_ARGUMENT: &str = "resume";
const CODEX_JSON_ARGUMENT: &str = "--json";
const CODEX_MODEL_ARGUMENT: &str = "--model";
const CODEX_DIRECTORY_ARGUMENT: &str = "--cd";
const STDIN_PROMPT_ARGUMENT: &str = "-";
const MAX_MODEL_LENGTH: usize = 256;
const MAX_PROVIDER_SESSION_ID_LENGTH: usize = 512;

/// The provider-neutral stream records an adapter can publish while a turn runs.
///
/// Task 018 maps bounded Codex JSONL records to these variants. Their typed
/// form keeps provider stdout out of service and frontend boundaries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentEvent {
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
}

/// The typed sender for live adapter events.
///
/// The runtime owns the receiving side and decides which normalized records
/// become transient output or durable lifecycle events. Closing the receiver
/// is an internal runtime failure, never a provider diagnostic.
#[derive(Clone, Debug)]
pub struct AgentEventSink {
    sender: mpsc::UnboundedSender<AgentEvent>,
}

impl AgentEventSink {
    /// Creates an in-memory typed adapter-event channel for one running turn.
    pub fn channel() -> (Self, mpsc::UnboundedReceiver<AgentEvent>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (Self { sender }, receiver)
    }

    /// Delivers one normalized event to the owning runtime.
    pub fn emit(&self, event: AgentEvent) -> Result<(), AgentError> {
        self.sender
            .send(event)
            .map_err(|_| AgentError::EventSinkClosed)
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

/// The terminal provider data a runtime needs to finalize one successful turn.
///
/// The fixed process boundary returns an empty value until task 018 adds the
/// bounded JSONL normalizer that extracts the final response and provider
/// session identifier.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnResult {
    pub provider_session_id: Option<String>,
    pub final_text: String,
}

/// Provider-neutral execution boundary used by the per-session runtime.
///
/// Implementations are object-safe so the runtime can substitute a fake in its
/// FIFO and state-transition tests without starting Codex.
pub trait CodingAgentAdapter: Send + Sync {
    fn run_turn<'a>(
        &'a self,
        session: &'a AgentSession,
        turn: PreparedTurn,
        sink: AgentEventSink,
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
}

impl CodexAdapter {
    /// Creates the adapter from the same shared launch state managed by Tauri.
    pub(crate) fn new(app_state: AppState) -> Self {
        Self { app_state }
    }

    async fn command_spec(
        &self,
        session: &AgentSession,
        turn: &PreparedTurn,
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
        turn: &PreparedTurn,
    ) -> Result<Child, AgentError> {
        let command_spec = self.command_spec(session, turn).await?;
        let mut command = command_spec.into_command();
        command
            .stdin(Stdio::piped())
            // Task 018 replaces these null sinks with bounded, separately
            // parsed stdout/stderr pipes before runtime dispatch is enabled.
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        command.spawn().map_err(|_| AgentError::ProcessStartFailed)
    }
}

impl CodingAgentAdapter for CodexAdapter {
    fn run_turn<'a>(
        &'a self,
        session: &'a AgentSession,
        turn: PreparedTurn,
        _sink: AgentEventSink,
    ) -> Pin<Box<dyn Future<Output = Result<TurnResult, AgentError>> + Send + 'a>> {
        Box::pin(async move {
            let prompt = render_prepared_turn_prompt(&turn);
            let mut child = self.spawn_turn(session, &turn).await?;
            let Some(mut stdin) = child.stdin.take() else {
                return Err(AgentError::PromptWriteFailed);
            };

            if let Err(error) = write_and_close_prompt(&mut stdin, &prompt).await {
                let _ = child.kill().await;
                return Err(error);
            }
            drop(stdin);

            let exit_status = child.wait().await.map_err(|_| AgentError::ProcessFailed)?;
            if !exit_status.success() {
                return Err(AgentError::ProcessFailed);
            }

            Ok(TurnResult::default())
        })
    }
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
    turn: &PreparedTurn,
) -> Result<CodexCommandSpec, AgentError> {
    if session.id != turn.session_id {
        return Err(AgentError::InvalidTurn);
    }

    let model = validate_model(&turn.agent.model)?;
    let working_directory = validate_canonical_working_directory(&turn.channel.working_directory)?;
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
        arguments.extend(turn_arguments(model, working_directory));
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

fn turn_arguments(model: String, working_directory: PathBuf) -> [OsString; 5] {
    [
        OsString::from(CODEX_JSON_ARGUMENT),
        OsString::from(CODEX_MODEL_ARGUMENT),
        OsString::from(model),
        OsString::from(CODEX_DIRECTORY_ARGUMENT),
        working_directory.into_os_string(),
    ]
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

    use tokio::io::AsyncReadExt;

    use super::*;
    use crate::{
        app_state::AppState,
        domain::{
            AgentSessionId, AgentSessionStatus, AgentUserId, ChannelId, PreparedTurnAgent,
            PreparedTurnChannel, PreparedTurnMessage, PreparedTurnMessageAuthor,
            PreparedTurnMessageRange, Timestamp,
        },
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
                "--cd",
                working_directory.as_str(),
                "0197e716-6578-74a0-b1d1-17f5f961ed3a",
                "-",
            ]
        );
        assert_prompt_is_not_an_argument(&command_spec, &turn);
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
        turn.channel.working_directory = "relative-directory".to_owned();
        assert_eq!(
            build_codex_command_spec(executable.clone(), &session, &turn).unwrap_err(),
            AgentError::InvalidWorkingDirectory
        );

        turn.channel.working_directory = working_directory;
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
            last_delivered_seq: 4,
            last_completed_turn_seq: Some(3),
            created_at: timestamp.clone(),
            updated_at: timestamp,
        }
    }

    fn turn(
        session_id: AgentSessionId,
        working_directory: &str,
        prompt_text: &str,
    ) -> PreparedTurn {
        PreparedTurn {
            session_id,
            channel: PreparedTurnChannel {
                id: ChannelId::new(),
                name: "Project alpha".to_owned(),
                working_directory: working_directory.to_owned(),
            },
            agent: PreparedTurnAgent {
                id: AgentUserId::new(),
                display_name: "Review agent".to_owned(),
                model: "gpt-5-codex".to_owned(),
                instructions: "Review the change carefully.".to_owned(),
            },
            trigger_event_seq: 5,
            message_range: PreparedTurnMessageRange {
                after_sequence: 4,
                first_message_seq: Some(5),
                last_message_seq: Some(5),
            },
            highest_delivered_seq: Some(5),
            messages: vec![PreparedTurnMessage {
                sequence: 5,
                author: PreparedTurnMessageAuthor::LocalUser,
                text: prompt_text.to_owned(),
            }],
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

    fn assert_prompt_is_not_an_argument(command_spec: &CodexCommandSpec, turn: &PreparedTurn) {
        let prompt = render_prepared_turn_prompt(turn);
        assert!(prompt.contains(&turn.messages[0].text));
        assert!(command_spec
            .arguments()
            .iter()
            .all(|argument| !argument.to_string_lossy().contains(&prompt)));
        assert!(command_spec
            .arguments()
            .iter()
            .all(|argument| !argument.to_string_lossy().contains(&turn.messages[0].text)));
    }
}
