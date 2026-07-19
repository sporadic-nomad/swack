//! Immutable agent-user workflows that validate requests before durable writes.

use sqlx::SqlitePool;

use crate::{
    app_state::AppState,
    domain::{
        AgentUser, AgentUserId, AppError, AppResult, CreateAgentUserRequest,
        CreateAgentUserResponse, ListAgentUsersRequest, ListAgentUsersResponse, Provider,
        Timestamp,
    },
    repositories,
};

/// Application service for reusable, immutable V1 Codex agent users.
///
/// The service owns request validation, server-assigned values, and the
/// availability gate. SQL remains in [`repositories`].
pub struct AgentUserService<'a> {
    pool: &'a SqlitePool,
}

impl<'a> AgentUserService<'a> {
    /// Creates the service from the managed durable database pool.
    pub const fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Validates and persists a new immutable Codex agent user.
    ///
    /// Validation completes before the availability gate or any database work.
    /// The server owns the agent ID, provider, and creation timestamp.
    pub async fn create_agent_user(
        &self,
        app_state: &AppState,
        request: CreateAgentUserRequest,
    ) -> AppResult<CreateAgentUserResponse> {
        let agent_user = NewAgentUser::from_request(request)?.into_agent_user()?;

        app_state.gate_mutating_operation().await?;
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
}

/// Validated client-provided values before the service assigns server-owned fields.
struct NewAgentUser {
    display_name: String,
    model: String,
    instructions: String,
}

impl NewAgentUser {
    fn from_request(request: CreateAgentUserRequest) -> AppResult<Self> {
        Ok(Self {
            display_name: normalize_required_text(
                request.display_name,
                "The agent user display name is invalid.",
            )?,
            model: normalize_required_text(request.model, "The agent user model is invalid.")?,
            instructions: normalize_required_text(
                request.instructions,
                "The agent user instructions are invalid.",
            )?,
        })
    }

    fn into_agent_user(self) -> AppResult<AgentUser> {
        Ok(AgentUser {
            id: AgentUserId::new(),
            display_name: self.display_name,
            provider: Provider::Codex,
            model: self.model,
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
fn normalize_required_text(value: String, error_message: &'static str) -> AppResult<String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(AppError::validation_with_message(error_message));
    }

    Ok(value.to_owned())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use tempfile::TempDir;

    use super::*;
    use crate::domain::{AppErrorCode, CodexAvailability, CodexUnavailableReason};

    #[tokio::test]
    async fn invalid_agent_user_values_return_validation_without_writing() {
        let (_temporary_directory, pool) = open_test_database().await;
        let unavailable_state = unavailable_app_state();
        let service = AgentUserService::new(&pool);

        for request in [
            valid_request("   ", "gpt-5-codex", "Review the changes."),
            valid_request("Review agent", "\u{2003}\n\t", "Review the changes."),
            valid_request("Review agent", "gpt-5-codex", " \n\u{2003}\t "),
        ] {
            let error = service
                .create_agent_user(&unavailable_state, request)
                .await
                .expect_err("blank required values must fail before the availability gate");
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
    async fn unavailable_codex_rejects_create_without_writing_but_allows_listing() {
        let (_temporary_directory, pool) = open_test_database().await;
        let unavailable_state = unavailable_app_state();
        let service = AgentUserService::new(&pool);

        assert_eq!(
            service
                .create_agent_user(
                    &unavailable_state,
                    valid_request(
                        "Review agent",
                        "gpt-5-codex",
                        "Review the requested changes."
                    )
                )
                .await
                .expect_err("unavailable Codex must reject mutation"),
            AppError::unavailable()
        );
        assert_eq!(
            service
                .list_agent_users(ListAgentUsersRequest {})
                .await
                .expect("read-only listing remains available")
                .agent_users,
            Vec::new()
        );
    }

    #[tokio::test]
    async fn created_agent_users_survive_reopening_and_list_in_stable_order() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let database_path = temporary_directory.path().join("agent-users.sqlite3");
        let pool = crate::database::open_test_database(&database_path)
            .await
            .expect("migrated temporary database should open");
        let available_state = available_app_state();
        let service = AgentUserService::new(&pool);

        let first = service
            .create_agent_user(
                &available_state,
                valid_request(
                    "  Review  agent  ",
                    "  gpt-5-codex  ",
                    "\n  Review the first change.\n\nKeep interior formatting.  \n",
                ),
            )
            .await
            .expect("a valid agent user should persist")
            .agent_user;
        let second = service
            .create_agent_user(
                &available_state,
                valid_request(
                    "Build agent",
                    "gpt-5-codex",
                    "Implement the requested task.",
                ),
            )
            .await
            .expect("a second valid agent user should persist")
            .agent_user;

        assert_eq!(first.provider, Provider::Codex);
        assert_eq!(first.display_name, "Review  agent");
        assert_eq!(first.model, "gpt-5-codex");
        assert_eq!(
            first.instructions,
            "Review the first change.\n\nKeep interior formatting."
        );
        assert_ne!(first.id, second.id, "the service assigns a fresh UUID");

        pool.close().await;
        let reopened_pool = crate::database::open_test_database(&database_path)
            .await
            .expect("migrated database should reopen");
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
        CreateAgentUserRequest {
            display_name: display_name.to_owned(),
            model: model.to_owned(),
            instructions: instructions.to_owned(),
        }
    }

    async fn open_test_database() -> (TempDir, SqlitePool) {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let database_path: PathBuf = temporary_directory.path().join("agent-users.sqlite3");
        let pool = crate::database::open_test_database(&database_path)
            .await
            .expect("migrated temporary database should open");

        (temporary_directory, pool)
    }

    fn available_app_state() -> AppState {
        AppState::with_availability_for_testing(CodexAvailability::Available {
            version: "codex-cli 1.0.0".to_owned(),
        })
    }

    fn unavailable_app_state() -> AppState {
        AppState::with_availability_for_testing(CodexAvailability::Unavailable {
            reason: CodexUnavailableReason::NotFound,
        })
    }
}
