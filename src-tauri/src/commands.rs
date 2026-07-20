//! Thin, typed Tauri command handlers that delegate backend work to managed state.

use sqlx::SqlitePool;
use tauri::{AppHandle, State};

use crate::{
    agent_user_service::AgentUserService,
    app_state::AppState,
    channel_service::ChannelService,
    database,
    domain::{
        AppError, CreateAgentUserRequest, CreateAgentUserResponse, CreateChannelRequest,
        CreateChannelResponse, CreateDirectMessageRequest, CreateDirectMessageResponse,
        DeleteAgentUserRequest, DeleteAgentUserResponse, DeleteChannelRequest,
        DeleteChannelResponse, GetAgentSessionRequest, GetAgentSessionResponse,
        GetChannelUnreadCountRequest, GetChannelUnreadCountResponse, GetCodexAvailabilityRequest,
        GetCodexAvailabilityResponse, InviteAgentToChannelRequest, InviteAgentToChannelResponse,
        ListAgentUsersRequest, ListAgentUsersResponse, ListChannelEventsRequest,
        ListChannelEventsResponse, ListChannelsRequest, ListChannelsResponse,
        LogDeleteConfirmationDiagnosticRequest, PostChannelMessageRequest,
        PostChannelMessageResponse, RecheckCodexAvailabilityRequest,
        RecheckCodexAvailabilityResponse, RetryAgentJobRequest, RetryAgentJobResponse,
    },
    events::{
        emit_agent_job_updated_after_commit, emit_agent_session_updated_after_commit,
        emit_channel_event_created_after_commit, AgentJobUpdatedEvent, AgentSessionUpdatedEvent,
        ChannelEventCreatedEvent,
    },
    runtime::RuntimeManager,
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
    database: State<'_, SqlitePool>,
) -> CommandResult<CreateAgentUserResponse> {
    AgentUserService::new(database.inner())
        .create_agent_user(request)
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

/// Cancels active turns and removes one agent configuration from active workspace use.
#[tauri::command]
pub async fn delete_agent_user(
    request: DeleteAgentUserRequest,
    app: AppHandle,
    database: State<'_, SqlitePool>,
    runtime_manager: State<'_, RuntimeManager>,
) -> CommandResult<DeleteAgentUserResponse> {
    let outcome = AgentUserService::new(database.inner())
        .delete_agent_user(request)
        .await?;
    let session_ids = outcome
        .deactivation
        .updated_sessions
        .iter()
        .map(|session| session.id)
        .collect::<Vec<_>>();
    runtime_manager.cancel_agent_sessions(&session_ids).await;

    for interruption in outcome.deactivation.interrupted_turns {
        let _ = emit_channel_event_created_after_commit(
            &app,
            ChannelEventCreatedEvent {
                event: interruption.event.clone(),
            },
        );
        let _ = emit_agent_job_updated_after_commit(
            &app,
            AgentJobUpdatedEvent {
                channel_id: interruption.event.channel_id,
                job: interruption.job,
            },
        );
    }
    for session in outcome.deactivation.updated_sessions {
        let _ = emit_agent_session_updated_after_commit(&app, AgentSessionUpdatedEvent { session });
    }

    Ok(outcome.response)
}

/// Creates one durable channel with a selected or generated Codex working directory.
#[tauri::command]
pub async fn create_channel(
    request: CreateChannelRequest,
    app: AppHandle,
    app_state: State<'_, AppState>,
    database: State<'_, SqlitePool>,
) -> CommandResult<CreateChannelResponse> {
    if request.working_directory.is_some() {
        return ChannelService::new(database.inner())
            .create_channel(app_state.inner(), request)
            .await;
    }

    let generated_working_directory_root =
        database::generated_channel_working_directory_root(&app)?;
    ChannelService::with_generated_channel_working_directory_root(
        database.inner(),
        &generated_working_directory_root,
    )
    .create_channel(app_state.inner(), request)
    .await
}

/// Cancels active work and permanently deletes one workspace channel and its durable contents.
#[tauri::command]
pub async fn delete_channel(
    request: DeleteChannelRequest,
    database: State<'_, SqlitePool>,
    runtime_manager: State<'_, RuntimeManager>,
) -> CommandResult<DeleteChannelResponse> {
    runtime_manager
        .cancel_workspace_channel(request.channel_id)
        .await?;
    ChannelService::new(database.inner())
        .delete_channel(request)
        .await
}

/// Writes a development-only delete-dialog lifecycle marker to Swack's local log.
#[tauri::command]
pub async fn log_delete_confirmation_diagnostic(
    request: LogDeleteConfirmationDiagnosticRequest,
) -> CommandResult<()> {
    tracing::debug!(
        target = ?request.target,
        target_id = %request.target_id,
        stage = ?request.stage,
        dialog_open = request.dialog_open,
        "Delete confirmation frontend diagnostic"
    );
    Ok(())
}

/// Creates or reopens the unique direct-message channel for one agent user.
#[tauri::command]
pub async fn create_direct_message(
    request: CreateDirectMessageRequest,
    app: AppHandle,
    app_state: State<'_, AppState>,
    database: State<'_, SqlitePool>,
) -> CommandResult<CreateDirectMessageResponse> {
    ChannelService::with_frontend_event_emitter(database.inner(), &app)
        .create_direct_message(app_state.inner(), request)
        .await
}

/// Lists durable channels with their invited-agent summaries.
#[tauri::command]
pub async fn list_channels(
    request: ListChannelsRequest,
    database: State<'_, SqlitePool>,
) -> CommandResult<ListChannelsResponse> {
    ChannelService::new(database.inner())
        .list_channels(request)
        .await
}

/// Lists one channel's canonical persisted transcript by its sequence keyset.
#[tauri::command]
pub async fn list_channel_events(
    request: ListChannelEventsRequest,
    database: State<'_, SqlitePool>,
) -> CommandResult<ListChannelEventsResponse> {
    ChannelService::new(database.inner())
        .list_channel_events(request)
        .await
}

/// Counts agent-authored messages after one device's local channel read cursor.
#[tauri::command]
pub async fn get_channel_unread_count(
    request: GetChannelUnreadCountRequest,
    database: State<'_, SqlitePool>,
) -> CommandResult<GetChannelUnreadCountResponse> {
    ChannelService::new(database.inner())
        .get_channel_unread_count(request)
        .await
}

/// Returns the durable session for one explicitly identified channel invitation.
#[tauri::command]
pub async fn get_agent_session(
    request: GetAgentSessionRequest,
    database: State<'_, SqlitePool>,
) -> CommandResult<GetAgentSessionResponse> {
    ChannelService::new(database.inner())
        .get_agent_session(request)
        .await
}

/// Invites one reusable agent user and emits its committed idle session state.
#[tauri::command]
pub async fn invite_agent_to_channel(
    request: InviteAgentToChannelRequest,
    app: AppHandle,
    app_state: State<'_, AppState>,
    database: State<'_, SqlitePool>,
) -> CommandResult<InviteAgentToChannelResponse> {
    ChannelService::with_frontend_event_emitter(database.inner(), &app)
        .invite_agent_to_channel(app_state.inner(), request)
        .await
}

/// Persists one explicit local-user message through the post-commit service boundary.
///
/// The service commits the message and all target jobs before it emits a
/// durable event or notifies the runtime. Runtime notification does not
/// construct a Codex process at this boundary.
#[tauri::command]
pub async fn post_channel_message(
    request: PostChannelMessageRequest,
    app: AppHandle,
    app_state: State<'_, AppState>,
    database: State<'_, SqlitePool>,
    runtime_manager: State<'_, RuntimeManager>,
) -> CommandResult<PostChannelMessageResponse> {
    ChannelService::with_post_commit_dependencies(database.inner(), &app, runtime_manager.inner())
        .post_channel_message(app_state.inner(), request)
        .await
}

/// Deliberately requeues a failed or interrupted job through the post-commit service boundary.
///
/// The service gates Codex availability before it accesses SQLite. Once the
/// same durable job row is queued again, the service emits its committed job
/// and session state and wakes only that session's runtime worker.
#[tauri::command]
pub async fn retry_agent_job(
    request: RetryAgentJobRequest,
    app: AppHandle,
    app_state: State<'_, AppState>,
    database: State<'_, SqlitePool>,
    runtime_manager: State<'_, RuntimeManager>,
) -> CommandResult<RetryAgentJobResponse> {
    ChannelService::with_post_commit_dependencies(database.inner(), &app, runtime_manager.inner())
        .retry_agent_job(app_state.inner(), request)
        .await
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::domain::{
        AppError, CreateAgentUserRequest, CreateChannelRequest, CreateDirectMessageRequest,
        DeleteChannelRequest, GetAgentSessionRequest, GetChannelUnreadCountRequest,
        GetCodexAvailabilityRequest, InviteAgentToChannelRequest, ListAgentUsersRequest,
        ListChannelEventsRequest, ListChannelsRequest, LogDeleteConfirmationDiagnosticRequest,
        PostChannelMessageRequest, RecheckCodexAvailabilityRequest, RetryAgentJobRequest,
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
    fn retry_request_accepts_only_a_job_id() {
        assert!(serde_json::from_value::<RetryAgentJobRequest>(json!({
            "job_id": "00000000-0000-4000-8000-000000000001"
        }))
        .is_ok());
        assert!(serde_json::from_value::<RetryAgentJobRequest>(json!({
            "job_id": "00000000-0000-4000-8000-000000000001",
            "attempt_count": 10
        }))
        .is_err());
    }

    #[test]
    fn delete_confirmation_diagnostics_accept_only_their_typed_fields() {
        assert!(
            serde_json::from_value::<LogDeleteConfirmationDiagnosticRequest>(json!({
                "target": "agent",
                "target_id": "00000000-0000-4000-8000-000000000001",
                "stage": "context_menu_opened",
                "dialog_open": false
            }))
            .is_ok()
        );
        assert!(
            serde_json::from_value::<LogDeleteConfirmationDiagnosticRequest>(json!({
                "target": "agent",
                "target_id": "00000000-0000-4000-8000-000000000001",
                "stage": "dialog_opened",
                "dialog_open": true,
                "message_text": "do not log this"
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
            "model": "gpt-5.6-terra",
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
                "model": "gpt-5.6-terra",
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

    #[test]
    fn channel_request_dtos_accept_only_typed_client_fields() {
        assert!(serde_json::from_value::<CreateChannelRequest>(json!({
            "name": "Project alpha",
            "working_directory": "/projects/alpha"
        }))
        .is_ok());
        assert!(serde_json::from_value::<CreateChannelRequest>(json!({
            "name": "Project alpha",
            "working_directory": null
        }))
        .is_ok());
        assert!(serde_json::from_value::<CreateChannelRequest>(json!({
            "name": "Project alpha"
        }))
        .is_ok());
        assert!(serde_json::from_value::<CreateChannelRequest>(json!({
            "name": "Project alpha",
            "working_directory": "/projects/alpha",
            "id": "00000000-0000-4000-8000-000000000001"
        }))
        .is_err());

        assert!(serde_json::from_value::<CreateDirectMessageRequest>(json!({
            "agent_user_id": "00000000-0000-4000-8000-000000000002",
            "working_directory": "/projects/alpha"
        }))
        .is_ok());
        assert!(serde_json::from_value::<CreateDirectMessageRequest>(json!({
            "agent_user_id": "00000000-0000-4000-8000-000000000002",
            "working_directory": null
        }))
        .is_ok());
        assert!(serde_json::from_value::<CreateDirectMessageRequest>(json!({
            "agent_user_id": "00000000-0000-4000-8000-000000000002"
        }))
        .is_ok());
        assert!(serde_json::from_value::<CreateDirectMessageRequest>(json!({
            "agent_user_id": "00000000-0000-4000-8000-000000000002",
            "working_directory": "/projects/alpha",
            "channel_id": "00000000-0000-4000-8000-000000000001"
        }))
        .is_err());
        assert!(serde_json::from_value::<CreateChannelRequest>(json!({
            "name": "Project alpha",
            "working_directory": "/projects/alpha",
            "created_at": "2026-07-19T00:00:00Z"
        }))
        .is_err());
        assert!(serde_json::from_value::<DeleteChannelRequest>(json!({
            "channel_id": "00000000-0000-4000-8000-000000000001"
        }))
        .is_ok());
        assert!(serde_json::from_value::<DeleteChannelRequest>(json!({
            "channel_id": "00000000-0000-4000-8000-000000000001",
            "delete_messages": true
        }))
        .is_err());

        assert!(
            serde_json::from_value::<InviteAgentToChannelRequest>(json!({
                "channel_id": "00000000-0000-4000-8000-000000000001",
                "agent_user_id": "00000000-0000-4000-8000-000000000002"
            }))
            .is_ok()
        );
        assert!(
            serde_json::from_value::<InviteAgentToChannelRequest>(json!({
                "channel_id": "not-a-uuid",
                "agent_user_id": "00000000-0000-4000-8000-000000000002"
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<InviteAgentToChannelRequest>(json!({
                "channel_id": "00000000-0000-4000-8000-000000000001",
                "agent_user_id": "00000000-0000-4000-8000-000000000002",
                "session_id": "00000000-0000-4000-8000-000000000003"
            }))
            .is_err()
        );

        assert!(serde_json::from_value::<ListChannelsRequest>(json!({})).is_ok());
        assert!(serde_json::from_value::<ListChannelsRequest>(json!({
            "limit": 10
        }))
        .is_err());
    }

    #[test]
    fn transcript_and_session_reads_require_their_typed_scoped_requests() {
        let channel_id = "00000000-0000-4000-8000-000000000001";
        let agent_user_id = "00000000-0000-4000-8000-000000000002";

        assert!(serde_json::from_value::<ListChannelEventsRequest>(json!({
            "channel_id": channel_id,
            "page": {
                "cursor": 4,
                "direction": "after",
                "limit": 20
            }
        }))
        .is_ok());
        assert!(serde_json::from_value::<ListChannelEventsRequest>(json!({
            "channel_id": channel_id,
            "page": { "offset": 20 }
        }))
        .is_err());
        assert!(serde_json::from_value::<ListChannelEventsRequest>(json!({
            "channel_id": channel_id,
            "page": {},
            "session_id": "00000000-0000-4000-8000-000000000003"
        }))
        .is_err());

        assert!(
            serde_json::from_value::<GetChannelUnreadCountRequest>(json!({
                "channel_id": channel_id,
                "after_seq": 4
            }))
            .is_ok()
        );
        assert!(
            serde_json::from_value::<GetChannelUnreadCountRequest>(json!({
                "channel_id": channel_id,
                "after_seq": 4,
                "unread_count": 2
            }))
            .is_err()
        );

        assert!(serde_json::from_value::<GetAgentSessionRequest>(json!({
            "channel_id": channel_id,
            "agent_user_id": agent_user_id
        }))
        .is_ok());
        assert!(serde_json::from_value::<GetAgentSessionRequest>(json!({
            "channel_id": channel_id,
            "agent_user_id": agent_user_id,
            "session_id": "00000000-0000-4000-8000-000000000003"
        }))
        .is_err());
    }

    #[test]
    fn post_message_request_accepts_only_typed_explicit_target_ids() {
        let channel_id = "00000000-0000-4000-8000-000000000001";
        let agent_user_id = "00000000-0000-4000-8000-000000000002";

        assert!(serde_json::from_value::<PostChannelMessageRequest>(json!({
            "channel_id": channel_id,
            "text": "Please investigate this.",
            "target_agent_user_ids": [agent_user_id]
        }))
        .is_ok());
        assert!(serde_json::from_value::<PostChannelMessageRequest>(json!({
            "channel_id": channel_id,
            "text": "Please investigate this.",
            "target_agent_user_ids": [agent_user_id],
            "arbitrary_frontend_json": { "dispatch_all": true }
        }))
        .is_err());
    }
}
