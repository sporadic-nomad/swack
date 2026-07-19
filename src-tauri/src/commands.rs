//! Thin, typed Tauri command handlers that delegate backend work to managed state.

use tauri::State;

use crate::{
    app_state::AppState,
    domain::{
        AppError, GetCodexAvailabilityRequest, GetCodexAvailabilityResponse,
        RecheckCodexAvailabilityRequest, RecheckCodexAvailabilityResponse,
    },
};

/// The only result convention for Tauri commands.
///
/// A successful command serializes its typed response. A failure serializes
/// [`AppError`], whose finite code and application-owned message are stable and
/// contain no database, filesystem, or process diagnostics.
pub type CommandResult<T> = Result<T, AppError>;

/// Returns the current launch-scoped Codex availability without starting a process.
#[tauri::command]
pub async fn get_codex_availability(
    request: GetCodexAvailabilityRequest,
    app_state: State<'_, AppState>,
) -> CommandResult<GetCodexAvailabilityResponse> {
    app_state.get_codex_availability(request).await
}

/// Reruns Swack's fixed Codex discovery and version check.
#[tauri::command]
pub async fn recheck_codex_availability(
    request: RecheckCodexAvailabilityRequest,
    app_state: State<'_, AppState>,
) -> CommandResult<RecheckCodexAvailabilityResponse> {
    app_state.recheck_codex_availability(request).await
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::domain::{AppError, GetCodexAvailabilityRequest, RecheckCodexAvailabilityRequest};

    #[test]
    fn availability_requests_accept_only_their_typed_empty_object() {
        assert_eq!(
            serde_json::from_value::<GetCodexAvailabilityRequest>(json!({})).unwrap(),
            GetCodexAvailabilityRequest {}
        );
        assert_eq!(
            serde_json::from_value::<RecheckCodexAvailabilityRequest>(json!({})).unwrap(),
            RecheckCodexAvailabilityRequest {}
        );
        assert!(
            serde_json::from_value::<GetCodexAvailabilityRequest>(json!({
                "executable_path": "/tmp/not-codex"
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<RecheckCodexAvailabilityRequest>(json!({
                "arguments": ["--version"]
            }))
            .is_err()
        );
    }

    #[test]
    fn command_errors_use_the_stable_application_error_wire_format() {
        assert_eq!(
            serde_json::to_value(AppError::unavailable()).unwrap(),
            json!({
                "code": "unavailable",
                "message": "Codex is currently unavailable."
            })
        );
    }
}
