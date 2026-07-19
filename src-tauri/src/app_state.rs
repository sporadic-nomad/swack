//! Shared Tauri-managed state, including launch-scoped Codex availability.

use std::{
    ffi::OsString,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
    sync::{Mutex, RwLock},
    time::timeout,
};

use crate::domain::{
    AppError, AppResult, CodexAvailability, CodexUnavailableReason, GetCodexAvailabilityRequest,
    GetCodexAvailabilityResponse, RecheckCodexAvailabilityRequest,
    RecheckCodexAvailabilityResponse,
};

const CODEX_EXECUTABLE_NAME: &str = "codex";
const CODEX_VERSION_ARGUMENT: &str = "--version";
const MAX_VERSION_OUTPUT_BYTES: usize = 160;
const CODEX_VERSION_CHECK_TIMEOUT: Duration = Duration::from_secs(3);

/// A future returned by a launch-scoped Codex availability checker.
type AvailabilityCheckFuture<'a> =
    Pin<Box<dyn Future<Output = AvailabilityCheckResult> + Send + 'a>>;

/// The result of the fixed Codex discovery and version check.
type AvailabilityCheckResult = Result<ResolvedCodex, CodexUnavailableReason>;

/// The private process details retained for a verified local Codex installation.
///
/// This value is deliberately separate from the frontend DTO. The executable
/// path is never serialized, persisted, or accepted from a Tauri command.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedCodex {
    canonical_path: PathBuf,
    version: String,
}

impl ResolvedCodex {
    fn new(canonical_path: PathBuf, version: String) -> Self {
        Self {
            canonical_path,
            version,
        }
    }

    fn snapshot(&self) -> CodexAvailability {
        CodexAvailability::Available {
            version: self.version.clone(),
        }
    }
}

/// A fixed Codex availability check that can be replaced by a deterministic
/// in-process checker in tests. It receives no executable path or arguments.
trait CodexAvailabilityChecker: Send + Sync {
    fn check(&self) -> AvailabilityCheckFuture<'_>;
}

/// Checks the literal `codex` executable using the PATH inherited at launch.
///
/// Capturing PATH here ensures a later recheck cannot be redirected by UI input
/// or by an arbitrary executable path. It always invokes only `--version`.
#[derive(Clone, Debug)]
struct ProcessCodexAvailabilityChecker {
    launch_path: Option<OsString>,
    timeout: Duration,
}

impl ProcessCodexAvailabilityChecker {
    fn from_launch_environment() -> Self {
        Self {
            launch_path: std::env::var_os("PATH"),
            timeout: CODEX_VERSION_CHECK_TIMEOUT,
        }
    }

    fn discover_codex(&self) -> Option<PathBuf> {
        let launch_path = self.launch_path.as_ref()?;

        for directory in std::env::split_paths(launch_path) {
            for executable_name in codex_executable_names() {
                let candidate = directory.join(executable_name);
                if !is_runnable_file(&candidate) {
                    continue;
                }

                if let Ok(canonical_path) = std::fs::canonicalize(candidate) {
                    if is_runnable_file(&canonical_path) {
                        return Some(canonical_path);
                    }
                }
            }
        }

        None
    }
}

impl CodexAvailabilityChecker for ProcessCodexAvailabilityChecker {
    fn check(&self) -> AvailabilityCheckFuture<'_> {
        Box::pin(async move {
            let canonical_path = self
                .discover_codex()
                .ok_or(CodexUnavailableReason::NotFound)?;
            let version = run_fixed_version_check(&canonical_path, self.timeout).await?;

            Ok(ResolvedCodex::new(canonical_path, version))
        })
    }
}

/// An opaque executable handle created only by a successful AppState check.
///
/// The canonical path remains private to this module. Provider adapters can
/// create a Tokio command from this handle, but no command handler or service
/// can supply a replacement executable path.
#[derive(Clone, Debug)]
pub(crate) struct VerifiedCodexExecutable {
    canonical_path: PathBuf,
}

impl VerifiedCodexExecutable {
    fn from_resolved(resolved_codex: &ResolvedCodex) -> Self {
        Self {
            canonical_path: resolved_codex.canonical_path.clone(),
        }
    }

    /// Creates a command for the already-verified local executable.
    ///
    /// Arguments are deliberately not accepted here. The Codex adapter owns
    /// the fixed V1 argument arrays.
    pub(crate) fn new_command(&self) -> Command {
        Command::new(&self.canonical_path)
    }
}

/// Shared state for launch-scoped provider availability.
///
/// Durable data is intentionally absent from this type: an unavailable Codex
/// executable affects only future mutable or dispatching work, never transcript
/// and list reads from SQLite.
#[derive(Clone)]
pub struct AppState {
    checker: Arc<dyn CodexAvailabilityChecker>,
    availability: Arc<RwLock<AvailabilityState>>,
    recheck_lock: Arc<Mutex<()>>,
}

#[derive(Clone, Debug)]
enum AvailabilityState {
    Available(ResolvedCodex),
    Unavailable(CodexUnavailableReason),
}

impl AvailabilityState {
    fn from_check_result(result: AvailabilityCheckResult) -> Self {
        match result {
            Ok(resolved_codex) => Self::Available(resolved_codex),
            Err(reason) => Self::Unavailable(reason),
        }
    }

    fn snapshot(&self) -> CodexAvailability {
        match self {
            Self::Available(resolved_codex) => resolved_codex.snapshot(),
            Self::Unavailable(reason) => CodexAvailability::Unavailable { reason: *reason },
        }
    }
}

impl AppState {
    /// Runs the fixed startup check using the process PATH captured at launch.
    ///
    /// Availability failure is expected and never prevents the desktop
    /// application or its already-opened durable database from starting.
    pub async fn initialize() -> Self {
        Self::with_checker(Arc::new(
            ProcessCodexAvailabilityChecker::from_launch_environment(),
        ))
        .await
    }

    async fn with_checker(checker: Arc<dyn CodexAvailabilityChecker>) -> Self {
        let initial_state = AvailabilityState::from_check_result(checker.check().await);
        if let AvailabilityState::Unavailable(reason) = initial_state {
            tracing::warn!(
                ?reason,
                "Codex is unavailable; Swack is running in read-only mode"
            );
        }

        Self {
            checker,
            availability: Arc::new(RwLock::new(initial_state)),
            recheck_lock: Arc::new(Mutex::new(())),
        }
    }

    /// Returns the current frontend-safe availability DTO without rerunning a process.
    pub async fn snapshot(&self) -> CodexAvailability {
        self.availability.read().await.snapshot()
    }

    /// Serves the typed frontend request for the current availability snapshot.
    ///
    /// This does not rerun the checker. The empty request type intentionally
    /// leaves no surface for a frontend-provided executable path or arguments.
    pub async fn get_codex_availability(
        &self,
        _request: GetCodexAvailabilityRequest,
    ) -> AppResult<GetCodexAvailabilityResponse> {
        Ok(GetCodexAvailabilityResponse {
            availability: self.snapshot().await,
        })
    }

    /// Reruns the same fixed launch-PATH discovery and version check.
    ///
    /// Rechecks are serialized so an older slow result cannot overwrite a newer
    /// check. The operation changes only this in-memory availability state.
    pub async fn recheck(&self) -> CodexAvailability {
        let _recheck_guard = self.recheck_lock.lock().await;
        let next_state = AvailabilityState::from_check_result(self.checker.check().await);
        let snapshot = next_state.snapshot();

        if let AvailabilityState::Unavailable(reason) = next_state {
            tracing::warn!(?reason, "Codex availability recheck failed");
        }

        *self.availability.write().await = next_state;
        snapshot
    }

    /// Reruns the fixed availability check for a typed frontend request.
    ///
    /// Like [`Self::recheck`], this updates only launch-scoped, in-memory
    /// state. It never accepts a process path or changes durable records.
    pub async fn recheck_codex_availability(
        &self,
        _request: RecheckCodexAvailabilityRequest,
    ) -> AppResult<RecheckCodexAvailabilityResponse> {
        Ok(RecheckCodexAvailabilityResponse {
            availability: self.recheck().await,
        })
    }

    /// Rejects mutable or dispatching work while retaining all read operations.
    pub async fn gate_mutating_operation(&self) -> AppResult<()> {
        match &*self.availability.read().await {
            AvailabilityState::Available(_) => Ok(()),
            AvailabilityState::Unavailable(_) => Err(AppError::unavailable()),
        }
    }

    /// Returns the launch-scoped executable handle for an internal provider adapter.
    ///
    /// This clones a handle only while the latest availability check is
    /// available. It intentionally exposes neither a path string nor a
    /// frontend-callable way to construct a handle.
    pub(crate) async fn verified_codex_executable(&self) -> Option<VerifiedCodexExecutable> {
        match &*self.availability.read().await {
            AvailabilityState::Available(resolved_codex) => {
                Some(VerifiedCodexExecutable::from_resolved(resolved_codex))
            }
            AvailabilityState::Unavailable(_) => None,
        }
    }

    /// Creates deterministic availability state for in-crate service tests.
    #[cfg(test)]
    pub(crate) fn with_availability_for_testing(availability: CodexAvailability) -> Self {
        let availability = match availability {
            CodexAvailability::Available { version } => AvailabilityState::Available(
                ResolvedCodex::new(PathBuf::from("/test/codex"), version),
            ),
            CodexAvailability::Unavailable { reason } => AvailabilityState::Unavailable(reason),
        };

        Self {
            checker: Arc::new(ProcessCodexAvailabilityChecker::from_launch_environment()),
            availability: Arc::new(RwLock::new(availability)),
            recheck_lock: Arc::new(Mutex::new(())),
        }
    }
}

fn codex_executable_names() -> &'static [&'static str] {
    #[cfg(windows)]
    {
        &["codex.exe"]
    }

    #[cfg(not(windows))]
    {
        &[CODEX_EXECUTABLE_NAME]
    }
}

fn is_runnable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };

    if !metadata.is_file() {
        return false;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        metadata.permissions().mode() & 0o111 != 0
    }

    #[cfg(not(unix))]
    {
        true
    }
}

async fn run_fixed_version_check(
    canonical_path: &Path,
    version_timeout: Duration,
) -> Result<String, CodexUnavailableReason> {
    let mut command = Command::new(canonical_path);
    command
        .arg(CODEX_VERSION_ARGUMENT)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    let mut child = command
        .spawn()
        .map_err(|_| CodexUnavailableReason::VersionCheckFailed)?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or(CodexUnavailableReason::VersionCheckFailed)?;

    let check_result = timeout(version_timeout, async {
        let mut output = Vec::new();
        let mut buffer = [0_u8; 64];

        loop {
            let read = stdout
                .read(&mut buffer)
                .await
                .map_err(|_| CodexUnavailableReason::VersionCheckFailed)?;
            if read == 0 {
                break;
            }

            if output.len() + read > MAX_VERSION_OUTPUT_BYTES {
                return Err(CodexUnavailableReason::VersionCheckFailed);
            }
            output.extend_from_slice(&buffer[..read]);
        }

        let status = child
            .wait()
            .await
            .map_err(|_| CodexUnavailableReason::VersionCheckFailed)?;
        if !status.success() {
            return Err(CodexUnavailableReason::VersionCheckFailed);
        }

        sanitize_version(&output).ok_or(CodexUnavailableReason::VersionCheckFailed)
    })
    .await;

    match check_result {
        Ok(Ok(version)) => Ok(version),
        Ok(Err(reason)) => {
            terminate_child(&mut child).await;
            Err(reason)
        }
        Err(_) => {
            terminate_child(&mut child).await;
            Err(CodexUnavailableReason::VersionCheckTimedOut)
        }
    }
}

async fn terminate_child(child: &mut Child) {
    match child.try_wait() {
        Ok(Some(_)) | Err(_) => {}
        Ok(None) => {
            let _ = child.kill().await;
        }
    }
}

fn sanitize_version(output: &[u8]) -> Option<String> {
    let output = std::str::from_utf8(output).ok()?.trim();
    if output.is_empty()
        || output.len() > MAX_VERSION_OUTPUT_BYTES
        || !output
            .bytes()
            .all(|character| character == b' ' || character.is_ascii_graphic())
    {
        return None;
    }

    Some(output.to_owned())
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        ffi::OsString,
        fs,
        sync::{Arc, Mutex},
        time::Duration,
    };

    use tempfile::TempDir;

    use super::*;

    // These tests exercise two separate outcomes. A command expected to finish
    // gets a scheduling-tolerant deadline, while the timeout fixture runs for
    // much longer than its deadline. Production continues to use the short
    // `CODEX_VERSION_CHECK_TIMEOUT` above.
    const TEST_COMMAND_COMPLETION_TIMEOUT: Duration = Duration::from_secs(5);
    const TEST_COMMAND_TIMEOUT: Duration = Duration::from_millis(100);

    #[tokio::test]
    async fn absent_codex_in_launch_path_is_unavailable() {
        let temporary_directory = tempfile::tempdir().unwrap();
        let checker = checker_for_directory(&temporary_directory, TEST_COMMAND_COMPLETION_TIMEOUT);

        assert_eq!(
            checker.check().await.unwrap_err(),
            CodexUnavailableReason::NotFound
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timed_out_fixed_version_command_is_unavailable() {
        let temporary_directory = tempfile::tempdir().unwrap();
        write_codex_script(&temporary_directory, "#!/bin/sh\nexec /bin/sleep 60\n");
        let checker = checker_for_directory(&temporary_directory, TEST_COMMAND_TIMEOUT);

        assert_eq!(
            checker.check().await.unwrap_err(),
            CodexUnavailableReason::VersionCheckTimedOut
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nonzero_fixed_version_command_is_unavailable() {
        let temporary_directory = tempfile::tempdir().unwrap();
        write_codex_script(&temporary_directory, "#!/bin/sh\nexit 7\n");
        let checker = checker_for_directory(&temporary_directory, TEST_COMMAND_COMPLETION_TIMEOUT);

        assert_eq!(
            checker.check().await.unwrap_err(),
            CodexUnavailableReason::VersionCheckFailed
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn checker_canonicalizes_the_discovered_literal_codex_executable() {
        let temporary_directory = tempfile::tempdir().unwrap();
        write_codex_script(
            &temporary_directory,
            "#!/bin/sh\nprintf 'codex-cli 1.2.3\\n'\n",
        );
        let checker = checker_for_directory(&temporary_directory, TEST_COMMAND_COMPLETION_TIMEOUT);

        let resolved_codex = checker.check().await.unwrap();
        assert_eq!(
            resolved_codex.canonical_path,
            fs::canonicalize(temporary_directory.path().join(CODEX_EXECUTABLE_NAME)).unwrap()
        );
        assert_eq!(resolved_codex.version, "codex-cli 1.2.3");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn checker_cannot_select_an_arbitrary_binary_from_launch_path() {
        let temporary_directory = tempfile::tempdir().unwrap();
        let arbitrary_binary = temporary_directory.path().join("arbitrary-program");
        fs::write(&arbitrary_binary, "#!/bin/sh\nprintf 'not codex\\n'\n").unwrap();
        make_executable(&arbitrary_binary);
        let checker = checker_for_directory(&temporary_directory, TEST_COMMAND_COMPLETION_TIMEOUT);

        assert_eq!(
            checker.check().await.unwrap_err(),
            CodexUnavailableReason::NotFound,
            "only a PATH entry literally named codex is eligible"
        );
    }

    #[tokio::test]
    async fn typed_availability_service_returns_snapshot_and_rechecks_a_fake_checker() {
        let resolved_codex = ResolvedCodex::new(
            PathBuf::from("/verified/codex"),
            "codex-cli 1.2.3".to_owned(),
        );
        let checker = Arc::new(SequencedChecker::new(vec![
            Err(CodexUnavailableReason::NotFound),
            Ok(resolved_codex.clone()),
        ]));
        let app_state = AppState::with_checker(checker).await;

        assert_eq!(
            app_state
                .get_codex_availability(GetCodexAvailabilityRequest {})
                .await
                .unwrap(),
            GetCodexAvailabilityResponse {
                availability: CodexAvailability::Unavailable {
                    reason: CodexUnavailableReason::NotFound
                }
            }
        );
        assert_eq!(
            app_state.gate_mutating_operation().await.unwrap_err(),
            AppError::unavailable()
        );

        assert_eq!(
            app_state
                .recheck_codex_availability(RecheckCodexAvailabilityRequest {})
                .await
                .unwrap(),
            RecheckCodexAvailabilityResponse {
                availability: CodexAvailability::Available {
                    version: "codex-cli 1.2.3".to_owned()
                }
            }
        );
        assert!(app_state.gate_mutating_operation().await.is_ok());
    }

    fn checker_for_directory(
        temporary_directory: &TempDir,
        timeout: Duration,
    ) -> ProcessCodexAvailabilityChecker {
        ProcessCodexAvailabilityChecker {
            launch_path: Some(OsString::from(temporary_directory.path())),
            timeout,
        }
    }

    #[cfg(unix)]
    fn write_codex_script(temporary_directory: &TempDir, contents: &str) {
        let executable = temporary_directory.path().join(CODEX_EXECUTABLE_NAME);
        fs::write(&executable, contents).unwrap();
        make_executable(&executable);
    }

    #[cfg(unix)]
    fn make_executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;

        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(path, permissions).unwrap();
    }

    struct SequencedChecker {
        results: Mutex<VecDeque<AvailabilityCheckResult>>,
    }

    impl SequencedChecker {
        fn new(results: Vec<AvailabilityCheckResult>) -> Self {
            Self {
                results: Mutex::new(VecDeque::from(results)),
            }
        }
    }

    impl CodexAvailabilityChecker for SequencedChecker {
        fn check(&self) -> AvailabilityCheckFuture<'_> {
            let result = self
                .results
                .lock()
                .unwrap()
                .pop_front()
                .expect("test checker needs a result for every call");
            Box::pin(async move { result })
        }
    }
}
