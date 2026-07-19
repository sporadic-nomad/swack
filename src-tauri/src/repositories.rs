//! SQLite queries and transaction helpers; this is the only SQL-owning layer.

use std::path::Path;

use chrono::{DateTime, Utc};
use sqlx::{sqlite::SqliteRow, Row, SqlitePool};
use uuid::Uuid;

use crate::domain::{
    AgentSession, AgentSessionId, AgentSessionStatus, AgentUser, AgentUserId, AgentUserSummary,
    AppError, AppResult, Channel, ChannelId, ChannelMember, ChannelMemberSummary, ChannelSummary,
    Provider, Timestamp,
};

/// A channel directory already canonicalized and approved by the channel service.
///
/// The repository never accepts a UI-provided path string. The channel service
/// is responsible for checking that the original path exists, is a directory,
/// and has been canonicalized before creating this value. This type keeps that
/// trust boundary explicit until the service is introduced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanonicalWorkingDirectory(String);

impl CanonicalWorkingDirectory {
    /// Creates a repository-ready directory from the service's canonical path.
    ///
    /// Callers must pass the result of filesystem canonicalization. This
    /// constructor only checks the parts of that contract which are portable at
    /// the repository boundary; it deliberately does not perform filesystem IO.
    pub fn from_canonicalized_path(path: &Path) -> AppResult<Self> {
        if !path.is_absolute() {
            return Err(AppError::validation_with_message(
                "The working directory is invalid.",
            ));
        }

        let path = path.to_str().ok_or_else(|| {
            AppError::validation_with_message("The working directory is invalid.")
        })?;

        if path.is_empty() {
            return Err(AppError::validation_with_message(
                "The working directory is invalid.",
            ));
        }

        Ok(Self(path.to_owned()))
    }

    fn as_str(&self) -> &str {
        &self.0
    }
}

/// Values allocated and validated by the channel service before insertion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewChannel {
    pub id: ChannelId,
    pub name: String,
    pub working_directory: CanonicalWorkingDirectory,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// Values allocated by the service for an atomic channel invitation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAgentInvitation {
    pub channel_id: ChannelId,
    pub agent_user_id: AgentUserId,
    pub agent_session_id: AgentSessionId,
    pub joined_at: Timestamp,
}

/// The durable records created by an invitation transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedAgentInvitation {
    pub member: ChannelMember,
    pub session: AgentSession,
}

/// Inserts one immutable global Codex agent user.
///
/// No update or delete repository operation exists for agent users in V1.
pub async fn insert_agent_user(pool: &SqlitePool, agent_user: &AgentUser) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO agent_users (id, display_name, provider, model, instructions, created_at) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(agent_user.id.to_string())
    .bind(&agent_user.display_name)
    .bind(provider_to_sql(agent_user.provider))
    .bind(&agent_user.model)
    .bind(&agent_user.instructions)
    .bind(agent_user.created_at.as_datetime())
    .execute(pool)
    .await
    .map_err(AppError::from)?;

    Ok(())
}

/// Lists global agent users in creation order, with UUID order as a stable tie-breaker.
pub async fn list_agent_users(pool: &SqlitePool) -> AppResult<Vec<AgentUser>> {
    let rows = sqlx::query(
        "SELECT id, display_name, provider, model, instructions, created_at \
         FROM agent_users \
         ORDER BY created_at ASC, id ASC",
    )
    .fetch_all(pool)
    .await
    .map_err(AppError::from)?;

    rows.iter().map(decode_agent_user).collect()
}

/// Inserts one channel whose directory was already canonicalized by the service layer.
pub async fn insert_channel(pool: &SqlitePool, new_channel: &NewChannel) -> AppResult<Channel> {
    sqlx::query(
        "INSERT INTO channels (id, name, working_directory, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(new_channel.id.to_string())
    .bind(&new_channel.name)
    .bind(new_channel.working_directory.as_str())
    .bind(new_channel.created_at.as_datetime())
    .bind(new_channel.updated_at.as_datetime())
    .execute(pool)
    .await
    .map_err(AppError::from)?;

    Ok(Channel {
        id: new_channel.id,
        name: new_channel.name.clone(),
        working_directory: new_channel.working_directory.as_str().to_owned(),
        created_at: new_channel.created_at.clone(),
        updated_at: new_channel.updated_at.clone(),
    })
}

/// Lists every channel and its complete invited-agent summary in stable order.
///
/// The query intentionally returns all member data with the channel records so
/// a sidebar or channel view does not require one UI-driven query per channel.
pub async fn list_channels(pool: &SqlitePool) -> AppResult<Vec<ChannelSummary>> {
    let rows = sqlx::query(
        "SELECT \
             channels.id AS channel_id, \
             channels.name AS channel_name, \
             channels.working_directory AS channel_working_directory, \
             channels.created_at AS channel_created_at, \
             channels.updated_at AS channel_updated_at, \
             channel_agent_members.channel_id AS member_channel_id, \
             channel_agent_members.agent_user_id AS member_agent_user_id, \
             channel_agent_members.joined_at AS member_joined_at, \
             agent_users.id AS agent_user_id, \
             agent_users.display_name AS agent_user_display_name, \
             agent_users.provider AS agent_user_provider, \
             agent_users.model AS agent_user_model, \
             agent_sessions.id AS agent_session_id, \
             agent_sessions.status AS agent_session_status \
         FROM channels \
         LEFT JOIN channel_agent_members \
             ON channel_agent_members.channel_id = channels.id \
         LEFT JOIN agent_users \
             ON agent_users.id = channel_agent_members.agent_user_id \
         LEFT JOIN agent_sessions \
             ON agent_sessions.channel_id = channel_agent_members.channel_id \
             AND agent_sessions.agent_user_id = channel_agent_members.agent_user_id \
         ORDER BY \
             channels.created_at ASC, \
             channels.id ASC, \
             channel_agent_members.joined_at ASC, \
             channel_agent_members.agent_user_id ASC",
    )
    .fetch_all(pool)
    .await
    .map_err(AppError::from)?;

    let mut summaries = Vec::new();
    let mut current_channel_id = None;

    for row in &rows {
        let channel_id = decode_channel_id(row, "channel_id")?;
        if current_channel_id != Some(channel_id) {
            summaries.push(ChannelSummary {
                channel: decode_channel(row)?,
                members: Vec::new(),
            });
            current_channel_id = Some(channel_id);
        }

        if let Some(member) = decode_member_summary(row)? {
            let summary = summaries.last_mut().ok_or_else(AppError::internal)?;
            summary.members.push(member);
        }
    }

    Ok(summaries)
}

/// Atomically records an invitation and the idle Codex session it requires.
///
/// This only writes durable SQLite records. It has no runtime or provider side
/// effects, so inviting an agent never starts Codex.
pub async fn invite_agent_to_channel(
    pool: &SqlitePool,
    invitation: &NewAgentInvitation,
) -> AppResult<CreatedAgentInvitation> {
    let mut transaction = pool.begin().await.map_err(AppError::from)?;

    let member = ChannelMember {
        channel_id: invitation.channel_id,
        agent_user_id: invitation.agent_user_id,
        joined_at: invitation.joined_at.clone(),
    };
    // This single write is the authoritative invitation check. Its foreign
    // keys report absent channel or agent users as not-found, and its composite
    // primary key reports an existing invitation as a conflict. Avoiding
    // existence pre-reads keeps those checks atomic with the membership write.
    sqlx::query(
        "INSERT INTO channel_agent_members (channel_id, agent_user_id, joined_at) \
         VALUES (?, ?, ?)",
    )
    .bind(member.channel_id.to_string())
    .bind(member.agent_user_id.to_string())
    .bind(member.joined_at.as_datetime())
    .execute(&mut *transaction)
    .await
    .map_err(AppError::from)?;

    let session = AgentSession {
        id: invitation.agent_session_id,
        channel_id: invitation.channel_id,
        agent_user_id: invitation.agent_user_id,
        provider_session_id: None,
        status: AgentSessionStatus::Idle,
        last_delivered_seq: 0,
        last_completed_turn_seq: None,
        created_at: invitation.joined_at.clone(),
        updated_at: invitation.joined_at.clone(),
    };
    sqlx::query(
        "INSERT INTO agent_sessions ( \
             id, channel_id, agent_user_id, provider_session_id, status, \
             last_delivered_seq, last_completed_turn_seq, created_at, updated_at \
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(session.id.to_string())
    .bind(session.channel_id.to_string())
    .bind(session.agent_user_id.to_string())
    .bind(Option::<String>::None)
    .bind(agent_session_status_to_sql(session.status))
    .bind(0_i64)
    .bind(Option::<i64>::None)
    .bind(session.created_at.as_datetime())
    .bind(session.updated_at.as_datetime())
    .execute(&mut *transaction)
    .await
    .map_err(AppError::from)?;

    transaction.commit().await.map_err(AppError::from)?;

    Ok(CreatedAgentInvitation { member, session })
}

fn decode_agent_user(row: &SqliteRow) -> AppResult<AgentUser> {
    Ok(AgentUser {
        id: decode_agent_user_id(row, "id")?,
        display_name: decode_string(row, "display_name")?,
        provider: decode_provider(row, "provider")?,
        model: decode_string(row, "model")?,
        instructions: decode_string(row, "instructions")?,
        created_at: decode_timestamp(row, "created_at")?,
    })
}

fn decode_channel(row: &SqliteRow) -> AppResult<Channel> {
    Ok(Channel {
        id: decode_channel_id(row, "channel_id")?,
        name: decode_string(row, "channel_name")?,
        working_directory: decode_string(row, "channel_working_directory")?,
        created_at: decode_timestamp(row, "channel_created_at")?,
        updated_at: decode_timestamp(row, "channel_updated_at")?,
    })
}

fn decode_member_summary(row: &SqliteRow) -> AppResult<Option<ChannelMemberSummary>> {
    let member_agent_user_id: Option<String> = row
        .try_get("member_agent_user_id")
        .map_err(AppError::from)?;
    if member_agent_user_id.is_none() {
        return Ok(None);
    }

    let member = ChannelMember {
        channel_id: decode_channel_id(row, "member_channel_id")?,
        agent_user_id: decode_agent_user_id(row, "member_agent_user_id")?,
        joined_at: decode_timestamp(row, "member_joined_at")?,
    };
    let agent_user = AgentUserSummary {
        id: decode_agent_user_id(row, "agent_user_id")?,
        display_name: decode_string(row, "agent_user_display_name")?,
        provider: decode_provider(row, "agent_user_provider")?,
        model: decode_string(row, "agent_user_model")?,
    };

    Ok(Some(ChannelMemberSummary {
        member,
        agent_user,
        agent_session_id: decode_agent_session_id(row, "agent_session_id")?,
        session_status: decode_agent_session_status(row, "agent_session_status")?,
    }))
}

fn decode_channel_id(row: &SqliteRow, column: &str) -> AppResult<ChannelId> {
    decode_uuid(row, column).map(ChannelId::from_uuid)
}

fn decode_agent_user_id(row: &SqliteRow, column: &str) -> AppResult<AgentUserId> {
    decode_uuid(row, column).map(AgentUserId::from_uuid)
}

fn decode_agent_session_id(row: &SqliteRow, column: &str) -> AppResult<AgentSessionId> {
    decode_uuid(row, column).map(AgentSessionId::from_uuid)
}

fn decode_uuid(row: &SqliteRow, column: &str) -> AppResult<Uuid> {
    Uuid::parse_str(&decode_string(row, column)?).map_err(|_| AppError::internal())
}

fn decode_string(row: &SqliteRow, column: &str) -> AppResult<String> {
    row.try_get(column).map_err(AppError::from)
}

fn decode_timestamp(row: &SqliteRow, column: &str) -> AppResult<Timestamp> {
    let timestamp: DateTime<Utc> = row.try_get(column).map_err(AppError::from)?;
    Timestamp::try_from(timestamp).map_err(|_| AppError::internal())
}

fn decode_provider(row: &SqliteRow, column: &str) -> AppResult<Provider> {
    match decode_string(row, column)?.as_str() {
        "codex" => Ok(Provider::Codex),
        _ => Err(AppError::internal()),
    }
}

fn decode_agent_session_status(row: &SqliteRow, column: &str) -> AppResult<AgentSessionStatus> {
    match decode_string(row, column)?.as_str() {
        "idle" => Ok(AgentSessionStatus::Idle),
        "queued" => Ok(AgentSessionStatus::Queued),
        "starting" => Ok(AgentSessionStatus::Starting),
        "running" => Ok(AgentSessionStatus::Running),
        "failed" => Ok(AgentSessionStatus::Failed),
        "needs_rebuild" => Ok(AgentSessionStatus::NeedsRebuild),
        _ => Err(AppError::internal()),
    }
}

const fn provider_to_sql(provider: Provider) -> &'static str {
    match provider {
        Provider::Codex => "codex",
    }
}

const fn agent_session_status_to_sql(status: AgentSessionStatus) -> &'static str {
    match status {
        AgentSessionStatus::Idle => "idle",
        AgentSessionStatus::Queued => "queued",
        AgentSessionStatus::Starting => "starting",
        AgentSessionStatus::Running => "running",
        AgentSessionStatus::Failed => "failed",
        AgentSessionStatus::NeedsRebuild => "needs_rebuild",
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use chrono::{TimeZone, Utc};
    use sqlx::SqlitePool;
    use tempfile::TempDir;

    use super::*;

    #[tokio::test]
    async fn agent_users_insert_and_list_with_uuid_tie_breaking() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let first_agent = agent_user("First", 1);
        let second_agent = agent_user("Second", 1);
        let mut expected = vec![first_agent.clone(), second_agent.clone()];
        expected.sort_by_key(|agent_user| agent_user.id.to_string());

        insert_agent_user(&pool, &second_agent)
            .await
            .expect("agent user insertion should succeed");
        insert_agent_user(&pool, &first_agent)
            .await
            .expect("agent user insertion should succeed");

        assert_eq!(
            list_agent_users(&pool)
                .await
                .expect("agent users should list"),
            expected,
            "creation time and UUID tie-breaker define the public list order"
        );
    }

    #[tokio::test]
    async fn channels_list_with_stable_member_summaries_and_idle_sessions() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let first_channel = new_channel("First", "/workspace/first", 1);
        let second_channel = new_channel("Second", "/workspace/second", 1);
        insert_channel(&pool, &second_channel)
            .await
            .expect("second channel insertion should succeed");
        insert_channel(&pool, &first_channel)
            .await
            .expect("first channel insertion should succeed");

        let first_agent = agent_user("First agent", 1);
        let second_agent = agent_user("Second agent", 1);
        insert_agent_user(&pool, &second_agent)
            .await
            .expect("agent user insertion should succeed");
        insert_agent_user(&pool, &first_agent)
            .await
            .expect("agent user insertion should succeed");

        let first_invitation = invitation(first_channel.id, first_agent.id, 3);
        let second_invitation = invitation(first_channel.id, second_agent.id, 3);
        let first_created = invite_agent_to_channel(&pool, &first_invitation)
            .await
            .expect("first invitation should succeed");
        let second_created = invite_agent_to_channel(&pool, &second_invitation)
            .await
            .expect("second invitation should succeed");

        assert_idle_session(&first_created.session, &first_invitation);
        assert_idle_session(&second_created.session, &second_invitation);

        let channels = list_channels(&pool)
            .await
            .expect("channels should list with their summaries");
        let mut expected_channel_ids = vec![first_channel.id, second_channel.id];
        expected_channel_ids.sort_by_key(|channel_id| channel_id.to_string());
        assert_eq!(
            channels
                .iter()
                .map(|summary| summary.channel.id)
                .collect::<Vec<_>>(),
            expected_channel_ids,
            "channels use creation time and UUID tie-breaker order"
        );

        let first_summary = channels
            .iter()
            .find(|summary| summary.channel.id == first_channel.id)
            .expect("the first channel should be present");
        assert_eq!(first_summary.channel.name, "First");
        let mut expected_member_ids = vec![first_agent.id, second_agent.id];
        expected_member_ids.sort_by_key(|agent_user_id| agent_user_id.to_string());
        assert_eq!(
            first_summary
                .members
                .iter()
                .map(|summary| summary.agent_user.id)
                .collect::<Vec<_>>(),
            expected_member_ids,
            "members use invitation time and agent UUID tie-breaker order"
        );
        let first_member_summary = first_summary
            .members
            .iter()
            .find(|summary| summary.member == first_created.member)
            .expect("the first invitation should be listed");
        assert_eq!(
            first_member_summary.agent_session_id,
            first_created.session.id
        );
        assert_eq!(
            first_member_summary.session_status,
            AgentSessionStatus::Idle
        );
        assert!(
            channels
                .iter()
                .find(|summary| summary.channel.id == second_channel.id)
                .expect("the second channel should be present")
                .members
                .is_empty(),
            "empty channels still list"
        );
    }

    #[tokio::test]
    async fn duplicate_invitation_returns_a_stable_conflict() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let channel = new_channel("Channel", "/workspace/channel", 1);
        let agent = agent_user("Agent", 1);
        insert_channel(&pool, &channel)
            .await
            .expect("channel insertion should succeed");
        insert_agent_user(&pool, &agent)
            .await
            .expect("agent insertion should succeed");

        let first = invitation(channel.id, agent.id, 2);
        invite_agent_to_channel(&pool, &first)
            .await
            .expect("first invitation should succeed");

        let duplicate = invitation(channel.id, agent.id, 3);
        assert_eq!(
            invite_agent_to_channel(&pool, &duplicate)
                .await
                .expect_err("a duplicate membership must be rejected"),
            AppError::conflict()
        );
    }

    #[tokio::test]
    async fn invitation_requires_existing_channel_and_agent_user() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let channel = new_channel("Channel", "/workspace/channel", 1);
        let agent = agent_user("Agent", 1);
        insert_channel(&pool, &channel)
            .await
            .expect("channel insertion should succeed");
        insert_agent_user(&pool, &agent)
            .await
            .expect("agent insertion should succeed");

        assert_eq!(
            invite_agent_to_channel(&pool, &invitation(ChannelId::new(), agent.id, 2),)
                .await
                .expect_err("an invitation needs an existing channel"),
            AppError::not_found()
        );
        assert_eq!(
            invite_agent_to_channel(&pool, &invitation(channel.id, AgentUserId::new(), 3),)
                .await
                .expect_err("an invitation needs an existing agent user"),
            AppError::not_found()
        );

        let channels = list_channels(&pool)
            .await
            .expect("channels should remain readable after rejected invitations");
        assert!(
            channels
                .iter()
                .find(|summary| summary.channel.id == channel.id)
                .expect("the existing channel should be listed")
                .members
                .is_empty(),
            "foreign-key failures must not create a membership or session"
        );
    }

    #[tokio::test]
    async fn invitation_rolls_back_membership_when_session_insert_fails() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let existing_channel = new_channel("Existing", "/workspace/existing", 1);
        let target_channel = new_channel("Target", "/workspace/target", 2);
        let existing_agent = agent_user("Existing agent", 1);
        let target_agent = agent_user("Target agent", 2);

        insert_channel(&pool, &existing_channel)
            .await
            .expect("existing channel insertion should succeed");
        insert_channel(&pool, &target_channel)
            .await
            .expect("target channel insertion should succeed");
        insert_agent_user(&pool, &existing_agent)
            .await
            .expect("existing agent insertion should succeed");
        insert_agent_user(&pool, &target_agent)
            .await
            .expect("target agent insertion should succeed");

        let existing_invitation = invitation(existing_channel.id, existing_agent.id, 3);
        invite_agent_to_channel(&pool, &existing_invitation)
            .await
            .expect("existing invitation should succeed");

        // Reusing an existing session primary key deterministically fails after
        // the target membership insert, without depending on a concurrent race.
        let conflicting_session = NewAgentInvitation {
            channel_id: target_channel.id,
            agent_user_id: target_agent.id,
            agent_session_id: existing_invitation.agent_session_id,
            joined_at: timestamp(4),
        };
        assert_eq!(
            invite_agent_to_channel(&pool, &conflicting_session)
                .await
                .expect_err("the duplicate session ID should fail the transaction"),
            AppError::conflict()
        );

        let channels = list_channels(&pool)
            .await
            .expect("channels should remain readable after rollback");
        let target_summary = channels
            .iter()
            .find(|summary| summary.channel.id == target_channel.id)
            .expect("target channel should still exist");
        assert!(
            target_summary.members.is_empty(),
            "the failed session insert must roll back the membership written before it"
        );
    }

    async fn open_repository_test_database() -> (TempDir, SqlitePool) {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let database_path = temporary_directory.path().join("repository-test.sqlite3");
        let pool = crate::database::open_test_database(&database_path)
            .await
            .expect("migrated temporary database should open");

        (temporary_directory, pool)
    }

    fn agent_user(display_name: &str, timestamp_second: u32) -> AgentUser {
        AgentUser {
            id: AgentUserId::new(),
            display_name: display_name.to_owned(),
            provider: Provider::Codex,
            model: "gpt-5-codex".to_owned(),
            instructions: "Implement the requested task.".to_owned(),
            created_at: timestamp(timestamp_second),
        }
    }

    fn new_channel(name: &str, directory: &str, timestamp_second: u32) -> NewChannel {
        NewChannel {
            id: ChannelId::new(),
            name: name.to_owned(),
            working_directory: CanonicalWorkingDirectory::from_canonicalized_path(Path::new(
                directory,
            ))
            .expect("test path should be absolute"),
            created_at: timestamp(timestamp_second),
            updated_at: timestamp(timestamp_second),
        }
    }

    fn invitation(
        channel_id: ChannelId,
        agent_user_id: AgentUserId,
        timestamp_second: u32,
    ) -> NewAgentInvitation {
        NewAgentInvitation {
            channel_id,
            agent_user_id,
            agent_session_id: AgentSessionId::new(),
            joined_at: timestamp(timestamp_second),
        }
    }

    fn timestamp(second: u32) -> Timestamp {
        Timestamp::try_from(
            Utc.with_ymd_and_hms(2026, 7, 19, 0, 0, second)
                .single()
                .expect("test timestamp should be valid"),
        )
        .expect("test timestamp should be within the persistence range")
    }

    fn assert_idle_session(session: &AgentSession, invitation: &NewAgentInvitation) {
        assert_eq!(session.channel_id, invitation.channel_id);
        assert_eq!(session.agent_user_id, invitation.agent_user_id);
        assert_eq!(session.id, invitation.agent_session_id);
        assert_eq!(session.status, AgentSessionStatus::Idle);
        assert_eq!(session.last_delivered_seq, 0);
        assert_eq!(session.last_completed_turn_seq, None);
        assert_eq!(session.provider_session_id, None);
        assert_eq!(session.created_at, invitation.joined_at);
        assert_eq!(session.updated_at, invitation.joined_at);
    }
}
