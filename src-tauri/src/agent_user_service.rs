//! Immutable agent-user workflows that validate requests before durable writes.

use std::collections::HashSet;

use sqlx::SqlitePool;

use crate::{
    domain::{
        AgentUser, AgentUserId, AppError, AppResult, CreateAgentUserRequest,
        CreateAgentUserResponse, DeleteAgentUserRequest, DeleteAgentUserResponse,
        ListAgentUsersRequest, ListAgentUsersResponse, Provider, Timestamp,
    },
    events::{
        AgentJobUpdatedEvent, AgentSessionUpdatedEvent, ChannelEventCreatedEvent,
        FrontendEventEmitter,
    },
    repositories,
    runtime::WorkerNotifier,
};

/// Bound immutable fields before they reach SQLite or a rendered provider prompt.
pub(crate) const MAX_AGENT_USER_DISPLAY_NAME_LENGTH: usize = 160;
pub(crate) const MAX_AGENT_USER_MODEL_LENGTH: usize = 256;
/// Maximum UTF-8 byte length for a public agent coordination role.
pub(crate) const MAX_AGENT_USER_ROLE_SUMMARY_LENGTH: usize = 160;
pub(crate) const MAX_AGENT_USER_INSTRUCTIONS_LENGTH: usize = 32_000;

const SUPPORTED_AGENT_USER_MODELS: [&str; 3] = ["gpt-5.6-luna", "gpt-5.6-terra", "gpt-5.6-sol"];

struct NoopFrontendEventEmitter;

impl FrontendEventEmitter for NoopFrontendEventEmitter {
    fn emit_channel_event_created(
        &self,
        _payload: ChannelEventCreatedEvent,
    ) -> crate::events::FrontendEventEmission {
        crate::events::FrontendEventEmission::Dropped
    }

    fn emit_agent_job_updated(
        &self,
        _payload: AgentJobUpdatedEvent,
    ) -> crate::events::FrontendEventEmission {
        crate::events::FrontendEventEmission::Dropped
    }

    fn emit_agent_session_updated(
        &self,
        _payload: AgentSessionUpdatedEvent,
    ) -> crate::events::FrontendEventEmission {
        crate::events::FrontendEventEmission::Dropped
    }
}

struct NoopWorkerNotifier;

impl WorkerNotifier for NoopWorkerNotifier {
    fn notify_session_has_queued_job(&self, _agent_session_id: crate::domain::AgentSessionId) {}
}

static NOOP_FRONTEND_EVENT_EMITTER: NoopFrontendEventEmitter = NoopFrontendEventEmitter;
static NOOP_WORKER_NOTIFIER: NoopWorkerNotifier = NoopWorkerNotifier;

/// Application service for reusable, immutable V1 Codex agent users.
///
/// The service owns the fixed model policy, request validation, and
/// server-assigned values. SQL remains in [`repositories`].
pub struct AgentUserService<'a> {
    pool: &'a SqlitePool,
    frontend_event_emitter: &'a dyn FrontendEventEmitter,
    worker_notifier: &'a dyn WorkerNotifier,
}

impl<'a> AgentUserService<'a> {
    /// Creates the service from the managed durable database pool.
    pub const fn new(pool: &'a SqlitePool) -> Self {
        Self::with_post_commit_dependencies(
            pool,
            &NOOP_FRONTEND_EVENT_EMITTER,
            &NOOP_WORKER_NOTIFIER,
        )
    }

    /// Creates the service with the app-owned post-commit notification targets.
    pub const fn with_post_commit_dependencies(
        pool: &'a SqlitePool,
        frontend_event_emitter: &'a dyn FrontendEventEmitter,
        worker_notifier: &'a dyn WorkerNotifier,
    ) -> Self {
        Self {
            pool,
            frontend_event_emitter,
            worker_notifier,
        }
    }

    /// Validates and persists a new immutable Codex agent user.
    ///
    /// Profile-only persistence works while Codex is unavailable and never
    /// starts a Codex process. The server owns the agent ID, provider, and
    /// creation timestamp.
    pub async fn create_agent_user(
        &self,
        request: CreateAgentUserRequest,
    ) -> AppResult<CreateAgentUserResponse> {
        let agent_user = NewAgentUser::from_request(request)?.into_agent_user()?;

        repositories::insert_agent_user(self.pool, &agent_user).await?;

        Ok(CreateAgentUserResponse { agent_user })
    }

    /// Lists all immutable agent users without requiring Codex availability.
    pub async fn list_agent_users(
        &self,
        _request: ListAgentUsersRequest,
    ) -> AppResult<ListAgentUsersResponse> {
        Ok(ListAgentUsersResponse {
            agent_users: repositories::list_agent_users(self.pool).await?,
        })
    }

    /// Removes an agent configuration from active use after its work has stopped.
    ///
    /// The agent row remains for immutable transcript and session references, but
    /// it no longer appears in navigation or accepts new invitations and turns.
    pub async fn delete_agent_user(
        &self,
        request: DeleteAgentUserRequest,
    ) -> AppResult<DeleteAgentUserResponse> {
        let deactivated =
            repositories::deactivate_agent_user(self.pool, request.agent_user_id).await?;
        let mut queued_session_ids = HashSet::new();
        for event in deactivated.events {
            let _ = self
                .frontend_event_emitter
                .emit_channel_event_created(ChannelEventCreatedEvent { event });
        }
        for delivery in deactivated.deliveries {
            let _ = self
                .frontend_event_emitter
                .emit_agent_job_updated(AgentJobUpdatedEvent {
                    channel_id: delivery.session.channel_id,
                    job: delivery.job,
                });
            let _ =
                self.frontend_event_emitter
                    .emit_agent_session_updated(AgentSessionUpdatedEvent {
                        session: delivery.session.clone(),
                    });
            queued_session_ids.insert(delivery.session.id);
        }
        for session_id in queued_session_ids {
            self.worker_notifier
                .notify_session_has_queued_job(session_id);
        }

        Ok(DeleteAgentUserResponse {
            agent_user_id: request.agent_user_id,
        })
    }
}

/// Validated client-provided values before the service assigns server-owned fields.
struct NewAgentUser {
    display_name: String,
    model: String,
    role_summary: String,
    instructions: String,
}

impl NewAgentUser {
    fn from_request(request: CreateAgentUserRequest) -> AppResult<Self> {
        Ok(Self {
            display_name: normalize_required_text(
                request.display_name,
                MAX_AGENT_USER_DISPLAY_NAME_LENGTH,
                "The agent user display name is invalid.",
            )?,
            model: normalize_required_text(
                request.model,
                MAX_AGENT_USER_MODEL_LENGTH,
                "The agent user model is invalid.",
            )?,
            role_summary: normalize_required_text(
                request.role_summary,
                MAX_AGENT_USER_ROLE_SUMMARY_LENGTH,
                "The agent user role summary is invalid.",
            )?,
            instructions: normalize_required_text(
                request.instructions,
                MAX_AGENT_USER_INSTRUCTIONS_LENGTH,
                "The agent user instructions are invalid.",
            )?,
        })
    }

    fn into_agent_user(self) -> AppResult<AgentUser> {
        Ok(AgentUser {
            id: AgentUserId::new(),
            display_name: self.display_name,
            provider: Provider::Codex,
            model: validate_model_identifier(&self.model)?,
            role_summary: self.role_summary,
            instructions: self.instructions,
            created_at: Timestamp::now()?,
        })
    }
}

/// Removes only leading and trailing Unicode whitespace from required user text.
///
/// This recognizes values made entirely of whitespace while preserving every
/// interior character, including intentional indentation and blank lines in
/// agent instructions.
fn normalize_required_text(
    value: String,
    maximum_length: usize,
    error_message: &'static str,
) -> AppResult<String> {
    let value = value.trim();
    validate_normalized_required_text(value, maximum_length, error_message)?;

    Ok(value.to_owned())
}

/// Revalidates a durable profile before it can be quoted in a provider prompt.
///
/// Profile creation trims each field before it is stored. Requiring the same
/// normalized representation here makes legacy or manually altered durable
/// rows fail safely instead of reaching prompt rendering.
pub(crate) fn validate_durable_agent_user(agent_user: &AgentUser) -> AppResult<()> {
    validate_normalized_required_text(
        &agent_user.display_name,
        MAX_AGENT_USER_DISPLAY_NAME_LENGTH,
        "The agent user display name is invalid.",
    )?;
    validate_model_identifier(&agent_user.model)?;
    validate_normalized_required_text(
        &agent_user.role_summary,
        MAX_AGENT_USER_ROLE_SUMMARY_LENGTH,
        "The agent user role summary is invalid.",
    )?;
    validate_normalized_required_text(
        &agent_user.instructions,
        MAX_AGENT_USER_INSTRUCTIONS_LENGTH,
        "The agent user instructions are invalid.",
    )
}

/// Applies the same model-token safety contract as the adapter command builder.
///
/// A model is quoted in the prepared prompt and later becomes a fixed-position
/// Codex argument. Rejecting option-like and control-containing durable values
/// before prompt rendering keeps both boundaries aligned.
fn validate_model_identifier(value: &str) -> AppResult<String> {
    validate_normalized_required_text(
        value,
        MAX_AGENT_USER_MODEL_LENGTH,
        "The agent user model is invalid.",
    )?;
    if value.starts_with('-') || value.chars().any(char::is_control) {
        return Err(AppError::validation_with_message(
            "The agent user model is invalid.",
        ));
    }
    if !SUPPORTED_AGENT_USER_MODELS.contains(&value) {
        return Err(AppError::validation_with_message(
            "The agent user model is invalid.",
        ));
    }

    Ok(value.to_owned())
}

fn validate_normalized_required_text(
    value: &str,
    maximum_length: usize,
    error_message: &'static str,
) -> AppResult<()> {
    if value.is_empty() || value.len() > maximum_length || value != value.trim() {
        return Err(AppError::validation_with_message(error_message));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use tempfile::TempDir;

    use super::*;
    use crate::domain::AppErrorCode;

    #[tokio::test]
    async fn invalid_agent_user_values_return_validation_without_writing() {
        let (_temporary_directory, pool) = open_test_database().await;
        let service = AgentUserService::new(&pool);

        let mut blank_role_summary =
            valid_request("Review agent", "gpt-5.6-terra", "Review the changes.");
        blank_role_summary.role_summary = " \n\u{2003}\t ".to_owned();

        for request in [
            valid_request("   ", "gpt-5.6-terra", "Review the changes."),
            valid_request("Review agent", "\u{2003}\n\t", "Review the changes."),
            valid_request("Review agent", "--unsafe-model", "Review the changes."),
            valid_request("Review agent", "gpt-5\n-codex", "Review the changes."),
            valid_request("Review agent", "gpt-5.6-terra", " \n\u{2003}\t "),
            blank_role_summary,
        ] {
            let error = service
                .create_agent_user(request)
                .await
                .expect_err("invalid profile values must fail before durable writes");
            assert_eq!(error.code, AppErrorCode::Validation);
            assert!(
                repositories::list_agent_users(&pool)
                    .await
                    .expect("agent users should remain readable")
                    .is_empty(),
                "invalid input must not insert an agent user"
            );
        }
    }

    #[tokio::test]
    async fn oversized_agent_user_fields_are_rejected_before_writing_or_prompt_rendering() {
        let (_temporary_directory, pool) = open_test_database().await;
        let service = AgentUserService::new(&pool);

        for (request, expected_error) in [
            (
                valid_request(
                    &"n".repeat(MAX_AGENT_USER_DISPLAY_NAME_LENGTH + 1),
                    "gpt-5.6-terra",
                    "Review the changes.",
                ),
                "The agent user display name is invalid.",
            ),
            (
                valid_request(
                    "Review agent",
                    &"m".repeat(MAX_AGENT_USER_MODEL_LENGTH + 1),
                    "Review the changes.",
                ),
                "The agent user model is invalid.",
            ),
            (
                valid_request(
                    "Review agent",
                    "gpt-5.6-terra",
                    &"i".repeat(MAX_AGENT_USER_INSTRUCTIONS_LENGTH + 1),
                ),
                "The agent user instructions are invalid.",
            ),
            (
                valid_request_with_role(
                    "Review agent",
                    "gpt-5.6-terra",
                    "Review the changes.",
                    &"🦀".repeat(41),
                ),
                "The agent user role summary is invalid.",
            ),
        ] {
            assert_eq!(
                service
                    .create_agent_user(request)
                    .await
                    .expect_err("oversized profile data must not be persisted"),
                AppError::validation_with_message(expected_error)
            );
        }

        assert!(repositories::list_agent_users(&pool)
            .await
            .expect("the rejected profiles must not be stored")
            .is_empty());

        let max_length_role = service
            .create_agent_user(valid_request_with_role(
                "Review agent",
                "gpt-5.6-terra",
                "Review the changes.",
                &"🦀".repeat(40),
            ))
            .await
            .expect("a role summary exactly 160 UTF-8 bytes long should persist")
            .agent_user;
        assert_eq!(
            max_length_role.role_summary.len(),
            MAX_AGENT_USER_ROLE_SUMMARY_LENGTH
        );
    }

    #[tokio::test]
    async fn only_the_supported_model_slugs_persist_and_unsupported_values_do_not_write() {
        let (_temporary_directory, pool) = open_test_database().await;
        let service = AgentUserService::new(&pool);

        for model in ["gpt-5.6-luna", "gpt-5.6-terra", "gpt-5.6-sol"] {
            let created = service
                .create_agent_user(valid_request(
                    "Review agent",
                    model,
                    "Review the requested changes.",
                ))
                .await
                .expect("each supported model slug must persist")
                .agent_user;
            assert_eq!(created.model, model);
        }

        let persisted_count = repositories::list_agent_users(&pool)
            .await
            .expect("persisted agent users should remain readable")
            .len();
        for model in ["gpt-5-codex", "gpt-5.6-terra-preview", "custom-model"] {
            assert_eq!(
                service
                    .create_agent_user(valid_request(
                        "Review agent",
                        model,
                        "Review the requested changes.",
                    ))
                    .await
                    .expect_err("unsupported model values must be rejected"),
                AppError::validation_with_message("The agent user model is invalid.")
            );
            assert_eq!(
                repositories::list_agent_users(&pool)
                    .await
                    .expect("rejected profiles must not change the durable list")
                    .len(),
                persisted_count
            );
        }
    }

    #[tokio::test]
    async fn durable_profile_validation_uses_the_same_supported_model_catalogue() {
        let (_temporary_directory, pool) = open_test_database().await;
        let service = AgentUserService::new(&pool);
        let valid_profile = service
            .create_agent_user(valid_request(
                "Review agent",
                "gpt-5.6-terra",
                "Review the requested changes.",
            ))
            .await
            .expect("a supported profile should be created")
            .agent_user;

        for model in SUPPORTED_AGENT_USER_MODELS {
            let mut supported_profile = valid_profile.clone();
            supported_profile.model = model.to_owned();
            validate_durable_agent_user(&supported_profile)
                .expect("durable profiles must accept every supported model value");
        }

        for model in ["gpt-5-codex", "gpt-5.6-terra-preview", "custom-model"] {
            let mut unsupported_profile = valid_profile.clone();
            unsupported_profile.model = model.to_owned();
            assert_eq!(
                validate_durable_agent_user(&unsupported_profile)
                    .expect_err("durable profiles must reject unsupported model values"),
                AppError::validation_with_message("The agent user model is invalid.")
            );
        }
    }

    #[tokio::test]
    async fn valid_agent_user_creation_does_not_require_app_state() {
        let (_temporary_directory, pool) = open_test_database().await;
        let service = AgentUserService::new(&pool);

        let mut request = valid_request(
            "Review agent",
            "gpt-5.6-terra",
            "Review the requested changes.",
        );
        request.role_summary = "  Security-focused reviewer  ".to_owned();
        let created = service
            .create_agent_user(request)
            .await
            .expect("creating an immutable persona must not require Codex availability")
            .agent_user;
        assert_eq!(created.model, "gpt-5.6-terra");
        assert_eq!(created.role_summary, "Security-focused reviewer");
        assert_eq!(
            service
                .list_agent_users(ListAgentUsersRequest {})
                .await
                .expect("created personas remain readable")
                .agent_users,
            vec![created]
        );
    }

    #[tokio::test]
    async fn deleting_an_inactive_agent_hides_it_from_active_reads() {
        let (_temporary_directory, pool) = open_test_database().await;
        let service = AgentUserService::new(&pool);
        let created = service
            .create_agent_user(valid_request(
                "Review agent",
                "gpt-5.6-terra",
                "Review the requested changes.",
            ))
            .await
            .expect("agent profile should persist")
            .agent_user;

        assert_eq!(
            service
                .delete_agent_user(DeleteAgentUserRequest {
                    agent_user_id: created.id,
                })
                .await
                .expect("inactive agent should delete")
                .agent_user_id,
            created.id
        );
        assert!(service
            .list_agent_users(ListAgentUsersRequest {})
            .await
            .expect("active agent list should remain readable")
            .agent_users
            .is_empty());
        assert_eq!(
            repositories::get_agent_user(&pool, created.id)
                .await
                .expect_err("deleted agents cannot be selected for active use"),
            AppError::not_found()
        );
    }

    #[tokio::test]
    async fn created_agent_users_survive_reopening_and_list_in_stable_order() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let database_path = temporary_directory.path().join("agent-users.sqlite3");
        let pool = crate::database::open_test_database(&database_path)
            .await
            .expect("temporary database should bootstrap");
        let service = AgentUserService::new(&pool);

        let first = service
            .create_agent_user(valid_request(
                "  Review  agent  ",
                "  gpt-5.6-terra  ",
                "\n  Review the first change.\n\nKeep interior formatting.  \n",
            ))
            .await
            .expect("a valid agent user should persist")
            .agent_user;
        let second = service
            .create_agent_user(valid_request(
                "Build agent",
                "gpt-5.6-terra",
                "Implement the requested task.",
            ))
            .await
            .expect("a second valid agent user should persist")
            .agent_user;

        assert_eq!(first.provider, Provider::Codex);
        assert_eq!(first.display_name, "Review  agent");
        assert_eq!(first.model, "gpt-5.6-terra");
        assert_eq!(
            first.instructions,
            "Review the first change.\n\nKeep interior formatting."
        );
        assert_ne!(first.id, second.id, "the service assigns a fresh UUID");

        pool.close().await;
        let reopened_pool = crate::database::open_test_database(&database_path)
            .await
            .expect("current database should reopen");
        let reopened_service = AgentUserService::new(&reopened_pool);

        let first_list = reopened_service
            .list_agent_users(ListAgentUsersRequest {})
            .await
            .expect("reopened database should list agent users")
            .agent_users;
        let second_list = reopened_service
            .list_agent_users(ListAgentUsersRequest {})
            .await
            .expect("list order should remain deterministic")
            .agent_users;

        let mut expected = vec![first, second];
        expected.sort_by(|left, right| {
            left.created_at
                .as_datetime()
                .cmp(right.created_at.as_datetime())
                .then_with(|| left.id.to_string().cmp(&right.id.to_string()))
        });

        assert_eq!(first_list, expected);
        assert_eq!(second_list, first_list);
        reopened_pool.close().await;
    }

    fn valid_request(
        display_name: &str,
        model: &str,
        instructions: &str,
    ) -> CreateAgentUserRequest {
        valid_request_with_role(
            display_name,
            model,
            instructions,
            "Pragmatic implementation partner",
        )
    }

    fn valid_request_with_role(
        display_name: &str,
        model: &str,
        instructions: &str,
        role_summary: &str,
    ) -> CreateAgentUserRequest {
        CreateAgentUserRequest {
            display_name: display_name.to_owned(),
            model: model.to_owned(),
            role_summary: role_summary.to_owned(),
            instructions: instructions.to_owned(),
        }
    }

    async fn open_test_database() -> (TempDir, SqlitePool) {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let database_path: PathBuf = temporary_directory.path().join("agent-users.sqlite3");
        let pool = crate::database::open_test_database(&database_path)
            .await
            .expect("temporary database should bootstrap");

        (temporary_directory, pool)
    }
}
