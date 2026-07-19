//! Channel workflows that validate user input before durable repository writes.

use std::{
    fs,
    path::{Path, PathBuf},
};

use sqlx::SqlitePool;

use crate::{
    app_state::AppState,
    domain::{
        AgentSessionId, AppError, AppResult, ChannelId, CreateChannelRequest,
        CreateChannelResponse, InviteAgentToChannelRequest, InviteAgentToChannelResponse,
        ListChannelsRequest, ListChannelsResponse, Timestamp,
    },
    repositories::{self, CanonicalWorkingDirectory, NewAgentInvitation, NewChannel},
};

/// Application service for durable channels and their invited agent sessions.
///
/// This service owns all input validation and server-assigned values. The
/// repository owns the SQLite writes, including the invitation transaction.
pub struct ChannelService<'a> {
    pool: &'a SqlitePool,
}

impl<'a> ChannelService<'a> {
    /// Creates the service from the managed durable database pool.
    pub const fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Validates and persists a channel with an existing canonical directory.
    ///
    /// The selected directory is the Codex working context, not a sandbox or
    /// a security boundary. No Codex process starts as part of this workflow.
    pub async fn create_channel(
        &self,
        app_state: &AppState,
        request: CreateChannelRequest,
    ) -> AppResult<CreateChannelResponse> {
        app_state.gate_mutating_operation().await?;

        let new_channel = NewChannelInput::from_request(request)?.into_new_channel()?;
        let channel = repositories::insert_channel(self.pool, &new_channel).await?;

        Ok(CreateChannelResponse { channel })
    }

    /// Lists every persisted channel with its complete invited-agent summary.
    ///
    /// Read-only listing deliberately remains usable when Codex is unavailable.
    pub async fn list_channels(
        &self,
        _request: ListChannelsRequest,
    ) -> AppResult<ListChannelsResponse> {
        Ok(ListChannelsResponse {
            channels: repositories::list_channels(self.pool).await?,
        })
    }

    /// Atomically invites an agent user and creates its idle durable session.
    ///
    /// The repository verifies both durable IDs through foreign keys and turns
    /// an existing invitation into the stable conflict error. This only writes
    /// SQLite records; it does not start Codex or wake a runtime worker.
    pub async fn invite_agent_to_channel(
        &self,
        app_state: &AppState,
        request: InviteAgentToChannelRequest,
    ) -> AppResult<InviteAgentToChannelResponse> {
        app_state.gate_mutating_operation().await?;

        let invitation = NewAgentInvitation {
            channel_id: request.channel_id,
            agent_user_id: request.agent_user_id,
            agent_session_id: AgentSessionId::new(),
            joined_at: Timestamp::now()?,
        };
        let created_invitation =
            repositories::invite_agent_to_channel(self.pool, &invitation).await?;

        Ok(InviteAgentToChannelResponse {
            member: created_invitation.member,
            session: created_invitation.session,
        })
    }
}

/// Validated channel input before server-owned values are assigned.
struct NewChannelInput {
    name: String,
    working_directory: CanonicalWorkingDirectory,
}

impl NewChannelInput {
    fn from_request(request: CreateChannelRequest) -> AppResult<Self> {
        Ok(Self {
            name: normalize_channel_name(request.name)?,
            working_directory: canonicalize_working_directory(PathBuf::from(
                request.working_directory,
            ))?,
        })
    }

    fn into_new_channel(self) -> AppResult<NewChannel> {
        let created_at = Timestamp::now()?;

        Ok(NewChannel {
            id: ChannelId::new(),
            name: self.name,
            working_directory: self.working_directory,
            created_at: created_at.clone(),
            updated_at: created_at,
        })
    }
}

/// Trims only surrounding Unicode whitespace from the required channel name.
fn normalize_channel_name(value: String) -> AppResult<String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(AppError::validation_with_message(
            "The channel name is invalid.",
        ));
    }

    Ok(value.to_owned())
}

/// Validates an existing absolute directory and persists its canonical path.
///
/// Absolute-path validation happens before canonicalization so a relative path
/// can never gain acceptance merely because `canonicalize` resolves it against
/// the desktop process's current directory. Metadata checks occur before and
/// after canonicalization to reject missing and non-directory inputs while
/// following a selected directory symlink to the canonical target.
fn canonicalize_working_directory(path: PathBuf) -> AppResult<CanonicalWorkingDirectory> {
    if !path.is_absolute() {
        return Err(invalid_working_directory());
    }

    validate_existing_directory(&path)?;
    let canonical_path = fs::canonicalize(path).map_err(|_| invalid_working_directory())?;
    validate_existing_directory(&canonical_path)?;

    CanonicalWorkingDirectory::from_canonicalized_path(&canonical_path)
        .map_err(|_| invalid_working_directory())
}

fn validate_existing_directory(path: &Path) -> AppResult<()> {
    let metadata = fs::metadata(path).map_err(|_| invalid_working_directory())?;
    if metadata.is_dir() {
        Ok(())
    } else {
        Err(invalid_working_directory())
    }
}

const fn invalid_working_directory() -> AppError {
    AppError::validation_with_message("The working directory is invalid.")
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use sqlx::SqlitePool;
    use tempfile::TempDir;

    use super::*;
    use crate::domain::{
        AgentSessionStatus, AgentUser, AgentUserId, AppErrorCode, CodexAvailability,
        CodexUnavailableReason, Provider,
    };

    #[tokio::test]
    async fn invalid_channel_names_and_working_directories_return_validation_without_writes() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let missing_directory = temporary_directory.path().join("missing");
        let file = temporary_directory.path().join("not-a-directory");
        fs::write(&file, "not a directory").expect("test file should write");
        let service = ChannelService::new(&pool);

        for request in [
            create_channel_request("  ", &workspace),
            CreateChannelRequest {
                name: "Project".to_owned(),
                working_directory: "relative/workspace".to_owned(),
            },
            create_channel_request("Project", &missing_directory),
            create_channel_request("Project", &file),
        ] {
            let error = service
                .create_channel(&available_app_state(), request)
                .await
                .expect_err("invalid channel input must fail before writing");
            assert_eq!(error.code, AppErrorCode::Validation);
            assert!(
                service
                    .list_channels(ListChannelsRequest {})
                    .await
                    .expect("read-only list should remain available")
                    .channels
                    .is_empty(),
                "invalid channel input must not write a channel"
            );
        }
    }

    #[tokio::test]
    async fn creates_a_trimmed_channel_with_a_canonical_existing_directory() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let expected_directory = fs::canonicalize(&workspace)
            .expect("test workspace should be canonicalizable")
            .to_string_lossy()
            .into_owned();
        let service = ChannelService::new(&pool);

        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("  Project  alpha  ", &workspace),
            )
            .await
            .expect("a valid channel should persist")
            .channel;

        assert_eq!(channel.name, "Project  alpha");
        assert_eq!(channel.working_directory, expected_directory);
        assert_eq!(channel.created_at, channel.updated_at);
        assert!(std::path::Path::new(&channel.working_directory).is_absolute());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn canonicalizes_a_selected_directory_symlink_to_its_target() {
        use std::os::unix::fs::symlink;

        let (temporary_directory, pool) = open_test_database().await;
        let target = create_workspace(&temporary_directory, "canonical-target");
        let selected_link = temporary_directory.path().join("selected-link");
        symlink(&target, &selected_link).expect("directory symlink should be created");
        let expected_directory = fs::canonicalize(&target)
            .expect("target should be canonicalizable")
            .to_string_lossy()
            .into_owned();

        let channel = ChannelService::new(&pool)
            .create_channel(
                &available_app_state(),
                create_channel_request("Symlinked project", &selected_link),
            )
            .await
            .expect("a directory symlink should be accepted")
            .channel;

        assert_eq!(channel.working_directory, expected_directory);
    }

    #[tokio::test]
    async fn unavailable_codex_rejects_channel_and_invitation_writes_but_allows_listing() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let missing_directory = temporary_directory.path().join("missing");
        let file = temporary_directory.path().join("not-a-directory");
        fs::write(&file, "not a directory").expect("test file should write");
        let service = ChannelService::new(&pool);

        for working_directory in [&workspace, &missing_directory, &file] {
            assert_eq!(
                service
                    .create_channel(
                        &unavailable_app_state(),
                        create_channel_request("Project", working_directory),
                    )
                    .await
                    .expect_err(
                        "unavailable Codex must reject channel creation before path validation"
                    ),
                AppError::unavailable()
            );
        }
        assert!(service
            .list_channels(ListChannelsRequest {})
            .await
            .expect("read-only list should remain available")
            .channels
            .is_empty());

        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("an available mutation should create the channel")
            .channel;
        let agent_user = insert_test_agent_user(&pool).await;

        assert_eq!(
            service
                .invite_agent_to_channel(
                    &unavailable_app_state(),
                    InviteAgentToChannelRequest {
                        channel_id: channel.id,
                        agent_user_id: agent_user.id,
                    },
                )
                .await
                .expect_err("unavailable Codex must reject invitation"),
            AppError::unavailable()
        );
        let listed = service
            .list_channels(ListChannelsRequest {})
            .await
            .expect("unavailable mode must retain channel reads");
        assert_eq!(listed.channels.len(), 1);
        assert!(listed.channels[0].members.is_empty());
    }

    #[tokio::test]
    async fn invitation_validates_unknown_ids_is_atomic_and_creates_exact_idle_session_fields() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let service = ChannelService::new(&pool);
        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("test channel should create")
            .channel;
        let agent_user = insert_test_agent_user(&pool).await;

        for request in [
            InviteAgentToChannelRequest {
                channel_id: channel.id,
                agent_user_id: AgentUserId::new(),
            },
            InviteAgentToChannelRequest {
                channel_id: ChannelId::new(),
                agent_user_id: agent_user.id,
            },
        ] {
            assert_eq!(
                service
                    .invite_agent_to_channel(&available_app_state(), request)
                    .await
                    .expect_err("unknown channel or agent ID must not be invited"),
                AppError::not_found()
            );
            assert!(
                service
                    .list_channels(ListChannelsRequest {})
                    .await
                    .expect("list should remain readable")
                    .channels[0]
                    .members
                    .is_empty(),
                "a failed invitation must roll back the membership and session"
            );
        }

        let invited = service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: agent_user.id,
                },
            )
            .await
            .expect("valid invitation should commit");

        assert_eq!(invited.member.channel_id, channel.id);
        assert_eq!(invited.member.agent_user_id, agent_user.id);
        assert_eq!(invited.session.channel_id, channel.id);
        assert_eq!(invited.session.agent_user_id, agent_user.id);
        assert_eq!(invited.session.provider_session_id, None);
        assert_eq!(invited.session.status, AgentSessionStatus::Idle);
        assert_eq!(invited.session.last_delivered_seq, 0);
        assert_eq!(invited.session.last_completed_turn_seq, None);
        assert_eq!(invited.session.created_at, invited.member.joined_at);
        assert_eq!(invited.session.updated_at, invited.member.joined_at);

        assert_eq!(
            service
                .invite_agent_to_channel(
                    &available_app_state(),
                    InviteAgentToChannelRequest {
                        channel_id: channel.id,
                        agent_user_id: agent_user.id,
                    },
                )
                .await
                .expect_err("an agent may only be invited once per channel"),
            AppError::conflict()
        );
        assert_eq!(
            service
                .list_channels(ListChannelsRequest {})
                .await
                .expect("list should remain readable")
                .channels[0]
                .members
                .len(),
            1,
            "a conflicting invitation must not create another session"
        );
    }

    #[tokio::test]
    async fn channels_and_member_summaries_survive_reopening() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let database_path = temporary_directory.path().join("channels.sqlite3");
        let workspace = create_workspace(&temporary_directory, "workspace");
        let pool = crate::database::open_test_database(&database_path)
            .await
            .expect("migrated temporary database should open");
        let service = ChannelService::new(&pool);
        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should persist")
            .channel;
        let agent_user = insert_test_agent_user(&pool).await;
        let invited = service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: agent_user.id,
                },
            )
            .await
            .expect("invitation should persist");

        pool.close().await;
        let reopened_pool = crate::database::open_test_database(&database_path)
            .await
            .expect("database should reopen");
        let listed = ChannelService::new(&reopened_pool)
            .list_channels(ListChannelsRequest {})
            .await
            .expect("channels should remain listable after reopening")
            .channels;

        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].channel, channel);
        assert_eq!(listed[0].members.len(), 1);
        assert_eq!(listed[0].members[0].member, invited.member);
        assert_eq!(listed[0].members[0].agent_user, (&agent_user).into());
        assert_eq!(listed[0].members[0].agent_session_id, invited.session.id);
        assert_eq!(
            listed[0].members[0].session_status,
            AgentSessionStatus::Idle
        );
        reopened_pool.close().await;
    }

    fn create_channel_request(
        name: &str,
        working_directory: &std::path::Path,
    ) -> CreateChannelRequest {
        CreateChannelRequest {
            name: name.to_owned(),
            working_directory: working_directory.to_string_lossy().into_owned(),
        }
    }

    fn create_workspace(temporary_directory: &TempDir, name: &str) -> PathBuf {
        let workspace = temporary_directory.path().join(name);
        fs::create_dir(&workspace).expect("test workspace should be created");
        workspace
    }

    async fn open_test_database() -> (TempDir, SqlitePool) {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let database_path = temporary_directory.path().join("channels.sqlite3");
        let pool = crate::database::open_test_database(&database_path)
            .await
            .expect("migrated temporary database should open");

        (temporary_directory, pool)
    }

    async fn insert_test_agent_user(pool: &SqlitePool) -> AgentUser {
        let agent_user = AgentUser {
            id: AgentUserId::new(),
            display_name: "Review agent".to_owned(),
            provider: Provider::Codex,
            model: "gpt-5-codex".to_owned(),
            instructions: "Review the requested changes.".to_owned(),
            created_at: Timestamp::now().expect("current timestamp should be persistable"),
        };
        repositories::insert_agent_user(pool, &agent_user)
            .await
            .expect("test agent user should persist");
        agent_user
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
