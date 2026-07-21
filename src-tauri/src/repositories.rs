//! SQLite queries and transaction helpers; this is the only SQL-owning layer.

use std::{collections::HashSet, path::Path, str::FromStr};

use chrono::{DateTime, Utc};
use sqlx::{sqlite::SqliteRow, Row, Sqlite, SqlitePool, Transaction};
use uuid::Uuid;

use crate::domain::{
    AgentJob, AgentJobId, AgentJobStatus, AgentSession, AgentSessionId, AgentSessionStatus,
    AgentUser, AgentUserId, AgentUserSummary, AppError, AppResult, Channel, ChannelEvent,
    ChannelEventId, ChannelEventPage, ChannelEventPayload, ChannelId, ChannelMember,
    ChannelMemberSummary, ChannelSummary, DeliveryReason, DeliveryReasons, DirectMessageSummary,
    EventAuthorType, EventPageDirection, EventPageRequest, MessageEventPayload, Provider,
    SanitizedFailure, SessionRebuiltEventPayload, Timestamp, ToolFinishedEventPayload, ToolOutcome,
    ToolStartedEventPayload, TurnFailedEventPayload, TurnFinishedEventPayload,
    TurnInterruptedEventPayload,
};

/// The inclusive bounds for one durable agent-delivery batch window.
///
/// A new batch delays provider delivery just enough for a local user to send a
/// short follow-up without agents reacting to the first message immediately.
const AGENT_DELIVERY_BATCH_MIN_SECONDS: i64 = 1;
const AGENT_DELIVERY_BATCH_MAX_SECONDS: i64 = 3;

/// Chooses the durable deadline for a newly created delivery batch.
///
/// Channel-event IDs are random V4 UUIDs, so their first byte provides a
/// random three-way choice without introducing another runtime-only source of
/// randomness. The selected deadline is persisted with the job and is never
/// recalculated when later activity joins the batch.
fn delivery_batch_deadline(
    activity_at: &Timestamp,
    event_id: ChannelEventId,
) -> AppResult<Timestamp> {
    let window_size =
        (AGENT_DELIVERY_BATCH_MAX_SECONDS - AGENT_DELIVERY_BATCH_MIN_SECONDS + 1) as u8;
    let delay_seconds = AGENT_DELIVERY_BATCH_MIN_SECONDS
        + i64::from(event_id.as_uuid().as_bytes()[0] % window_size);

    Timestamp::try_from(*activity_at.as_datetime() + chrono::Duration::seconds(delay_seconds))
}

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
///
/// Workspace channels always carry a selected or Swack-generated directory.
/// Direct messages may omit one until their user selects a project context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewChannel {
    pub id: ChannelId,
    pub name: String,
    pub working_directory: Option<CanonicalWorkingDirectory>,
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

/// Durable effects of publishing one member-joined activity after membership
/// creation. Once the channel has a local-user message, the joining session
/// receives a joined/history delivery and existing sessions receive a
/// roster-change delivery. Before that first message, the event is recorded
/// but no agent work is queued. Each affected session is returned with its
/// reconciled durable state for post-commit publication.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedMemberJoinedActivity {
    pub event: ChannelEvent,
    pub jobs: Vec<AgentJob>,
    pub sessions: Vec<AgentSession>,
}

/// One invitation and all of its initial durable delivery effects.
///
/// Membership, the joined event, bootstrap delivery, and roster refreshes are
/// committed together so observers can never see a member without the work
/// that initializes its agent session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedJoinedAgentInvitation {
    pub member: ChannelMember,
    pub session: AgentSession,
    pub activity: CreatedMemberJoinedActivity,
}

/// One new workspace channel and every initial member invitation committed with it.
///
/// Keeping these writes together ensures a newly created channel cannot be
/// observed without all of the agent sessions selected at creation time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedChannelWithJoinedInvitations {
    pub channel: Channel,
    pub invitations: Vec<CreatedJoinedAgentInvitation>,
    /// Final durable job values after initial membership activity. This is
    /// empty for a new channel until its first local-user message.
    pub initial_jobs: Vec<AgentJob>,
    /// Final durable session values after all initial invitations complete.
    pub initial_sessions: Vec<AgentSession>,
}

/// Values allocated by the service for a channel-backed direct message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDirectMessage {
    pub channel: NewChannel,
    pub agent_user_id: AgentUserId,
    pub agent_session_id: AgentSessionId,
    pub joined_at: Timestamp,
}

/// The result of creating an agent's unique direct-message conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectMessageCreation {
    Created {
        channel: Channel,
        invitation: CreatedAgentInvitation,
    },
    Existing {
        channel_id: ChannelId,
    },
}

/// A direct-message creation result that carries membership activity and any
/// delivery eligible after the local-user conversation-start boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectMessageDeliveryCreation {
    Created {
        channel: Channel,
        invitation: CreatedJoinedAgentInvitation,
    },
    Existing {
        channel_id: ChannelId,
    },
}

/// A canonical event whose sequence is allocated by the repository transaction.
///
/// The caller provides only already-trusted application values. The repository
/// validates the closed event payload again before it serializes it for SQLite
/// and allocates the per-channel sequence in the same statement that inserts it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewChannelEvent {
    pub id: ChannelEventId,
    pub channel_id: ChannelId,
    pub author_type: EventAuthorType,
    pub author_agent_user_id: Option<AgentUserId>,
    pub payload: ChannelEventPayload,
    pub created_at: Timestamp,
}

impl NewChannelEvent {
    fn validate(&self) -> AppResult<()> {
        ChannelEvent {
            id: self.id,
            channel_id: self.channel_id,
            // Sequence ownership is intentionally reserved for the repository.
            seq: 1,
            author_type: self.author_type,
            author_agent_user_id: self.author_agent_user_id,
            payload: self.payload.clone(),
            created_at: self.created_at.clone(),
        }
        .validate()
    }
}

/// Values for one newly queued durable agent job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewQueuedAgentJob {
    pub id: AgentJobId,
    pub agent_session_id: AgentSessionId,
    pub delivery_through_seq: u64,
    pub delivery_reasons: DeliveryReasons,
    pub bootstrap_history_through_seq: Option<u64>,
    pub eligible_at: Timestamp,
    pub created_at: Timestamp,
}

impl NewQueuedAgentJob {
    fn validate(&self) -> AppResult<()> {
        if self.delivery_through_seq == 0
            || self
                .bootstrap_history_through_seq
                .is_some_and(|sequence| sequence == 0 || sequence >= self.delivery_through_seq)
            || (self.bootstrap_history_through_seq.is_some()
                && !self.delivery_reasons.contains(DeliveryReason::Joined))
        {
            return Err(AppError::validation_with_message(
                "The delivery range is invalid.",
            ));
        }

        Ok(())
    }
}

/// An explicit, guarded replacement for an agent job's lifecycle state.
///
/// The caller supplies the complete durable lifecycle values it intends to
/// write. This avoids hidden timestamp, failure, or retry-count policy in the
/// SQL layer while still ensuring that the expected previous state matched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentJobTransition {
    pub expected_status: AgentJobStatus,
    pub next_status: AgentJobStatus,
    pub attempt_count: u32,
    pub failure: Option<SanitizedFailure>,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
}

impl AgentJobTransition {
    fn validate(&self) -> AppResult<()> {
        if let Some(failure) = &self.failure {
            failure.validate()?;
        }

        Ok(())
    }
}

/// An explicit, guarded replacement for the mutable non-cursor session state.
///
/// Delivery cursors use [`advance_agent_session_delivery_cursor`] instead so a
/// caller cannot accidentally advance one to a lifecycle event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSessionTransition {
    pub expected_status: AgentSessionStatus,
    pub next_status: AgentSessionStatus,
    pub provider_session_id: Option<String>,
    pub last_completed_turn_seq: Option<u64>,
    pub updated_at: Timestamp,
}

/// The durable records reserved for one runtime worker before it can invoke an adapter.
///
/// A claim has already committed the `queued` to `starting` transition for
/// both records. The runtime publishes those committed values, then performs
/// the separate `starting` to `running` transition immediately before loading
/// a prepared turn and invoking the adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimedAgentJob {
    pub job: AgentJob,
    pub session: AgentSession,
}

/// One bounded message row selected for a prepared provider turn.
///
/// Unlike a general transcript event, this deliberately contains no event JSON
/// or timestamp. The context query measures UTF-8 bytes in SQLite before it
/// returns text to Rust, so a legacy oversized row cannot become an unbounded
/// allocation on the provider-input path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedDeliveryContextMessage {
    pub sequence: u64,
    pub author_type: EventAuthorType,
    pub author_agent_user_id: Option<AgentUserId>,
    pub text: String,
}

/// The records committed when a running turn accepts its prepared prompt.
///
/// A delivery cursor has meaning only after the adapter has successfully
/// written and closed stdin. This result is emitted after its transaction has
/// committed, never as evidence that the provider completed the turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedTurnInput {
    pub session: AgentSession,
}

/// A compact, already-normalized tool event emitted by a running adapter.
///
/// The repository owns the translation to a canonical system event so callers
/// cannot accidentally persist provider command text, arguments, or output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentToolLifecycle {
    Started {
        tool_name: String,
        label: String,
    },
    Finished {
        tool_name: String,
        label: String,
        outcome: ToolOutcome,
    },
}

/// The durable records committed when a running turn completes successfully.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletedAgentTurn {
    pub message: ChannelEvent,
    pub turn_finished: ChannelEvent,
    pub job: AgentJob,
    pub session: AgentSession,
    /// Newly queued recipient deliveries caused by the visible agent message.
    ///
    /// These are committed with the message, so the runtime can publish and
    /// wake exactly the sessions that have durable follow-up work.
    pub downstream_deliveries: Vec<QueuedAgentDelivery>,
}

/// A queued delivery together with the recipient's reconciled session state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedAgentDelivery {
    pub job: AgentJob,
    pub session: AgentSession,
}

/// The committed terminal state for an optional-silence delivery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletedSilentAgentTurn {
    pub turn_finished: ChannelEvent,
    pub job: AgentJob,
    pub session: AgentSession,
}

/// The durable records committed when a running turn fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailedAgentTurn {
    pub turn_failed: ChannelEvent,
    pub job: AgentJob,
    pub session: AgentSession,
}

/// The committed state that lets a running job restart with a fresh provider session.
///
/// A saved provider conversation is only an optimization. When that provider
/// context is unavailable, the same durable running job retains ownership
/// while its provider ID and delivery cursor are reset. The next prepared turn
/// therefore reloads the complete canonical message transcript for a new
/// provider conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebuiltRunningAgentSession {
    pub event: ChannelEvent,
    pub job: AgentJob,
    pub session: AgentSession,
}

/// One durable turn that agent deactivation interrupted.
///
/// Its event and job have already committed. The caller may notify frontend
/// listeners only after it has also stopped the matching in-memory worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterruptedAgentTurn {
    pub event: ChannelEvent,
    pub job: AgentJob,
}

/// Durable effects of interrupting the current automatic agent work in one channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterruptedChannelAgents {
    pub interrupted_turns: Vec<InterruptedAgentTurn>,
    pub updated_sessions: Vec<AgentSession>,
}

/// The durable outcome of deactivating an agent profile.
///
/// Every active turn is made terminal in the same transaction as the profile
/// deactivation. The affected sessions are returned once each so callers can
/// stop their workers and publish the canonical committed states.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentUserDeactivation {
    pub interrupted_turns: Vec<InterruptedAgentTurn>,
    pub updated_sessions: Vec<AgentSession>,
    pub events: Vec<ChannelEvent>,
    pub deliveries: Vec<QueuedAgentDelivery>,
}

/// Durable records changed by one startup interruption recovery action.
///
/// The database initializer performs every recovery action in one transaction,
/// then returns these committed records to a caller that needs observability.
/// Opening the database itself has no frontend listener or runtime worker to
/// notify, so it deliberately does not replay interrupted work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupRecoveryRecord {
    pub event: ChannelEvent,
    pub job: AgentJob,
    pub session: AgentSession,
}

impl AgentSessionTransition {
    fn validate(&self) -> AppResult<()> {
        if let Some(provider_session_id) = &self.provider_session_id {
            if provider_session_id.is_empty()
                || provider_session_id.len() > 512
                || provider_session_id != provider_session_id.trim()
                || provider_session_id.starts_with('-')
                || provider_session_id.chars().any(char::is_control)
            {
                return Err(AppError::validation_with_message(
                    "The provider session ID is invalid.",
                ));
            }
        }

        Ok(())
    }
}

/// Inserts one global Codex agent user.
pub async fn insert_agent_user(pool: &SqlitePool, agent_user: &AgentUser) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO agent_users (id, display_name, provider, model, role_summary, instructions, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(agent_user.id.to_string())
    .bind(&agent_user.display_name)
    .bind(provider_to_sql(agent_user.provider))
    .bind(&agent_user.model)
    .bind(&agent_user.role_summary)
    .bind(&agent_user.instructions)
    .bind(agent_user.created_at.as_datetime())
    .execute(pool)
    .await
    .map_err(AppError::from)?;

    Ok(())
}

/// Lists active global agent users as public summaries in stable creation order.
///
/// This query intentionally excludes the private `instructions` column because
/// its result is returned by a frontend-facing command. Runtime preparation
/// reads the private profile through [`get_agent_user`] instead.
pub async fn list_agent_users(pool: &SqlitePool) -> AppResult<Vec<AgentUserSummary>> {
    let rows = sqlx::query(
        "SELECT id, display_name, provider, model, role_summary \
         FROM agent_users \
         WHERE is_deleted = 0 \
         ORDER BY created_at ASC, id ASC",
    )
    .fetch_all(pool)
    .await
    .map_err(AppError::from)?;

    rows.iter().map(decode_agent_user_summary).collect()
}

/// Reads one active global agent-user configuration by durable identity.
///
/// Runtime-only context assembly uses this rather than a frontend list result,
/// so the provider receives the stored display name, model, and instructions.
pub async fn get_agent_user(pool: &SqlitePool, agent_user_id: AgentUserId) -> AppResult<AgentUser> {
    let row = sqlx::query(
        "SELECT id, display_name, provider, model, role_summary, instructions, created_at \
         FROM agent_users \
         WHERE id = ? AND is_deleted = 0",
    )
    .bind(agent_user_id.to_string())
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)?
    .ok_or_else(AppError::not_found)?;

    decode_agent_user(&row)
}

/// Reads the private persona text for one active profile's focused local editor.
///
/// Public summary queries must continue to omit this column. The explicit
/// editor path is the only frontend-facing repository read for it.
pub async fn get_agent_user_instructions(
    pool: &SqlitePool,
    agent_user_id: AgentUserId,
) -> AppResult<String> {
    sqlx::query_scalar("SELECT instructions FROM agent_users WHERE id = ? AND is_deleted = 0")
        .bind(agent_user_id.to_string())
        .fetch_optional(pool)
        .await
        .map_err(AppError::from)?
        .ok_or_else(AppError::not_found)
}

/// Replaces the validated private persona text for one active profile.
pub async fn update_agent_user_instructions(
    pool: &SqlitePool,
    agent_user_id: AgentUserId,
    instructions: &str,
) -> AppResult<()> {
    let updated =
        sqlx::query("UPDATE agent_users SET instructions = ? WHERE id = ? AND is_deleted = 0")
            .bind(instructions)
            .bind(agent_user_id.to_string())
            .execute(pool)
            .await
            .map_err(AppError::from)?;

    if updated.rows_affected() == 1 {
        Ok(())
    } else {
        Err(AppError::not_found())
    }
}

/// Deactivates an agent profile and interrupts every active turn it owns.
///
/// A deleted profile stays referenced by immutable messages and sessions, but
/// it cannot be selected for new conversations or turn dispatch. The immediate
/// transaction serializes this state change with posts, retries, and workers.
/// Each queued, starting, or running job becomes terminal and adds one compact
/// interruption event before the profile becomes unavailable. Membership
/// departures and their downstream deliveries are committed in that same
/// transaction.
pub async fn deactivate_agent_user(
    pool: &SqlitePool,
    agent_user_id: AgentUserId,
) -> AppResult<AgentUserDeactivation> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    ensure_active_agent_user_in_transaction(&mut transaction, agent_user_id).await?;

    let rows = sqlx::query(
        "SELECT agent_jobs.id, agent_jobs.agent_session_id, agent_jobs.delivery_through_seq, \
                agent_jobs.delivery_reasons, agent_jobs.bootstrap_history_through_seq, \
                agent_jobs.eligible_at, agent_jobs.status, agent_jobs.attempt_count, \
                agent_jobs.failure_json, agent_jobs.started_at, agent_jobs.finished_at, \
                agent_jobs.created_at \
         FROM agent_jobs \
         INNER JOIN agent_sessions ON agent_sessions.id = agent_jobs.agent_session_id \
         WHERE agent_sessions.agent_user_id = ? \
           AND agent_jobs.status IN ('queued', 'starting', 'running') \
         ORDER BY agent_jobs.created_at ASC, agent_jobs.id ASC",
    )
    .bind(agent_user_id.to_string())
    .fetch_all(&mut *transaction)
    .await
    .map_err(AppError::from)?;

    let active_jobs = rows
        .iter()
        .map(decode_agent_job)
        .collect::<AppResult<Vec<_>>>()?;
    let deactivated_at = Timestamp::now()?;
    let interrupted_failure = SanitizedFailure::new(crate::domain::AgentFailureCode::Interrupted);
    let mut sessions = Vec::new();
    let mut session_ids = HashSet::new();
    let mut interrupted_turns = Vec::with_capacity(active_jobs.len());

    for job in active_jobs {
        if session_ids.insert(job.agent_session_id) {
            sessions.push(
                get_agent_session_by_id_in_transaction(&mut transaction, job.agent_session_id)
                    .await?,
            );
        }

        // The schema represents every terminal job with a start timestamp.
        // A queued delivery interrupted by profile deletion therefore starts
        // and finishes atomically at the durable deactivation boundary.
        let interrupted_started_at = job
            .started_at
            .clone()
            .or_else(|| Some(deactivated_at.clone()));
        let job_changed = transition_agent_job(
            &mut transaction,
            job.id,
            &AgentJobTransition {
                expected_status: job.status,
                next_status: AgentJobStatus::Interrupted,
                attempt_count: job.attempt_count,
                failure: Some(interrupted_failure.clone()),
                started_at: interrupted_started_at.clone(),
                finished_at: Some(deactivated_at.clone()),
            },
        )
        .await?;
        if !job_changed {
            return Err(AppError::conflict());
        }

        let event = append_channel_event(
            &mut transaction,
            &NewChannelEvent {
                id: ChannelEventId::new(),
                channel_id: sessions
                    .iter()
                    .find(|session| session.id == job.agent_session_id)
                    .ok_or_else(AppError::internal)?
                    .channel_id,
                author_type: EventAuthorType::System,
                author_agent_user_id: None,
                payload: ChannelEventPayload::TurnInterrupted(TurnInterruptedEventPayload {
                    agent_session_id: job.agent_session_id,
                    agent_job_id: job.id,
                    delivery_through_seq: job.delivery_through_seq,
                }),
                created_at: deactivated_at.clone(),
            },
        )
        .await?;
        interrupted_turns.push(InterruptedAgentTurn {
            event,
            job: AgentJob {
                status: AgentJobStatus::Interrupted,
                failure: Some(interrupted_failure.clone()),
                started_at: interrupted_started_at,
                finished_at: Some(deactivated_at.clone()),
                ..job
            },
        });
    }

    let mut updated_sessions = Vec::with_capacity(sessions.len());
    for session in sessions {
        let updated = sqlx::query(
            "UPDATE agent_sessions \
             SET status = 'failed', updated_at = ? \
             WHERE id = ?",
        )
        .bind(deactivated_at.as_datetime())
        .bind(session.id.to_string())
        .execute(&mut *transaction)
        .await
        .map_err(AppError::from)?;
        if updated.rows_affected() != 1 {
            return Err(AppError::conflict());
        }
        updated_sessions.push(AgentSession {
            status: AgentSessionStatus::Failed,
            updated_at: deactivated_at.clone(),
            ..session
        });
    }

    // Preserve immutable membership/history references, but publish a typed
    // roster departure and queue directory refreshes for the remaining active
    // participants before this profile disappears from future snapshots.
    let memberships = sqlx::query(
        "SELECT channel_id, id AS session_id FROM agent_sessions WHERE agent_user_id = ?",
    )
    .bind(agent_user_id.to_string())
    .fetch_all(&mut *transaction)
    .await
    .map_err(AppError::from)?;
    let occurred_at = Timestamp::now()?;
    let mut events = Vec::with_capacity(memberships.len());
    let mut deliveries = Vec::new();
    for membership in memberships {
        let channel_id = decode_channel_id(&membership, "channel_id")?;
        let session_id = decode_agent_session_id(&membership, "session_id")?;
        let event = append_channel_event(
            &mut transaction,
            &NewChannelEvent {
                id: ChannelEventId::new(),
                channel_id,
                author_type: EventAuthorType::System,
                author_agent_user_id: None,
                payload: ChannelEventPayload::MemberLeft(crate::domain::MemberLeftEventPayload {
                    agent_user_id,
                }),
                created_at: occurred_at.clone(),
            },
        )
        .await?;
        sqlx::query(
            "UPDATE channels SET participant_directory_version = participant_directory_version + 1, updated_at = ? WHERE id = ?",
        )
        .bind(occurred_at.as_datetime())
        .bind(channel_id.to_string())
        .execute(&mut *transaction)
        .await
        .map_err(AppError::from)?;
        let member_deliveries = append_activity_and_coalesce_deliveries(
            &mut transaction,
            &event,
            DeliveryReason::MembershipChanged,
            &occurred_at,
            Some(session_id),
            None,
        )
        .await?;
        events.push(event);
        deliveries.extend(member_deliveries);
    }

    let updated =
        sqlx::query("UPDATE agent_users SET is_deleted = 1 WHERE id = ? AND is_deleted = 0")
            .bind(agent_user_id.to_string())
            .execute(&mut *transaction)
            .await
            .map_err(AppError::from)?;
    if updated.rows_affected() != 1 {
        return Err(AppError::not_found());
    }

    transaction.commit().await.map_err(AppError::from)?;
    Ok(AgentUserDeactivation {
        interrupted_turns,
        updated_sessions,
        events,
        deliveries,
    })
}

/// Verifies that a profile is still available for a mutable agent workflow.
async fn ensure_active_agent_user_in_transaction(
    transaction: &mut Transaction<'_, Sqlite>,
    agent_user_id: AgentUserId,
) -> AppResult<()> {
    let active: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM agent_users WHERE id = ? AND is_deleted = 0 LIMIT 1")
            .bind(agent_user_id.to_string())
            .fetch_optional(&mut **transaction)
            .await
            .map_err(AppError::from)?;

    active.map(|_| ()).ok_or_else(AppError::not_found)
}

/// Inserts one channel whose optional directory was already canonicalized by the service layer.
pub async fn insert_channel(pool: &SqlitePool, new_channel: &NewChannel) -> AppResult<Channel> {
    let mut transaction = pool.begin().await.map_err(AppError::from)?;
    let channel = insert_channel_in_transaction(&mut transaction, new_channel).await?;
    transaction.commit().await.map_err(AppError::from)?;

    Ok(channel)
}

/// Creates a workspace channel and records its selected agents' membership activity.
///
/// The immediate transaction validates every selected active profile, writes
/// their memberships and sessions, and adds their member-joined activity before
/// the channel is committed. A new channel has no local-user message, so this
/// intentionally leaves every agent session idle. A missing or duplicate
/// profile rolls back the channel alongside every prior invitation in this
/// request.
pub async fn create_channel_with_joined_deliveries(
    pool: &SqlitePool,
    new_channel: &NewChannel,
    invitations: &[NewAgentInvitation],
    occurred_at: Timestamp,
) -> AppResult<CreatedChannelWithJoinedInvitations> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    let channel = insert_channel_in_transaction(&mut transaction, new_channel).await?;
    let mut created_invitations = Vec::with_capacity(invitations.len());

    for invitation in invitations {
        // The service creates these inputs from the channel ID it just
        // allocated. Treat a mismatched internal input as an invariant failure
        // instead of attaching an initial member to another channel.
        if invitation.channel_id != channel.id {
            return Err(AppError::internal());
        }

        let created = invite_agent_to_channel_in_transaction(&mut transaction, invitation).await?;
        let activity = append_member_joined_activity_in_transaction(
            &mut transaction,
            created.member.channel_id,
            created.member.agent_user_id,
            created.session.id,
            occurred_at.clone(),
        )
        .await?;
        let session =
            get_agent_session_by_id_in_transaction(&mut transaction, created.session.id).await?;
        created_invitations.push(CreatedJoinedAgentInvitation {
            member: created.member,
            session,
            activity,
        });
    }

    // Later initial invitations can coalesce an earlier participant's queued
    // job and update its session. Re-read all initial records so callers never
    // receive an intermediate state from the first invitation in the batch.
    let mut initial_job_ids = HashSet::new();
    let mut initial_jobs = Vec::new();
    let mut initial_sessions = Vec::with_capacity(created_invitations.len());
    for invitation in &created_invitations {
        for job in &invitation.activity.jobs {
            if initial_job_ids.insert(job.id) {
                initial_jobs.push(get_agent_job_in_transaction(&mut transaction, job.id).await?);
            }
        }
        initial_sessions.push(
            get_agent_session_by_id_in_transaction(&mut transaction, invitation.session.id).await?,
        );
    }
    // `member_joined` advances the channel timestamp. Return the final row,
    // not the DTO captured directly after the original INSERT.
    let channel = get_channel_in_transaction(&mut transaction, channel.id).await?;

    transaction.commit().await.map_err(AppError::from)?;
    Ok(CreatedChannelWithJoinedInvitations {
        channel,
        invitations: created_invitations,
        initial_jobs,
        initial_sessions,
    })
}

async fn insert_channel_in_transaction(
    transaction: &mut Transaction<'_, Sqlite>,
    new_channel: &NewChannel,
) -> AppResult<Channel> {
    sqlx::query(
        "INSERT INTO channels (id, name, working_directory, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(new_channel.id.to_string())
    .bind(&new_channel.name)
    .bind(
        new_channel
            .working_directory
            .as_ref()
            .map(CanonicalWorkingDirectory::as_str),
    )
    .bind(new_channel.created_at.as_datetime())
    .bind(new_channel.updated_at.as_datetime())
    .execute(&mut **transaction)
    .await
    .map_err(AppError::from)?;

    Ok(Channel {
        id: new_channel.id,
        name: new_channel.name.clone(),
        working_directory: new_channel
            .working_directory
            .as_ref()
            .map(|working_directory| working_directory.as_str().to_owned()),
        created_at: new_channel.created_at.clone(),
        updated_at: new_channel.updated_at.clone(),
    })
}

/// Reads one durable channel by its canonical identity.
pub async fn get_channel(pool: &SqlitePool, channel_id: ChannelId) -> AppResult<Channel> {
    let row = sqlx::query(
        "SELECT id AS channel_id, name AS channel_name, \
                working_directory AS channel_working_directory, \
                created_at AS channel_created_at, updated_at AS channel_updated_at \
         FROM channels \
         WHERE id = ?",
    )
    .bind(channel_id.to_string())
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)?
    .ok_or_else(AppError::not_found)?;

    decode_channel(&row)
}

/// Reads one channel inside a caller-owned transaction.
async fn get_channel_in_transaction(
    transaction: &mut Transaction<'_, Sqlite>,
    channel_id: ChannelId,
) -> AppResult<Channel> {
    let row = sqlx::query(
        "SELECT id AS channel_id, name AS channel_name, \
                working_directory AS channel_working_directory, \
                created_at AS channel_created_at, updated_at AS channel_updated_at \
         FROM channels \
         WHERE id = ?",
    )
    .bind(channel_id.to_string())
    .fetch_optional(&mut **transaction)
    .await
    .map_err(AppError::from)?
    .ok_or_else(AppError::not_found)?;

    decode_channel(&row)
}

/// Replaces the optional working context of one direct-message channel.
///
/// Workspace channels are deliberately excluded so their generated-or-selected
/// working directory remains immutable after creation. The service supplies a
/// canonical path when a context is selected; `None` restores a general chat.
pub async fn update_direct_message_working_directory(
    pool: &SqlitePool,
    channel_id: ChannelId,
    working_directory: Option<CanonicalWorkingDirectory>,
    updated_at: Timestamp,
) -> AppResult<Channel> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;

    let row = sqlx::query(
        "SELECT id AS channel_id, name AS channel_name, \
                working_directory AS channel_working_directory, \
                created_at AS channel_created_at, updated_at AS channel_updated_at \
         FROM channels \
         WHERE id = ? \
         AND EXISTS ( \
             SELECT 1 FROM direct_messages WHERE direct_messages.channel_id = channels.id \
         )",
    )
    .bind(channel_id.to_string())
    .fetch_optional(&mut *transaction)
    .await
    .map_err(AppError::from)?
    .ok_or_else(AppError::not_found)?;
    let current_channel = decode_channel(&row)?;

    sqlx::query("UPDATE channels SET working_directory = ?, updated_at = ? WHERE id = ?")
        .bind(
            working_directory
                .as_ref()
                .map(CanonicalWorkingDirectory::as_str),
        )
        .bind(updated_at.as_datetime())
        .bind(channel_id.to_string())
        .execute(&mut *transaction)
        .await
        .map_err(AppError::from)?;

    transaction.commit().await.map_err(AppError::from)?;
    Ok(Channel {
        working_directory: working_directory.map(|directory| directory.as_str().to_owned()),
        updated_at,
        ..current_channel
    })
}

/// Interrupts automatic agent work that is active at the instant of this call.
///
/// The immediate transaction records terminal jobs, interruption events, and
/// returned-idle sessions together. It does not alter the channel itself, so
/// later messages, invitations, and retries use their ordinary delivery flow.
pub async fn stop_channel_agents(
    pool: &SqlitePool,
    channel_id: ChannelId,
    stopped_at: Timestamp,
) -> AppResult<InterruptedChannelAgents> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    ensure_channel_exists_in_transaction(&mut transaction, channel_id).await?;

    let rows = sqlx::query(
        "SELECT agent_jobs.id, agent_jobs.agent_session_id, agent_jobs.delivery_through_seq, \
                agent_jobs.delivery_reasons, agent_jobs.bootstrap_history_through_seq, \
                agent_jobs.eligible_at, agent_jobs.status, agent_jobs.attempt_count, \
                agent_jobs.failure_json, agent_jobs.started_at, agent_jobs.finished_at, \
                agent_jobs.created_at \
         FROM agent_jobs \
         INNER JOIN agent_sessions ON agent_sessions.id = agent_jobs.agent_session_id \
         WHERE agent_sessions.channel_id = ? \
           AND agent_jobs.status IN ('queued', 'starting', 'running') \
         ORDER BY agent_jobs.created_at ASC, agent_jobs.id ASC",
    )
    .bind(channel_id.to_string())
    .fetch_all(&mut *transaction)
    .await
    .map_err(AppError::from)?;
    let active_jobs = rows
        .iter()
        .map(decode_agent_job)
        .collect::<AppResult<Vec<_>>>()?;
    let interrupted_failure = SanitizedFailure::new(crate::domain::AgentFailureCode::Interrupted);
    let mut sessions = Vec::new();
    let mut session_ids = HashSet::new();
    let mut interrupted_turns = Vec::with_capacity(active_jobs.len());

    for job in active_jobs {
        if session_ids.insert(job.agent_session_id) {
            sessions.push(
                get_agent_session_by_id_in_transaction(&mut transaction, job.agent_session_id)
                    .await?,
            );
        }

        // Terminal jobs always carry a start timestamp, including a queued
        // delivery that was halted before a provider process was started.
        let interrupted_started_at = job.started_at.clone().or_else(|| Some(stopped_at.clone()));
        if !transition_agent_job(
            &mut transaction,
            job.id,
            &AgentJobTransition {
                expected_status: job.status,
                next_status: AgentJobStatus::Interrupted,
                attempt_count: job.attempt_count,
                failure: Some(interrupted_failure.clone()),
                started_at: interrupted_started_at.clone(),
                finished_at: Some(stopped_at.clone()),
            },
        )
        .await?
        {
            return Err(AppError::conflict());
        }

        let event = append_channel_event(
            &mut transaction,
            &NewChannelEvent {
                id: ChannelEventId::new(),
                channel_id,
                author_type: EventAuthorType::System,
                author_agent_user_id: None,
                payload: ChannelEventPayload::TurnInterrupted(TurnInterruptedEventPayload {
                    agent_session_id: job.agent_session_id,
                    agent_job_id: job.id,
                    delivery_through_seq: job.delivery_through_seq,
                }),
                created_at: stopped_at.clone(),
            },
        )
        .await?;
        interrupted_turns.push(InterruptedAgentTurn {
            event,
            job: AgentJob {
                status: AgentJobStatus::Interrupted,
                failure: Some(interrupted_failure.clone()),
                started_at: interrupted_started_at,
                finished_at: Some(stopped_at.clone()),
                ..job
            },
        });
    }

    let mut updated_sessions = Vec::with_capacity(sessions.len());
    for session in sessions {
        let changed = sqlx::query(
            "UPDATE agent_sessions SET status = 'idle', updated_at = ? \
             WHERE id = ? AND status IN ('queued', 'starting', 'running')",
        )
        .bind(stopped_at.as_datetime())
        .bind(session.id.to_string())
        .execute(&mut *transaction)
        .await
        .map_err(AppError::from)?;
        if changed.rows_affected() != 1 {
            return Err(AppError::conflict());
        }
        updated_sessions.push(AgentSession {
            status: AgentSessionStatus::Idle,
            updated_at: stopped_at.clone(),
            ..session
        });
    }

    transaction.commit().await.map_err(AppError::from)?;
    Ok(InterruptedChannelAgents {
        interrupted_turns,
        updated_sessions,
    })
}

/// Returns the sessions that belong to one workspace channel.
///
/// This validates the workspace-channel boundary before a caller cancels its
/// in-memory workers. Direct messages deliberately remain outside this
/// operation because their one-agent mapping is a separate durable
/// conversation contract.
pub async fn list_workspace_channel_agent_session_ids(
    pool: &SqlitePool,
    channel_id: ChannelId,
) -> AppResult<Vec<AgentSessionId>> {
    let workspace_channel: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM channels \
         WHERE id = ? \
         AND NOT EXISTS ( \
             SELECT 1 FROM direct_messages WHERE direct_messages.channel_id = channels.id \
         ) \
         LIMIT 1",
    )
    .bind(channel_id.to_string())
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)?;
    if workspace_channel.is_none() {
        return Err(AppError::not_found());
    }

    let rows = sqlx::query("SELECT id FROM agent_sessions WHERE channel_id = ?")
        .bind(channel_id.to_string())
        .fetch_all(pool)
        .await
        .map_err(AppError::from)?;

    rows.iter()
        .map(|row| decode_agent_session_id(row, "id"))
        .collect()
}

/// Lists every durable session in one channel so its runtime workers can stop.
pub async fn list_channel_agent_session_ids(
    pool: &SqlitePool,
    channel_id: ChannelId,
) -> AppResult<Vec<AgentSessionId>> {
    ensure_channel_exists(pool, channel_id).await?;
    let rows = sqlx::query("SELECT id FROM agent_sessions WHERE channel_id = ?")
        .bind(channel_id.to_string())
        .fetch_all(pool)
        .await
        .map_err(AppError::from)?;
    rows.iter()
        .map(|row| decode_agent_session_id(row, "id"))
        .collect()
}

/// Permanently removes one workspace channel and all of its contents.
///
/// Direct messages deliberately remain outside this operation because their
/// one-agent mapping is a separate durable conversation contract. Jobs are
/// deleted regardless of their state; command callers stop any matching
/// in-memory workers before this transaction removes their durable records.
pub async fn delete_workspace_channel(pool: &SqlitePool, channel_id: ChannelId) -> AppResult<()> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;

    let workspace_channel: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM channels \
         WHERE id = ? \
         AND NOT EXISTS ( \
             SELECT 1 FROM direct_messages WHERE direct_messages.channel_id = channels.id \
         ) \
         LIMIT 1",
    )
    .bind(channel_id.to_string())
    .fetch_optional(&mut *transaction)
    .await
    .map_err(AppError::from)?;
    if workspace_channel.is_none() {
        return Err(AppError::not_found());
    }

    // The schema deliberately uses restrictive foreign keys for immutable
    // history. Delete each dependent table explicitly, preserving the direct
    // message mapping by excluding it above rather than ever removing it here.
    sqlx::query(
        "DELETE FROM agent_jobs \
         WHERE agent_session_id IN ( \
             SELECT id FROM agent_sessions WHERE channel_id = ? \
         )",
    )
    .bind(channel_id.to_string())
    .execute(&mut *transaction)
    .await
    .map_err(AppError::from)?;
    sqlx::query("DELETE FROM channel_events WHERE channel_id = ?")
        .bind(channel_id.to_string())
        .execute(&mut *transaction)
        .await
        .map_err(AppError::from)?;
    sqlx::query("DELETE FROM agent_sessions WHERE channel_id = ?")
        .bind(channel_id.to_string())
        .execute(&mut *transaction)
        .await
        .map_err(AppError::from)?;
    sqlx::query("DELETE FROM channel_agent_members WHERE channel_id = ?")
        .bind(channel_id.to_string())
        .execute(&mut *transaction)
        .await
        .map_err(AppError::from)?;
    let deletion = sqlx::query("DELETE FROM channels WHERE id = ?")
        .bind(channel_id.to_string())
        .execute(&mut *transaction)
        .await
        .map_err(AppError::from)?;
    if deletion.rows_affected() != 1 {
        return Err(AppError::not_found());
    }

    transaction.commit().await.map_err(AppError::from)?;
    Ok(())
}

/// Returns whether a channel is durably mapped as a private direct message.
pub async fn is_direct_message_channel(
    pool: &SqlitePool,
    channel_id: ChannelId,
) -> AppResult<bool> {
    let direct_message: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM direct_messages WHERE channel_id = ? LIMIT 1")
            .bind(channel_id.to_string())
            .fetch_optional(pool)
            .await
            .map_err(AppError::from)?;

    Ok(direct_message.is_some())
}

/// Lists workspace channels and direct messages from one consistent read snapshot.
///
/// A direct-message creation changes which of these two collections owns its
/// backing channel. Reading both queries in the same SQLite transaction keeps
/// a concurrent creation from surfacing that channel in both collections.
pub async fn list_channel_navigation_summaries(
    pool: &SqlitePool,
) -> AppResult<(Vec<ChannelSummary>, Vec<DirectMessageSummary>)> {
    let mut transaction = pool.begin().await.map_err(AppError::from)?;
    let channels = list_channels_in_transaction(&mut transaction).await?;
    let direct_messages = list_direct_messages_in_transaction(&mut transaction).await?;
    transaction.commit().await.map_err(AppError::from)?;

    Ok((channels, direct_messages))
}

/// Lists every workspace channel and its complete invited-agent summary in stable order.
///
/// The query intentionally returns all member data with the channel records so
/// a sidebar or channel view does not require one UI-driven query per channel.
pub async fn list_channels(pool: &SqlitePool) -> AppResult<Vec<ChannelSummary>> {
    let mut transaction = pool.begin().await.map_err(AppError::from)?;
    let channels = list_channels_in_transaction(&mut transaction).await?;
    transaction.commit().await.map_err(AppError::from)?;

    Ok(channels)
}

async fn list_channels_in_transaction(
    transaction: &mut Transaction<'_, Sqlite>,
) -> AppResult<Vec<ChannelSummary>> {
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
             agent_users.role_summary AS agent_user_role_summary, \
             agent_sessions.id AS agent_session_id, \
             agent_sessions.status AS agent_session_status \
         FROM channels \
         LEFT JOIN channel_agent_members \
             ON channel_agent_members.channel_id = channels.id \
             AND EXISTS ( \
                 SELECT 1 FROM agent_users \
                 WHERE agent_users.id = channel_agent_members.agent_user_id \
                   AND agent_users.is_deleted = 0 \
             ) \
         LEFT JOIN agent_users \
             ON agent_users.id = channel_agent_members.agent_user_id \
         LEFT JOIN agent_sessions \
             ON agent_sessions.channel_id = channel_agent_members.channel_id \
             AND agent_sessions.agent_user_id = channel_agent_members.agent_user_id \
         WHERE NOT EXISTS ( \
             SELECT 1 FROM direct_messages WHERE direct_messages.channel_id = channels.id \
         ) \
         ORDER BY \
             channels.created_at ASC, \
             channels.id ASC, \
             channel_agent_members.joined_at ASC, \
             channel_agent_members.agent_user_id ASC",
    )
    .fetch_all(&mut **transaction)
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

/// Lists private agent conversations separately from workspace channels.
pub async fn list_direct_messages(pool: &SqlitePool) -> AppResult<Vec<DirectMessageSummary>> {
    let mut transaction = pool.begin().await.map_err(AppError::from)?;
    let direct_messages = list_direct_messages_in_transaction(&mut transaction).await?;
    transaction.commit().await.map_err(AppError::from)?;

    Ok(direct_messages)
}

async fn list_direct_messages_in_transaction(
    transaction: &mut Transaction<'_, Sqlite>,
) -> AppResult<Vec<DirectMessageSummary>> {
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
             agent_users.role_summary AS agent_user_role_summary, \
             agent_sessions.id AS agent_session_id, \
             agent_sessions.status AS agent_session_status \
         FROM direct_messages \
         JOIN channels ON channels.id = direct_messages.channel_id \
         JOIN channel_agent_members \
             ON channel_agent_members.channel_id = direct_messages.channel_id \
             AND channel_agent_members.agent_user_id = direct_messages.agent_user_id \
         JOIN agent_users ON agent_users.id = direct_messages.agent_user_id \
         JOIN agent_sessions \
             ON agent_sessions.channel_id = direct_messages.channel_id \
             AND agent_sessions.agent_user_id = direct_messages.agent_user_id \
         WHERE agent_users.is_deleted = 0 \
         ORDER BY channels.created_at ASC, channels.id ASC",
    )
    .fetch_all(&mut **transaction)
    .await
    .map_err(AppError::from)?;

    rows.iter()
        .map(|row| {
            let agent_user = AgentUserSummary {
                id: decode_agent_user_id(row, "agent_user_id")?,
                display_name: decode_string(row, "agent_user_display_name")?,
                provider: decode_provider(row, "agent_user_provider")?,
                model: decode_string(row, "agent_user_model")?,
                role_summary: decode_string(row, "agent_user_role_summary")?,
            };
            let member = decode_member_summary(row)?.ok_or_else(AppError::internal)?;

            Ok(DirectMessageSummary {
                channel: ChannelSummary {
                    channel: decode_channel(row)?,
                    members: vec![member],
                },
                agent_user,
            })
        })
        .collect()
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
    let created = invite_agent_to_channel_in_transaction(&mut transaction, invitation).await?;
    transaction.commit().await.map_err(AppError::from)?;

    Ok(created)
}

/// Creates an invitation together with its durable membership activity in one
/// immediate transaction.
///
/// The joined delivery is queued only after the channel's first local-user
/// message. Until then the agent remains idle.
pub async fn invite_agent_to_channel_with_joined_delivery(
    pool: &SqlitePool,
    invitation: &NewAgentInvitation,
    occurred_at: Timestamp,
) -> AppResult<CreatedJoinedAgentInvitation> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    let created = invite_agent_to_channel_in_transaction(&mut transaction, invitation).await?;
    let activity = append_member_joined_activity_in_transaction(
        &mut transaction,
        created.member.channel_id,
        created.member.agent_user_id,
        created.session.id,
        occurred_at,
    )
    .await?;
    let session =
        get_agent_session_by_id_in_transaction(&mut transaction, created.session.id).await?;
    transaction.commit().await.map_err(AppError::from)?;

    Ok(CreatedJoinedAgentInvitation {
        member: created.member,
        session,
        activity,
    })
}

async fn invite_agent_to_channel_in_transaction(
    transaction: &mut Transaction<'_, Sqlite>,
    invitation: &NewAgentInvitation,
) -> AppResult<CreatedAgentInvitation> {
    ensure_active_agent_user_in_transaction(transaction, invitation.agent_user_id).await?;

    let is_direct_message: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM direct_messages WHERE channel_id = ? LIMIT 1")
            .bind(invitation.channel_id.to_string())
            .fetch_optional(&mut **transaction)
            .await
            .map_err(AppError::from)?;
    if is_direct_message.is_some() {
        return Err(AppError::conflict());
    }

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
    .execute(&mut **transaction)
    .await
    .map_err(AppError::from)?;

    let session = AgentSession {
        id: invitation.agent_session_id,
        channel_id: invitation.channel_id,
        agent_user_id: invitation.agent_user_id,
        provider_session_id: None,
        status: AgentSessionStatus::Idle,
        last_delivered_message_seq: 0,
        last_processed_activity_seq: 0,
        last_completed_turn_seq: None,
        created_at: invitation.joined_at.clone(),
        updated_at: invitation.joined_at.clone(),
    };
    sqlx::query(
        "INSERT INTO agent_sessions ( \
             id, channel_id, agent_user_id, provider_session_id, status, \
             last_delivered_message_seq, last_processed_activity_seq, last_completed_turn_seq, created_at, updated_at \
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(session.id.to_string())
    .bind(session.channel_id.to_string())
    .bind(session.agent_user_id.to_string())
    .bind(Option::<String>::None)
    .bind(agent_session_status_to_sql(session.status))
    .bind(0_i64)
    .bind(0_i64)
    .bind(Option::<i64>::None)
    .bind(session.created_at.as_datetime())
    .bind(session.updated_at.as_datetime())
    .execute(&mut **transaction)
    .await
    .map_err(AppError::from)?;

    Ok(CreatedAgentInvitation { member, session })
}

/// Creates the first direct message for an agent or returns its existing channel.
///
/// An immediate transaction serializes creation by agent ID, making the unique
/// mapping idempotent even when two UI requests race.
pub async fn create_direct_message(
    pool: &SqlitePool,
    direct_message: &NewDirectMessage,
) -> AppResult<DirectMessageCreation> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    ensure_active_agent_user_in_transaction(&mut transaction, direct_message.agent_user_id).await?;

    if let Some(row) = sqlx::query("SELECT channel_id FROM direct_messages WHERE agent_user_id = ?")
        .bind(direct_message.agent_user_id.to_string())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(AppError::from)?
    {
        let channel_id = decode_channel_id(&row, "channel_id")?;
        transaction.commit().await.map_err(AppError::from)?;
        return Ok(DirectMessageCreation::Existing { channel_id });
    }

    let channel = insert_channel_in_transaction(&mut transaction, &direct_message.channel).await?;
    let invitation = invite_agent_to_channel_in_transaction(
        &mut transaction,
        &NewAgentInvitation {
            channel_id: channel.id,
            agent_user_id: direct_message.agent_user_id,
            agent_session_id: direct_message.agent_session_id,
            joined_at: direct_message.joined_at.clone(),
        },
    )
    .await?;
    sqlx::query("INSERT INTO direct_messages (channel_id, agent_user_id) VALUES (?, ?)")
        .bind(channel.id.to_string())
        .bind(direct_message.agent_user_id.to_string())
        .execute(&mut *transaction)
        .await
        .map_err(AppError::from)?;

    transaction.commit().await.map_err(AppError::from)?;
    Ok(DirectMessageCreation::Created {
        channel,
        invitation,
    })
}

/// Creates a direct message and its membership activity as one durable unit.
///
/// A newly created direct message has no local-user message, so its agent
/// session remains idle until the user posts the first message.
pub async fn create_direct_message_with_joined_delivery(
    pool: &SqlitePool,
    direct_message: &NewDirectMessage,
    occurred_at: Timestamp,
) -> AppResult<DirectMessageDeliveryCreation> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    ensure_active_agent_user_in_transaction(&mut transaction, direct_message.agent_user_id).await?;

    if let Some(row) = sqlx::query("SELECT channel_id FROM direct_messages WHERE agent_user_id = ?")
        .bind(direct_message.agent_user_id.to_string())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(AppError::from)?
    {
        let channel_id = decode_channel_id(&row, "channel_id")?;
        transaction.commit().await.map_err(AppError::from)?;
        return Ok(DirectMessageDeliveryCreation::Existing { channel_id });
    }

    let channel = insert_channel_in_transaction(&mut transaction, &direct_message.channel).await?;
    let created = invite_agent_to_channel_in_transaction(
        &mut transaction,
        &NewAgentInvitation {
            channel_id: channel.id,
            agent_user_id: direct_message.agent_user_id,
            agent_session_id: direct_message.agent_session_id,
            joined_at: direct_message.joined_at.clone(),
        },
    )
    .await?;
    sqlx::query("INSERT INTO direct_messages (channel_id, agent_user_id) VALUES (?, ?)")
        .bind(channel.id.to_string())
        .bind(direct_message.agent_user_id.to_string())
        .execute(&mut *transaction)
        .await
        .map_err(AppError::from)?;
    let activity = append_member_joined_activity_in_transaction(
        &mut transaction,
        channel.id,
        direct_message.agent_user_id,
        created.session.id,
        occurred_at,
    )
    .await?;
    let session =
        get_agent_session_by_id_in_transaction(&mut transaction, created.session.id).await?;
    transaction.commit().await.map_err(AppError::from)?;

    Ok(DirectMessageDeliveryCreation::Created {
        channel,
        invitation: CreatedJoinedAgentInvitation {
            member: created.member,
            session,
            activity,
        },
    })
}

/// Ensures direct-message posts explicitly address their one invited agent.
///
/// A direct-message room has one agent and is intentionally not a special
/// delivery path: the durable address metadata still records the reply
/// obligation before the normal all-participant snapshot is taken.
pub async fn validate_direct_message_addresses(
    transaction: &mut Transaction<'_, Sqlite>,
    channel_id: ChannelId,
    addressed_agent_user_ids: &[AgentUserId],
) -> AppResult<()> {
    let direct_agent_user_id: Option<String> =
        sqlx::query_scalar("SELECT agent_user_id FROM direct_messages WHERE channel_id = ?")
            .bind(channel_id.to_string())
            .fetch_optional(&mut **transaction)
            .await
            .map_err(AppError::from)?;

    if let Some(direct_agent_user_id) = direct_agent_user_id {
        let expected_agent_user_id =
            AgentUserId::from_str(&direct_agent_user_id).map_err(|_| AppError::internal())?;
        if addressed_agent_user_ids != [expected_agent_user_id] {
            return Err(AppError::validation_with_message(
                "A direct message must address its agent.",
            ));
        }
    }

    Ok(())
}

/// Appends one validated canonical event while allocating its channel sequence.
///
/// The `INSERT ... SELECT` allocation is intentionally one SQLite statement:
/// writers for a channel cannot observe a sequence and later insert it in a
/// separate race-prone operation. Callers that need other writes to commit with
/// the event pass their outer transaction here.
pub async fn append_channel_event(
    transaction: &mut Transaction<'_, Sqlite>,
    event: &NewChannelEvent,
) -> AppResult<ChannelEvent> {
    event.validate()?;
    let body_json = serde_json::to_string(&event.payload).map_err(|_| AppError::internal())?;
    let sequence: i64 = sqlx::query_scalar(
        "INSERT INTO channel_events ( \
             id, channel_id, seq, author_type, author_agent_user_id, body_json, created_at \
         ) \
         SELECT ?, ?, COALESCE(MAX(seq), 0) + 1, ?, ?, ?, ? \
         FROM channel_events \
         WHERE channel_id = ? \
         RETURNING seq",
    )
    .bind(event.id.to_string())
    .bind(event.channel_id.to_string())
    .bind(event_author_type_to_sql(event.author_type))
    .bind(event.author_agent_user_id.map(|id| id.to_string()))
    .bind(body_json)
    .bind(event.created_at.as_datetime())
    .bind(event.channel_id.to_string())
    .fetch_one(&mut **transaction)
    .await
    .map_err(AppError::from)?;

    Ok(ChannelEvent {
        id: event.id,
        channel_id: event.channel_id,
        seq: decode_sequence(sequence)?,
        author_type: event.author_type,
        author_agent_user_id: event.author_agent_user_id,
        payload: event.payload.clone(),
        created_at: event.created_at.clone(),
    })
}

/// Opens, appends, and commits a single-event transaction.
///
/// This small convenience is useful for isolated repository callers and tests.
/// Multi-write workflows should begin their own transaction and call
/// [`append_channel_event`] directly.
pub async fn append_channel_event_atomically(
    pool: &SqlitePool,
    event: &NewChannelEvent,
) -> AppResult<ChannelEvent> {
    let mut transaction = pool.begin().await.map_err(AppError::from)?;
    let event = append_channel_event(&mut transaction, event).await?;
    transaction.commit().await.map_err(AppError::from)?;
    Ok(event)
}

/// Validates resolved address IDs against the current active membership.
///
/// This deliberately has no relationship to delivery recipient selection.
/// Visible message text is never inspected: clients resolve IDs before the
/// request crosses the command boundary, and a later snapshot fans activity
/// out to all active sessions.
pub async fn validate_channel_addresses(
    transaction: &mut Transaction<'_, Sqlite>,
    channel_id: ChannelId,
    addressed_agent_user_ids: &[AgentUserId],
) -> AppResult<()> {
    ensure_channel_exists_in_transaction(transaction, channel_id).await?;

    if addressed_agent_user_ids.is_empty() {
        return Ok(());
    }

    if addressed_agent_user_ids
        .iter()
        .copied()
        .collect::<HashSet<_>>()
        .len()
        != addressed_agent_user_ids.len()
    {
        return Err(AppError::validation_with_message(
            "Agent addresses must be unique.",
        ));
    }

    let mut active_addresses = HashSet::with_capacity(addressed_agent_user_ids.len());
    let mut query = sqlx::QueryBuilder::<Sqlite>::new(
        "SELECT agent_sessions.agent_user_id, agent_sessions.id \
         FROM agent_sessions \
         INNER JOIN agent_users ON agent_users.id = agent_sessions.agent_user_id \
         WHERE agent_sessions.channel_id = ",
    );
    query.push_bind(channel_id.to_string());
    query.push(" AND agent_users.is_deleted = 0 AND agent_sessions.agent_user_id IN (");
    for (index, agent_user_id) in addressed_agent_user_ids.iter().enumerate() {
        if index > 0 {
            query.push(", ");
        }
        query.push_bind(agent_user_id.to_string());
    }
    query.push(")");

    let rows = query
        .build()
        .fetch_all(&mut **transaction)
        .await
        .map_err(AppError::from)?;
    for row in &rows {
        active_addresses.insert(decode_agent_user_id(row, "agent_user_id")?);
    }

    if active_addresses.len() != addressed_agent_user_ids.len() {
        return Err(AppError::not_found());
    }

    Ok(())
}

/// Returns current active channel sessions in a stable durable order.
///
/// The optional authoring session is excluded for agent-produced activity so
/// an agent never schedules itself solely because it wrote a message.
pub async fn snapshot_active_recipient_session_ids(
    transaction: &mut Transaction<'_, Sqlite>,
    channel_id: ChannelId,
    excluded_session_id: Option<AgentSessionId>,
) -> AppResult<Vec<AgentSessionId>> {
    ensure_channel_exists_in_transaction(transaction, channel_id).await?;
    let rows = sqlx::query(
        "SELECT agent_sessions.id \
         FROM agent_sessions \
         INNER JOIN agent_users ON agent_users.id = agent_sessions.agent_user_id \
         WHERE agent_sessions.channel_id = ? \
           AND agent_users.is_deleted = 0 \
           AND (? IS NULL OR agent_sessions.id <> ?) \
         ORDER BY agent_sessions.created_at ASC, agent_sessions.id ASC",
    )
    .bind(channel_id.to_string())
    .bind(excluded_session_id.map(|id| id.to_string()))
    .bind(excluded_session_id.map(|id| id.to_string()))
    .fetch_all(&mut **transaction)
    .await
    .map_err(AppError::from)?;

    rows.iter()
        .map(|row| decode_agent_session_id(row, "id"))
        .collect()
}

/// Coalesces one committed delivery activity into current recipient sessions.
///
/// The event has already received its canonical sequence in the caller's
/// transaction. Each recipient owns at most one queued delivery; the first
/// item creates a randomized one-to-three-second batch deadline. Later items
/// advance that batch's high-water and union its reasons without extending its
/// deadline. Each result carries the canonical queued job and reconciled
/// session state for the caller's post-commit publisher. This SQL-owning layer
/// never emits a notification or wakes a runtime worker itself.
pub async fn append_activity_and_coalesce_deliveries(
    transaction: &mut Transaction<'_, Sqlite>,
    event: &ChannelEvent,
    reason: DeliveryReason,
    activity_at: &Timestamp,
    excluded_session_id: Option<AgentSessionId>,
    joined_session_history: Option<(AgentSessionId, Option<u64>)>,
) -> AppResult<Vec<QueuedAgentDelivery>> {
    if !event.payload.is_delivery_activity() {
        return Err(AppError::validation_with_message(
            "The delivery activity is invalid.",
        ));
    }
    // Membership changes must not bootstrap a conversation on their own. The
    // local-user message that starts a channel is already appended before this
    // check, so its normal delivery still reaches every current participant.
    if !channel_has_local_user_message_in_transaction(transaction, event.channel_id).await? {
        return Ok(Vec::new());
    }
    let eligible_at = delivery_batch_deadline(activity_at, event.id)?;
    let recipient_session_ids =
        snapshot_active_recipient_session_ids(transaction, event.channel_id, excluded_session_id)
            .await?;
    let mut deliveries = Vec::with_capacity(recipient_session_ids.len());

    for agent_session_id in recipient_session_ids {
        let bootstrap_history_through_seq =
            joined_session_history
                .as_ref()
                .and_then(|(joined_session_id, history)| {
                    (*joined_session_id == agent_session_id)
                        .then_some(*history)
                        .flatten()
                });
        let mut reasons = DeliveryReasons::single(reason);
        let existing = sqlx::query(
            "SELECT id, agent_session_id, delivery_through_seq, delivery_reasons, bootstrap_history_through_seq, eligible_at, status, attempt_count, failure_json, started_at, finished_at, created_at \
             FROM agent_jobs WHERE agent_session_id = ? AND status = 'queued'",
        )
        .bind(agent_session_id.to_string())
        .fetch_optional(&mut **transaction)
        .await
        .map_err(AppError::from)?;

        let job = if let Some(row) = existing {
            let queued = decode_agent_job(&row)?;
            reasons = queued.delivery_reasons.union(&reasons);
            let history = queued
                .bootstrap_history_through_seq
                .or(bootstrap_history_through_seq);
            let changed = sqlx::query(
                "UPDATE agent_jobs SET delivery_through_seq = ?, delivery_reasons = ?, \
                 bootstrap_history_through_seq = ? \
                 WHERE id = ? AND status = 'queued'",
            )
            .bind(u64_to_i64(event.seq.max(queued.delivery_through_seq))?)
            .bind(serde_json::to_string(&reasons).map_err(|_| AppError::internal())?)
            .bind(history.map(u64_to_i64).transpose()?)
            .bind(queued.id.to_string())
            .execute(&mut **transaction)
            .await
            .map_err(AppError::from)?;
            if changed.rows_affected() != 1 {
                return Err(AppError::conflict());
            }
            AgentJob {
                delivery_through_seq: event.seq.max(queued.delivery_through_seq),
                delivery_reasons: reasons,
                bootstrap_history_through_seq: history,
                ..queued
            }
        } else {
            insert_queued_agent_job(
                transaction,
                &NewQueuedAgentJob {
                    id: AgentJobId::new(),
                    agent_session_id,
                    delivery_through_seq: event.seq,
                    delivery_reasons: reasons,
                    bootstrap_history_through_seq,
                    eligible_at: eligible_at.clone(),
                    created_at: activity_at.clone(),
                },
            )
            .await?
        };

        // An executing session keeps its running state while its next queued
        // delivery batch accumulates. Idle sessions expose that pending state
        // to frontend reconciliation immediately after the outer commit.
        sqlx::query(
            "UPDATE agent_sessions SET status = 'queued', updated_at = ? \
             WHERE id = ? AND status = 'idle'",
        )
        .bind(activity_at.as_datetime())
        .bind(agent_session_id.to_string())
        .execute(&mut **transaction)
        .await
        .map_err(AppError::from)?;
        let session = get_agent_session_by_id_in_transaction(transaction, agent_session_id).await?;
        deliveries.push(QueuedAgentDelivery { job, session });
    }

    Ok(deliveries)
}

/// Returns whether a channel has received the local user's first message.
///
/// Local-user events currently have only the visible `message` payload, so the
/// author boundary is the durable conversation-start signal. Keeping this
/// check in the repository makes every membership delivery path obey it.
async fn channel_has_local_user_message_in_transaction(
    transaction: &mut Transaction<'_, Sqlite>,
    channel_id: ChannelId,
) -> AppResult<bool> {
    let has_local_user_message: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM channel_events WHERE channel_id = ? AND author_type = 'local_user')",
    )
    .bind(channel_id.to_string())
    .fetch_one(&mut **transaction)
    .await
    .map_err(AppError::from)?;

    Ok(has_local_user_message != 0)
}

/// Publishes membership activity and any eligible bootstrap/roster deliveries.
pub async fn append_member_joined_activity(
    pool: &SqlitePool,
    channel_id: ChannelId,
    agent_user_id: AgentUserId,
    joining_session_id: AgentSessionId,
    occurred_at: Timestamp,
) -> AppResult<CreatedMemberJoinedActivity> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    let activity = append_member_joined_activity_in_transaction(
        &mut transaction,
        channel_id,
        agent_user_id,
        joining_session_id,
        occurred_at,
    )
    .await?;
    transaction.commit().await.map_err(AppError::from)?;
    Ok(activity)
}

/// Appends joined activity and, after a local-user start, its coalesced
/// deliveries in a caller-owned membership transaction.
async fn append_member_joined_activity_in_transaction(
    transaction: &mut Transaction<'_, Sqlite>,
    channel_id: ChannelId,
    agent_user_id: AgentUserId,
    joining_session_id: AgentSessionId,
    occurred_at: Timestamp,
) -> AppResult<CreatedMemberJoinedActivity> {
    ensure_active_joining_session_in_transaction(
        transaction,
        channel_id,
        agent_user_id,
        joining_session_id,
    )
    .await?;
    // This read deliberately precedes the member-joined append in the same
    // immediate transaction. The resulting boundary marks old messages as
    // bootstrap history while leaving the join event and all later activity
    // eligible to be delivered as new work.
    let history_through_seq =
        latest_message_sequence_in_transaction(transaction, channel_id).await?;
    let channel_has_local_user_message =
        channel_has_local_user_message_in_transaction(transaction, channel_id).await?;
    let event = append_channel_event(
        transaction,
        &NewChannelEvent {
            id: ChannelEventId::new(),
            channel_id,
            author_type: EventAuthorType::System,
            author_agent_user_id: None,
            payload: ChannelEventPayload::MemberJoined(crate::domain::MemberJoinedEventPayload {
                agent_user_id,
            }),
            created_at: occurred_at.clone(),
        },
    )
    .await?;
    sqlx::query(
        "UPDATE channels SET participant_directory_version = participant_directory_version + 1, updated_at = ? WHERE id = ?",
    )
    .bind(occurred_at.as_datetime())
    .bind(channel_id.to_string())
    .execute(&mut **transaction)
    .await
    .map_err(AppError::from)?;
    let mut deliveries = append_activity_and_coalesce_deliveries(
        transaction,
        &event,
        DeliveryReason::MembershipChanged,
        &occurred_at,
        Some(joining_session_id),
        None,
    )
    .await?;
    if !channel_has_local_user_message {
        return Ok(CreatedMemberJoinedActivity {
            event,
            jobs: Vec::new(),
            sessions: Vec::new(),
        });
    }
    let eligible_at = delivery_batch_deadline(&occurred_at, event.id)?;
    let joining_job = insert_queued_agent_job(
        transaction,
        &NewQueuedAgentJob {
            id: AgentJobId::new(),
            agent_session_id: joining_session_id,
            delivery_through_seq: event.seq,
            delivery_reasons: DeliveryReasons::single(DeliveryReason::Joined),
            bootstrap_history_through_seq: history_through_seq,
            eligible_at,
            created_at: occurred_at.clone(),
        },
    )
    .await?;
    sqlx::query("UPDATE agent_sessions SET status = 'queued', updated_at = ? WHERE id = ? AND status = 'idle'")
        .bind(occurred_at.as_datetime())
        .bind(joining_session_id.to_string())
        .execute(&mut **transaction)
        .await
        .map_err(AppError::from)?;
    deliveries.push(QueuedAgentDelivery {
        job: joining_job,
        session: get_agent_session_by_id_in_transaction(transaction, joining_session_id).await?,
    });
    Ok(CreatedMemberJoinedActivity {
        event,
        jobs: deliveries
            .iter()
            .map(|delivery| delivery.job.clone())
            .collect(),
        sessions: deliveries
            .into_iter()
            .map(|delivery| delivery.session)
            .collect(),
    })
}

/// Confirms that a member-joined activity is attached to its active new session.
///
/// The service passes records created by an invitation transaction, but this
/// repository boundary also protects direct callers from creating a join event
/// in one channel with a delivery for a session in another.
async fn ensure_active_joining_session_in_transaction(
    transaction: &mut Transaction<'_, Sqlite>,
    channel_id: ChannelId,
    agent_user_id: AgentUserId,
    agent_session_id: AgentSessionId,
) -> AppResult<()> {
    let exists: Option<i64> = sqlx::query_scalar(
        "SELECT 1 \
         FROM agent_sessions \
         INNER JOIN agent_users ON agent_users.id = agent_sessions.agent_user_id \
         WHERE agent_sessions.id = ? \
           AND agent_sessions.channel_id = ? \
           AND agent_sessions.agent_user_id = ? \
           AND agent_users.is_deleted = 0 \
         LIMIT 1",
    )
    .bind(agent_session_id.to_string())
    .bind(channel_id.to_string())
    .bind(agent_user_id.to_string())
    .fetch_optional(&mut **transaction)
    .await
    .map_err(AppError::from)?;

    exists.ok_or_else(AppError::not_found).map(|_| ())
}

/// Returns the newest canonical message that predates a member-joined event.
///
/// Lifecycle and membership events are intentionally excluded: only visible
/// chat messages belong in the joining session's bootstrap history range.
async fn latest_message_sequence_in_transaction(
    transaction: &mut Transaction<'_, Sqlite>,
    channel_id: ChannelId,
) -> AppResult<Option<u64>> {
    let sequence: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(seq) \
         FROM channel_events \
         WHERE channel_id = ? \
           AND json_extract(body_json, '$.type') = 'message'",
    )
    .bind(channel_id.to_string())
    .fetch_one(&mut **transaction)
    .await
    .map_err(AppError::from)?;

    sequence.map(decode_sequence).transpose()
}

/// Reads one canonical channel-event page using only the durable sequence key.
///
/// `before` pages are latest-first and `after` pages are oldest-first. Both use
/// a strict sequence predicate and request one extra row to determine whether a
/// continuation exists; canonical transcript pagination never uses `OFFSET`.
pub async fn list_channel_event_page(
    pool: &SqlitePool,
    channel_id: ChannelId,
    page_request: &EventPageRequest,
) -> AppResult<ChannelEventPage> {
    let limit = i64::from(page_request.page_size()?);
    ensure_channel_exists(pool, channel_id).await?;

    let rows = match page_request.direction {
        EventPageDirection::Before => sqlx::query(
            "SELECT id, channel_id, seq, author_type, author_agent_user_id, body_json, created_at \
                 FROM channel_events \
                 WHERE channel_id = ? AND (? IS NULL OR seq < ?) \
                 ORDER BY seq DESC \
                 LIMIT ?",
        )
        .bind(channel_id.to_string())
        .bind(page_request.cursor.map(u64_to_i64).transpose()?)
        .bind(page_request.cursor.map(u64_to_i64).transpose()?)
        .bind(limit + 1)
        .fetch_all(pool)
        .await
        .map_err(AppError::from)?,
        EventPageDirection::After => sqlx::query(
            "SELECT id, channel_id, seq, author_type, author_agent_user_id, body_json, created_at \
                 FROM channel_events \
                 WHERE channel_id = ? AND (? IS NULL OR seq > ?) \
                 ORDER BY seq ASC \
                 LIMIT ?",
        )
        .bind(channel_id.to_string())
        .bind(page_request.cursor.map(u64_to_i64).transpose()?)
        .bind(page_request.cursor.map(u64_to_i64).transpose()?)
        .bind(limit + 1)
        .fetch_all(pool)
        .await
        .map_err(AppError::from)?,
    };

    let has_more = rows.len() > limit as usize;
    let events = rows
        .into_iter()
        .take(limit as usize)
        .map(|row| decode_channel_event(&row))
        .collect::<AppResult<Vec<_>>>()?;
    let next_cursor = has_more
        .then(|| events.last().map(|event| event.seq))
        .flatten();

    Ok(ChannelEventPage {
        events,
        next_cursor,
        has_more,
    })
}

/// Counts durable agent messages after one device's last-read event sequence.
///
/// Read cursors belong to the desktop frontend rather than the shared channel,
/// so this query receives the cursor but keeps the transcript authoritative in
/// SQLite. Agent replies are the only messages that can be unread by Swack's
/// single local user; local-user messages never create a sidebar badge.
pub async fn count_unread_agent_messages(
    pool: &SqlitePool,
    channel_id: ChannelId,
    after_seq: u64,
) -> AppResult<u64> {
    ensure_channel_exists(pool, channel_id).await?;

    let unread_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM channel_events \
         WHERE channel_id = ? AND seq > ? AND author_type = 'agent_user'",
    )
    .bind(channel_id.to_string())
    .bind(u64_to_i64(after_seq)?)
    .fetch_one(pool)
    .await
    .map_err(AppError::from)?;

    u64::try_from(unread_count).map_err(|_| AppError::internal())
}

/// Lists the trusted identity and session summary for every invited channel member.
///
/// This validates the channel before reading memberships so a valid, empty
/// channel is distinguishable from an unknown channel. The ordering matches
/// channel summaries: invitation time followed by agent-user UUID.
pub async fn list_channel_member_summaries(
    pool: &SqlitePool,
    channel_id: ChannelId,
) -> AppResult<Vec<ChannelMemberSummary>> {
    ensure_channel_exists(pool, channel_id).await?;

    let rows = sqlx::query(
        "SELECT \
             channel_agent_members.channel_id AS member_channel_id, \
             channel_agent_members.agent_user_id AS member_agent_user_id, \
             channel_agent_members.joined_at AS member_joined_at, \
             agent_users.id AS agent_user_id, \
             agent_users.display_name AS agent_user_display_name, \
             agent_users.provider AS agent_user_provider, \
             agent_users.model AS agent_user_model, \
             agent_users.role_summary AS agent_user_role_summary, \
             agent_sessions.id AS agent_session_id, \
             agent_sessions.status AS agent_session_status \
         FROM channel_agent_members \
         INNER JOIN agent_users \
             ON agent_users.id = channel_agent_members.agent_user_id \
             AND agent_users.is_deleted = 0 \
         INNER JOIN agent_sessions \
             ON agent_sessions.channel_id = channel_agent_members.channel_id \
             AND agent_sessions.agent_user_id = channel_agent_members.agent_user_id \
         WHERE channel_agent_members.channel_id = ? \
         ORDER BY channel_agent_members.joined_at ASC, channel_agent_members.agent_user_id ASC",
    )
    .bind(channel_id.to_string())
    .fetch_all(pool)
    .await
    .map_err(AppError::from)?;

    rows.iter()
        .map(|row| decode_member_summary(row)?.ok_or_else(AppError::internal))
        .collect()
}

/// Lists public identities for every agent ever invited to a channel.
///
/// Unlike [`list_channel_member_summaries`], this directory intentionally
/// includes deactivated profiles and has no session state. Transcript callers
/// use it only to label immutable historical authors and resolved addresses;
/// it never makes a former agent eligible for new work or exposes instructions.
pub async fn list_channel_historical_agent_users(
    pool: &SqlitePool,
    channel_id: ChannelId,
) -> AppResult<Vec<AgentUserSummary>> {
    ensure_channel_exists(pool, channel_id).await?;

    let rows = sqlx::query(
        "SELECT \
             agent_users.id, \
             agent_users.display_name, \
             agent_users.provider, \
             agent_users.model, \
             agent_users.role_summary \
         FROM channel_agent_members \
         INNER JOIN agent_users ON agent_users.id = channel_agent_members.agent_user_id \
         WHERE channel_agent_members.channel_id = ? \
         ORDER BY channel_agent_members.joined_at ASC, channel_agent_members.agent_user_id ASC",
    )
    .bind(channel_id.to_string())
    .fetch_all(pool)
    .await
    .map_err(AppError::from)?;

    rows.iter().map(decode_agent_user_summary).collect()
}

/// Finds the durable session for an invited agent user in one channel.
pub async fn get_agent_session(
    pool: &SqlitePool,
    channel_id: ChannelId,
    agent_user_id: AgentUserId,
) -> AppResult<AgentSession> {
    let row = sqlx::query(
        "SELECT id, channel_id, agent_user_id, provider_session_id, status, \
                last_delivered_message_seq, last_processed_activity_seq, last_completed_turn_seq, created_at, updated_at \
         FROM agent_sessions \
         WHERE channel_id = ? AND agent_user_id = ?",
    )
    .bind(channel_id.to_string())
    .bind(agent_user_id.to_string())
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)?
    .ok_or_else(AppError::not_found)?;

    decode_agent_session(&row)
}

/// Finds one durable session by its globally unique session identifier.
///
/// Runtime workers use this after selecting a job, while command-facing code
/// uses [`get_agent_session`] to keep channel and invitation identity explicit.
pub async fn get_agent_session_by_id(
    pool: &SqlitePool,
    agent_session_id: AgentSessionId,
) -> AppResult<AgentSession> {
    let row = sqlx::query(
        "SELECT id, channel_id, agent_user_id, provider_session_id, status, \
                last_delivered_message_seq, last_processed_activity_seq, last_completed_turn_seq, created_at, updated_at \
         FROM agent_sessions \
         WHERE id = ?",
    )
    .bind(agent_session_id.to_string())
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)?
    .ok_or_else(AppError::not_found)?;

    decode_agent_session(&row)
}

async fn get_agent_session_by_id_in_transaction(
    transaction: &mut Transaction<'_, Sqlite>,
    agent_session_id: AgentSessionId,
) -> AppResult<AgentSession> {
    let row = sqlx::query(
        "SELECT id, channel_id, agent_user_id, provider_session_id, status, \
                last_delivered_message_seq, last_processed_activity_seq, last_completed_turn_seq, created_at, updated_at \
         FROM agent_sessions \
         WHERE id = ?",
    )
    .bind(agent_session_id.to_string())
    .fetch_optional(&mut **transaction)
    .await
    .map_err(AppError::from)?
    .ok_or_else(AppError::not_found)?;

    decode_agent_session(&row)
}

/// Finds one durable agent job by its globally unique job identifier.
pub async fn get_agent_job(pool: &SqlitePool, agent_job_id: AgentJobId) -> AppResult<AgentJob> {
    let row = sqlx::query(
        "SELECT id, agent_session_id, delivery_through_seq, delivery_reasons, bootstrap_history_through_seq, eligible_at, status, attempt_count, failure_json, \
                started_at, finished_at, created_at \
         FROM agent_jobs \
         WHERE id = ?",
    )
    .bind(agent_job_id.to_string())
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)?
    .ok_or_else(AppError::not_found)?;

    decode_agent_job(&row)
}

async fn get_agent_job_in_transaction(
    transaction: &mut Transaction<'_, Sqlite>,
    agent_job_id: AgentJobId,
) -> AppResult<AgentJob> {
    let row = sqlx::query(
        "SELECT id, agent_session_id, delivery_through_seq, delivery_reasons, bootstrap_history_through_seq, eligible_at, status, attempt_count, failure_json, \
                started_at, finished_at, created_at \
         FROM agent_jobs \
         WHERE id = ?",
    )
    .bind(agent_job_id.to_string())
    .fetch_optional(&mut **transaction)
    .await
    .map_err(AppError::from)?
    .ok_or_else(AppError::not_found)?;

    decode_agent_job(&row)
}

/// Requeues failed or interrupted work, or resumes its queued successor.
///
/// This is the repository half of deliberate retry. The caller must have
/// already gated Codex availability. SQLite's immediate transaction serializes
/// retries with lifecycle workers and returns a stable conflict for every
/// non-retryable job status. When activity created the one allowed queued
/// follow-up while this job was running, that later coalesced delivery already
/// covers the failed range. Retrying then keeps the failed audit row terminal,
/// increments the successor attempt count, and returns the session to queued
/// instead of attempting a second queued insert.
pub async fn retry_agent_job(
    pool: &SqlitePool,
    agent_job_id: AgentJobId,
    retried_at: Timestamp,
) -> AppResult<(AgentJob, AgentSession)> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    let job = get_agent_job_in_transaction(&mut transaction, agent_job_id).await?;
    if !matches!(
        job.status,
        AgentJobStatus::Failed | AgentJobStatus::Interrupted
    ) {
        return Err(AppError::conflict());
    }

    let session =
        get_agent_session_by_id_in_transaction(&mut transaction, job.agent_session_id).await?;
    ensure_active_agent_user_in_transaction(&mut transaction, session.agent_user_id).await?;
    let attempt_count = job
        .attempt_count
        .checked_add(1)
        .ok_or_else(AppError::internal)?;
    let queued_follow_up = sqlx::query(
        "SELECT id, agent_session_id, delivery_through_seq, delivery_reasons, bootstrap_history_through_seq, eligible_at, status, attempt_count, failure_json, \
                started_at, finished_at, created_at \
         FROM agent_jobs \
         WHERE agent_session_id = ? AND status = 'queued'",
    )
    .bind(session.id.to_string())
    .fetch_optional(&mut *transaction)
    .await
    .map_err(AppError::from)?;

    let queued_job = if let Some(row) = queued_follow_up {
        let follow_up = decode_agent_job(&row)?;
        let changed = sqlx::query(
            "UPDATE agent_jobs \
             SET attempt_count = ? \
             WHERE id = ? AND status = 'queued'",
        )
        .bind(i64::from(attempt_count))
        .bind(follow_up.id.to_string())
        .execute(&mut *transaction)
        .await
        .map_err(AppError::from)?;
        if changed.rows_affected() != 1 {
            return Err(AppError::conflict());
        }
        AgentJob {
            attempt_count,
            ..follow_up
        }
    } else {
        let changed = sqlx::query(
            "UPDATE agent_jobs \
             SET status = 'queued', attempt_count = ?, failure_json = NULL, \
                 started_at = NULL, finished_at = NULL \
             WHERE id = ? AND status IN ('failed', 'interrupted')",
        )
        .bind(i64::from(attempt_count))
        .bind(job.id.to_string())
        .execute(&mut *transaction)
        .await
        .map_err(AppError::from)?;
        if changed.rows_affected() != 1 {
            return Err(AppError::conflict());
        }
        AgentJob {
            id: job.id,
            agent_session_id: job.agent_session_id,
            delivery_through_seq: job.delivery_through_seq,
            delivery_reasons: job.delivery_reasons,
            bootstrap_history_through_seq: job.bootstrap_history_through_seq,
            eligible_at: job.eligible_at,
            status: AgentJobStatus::Queued,
            attempt_count,
            failure: None,
            started_at: None,
            finished_at: None,
            created_at: job.created_at,
        }
    };

    sqlx::query(
        "UPDATE agent_sessions \
         SET status = 'queued', updated_at = ? \
         WHERE id = ?",
    )
    .bind(retried_at.as_datetime())
    .bind(session.id.to_string())
    .execute(&mut *transaction)
    .await
    .map_err(AppError::from)?;

    let queued_session = AgentSession {
        status: AgentSessionStatus::Queued,
        updated_at: retried_at,
        ..session
    };

    transaction.commit().await.map_err(AppError::from)?;

    Ok((queued_job, queued_session))
}

/// Returns the first queued job for one session in durable FIFO order.
pub async fn get_oldest_queued_agent_job(
    pool: &SqlitePool,
    agent_session_id: AgentSessionId,
) -> AppResult<Option<AgentJob>> {
    let row = sqlx::query(
        "SELECT id, agent_session_id, delivery_through_seq, delivery_reasons, bootstrap_history_through_seq, eligible_at, status, attempt_count, failure_json, \
                started_at, finished_at, created_at \
         FROM agent_jobs \
         WHERE agent_session_id = ? AND status = 'queued' \
         ORDER BY created_at ASC, id ASC \
         LIMIT 1",
    )
    .bind(agent_session_id.to_string())
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)?;

    row.as_ref().map(decode_agent_job).transpose()
}

/// Lists queued jobs for one session in durable FIFO order.
pub async fn list_queued_agent_jobs(
    pool: &SqlitePool,
    agent_session_id: AgentSessionId,
) -> AppResult<Vec<AgentJob>> {
    let rows = sqlx::query(
        "SELECT id, agent_session_id, delivery_through_seq, delivery_reasons, bootstrap_history_through_seq, eligible_at, status, attempt_count, failure_json, \
                started_at, finished_at, created_at \
         FROM agent_jobs \
         WHERE agent_session_id = ? AND status = 'queued' \
         ORDER BY created_at ASC, id ASC",
    )
    .bind(agent_session_id.to_string())
    .fetch_all(pool)
    .await
    .map_err(AppError::from)?;

    rows.iter().map(decode_agent_job).collect()
}

/// Returns the durable batch deadline for a session's next queued job.
pub async fn earliest_queued_delivery_deadline(
    pool: &SqlitePool,
    agent_session_id: AgentSessionId,
) -> AppResult<Option<Timestamp>> {
    let row = sqlx::query(
        "SELECT agent_jobs.eligible_at \
         FROM agent_jobs \
         INNER JOIN agent_sessions ON agent_sessions.id = agent_jobs.agent_session_id \
         WHERE agent_jobs.agent_session_id = ? \
           AND agent_jobs.status = 'queued' \
           AND agent_sessions.status IN ('idle', 'queued') \
         ORDER BY agent_jobs.eligible_at ASC, agent_jobs.created_at ASC, agent_jobs.id ASC LIMIT 1",
    )
    .bind(agent_session_id.to_string())
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)?;
    row.as_ref()
        .map(|row| decode_timestamp(row, "eligible_at"))
        .transpose()
}

/// Atomically reserves the oldest dispatchable queued job for one session.
///
/// The transaction acquires SQLite's writer slot before it selects a job, then
/// changes the selected job and its session from `queued`/`idle` to `starting`
/// together. That durable executing state, reinforced by the partial unique
/// index, is the authoritative per-session ownership lock; runtime memory is
/// only a wake coalescer. Sessions in any other state deliberately leave their
/// queued work untouched (for example, jobs waiting behind a failed turn).
pub async fn claim_oldest_queued_agent_job(
    pool: &SqlitePool,
    agent_session_id: AgentSessionId,
    claimed_at: Timestamp,
) -> AppResult<Option<ClaimedAgentJob>> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    let row = sqlx::query(
        "SELECT id, agent_session_id, delivery_through_seq, delivery_reasons, bootstrap_history_through_seq, eligible_at, status, attempt_count, failure_json, \
                started_at, finished_at, created_at \
         FROM agent_jobs \
         WHERE agent_session_id = ? AND status = 'queued' AND eligible_at <= ? \
         ORDER BY eligible_at ASC, created_at ASC, id ASC LIMIT 1",
    )
    .bind(agent_session_id.to_string())
    .bind(claimed_at.as_datetime())
    .fetch_optional(&mut *transaction)
    .await
    .map_err(AppError::from)?;
    let Some(row) = row else {
        transaction.commit().await.map_err(AppError::from)?;
        return Ok(None);
    };
    let job = decode_agent_job(&row)?;

    let session =
        get_agent_session_by_id_in_transaction(&mut transaction, agent_session_id).await?;
    if !matches!(
        session.status,
        AgentSessionStatus::Idle | AgentSessionStatus::Queued
    ) {
        transaction.commit().await.map_err(AppError::from)?;
        return Ok(None);
    }

    let job_changed = transition_agent_job(
        &mut transaction,
        job.id,
        &AgentJobTransition {
            expected_status: AgentJobStatus::Queued,
            next_status: AgentJobStatus::Starting,
            attempt_count: job.attempt_count,
            failure: None,
            started_at: Some(claimed_at.clone()),
            finished_at: None,
        },
    )
    .await?;
    if !job_changed {
        transaction.commit().await.map_err(AppError::from)?;
        return Ok(None);
    }

    let session_changed = transition_agent_session(
        &mut transaction,
        session.id,
        &AgentSessionTransition {
            expected_status: session.status,
            next_status: AgentSessionStatus::Starting,
            provider_session_id: session.provider_session_id.clone(),
            last_completed_turn_seq: session.last_completed_turn_seq,
            updated_at: claimed_at.clone(),
        },
    )
    .await?;
    if !session_changed {
        return Err(AppError::conflict());
    }

    let claimed_job = AgentJob {
        status: AgentJobStatus::Starting,
        started_at: Some(claimed_at.clone()),
        ..job
    };
    let claimed_session = AgentSession {
        status: AgentSessionStatus::Starting,
        updated_at: claimed_at,
        ..session
    };
    transaction.commit().await.map_err(AppError::from)?;

    Ok(Some(ClaimedAgentJob {
        job: claimed_job,
        session: claimed_session,
    }))
}

/// Commits the second half of a runtime claim immediately before adapter work.
///
/// A worker may invoke an adapter only after both the job and its session have
/// committed their `running` status. The guarded transition makes a stale
/// worker harmless if recovery or a future lifecycle owner changed either row.
pub async fn mark_claimed_agent_job_running(
    pool: &SqlitePool,
    claim: ClaimedAgentJob,
    running_at: Timestamp,
) -> AppResult<Option<ClaimedAgentJob>> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    let job_changed = transition_agent_job(
        &mut transaction,
        claim.job.id,
        &AgentJobTransition {
            expected_status: AgentJobStatus::Starting,
            next_status: AgentJobStatus::Running,
            attempt_count: claim.job.attempt_count,
            failure: None,
            started_at: claim.job.started_at.clone(),
            finished_at: None,
        },
    )
    .await?;
    if !job_changed {
        transaction.commit().await.map_err(AppError::from)?;
        return Ok(None);
    }

    let session_changed = transition_agent_session(
        &mut transaction,
        claim.session.id,
        &AgentSessionTransition {
            expected_status: AgentSessionStatus::Starting,
            next_status: AgentSessionStatus::Running,
            provider_session_id: claim.session.provider_session_id.clone(),
            last_completed_turn_seq: claim.session.last_completed_turn_seq,
            updated_at: running_at.clone(),
        },
    )
    .await?;
    if !session_changed {
        return Err(AppError::conflict());
    }

    let running_job = AgentJob {
        status: AgentJobStatus::Running,
        ..claim.job
    };
    let running_session = AgentSession {
        status: AgentSessionStatus::Running,
        updated_at: running_at,
        ..claim.session
    };
    transaction.commit().await.map_err(AppError::from)?;

    Ok(Some(ClaimedAgentJob {
        job: running_job,
        session: running_session,
    }))
}

/// Records that a running adapter accepted its complete prepared prompt.
///
/// The worker supplies only values derived from its durable prepared turn. A
/// guarded immediate transaction confirms that the same job and session still
/// own the running slot before moving the message-only delivery cursor. When
/// the prepared turn has no new messages, there is intentionally no cursor
/// write or frontend notification to make.
pub async fn accept_running_agent_turn_input(
    pool: &SqlitePool,
    claim: &ClaimedAgentJob,
    expected_last_delivered_seq: u64,
    delivered_message_through_seq: Option<u64>,
    delivered_activity_through_seq: u64,
    accepted_at: Timestamp,
) -> AppResult<Option<AcceptedTurnInput>> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    let job = get_agent_job_in_transaction(&mut transaction, claim.job.id).await?;
    let session =
        get_agent_session_by_id_in_transaction(&mut transaction, claim.session.id).await?;
    ensure_running_claim(&job, &session, claim)?;
    if session.last_delivered_message_seq != expected_last_delivered_seq {
        return Err(AppError::conflict());
    }

    if delivered_activity_through_seq != job.delivery_through_seq
        || delivered_activity_through_seq <= session.last_processed_activity_seq
    {
        return Err(AppError::conflict());
    }
    if let Some(delivered_message_through_seq) = delivered_message_through_seq {
        let advanced = advance_agent_session_delivery_cursor(
            &mut transaction,
            session.id,
            expected_last_delivered_seq,
            delivered_message_through_seq,
            &accepted_at,
        )
        .await?;
        if !advanced {
            return Err(AppError::conflict());
        }
    }
    let changed = sqlx::query(
        "UPDATE agent_sessions SET last_processed_activity_seq = ?, updated_at = ? \
         WHERE id = ? AND last_processed_activity_seq <= ?",
    )
    .bind(u64_to_i64(delivered_activity_through_seq)?)
    .bind(accepted_at.as_datetime())
    .bind(session.id.to_string())
    .bind(u64_to_i64(delivered_activity_through_seq)?)
    .execute(&mut *transaction)
    .await
    .map_err(AppError::from)?;
    if changed.rows_affected() != 1 {
        return Err(AppError::conflict());
    }

    let accepted_session = AgentSession {
        last_delivered_message_seq: delivered_message_through_seq
            .unwrap_or(session.last_delivered_message_seq),
        last_processed_activity_seq: delivered_activity_through_seq,
        updated_at: accepted_at,
        ..session
    };
    transaction.commit().await.map_err(AppError::from)?;

    Ok(Some(AcceptedTurnInput {
        session: accepted_session,
    }))
}

/// Persists one compact normalized tool lifecycle event for a running turn.
///
/// The adapter never supplies a canonical payload directly. The repository
/// attaches the durable session and job identities, uses a system author, and
/// rejects a stale worker after the turn is no longer running.
pub async fn append_running_agent_tool_lifecycle(
    pool: &SqlitePool,
    claim: &ClaimedAgentJob,
    lifecycle: AgentToolLifecycle,
    occurred_at: Timestamp,
) -> AppResult<ChannelEvent> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    let job = get_agent_job_in_transaction(&mut transaction, claim.job.id).await?;
    let session =
        get_agent_session_by_id_in_transaction(&mut transaction, claim.session.id).await?;
    ensure_running_claim(&job, &session, claim)?;

    let payload = match lifecycle {
        AgentToolLifecycle::Started { tool_name, label } => {
            ChannelEventPayload::ToolStarted(ToolStartedEventPayload {
                agent_session_id: session.id,
                agent_job_id: job.id,
                tool_name,
                label,
            })
        }
        AgentToolLifecycle::Finished {
            tool_name,
            label,
            outcome,
        } => ChannelEventPayload::ToolFinished(ToolFinishedEventPayload {
            agent_session_id: session.id,
            agent_job_id: job.id,
            tool_name,
            label,
            outcome,
        }),
    };
    let event = append_channel_event(
        &mut transaction,
        &NewChannelEvent {
            id: ChannelEventId::new(),
            channel_id: session.channel_id,
            author_type: EventAuthorType::System,
            author_agent_user_id: None,
            payload,
            created_at: occurred_at,
        },
    )
    .await?;
    transaction.commit().await.map_err(AppError::from)?;

    Ok(event)
}

/// Rebuilds only the unavailable provider context for one authorized running turn.
///
/// The job remains `running`, so this is not a retry and cannot replay an
/// interrupted job. The durable provider-session ID and message cursor are
/// cleared together with a compact audit event. The activity cursor returns to
/// the value captured before this claimed turn, preserving the boundary between
/// non-actionable transcript history and the current delivery even when the
/// failed resume had already accepted stdin.
pub async fn rebuild_running_agent_session(
    pool: &SqlitePool,
    claim: &ClaimedAgentJob,
    rebuilt_at: Timestamp,
) -> AppResult<RebuiltRunningAgentSession> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    let job = get_agent_job_in_transaction(&mut transaction, claim.job.id).await?;
    let session =
        get_agent_session_by_id_in_transaction(&mut transaction, claim.session.id).await?;
    ensure_running_claim(&job, &session, claim)?;
    if session.provider_session_id.is_none() {
        return Err(AppError::conflict());
    }

    let event = append_channel_event(
        &mut transaction,
        &NewChannelEvent {
            id: ChannelEventId::new(),
            channel_id: session.channel_id,
            author_type: EventAuthorType::System,
            author_agent_user_id: None,
            payload: ChannelEventPayload::SessionRebuilt(SessionRebuiltEventPayload {
                agent_session_id: session.id,
                agent_job_id: job.id,
                delivery_through_seq: job.delivery_through_seq,
            }),
            created_at: rebuilt_at.clone(),
        },
    )
    .await?;
    let session_changed = transition_agent_session(
        &mut transaction,
        session.id,
        &AgentSessionTransition {
            expected_status: AgentSessionStatus::Running,
            next_status: AgentSessionStatus::Running,
            provider_session_id: None,
            last_completed_turn_seq: session.last_completed_turn_seq,
            updated_at: rebuilt_at.clone(),
        },
    )
    .await?;
    if !session_changed {
        return Err(AppError::conflict());
    }
    let cursor_reset = sqlx::query(
        "UPDATE agent_sessions \
         SET last_delivered_message_seq = 0, last_processed_activity_seq = ? \
         WHERE id = ? AND status = 'running'",
    )
    .bind(u64_to_i64(claim.session.last_processed_activity_seq)?)
    .bind(session.id.to_string())
    .execute(&mut *transaction)
    .await
    .map_err(AppError::from)?;
    if cursor_reset.rows_affected() != 1 {
        return Err(AppError::conflict());
    }

    let rebuilt_session = AgentSession {
        provider_session_id: None,
        last_delivered_message_seq: 0,
        last_processed_activity_seq: claim.session.last_processed_activity_seq,
        updated_at: rebuilt_at,
        ..session
    };
    transaction.commit().await.map_err(AppError::from)?;

    Ok(RebuiltRunningAgentSession {
        event,
        job,
        session: rebuilt_session,
    })
}

/// Atomically records the final durable outcome of a successful running turn.
///
/// The final agent message is inserted exactly once, followed by the matching
/// system lifecycle event. Job completion and the session's idle state commit
/// with those events, so frontend notifications can never expose a partially
/// completed turn.
pub async fn complete_running_agent_turn(
    pool: &SqlitePool,
    claim: &ClaimedAgentJob,
    final_text: String,
    newly_reported_provider_session_id: Option<String>,
    completed_at: Timestamp,
) -> AppResult<CompletedAgentTurn> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    let job = get_agent_job_in_transaction(&mut transaction, claim.job.id).await?;
    let session =
        get_agent_session_by_id_in_transaction(&mut transaction, claim.session.id).await?;
    ensure_running_claim(&job, &session, claim)?;

    // This conditional increment is the final concurrent enforcement point.
    // A worker that loses the race must not persist an eleventh autonomous
    // message; the runtime records that finite case as a successful suppressed
    // outcome rather than retrying it as provider failure.
    let ceiling_incremented = sqlx::query(
        "UPDATE channels SET consecutive_agent_message_count = consecutive_agent_message_count + 1, updated_at = ? \
         WHERE id = ? AND consecutive_agent_message_count < 10",
    )
    .bind(completed_at.as_datetime())
    .bind(session.channel_id.to_string())
    .execute(&mut *transaction)
    .await
    .map_err(AppError::from)?;
    if ceiling_incremented.rows_affected() != 1 {
        return Err(AppError::conflict());
    }

    let message = append_channel_event(
        &mut transaction,
        &NewChannelEvent {
            id: ChannelEventId::new(),
            channel_id: session.channel_id,
            author_type: EventAuthorType::AgentUser,
            author_agent_user_id: Some(session.agent_user_id),
            payload: ChannelEventPayload::Message(MessageEventPayload {
                text: final_text,
                addressed_agent_user_ids: Vec::new(),
            }),
            created_at: completed_at.clone(),
        },
    )
    .await?;
    let downstream_deliveries = append_activity_and_coalesce_deliveries(
        &mut transaction,
        &message,
        DeliveryReason::Messages,
        &completed_at,
        Some(session.id),
        None,
    )
    .await?;
    let turn_finished = append_channel_event(
        &mut transaction,
        &NewChannelEvent {
            id: ChannelEventId::new(),
            channel_id: session.channel_id,
            author_type: EventAuthorType::System,
            author_agent_user_id: None,
            payload: ChannelEventPayload::TurnFinished(TurnFinishedEventPayload {
                agent_session_id: session.id,
                agent_job_id: job.id,
                delivery_through_seq: job.delivery_through_seq,
            }),
            created_at: completed_at.clone(),
        },
    )
    .await?;
    let job_changed = transition_agent_job(
        &mut transaction,
        job.id,
        &AgentJobTransition {
            expected_status: AgentJobStatus::Running,
            next_status: AgentJobStatus::Completed,
            attempt_count: job.attempt_count,
            failure: None,
            started_at: job.started_at.clone(),
            finished_at: Some(completed_at.clone()),
        },
    )
    .await?;
    if !job_changed {
        return Err(AppError::conflict());
    }

    let provider_session_id =
        newly_reported_provider_session_id.or(session.provider_session_id.clone());
    let session_changed = transition_agent_session(
        &mut transaction,
        session.id,
        &AgentSessionTransition {
            expected_status: AgentSessionStatus::Running,
            next_status: AgentSessionStatus::Idle,
            provider_session_id: provider_session_id.clone(),
            last_completed_turn_seq: Some(job.delivery_through_seq),
            updated_at: completed_at.clone(),
        },
    )
    .await?;
    if !session_changed {
        return Err(AppError::conflict());
    }

    let completed_job = AgentJob {
        status: AgentJobStatus::Completed,
        failure: None,
        finished_at: Some(completed_at.clone()),
        ..job
    };
    let completed_session = AgentSession {
        provider_session_id,
        status: AgentSessionStatus::Idle,
        last_completed_turn_seq: Some(completed_job.delivery_through_seq),
        updated_at: completed_at,
        ..session
    };
    transaction.commit().await.map_err(AppError::from)?;

    Ok(CompletedAgentTurn {
        message,
        turn_finished,
        job: completed_job,
        session: completed_session,
        downstream_deliveries,
    })
}

/// Completes a running delivery without appending a visible agent message.
///
/// Callers use this only after the adapter recognized the exact private
/// no-reply marker and verified that the prepared delivery had no mandatory
/// reply. The lifecycle event still gives the frontend a canonical
/// reconciliation boundary without creating downstream delivery work.
pub async fn complete_running_agent_turn_silently(
    pool: &SqlitePool,
    claim: &ClaimedAgentJob,
    newly_reported_provider_session_id: Option<String>,
    completed_at: Timestamp,
) -> AppResult<CompletedSilentAgentTurn> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    let job = get_agent_job_in_transaction(&mut transaction, claim.job.id).await?;
    let session =
        get_agent_session_by_id_in_transaction(&mut transaction, claim.session.id).await?;
    ensure_running_claim(&job, &session, claim)?;
    let turn_finished = append_channel_event(
        &mut transaction,
        &NewChannelEvent {
            id: ChannelEventId::new(),
            channel_id: session.channel_id,
            author_type: EventAuthorType::System,
            author_agent_user_id: None,
            payload: ChannelEventPayload::TurnFinished(TurnFinishedEventPayload {
                agent_session_id: session.id,
                agent_job_id: job.id,
                delivery_through_seq: job.delivery_through_seq,
            }),
            created_at: completed_at.clone(),
        },
    )
    .await?;
    if !transition_agent_job(
        &mut transaction,
        job.id,
        &AgentJobTransition {
            expected_status: AgentJobStatus::Running,
            next_status: AgentJobStatus::Completed,
            attempt_count: job.attempt_count,
            failure: None,
            started_at: job.started_at.clone(),
            finished_at: Some(completed_at.clone()),
        },
    )
    .await?
    {
        return Err(AppError::conflict());
    }
    let provider_session_id =
        newly_reported_provider_session_id.or(session.provider_session_id.clone());
    if !transition_agent_session(
        &mut transaction,
        session.id,
        &AgentSessionTransition {
            expected_status: AgentSessionStatus::Running,
            next_status: AgentSessionStatus::Idle,
            provider_session_id: provider_session_id.clone(),
            last_completed_turn_seq: Some(job.delivery_through_seq),
            updated_at: completed_at.clone(),
        },
    )
    .await?
    {
        return Err(AppError::conflict());
    }
    transaction.commit().await.map_err(AppError::from)?;
    Ok(CompletedSilentAgentTurn {
        turn_finished,
        job: AgentJob {
            status: AgentJobStatus::Completed,
            failure: None,
            finished_at: Some(completed_at.clone()),
            ..job
        },
        session: AgentSession {
            provider_session_id,
            status: AgentSessionStatus::Idle,
            last_completed_turn_seq: Some(claim.job.delivery_through_seq),
            updated_at: completed_at,
            ..session
        },
    })
}

/// Atomically records the finite, sanitized failure of a running turn.
///
/// No text delta or provider diagnostic enters this transaction. Later queued
/// jobs remain queued because the session changes to `failed`, which makes the
/// FIFO claim query refuse dispatch until explicit retry returns it to queued.
pub async fn fail_running_agent_turn(
    pool: &SqlitePool,
    claim: &ClaimedAgentJob,
    failure: SanitizedFailure,
    failed_at: Timestamp,
) -> AppResult<FailedAgentTurn> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    let job = get_agent_job_in_transaction(&mut transaction, claim.job.id).await?;
    let session =
        get_agent_session_by_id_in_transaction(&mut transaction, claim.session.id).await?;
    ensure_running_claim(&job, &session, claim)?;

    let turn_failed = append_channel_event(
        &mut transaction,
        &NewChannelEvent {
            id: ChannelEventId::new(),
            channel_id: session.channel_id,
            author_type: EventAuthorType::System,
            author_agent_user_id: None,
            payload: ChannelEventPayload::TurnFailed(TurnFailedEventPayload {
                agent_session_id: session.id,
                agent_job_id: job.id,
                delivery_through_seq: job.delivery_through_seq,
                failure: failure.clone(),
            }),
            created_at: failed_at.clone(),
        },
    )
    .await?;
    let job_changed = transition_agent_job(
        &mut transaction,
        job.id,
        &AgentJobTransition {
            expected_status: AgentJobStatus::Running,
            next_status: AgentJobStatus::Failed,
            attempt_count: job.attempt_count,
            failure: Some(failure.clone()),
            started_at: job.started_at.clone(),
            finished_at: Some(failed_at.clone()),
        },
    )
    .await?;
    if !job_changed {
        return Err(AppError::conflict());
    }
    let session_changed = transition_agent_session(
        &mut transaction,
        session.id,
        &AgentSessionTransition {
            expected_status: AgentSessionStatus::Running,
            next_status: AgentSessionStatus::Failed,
            provider_session_id: session.provider_session_id.clone(),
            last_completed_turn_seq: session.last_completed_turn_seq,
            updated_at: failed_at.clone(),
        },
    )
    .await?;
    if !session_changed {
        return Err(AppError::conflict());
    }

    let failed_job = AgentJob {
        status: AgentJobStatus::Failed,
        failure: Some(failure),
        finished_at: Some(failed_at.clone()),
        ..job
    };
    let failed_session = AgentSession {
        status: AgentSessionStatus::Failed,
        updated_at: failed_at,
        ..session
    };
    transaction.commit().await.map_err(AppError::from)?;

    Ok(FailedAgentTurn {
        turn_failed,
        job: failed_job,
        session: failed_session,
    })
}

fn ensure_running_claim(
    job: &AgentJob,
    session: &AgentSession,
    claim: &ClaimedAgentJob,
) -> AppResult<()> {
    if job.id != claim.job.id
        || job.agent_session_id != session.id
        || session.id != claim.session.id
        || job.status != AgentJobStatus::Running
        || session.status != AgentSessionStatus::Running
    {
        return Err(AppError::conflict());
    }

    Ok(())
}

/// Reads a bounded, ascending message-only slice for provider prompt context.
///
/// SQLite measures each message's UTF-8 byte length before exposing its text to
/// Rust. The query returns at most one row beyond `maximum_messages`; that row,
/// an over-budget cumulative byte count, or one over `maximum_message_bytes`
/// causes a finite context-limit result without retaining the offending text.
/// Lifecycle, tool, failure, and system events are intentionally excluded.
pub async fn list_prepared_turn_context_messages(
    pool: &SqlitePool,
    session: &AgentSession,
    maximum_message_bytes: usize,
    maximum_total_bytes: usize,
    maximum_messages: usize,
) -> AppResult<Vec<PreparedDeliveryContextMessage>> {
    let maximum_message_bytes = i64::try_from(maximum_message_bytes)
        .map_err(|_| AppError::prepared_turn_context_limit())?;
    let maximum_total_bytes =
        i64::try_from(maximum_total_bytes).map_err(|_| AppError::prepared_turn_context_limit())?;
    let maximum_messages =
        i64::try_from(maximum_messages).map_err(|_| AppError::prepared_turn_context_limit())?;
    let row_limit = maximum_messages
        .checked_add(1)
        .ok_or_else(AppError::prepared_turn_context_limit)?;
    let oversized_text_bytes = maximum_total_bytes
        .checked_add(1)
        .ok_or_else(AppError::prepared_turn_context_limit)?;

    let rows = sqlx::query(
        "WITH candidate_messages AS ( \
             SELECT seq, author_type, author_agent_user_id, body_json, \
                    CASE \
                      WHEN json_type(body_json, '$.text') = 'text' \
                      THEN MIN(length(CAST(json_extract(body_json, '$.text') AS BLOB)), ?) \
                      ELSE ? \
                    END AS message_text_bytes \
             FROM channel_events \
             WHERE channel_id = ? \
                 AND seq > ? \
                 AND json_extract(body_json, '$.type') = 'message' \
             ORDER BY seq ASC \
             LIMIT ? \
         ), measured_messages AS ( \
             SELECT seq, author_type, author_agent_user_id, body_json, message_text_bytes, \
                    row_number() OVER (ORDER BY seq ASC) AS row_position, \
                    sum(message_text_bytes) OVER (ORDER BY seq ASC ROWS UNBOUNDED PRECEDING) \
                      AS cumulative_message_text_bytes \
             FROM candidate_messages \
         ) \
         SELECT seq, author_type, author_agent_user_id, message_text_bytes, row_position, \
                cumulative_message_text_bytes, \
                CASE \
                  WHEN row_position <= ? \
                      AND message_text_bytes <= ? \
                      AND cumulative_message_text_bytes <= ? \
                  THEN json_extract(body_json, '$.text') \
                  ELSE NULL \
                END AS text \
         FROM measured_messages \
         ORDER BY seq ASC",
    )
    .bind(oversized_text_bytes)
    .bind(oversized_text_bytes)
    .bind(session.channel_id.to_string())
    .bind(u64_to_i64(session.last_delivered_message_seq)?)
    .bind(row_limit)
    .bind(maximum_messages)
    .bind(maximum_message_bytes)
    .bind(maximum_total_bytes)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)?;

    rows.iter()
        .map(|row| {
            let row_position = decode_sequence(decode_i64(row, "row_position")?)?;
            let message_text_bytes = decode_i64(row, "message_text_bytes")?;
            let cumulative_message_text_bytes = decode_i64(row, "cumulative_message_text_bytes")?;
            if row_position > maximum_messages as u64
                || message_text_bytes < 0
                || message_text_bytes > maximum_message_bytes
                || cumulative_message_text_bytes < 0
                || cumulative_message_text_bytes > maximum_total_bytes
            {
                return Err(AppError::prepared_turn_context_limit());
            }

            let text = row
                .try_get::<Option<String>, _>("text")
                .map_err(AppError::from)?
                .ok_or_else(AppError::prepared_turn_context_limit)?;
            if text.len() != message_text_bytes as usize {
                return Err(AppError::prepared_turn_context_limit());
            }

            Ok(PreparedDeliveryContextMessage {
                sequence: decode_sequence(decode_i64(row, "seq")?)?,
                author_type: decode_event_author_type(row, "author_type")?,
                author_agent_user_id: decode_optional_agent_user_id(row, "author_agent_user_id")?,
                text,
            })
        })
        .collect()
}

/// Reads a bounded canonical activity slice for prepared delivery assembly.
///
/// Unlike the legacy message-only context helper this includes the typed
/// membership activity needed to refresh a provider's participant directory.
/// It deliberately returns one overflow row so callers can reject an
/// otherwise unbounded prompt before retaining arbitrary transcript data.
pub async fn list_prepared_delivery_activity_events(
    pool: &SqlitePool,
    channel_id: ChannelId,
    after_sequence: u64,
    through_sequence: u64,
    maximum_message_bytes: usize,
    maximum_total_message_bytes: usize,
    maximum_events: usize,
) -> AppResult<Vec<ChannelEvent>> {
    let (
        maximum_message_bytes,
        maximum_total_message_bytes,
        maximum_events,
        row_limit,
        oversized_text_bytes,
    ) = prepared_delivery_message_limits(
        maximum_message_bytes,
        maximum_total_message_bytes,
        maximum_events,
    )?;
    let rows = sqlx::query(
        "WITH candidate_activity AS ( \
             SELECT id, channel_id, seq, author_type, author_agent_user_id, body_json, created_at, \
                    CASE \
                      WHEN json_extract(body_json, '$.type') = 'message' \
                           AND json_type(body_json, '$.text') = 'text' \
                      THEN MIN(length(CAST(json_extract(body_json, '$.text') AS BLOB)), ?) \
                      WHEN json_extract(body_json, '$.type') = 'message' THEN ? \
                      ELSE 0 \
                    END AS message_text_bytes \
             FROM channel_events \
             WHERE channel_id = ? AND seq > ? AND seq <= ? \
               AND json_extract(body_json, '$.type') IN ('message', 'member_joined', 'member_left') \
             ORDER BY seq ASC LIMIT ? \
         ), measured_activity AS ( \
             SELECT id, channel_id, seq, author_type, author_agent_user_id, body_json, created_at, \
                    message_text_bytes, \
                    row_number() OVER (ORDER BY seq ASC) AS row_position, \
                    sum(message_text_bytes) OVER (ORDER BY seq ASC ROWS UNBOUNDED PRECEDING) \
                      AS cumulative_message_text_bytes \
             FROM candidate_activity \
         ) \
         SELECT id, channel_id, seq, author_type, author_agent_user_id, created_at, \
                message_text_bytes, row_position, cumulative_message_text_bytes, \
                CASE \
                  WHEN row_position <= ? \
                      AND message_text_bytes <= ? \
                      AND cumulative_message_text_bytes <= ? \
                  THEN body_json \
                  ELSE NULL \
                END AS body_json \
         FROM measured_activity ORDER BY seq ASC",
    )
    .bind(oversized_text_bytes)
    .bind(oversized_text_bytes)
    .bind(channel_id.to_string())
    .bind(u64_to_i64(after_sequence)?)
    .bind(u64_to_i64(through_sequence)?)
    .bind(row_limit)
    .bind(maximum_events)
    .bind(maximum_message_bytes)
    .bind(maximum_total_message_bytes)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)?;
    decode_bounded_prepared_delivery_events(
        &rows,
        maximum_message_bytes,
        maximum_total_message_bytes,
        maximum_events,
    )
}

/// Reads only bounded historical messages preceding a joined-session boundary.
pub async fn list_prepared_delivery_history_messages(
    pool: &SqlitePool,
    channel_id: ChannelId,
    through_sequence: u64,
    maximum_message_bytes: usize,
    maximum_total_message_bytes: usize,
    maximum_messages: usize,
) -> AppResult<Vec<ChannelEvent>> {
    let (
        maximum_message_bytes,
        maximum_total_message_bytes,
        maximum_messages,
        row_limit,
        oversized_text_bytes,
    ) = prepared_delivery_message_limits(
        maximum_message_bytes,
        maximum_total_message_bytes,
        maximum_messages,
    )?;
    let rows = sqlx::query(
        "WITH candidate_messages AS ( \
             SELECT id, channel_id, seq, author_type, author_agent_user_id, body_json, created_at, \
                    CASE \
                      WHEN json_type(body_json, '$.text') = 'text' \
                      THEN MIN(length(CAST(json_extract(body_json, '$.text') AS BLOB)), ?) \
                      ELSE ? \
                    END AS message_text_bytes \
             FROM channel_events \
             WHERE channel_id = ? AND seq <= ? \
               AND json_extract(body_json, '$.type') = 'message' \
             ORDER BY seq ASC LIMIT ? \
         ), measured_messages AS ( \
             SELECT id, channel_id, seq, author_type, author_agent_user_id, body_json, created_at, \
                    message_text_bytes, \
                    row_number() OVER (ORDER BY seq ASC) AS row_position, \
                    sum(message_text_bytes) OVER (ORDER BY seq ASC ROWS UNBOUNDED PRECEDING) \
                      AS cumulative_message_text_bytes \
             FROM candidate_messages \
         ) \
         SELECT id, channel_id, seq, author_type, author_agent_user_id, created_at, \
                message_text_bytes, row_position, cumulative_message_text_bytes, \
                CASE \
                  WHEN row_position <= ? \
                      AND message_text_bytes <= ? \
                      AND cumulative_message_text_bytes <= ? \
                  THEN body_json \
                  ELSE NULL \
                END AS body_json \
         FROM measured_messages ORDER BY seq ASC",
    )
    .bind(oversized_text_bytes)
    .bind(oversized_text_bytes)
    .bind(channel_id.to_string())
    .bind(u64_to_i64(through_sequence)?)
    .bind(row_limit)
    .bind(maximum_messages)
    .bind(maximum_message_bytes)
    .bind(maximum_total_message_bytes)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)?;
    decode_bounded_prepared_delivery_events(
        &rows,
        maximum_message_bytes,
        maximum_total_message_bytes,
        maximum_messages,
    )
}

/// Converts common prepared-delivery input limits to checked SQLite bindings.
fn prepared_delivery_message_limits(
    maximum_message_bytes: usize,
    maximum_total_message_bytes: usize,
    maximum_events: usize,
) -> AppResult<(i64, i64, i64, i64, i64)> {
    let maximum_message_bytes = i64::try_from(maximum_message_bytes)
        .map_err(|_| AppError::prepared_turn_context_limit())?;
    let maximum_total_message_bytes = i64::try_from(maximum_total_message_bytes)
        .map_err(|_| AppError::prepared_turn_context_limit())?;
    let maximum_events =
        i64::try_from(maximum_events).map_err(|_| AppError::prepared_turn_context_limit())?;
    let row_limit = maximum_events
        .checked_add(1)
        .ok_or_else(AppError::prepared_turn_context_limit)?;
    let oversized_text_bytes = maximum_total_message_bytes
        .checked_add(1)
        .ok_or_else(AppError::prepared_turn_context_limit)?;

    Ok((
        maximum_message_bytes,
        maximum_total_message_bytes,
        maximum_events,
        row_limit,
        oversized_text_bytes,
    ))
}

/// Rejects an overflow or oversized prepared-delivery row before decoding JSON.
///
/// The query intentionally returns `NULL` instead of the raw JSON payload for
/// invalid rows, so arbitrary message text cannot be retained in Rust before a
/// context-limit refusal is returned.
fn decode_bounded_prepared_delivery_events(
    rows: &[SqliteRow],
    maximum_message_bytes: i64,
    maximum_total_message_bytes: i64,
    maximum_events: i64,
) -> AppResult<Vec<ChannelEvent>> {
    rows.iter()
        .map(|row| {
            let row_position = decode_sequence(decode_i64(row, "row_position")?)?;
            let message_text_bytes = decode_i64(row, "message_text_bytes")?;
            let cumulative_message_text_bytes = decode_i64(row, "cumulative_message_text_bytes")?;
            if row_position > maximum_events as u64
                || message_text_bytes < 0
                || message_text_bytes > maximum_message_bytes
                || cumulative_message_text_bytes < 0
                || cumulative_message_text_bytes > maximum_total_message_bytes
            {
                return Err(AppError::prepared_turn_context_limit());
            }

            let body_json = row
                .try_get::<Option<String>, _>("body_json")
                .map_err(AppError::from)?
                .ok_or_else(AppError::prepared_turn_context_limit)?;
            let event = decode_channel_event_with_payload_json(row, body_json)?;
            Ok(event)
        })
        .collect()
}

/// Reads public delivery metadata that is intentionally absent from sidebar DTOs.
pub async fn get_channel_delivery_state(
    pool: &SqlitePool,
    channel_id: ChannelId,
) -> AppResult<(u64, u8)> {
    let row = sqlx::query(
        "SELECT participant_directory_version, consecutive_agent_message_count \
         FROM channels WHERE id = ?",
    )
    .bind(channel_id.to_string())
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)?
    .ok_or_else(AppError::not_found)?;
    let version = decode_delivery_cursor(decode_i64(&row, "participant_directory_version")?)?;
    let count = u8::try_from(decode_i64(&row, "consecutive_agent_message_count")?)
        .map_err(|_| AppError::internal())?;
    if count > 10 {
        return Err(AppError::internal());
    }
    Ok((version, count))
}

/// Inserts a queued agent job in a caller-owned transaction.
pub async fn insert_queued_agent_job(
    transaction: &mut Transaction<'_, Sqlite>,
    new_job: &NewQueuedAgentJob,
) -> AppResult<AgentJob> {
    new_job.validate()?;
    let delivery_through_seq = u64_to_i64(new_job.delivery_through_seq)?;
    let bootstrap_history_through_seq = new_job
        .bootstrap_history_through_seq
        .map(u64_to_i64)
        .transpose()?;
    let delivery_reasons =
        serde_json::to_string(&new_job.delivery_reasons).map_err(|_| AppError::internal())?;
    sqlx::query(
        "INSERT INTO agent_jobs ( \
             id, agent_session_id, delivery_through_seq, delivery_reasons, \
             bootstrap_history_through_seq, eligible_at, status, attempt_count, failure_json, \
             started_at, finished_at, created_at \
         ) VALUES (?, ?, ?, ?, ?, ?, 'queued', 0, NULL, NULL, NULL, ?)",
    )
    .bind(new_job.id.to_string())
    .bind(new_job.agent_session_id.to_string())
    .bind(delivery_through_seq)
    .bind(delivery_reasons)
    .bind(bootstrap_history_through_seq)
    .bind(new_job.eligible_at.as_datetime())
    .bind(new_job.created_at.as_datetime())
    .execute(&mut **transaction)
    .await
    .map_err(AppError::from)?;

    Ok(AgentJob {
        id: new_job.id,
        agent_session_id: new_job.agent_session_id,
        delivery_through_seq: new_job.delivery_through_seq,
        delivery_reasons: new_job.delivery_reasons.clone(),
        bootstrap_history_through_seq: new_job.bootstrap_history_through_seq,
        eligible_at: new_job.eligible_at.clone(),
        status: AgentJobStatus::Queued,
        attempt_count: 0,
        failure: None,
        started_at: None,
        finished_at: None,
        created_at: new_job.created_at.clone(),
    })
}

/// Applies one job lifecycle transition only if its expected prior state matches.
///
/// The boolean result is `false` when another worker or recovery action already
/// changed the job state. It is not an error and the query does not leak SQLite
/// diagnostics to callers.
pub async fn transition_agent_job(
    transaction: &mut Transaction<'_, Sqlite>,
    job_id: AgentJobId,
    transition: &AgentJobTransition,
) -> AppResult<bool> {
    transition.validate()?;
    let failure_json = transition
        .failure
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|_| AppError::internal())?;
    let result = sqlx::query(
        "UPDATE agent_jobs \
         SET status = ?, attempt_count = ?, failure_json = ?, started_at = ?, finished_at = ? \
         WHERE id = ? AND status = ?",
    )
    .bind(agent_job_status_to_sql(transition.next_status))
    .bind(i64::from(transition.attempt_count))
    .bind(failure_json)
    .bind(transition.started_at.as_ref().map(Timestamp::as_datetime))
    .bind(transition.finished_at.as_ref().map(Timestamp::as_datetime))
    .bind(job_id.to_string())
    .bind(agent_job_status_to_sql(transition.expected_status))
    .execute(&mut **transaction)
    .await
    .map_err(AppError::from)?;

    Ok(result.rows_affected() == 1)
}

/// Applies non-cursor session state only when the expected prior state matches.
pub async fn transition_agent_session(
    transaction: &mut Transaction<'_, Sqlite>,
    agent_session_id: AgentSessionId,
    transition: &AgentSessionTransition,
) -> AppResult<bool> {
    transition.validate()?;
    let result = sqlx::query(
        "UPDATE agent_sessions \
         SET status = ?, provider_session_id = ?, last_completed_turn_seq = ?, updated_at = ? \
         WHERE id = ? AND status = ?",
    )
    .bind(agent_session_status_to_sql(transition.next_status))
    .bind(&transition.provider_session_id)
    .bind(
        transition
            .last_completed_turn_seq
            .map(u64_to_i64)
            .transpose()?,
    )
    .bind(transition.updated_at.as_datetime())
    .bind(agent_session_id.to_string())
    .bind(agent_session_status_to_sql(transition.expected_status))
    .execute(&mut **transaction)
    .await
    .map_err(AppError::from)?;

    Ok(result.rows_affected() == 1)
}

/// Advances a session cursor only to a later, existing message in its channel.
///
/// The expected cursor guard prevents stale worker writes. The correlated
/// message check blocks lifecycle events from entering the delivery cursor even
/// if a caller has an otherwise-valid channel sequence.
pub async fn advance_agent_session_delivery_cursor(
    transaction: &mut Transaction<'_, Sqlite>,
    agent_session_id: AgentSessionId,
    expected_last_delivered_seq: u64,
    delivered_through_seq: u64,
    updated_at: &Timestamp,
) -> AppResult<bool> {
    if delivered_through_seq == 0 || delivered_through_seq <= expected_last_delivered_seq {
        return Err(AppError::validation_with_message(
            "The delivery cursor is invalid.",
        ));
    }

    let expected_last_delivered_seq = u64_to_i64(expected_last_delivered_seq)?;
    let delivered_through_seq = u64_to_i64(delivered_through_seq)?;
    if !is_valid_session_context_message(transaction, agent_session_id, delivered_through_seq)
        .await?
    {
        return Ok(false);
    }
    let result = sqlx::query(
        "UPDATE agent_sessions \
         SET last_delivered_message_seq = ?, last_processed_activity_seq = ?, updated_at = ? \
         WHERE id = ? \
             AND last_delivered_message_seq = ? \
             AND EXISTS ( \
                 SELECT 1 \
                 FROM channel_events \
                 WHERE channel_events.channel_id = agent_sessions.channel_id \
                     AND channel_events.seq = ? \
                     AND json_extract(channel_events.body_json, '$.type') = 'message' \
             )",
    )
    .bind(delivered_through_seq)
    .bind(delivered_through_seq)
    .bind(updated_at.as_datetime())
    .bind(agent_session_id.to_string())
    .bind(expected_last_delivered_seq)
    .bind(delivered_through_seq)
    .execute(&mut **transaction)
    .await
    .map_err(AppError::from)?;

    Ok(result.rows_affected() == 1)
}

/// Finds prior-process jobs that were executing at shutdown, without mutating any queue.
///
/// The current delivery high-water mark is temporarily exposed through the
/// current coalesced-delivery model without changing durable state.
pub async fn list_jobs_requiring_startup_recovery(pool: &SqlitePool) -> AppResult<Vec<AgentJob>> {
    let rows = sqlx::query(
        "SELECT id, agent_session_id, delivery_through_seq, delivery_reasons, bootstrap_history_through_seq, eligible_at, status, attempt_count, failure_json, \
                started_at, finished_at, created_at \
         FROM agent_jobs \
         WHERE status IN ('starting', 'running') \
         ORDER BY created_at ASC, id ASC",
    )
    .fetch_all(pool)
    .await
    .map_err(AppError::from)?;

    rows.iter().map(decode_agent_job).collect()
}

/// Verifies that a newly created database has no active delivery requiring
/// recovery.
///
/// Coalesced-delivery recovery semantics arrive with the delivery engine. This
/// initial guard deliberately queries only the fields currently available to
/// startup recovery and does not reinterpret prior application data.
pub async fn recover_interrupted_jobs_on_startup(
    pool: &SqlitePool,
) -> AppResult<Vec<StartupRecoveryRecord>> {
    let recovered_at = Timestamp::now()?;
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)?;
    let rows = sqlx::query(
        "SELECT id, agent_session_id, delivery_through_seq, delivery_reasons, bootstrap_history_through_seq, eligible_at, status, attempt_count, failure_json, \
                started_at, finished_at, created_at \
         FROM agent_jobs \
         WHERE status IN ('starting', 'running') \
         ORDER BY created_at ASC, id ASC",
    )
    .fetch_all(&mut *transaction)
    .await
    .map_err(AppError::from)?;
    let active_jobs = rows
        .iter()
        .map(decode_agent_job)
        .collect::<AppResult<Vec<_>>>()?;
    let mut recovered = Vec::with_capacity(active_jobs.len());

    for job in active_jobs {
        let session =
            get_agent_session_by_id_in_transaction(&mut transaction, job.agent_session_id).await?;
        if !matches!(
            session.status,
            AgentSessionStatus::Starting | AgentSessionStatus::Running
        ) {
            return Err(AppError::conflict());
        }
        let failure = SanitizedFailure::new(crate::domain::AgentFailureCode::Interrupted);
        let event = append_channel_event(
            &mut transaction,
            &NewChannelEvent {
                id: ChannelEventId::new(),
                channel_id: session.channel_id,
                author_type: EventAuthorType::System,
                author_agent_user_id: None,
                payload: ChannelEventPayload::TurnInterrupted(TurnInterruptedEventPayload {
                    agent_session_id: session.id,
                    agent_job_id: job.id,
                    delivery_through_seq: job.delivery_through_seq,
                }),
                created_at: recovered_at.clone(),
            },
        )
        .await?;
        if !transition_agent_job(
            &mut transaction,
            job.id,
            &AgentJobTransition {
                expected_status: job.status,
                next_status: AgentJobStatus::Interrupted,
                attempt_count: job.attempt_count,
                failure: Some(failure.clone()),
                started_at: job.started_at.clone(),
                finished_at: Some(recovered_at.clone()),
            },
        )
        .await?
        {
            return Err(AppError::conflict());
        }
        if !transition_agent_session(
            &mut transaction,
            session.id,
            &AgentSessionTransition {
                expected_status: session.status,
                next_status: AgentSessionStatus::Failed,
                provider_session_id: session.provider_session_id.clone(),
                last_completed_turn_seq: session.last_completed_turn_seq,
                updated_at: recovered_at.clone(),
            },
        )
        .await?
        {
            return Err(AppError::conflict());
        }
        recovered.push(StartupRecoveryRecord {
            event,
            job: AgentJob {
                status: AgentJobStatus::Interrupted,
                failure: Some(failure),
                finished_at: Some(recovered_at.clone()),
                ..job
            },
            session: AgentSession {
                status: AgentSessionStatus::Failed,
                updated_at: recovered_at.clone(),
                ..session
            },
        });
    }

    transaction.commit().await.map_err(AppError::from)?;
    Ok(recovered)
}

fn decode_agent_user(row: &SqliteRow) -> AppResult<AgentUser> {
    Ok(AgentUser {
        id: decode_agent_user_id(row, "id")?,
        display_name: decode_string(row, "display_name")?,
        provider: decode_provider(row, "provider")?,
        model: decode_string(row, "model")?,
        role_summary: decode_string(row, "role_summary")?,
        instructions: decode_string(row, "instructions")?,
        created_at: decode_timestamp(row, "created_at")?,
    })
}

/// Decodes the public projection used by every frontend-facing agent directory.
fn decode_agent_user_summary(row: &SqliteRow) -> AppResult<AgentUserSummary> {
    Ok(AgentUserSummary {
        id: decode_agent_user_id(row, "id")?,
        display_name: decode_string(row, "display_name")?,
        provider: decode_provider(row, "provider")?,
        model: decode_string(row, "model")?,
        role_summary: decode_string(row, "role_summary")?,
    })
}

fn decode_channel(row: &SqliteRow) -> AppResult<Channel> {
    Ok(Channel {
        id: decode_channel_id(row, "channel_id")?,
        name: decode_string(row, "channel_name")?,
        working_directory: row
            .try_get("channel_working_directory")
            .map_err(AppError::from)?,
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
        role_summary: decode_string(row, "agent_user_role_summary")?,
    };

    Ok(Some(ChannelMemberSummary {
        member,
        agent_user,
        agent_session_id: decode_agent_session_id(row, "agent_session_id")?,
        session_status: decode_agent_session_status(row, "agent_session_status")?,
    }))
}

fn decode_channel_event(row: &SqliteRow) -> AppResult<ChannelEvent> {
    let payload_json = decode_string(row, "body_json")?;
    decode_channel_event_with_payload_json(row, payload_json)
}

/// Decodes an event after a prepared-delivery query conditionally exposes JSON.
fn decode_channel_event_with_payload_json(
    row: &SqliteRow,
    payload_json: String,
) -> AppResult<ChannelEvent> {
    let payload: ChannelEventPayload =
        serde_json::from_str(&payload_json).map_err(|_| AppError::internal())?;
    let event = ChannelEvent {
        id: decode_channel_event_id(row, "id")?,
        channel_id: decode_channel_id(row, "channel_id")?,
        seq: decode_sequence(decode_i64(row, "seq")?)?,
        author_type: decode_event_author_type(row, "author_type")?,
        author_agent_user_id: decode_optional_agent_user_id(row, "author_agent_user_id")?,
        payload,
        created_at: decode_timestamp(row, "created_at")?,
    };
    event.validate().map_err(|_| AppError::internal())?;
    Ok(event)
}

fn decode_agent_session(row: &SqliteRow) -> AppResult<AgentSession> {
    AgentSession::new(
        decode_agent_session_id(row, "id")?,
        decode_channel_id(row, "channel_id")?,
        decode_agent_user_id(row, "agent_user_id")?,
        row.try_get("provider_session_id").map_err(AppError::from)?,
        decode_agent_session_status(row, "status")?,
        decode_delivery_cursor(decode_i64(row, "last_delivered_message_seq")?)?,
        decode_delivery_cursor(decode_i64(row, "last_processed_activity_seq")?)?,
        decode_optional_sequence(row, "last_completed_turn_seq")?,
        decode_timestamp(row, "created_at")?,
        decode_timestamp(row, "updated_at")?,
    )
}

fn decode_agent_job(row: &SqliteRow) -> AppResult<AgentJob> {
    let failure_json: Option<String> = row.try_get("failure_json").map_err(AppError::from)?;
    let failure = failure_json
        .as_deref()
        .map(|failure_json| serde_json::from_str(failure_json).map_err(|_| AppError::internal()))
        .transpose()?;

    let delivery_reasons: DeliveryReasons =
        serde_json::from_str(&decode_string(row, "delivery_reasons")?)
            .map_err(|_| AppError::internal())?;
    AgentJob::new(
        decode_agent_job_id(row, "id")?,
        decode_agent_session_id(row, "agent_session_id")?,
        decode_sequence(decode_i64(row, "delivery_through_seq")?)?,
        delivery_reasons,
        decode_optional_sequence(row, "bootstrap_history_through_seq")?,
        decode_timestamp(row, "eligible_at")?,
        decode_agent_job_status(row, "status")?,
        decode_attempt_count(row, "attempt_count")?,
        failure,
        decode_optional_timestamp(row, "started_at")?,
        decode_optional_timestamp(row, "finished_at")?,
        decode_timestamp(row, "created_at")?,
    )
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

fn decode_channel_event_id(row: &SqliteRow, column: &str) -> AppResult<ChannelEventId> {
    decode_uuid(row, column).map(ChannelEventId::from_uuid)
}

fn decode_agent_job_id(row: &SqliteRow, column: &str) -> AppResult<AgentJobId> {
    decode_uuid(row, column).map(AgentJobId::from_uuid)
}

fn decode_optional_agent_user_id(row: &SqliteRow, column: &str) -> AppResult<Option<AgentUserId>> {
    row.try_get::<Option<String>, _>(column)
        .map_err(AppError::from)?
        .map(|id| Uuid::parse_str(&id).map(AgentUserId::from_uuid))
        .transpose()
        .map_err(|_| AppError::internal())
}

fn decode_uuid(row: &SqliteRow, column: &str) -> AppResult<Uuid> {
    Uuid::parse_str(&decode_string(row, column)?).map_err(|_| AppError::internal())
}

fn decode_string(row: &SqliteRow, column: &str) -> AppResult<String> {
    row.try_get(column).map_err(AppError::from)
}

fn decode_i64(row: &SqliteRow, column: &str) -> AppResult<i64> {
    row.try_get(column).map_err(AppError::from)
}

fn decode_sequence(value: i64) -> AppResult<u64> {
    u64::try_from(value)
        .ok()
        .filter(|sequence| *sequence > 0)
        .ok_or_else(AppError::internal)
}

fn decode_delivery_cursor(value: i64) -> AppResult<u64> {
    u64::try_from(value).map_err(|_| AppError::internal())
}

fn decode_optional_sequence(row: &SqliteRow, column: &str) -> AppResult<Option<u64>> {
    row.try_get::<Option<i64>, _>(column)
        .map_err(AppError::from)?
        .map(decode_sequence)
        .transpose()
}

fn decode_attempt_count(row: &SqliteRow, column: &str) -> AppResult<u32> {
    row.try_get::<i64, _>(column)
        .map_err(AppError::from)
        .and_then(|count| u32::try_from(count).map_err(|_| AppError::internal()))
}

fn decode_timestamp(row: &SqliteRow, column: &str) -> AppResult<Timestamp> {
    let timestamp: DateTime<Utc> = row.try_get(column).map_err(AppError::from)?;
    Timestamp::try_from(timestamp).map_err(|_| AppError::internal())
}

fn decode_optional_timestamp(row: &SqliteRow, column: &str) -> AppResult<Option<Timestamp>> {
    row.try_get::<Option<DateTime<Utc>>, _>(column)
        .map_err(AppError::from)?
        .map(|timestamp| Timestamp::try_from(timestamp).map_err(|_| AppError::internal()))
        .transpose()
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

fn decode_event_author_type(row: &SqliteRow, column: &str) -> AppResult<EventAuthorType> {
    match decode_string(row, column)?.as_str() {
        "local_user" => Ok(EventAuthorType::LocalUser),
        "agent_user" => Ok(EventAuthorType::AgentUser),
        "system" => Ok(EventAuthorType::System),
        _ => Err(AppError::internal()),
    }
}

fn decode_agent_job_status(row: &SqliteRow, column: &str) -> AppResult<AgentJobStatus> {
    match decode_string(row, column)?.as_str() {
        "queued" => Ok(AgentJobStatus::Queued),
        "starting" => Ok(AgentJobStatus::Starting),
        "running" => Ok(AgentJobStatus::Running),
        "completed" => Ok(AgentJobStatus::Completed),
        "interrupted" => Ok(AgentJobStatus::Interrupted),
        "failed" => Ok(AgentJobStatus::Failed),
        _ => Err(AppError::internal()),
    }
}

async fn ensure_channel_exists(pool: &SqlitePool, channel_id: ChannelId) -> AppResult<()> {
    let exists: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM channels WHERE id = ?)")
        .bind(channel_id.to_string())
        .fetch_one(pool)
        .await
        .map_err(AppError::from)?;
    if exists == 1 {
        Ok(())
    } else {
        Err(AppError::not_found())
    }
}

async fn ensure_channel_exists_in_transaction(
    transaction: &mut Transaction<'_, Sqlite>,
    channel_id: ChannelId,
) -> AppResult<()> {
    let exists: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM channels WHERE id = ?)")
        .bind(channel_id.to_string())
        .fetch_one(&mut **transaction)
        .await
        .map_err(AppError::from)?;
    if exists == 1 {
        Ok(())
    } else {
        Err(AppError::not_found())
    }
}

async fn is_valid_session_context_message(
    transaction: &mut Transaction<'_, Sqlite>,
    agent_session_id: AgentSessionId,
    sequence: i64,
) -> AppResult<bool> {
    let body_json: Option<String> = sqlx::query_scalar(
        "SELECT channel_events.body_json \
         FROM agent_sessions \
         INNER JOIN channel_events ON channel_events.channel_id = agent_sessions.channel_id \
         WHERE agent_sessions.id = ? AND channel_events.seq = ?",
    )
    .bind(agent_session_id.to_string())
    .bind(sequence)
    .fetch_optional(&mut **transaction)
    .await
    .map_err(AppError::from)?;
    let Some(body_json) = body_json else {
        return Ok(false);
    };

    let payload: ChannelEventPayload =
        serde_json::from_str(&body_json).map_err(|_| AppError::internal())?;
    payload.validate().map_err(|_| AppError::internal())?;
    Ok(payload.is_chat_message())
}

fn u64_to_i64(value: u64) -> AppResult<i64> {
    i64::try_from(value).map_err(|_| AppError::validation_with_message("The sequence is invalid."))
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

const fn event_author_type_to_sql(author_type: EventAuthorType) -> &'static str {
    match author_type {
        EventAuthorType::LocalUser => "local_user",
        EventAuthorType::AgentUser => "agent_user",
        EventAuthorType::System => "system",
    }
}

const fn agent_job_status_to_sql(status: AgentJobStatus) -> &'static str {
    match status {
        AgentJobStatus::Queued => "queued",
        AgentJobStatus::Starting => "starting",
        AgentJobStatus::Running => "running",
        AgentJobStatus::Completed => "completed",
        AgentJobStatus::Interrupted => "interrupted",
        AgentJobStatus::Failed => "failed",
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use chrono::{TimeZone, Utc};
    use sqlx::SqlitePool;
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::*;
    use crate::domain::{
        AgentFailureCode, ChannelEventType, DeliveryReason, DeliveryReasons, MessageEventPayload,
        TurnStartedEventPayload,
    };

    #[test]
    fn session_transitions_reject_provider_session_ids_codex_cannot_resume() {
        for provider_session_id in [" provider-session", "provider-session ", "-option"] {
            assert!(
                AgentSessionTransition {
                    expected_status: AgentSessionStatus::Running,
                    next_status: AgentSessionStatus::Idle,
                    provider_session_id: Some(provider_session_id.to_owned()),
                    last_completed_turn_seq: Some(1),
                    updated_at: timestamp(1),
                }
                .validate()
                .is_err(),
                "{provider_session_id:?} must not become durable provider state"
            );
        }

        assert!(AgentSessionTransition {
            expected_status: AgentSessionStatus::Running,
            next_status: AgentSessionStatus::Idle,
            provider_session_id: Some("provider-session".to_owned()),
            last_completed_turn_seq: Some(1),
            updated_at: timestamp(1),
        }
        .validate()
        .is_ok());
    }

    #[test]
    fn delivery_batch_deadline_can_select_each_randomized_delay() {
        let activity_at = timestamp(1);

        for (random_byte, delay_seconds) in [(0_u8, 1_u32), (1, 2), (2, 3)] {
            let mut event_id_bytes = [0_u8; 16];
            event_id_bytes[0] = random_byte;
            let event_id = ChannelEventId::from_uuid(Uuid::from_bytes(event_id_bytes));

            assert_eq!(
                delivery_batch_deadline(&activity_at, event_id)
                    .expect("a supported batch deadline should persist"),
                timestamp(1 + delay_seconds)
            );
        }
    }

    #[tokio::test]
    async fn agent_users_insert_and_list_with_uuid_tie_breaking() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let first_agent = agent_user("First", 1);
        let second_agent = agent_user("Second", 1);
        let mut expected = vec![
            AgentUserSummary::from(&first_agent),
            AgentUserSummary::from(&second_agent),
        ];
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

        let public_list = serde_json::to_value(list_agent_users(&pool).await.unwrap())
            .expect("public list summaries should serialize");
        assert!(
            !public_list.to_string().contains(&first_agent.instructions),
            "the frontend-facing agent list must never serialize persona instructions"
        );
    }

    #[tokio::test]
    async fn current_member_summaries_expose_public_roles_without_private_instructions() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let channel = new_channel("Public roles", "/workspace/public-roles", 1);
        let mut agent = agent_user("Security reviewer", 1);
        agent.role_summary = "Security-focused reviewer".to_owned();
        agent.instructions = "Private: inspect deployment credentials.".to_owned();
        let joined_at = timestamp(2);
        let session_id = AgentSessionId::new();

        insert_channel(&pool, &channel)
            .await
            .expect("channel should insert");
        insert_agent_user(&pool, &agent)
            .await
            .expect("agent should insert");
        sqlx::query(
            "INSERT INTO channel_agent_members (channel_id, agent_user_id, joined_at) \
             VALUES (?, ?, ?)",
        )
        .bind(channel.id.to_string())
        .bind(agent.id.to_string())
        .bind(joined_at.as_datetime())
        .execute(&pool)
        .await
        .expect("membership should insert through the current schema");
        sqlx::query(
            "INSERT INTO agent_sessions ( \
                 id, channel_id, agent_user_id, provider_session_id, status, \
                 last_delivered_message_seq, last_processed_activity_seq, \
                 last_completed_turn_seq, created_at, updated_at \
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(session_id.to_string())
        .bind(channel.id.to_string())
        .bind(agent.id.to_string())
        .bind(Option::<String>::None)
        .bind("idle")
        .bind(0_i64)
        .bind(0_i64)
        .bind(Option::<i64>::None)
        .bind(joined_at.as_datetime())
        .bind(joined_at.as_datetime())
        .execute(&pool)
        .await
        .expect("current-schema session should insert");

        let members = list_channel_member_summaries(&pool, channel.id)
            .await
            .expect("current member summaries should load");
        assert_eq!(members.len(), 1);
        assert_eq!(members[0].agent_user.role_summary, agent.role_summary);
        assert_eq!(members[0].agent_session_id, session_id);

        let public_member = serde_json::to_value(&members[0].agent_user)
            .expect("member summaries should serialize");
        assert!(
            public_member.get("instructions").is_none(),
            "a public participant summary must not expose private persona instructions"
        );
    }

    #[tokio::test]
    async fn historical_agent_directory_retains_deactivated_public_identities_without_instructions()
    {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let channel = new_channel("Retained transcript", "/workspace/retained-transcript", 1);
        let mut former_agent = agent_user("Former reviewer", 1);
        former_agent.role_summary = "Architecture reviewer".to_owned();
        former_agent.instructions = "Private historical instruction.".to_owned();

        insert_channel(&pool, &channel)
            .await
            .expect("channel should insert");
        insert_agent_user(&pool, &former_agent)
            .await
            .expect("agent should insert");
        invite_agent_to_channel(&pool, &invitation(channel.id, former_agent.id, 2))
            .await
            .expect("agent should join");
        sqlx::query("UPDATE agent_users SET is_deleted = 1 WHERE id = ?")
            .bind(former_agent.id.to_string())
            .execute(&pool)
            .await
            .expect("agent should deactivate");

        assert!(
            list_channel_member_summaries(&pool, channel.id)
                .await
                .expect("active members should remain readable")
                .is_empty(),
            "a deactivated agent must not remain an active participant"
        );
        let historical_agent_users = list_channel_historical_agent_users(&pool, channel.id)
            .await
            .expect("historical identities should remain readable");
        assert_eq!(
            historical_agent_users,
            vec![AgentUserSummary::from(&former_agent)]
        );
        let public_identity = serde_json::to_value(&historical_agent_users[0])
            .expect("historical identity should serialize");
        assert!(
            public_identity.get("instructions").is_none(),
            "historical transcript labels must not expose private persona instructions"
        );
    }

    #[tokio::test]
    async fn recipient_snapshots_include_only_active_sessions_and_exclude_the_author() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let channel = new_channel("Recipients", "/workspace/recipients", 1);
        let first_agent = agent_user("First recipient", 1);
        let second_agent = agent_user("Second recipient", 1);
        let deleted_agent = agent_user("Deleted recipient", 1);
        insert_channel(&pool, &channel)
            .await
            .expect("channel should insert");
        for agent in [&first_agent, &second_agent, &deleted_agent] {
            insert_agent_user(&pool, agent)
                .await
                .expect("agent should insert");
        }
        let first_session =
            invite_agent_to_channel(&pool, &invitation(channel.id, first_agent.id, 2))
                .await
                .expect("first invitation should succeed")
                .session;
        let second_session =
            invite_agent_to_channel(&pool, &invitation(channel.id, second_agent.id, 3))
                .await
                .expect("second invitation should succeed")
                .session;
        let deleted_session =
            invite_agent_to_channel(&pool, &invitation(channel.id, deleted_agent.id, 4))
                .await
                .expect("third invitation should succeed")
                .session;

        let mut transaction = pool.begin().await.expect("transaction should begin");
        assert_eq!(
            snapshot_active_recipient_session_ids(&mut transaction, channel.id, None)
                .await
                .expect("all active sessions should be snapshot"),
            vec![first_session.id, second_session.id, deleted_session.id],
            "recipient snapshots use session creation order rather than address metadata"
        );
        assert_eq!(
            snapshot_active_recipient_session_ids(
                &mut transaction,
                channel.id,
                Some(second_session.id)
            )
            .await
            .expect("the author session should be excluded"),
            vec![first_session.id, deleted_session.id],
            "agent-authored activity must never queue a self-reply"
        );
        transaction
            .commit()
            .await
            .expect("initial snapshot read should commit");

        deactivate_agent_user(&pool, deleted_agent.id)
            .await
            .expect("inactive agent should leave future recipient snapshots");

        let mut transaction = pool.begin().await.expect("transaction should begin");
        assert_eq!(
            snapshot_active_recipient_session_ids(&mut transaction, channel.id, None)
                .await
                .expect("active sessions should remain snapshotable"),
            vec![first_session.id, second_session.id],
            "deactivated agents are excluded even though their durable sessions remain for history"
        );
    }

    #[tokio::test]
    async fn direct_message_addresses_must_match_its_single_agent_id_exactly() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let agent = agent_user("Direct recipient", 1);
        insert_agent_user(&pool, &agent)
            .await
            .expect("agent should insert");
        let direct_message = create_direct_message(
            &pool,
            &NewDirectMessage {
                channel: new_channel("Direct recipient", "/workspace/direct-recipient", 2),
                agent_user_id: agent.id,
                agent_session_id: AgentSessionId::new(),
                joined_at: timestamp(2),
            },
        )
        .await
        .expect("direct message should create");
        let channel_id = match direct_message {
            DirectMessageCreation::Created { channel, .. } => channel.id,
            DirectMessageCreation::Existing { .. } => {
                panic!("the first direct-message creation must allocate a channel")
            }
        };

        let mut transaction = pool.begin().await.expect("transaction should begin");
        validate_direct_message_addresses(&mut transaction, channel_id, &[agent.id])
            .await
            .expect("the direct-message agent is the only valid implicit address");
        for addresses in [Vec::new(), vec![AgentUserId::new()]] {
            assert_eq!(
                validate_direct_message_addresses(&mut transaction, channel_id, &addresses)
                    .await
                    .expect_err("a direct message must use its mapped durable agent ID"),
                AppError::validation_with_message("A direct message must address its agent.")
            );
        }
    }

    #[tokio::test]
    async fn deactivating_an_agent_interrupts_active_turns_before_hiding_its_profile() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, agent, session) = create_invited_session(&pool).await;
        let first_message = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "Start this turn.", 3),
        )
        .await
        .expect("first prompt should persist");
        let running_job = insert_queued_job(&pool, session.id, first_message.seq, 4).await;
        let claim = claim_oldest_queued_agent_job(&pool, session.id, timestamp(5))
            .await
            .expect("queued job should claim")
            .expect("the queued job should exist");
        mark_claimed_agent_job_running(&pool, claim, timestamp(6))
            .await
            .expect("claimed job should begin running")
            .expect("the claim should remain current");

        let second_message = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "Queue another turn.", 7),
        )
        .await
        .expect("second prompt should persist");
        let queued_job = insert_queued_job(&pool, session.id, second_message.seq, 8).await;

        let deactivation = deactivate_agent_user(&pool, agent.id)
            .await
            .expect("an active agent should still deactivate");
        assert_eq!(deactivation.interrupted_turns.len(), 2);
        assert_eq!(
            deactivation
                .interrupted_turns
                .iter()
                .map(|turn| turn.job.id)
                .collect::<Vec<_>>(),
            vec![running_job.id, queued_job.id]
        );
        assert_eq!(deactivation.updated_sessions.len(), 1);
        assert_eq!(deactivation.updated_sessions[0].id, session.id);
        assert_eq!(
            deactivation.updated_sessions[0].status,
            AgentSessionStatus::Failed
        );

        for job_id in [running_job.id, queued_job.id] {
            let job = get_agent_job(&pool, job_id)
                .await
                .expect("interrupted job should remain readable");
            assert_eq!(job.status, AgentJobStatus::Interrupted);
            assert_eq!(
                job.failure,
                Some(SanitizedFailure::new(AgentFailureCode::Interrupted))
            );
            assert!(job.finished_at.is_some());
        }
        assert_eq!(
            get_agent_session_by_id(&pool, session.id)
                .await
                .expect("the historical session should remain readable")
                .status,
            AgentSessionStatus::Failed
        );
        assert!(list_agent_users(&pool)
            .await
            .expect("active profiles should remain listable")
            .is_empty());
        assert_eq!(
            get_agent_user(&pool, agent.id)
                .await
                .expect_err("deactivated profile must reject new work"),
            AppError::not_found()
        );
        assert_eq!(
            retry_agent_job(&pool, queued_job.id, timestamp(9))
                .await
                .expect_err("deactivated profiles cannot retry interrupted work"),
            AppError::not_found()
        );

        let events = list_channel_event_page(
            &pool,
            channel.id,
            &EventPageRequest {
                cursor: None,
                direction: EventPageDirection::After,
                limit: Some(10),
            },
        )
        .await
        .expect("interruption events should remain in transcript");
        assert_eq!(
            events
                .events
                .iter()
                .map(ChannelEvent::event_type)
                .collect::<Vec<_>>(),
            vec![
                ChannelEventType::Message,
                ChannelEventType::Message,
                ChannelEventType::TurnInterrupted,
                ChannelEventType::TurnInterrupted,
                ChannelEventType::MemberLeft,
            ]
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
        assert_eq!(
            first_member_summary.agent_user.role_summary, first_agent.role_summary,
            "channel participant data must expose the agent's public role"
        );
        let public_member = serde_json::to_value(&first_member_summary.agent_user)
            .expect("member summaries should serialize");
        assert!(
            public_member.get("instructions").is_none(),
            "channel participant data must not expose private persona instructions"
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

    #[tokio::test]
    async fn concurrent_style_event_appends_allocate_unique_channel_sequences() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let channel = new_channel("Channel", "/workspace/channel", 1);
        insert_channel(&pool, &channel)
            .await
            .expect("channel insertion should succeed");

        let first_event = local_message_event(channel.id, "First", 2);
        let second_event = local_message_event(channel.id, "Second", 3);
        let (first, second) = tokio::join!(
            append_channel_event_atomically(&pool, &first_event),
            append_channel_event_atomically(&pool, &second_event),
        );
        let mut sequences = vec![
            first.expect("first concurrent append should succeed").seq,
            second.expect("second concurrent append should succeed").seq,
        ];
        sequences.sort_unstable();

        assert_eq!(sequences, vec![1, 2]);
        let page = list_channel_event_page(
            &pool,
            channel.id,
            &EventPageRequest {
                cursor: None,
                direction: EventPageDirection::After,
                limit: Some(10),
            },
        )
        .await
        .expect("appended events should list");
        assert_eq!(
            page.events
                .iter()
                .map(|event| event.seq)
                .collect::<Vec<_>>(),
            vec![1, 2],
            "one-statement allocation keeps the per-channel sequence unique"
        );
    }

    #[tokio::test]
    async fn keyset_event_pages_have_stable_order_without_skips_or_duplicates() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let channel = new_channel("Channel", "/workspace/channel", 1);
        insert_channel(&pool, &channel)
            .await
            .expect("channel insertion should succeed");
        for second in 2..=6 {
            append_channel_event_atomically(
                &pool,
                &local_message_event(channel.id, &format!("Message {second}"), second),
            )
            .await
            .expect("event insertion should succeed");
        }

        let before_sequences =
            collect_all_page_sequences(&pool, channel.id, EventPageDirection::Before, 2).await;
        let after_sequences =
            collect_all_page_sequences(&pool, channel.id, EventPageDirection::After, 2).await;

        assert_eq!(before_sequences, vec![5, 4, 3, 2, 1]);
        assert_eq!(after_sequences, vec![1, 2, 3, 4, 5]);
        assert_eq!(
            after_sequences
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            after_sequences.len(),
            "each strict keyset continuation yields a sequence at most once"
        );
    }

    #[tokio::test]
    async fn rapid_activity_coalesces_one_delivery_per_recipient_without_extending_its_batch_deadline(
    ) {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let channel = new_channel("Channel", "/workspace/channel", 1);
        let first_agent = agent_user("First agent", 1);
        let second_agent = agent_user("Second agent", 1);
        insert_channel(&pool, &channel)
            .await
            .expect("channel insertion should succeed");
        insert_agent_user(&pool, &first_agent)
            .await
            .expect("first agent insertion should succeed");
        insert_agent_user(&pool, &second_agent)
            .await
            .expect("second agent insertion should succeed");
        let first_session =
            invite_agent_to_channel(&pool, &invitation(channel.id, first_agent.id, 2))
                .await
                .expect("first invitation should succeed")
                .session;
        let second_session =
            invite_agent_to_channel(&pool, &invitation(channel.id, second_agent.id, 2))
                .await
                .expect("second invitation should succeed")
                .session;

        let mut transaction = pool.begin().await.expect("transaction should begin");
        let message = append_channel_event(
            &mut transaction,
            &local_message_event(channel.id, "First activity", 3),
        )
        .await
        .expect("message should append");
        let first_deliveries = append_activity_and_coalesce_deliveries(
            &mut transaction,
            &message,
            DeliveryReason::Messages,
            &timestamp(3),
            None,
            None,
        )
        .await
        .expect("first activity should queue each recipient");
        assert_eq!(first_deliveries.len(), 2);
        let first_deadline = first_deliveries
            .first()
            .expect("each recipient should receive the first delivery")
            .job
            .eligible_at
            .clone();
        assert_randomized_delivery_deadline(&first_deadline, &timestamp(3));
        for delivery in &first_deliveries {
            assert_eq!(delivery.job.status, AgentJobStatus::Queued);
            assert_eq!(delivery.job.delivery_through_seq, message.seq);
            assert_eq!(
                delivery.job.delivery_reasons,
                DeliveryReasons::single(DeliveryReason::Messages)
            );
            assert_eq!(delivery.job.eligible_at, first_deadline);
            assert_eq!(delivery.session.status, AgentSessionStatus::Queued);
            assert_eq!(delivery.session.updated_at, timestamp(3));
        }

        let roster_change = append_channel_event(
            &mut transaction,
            &NewChannelEvent {
                id: ChannelEventId::new(),
                channel_id: channel.id,
                author_type: EventAuthorType::System,
                author_agent_user_id: None,
                payload: ChannelEventPayload::MemberJoined(
                    crate::domain::MemberJoinedEventPayload {
                        agent_user_id: first_agent.id,
                    },
                ),
                created_at: timestamp(6),
            },
        )
        .await
        .expect("roster activity should append");
        let coalesced_deliveries = append_activity_and_coalesce_deliveries(
            &mut transaction,
            &roster_change,
            DeliveryReason::MembershipChanged,
            &timestamp(6),
            None,
            None,
        )
        .await
        .expect("roster activity should coalesce each recipient");

        assert_eq!(coalesced_deliveries.len(), 2);
        for delivery in &coalesced_deliveries {
            let original = first_deliveries
                .iter()
                .find(|first| first.job.agent_session_id == delivery.job.agent_session_id)
                .expect("each recipient should retain its original queued delivery");
            assert_eq!(delivery.job.id, original.job.id);
            assert_eq!(delivery.job.delivery_through_seq, roster_change.seq);
            assert_eq!(
                delivery.job.delivery_reasons,
                DeliveryReasons::new(
                    [DeliveryReason::Messages, DeliveryReason::MembershipChanged,]
                )
                .expect("known distinct reasons should form a set")
            );
            assert_eq!(
                delivery.job.eligible_at, first_deadline,
                "coalesced activity must join its first message's batch instead of extending it"
            );
            assert_eq!(delivery.session.status, AgentSessionStatus::Queued);
            assert_eq!(delivery.session.updated_at, timestamp(3));
        }
        transaction
            .commit()
            .await
            .expect("coalesced deliveries should commit together");

        for session in [first_session, second_session] {
            let jobs = list_queued_agent_jobs(&pool, session.id)
                .await
                .expect("queued delivery should remain readable");
            assert_eq!(jobs.len(), 1);
            assert_eq!(jobs[0].delivery_through_seq, roster_change.seq);
            assert_eq!(jobs[0].eligible_at, first_deadline);
        }
    }

    #[tokio::test]
    async fn coalesced_delivery_has_no_durable_effect_until_the_owning_transaction_commits() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, _agent, session) = create_invited_session(&pool).await;

        let mut transaction = pool.begin().await.expect("transaction should begin");
        let event = append_channel_event(
            &mut transaction,
            &local_message_event(channel.id, "Discard this activity", 3),
        )
        .await
        .expect("message should append in the transaction");
        let deliveries = append_activity_and_coalesce_deliveries(
            &mut transaction,
            &event,
            DeliveryReason::Messages,
            &timestamp(3),
            None,
            None,
        )
        .await
        .expect("activity should be queued in the transaction");
        assert_eq!(deliveries.len(), 1);
        transaction
            .rollback()
            .await
            .expect("transaction rollback should succeed");

        assert!(
            list_queued_agent_jobs(&pool, session.id)
                .await
                .expect("queued jobs should remain readable")
                .is_empty(),
            "a repository helper cannot publish or wake work before its owning commit"
        );
        assert_eq!(
            get_agent_session_by_id(&pool, session.id)
                .await
                .expect("session should remain readable")
                .status,
            AgentSessionStatus::Idle
        );
    }

    #[tokio::test]
    async fn joined_delivery_preserves_prior_messages_as_history_and_coalesces_later_activity() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let channel = new_channel("Channel", "/workspace/channel", 1);
        let existing_agent = agent_user("Existing agent", 1);
        let joining_agent = agent_user("Joining agent", 1);
        insert_channel(&pool, &channel)
            .await
            .expect("channel should insert");
        insert_agent_user(&pool, &existing_agent)
            .await
            .expect("existing agent should insert");
        insert_agent_user(&pool, &joining_agent)
            .await
            .expect("joining agent should insert");
        let existing_session =
            invite_agent_to_channel(&pool, &invitation(channel.id, existing_agent.id, 2))
                .await
                .expect("existing agent should join")
                .session;
        let historical_message = append_channel_event_atomically(
            &pool,
            &local_message_event(
                channel.id,
                "Please coordinate with @Joining agent when they arrive.",
                3,
            ),
        )
        .await
        .expect("historical message should append");
        let joining_session =
            invite_agent_to_channel(&pool, &invitation(channel.id, joining_agent.id, 4))
                .await
                .expect("joining agent membership should insert")
                .session;

        let joined = append_member_joined_activity(
            &pool,
            channel.id,
            joining_agent.id,
            joining_session.id,
            timestamp(5),
        )
        .await
        .expect("joined activity should commit");
        assert!(matches!(
            joined.event.payload,
            ChannelEventPayload::MemberJoined(ref payload)
                if payload.agent_user_id == joining_agent.id
        ));
        assert_eq!(joined.event.seq, historical_message.seq + 1);

        let existing_join_activity = get_oldest_queued_agent_job(&pool, existing_session.id)
            .await
            .expect("existing delivery should read")
            .expect("existing session should receive roster activity");
        assert_eq!(
            existing_join_activity.delivery_reasons,
            DeliveryReasons::single(DeliveryReason::MembershipChanged)
        );
        assert_eq!(
            existing_join_activity.bootstrap_history_through_seq, None,
            "only the new session receives historical bootstrap context"
        );
        assert_eq!(
            existing_join_activity.delivery_through_seq,
            joined.event.seq
        );

        let joining_delivery = get_oldest_queued_agent_job(&pool, joining_session.id)
            .await
            .expect("joined delivery should read")
            .expect("new session should receive a bootstrap delivery");
        assert_eq!(
            joining_delivery.delivery_reasons,
            DeliveryReasons::single(DeliveryReason::Joined)
        );
        assert_eq!(
            joining_delivery.bootstrap_history_through_seq,
            Some(historical_message.seq),
            "the latest message before the join event is historical, even when its visible text names the joining agent"
        );
        assert_eq!(joining_delivery.delivery_through_seq, joined.event.seq);
        assert_randomized_delivery_deadline(&joining_delivery.eligible_at, &timestamp(5));
        assert_eq!(
            get_agent_session_by_id(&pool, joining_session.id)
                .await
                .expect("joining session should read")
                .status,
            AgentSessionStatus::Queued
        );

        let mut transaction = pool.begin().await.expect("transaction should begin");
        let later_message = append_channel_event(
            &mut transaction,
            &local_message_event(channel.id, "This is new work after the join.", 10),
        )
        .await
        .expect("later message should append");
        append_activity_and_coalesce_deliveries(
            &mut transaction,
            &later_message,
            DeliveryReason::Messages,
            &timestamp(10),
            None,
            None,
        )
        .await
        .expect("later activity should coalesce");
        transaction
            .commit()
            .await
            .expect("later activity should commit");

        let joined_after_later_activity = get_oldest_queued_agent_job(&pool, joining_session.id)
            .await
            .expect("coalesced joined delivery should read")
            .expect("joined delivery should remain queued");
        assert_eq!(joined_after_later_activity.id, joining_delivery.id);
        assert_eq!(
            joined_after_later_activity.delivery_reasons,
            DeliveryReasons::new([DeliveryReason::Messages, DeliveryReason::Joined])
                .expect("known reasons should form a set")
        );
        assert_eq!(
            joined_after_later_activity.bootstrap_history_through_seq,
            Some(historical_message.seq),
            "later activity must not turn bootstrap history into new work"
        );
        assert_eq!(
            joined_after_later_activity.delivery_through_seq, later_message.seq,
            "only post-join activity advances the delivery high-water mark"
        );
        assert_eq!(
            joined_after_later_activity.eligible_at, joining_delivery.eligible_at,
            "later activity joins the existing batch without extending its deadline"
        );
    }

    #[tokio::test]
    async fn only_a_completed_chat_message_can_advance_a_delivery_cursor() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, agent, session) = create_invited_session(&pool).await;
        let message =
            append_channel_event_atomically(&pool, &local_message_event(channel.id, "Context", 4))
                .await
                .expect("message append should succeed");
        let lifecycle_event = append_channel_event_atomically(
            &pool,
            &NewChannelEvent {
                id: ChannelEventId::new(),
                channel_id: channel.id,
                author_type: EventAuthorType::System,
                author_agent_user_id: None,
                payload: ChannelEventPayload::TurnStarted(TurnStartedEventPayload {
                    agent_session_id: session.id,
                    agent_job_id: AgentJobId::new(),
                    delivery_through_seq: message.seq,
                }),
                created_at: timestamp(5),
            },
        )
        .await
        .expect("lifecycle append should succeed");

        let mut transaction = pool.begin().await.expect("transaction should begin");
        assert!(
            !advance_agent_session_delivery_cursor(
                &mut transaction,
                session.id,
                0,
                lifecycle_event.seq,
                &timestamp(6),
            )
            .await
            .expect("guarded lifecycle update should run"),
            "a lifecycle event must never be accepted as context"
        );
        transaction
            .commit()
            .await
            .expect("rejected update transaction should commit");

        let unchanged = get_agent_session(&pool, channel.id, agent.id)
            .await
            .expect("session should remain readable");
        assert_eq!(unchanged.last_delivered_message_seq, 0);

        let mut transaction = pool.begin().await.expect("transaction should begin");
        assert!(
            advance_agent_session_delivery_cursor(
                &mut transaction,
                session.id,
                0,
                message.seq,
                &timestamp(7),
            )
            .await
            .expect("message cursor update should run"),
            "an existing message in the session channel is valid context"
        );
        transaction
            .commit()
            .await
            .expect("message cursor transaction should commit");

        let advanced = get_agent_session(&pool, channel.id, agent.id)
            .await
            .expect("session should remain readable");
        assert_eq!(advanced.last_delivered_message_seq, message.seq);
        assert_eq!(
            list_prepared_turn_context_messages(&pool, &advanced, 32_000, 256 * 1024, 1_024)
                .await
                .expect("context messages should list"),
            Vec::<PreparedDeliveryContextMessage>::new(),
            "the delivered message is not repeated after the cursor advances"
        );
    }

    #[tokio::test]
    async fn guarded_lifecycle_transitions_and_recovery_selection_preserve_queued_jobs() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, first_agent, first_session) = create_invited_session(&pool).await;
        let second_agent = agent_user("Second agent", 2);
        insert_agent_user(&pool, &second_agent)
            .await
            .expect("second agent insertion should succeed");
        let second_session = invite_agent_to_channel(
            &pool,
            &NewAgentInvitation {
                channel_id: channel.id,
                agent_user_id: second_agent.id,
                agent_session_id: AgentSessionId::new(),
                joined_at: timestamp(3),
            },
        )
        .await
        .expect("second invitation should succeed")
        .session;

        let first_job = insert_queued_job(&pool, first_session.id, 1, 4).await;
        let second_job = insert_queued_job(&pool, second_session.id, 2, 5).await;

        let mut transaction = pool.begin().await.expect("transaction should begin");
        assert!(
            !transition_agent_job(
                &mut transaction,
                first_job.id,
                &AgentJobTransition {
                    expected_status: AgentJobStatus::Starting,
                    next_status: AgentJobStatus::Running,
                    attempt_count: first_job.attempt_count,
                    failure: None,
                    started_at: Some(timestamp(7)),
                    finished_at: None,
                },
            )
            .await
            .expect("mismatched job transition should run"),
            "the expected prior state is part of the update guard"
        );
        assert!(transition_agent_job(
            &mut transaction,
            first_job.id,
            &AgentJobTransition {
                expected_status: AgentJobStatus::Queued,
                next_status: AgentJobStatus::Starting,
                attempt_count: first_job.attempt_count,
                failure: None,
                started_at: Some(timestamp(7)),
                finished_at: None,
            },
        )
        .await
        .expect("queued to starting transition should run"));
        assert!(transition_agent_job(
            &mut transaction,
            second_job.id,
            &AgentJobTransition {
                expected_status: AgentJobStatus::Queued,
                next_status: AgentJobStatus::Running,
                attempt_count: second_job.attempt_count,
                failure: None,
                started_at: Some(timestamp(8)),
                finished_at: None,
            },
        )
        .await
        .expect("queued to running transition should run"));
        assert!(transition_agent_session(
            &mut transaction,
            first_session.id,
            &AgentSessionTransition {
                expected_status: AgentSessionStatus::Idle,
                next_status: AgentSessionStatus::Starting,
                provider_session_id: Some("provider-session-1".to_owned()),
                last_completed_turn_seq: None,
                updated_at: timestamp(8),
            },
        )
        .await
        .expect("session transition should run"));
        transaction
            .commit()
            .await
            .expect("lifecycle transaction should commit");

        // A session may own a future queued delivery only after its active
        // turn has left the queued slot. This is the durable one-queued-row
        // invariant used by delivery coalescing.
        let queued_job = insert_queued_job(&pool, first_session.id, 3, 6).await;

        let recovery_jobs = list_jobs_requiring_startup_recovery(&pool)
            .await
            .expect("recovery selection should succeed");
        assert_eq!(
            recovery_jobs.iter().map(|job| job.id).collect::<Vec<_>>(),
            vec![first_job.id, second_job.id],
            "only starting and running jobs are selected in FIFO order"
        );
        assert_eq!(
            get_oldest_queued_agent_job(&pool, first_session.id)
                .await
                .expect("queued job lookup should succeed")
                .map(|job| job.id),
            Some(queued_job.id),
            "recovery selection does not alter queued jobs"
        );
        assert_eq!(
            list_queued_agent_jobs(&pool, first_session.id)
                .await
                .expect("queued jobs should list")
                .iter()
                .map(|job| job.id)
                .collect::<Vec<_>>(),
            vec![queued_job.id]
        );
        assert_eq!(
            get_agent_session(&pool, channel.id, first_agent.id)
                .await
                .expect("session should list")
                .status,
            AgentSessionStatus::Starting
        );

        let mut transaction = pool.begin().await.expect("transaction should begin");
        assert!(transition_agent_job(
            &mut transaction,
            queued_job.id,
            &AgentJobTransition {
                expected_status: AgentJobStatus::Queued,
                next_status: AgentJobStatus::Failed,
                attempt_count: queued_job.attempt_count,
                failure: Some(SanitizedFailure::new(AgentFailureCode::ProcessFailed)),
                started_at: Some(timestamp(9)),
                finished_at: Some(timestamp(9)),
            },
        )
        .await
        .expect("failed transition should run"));
        transaction
            .commit()
            .await
            .expect("failure transition should commit");
        let failed_job = get_agent_job(&pool, queued_job.id)
            .await
            .expect("failed job should remain readable");
        assert_eq!(failed_job.status, AgentJobStatus::Failed);
        assert_eq!(
            failed_job.failure,
            Some(SanitizedFailure::new(AgentFailureCode::ProcessFailed)),
            "repository stores only the typed sanitized failure payload"
        );
        assert_eq!(failed_job.finished_at, Some(timestamp(9)));
        assert_eq!(
            get_agent_session_by_id(&pool, first_session.id)
                .await
                .expect("session ID lookup should succeed")
                .id,
            first_session.id
        );
    }

    #[tokio::test]
    async fn claim_waits_for_the_durable_deadline_and_preserves_the_session_execution_lock() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, _agent, session) = create_invited_session(&pool).await;
        let first_message = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "First queued delivery.", 3),
        )
        .await
        .expect("first message should persist");
        let second_message = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "Activity during the active turn.", 4),
        )
        .await
        .expect("second message should persist");
        let first_job = insert_queued_job(&pool, session.id, first_message.seq, 6).await;

        assert_eq!(
            earliest_queued_delivery_deadline(&pool, session.id)
                .await
                .expect("queued deadline should load"),
            Some(timestamp(6))
        );
        assert!(
            claim_oldest_queued_agent_job(&pool, session.id, timestamp(5))
                .await
                .expect("early claim should query safely")
                .is_none(),
            "a restart or early wake must not claim before the persisted deadline"
        );
        assert_eq!(
            get_agent_job(&pool, first_job.id)
                .await
                .expect("unclaimed job should remain readable")
                .status,
            AgentJobStatus::Queued
        );
        assert_eq!(
            get_agent_session_by_id(&pool, session.id)
                .await
                .expect("unclaimed session should remain readable")
                .status,
            AgentSessionStatus::Idle
        );

        let first_claim = claim_oldest_queued_agent_job(&pool, session.id, timestamp(6))
            .await
            .expect("claim at the deadline should succeed")
            .expect("the eligible delivery should be claimed");
        assert_eq!(first_claim.job.id, first_job.id);
        assert_eq!(first_claim.job.status, AgentJobStatus::Starting);
        assert_eq!(first_claim.session.status, AgentSessionStatus::Starting);

        let queued_behind_active_turn =
            insert_queued_job(&pool, session.id, second_message.seq, 7).await;
        assert!(
            claim_oldest_queued_agent_job(&pool, session.id, timestamp(7))
                .await
                .expect("concurrent claim should query safely")
                .is_none(),
            "an eligible follow-up delivery stays queued while this session owns a starting turn"
        );
        assert_eq!(
            get_agent_job(&pool, queued_behind_active_turn.id)
                .await
                .expect("follow-up job should remain readable")
                .status,
            AgentJobStatus::Queued
        );
    }

    #[tokio::test]
    async fn activity_during_a_running_delivery_creates_one_future_queued_job() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, _agent, session) = create_invited_session(&pool).await;
        let first_message = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "First delivery.", 3),
        )
        .await
        .expect("first activity should persist");
        let active_job = insert_queued_job(&pool, session.id, first_message.seq, 4).await;
        let running = mark_claimed_agent_job_running(
            &pool,
            claim_oldest_queued_agent_job(&pool, session.id, timestamp(4))
                .await
                .expect("the active job claim should succeed")
                .expect("the active job should be eligible"),
            timestamp(5),
        )
        .await
        .expect("the active job should transition to running")
        .expect("the running transition should retain the claim");

        let mut transaction = pool.begin().await.expect("transaction should begin");
        let follow_up_message = append_channel_event(
            &mut transaction,
            &local_message_event(channel.id, "Activity during the active turn.", 6),
        )
        .await
        .expect("follow-up activity should append");
        let deliveries = append_activity_and_coalesce_deliveries(
            &mut transaction,
            &follow_up_message,
            DeliveryReason::Messages,
            &timestamp(6),
            None,
            None,
        )
        .await
        .expect("follow-up activity should queue a future delivery");
        transaction
            .commit()
            .await
            .expect("follow-up activity should commit");

        assert_eq!(deliveries.len(), 1);
        assert_ne!(deliveries[0].job.id, active_job.id);
        assert_eq!(deliveries[0].job.status, AgentJobStatus::Queued);
        assert_eq!(
            deliveries[0].job.delivery_reasons,
            DeliveryReasons::single(DeliveryReason::Messages)
        );
        assert_eq!(
            deliveries[0].job.delivery_through_seq,
            follow_up_message.seq
        );
        assert_randomized_delivery_deadline(&deliveries[0].job.eligible_at, &timestamp(6));
        assert_eq!(
            deliveries[0].session.status,
            AgentSessionStatus::Running,
            "new activity must not replace the active execution lock"
        );

        assert_eq!(
            get_agent_job(&pool, active_job.id)
                .await
                .expect("active job should remain durable")
                .status,
            AgentJobStatus::Running
        );
        let durable_session = get_agent_session_by_id(&pool, session.id)
            .await
            .expect("session should remain durable");
        assert_eq!(durable_session.status, AgentSessionStatus::Running);
        assert_eq!(
            list_queued_agent_jobs(&pool, session.id)
                .await
                .expect("the future delivery should be readable"),
            vec![deliveries[0].job.clone()]
        );
        assert_eq!(
            get_channel_delivery_state(&pool, channel.id)
                .await
                .expect("channel counters should remain readable"),
            (0, 0),
            "queued work does not change participant versions or autonomous-message counters"
        );
        assert_eq!(
            list_channel_event_page(
                &pool,
                channel.id,
                &EventPageRequest {
                    cursor: None,
                    direction: EventPageDirection::After,
                    limit: Some(10),
                },
            )
            .await
            .expect("channel events should remain readable")
            .events
            .iter()
            .map(|event| event.seq)
            .collect::<Vec<_>>(),
            vec![first_message.seq, follow_up_message.seq]
        );
        assert_eq!(running.job.id, active_job.id);
    }

    #[tokio::test]
    async fn prepared_delivery_queries_enforce_high_water_and_all_message_bounds() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, agent, session) = create_invited_session(&pool).await;
        let first_message =
            append_channel_event_atomically(&pool, &local_message_event(channel.id, "four", 3))
                .await
                .expect("first message should append");
        let member_activity = append_channel_event_atomically(
            &pool,
            &NewChannelEvent {
                id: ChannelEventId::new(),
                channel_id: channel.id,
                author_type: EventAuthorType::System,
                author_agent_user_id: None,
                payload: ChannelEventPayload::MemberJoined(
                    crate::domain::MemberJoinedEventPayload {
                        agent_user_id: agent.id,
                    },
                ),
                created_at: timestamp(4),
            },
        )
        .await
        .expect("membership activity should append");
        let second_message =
            append_channel_event_atomically(&pool, &local_message_event(channel.id, "second", 5))
                .await
                .expect("second message should append");

        let bounded_activity = list_prepared_delivery_activity_events(
            &pool,
            channel.id,
            0,
            member_activity.seq,
            32,
            64,
            2,
        )
        .await
        .expect("the claimed high-water slice should load");
        assert_eq!(
            bounded_activity
                .iter()
                .map(|event| event.seq)
                .collect::<Vec<_>>(),
            vec![first_message.seq, member_activity.seq],
            "rows after the claimed high-water sequence must not enter provider context"
        );
        assert!(matches!(
            bounded_activity[1].payload,
            ChannelEventPayload::MemberJoined(_)
        ));
        assert_eq!(
            list_prepared_delivery_history_messages(
                &pool,
                channel.id,
                first_message.seq,
                32,
                64,
                1,
            )
            .await
            .expect("a joined-history boundary should load")
            .iter()
            .map(|event| event.seq)
            .collect::<Vec<_>>(),
            vec![first_message.seq]
        );

        assert_eq!(
            list_prepared_delivery_activity_events(
                &pool,
                channel.id,
                0,
                second_message.seq,
                5,
                64,
                3,
            )
            .await
            .expect_err("an overlong current message must be rejected before decoding"),
            AppError::prepared_turn_context_limit()
        );
        assert_eq!(
            list_prepared_delivery_history_messages(
                &pool,
                channel.id,
                second_message.seq,
                32,
                9,
                2,
            )
            .await
            .expect_err("an aggregate history-byte overflow must be rejected"),
            AppError::prepared_turn_context_limit()
        );

        assert_eq!(
            get_agent_session_by_id(&pool, session.id)
                .await
                .expect("read-only context checks preserve the session"),
            session
        );
        assert_eq!(
            get_channel_delivery_state(&pool, channel.id)
                .await
                .expect("read-only context checks preserve counters"),
            (0, 0)
        );
        assert_eq!(
            list_channel_event_page(
                &pool,
                channel.id,
                &EventPageRequest {
                    cursor: None,
                    direction: EventPageDirection::After,
                    limit: Some(10),
                },
            )
            .await
            .expect("context bounds must not alter the transcript")
            .events
            .len(),
            3
        );
    }

    #[tokio::test]
    async fn acceptance_advances_activity_without_fabricating_a_message_cursor_and_rejects_stale_completion(
    ) {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, agent, session) = create_invited_session(&pool).await;
        let member_activity = append_channel_event_atomically(
            &pool,
            &NewChannelEvent {
                id: ChannelEventId::new(),
                channel_id: channel.id,
                author_type: EventAuthorType::System,
                author_agent_user_id: None,
                payload: ChannelEventPayload::MemberJoined(
                    crate::domain::MemberJoinedEventPayload {
                        agent_user_id: agent.id,
                    },
                ),
                created_at: timestamp(3),
            },
        )
        .await
        .expect("membership activity should append");
        let mut transaction = pool.begin().await.expect("transaction should begin");
        let queued_job = insert_queued_agent_job(
            &mut transaction,
            &NewQueuedAgentJob {
                id: AgentJobId::new(),
                agent_session_id: session.id,
                delivery_through_seq: member_activity.seq,
                delivery_reasons: DeliveryReasons::single(DeliveryReason::MembershipChanged),
                bootstrap_history_through_seq: None,
                eligible_at: timestamp(4),
                created_at: timestamp(4),
            },
        )
        .await
        .expect("membership delivery should queue");
        transaction
            .commit()
            .await
            .expect("membership delivery should commit");
        let running = mark_claimed_agent_job_running(
            &pool,
            claim_oldest_queued_agent_job(&pool, session.id, timestamp(4))
                .await
                .expect("membership delivery claim should succeed")
                .expect("membership delivery should be eligible"),
            timestamp(5),
        )
        .await
        .expect("membership delivery should transition to running")
        .expect("the running claim should remain current");

        let accepted = accept_running_agent_turn_input(
            &pool,
            &running,
            0,
            None,
            member_activity.seq,
            timestamp(6),
        )
        .await
        .expect("membership-only activity should be accepted")
        .expect("the activity cursor should advance");
        assert_eq!(accepted.session.last_delivered_message_seq, 0);
        assert_eq!(
            accepted.session.last_processed_activity_seq,
            member_activity.seq
        );

        let completed = complete_running_agent_turn_silently(&pool, &running, None, timestamp(7))
            .await
            .expect("accepted membership-only work may finish silently");
        assert_eq!(completed.job.id, queued_job.id);
        assert_eq!(completed.job.status, AgentJobStatus::Completed);
        assert_eq!(completed.session.status, AgentSessionStatus::Idle);
        assert_eq!(completed.session.last_delivered_message_seq, 0);
        assert_eq!(
            completed.session.last_processed_activity_seq,
            member_activity.seq
        );

        assert_eq!(
            complete_running_agent_turn_silently(&pool, &running, None, timestamp(8))
                .await
                .expect_err("a completed claim must not append a second terminal outcome"),
            AppError::conflict()
        );
        let durable_job = get_agent_job(&pool, queued_job.id)
            .await
            .expect("completed job should remain durable");
        let durable_session = get_agent_session_by_id(&pool, session.id)
            .await
            .expect("completed session should remain durable");
        assert_eq!(durable_job, completed.job);
        assert_eq!(durable_session, completed.session);
        assert_eq!(
            list_channel_event_page(
                &pool,
                channel.id,
                &EventPageRequest {
                    cursor: None,
                    direction: EventPageDirection::After,
                    limit: Some(10),
                },
            )
            .await
            .expect("the terminal audit should remain readable")
            .events
            .iter()
            .map(ChannelEvent::event_type)
            .collect::<Vec<_>>(),
            vec![
                ChannelEventType::MemberJoined,
                ChannelEventType::TurnFinished
            ]
        );
        assert_eq!(
            get_channel_delivery_state(&pool, channel.id)
                .await
                .expect("silent and stale outcomes preserve counters"),
            (0, 0)
        );
    }

    #[tokio::test]
    async fn retry_reuses_its_original_fifo_row_when_no_follow_up_is_queued() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, _agent, session) = create_invited_session(&pool).await;
        let first_message = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "First durable request.", 3),
        )
        .await
        .expect("first message should persist");
        let first_job = insert_queued_job(&pool, session.id, first_message.seq, 4).await;
        let running = mark_claimed_agent_job_running(
            &pool,
            claim_oldest_queued_agent_job(&pool, session.id, timestamp(4))
                .await
                .expect("first job claim should succeed")
                .expect("first job should be eligible"),
            timestamp(5),
        )
        .await
        .expect("first job should transition to running")
        .expect("the running claim should remain current");
        let failed = fail_running_agent_turn(
            &pool,
            &running,
            SanitizedFailure::new(AgentFailureCode::ProcessFailed),
            timestamp(7),
        )
        .await
        .expect("the first job should fail durably");
        assert_eq!(failed.job.status, AgentJobStatus::Failed);
        assert_eq!(failed.session.status, AgentSessionStatus::Failed);

        let (retried_job, retried_session) = retry_agent_job(&pool, first_job.id, timestamp(8))
            .await
            .expect("the failed first job should retry");
        assert_eq!(retried_job.id, first_job.id);
        assert_eq!(retried_job.created_at, first_job.created_at);
        assert_eq!(retried_job.delivery_through_seq, first_message.seq);
        assert_eq!(retried_job.attempt_count, 1);
        assert_eq!(retried_job.failure, None);
        assert_eq!(retried_job.started_at, None);
        assert_eq!(retried_job.finished_at, None);
        assert_eq!(retried_session.status, AgentSessionStatus::Queued);

        assert_eq!(
            list_queued_agent_jobs(&pool, session.id)
                .await
                .expect("retried and later jobs should remain readable")
                .iter()
                .map(|job| job.id)
                .collect::<Vec<_>>(),
            vec![first_job.id],
            "retry restores the original delivery row rather than allocating a newer FIFO key"
        );
        let retried_claim = claim_oldest_queued_agent_job(&pool, session.id, timestamp(8))
            .await
            .expect("retried FIFO claim should succeed")
            .expect("one queued job should be dispatchable");
        assert_eq!(retried_claim.job.id, first_job.id);
        assert_eq!(retried_claim.job.attempt_count, 1);
        assert_eq!(retried_claim.session.status, AgentSessionStatus::Starting);

        let later_message = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "Later durable request.", 9),
        )
        .await
        .expect("later message should persist");
        let later_job = insert_queued_job(&pool, session.id, later_message.seq, 10).await;
        assert_eq!(
            get_agent_job(&pool, later_job.id)
                .await
                .expect("later job should remain queued")
                .status,
            AgentJobStatus::Queued
        );
        assert_eq!(
            list_channel_event_page(
                &pool,
                channel.id,
                &EventPageRequest {
                    cursor: None,
                    direction: EventPageDirection::After,
                    limit: Some(10),
                },
            )
            .await
            .expect("retry does not rewrite transcript history")
            .events
            .iter()
            .map(ChannelEvent::event_type)
            .collect::<Vec<_>>(),
            vec![
                ChannelEventType::Message,
                ChannelEventType::TurnFailed,
                ChannelEventType::Message,
            ]
        );
        assert_eq!(
            get_channel_delivery_state(&pool, channel.id)
                .await
                .expect("retry preserves delivery counters"),
            (0, 0)
        );
    }

    #[tokio::test]
    async fn retry_resumes_a_queued_follow_up_after_the_predecessor_fails() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, _agent, session) = create_invited_session(&pool).await;
        let first_message = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "First durable request.", 3),
        )
        .await
        .expect("first message should persist");
        let first_job = insert_queued_job(&pool, session.id, first_message.seq, 4).await;
        let running = mark_claimed_agent_job_running(
            &pool,
            claim_oldest_queued_agent_job(&pool, session.id, timestamp(4))
                .await
                .expect("first job claim should succeed")
                .expect("first job should be eligible"),
            timestamp(5),
        )
        .await
        .expect("first job should transition to running")
        .expect("the running claim should remain current");
        let follow_up_message = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "Follow-up activity.", 6),
        )
        .await
        .expect("follow-up message should persist");
        let follow_up = insert_queued_job(&pool, session.id, follow_up_message.seq, 6).await;

        let failed = fail_running_agent_turn(
            &pool,
            &running,
            SanitizedFailure::new(AgentFailureCode::ProcessFailed),
            timestamp(7),
        )
        .await
        .expect("the first job should fail durably");
        assert_eq!(failed.session.status, AgentSessionStatus::Failed);

        let (retried_job, retried_session) = retry_agent_job(&pool, first_job.id, timestamp(8))
            .await
            .expect("retry should resume the coalesced follow-up");
        assert_eq!(retried_job.id, follow_up.id);
        assert_eq!(retried_job.delivery_through_seq, follow_up_message.seq);
        assert_eq!(retried_job.attempt_count, first_job.attempt_count + 1);
        assert_eq!(retried_session.status, AgentSessionStatus::Queued);
        assert_eq!(
            get_agent_job(&pool, first_job.id)
                .await
                .expect("failed predecessor should remain auditable")
                .status,
            AgentJobStatus::Failed
        );
        assert_eq!(
            list_queued_agent_jobs(&pool, session.id)
                .await
                .expect("exactly one follow-up should remain queued")
                .iter()
                .map(|job| job.id)
                .collect::<Vec<_>>(),
            vec![follow_up.id]
        );

        let claim = claim_oldest_queued_agent_job(&pool, session.id, timestamp(8))
            .await
            .expect("resumed follow-up should claim")
            .expect("the queued follow-up should be dispatchable");
        assert_eq!(claim.job.id, follow_up.id);
        assert_eq!(claim.job.attempt_count, first_job.attempt_count + 1);
    }

    #[tokio::test]
    async fn startup_recovery_interrupts_only_active_jobs_and_preserves_queued_follow_up_work() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, _first_agent, first_session) = create_invited_session(&pool).await;
        let second_agent = agent_user("Second agent", 2);
        insert_agent_user(&pool, &second_agent)
            .await
            .expect("second agent should insert");
        let second_session =
            invite_agent_to_channel(&pool, &invitation(channel.id, second_agent.id, 3))
                .await
                .expect("second session should join")
                .session;
        let first_message = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "First interrupted request.", 4),
        )
        .await
        .expect("first message should persist");
        let second_message = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "Second interrupted request.", 5),
        )
        .await
        .expect("second message should persist");
        let starting_job = insert_queued_job(&pool, first_session.id, first_message.seq, 6).await;
        let starting_claim = claim_oldest_queued_agent_job(&pool, first_session.id, timestamp(6))
            .await
            .expect("starting job claim should succeed")
            .expect("starting job should be eligible");
        let queued_follow_up =
            insert_queued_job(&pool, first_session.id, second_message.seq, 7).await;
        let running_job = insert_queued_job(&pool, second_session.id, second_message.seq, 7).await;
        let running_claim = mark_claimed_agent_job_running(
            &pool,
            claim_oldest_queued_agent_job(&pool, second_session.id, timestamp(7))
                .await
                .expect("running job claim should succeed")
                .expect("running job should be eligible"),
            timestamp(8),
        )
        .await
        .expect("running job transition should succeed")
        .expect("running job claim should remain current");

        let recovered = recover_interrupted_jobs_on_startup(&pool)
            .await
            .expect("startup recovery should finish in one transaction");
        assert_eq!(
            recovered
                .iter()
                .map(|record| record.job.id)
                .collect::<Vec<_>>(),
            vec![starting_job.id, running_job.id],
            "only starting and running jobs are selected in original FIFO order"
        );
        for record in &recovered {
            assert_eq!(record.job.status, AgentJobStatus::Interrupted);
            assert_eq!(
                record.job.failure,
                Some(SanitizedFailure::new(AgentFailureCode::Interrupted))
            );
            assert!(record.job.finished_at.is_some());
            assert_eq!(record.session.status, AgentSessionStatus::Failed);
            assert!(matches!(
                record.event.payload,
                ChannelEventPayload::TurnInterrupted(ref payload)
                    if payload.agent_job_id == record.job.id
                        && payload.agent_session_id == record.session.id
                        && payload.delivery_through_seq == record.job.delivery_through_seq
            ));
        }
        assert_eq!(starting_claim.job.id, starting_job.id);
        assert_eq!(running_claim.job.id, running_job.id);

        assert_eq!(
            get_agent_job(&pool, queued_follow_up.id)
                .await
                .expect("queued follow-up should remain durable")
                .status,
            AgentJobStatus::Queued
        );
        assert_eq!(
            get_agent_session_by_id(&pool, first_session.id)
                .await
                .expect("first session should remain readable")
                .status,
            AgentSessionStatus::Failed
        );
        assert_eq!(
            get_agent_session_by_id(&pool, second_session.id)
                .await
                .expect("second session should remain readable")
                .status,
            AgentSessionStatus::Failed
        );
        assert!(
            claim_oldest_queued_agent_job(&pool, first_session.id, timestamp(9))
                .await
                .expect("failed-session claim should query safely")
                .is_none(),
            "recovery leaves queued follow-up work explicit-retry only"
        );
        assert_eq!(
            list_channel_event_page(
                &pool,
                channel.id,
                &EventPageRequest {
                    cursor: None,
                    direction: EventPageDirection::After,
                    limit: Some(10),
                },
            )
            .await
            .expect("interruption audits should remain readable")
            .events
            .iter()
            .map(ChannelEvent::event_type)
            .collect::<Vec<_>>(),
            vec![
                ChannelEventType::Message,
                ChannelEventType::Message,
                ChannelEventType::TurnInterrupted,
                ChannelEventType::TurnInterrupted,
            ]
        );
        assert_eq!(
            get_channel_delivery_state(&pool, channel.id)
                .await
                .expect("recovery preserves channel counters"),
            (0, 0)
        );
    }

    #[tokio::test]
    async fn accepted_and_completed_running_turn_commits_cursor_message_lifecycle_and_state_together(
    ) {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, agent, session) = create_invited_session(&pool).await;
        let prompt_message = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "Please implement this.", 3),
        )
        .await
        .expect("prompt message should persist");
        let queued_job = insert_queued_job(&pool, session.id, prompt_message.seq, 4).await;
        let claim = claim_oldest_queued_agent_job(&pool, session.id, timestamp(5))
            .await
            .expect("job claim should succeed")
            .expect("queued job should be claimed");
        let running = mark_claimed_agent_job_running(&pool, claim, timestamp(6))
            .await
            .expect("running transition should succeed")
            .expect("claimed job should become running");

        let accepted = accept_running_agent_turn_input(
            &pool,
            &running,
            0,
            Some(prompt_message.seq),
            running.job.delivery_through_seq,
            timestamp(7),
        )
        .await
        .expect("accepted prompt should move the message cursor")
        .expect("the prepared turn contained one message");
        assert_eq!(
            accepted.session.last_delivered_message_seq,
            prompt_message.seq
        );
        let tool_event = append_running_agent_tool_lifecycle(
            &pool,
            &running,
            AgentToolLifecycle::Started {
                tool_name: "command".to_owned(),
                label: "Running command".to_owned(),
            },
            timestamp(8),
        )
        .await
        .expect("normalized tool lifecycle should persist");
        assert!(matches!(
            tool_event.payload,
            ChannelEventPayload::ToolStarted(_)
        ));

        let completed = complete_running_agent_turn(
            &pool,
            &running,
            "Implemented it.".to_owned(),
            Some("safe-provider-session".to_owned()),
            timestamp(9),
        )
        .await
        .expect("terminal success should commit atomically");
        assert_eq!(completed.job.id, queued_job.id);
        assert_eq!(completed.job.status, AgentJobStatus::Completed);
        assert_eq!(completed.session.status, AgentSessionStatus::Idle);
        assert_eq!(
            completed.session.last_completed_turn_seq,
            Some(prompt_message.seq)
        );
        assert_eq!(
            completed.session.provider_session_id.as_deref(),
            Some("safe-provider-session")
        );

        let page = list_channel_event_page(
            &pool,
            channel.id,
            &EventPageRequest {
                cursor: None,
                direction: EventPageDirection::After,
                limit: Some(10),
            },
        )
        .await
        .expect("committed turn events should list");
        assert_eq!(
            page.events
                .iter()
                .map(ChannelEvent::event_type)
                .collect::<Vec<_>>(),
            vec![
                ChannelEventType::Message,
                ChannelEventType::ToolStarted,
                ChannelEventType::Message,
                ChannelEventType::TurnFinished,
            ],
            "final message precedes its terminal lifecycle record"
        );
        assert!(matches!(
            &page.events[2],
            ChannelEvent {
                author_type: EventAuthorType::AgentUser,
                author_agent_user_id: Some(author_id),
                payload: ChannelEventPayload::Message(MessageEventPayload { text, addressed_agent_user_ids }),
                ..
            } if *author_id == agent.id && text == "Implemented it." && addressed_agent_user_ids.is_empty()
        ));
    }

    #[tokio::test]
    async fn concurrent_visible_completions_stop_at_the_channel_ceiling_and_fan_out_only_the_commit(
    ) {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, _first_agent, first_session) = create_invited_session(&pool).await;
        let second_agent = agent_user("Second agent", 2);
        insert_agent_user(&pool, &second_agent)
            .await
            .expect("second agent insertion should succeed");
        let second_session =
            invite_agent_to_channel(&pool, &invitation(channel.id, second_agent.id, 3))
                .await
                .expect("second invitation should succeed")
                .session;
        let prompt_message = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "Coordinate the final review.", 4),
        )
        .await
        .expect("prompt message should persist");

        let first_job = insert_queued_job(&pool, first_session.id, prompt_message.seq, 5).await;
        let second_job = insert_queued_job(&pool, second_session.id, prompt_message.seq, 5).await;
        let first_running = mark_claimed_agent_job_running(
            &pool,
            claim_oldest_queued_agent_job(&pool, first_session.id, timestamp(6))
                .await
                .expect("first job claim should succeed")
                .expect("first queued job should exist"),
            timestamp(7),
        )
        .await
        .expect("first job should begin running")
        .expect("first claimed job should transition to running");
        let second_running = mark_claimed_agent_job_running(
            &pool,
            claim_oldest_queued_agent_job(&pool, second_session.id, timestamp(6))
                .await
                .expect("second job claim should succeed")
                .expect("second queued job should exist"),
            timestamp(7),
        )
        .await
        .expect("second job should begin running")
        .expect("second claimed job should transition to running");

        for running in [&first_running, &second_running] {
            accept_running_agent_turn_input(
                &pool,
                running,
                0,
                Some(prompt_message.seq),
                running.job.delivery_through_seq,
                timestamp(7),
            )
            .await
            .expect("accepted context should advance the running delivery")
            .expect("the prepared delivery contains the prompt message");
        }

        sqlx::query("UPDATE channels SET consecutive_agent_message_count = 9 WHERE id = ?")
            .bind(channel.id.to_string())
            .execute(&pool)
            .await
            .expect("the test should begin one message below the ceiling");

        let (first_result, second_result) = tokio::join!(
            complete_running_agent_turn(
                &pool,
                &first_running,
                "First final response".to_owned(),
                None,
                timestamp(8),
            ),
            complete_running_agent_turn(
                &pool,
                &second_running,
                "Second final response".to_owned(),
                None,
                timestamp(8),
            ),
        );
        let results = [first_result, second_result];
        let committed = results
            .iter()
            .filter_map(|result| result.as_ref().ok())
            .collect::<Vec<_>>();
        assert_eq!(
            committed.len(),
            1,
            "the conditional update admits exactly one tenth agent message"
        );
        assert_eq!(
            results
                .iter()
                .find_map(|result| result.as_ref().err())
                .expect("one concurrent completion must lose the ceiling race"),
            &AppError::conflict(),
            "the competing completion must lose the conditional ceiling update"
        );

        let committed = committed[0];
        assert!(matches!(
            &committed.message.payload,
            ChannelEventPayload::Message(MessageEventPayload { addressed_agent_user_ids, .. })
                if addressed_agent_user_ids.is_empty()
        ));
        assert_eq!(
            committed.downstream_deliveries.len(),
            1,
            "only the persisted message creates recipient delivery work"
        );
        assert_ne!(
            committed.downstream_deliveries[0].session.id, committed.session.id,
            "the authoring session never receives its own visible output"
        );

        assert_eq!(
            get_channel_delivery_state(&pool, channel.id)
                .await
                .expect("channel delivery state should remain readable"),
            (0, 10),
            "the durable count never exceeds the ten-message ceiling"
        );
        let events = list_channel_event_page(
            &pool,
            channel.id,
            &EventPageRequest {
                cursor: None,
                direction: EventPageDirection::After,
                limit: Some(20),
            },
        )
        .await
        .expect("channel events should remain readable");
        assert_eq!(
            events
                .events
                .iter()
                .filter(|event| event.author_type == EventAuthorType::AgentUser)
                .count(),
            1,
            "the losing completion writes neither visible text nor a second final event"
        );
        assert!(
            get_agent_job(&pool, first_job.id)
                .await
                .expect("first job should remain readable")
                .status
                == AgentJobStatus::Completed
                || get_agent_job(&pool, second_job.id)
                    .await
                    .expect("second job should remain readable")
                    .status
                    == AgentJobStatus::Completed,
            "the admitted output completes its running delivery"
        );
    }

    #[tokio::test]
    async fn silent_terminal_outcomes_leave_the_agent_message_ceiling_unchanged() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, _agent, session) = create_invited_session(&pool).await;
        let prompt_message = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "No visible reply is needed.", 3),
        )
        .await
        .expect("prompt message should persist");
        let queued_job = insert_queued_job(&pool, session.id, prompt_message.seq, 4).await;
        let running = mark_claimed_agent_job_running(
            &pool,
            claim_oldest_queued_agent_job(&pool, session.id, timestamp(5))
                .await
                .expect("job claim should succeed")
                .expect("queued job should exist"),
            timestamp(6),
        )
        .await
        .expect("job should begin running")
        .expect("claimed job should transition to running");
        accept_running_agent_turn_input(
            &pool,
            &running,
            0,
            Some(prompt_message.seq),
            running.job.delivery_through_seq,
            timestamp(7),
        )
        .await
        .expect("accepted prompt should advance the delivery")
        .expect("the prepared delivery contains the prompt message");
        sqlx::query("UPDATE channels SET consecutive_agent_message_count = 4 WHERE id = ?")
            .bind(channel.id.to_string())
            .execute(&pool)
            .await
            .expect("the test should set a nonzero agent message count");

        let completed = complete_running_agent_turn_silently(&pool, &running, None, timestamp(8))
            .await
            .expect("a silent terminal outcome should complete");
        assert_eq!(completed.job.id, queued_job.id);
        assert_eq!(completed.job.status, AgentJobStatus::Completed);
        assert_eq!(completed.session.status, AgentSessionStatus::Idle);
        assert_eq!(
            get_channel_delivery_state(&pool, channel.id)
                .await
                .expect("channel delivery state should remain readable"),
            (0, 4),
            "a system-only terminal outcome does not consume an agent-message slot"
        );
        let events = list_channel_event_page(
            &pool,
            channel.id,
            &EventPageRequest {
                cursor: None,
                direction: EventPageDirection::After,
                limit: Some(10),
            },
        )
        .await
        .expect("channel events should remain readable");
        assert_eq!(
            events
                .events
                .iter()
                .map(ChannelEvent::event_type)
                .collect::<Vec<_>>(),
            vec![ChannelEventType::Message, ChannelEventType::TurnFinished],
            "silent completion produces only its compact system lifecycle event"
        );
    }

    #[tokio::test]
    async fn rebuilding_a_running_session_preserves_the_prior_activity_boundary_and_audits_it() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, _agent, session) = create_invited_session(&pool).await;
        let history = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "Earlier durable context.", 3),
        )
        .await
        .expect("history message should persist");
        let prompt = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "Current request.", 4),
        )
        .await
        .expect("prompt message should persist");

        let mut transaction = pool.begin().await.expect("transaction should begin");
        assert!(transition_agent_session(
            &mut transaction,
            session.id,
            &AgentSessionTransition {
                expected_status: AgentSessionStatus::Idle,
                next_status: AgentSessionStatus::Idle,
                provider_session_id: Some("missing-provider-session".to_owned()),
                last_completed_turn_seq: None,
                updated_at: timestamp(5),
            },
        )
        .await
        .expect("provider session should save"));
        assert!(advance_agent_session_delivery_cursor(
            &mut transaction,
            session.id,
            0,
            history.seq,
            &timestamp(5),
        )
        .await
        .expect("history delivery cursor should advance"));
        transaction
            .commit()
            .await
            .expect("provider state should commit");

        let queued_job = insert_queued_job(&pool, session.id, prompt.seq, 6).await;
        let claim = claim_oldest_queued_agent_job(&pool, session.id, timestamp(7))
            .await
            .expect("job should claim")
            .expect("queued job should be present");
        let running = mark_claimed_agent_job_running(&pool, claim, timestamp(8))
            .await
            .expect("job should enter running")
            .expect("running claim should remain current");
        let accepted = accept_running_agent_turn_input(
            &pool,
            &running,
            history.seq,
            Some(prompt.seq),
            running.job.delivery_through_seq,
            timestamp(9),
        )
        .await
        .expect("resumed input should acknowledge")
        .expect("current prompt is a message");
        assert_eq!(accepted.session.last_delivered_message_seq, prompt.seq);

        let rebuilt = rebuild_running_agent_session(&pool, &running, timestamp(10))
            .await
            .expect("running provider context should rebuild");
        assert_eq!(rebuilt.job.id, queued_job.id);
        assert_eq!(rebuilt.job.status, AgentJobStatus::Running);
        assert_eq!(rebuilt.session.status, AgentSessionStatus::Running);
        assert_eq!(rebuilt.session.provider_session_id, None);
        assert_eq!(
            rebuilt.session.last_delivered_message_seq, 0,
            "a fresh provider cannot inherit an acknowledged resume cursor"
        );
        assert_eq!(
            rebuilt.session.last_processed_activity_seq, history.seq,
            "the rebuilt provider retains the pre-claim activity boundary"
        );
        assert!(matches!(
            rebuilt.event.payload,
            ChannelEventPayload::SessionRebuilt(ref payload)
                if payload.agent_session_id == session.id
                    && payload.agent_job_id == queued_job.id
                    && payload.delivery_through_seq == prompt.seq
        ));

        let durable_session = get_agent_session_by_id(&pool, session.id)
            .await
            .expect("session should remain readable");
        assert_eq!(durable_session.status, AgentSessionStatus::Running);
        assert_eq!(durable_session.provider_session_id, None);
        assert_eq!(durable_session.last_delivered_message_seq, 0);
        assert_eq!(durable_session.last_processed_activity_seq, history.seq);
        assert_eq!(
            list_prepared_turn_context_messages(
                &pool,
                &durable_session,
                32_000,
                256 * 1024,
                1_024,
            )
                .await
                .expect("fresh context should load")
                .iter()
                .map(|message| message.sequence)
                .collect::<Vec<_>>(),
            vec![history.seq, prompt.seq],
            "the new provider starts from all durable final messages"
        );
        let page = list_channel_event_page(
            &pool,
            channel.id,
            &EventPageRequest {
                cursor: None,
                direction: EventPageDirection::After,
                limit: Some(10),
            },
        )
        .await
        .expect("audit event should list");
        assert_eq!(
            page.events
                .iter()
                .map(ChannelEvent::event_type)
                .collect::<Vec<_>>(),
            vec![
                ChannelEventType::Message,
                ChannelEventType::Message,
                ChannelEventType::SessionRebuilt,
            ]
        );
    }

    #[tokio::test]
    async fn unread_counts_include_only_agent_messages_after_the_read_cursor() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, agent, _session) = create_invited_session(&pool).await;
        let local = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "Please investigate this.", 3),
        )
        .await
        .expect("local message should persist");
        let first_reply = append_channel_event_atomically(
            &pool,
            &agent_message_event(channel.id, agent.id, "I found the cause.", 4),
        )
        .await
        .expect("first agent reply should persist");
        append_channel_event_atomically(
            &pool,
            &agent_message_event(channel.id, agent.id, "I have fixed it.", 5),
        )
        .await
        .expect("second agent reply should persist");

        assert_eq!(
            count_unread_agent_messages(&pool, channel.id, 0)
                .await
                .expect("unread count should load"),
            2
        );
        assert_eq!(
            count_unread_agent_messages(&pool, channel.id, local.seq)
                .await
                .expect("unread count should exclude local messages"),
            2
        );
        assert_eq!(
            count_unread_agent_messages(&pool, channel.id, first_reply.seq)
                .await
                .expect("unread count should honor the read cursor"),
            1
        );
    }

    async fn open_repository_test_database() -> (TempDir, SqlitePool) {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let database_path = temporary_directory.path().join("repository-test.sqlite3");
        let pool = crate::database::open_test_database(&database_path)
            .await
            .expect("temporary database should bootstrap");

        (temporary_directory, pool)
    }

    fn agent_user(display_name: &str, timestamp_second: u32) -> AgentUser {
        AgentUser {
            id: AgentUserId::new(),
            display_name: display_name.to_owned(),
            provider: Provider::Codex,
            model: "gpt-5.6-terra".to_owned(),
            role_summary: "Pragmatic implementation partner".to_owned(),
            instructions: "Implement the requested task.".to_owned(),
            created_at: timestamp(timestamp_second),
        }
    }

    fn new_channel(name: &str, directory: &str, timestamp_second: u32) -> NewChannel {
        NewChannel {
            id: ChannelId::new(),
            name: name.to_owned(),
            working_directory: Some(
                CanonicalWorkingDirectory::from_canonicalized_path(Path::new(directory))
                    .expect("test path should be absolute"),
            ),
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

    async fn create_invited_session(pool: &SqlitePool) -> (NewChannel, AgentUser, AgentSession) {
        let channel = new_channel("Channel", "/workspace/channel", 1);
        let agent = agent_user("Agent", 1);
        insert_channel(pool, &channel)
            .await
            .expect("channel insertion should succeed");
        insert_agent_user(pool, &agent)
            .await
            .expect("agent insertion should succeed");
        let session = invite_agent_to_channel(pool, &invitation(channel.id, agent.id, 2))
            .await
            .expect("invitation should succeed")
            .session;

        (channel, agent, session)
    }

    #[tokio::test]
    async fn stopping_channel_agents_interrupts_current_work_without_pausing_later_delivery() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, _agent, session) = create_invited_session(&pool).await;
        let mut transaction = pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .expect("delivery transaction should begin");
        let message = append_channel_event(
            &mut transaction,
            &local_message_event(channel.id, "Please investigate this.", 3),
        )
        .await
        .expect("message should append");
        let deliveries = append_activity_and_coalesce_deliveries(
            &mut transaction,
            &message,
            DeliveryReason::Messages,
            &timestamp(3),
            None,
            None,
        )
        .await
        .expect("message should queue agent delivery");
        assert_eq!(deliveries.len(), 1);
        transaction
            .commit()
            .await
            .expect("delivery transaction should commit");
        let claimed = claim_oldest_queued_agent_job(&pool, session.id, timestamp(6))
            .await
            .expect("job should claim")
            .expect("queued job should exist");
        let running = mark_claimed_agent_job_running(&pool, claimed, timestamp(7))
            .await
            .expect("job should begin running")
            .expect("running claim should remain current");

        let interruption = stop_channel_agents(&pool, channel.id, timestamp(8))
            .await
            .expect("channel agents should stop");

        assert_eq!(interruption.interrupted_turns.len(), 1);
        assert_eq!(interruption.interrupted_turns[0].job.id, running.job.id);
        assert_eq!(
            interruption.interrupted_turns[0].job.status,
            AgentJobStatus::Interrupted
        );
        assert_eq!(
            interruption.interrupted_turns[0].job.failure,
            Some(SanitizedFailure::new(AgentFailureCode::Interrupted))
        );
        assert_eq!(interruption.updated_sessions.len(), 1);
        assert_eq!(
            interruption.updated_sessions[0].status,
            AgentSessionStatus::Idle
        );
        assert_eq!(
            get_agent_job(&pool, running.job.id)
                .await
                .expect("interrupted job should remain readable")
                .status,
            AgentJobStatus::Interrupted
        );
        assert_eq!(
            get_agent_session_by_id(&pool, session.id)
                .await
                .expect("session should remain readable")
                .status,
            AgentSessionStatus::Idle
        );

        let mut transaction = pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .expect("later delivery transaction should begin");
        let follow_up = append_channel_event(
            &mut transaction,
            &local_message_event(channel.id, "Please continue with the next task.", 9),
        )
        .await
        .expect("follow-up activity should append to the transcript");
        let deliveries = append_activity_and_coalesce_deliveries(
            &mut transaction,
            &follow_up,
            DeliveryReason::Messages,
            &timestamp(9),
            None,
            None,
        )
        .await
        .expect("a one-shot stop must not suppress later delivery");
        transaction
            .commit()
            .await
            .expect("later delivery transaction should commit");
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].job.agent_session_id, session.id);
        assert_eq!(deliveries[0].job.delivery_through_seq, follow_up.seq);
        assert_eq!(deliveries[0].job.bootstrap_history_through_seq, None);
        assert_eq!(
            list_queued_agent_jobs(&pool, session.id)
                .await
                .expect("queued work should remain readable")
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn stopping_agent_work_does_not_drop_a_later_join_bootstrap_boundary() {
        let (_temporary_directory, pool) = open_repository_test_database().await;
        let (channel, _existing_agent, _existing_session) = create_invited_session(&pool).await;
        let historical_message = append_channel_event_atomically(
            &pool,
            &local_message_event(channel.id, "Review this before joining.", 3),
        )
        .await
        .expect("historical message should append");

        stop_channel_agents(&pool, channel.id, timestamp(4))
            .await
            .expect("an empty one-shot stop should still validate the channel");

        let joining_agent = agent_user("Joining agent", 5);
        insert_agent_user(&pool, &joining_agent)
            .await
            .expect("joining agent should insert");
        let joining_session =
            invite_agent_to_channel(&pool, &invitation(channel.id, joining_agent.id, 6))
                .await
                .expect("joining membership should persist")
                .session;
        let joined = append_member_joined_activity(
            &pool,
            channel.id,
            joining_agent.id,
            joining_session.id,
            timestamp(7),
        )
        .await
        .expect("joining activity should create bootstrap work after a stop");

        let joining_delivery = joined
            .jobs
            .iter()
            .find(|job| job.agent_session_id == joining_session.id)
            .expect("joining session should receive its bootstrap delivery");
        assert_eq!(
            joining_delivery.delivery_reasons,
            DeliveryReasons::single(DeliveryReason::Joined)
        );
        assert_eq!(
            joining_delivery.bootstrap_history_through_seq,
            Some(historical_message.seq),
            "pre-invitation messages remain historical rather than becoming new activity"
        );
        assert_eq!(joining_delivery.delivery_through_seq, joined.event.seq);
    }

    fn local_message_event(
        channel_id: ChannelId,
        text: &str,
        timestamp_second: u32,
    ) -> NewChannelEvent {
        NewChannelEvent {
            id: ChannelEventId::new(),
            channel_id,
            author_type: EventAuthorType::LocalUser,
            author_agent_user_id: None,
            payload: ChannelEventPayload::Message(MessageEventPayload {
                text: text.to_owned(),
                addressed_agent_user_ids: Vec::new(),
            }),
            created_at: timestamp(timestamp_second),
        }
    }

    fn agent_message_event(
        channel_id: ChannelId,
        agent_user_id: AgentUserId,
        text: &str,
        timestamp_second: u32,
    ) -> NewChannelEvent {
        NewChannelEvent {
            id: ChannelEventId::new(),
            channel_id,
            author_type: EventAuthorType::AgentUser,
            author_agent_user_id: Some(agent_user_id),
            payload: ChannelEventPayload::Message(MessageEventPayload {
                text: text.to_owned(),
                addressed_agent_user_ids: Vec::new(),
            }),
            created_at: timestamp(timestamp_second),
        }
    }

    async fn insert_queued_job(
        pool: &SqlitePool,
        agent_session_id: AgentSessionId,
        delivery_through_seq: u64,
        timestamp_second: u32,
    ) -> AgentJob {
        let mut transaction = pool.begin().await.expect("transaction should begin");
        let job = insert_queued_agent_job(
            &mut transaction,
            &NewQueuedAgentJob {
                id: AgentJobId::new(),
                agent_session_id,
                delivery_through_seq,
                delivery_reasons: DeliveryReasons::single(DeliveryReason::Messages),
                bootstrap_history_through_seq: None,
                eligible_at: timestamp(timestamp_second),
                created_at: timestamp(timestamp_second),
            },
        )
        .await
        .expect("queued job insertion should succeed");
        transaction
            .commit()
            .await
            .expect("queued job transaction should commit");
        job
    }

    async fn collect_all_page_sequences(
        pool: &SqlitePool,
        channel_id: ChannelId,
        direction: EventPageDirection,
        limit: u32,
    ) -> Vec<u64> {
        let mut cursor = None;
        let mut sequences = Vec::new();
        loop {
            let page = list_channel_event_page(
                pool,
                channel_id,
                &EventPageRequest {
                    cursor,
                    direction,
                    limit: Some(limit),
                },
            )
            .await
            .expect("keyset page should list");
            sequences.extend(page.events.into_iter().map(|event| event.seq));
            if !page.has_more {
                return sequences;
            }
            cursor = page.next_cursor;
            assert!(
                cursor.is_some(),
                "a continuation must carry its last sequence"
            );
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

    fn assert_randomized_delivery_deadline(deadline: &Timestamp, activity_at: &Timestamp) {
        let delay_seconds = deadline
            .as_datetime()
            .signed_duration_since(*activity_at.as_datetime())
            .num_seconds();
        assert!(
            (AGENT_DELIVERY_BATCH_MIN_SECONDS..=AGENT_DELIVERY_BATCH_MAX_SECONDS)
                .contains(&delay_seconds),
            "delivery delay should be between {AGENT_DELIVERY_BATCH_MIN_SECONDS} and {AGENT_DELIVERY_BATCH_MAX_SECONDS} seconds, got {delay_seconds}"
        );
    }

    fn assert_idle_session(session: &AgentSession, invitation: &NewAgentInvitation) {
        assert_eq!(session.channel_id, invitation.channel_id);
        assert_eq!(session.agent_user_id, invitation.agent_user_id);
        assert_eq!(session.id, invitation.agent_session_id);
        assert_eq!(session.status, AgentSessionStatus::Idle);
        assert_eq!(session.last_delivered_message_seq, 0);
        assert_eq!(session.last_processed_activity_seq, 0);
        assert_eq!(session.last_completed_turn_seq, None);
        assert_eq!(session.provider_session_id, None);
        assert_eq!(session.created_at, invitation.joined_at);
        assert_eq!(session.updated_at, invitation.joined_at);
    }
}
