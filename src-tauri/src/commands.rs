//! Thin, typed Tauri command handlers that delegate backend work to managed state.

use sqlx::SqlitePool;
use tauri::State;

use crate::{
    agent_user_service::AgentUserService,
    app_state::AppState,
    domain::{
        AppError, CreateAgentUserRequest, CreateAgentUserResponse, GetCodexAvailabilityRequest,
        GetCodexAvailabilityResponse, ListAgentUsersRequest, ListAgentUsersResponse,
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

/// Creates one reusable, immutable Codex agent user.
#[tauri::command]
pub async fn create_agent_user(
    request: CreateAgentUserRequest,
    app_state: State<'_, AppState>,
    database: State<'_, SqlitePool>,
) -> CommandResult<CreateAgentUserResponse> {
    AgentUserService::new(database.inner())
        .create_agent_user(app_state.inner(), request)
        .await
}

/// Lists reusable agent users in the durable invitation-selector order.
#[tauri::command]
pub async fn list_agent_users(
    request: ListAgentUsersRequest,
    database: State<'_, SqlitePool>,
) -> CommandResult<ListAgentUsersResponse> {
    AgentUserService::new(database.inner())
        .list_agent_users(request)
        .await
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::domain::{
        AppError, CreateAgentUserRequest, GetCodexAvailabilityRequest, ListAgentUsersRequest,
        RecheckCodexAvailabilityRequest,
    };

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

    #[test]
    fn agent_user_request_dtos_reject_client_owned_fields() {
        let valid_request = json!({
            "display_name": "Review agent",
            "model": "gpt-5-codex",
            "instructions": "Review the requested changes."
        });
        assert!(serde_json::from_value::<CreateAgentUserRequest>(valid_request).is_ok());

        for client_owned_field in [
            ("provider", json!("claude_code")),
            ("id", json!("00000000-0000-4000-8000-000000000001")),
            ("created_at", json!("2026-07-19T00:00:00Z")),
        ] {
            let mut request = json!({
                "display_name": "Review agent",
                "model": "gpt-5-codex",
                "instructions": "Review the requested changes."
            });
            request[client_owned_field.0] = client_owned_field.1;
            assert!(
                serde_json::from_value::<CreateAgentUserRequest>(request).is_err(),
                "{0} must remain server-owned",
                client_owned_field.0
            );
        }

        assert!(serde_json::from_value::<ListAgentUsersRequest>(json!({})).is_ok());
        assert!(serde_json::from_value::<ListAgentUsersRequest>(json!({
            "provider": "codex"
        }))
        .is_err());
    }
}
