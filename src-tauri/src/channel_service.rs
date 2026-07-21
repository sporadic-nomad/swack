//! Channel workflows that validate user input before durable repository writes.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use sqlx::SqlitePool;

use crate::{
    app_state::AppState,
    domain::{
        AgentSessionId, AppError, AppResult, Channel, ChannelEventId, ChannelEventPayload,
        ChannelId, CreateChannelRequest, CreateChannelResponse, CreateDirectMessageRequest,
        CreateDirectMessageResponse, DeleteChannelRequest, DeleteChannelResponse, DeliveryReason,
        EventAuthorType, GetAgentSessionRequest, GetAgentSessionResponse,
        GetChannelUnreadCountRequest, GetChannelUnreadCountResponse, InviteAgentToChannelRequest,
        InviteAgentToChannelResponse, ListChannelEventsRequest, ListChannelEventsResponse,
        ListChannelsRequest, ListChannelsResponse, MessageEventPayload, PostChannelMessageRequest,
        PostChannelMessageResponse, RetryAgentJobRequest, RetryAgentJobResponse,
        SetDirectMessageWorkingDirectoryRequest, SetDirectMessageWorkingDirectoryResponse,
        StopChannelAgentsRequest, StopChannelAgentsResponse, Timestamp,
    },
    events::{
        AgentJobUpdatedEvent, AgentSessionUpdatedEvent, ChannelEventCreatedEvent,
        FrontendEventEmitter,
    },
    repositories::{
        self, CanonicalWorkingDirectory, DirectMessageDeliveryCreation, NewAgentInvitation,
        NewChannel, NewChannelEvent, NewDirectMessage,
    },
    runtime::WorkerNotifier,
};

/// An intentionally silent event target for service callers that do not own a
/// frontend event sink, such as focused repository-backed tests.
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

/// An intentionally silent worker target for mutations that cannot enqueue
/// work, and for service tests that do not assert runtime interaction.
struct NoopWorkerNotifier;

impl WorkerNotifier for NoopWorkerNotifier {
    fn notify_session_has_queued_job(&self, _agent_session_id: AgentSessionId) {}
}

static NOOP_FRONTEND_EVENT_EMITTER: NoopFrontendEventEmitter = NoopFrontendEventEmitter;
static NOOP_WORKER_NOTIFIER: NoopWorkerNotifier = NoopWorkerNotifier;

/// Bounds display metadata before it is persisted and quoted in a provider prompt.
pub(crate) const MAX_CHANNEL_NAME_LENGTH: usize = 160;
/// Bounds an incoming path before filesystem canonicalization work begins.
pub(crate) const MAX_WORKING_DIRECTORY_INPUT_LENGTH: usize = 32_000;
/// Prefixes an app-created durable working directory with its channel UUID.
const GENERATED_CHANNEL_DIRECTORY_PREFIX: &str = "swack-channel-";

/// Durable changes accumulated inside one service-owned transaction.
///
/// Values enter this collector only after the repository has returned the
/// canonical DTO it wrote. `publish` is deliberately called only after the
/// transaction's successful commit, so frontend notifications are never a
/// source of durable history and worker wakeups never precede a queued row.
#[derive(Default)]
struct PostCommitChanges {
    channel_events: Vec<crate::domain::ChannelEvent>,
    job_updates: Vec<AgentJobUpdatedEvent>,
    session_updates: Vec<AgentSessionUpdatedEvent>,
    queued_session_ids: Vec<AgentSessionId>,
}

impl PostCommitChanges {
    fn record_channel_event(&mut self, event: crate::domain::ChannelEvent) {
        self.channel_events.push(event);
    }

    fn record_job_update(&mut self, channel_id: ChannelId, job: crate::domain::AgentJob) {
        self.job_updates
            .push(AgentJobUpdatedEvent { channel_id, job });
    }

    fn record_session_update(&mut self, session: crate::domain::AgentSession) {
        self.session_updates
            .push(AgentSessionUpdatedEvent { session });
    }

    fn record_queued_session(&mut self, agent_session_id: AgentSessionId) {
        if !self.queued_session_ids.contains(&agent_session_id) {
            self.queued_session_ids.push(agent_session_id);
        }
    }

    /// Delivers every accumulated notification after its write has committed.
    ///
    /// Receipts are telemetry only. The event implementation is responsible
    /// for logging a dropped delivery without including user-controlled
    /// payloads, and neither a dropped event nor a worker wake may alter the
    /// successful response that came from SQLite.
    fn publish(
        self,
        frontend_event_emitter: &dyn FrontendEventEmitter,
        worker_notifier: &dyn WorkerNotifier,
    ) {
        for event in self.channel_events {
            let _ = frontend_event_emitter
                .emit_channel_event_created(ChannelEventCreatedEvent { event });
        }
        for payload in self.job_updates {
            let _ = frontend_event_emitter.emit_agent_job_updated(payload);
        }
        for payload in self.session_updates {
            let _ = frontend_event_emitter.emit_agent_session_updated(payload);
        }
        for agent_session_id in self.queued_session_ids {
            worker_notifier.notify_session_has_queued_job(agent_session_id);
        }
    }
}

/// Application service for durable channels and their invited agent sessions.
///
/// This service owns all input validation and server-assigned values. The
/// repository owns the SQLite writes, including the invitation transaction.
pub struct ChannelService<'a> {
    pool: &'a SqlitePool,
    generated_channel_working_directory_root: Option<&'a Path>,
    frontend_event_emitter: &'a dyn FrontendEventEmitter,
    worker_notifier: &'a dyn WorkerNotifier,
}

impl<'a> ChannelService<'a> {
    /// Creates the service from the managed durable database pool.
    pub const fn new(pool: &'a SqlitePool) -> Self {
        Self::with_dependencies(
            pool,
            None,
            &NOOP_FRONTEND_EVENT_EMITTER,
            &NOOP_WORKER_NOTIFIER,
        )
    }

    /// Creates the service with the app-owned root for generated channel directories.
    pub const fn with_generated_channel_working_directory_root(
        pool: &'a SqlitePool,
        generated_channel_working_directory_root: &'a Path,
    ) -> Self {
        Self::with_dependencies(
            pool,
            Some(generated_channel_working_directory_root),
            &NOOP_FRONTEND_EVENT_EMITTER,
            &NOOP_WORKER_NOTIFIER,
        )
    }

    /// Creates the service with generated-directory ownership and post-commit targets.
    pub const fn with_generated_channel_working_directory_root_and_post_commit_dependencies(
        pool: &'a SqlitePool,
        generated_channel_working_directory_root: &'a Path,
        frontend_event_emitter: &'a dyn FrontendEventEmitter,
        worker_notifier: &'a dyn WorkerNotifier,
    ) -> Self {
        Self::with_dependencies(
            pool,
            Some(generated_channel_working_directory_root),
            frontend_event_emitter,
            worker_notifier,
        )
    }

    /// Creates the service with the post-commit targets owned by a command or
    /// runtime workflow. The targets are not called until the database write
    /// succeeds, which makes the transaction boundary explicit and testable.
    pub const fn with_post_commit_dependencies(
        pool: &'a SqlitePool,
        frontend_event_emitter: &'a dyn FrontendEventEmitter,
        worker_notifier: &'a dyn WorkerNotifier,
    ) -> Self {
        Self::with_dependencies(pool, None, frontend_event_emitter, worker_notifier)
    }

    const fn with_dependencies(
        pool: &'a SqlitePool,
        generated_channel_working_directory_root: Option<&'a Path>,
        frontend_event_emitter: &'a dyn FrontendEventEmitter,
        worker_notifier: &'a dyn WorkerNotifier,
    ) -> Self {
        Self {
            pool,
            generated_channel_working_directory_root,
            frontend_event_emitter,
            worker_notifier,
        }
    }

    /// Creates the service with a frontend event target for a mutation that
    /// cannot enqueue runtime work, such as an agent invitation.
    pub const fn with_frontend_event_emitter(
        pool: &'a SqlitePool,
        frontend_event_emitter: &'a dyn FrontendEventEmitter,
    ) -> Self {
        Self::with_post_commit_dependencies(pool, frontend_event_emitter, &NOOP_WORKER_NOTIFIER)
    }

    /// Publishes the committed records produced by startup interruption recovery.
    ///
    /// Database initialization has no Tauri listener while its recovery
    /// transaction executes. Its caller invokes this only after receiving the
    /// successfully committed records and after application state is managed.
    /// Recovery interrupts work rather than queueing it, so this deliberately
    /// sends no worker wake even when a notifier is provided.
    pub fn publish_startup_recovery_after_commit(
        frontend_event_emitter: &dyn FrontendEventEmitter,
        worker_notifier: &dyn WorkerNotifier,
        recovery_records: Vec<repositories::StartupRecoveryRecord>,
    ) {
        let mut changes = PostCommitChanges::default();
        for recovery in recovery_records {
            changes.record_channel_event(recovery.event.clone());
            changes.record_job_update(recovery.event.channel_id, recovery.job);
            changes.record_session_update(recovery.session);
        }
        changes.publish(frontend_event_emitter, worker_notifier);
    }

    /// Validates and persists a channel with a selected or generated directory.
    ///
    /// An omitted directory produces a unique app-owned folder. Every workspace
    /// channel therefore retains a durable working context. Selected initial
    /// agents receive their memberships and idle sessions in the same
    /// transaction; the first local-user message starts their delivery work.
    pub async fn create_channel(
        &self,
        app_state: &AppState,
        request: CreateChannelRequest,
    ) -> AppResult<CreateChannelResponse> {
        app_state.gate_mutating_operation().await?;

        let input = NewChannelInput::from_request(request)?;
        let agent_user_ids = input.agent_user_ids.clone();
        let new_channel = input.into_new_channel(self.generated_channel_working_directory_root)?;
        let joined_at = Timestamp::now()?;
        let invitations = agent_user_ids
            .into_iter()
            .map(|agent_user_id| NewAgentInvitation {
                channel_id: new_channel.channel.id,
                agent_user_id,
                agent_session_id: AgentSessionId::new(),
                joined_at: joined_at.clone(),
            })
            .collect::<Vec<_>>();
        let created = match repositories::create_channel_with_joined_deliveries(
            self.pool,
            &new_channel.channel,
            &invitations,
            joined_at,
        )
        .await
        {
            Ok(created) => created,
            Err(error) => {
                new_channel.remove_generated_directory();
                return Err(error);
            }
        };

        let repositories::CreatedChannelWithJoinedInvitations {
            channel,
            invitations,
            initial_jobs,
            initial_sessions,
        } = created;
        let mut changes = PostCommitChanges::default();
        for invitation in &invitations {
            changes.record_channel_event(invitation.activity.event.clone());
            for job in &invitation.activity.jobs {
                changes.record_job_update(channel.id, job.clone());
                changes.record_queued_session(job.agent_session_id);
            }
            for session in &invitation.activity.sessions {
                changes.record_session_update(session.clone());
            }
        }
        changes.publish(self.frontend_event_emitter, self.worker_notifier);

        Ok(CreateChannelResponse {
            channel,
            initial_jobs,
            initial_sessions,
        })
    }

    /// Permanently deletes one workspace channel and its durable contents.
    ///
    /// This is intentionally available while Codex is unavailable: it only
    /// removes local durable data and never launches or wakes a runtime worker.
    /// The repository rejects direct messages. Command callers cancel any
    /// active runtime work before invoking this durable deletion.
    pub async fn delete_channel(
        &self,
        request: DeleteChannelRequest,
    ) -> AppResult<DeleteChannelResponse> {
        repositories::delete_workspace_channel(self.pool, request.channel_id).await?;

        Ok(DeleteChannelResponse {
            channel_id: request.channel_id,
        })
    }

    /// Creates or reopens the one private channel that belongs to an agent user.
    ///
    /// The first creation atomically records its membership activity and idle
    /// session. Its first local-user message queues the bootstrap; it does not
    /// start Codex synchronously.
    pub async fn create_direct_message(
        &self,
        app_state: &AppState,
        request: CreateDirectMessageRequest,
    ) -> AppResult<CreateDirectMessageResponse> {
        app_state.gate_mutating_operation().await?;

        let input = NewDirectMessageInput::from_request(request)?;
        let agent_user = repositories::get_agent_user(self.pool, input.agent_user_id).await?;
        let timestamp = Timestamp::now()?;
        let result = repositories::create_direct_message_with_joined_delivery(
            self.pool,
            &NewDirectMessage {
                channel: NewChannel {
                    id: ChannelId::new(),
                    // Agent profiles are immutable, so this label remains a
                    // stable, trusted representation of the DM recipient.
                    name: agent_user.display_name,
                    working_directory: input.working_directory,
                    created_at: timestamp.clone(),
                    updated_at: timestamp.clone(),
                },
                agent_user_id: input.agent_user_id,
                agent_session_id: AgentSessionId::new(),
                joined_at: timestamp.clone(),
            },
            timestamp,
        )
        .await?;

        let mut changes = PostCommitChanges::default();
        if let DirectMessageDeliveryCreation::Created {
            channel,
            invitation,
        } = &result
        {
            changes.record_channel_event(invitation.activity.event.clone());
            for job in &invitation.activity.jobs {
                changes.record_job_update(channel.id, job.clone());
                changes.record_queued_session(job.agent_session_id);
            }
            for session in &invitation.activity.sessions {
                changes.record_session_update(session.clone());
            }
        }
        changes.publish(self.frontend_event_emitter, self.worker_notifier);

        let direct_message = repositories::list_direct_messages(self.pool)
            .await?
            .into_iter()
            .find(|summary| summary.agent_user.id == input.agent_user_id)
            .ok_or_else(AppError::internal)?;

        Ok(CreateDirectMessageResponse { direct_message })
    }

    /// Replaces a direct message's optional working context without starting Codex.
    ///
    /// This configuration change is available while Codex is offline. It affects
    /// only later prepared turns; a running provider process keeps its existing
    /// operating-system working directory.
    pub async fn set_direct_message_working_directory(
        &self,
        request: SetDirectMessageWorkingDirectoryRequest,
    ) -> AppResult<SetDirectMessageWorkingDirectoryResponse> {
        let working_directory = request
            .working_directory
            .map(|working_directory| {
                if working_directory.len() > MAX_WORKING_DIRECTORY_INPUT_LENGTH {
                    return Err(invalid_working_directory());
                }

                canonicalize_working_directory(PathBuf::from(working_directory))
            })
            .transpose()?;
        let channel = repositories::update_direct_message_working_directory(
            self.pool,
            request.channel_id,
            working_directory,
            Timestamp::now()?,
        )
        .await?;

        Ok(SetDirectMessageWorkingDirectoryResponse { channel })
    }

    /// Lists every persisted channel with its complete invited-agent summary.
    ///
    /// Read-only listing deliberately remains usable when Codex is unavailable.
    pub async fn list_channels(
        &self,
        _request: ListChannelsRequest,
    ) -> AppResult<ListChannelsResponse> {
        let (channels, direct_messages) =
            repositories::list_channel_navigation_summaries(self.pool).await?;

        Ok(ListChannelsResponse {
            channels,
            direct_messages,
        })
    }

    /// Reads a canonical transcript page and the trusted identities needed to render it.
    ///
    /// This operation deliberately has no Codex-availability gate: SQLite is
    /// the source of truth for durable transcript history, including when the
    /// local Codex executable is unavailable. The repository validates the
    /// channel, which distinguishes an empty page for an existing channel from
    /// an unknown channel.
    pub async fn list_channel_events(
        &self,
        request: ListChannelEventsRequest,
    ) -> AppResult<ListChannelEventsResponse> {
        let page =
            repositories::list_channel_event_page(self.pool, request.channel_id, &request.page)
                .await?;
        let members =
            repositories::list_channel_member_summaries(self.pool, request.channel_id).await?;
        let historical_agent_users =
            repositories::list_channel_historical_agent_users(self.pool, request.channel_id)
                .await?;

        Ok(ListChannelEventsResponse {
            page,
            members,
            historical_agent_users,
        })
    }

    /// Counts agent replies received after the frontend's device-local read cursor.
    ///
    /// The cursor is intentionally not persisted in the shared channel model:
    /// this application has one local user, and each desktop records when that
    /// user last viewed a channel independently.
    pub async fn get_channel_unread_count(
        &self,
        request: GetChannelUnreadCountRequest,
    ) -> AppResult<GetChannelUnreadCountResponse> {
        let unread_count = repositories::count_unread_agent_messages(
            self.pool,
            request.channel_id,
            request.after_seq,
        )
        .await?;

        Ok(GetChannelUnreadCountResponse { unread_count })
    }

    /// Reads one invited agent's durable session without starting or requiring Codex.
    ///
    /// The public request always identifies the session by its channel and
    /// invited agent-user pair so a UI cannot resolve an agent identity across
    /// channels accidentally.
    pub async fn get_agent_session(
        &self,
        request: GetAgentSessionRequest,
    ) -> AppResult<GetAgentSessionResponse> {
        Ok(GetAgentSessionResponse {
            session: repositories::get_agent_session(
                self.pool,
                request.channel_id,
                request.agent_user_id,
            )
            .await?,
        })
    }

    /// Atomically invites an agent user and records its membership activity.
    ///
    /// The repository verifies both durable IDs through foreign keys and turns
    /// an existing invitation into the stable conflict error. This only writes
    /// SQLite records. Before the channel's first local-user message it does
    /// not queue, wake, or start agent work.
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
        let created_invitation = repositories::invite_agent_to_channel_with_joined_delivery(
            self.pool,
            &invitation,
            Timestamp::now()?,
        )
        .await?;
        let mut changes = PostCommitChanges::default();
        changes.record_channel_event(created_invitation.activity.event.clone());
        for job in &created_invitation.activity.jobs {
            changes.record_job_update(created_invitation.member.channel_id, job.clone());
            changes.record_queued_session(job.agent_session_id);
        }
        for session in &created_invitation.activity.sessions {
            changes.record_session_update(session.clone());
        }
        // The joined invitation transaction has committed before it returns.
        changes.publish(self.frontend_event_emitter, self.worker_notifier);

        Ok(InviteAgentToChannelResponse {
            member: created_invitation.member,
            session: created_invitation.session,
        })
    }

    /// Persists one local-user message and coalesces it to every active agent.
    ///
    /// Availability is checked before any input or durable-state validation.
    /// Once available, the channel and every target invitation are validated in
    /// the same SQLite transaction before the message event and all jobs are
    /// created. This service does not infer targets, dispatch an agent reply,
    /// or otherwise start Codex work.
    pub async fn post_channel_message(
        &self,
        app_state: &AppState,
        request: PostChannelMessageRequest,
    ) -> AppResult<PostChannelMessageResponse> {
        app_state.gate_mutating_operation().await?;

        let input = PostChannelMessageInput::from_request(request)?;
        let created_at = Timestamp::now()?;
        // Acquire SQLite's single writer slot before validation reads begin.
        // A deferred transaction could validate against a WAL snapshot that a
        // concurrent successful post supersedes before this request appends
        // its event, which SQLite correctly rejects as BUSY_SNAPSHOT. An
        // immediate transaction serializes whole posts instead: the next
        // writer validates only after the prior event and its jobs commit.
        let mut transaction = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(AppError::from)?;

        repositories::validate_direct_message_addresses(
            &mut transaction,
            input.channel_id,
            &input.payload.addressed_agent_user_ids,
        )
        .await?;
        repositories::validate_channel_addresses(
            &mut transaction,
            input.channel_id,
            &input.payload.addressed_agent_user_ids,
        )
        .await?;
        let event = repositories::append_channel_event(
            &mut transaction,
            &NewChannelEvent {
                id: ChannelEventId::new(),
                channel_id: input.channel_id,
                author_type: EventAuthorType::LocalUser,
                author_agent_user_id: None,
                payload: ChannelEventPayload::Message(input.payload),
                created_at: created_at.clone(),
            },
        )
        .await?;
        // A local post resets the autonomous-message ceiling atomically with
        // its all-participant delivery snapshot.
        sqlx::query(
            "UPDATE channels SET consecutive_agent_message_count = 0, updated_at = ? WHERE id = ?",
        )
        .bind(created_at.as_datetime())
        .bind(input.channel_id.to_string())
        .execute(&mut *transaction)
        .await
        .map_err(AppError::from)?;
        let deliveries = repositories::append_activity_and_coalesce_deliveries(
            &mut transaction,
            &event,
            DeliveryReason::Messages,
            &created_at,
            None,
            None,
        )
        .await?;

        let mut changes = PostCommitChanges::default();
        changes.record_channel_event(event.clone());
        for delivery in &deliveries {
            changes.record_job_update(event.channel_id, delivery.job.clone());
            changes.record_session_update(delivery.session.clone());
            changes.record_queued_session(delivery.job.agent_session_id);
        }

        transaction.commit().await.map_err(AppError::from)?;
        changes.publish(self.frontend_event_emitter, self.worker_notifier);

        Ok(PostChannelMessageResponse {
            event,
            jobs: deliveries
                .into_iter()
                .map(|delivery| delivery.job)
                .collect(),
        })
    }

    /// Interrupts the automatic agent work active at the instant of this call.
    ///
    /// Codex availability is intentionally irrelevant here: this changes only
    /// durable channel/job state, and the command layer reaps matching runtime
    /// processes after this transaction commits.
    pub async fn stop_channel_agents(
        &self,
        request: StopChannelAgentsRequest,
    ) -> AppResult<StopChannelAgentsResponse> {
        let stopped =
            repositories::stop_channel_agents(self.pool, request.channel_id, Timestamp::now()?)
                .await?;
        let mut changes = PostCommitChanges::default();
        for interruption in stopped.interrupted_turns {
            changes.record_channel_event(interruption.event);
            changes.record_job_update(request.channel_id, interruption.job);
        }
        for session in stopped.updated_sessions {
            changes.record_session_update(session);
        }
        changes.publish(self.frontend_event_emitter, self.worker_notifier);

        Ok(StopChannelAgentsResponse {})
    }

    /// Deliberately retries one previously failed or interrupted delivery.
    ///
    /// Availability is checked before reading or changing SQLite, so an
    /// unavailable Codex installation leaves the durable failed/interrupted
    /// row untouched. When a later queued delivery already coalesces the failed
    /// job's range, retry resumes that successor instead of conflicting with
    /// the single queued-job slot.
    pub async fn retry_agent_job(
        &self,
        app_state: &AppState,
        request: RetryAgentJobRequest,
    ) -> AppResult<RetryAgentJobResponse> {
        app_state.gate_mutating_operation().await?;

        let (job, session) =
            repositories::retry_agent_job(self.pool, request.job_id, Timestamp::now()?).await?;

        let mut changes = PostCommitChanges::default();
        changes.record_job_update(session.channel_id, job.clone());
        changes.record_session_update(session.clone());
        changes.record_queued_session(job.agent_session_id);
        // `retry_agent_job` commits before it returns its durable DTOs.
        changes.publish(self.frontend_event_emitter, self.worker_notifier);

        Ok(RetryAgentJobResponse { job, session })
    }

    /// Exercises the pre-Task-013 deferred transaction hazard in a regression test.
    ///
    /// The barrier is reached only after the transaction has completed its
    /// validation reads. Two separate connections can therefore be held at
    /// the exact read-to-write upgrade point that `BEGIN IMMEDIATE` avoids.
    #[cfg(test)]
    async fn post_channel_message_with_deferred_validation_barrier_for_test(
        &self,
        app_state: &AppState,
        request: PostChannelMessageRequest,
        validation_barrier: &tokio::sync::Barrier,
    ) -> AppResult<PostChannelMessageResponse> {
        app_state.gate_mutating_operation().await?;

        let input = PostChannelMessageInput::from_request(request)?;
        let created_at = Timestamp::now()?;
        let mut transaction = self.pool.begin().await.map_err(AppError::from)?;
        repositories::validate_channel_addresses(
            &mut transaction,
            input.channel_id,
            &input.payload.addressed_agent_user_ids,
        )
        .await?;

        validation_barrier.wait().await;

        let event = repositories::append_channel_event(
            &mut transaction,
            &NewChannelEvent {
                id: ChannelEventId::new(),
                channel_id: input.channel_id,
                author_type: EventAuthorType::LocalUser,
                author_agent_user_id: None,
                payload: ChannelEventPayload::Message(input.payload),
                created_at: created_at.clone(),
            },
        )
        .await?;
        let deliveries = repositories::append_activity_and_coalesce_deliveries(
            &mut transaction,
            &event,
            DeliveryReason::Messages,
            &created_at,
            None,
            None,
        )
        .await?;
        transaction.commit().await.map_err(AppError::from)?;

        Ok(PostChannelMessageResponse {
            event,
            jobs: deliveries
                .into_iter()
                .map(|delivery| delivery.job)
                .collect(),
        })
    }
}

/// Client-owned message values after service validation and normalization.
struct PostChannelMessageInput {
    channel_id: ChannelId,
    payload: MessageEventPayload,
}

impl PostChannelMessageInput {
    fn from_request(request: PostChannelMessageRequest) -> AppResult<Self> {
        let payload = MessageEventPayload {
            text: request.text.trim().to_owned(),
            addressed_agent_user_ids: request.addressed_agent_user_ids,
        };

        // V1 rejects duplicate explicit targets instead of silently changing a
        // frontend request. The closed payload validator also bounds targets
        // and text before this service starts a transaction.
        ChannelEventPayload::Message(payload.clone()).validate()?;

        Ok(Self {
            channel_id: request.channel_id,
            payload,
        })
    }
}

/// Validated channel input before server-owned values are assigned.
struct NewChannelInput {
    name: String,
    working_directory: Option<CanonicalWorkingDirectory>,
    agent_user_ids: Vec<crate::domain::AgentUserId>,
}

/// A repository-ready channel and an optional generated directory to clean up on failure.
struct NewChannelCreation {
    channel: NewChannel,
    generated_directory: Option<PathBuf>,
}

impl NewChannelCreation {
    /// Removes only the empty child directory generated for a failed insert.
    fn remove_generated_directory(&self) {
        if let Some(directory) = &self.generated_directory {
            let _ = fs::remove_dir(directory);
        }
    }
}

/// Validated values for the initial working context of an agent direct message.
struct NewDirectMessageInput {
    agent_user_id: crate::domain::AgentUserId,
    working_directory: Option<CanonicalWorkingDirectory>,
}

impl NewDirectMessageInput {
    fn from_request(request: CreateDirectMessageRequest) -> AppResult<Self> {
        let working_directory = request
            .working_directory
            .map(|working_directory| {
                if working_directory.len() > MAX_WORKING_DIRECTORY_INPUT_LENGTH {
                    return Err(invalid_working_directory());
                }

                canonicalize_working_directory(PathBuf::from(working_directory))
            })
            .transpose()?;

        Ok(Self {
            agent_user_id: request.agent_user_id,
            working_directory,
        })
    }
}

impl NewChannelInput {
    fn from_request(request: CreateChannelRequest) -> AppResult<Self> {
        let name = normalize_channel_name(request.name)?;
        let working_directory = request
            .working_directory
            .map(|working_directory| {
                if working_directory.len() > MAX_WORKING_DIRECTORY_INPUT_LENGTH {
                    return Err(invalid_working_directory());
                }

                canonicalize_working_directory(PathBuf::from(working_directory))
            })
            .transpose()?;
        let mut selected_agent_user_ids = HashSet::new();
        if request
            .agent_user_ids
            .iter()
            .any(|agent_user_id| !selected_agent_user_ids.insert(*agent_user_id))
        {
            return Err(AppError::validation_with_message(
                "The channel agent selection is invalid.",
            ));
        }

        Ok(Self {
            name,
            working_directory,
            agent_user_ids: request.agent_user_ids,
        })
    }

    fn into_new_channel(
        self,
        generated_channel_working_directory_root: Option<&Path>,
    ) -> AppResult<NewChannelCreation> {
        let id = ChannelId::new();
        let created_at = Timestamp::now()?;
        let (working_directory, generated_directory) = match self.working_directory {
            Some(working_directory) => (working_directory, None),
            None => {
                let root =
                    generated_channel_working_directory_root.ok_or_else(AppError::internal)?;
                let generated_directory = create_generated_working_directory(root, id)?;
                (
                    generated_directory.working_directory,
                    Some(generated_directory.directory),
                )
            }
        };

        Ok(NewChannelCreation {
            channel: NewChannel {
                id,
                name: self.name,
                working_directory: Some(working_directory),
                created_at: created_at.clone(),
                updated_at: created_at,
            },
            generated_directory,
        })
    }
}

/// Trims only surrounding Unicode whitespace from the required channel name.
fn normalize_channel_name(value: String) -> AppResult<String> {
    let value = value.trim();
    validate_normalized_channel_name(value)?;

    Ok(value.to_owned())
}

/// Revalidates durable channel data before it is quoted in a provider prompt.
///
/// Workspace channels store a trimmed name and a canonical, existing directory.
/// Only a direct message may intentionally omit that context. Any stored
/// directory must meet the full filesystem-backed contract before prompt
/// assembly can interpolate it. The adapter retains its immediately-before-
/// spawn check because the directory can still change after this read.
pub(crate) fn validate_durable_channel(
    channel: &Channel,
    is_direct_message: bool,
) -> AppResult<()> {
    validate_normalized_channel_name(&channel.name)?;
    let Some(working_directory) = channel.working_directory.as_deref() else {
        return if is_direct_message {
            Ok(())
        } else {
            Err(invalid_working_directory())
        };
    };

    if working_directory.len() > MAX_WORKING_DIRECTORY_INPUT_LENGTH {
        return Err(invalid_working_directory());
    }

    let durable_path = Path::new(working_directory);
    CanonicalWorkingDirectory::from_canonicalized_path(durable_path)?;
    validate_existing_directory(durable_path)?;

    let canonical_path = fs::canonicalize(durable_path).map_err(|_| invalid_working_directory())?;
    validate_existing_directory(&canonical_path)?;
    if canonical_path != durable_path {
        return Err(invalid_working_directory());
    }

    Ok(())
}

fn validate_normalized_channel_name(value: &str) -> AppResult<()> {
    if value.is_empty() || value.len() > MAX_CHANNEL_NAME_LENGTH || value != value.trim() {
        return Err(AppError::validation_with_message(
            "The channel name is invalid.",
        ));
    }

    Ok(())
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

/// One generated channel directory and the durable value that must be persisted.
struct GeneratedWorkingDirectory {
    working_directory: CanonicalWorkingDirectory,
    directory: PathBuf,
}

/// Creates the durable fallback context for a workspace channel without a path.
///
/// The UUID is server-assigned before this runs, so this directory cannot collide
/// with another channel's generated context. Its canonical path is persisted just
/// like a user-selected directory, keeping later turns independent of launch cwd.
fn create_generated_working_directory(
    root: &Path,
    channel_id: ChannelId,
) -> AppResult<GeneratedWorkingDirectory> {
    if !root.is_absolute() {
        return Err(AppError::internal());
    }
    fs::create_dir_all(root).map_err(|_| AppError::internal())?;
    let root = fs::canonicalize(root).map_err(|_| AppError::internal())?;
    if !root.is_dir() {
        return Err(AppError::internal());
    }

    let directory = root.join(format!("{GENERATED_CHANNEL_DIRECTORY_PREFIX}{channel_id}"));
    fs::create_dir(&directory).map_err(|_| invalid_working_directory())?;

    match canonicalize_working_directory(directory.clone()) {
        Ok(working_directory) => Ok(GeneratedWorkingDirectory {
            working_directory,
            directory,
        }),
        Err(error) => {
            let _ = fs::remove_dir(directory);
            Err(error)
        }
    }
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
    use std::{
        fs,
        path::PathBuf,
        sync::{Arc, Mutex},
    };

    use sqlx::{query_scalar, Sqlite, SqlitePool, Transaction};
    use tempfile::TempDir;
    use tokio::sync::Barrier;

    use super::*;
    use crate::domain::{
        AgentFailureCode, AgentJob, AgentJobId, AgentJobStatus, AgentSessionStatus, AgentUser,
        AgentUserId, AppErrorCode, ChannelEventPayload, ChannelEventType, CodexAvailability,
        CodexUnavailableReason, CreateDirectMessageRequest, DeleteChannelRequest, EventAuthorType,
        EventPageDirection, EventPageRequest, GetAgentSessionRequest, ListChannelEventsRequest,
        MessageEventPayload, Provider, RetryAgentJobRequest, SanitizedFailure,
        SetDirectMessageWorkingDirectoryRequest, StopChannelAgentsRequest, ToolStartedEventPayload,
        TurnStartedEventPayload,
    };

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum RecordedFrontendEvent {
        ChannelEvent(ChannelEventCreatedEvent),
        Job(AgentJobUpdatedEvent),
        Session(AgentSessionUpdatedEvent),
    }

    #[derive(Default)]
    struct RecordingFrontendEventEmitter {
        events: Mutex<Vec<RecordedFrontendEvent>>,
    }

    impl RecordingFrontendEventEmitter {
        fn recorded_events(&self) -> Vec<RecordedFrontendEvent> {
            self.events
                .lock()
                .expect("test event recorder lock should not be poisoned")
                .clone()
        }
    }

    impl FrontendEventEmitter for RecordingFrontendEventEmitter {
        fn emit_channel_event_created(
            &self,
            payload: ChannelEventCreatedEvent,
        ) -> crate::events::FrontendEventEmission {
            self.events
                .lock()
                .expect("test event recorder lock should not be poisoned")
                .push(RecordedFrontendEvent::ChannelEvent(payload));
            crate::events::FrontendEventEmission::Emitted
        }

        fn emit_agent_job_updated(
            &self,
            payload: AgentJobUpdatedEvent,
        ) -> crate::events::FrontendEventEmission {
            self.events
                .lock()
                .expect("test event recorder lock should not be poisoned")
                .push(RecordedFrontendEvent::Job(payload));
            crate::events::FrontendEventEmission::Emitted
        }

        fn emit_agent_session_updated(
            &self,
            payload: AgentSessionUpdatedEvent,
        ) -> crate::events::FrontendEventEmission {
            self.events
                .lock()
                .expect("test event recorder lock should not be poisoned")
                .push(RecordedFrontendEvent::Session(payload));
            crate::events::FrontendEventEmission::Emitted
        }
    }

    #[derive(Default)]
    struct RecordingWorkerNotifier {
        woken_session_ids: Mutex<Vec<AgentSessionId>>,
    }

    impl RecordingWorkerNotifier {
        fn woken_session_ids(&self) -> Vec<AgentSessionId> {
            self.woken_session_ids
                .lock()
                .expect("test worker recorder lock should not be poisoned")
                .clone()
        }
    }

    impl WorkerNotifier for RecordingWorkerNotifier {
        fn notify_session_has_queued_job(&self, agent_session_id: AgentSessionId) {
            self.woken_session_ids
                .lock()
                .expect("test worker recorder lock should not be poisoned")
                .push(agent_session_id);
        }
    }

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
                working_directory: Some("relative/workspace".to_owned()),
                agent_user_ids: Vec::new(),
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
    async fn oversized_channel_metadata_is_rejected_before_a_durable_write() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let service = ChannelService::new(&pool);

        for (request, expected_error) in [
            (
                create_channel_request(&"n".repeat(MAX_CHANNEL_NAME_LENGTH + 1), &workspace),
                "The channel name is invalid.",
            ),
            (
                CreateChannelRequest {
                    name: "Project".to_owned(),
                    working_directory: Some(format!(
                        "/{}",
                        "x".repeat(MAX_WORKING_DIRECTORY_INPUT_LENGTH)
                    )),
                    agent_user_ids: Vec::new(),
                },
                "The working directory is invalid.",
            ),
        ] {
            assert_eq!(
                service
                    .create_channel(&available_app_state(), request)
                    .await
                    .expect_err("oversized channel metadata must be rejected"),
                AppError::validation_with_message(expected_error)
            );
        }

        assert!(service
            .list_channels(ListChannelsRequest {})
            .await
            .expect("rejected channel metadata must not create a channel")
            .channels
            .is_empty());
    }

    #[tokio::test]
    async fn invalid_channel_name_is_rejected_before_working_directory_validation() {
        let (_temporary_directory, pool) = open_test_database().await;
        let error = ChannelService::new(&pool)
            .create_channel(
                &available_app_state(),
                CreateChannelRequest {
                    name: "n".repeat(MAX_CHANNEL_NAME_LENGTH + 1),
                    working_directory: Some(format!(
                        "/{}",
                        "x".repeat(MAX_WORKING_DIRECTORY_INPUT_LENGTH)
                    )),
                    agent_user_ids: Vec::new(),
                },
            )
            .await
            .expect_err("an invalid name must stop validation before directory work");

        assert_eq!(
            error,
            AppError::validation_with_message("The channel name is invalid.")
        );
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
        assert_eq!(channel.working_directory, Some(expected_directory));
        assert_eq!(channel.created_at, channel.updated_at);
        assert!(std::path::Path::new(
            channel
                .working_directory
                .as_deref()
                .expect("workspace channels retain a directory")
        )
        .is_absolute());
    }

    #[tokio::test]
    async fn channel_creation_leaves_selected_agents_idle_until_a_local_message() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let first_agent = insert_test_agent_user(&pool).await;
        let second_agent = insert_named_test_agent_user(&pool, "Implementation agent").await;
        let frontend_events = RecordingFrontendEventEmitter::default();
        let worker_notifier = RecordingWorkerNotifier::default();
        let service = ChannelService::with_post_commit_dependencies(
            &pool,
            &frontend_events,
            &worker_notifier,
        );

        let creation = service
            .create_channel(
                &available_app_state(),
                CreateChannelRequest {
                    name: "Project".to_owned(),
                    working_directory: Some(workspace.to_string_lossy().into_owned()),
                    agent_user_ids: vec![first_agent.id, second_agent.id],
                },
            )
            .await
            .expect("channel creation should add its selected agents");
        let channel = creation.channel;

        assert!(creation.initial_jobs.is_empty());
        assert_eq!(creation.initial_sessions.len(), 2);

        let channel_summary = service
            .list_channels(ListChannelsRequest {})
            .await
            .expect("new channel should be listed")
            .channels
            .into_iter()
            .find(|summary| summary.channel.id == channel.id)
            .expect("created channel should be in workspace navigation");
        assert_eq!(
            channel.updated_at, channel_summary.channel.updated_at,
            "the create response must use the post-membership channel timestamp"
        );
        assert_eq!(channel_summary.members.len(), 2);
        assert!(channel_summary
            .members
            .iter()
            .any(|member| member.agent_user.id == first_agent.id));
        assert!(channel_summary
            .members
            .iter()
            .any(|member| member.agent_user.id == second_agent.id));
        for agent_user_id in [first_agent.id, second_agent.id] {
            assert_eq!(
                service
                    .get_agent_session(GetAgentSessionRequest {
                        channel_id: channel.id,
                        agent_user_id,
                    })
                    .await
                    .expect("selected agent should receive a session")
                    .session
                    .status,
                AgentSessionStatus::Idle
            );
        }
        assert_eq!(
            frontend_events
                .recorded_events()
                .iter()
                .filter(|event| matches!(event, RecordedFrontendEvent::ChannelEvent(_)))
                .count(),
            2,
            "one committed member-joined event is published per selected agent"
        );
        assert!(worker_notifier.woken_session_ids().is_empty());

        assert_eq!(
            service
                .create_channel(
                    &available_app_state(),
                    CreateChannelRequest {
                        name: "Failed project".to_owned(),
                        working_directory: Some(workspace.to_string_lossy().into_owned()),
                        agent_user_ids: vec![first_agent.id, AgentUserId::new()],
                    },
                )
                .await
                .expect_err("a missing selected profile must roll back channel creation"),
            AppError::not_found()
        );
        assert_eq!(
            service
                .list_channels(ListChannelsRequest {})
                .await
                .expect("failed creation must leave existing navigation intact")
                .channels
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn a_local_message_uses_normal_delivery_after_current_agent_work_is_interrupted() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let agent = insert_test_agent_user(&pool).await;
        let service = ChannelService::new(&pool);
        let channel = service
            .create_channel(
                &available_app_state(),
                CreateChannelRequest {
                    name: "Project".to_owned(),
                    working_directory: Some(workspace.to_string_lossy().into_owned()),
                    agent_user_ids: vec![agent.id],
                },
            )
            .await
            .expect("channel should create")
            .channel;

        service
            .stop_channel_agents(StopChannelAgentsRequest {
                channel_id: channel.id,
            })
            .await
            .expect("stopping agents should not require Codex availability");

        let delivered = service
            .post_channel_message(
                &available_app_state(),
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "Please continue from here.".to_owned(),
                    addressed_agent_user_ids: vec![agent.id],
                },
            )
            .await
            .expect("a new local message should create normal delivery");
        assert_eq!(delivered.jobs.len(), 1);
        assert_eq!(
            service
                .get_agent_session(GetAgentSessionRequest {
                    channel_id: channel.id,
                    agent_user_id: agent.id,
                })
                .await
                .expect("agent session should remain available")
                .session
                .status,
            AgentSessionStatus::Queued
        );
    }

    #[tokio::test]
    async fn generated_channel_directory_uses_durable_app_owned_storage() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let database_path = temporary_directory.path().join("channels.sqlite3");
        let generated_root = temporary_directory.path().join("channel-contexts");
        let pool = crate::database::open_test_database(&database_path)
            .await
            .expect("temporary database should bootstrap");
        let channel =
            ChannelService::with_generated_channel_working_directory_root(&pool, &generated_root)
                .create_channel(
                    &available_app_state(),
                    CreateChannelRequest {
                        name: "General".to_owned(),
                        working_directory: None,
                        agent_user_ids: Vec::new(),
                    },
                )
                .await
                .expect("a channel without a selected directory should create")
                .channel;
        let working_directory = PathBuf::from(
            channel
                .working_directory
                .as_deref()
                .expect("workspace channels always retain a directory"),
        );

        assert!(working_directory.is_dir());
        assert!(working_directory.starts_with(
            fs::canonicalize(&generated_root)
                .expect("the app-owned generated-directory root should canonicalize")
        ));
        assert!(
            working_directory
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(GENERATED_CHANNEL_DIRECTORY_PREFIX)),
            "the fallback directory must be allocated specifically for the channel"
        );

        pool.close().await;
        let reopened_pool = crate::database::open_test_database(&database_path)
            .await
            .expect("the database should reopen with its generated context intact");
        let listed_channel = ChannelService::new(&reopened_pool)
            .list_channels(ListChannelsRequest {})
            .await
            .expect("the persisted channel should remain listable")
            .channels
            .into_iter()
            .next()
            .expect("the generated channel should remain persisted")
            .channel;
        assert_eq!(listed_channel, channel);
        assert!(working_directory.is_dir());
    }

    #[tokio::test]
    async fn failed_channel_insert_removes_its_generated_directory() {
        let (temporary_directory, pool) = open_test_database().await;
        let generated_root = temporary_directory.path().join("channel-contexts");
        pool.close().await;

        let error =
            ChannelService::with_generated_channel_working_directory_root(&pool, &generated_root)
                .create_channel(
                    &available_app_state(),
                    CreateChannelRequest {
                        name: "General".to_owned(),
                        working_directory: None,
                        agent_user_ids: Vec::new(),
                    },
                )
                .await
                .expect_err("a closed database must reject the channel insert");

        assert_eq!(error.code, AppErrorCode::Internal);
        assert!(
            fs::read_dir(&generated_root)
                .expect("the app-owned generated-directory root should exist")
                .next()
                .is_none(),
            "a rejected insert must not leave a generated channel directory behind"
        );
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

        assert_eq!(channel.working_directory, Some(expected_directory));
    }

    #[tokio::test]
    async fn deletes_an_inactive_workspace_channel_with_its_durable_contents() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let service = ChannelService::new(&pool);
        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("workspace channel should create")
            .channel;
        let agent = insert_test_agent_user(&pool).await;
        service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: agent.id,
                },
            )
            .await
            .expect("workspace agent invitation should create its session");
        append_test_event(
            &pool,
            channel.id,
            EventAuthorType::LocalUser,
            None,
            ChannelEventPayload::Message(MessageEventPayload {
                text: "Completed work can be removed.".to_owned(),
                addressed_agent_user_ids: Vec::new(),
            }),
        )
        .await;
        let completed_job = service
            .post_channel_message(
                &available_app_state(),
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "The completed turn can be removed.".to_owned(),
                    addressed_agent_user_ids: vec![agent.id],
                },
            )
            .await
            .expect("message should create a job")
            .jobs
            .into_iter()
            .next()
            .expect("one invited target should create one job");
        let completed_at = Timestamp::now().expect("current timestamp should persist");
        let mut completion_transaction = pool.begin().await.expect("transaction should begin");
        transition_job_for_test(
            &mut completion_transaction,
            &completed_job,
            AgentJobStatus::Completed,
            None,
            Some(completed_at.clone()),
            Some(completed_at),
        )
        .await;
        completion_transaction
            .commit()
            .await
            .expect("completed job should persist");

        assert_eq!(
            service
                .delete_channel(DeleteChannelRequest {
                    channel_id: channel.id,
                })
                .await
                .expect("inactive workspace channel should delete")
                .channel_id,
            channel.id
        );
        assert!(service
            .list_channels(ListChannelsRequest {})
            .await
            .expect("channel navigation should stay readable")
            .channels
            .is_empty());
        for (table, channel_column) in [
            ("channels", "id"),
            ("channel_agent_members", "channel_id"),
            ("agent_sessions", "channel_id"),
            ("channel_events", "channel_id"),
        ] {
            let count: i64 = query_scalar(&format!(
                "SELECT COUNT(*) FROM {table} WHERE {channel_column} = ?"
            ))
            .bind(channel.id.to_string())
            .fetch_one(&pool)
            .await
            .expect("durable deletion check should query");
            assert_eq!(count, 0, "{table} should not retain deleted channel data");
        }
        let job_count: i64 = query_scalar(
            "SELECT COUNT(*) FROM agent_jobs \
             INNER JOIN agent_sessions ON agent_sessions.id = agent_jobs.agent_session_id \
             WHERE agent_sessions.channel_id = ?",
        )
        .bind(channel.id.to_string())
        .fetch_one(&pool)
        .await
        .expect("deleted channel jobs should be queryable");
        assert_eq!(
            job_count, 0,
            "completed jobs should be deleted with their channel"
        );
    }

    #[tokio::test]
    async fn channel_deletion_rejects_direct_messages_and_removes_active_turns() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let service = ChannelService::new(&pool);
        let agent = insert_test_agent_user(&pool).await;

        let direct_message = service
            .create_direct_message(
                &available_app_state(),
                CreateDirectMessageRequest {
                    agent_user_id: agent.id,
                    working_directory: Some(workspace.to_string_lossy().into_owned()),
                },
            )
            .await
            .expect("direct message should create")
            .direct_message;
        assert_eq!(
            service
                .delete_channel(DeleteChannelRequest {
                    channel_id: direct_message.channel.channel.id,
                })
                .await
                .expect_err("direct messages are not workspace channels"),
            AppError::not_found()
        );

        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("workspace channel should create")
            .channel;
        service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: agent.id,
                },
            )
            .await
            .expect("agent should join workspace channel");
        service
            .post_channel_message(
                &available_app_state(),
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "Please review this change.".to_owned(),
                    addressed_agent_user_ids: vec![agent.id],
                },
            )
            .await
            .expect("message should create a queued turn");

        assert_eq!(
            service
                .delete_channel(DeleteChannelRequest {
                    channel_id: channel.id,
                })
                .await
                .expect("queued work must be deleted with its channel")
                .channel_id,
            channel.id
        );
        assert_eq!(
            service
                .list_channels(ListChannelsRequest {})
                .await
                .expect("deletion should remove the workspace channel")
                .channels
                .len(),
            0
        );
        let job_count: i64 = query_scalar(
            "SELECT COUNT(*) FROM agent_jobs \
             INNER JOIN agent_sessions ON agent_sessions.id = agent_jobs.agent_session_id \
             WHERE agent_sessions.channel_id = ?",
        )
        .bind(channel.id.to_string())
        .fetch_one(&pool)
        .await
        .expect("deleted active jobs should be queryable");
        assert_eq!(
            job_count, 0,
            "queued jobs should be removed with their channel"
        );
    }

    #[tokio::test]
    async fn direct_messages_are_unique_private_channels_that_always_target_their_agent() {
        let (temporary_directory, pool) = open_test_database().await;
        let first_workspace = create_workspace(&temporary_directory, "first-workspace");
        let second_workspace = create_workspace(&temporary_directory, "second-workspace");
        let service = ChannelService::new(&pool);
        let agent = insert_named_test_agent_user(&pool, "Review agent").await;

        assert_eq!(
            service
                .create_direct_message(
                    &unavailable_app_state(),
                    CreateDirectMessageRequest {
                        agent_user_id: agent.id,
                        working_directory: Some(first_workspace.to_string_lossy().into_owned()),
                    },
                )
                .await
                .expect_err("unavailable Codex must reject direct-message creation"),
            AppError::unavailable()
        );
        assert!(service
            .list_channels(ListChannelsRequest {})
            .await
            .expect("direct-message reads stay available offline")
            .direct_messages
            .is_empty());

        let first = service
            .create_direct_message(
                &available_app_state(),
                CreateDirectMessageRequest {
                    agent_user_id: agent.id,
                    working_directory: Some(first_workspace.to_string_lossy().into_owned()),
                },
            )
            .await
            .expect("first direct message should create")
            .direct_message;
        assert_eq!(first.agent_user, (&agent).into());
        assert_eq!(first.channel.channel.name, agent.display_name);
        assert_eq!(first.channel.members.len(), 1);
        assert_eq!(first.channel.members[0].agent_user.id, agent.id);

        let second = service
            .create_direct_message(
                &available_app_state(),
                CreateDirectMessageRequest {
                    agent_user_id: agent.id,
                    working_directory: Some(second_workspace.to_string_lossy().into_owned()),
                },
            )
            .await
            .expect("reopening a direct message should be idempotent")
            .direct_message;
        assert_eq!(second.channel.channel.id, first.channel.channel.id);
        assert_eq!(
            second.channel.channel.working_directory,
            Some(
                fs::canonicalize(&first_workspace)
                    .expect("first workspace should remain readable")
                    .to_string_lossy()
                    .into_owned()
            ),
            "the first selected Codex working context remains durable"
        );

        let listed = service
            .list_channels(ListChannelsRequest {})
            .await
            .expect("direct messages should remain readable");
        assert!(
            listed.channels.is_empty(),
            "a direct message is not a workspace channel"
        );
        assert_eq!(listed.direct_messages, vec![first.clone()]);

        assert_eq!(
            service
                .post_channel_message(
                    &available_app_state(),
                    PostChannelMessageRequest {
                        channel_id: first.channel.channel.id,
                        text: "This must dispatch.".to_owned(),
                        addressed_agent_user_ids: Vec::new(),
                    },
                )
                .await
                .expect_err("a direct message cannot become a human-only message"),
            AppError::validation_with_message("A direct message must address its agent.")
        );

        let posted = service
            .post_channel_message(
                &available_app_state(),
                PostChannelMessageRequest {
                    channel_id: first.channel.channel.id,
                    text: "Please review this change.".to_owned(),
                    addressed_agent_user_ids: vec![agent.id],
                },
            )
            .await
            .expect("a direct message should queue the sole recipient");
        assert_eq!(posted.jobs.len(), 1);
        assert_eq!(
            posted.event.payload,
            ChannelEventPayload::Message(MessageEventPayload {
                text: "Please review this change.".to_owned(),
                addressed_agent_user_ids: vec![agent.id],
            })
        );

        let second_agent = insert_named_test_agent_user(&pool, "Build agent").await;
        assert_eq!(
            service
                .invite_agent_to_channel(
                    &available_app_state(),
                    InviteAgentToChannelRequest {
                        channel_id: first.channel.channel.id,
                        agent_user_id: second_agent.id,
                    },
                )
                .await
                .expect_err("a direct message cannot gain another recipient"),
            AppError::conflict()
        );
    }

    #[tokio::test]
    async fn direct_messages_can_start_without_a_project_context() {
        let (temporary_directory, pool) = open_test_database().await;
        let service = ChannelService::new(&pool);
        let agent = insert_named_test_agent_user(&pool, "General assistant").await;

        let direct_message = service
            .create_direct_message(
                &available_app_state(),
                CreateDirectMessageRequest {
                    agent_user_id: agent.id,
                    working_directory: None,
                },
            )
            .await
            .expect("a direct message should not require a project directory")
            .direct_message;

        assert_eq!(direct_message.channel.channel.working_directory, None);
        assert_eq!(direct_message.agent_user.id, agent.id);
        drop(temporary_directory);
    }

    #[tokio::test]
    async fn direct_message_working_context_can_be_selected_or_cleared_without_an_availability_gate(
    ) {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let service = ChannelService::new(&pool);
        let agent = insert_named_test_agent_user(&pool, "General assistant").await;
        let direct_message = service
            .create_direct_message(
                &available_app_state(),
                CreateDirectMessageRequest {
                    agent_user_id: agent.id,
                    working_directory: None,
                },
            )
            .await
            .expect("a general direct message should create")
            .direct_message;

        let selected = service
            .set_direct_message_working_directory(SetDirectMessageWorkingDirectoryRequest {
                channel_id: direct_message.channel.channel.id,
                working_directory: Some(workspace.to_string_lossy().into_owned()),
            })
            .await
            .expect("changing a direct-message context should not require Codex")
            .channel;
        assert_eq!(
            selected.working_directory,
            Some(
                fs::canonicalize(&workspace)
                    .expect("workspace should remain readable")
                    .to_string_lossy()
                    .into_owned()
            )
        );

        let cleared = service
            .set_direct_message_working_directory(SetDirectMessageWorkingDirectoryRequest {
                channel_id: direct_message.channel.channel.id,
                working_directory: None,
            })
            .await
            .expect("a direct-message context can return to a general chat")
            .channel;
        assert_eq!(cleared.working_directory, None);

        let workspace_channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("workspace channel should create");
        assert_eq!(
            service
                .set_direct_message_working_directory(SetDirectMessageWorkingDirectoryRequest {
                    channel_id: workspace_channel.channel.id,
                    working_directory: Some(workspace.to_string_lossy().into_owned()),
                })
                .await
                .expect_err("workspace channels must not use the direct-message context action"),
            AppError::not_found()
        );
    }

    #[tokio::test]
    async fn unavailable_codex_rejects_writes_but_allows_channel_transcript_and_session_reads() {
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

        let invited = service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: agent_user.id,
                },
            )
            .await
            .expect("an available invitation should create a readable session");
        let event = append_test_event(
            &pool,
            channel.id,
            EventAuthorType::LocalUser,
            None,
            ChannelEventPayload::Message(MessageEventPayload {
                text: "Durable context".to_owned(),
                addressed_agent_user_ids: Vec::new(),
            }),
        )
        .await;

        // Neither read takes AppState, so an unavailable Codex snapshot cannot
        // block access to persisted transcript or session data.
        let transcript = service
            .list_channel_events(ListChannelEventsRequest {
                channel_id: channel.id,
                page: EventPageRequest::default(),
            })
            .await
            .expect("unavailable Codex must not block transcript reads");
        assert_eq!(
            transcript
                .page
                .events
                .iter()
                .filter(|event| matches!(event.payload, ChannelEventPayload::Message(_)))
                .cloned()
                .collect::<Vec<_>>(),
            vec![event]
        );
        assert_eq!(transcript.members.len(), 1);
        assert_eq!(
            service
                .get_agent_session(GetAgentSessionRequest {
                    channel_id: channel.id,
                    agent_user_id: agent_user.id,
                })
                .await
                .expect("unavailable Codex must not block session reads")
                .session,
            invited.session
        );
    }

    #[tokio::test]
    async fn transcript_reads_page_typed_lifecycle_events_and_member_identities() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let empty_workspace = create_workspace(&temporary_directory, "empty-workspace");
        let service = ChannelService::new(&pool);
        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should create")
            .channel;
        let empty_channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Empty", &empty_workspace),
            )
            .await
            .expect("empty channel should create")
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
            .expect("agent should be invited");

        let local_message = append_test_event(
            &pool,
            channel.id,
            EventAuthorType::LocalUser,
            None,
            ChannelEventPayload::Message(MessageEventPayload {
                text: "Please investigate this.".to_owned(),
                addressed_agent_user_ids: Vec::new(),
            }),
        )
        .await;
        let turn_started = append_test_event(
            &pool,
            channel.id,
            EventAuthorType::System,
            None,
            ChannelEventPayload::TurnStarted(TurnStartedEventPayload {
                agent_session_id: invited.session.id,
                agent_job_id: AgentJobId::new(),
                delivery_through_seq: local_message.seq,
            }),
        )
        .await;
        let agent_message = append_test_event(
            &pool,
            channel.id,
            EventAuthorType::AgentUser,
            Some(agent_user.id),
            ChannelEventPayload::Message(MessageEventPayload {
                text: "I found the issue.".to_owned(),
                addressed_agent_user_ids: Vec::new(),
            }),
        )
        .await;
        let _tool_started = append_test_event(
            &pool,
            channel.id,
            EventAuthorType::System,
            None,
            ChannelEventPayload::ToolStarted(ToolStartedEventPayload {
                agent_session_id: invited.session.id,
                agent_job_id: AgentJobId::new(),
                tool_name: "read_file".to_owned(),
                label: "Inspecting source".to_owned(),
            }),
        )
        .await;

        let first_page = service
            .list_channel_events(ListChannelEventsRequest {
                channel_id: channel.id,
                page: EventPageRequest {
                    cursor: None,
                    direction: EventPageDirection::After,
                    limit: Some(2),
                },
            })
            .await
            .expect("first transcript page should read");
        assert_eq!(first_page.page.events.len(), 2);
        assert!(matches!(
            first_page.page.events[0].payload,
            ChannelEventPayload::MemberJoined(_)
        ));
        assert_eq!(first_page.page.events[1], local_message);
        assert_eq!(first_page.page.next_cursor, Some(2));
        assert!(first_page.page.has_more);
        assert_eq!(first_page.members.len(), 1);
        assert_eq!(first_page.members[0].member, invited.member);
        assert_eq!(first_page.members[0].agent_user, (&agent_user).into());
        assert_eq!(first_page.members[0].agent_session_id, invited.session.id);

        let continuation_page = service
            .list_channel_events(ListChannelEventsRequest {
                channel_id: channel.id,
                page: EventPageRequest {
                    cursor: first_page.page.next_cursor,
                    direction: EventPageDirection::After,
                    limit: Some(2),
                },
            })
            .await
            .expect("continuation transcript page should read");
        assert_eq!(
            continuation_page.page.events,
            vec![turn_started, agent_message.clone()]
        );
        assert_eq!(continuation_page.page.next_cursor, Some(agent_message.seq));
        assert!(continuation_page.page.has_more);
        assert_eq!(
            continuation_page
                .page
                .events
                .iter()
                .map(|event| event.event_type())
                .collect::<Vec<_>>(),
            vec![ChannelEventType::TurnStarted, ChannelEventType::Message],
            "canonical payload tags distinguish final chat messages from lifecycle events"
        );

        let empty_page = service
            .list_channel_events(ListChannelEventsRequest {
                channel_id: empty_channel.id,
                page: EventPageRequest::default(),
            })
            .await
            .expect("an existing empty channel should return an empty transcript");
        assert!(empty_page.page.events.is_empty());
        assert!(empty_page.members.is_empty());
        assert_eq!(
            service
                .list_channel_events(ListChannelEventsRequest {
                    channel_id: ChannelId::new(),
                    page: EventPageRequest::default(),
                })
                .await
                .expect_err("an unknown channel must not look like an empty transcript"),
            AppError::not_found()
        );
        assert_eq!(
            service
                .get_agent_session(GetAgentSessionRequest {
                    channel_id: channel.id,
                    agent_user_id: AgentUserId::new(),
                })
                .await
                .expect_err("a non-invited pair must not resolve to a session"),
            AppError::not_found()
        );
        assert_eq!(
            service
                .get_agent_session(GetAgentSessionRequest {
                    channel_id: ChannelId::new(),
                    agent_user_id: agent_user.id,
                })
                .await
                .expect_err("an unknown channel must not resolve a session"),
            AppError::not_found()
        );
    }

    #[tokio::test]
    async fn invitation_validates_unknown_ids_and_leaves_a_new_channel_idle() {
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
        assert_eq!(invited.session.last_delivered_message_seq, 0);
        assert_eq!(invited.session.last_processed_activity_seq, 0);
        assert_eq!(invited.session.last_completed_turn_seq, None);
        assert_eq!(invited.session.created_at, invited.member.joined_at);
        assert!(invited.session.updated_at.as_datetime() >= invited.member.joined_at.as_datetime());
        assert!(
            repositories::list_queued_agent_jobs(&pool, invited.session.id)
                .await
                .expect("idle session jobs should be readable")
                .is_empty()
        );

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
    async fn invitation_publishes_committed_join_and_coalesced_roster_delivery_after_commit() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let setup_service = ChannelService::new(&pool);
        let channel = setup_service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should create")
            .channel;
        let existing_agent = insert_test_agent_user(&pool).await;
        let joining_agent = insert_named_test_agent_user(&pool, "Joining agent").await;
        let existing_invitation = setup_service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: existing_agent.id,
                },
            )
            .await
            .expect("existing agent should be invited");
        let channel_start = setup_service
            .post_channel_message(
                &available_app_state(),
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "Start the channel before adding another agent.".to_owned(),
                    addressed_agent_user_ids: Vec::new(),
                },
            )
            .await
            .expect("first local message should start delivery");

        let frontend_events = RecordingFrontendEventEmitter::default();
        let worker_notifier = RecordingWorkerNotifier::default();
        let service = ChannelService::with_post_commit_dependencies(
            &pool,
            &frontend_events,
            &worker_notifier,
        );
        let joining_invitation = service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: joining_agent.id,
                },
            )
            .await
            .expect("joining agent should commit with bootstrap work after the channel starts");

        let joined_event = repositories::list_channel_event_page(
            &pool,
            channel.id,
            &EventPageRequest {
                cursor: None,
                direction: EventPageDirection::After,
                limit: Some(10),
            },
        )
        .await
        .expect("committed membership activity should be readable")
        .events
        .into_iter()
        .find(|event| {
            matches!(
                event.payload,
                ChannelEventPayload::MemberJoined(ref payload)
                    if payload.agent_user_id == joining_agent.id
            )
        })
        .expect("joining activity should be present in the committed transcript");
        let existing_job =
            repositories::list_queued_agent_jobs(&pool, existing_invitation.session.id)
                .await
                .expect("existing roster delivery should be readable")
                .into_iter()
                .next()
                .expect("existing session should retain one coalesced delivery");
        let joining_job =
            repositories::list_queued_agent_jobs(&pool, joining_invitation.session.id)
                .await
                .expect("joined delivery should be readable")
                .into_iter()
                .next()
                .expect("joining session should have one bootstrap delivery");
        let existing_session =
            repositories::get_agent_session_by_id(&pool, existing_invitation.session.id)
                .await
                .expect("existing session should remain readable");

        assert_eq!(existing_job.delivery_through_seq, joined_event.seq);
        assert!(existing_job
            .delivery_reasons
            .contains(crate::domain::DeliveryReason::MembershipChanged));
        assert_eq!(joining_job.delivery_through_seq, joined_event.seq);
        assert_eq!(
            joining_job.delivery_reasons,
            crate::domain::DeliveryReasons::single(crate::domain::DeliveryReason::Joined)
        );
        assert_eq!(
            joining_job.bootstrap_history_through_seq,
            Some(channel_start.event.seq)
        );
        assert_eq!(
            frontend_events.recorded_events(),
            vec![
                RecordedFrontendEvent::ChannelEvent(ChannelEventCreatedEvent {
                    event: joined_event,
                }),
                RecordedFrontendEvent::Job(AgentJobUpdatedEvent {
                    channel_id: channel.id,
                    job: existing_job,
                }),
                RecordedFrontendEvent::Job(AgentJobUpdatedEvent {
                    channel_id: channel.id,
                    job: joining_job,
                }),
                RecordedFrontendEvent::Session(AgentSessionUpdatedEvent {
                    session: existing_session,
                }),
                RecordedFrontendEvent::Session(AgentSessionUpdatedEvent {
                    session: joining_invitation.session.clone(),
                }),
            ],
            "publication contains only canonical records that were durable before the service returned"
        );
        assert_eq!(
            worker_notifier.woken_session_ids(),
            vec![
                existing_invitation.session.id,
                joining_invitation.session.id,
            ],
            "the committed roster and joined deliveries wake each affected session once"
        );

        assert_eq!(
            service
                .invite_agent_to_channel(
                    &available_app_state(),
                    InviteAgentToChannelRequest {
                        channel_id: channel.id,
                        agent_user_id: joining_agent.id,
                    },
                )
                .await
                .expect_err("a conflicting invitation must not publish any work"),
            AppError::conflict()
        );
        assert_eq!(frontend_events.recorded_events().len(), 5);
        assert_eq!(worker_notifier.woken_session_ids().len(), 2);
    }

    #[tokio::test]
    async fn direct_message_creation_publishes_idle_membership_without_waking_an_agent() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let agent = insert_named_test_agent_user(&pool, "Direct agent").await;
        let frontend_events = RecordingFrontendEventEmitter::default();
        let worker_notifier = RecordingWorkerNotifier::default();
        let service = ChannelService::with_post_commit_dependencies(
            &pool,
            &frontend_events,
            &worker_notifier,
        );

        let direct_message = service
            .create_direct_message(
                &available_app_state(),
                CreateDirectMessageRequest {
                    agent_user_id: agent.id,
                    working_directory: Some(workspace.to_string_lossy().into_owned()),
                },
            )
            .await
            .expect("a direct message should commit its membership activity")
            .direct_message;
        let channel_id = direct_message.channel.channel.id;
        let session = service
            .get_agent_session(GetAgentSessionRequest {
                channel_id,
                agent_user_id: agent.id,
            })
            .await
            .expect("the committed direct-message session should be readable")
            .session;
        let joined_event = repositories::list_channel_event_page(
            &pool,
            channel_id,
            &EventPageRequest::default(),
        )
        .await
        .expect("the committed direct-message membership event should be readable")
        .events
        .into_iter()
        .find(|event| {
            matches!(
                event.payload,
                ChannelEventPayload::MemberJoined(ref payload) if payload.agent_user_id == agent.id
            )
        })
        .expect("direct-message creation should append the agent join activity");
        assert_eq!(session.status, AgentSessionStatus::Idle);
        assert!(repositories::list_queued_agent_jobs(&pool, session.id)
            .await
            .expect("the idle direct-message session should be readable")
            .is_empty());
        assert_eq!(
            frontend_events.recorded_events(),
            vec![RecordedFrontendEvent::ChannelEvent(
                ChannelEventCreatedEvent {
                    event: joined_event,
                }
            ),],
            "direct-message creation publishes its committed membership event"
        );
        assert!(worker_notifier.woken_session_ids().is_empty());

        let reopened = service
            .create_direct_message(
                &available_app_state(),
                CreateDirectMessageRequest {
                    agent_user_id: agent.id,
                    working_directory: None,
                },
            )
            .await
            .expect("reopening a direct message should remain idempotent")
            .direct_message;
        assert_eq!(reopened.channel.channel.id, channel_id);
        assert_eq!(
            frontend_events.recorded_events().len(),
            1,
            "reopening an existing direct message must not publish a second membership event"
        );
        assert!(worker_notifier.woken_session_ids().is_empty());
    }

    #[tokio::test]
    async fn post_channel_message_fans_out_unmentioned_and_addressed_activity_to_every_active_member(
    ) {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let service = ChannelService::new(&pool);
        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should create")
            .channel;
        let first_agent = insert_test_agent_user(&pool).await;
        let second_agent = insert_named_test_agent_user(&pool, "Implementer agent").await;
        let first_invitation = service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: first_agent.id,
                },
            )
            .await
            .expect("first agent should be invited");
        let second_invitation = service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: second_agent.id,
                },
            )
            .await
            .expect("second agent should be invited");

        let response = service
            .post_channel_message(
                &available_app_state(),
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "  Please observe the failing check.  ".to_owned(),
                    addressed_agent_user_ids: Vec::new(),
                },
            )
            .await
            .expect("an unmentioned post should commit atomically");

        assert!(response.event.seq > 0);
        assert_eq!(response.event.author_type, EventAuthorType::LocalUser);
        assert_eq!(response.event.author_agent_user_id, None);
        assert_eq!(
            response.event.payload,
            ChannelEventPayload::Message(MessageEventPayload {
                text: "Please observe the failing check.".to_owned(),
                addressed_agent_user_ids: Vec::new(),
            })
        );
        assert_eq!(response.jobs.len(), 2);
        assert_eq!(
            response
                .jobs
                .iter()
                .map(|job| job.agent_session_id)
                .collect::<Vec<_>>(),
            vec![first_invitation.session.id, second_invitation.session.id],
            "delivery snapshots use stable recipient-session order, independent of optional addresses"
        );
        for job in &response.jobs {
            assert_eq!(job.delivery_through_seq, response.event.seq);
            assert!(job
                .delivery_reasons
                .contains(crate::domain::DeliveryReason::Messages));
            assert_eq!(job.status, crate::domain::AgentJobStatus::Queued);
            assert_eq!(job.attempt_count, 0);
            assert_eq!(job.failure, None);
            assert_eq!(job.started_at, None);
            assert_eq!(job.finished_at, None);
        }
        assert_eq!(
            repositories::list_queued_agent_jobs(&pool, first_invitation.session.id)
                .await
                .expect("first session jobs should read"),
            vec![response.jobs[0].clone()]
        );
        assert_eq!(
            repositories::list_queued_agent_jobs(&pool, second_invitation.session.id)
                .await
                .expect("second session jobs should read"),
            vec![response.jobs[1].clone()]
        );

        let addressed_response = service
            .post_channel_message(
                &available_app_state(),
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "  Implementer agent, please investigate.  ".to_owned(),
                    addressed_agent_user_ids: vec![second_agent.id],
                },
            )
            .await
            .expect("a resolved mention should commit atomically");

        assert!(addressed_response.event.seq > response.event.seq);
        assert_eq!(
            addressed_response.event.payload,
            ChannelEventPayload::Message(MessageEventPayload {
                text: "Implementer agent, please investigate.".to_owned(),
                addressed_agent_user_ids: vec![second_agent.id],
            })
        );
        assert_eq!(
            addressed_response
                .jobs
                .iter()
                .map(|job| job.agent_session_id)
                .collect::<Vec<_>>(),
            vec![first_invitation.session.id, second_invitation.session.id],
            "a resolved mention changes reply obligation without narrowing delivery recipients"
        );
        for job in &addressed_response.jobs {
            assert_eq!(job.delivery_through_seq, addressed_response.event.seq);
        }

        let persisted_payload: serde_json::Value = serde_json::from_str(
            &query_scalar::<_, String>("SELECT body_json FROM channel_events WHERE id = ?")
                .bind(addressed_response.event.id.to_string())
                .fetch_one(&pool)
                .await
                .expect("stored typed audit payload should be readable"),
        )
        .expect("stored message payload should remain valid JSON");
        assert_eq!(
            persisted_payload,
            serde_json::json!({
                "type": "message",
                "text": "Implementer agent, please investigate.",
                "addressed_agent_user_ids": [second_agent.id]
            }),
            "the audit payload contains only the closed message schema and typed address IDs"
        );
    }

    #[tokio::test]
    async fn local_post_resets_the_autonomous_message_ceiling_with_its_delivery_snapshot() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let service = ChannelService::new(&pool);
        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should create")
            .channel;
        let agent = insert_test_agent_user(&pool).await;
        service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: agent.id,
                },
            )
            .await
            .expect("agent should be invited");

        sqlx::query("UPDATE channels SET consecutive_agent_message_count = 10 WHERE id = ?")
            .bind(channel.id.to_string())
            .execute(&pool)
            .await
            .expect("test setup should reach the autonomous-message ceiling");

        let response = service
            .post_channel_message(
                &available_app_state(),
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "Please start the next task.".to_owned(),
                    addressed_agent_user_ids: vec![agent.id],
                },
            )
            .await
            .expect("a local post should reset the ceiling and fan out work");

        assert_eq!(response.jobs.len(), 1);
        assert_eq!(
            query_scalar::<_, i64>(
                "SELECT consecutive_agent_message_count FROM channels WHERE id = ?",
            )
            .bind(channel.id.to_string())
            .fetch_one(&pool)
            .await
            .expect("the channel ceiling should remain readable"),
            0,
            "the local post resets the ceiling atomically before its delivery runs"
        );
    }

    #[tokio::test]
    async fn post_channel_message_rejects_an_invalid_target_without_writing_a_message_or_jobs() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let service = ChannelService::new(&pool);
        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should create")
            .channel;
        let invited_agent = insert_test_agent_user(&pool).await;
        let uninvited_agent = insert_named_test_agent_user(&pool, "Uninvited agent").await;
        let invitation = service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: invited_agent.id,
                },
            )
            .await
            .expect("agent should be invited");

        assert_eq!(
            service
                .post_channel_message(
                    &available_app_state(),
                    PostChannelMessageRequest {
                        channel_id: channel.id,
                        text: "Please investigate this.".to_owned(),
                        addressed_agent_user_ids: vec![invited_agent.id, uninvited_agent.id],
                    },
                )
                .await
                .expect_err("a non-invited target must reject the complete request"),
            AppError::not_found()
        );
        assert!(
            service
                .list_channel_events(ListChannelEventsRequest {
                    channel_id: channel.id,
                    page: EventPageRequest::default(),
                })
                .await
                .expect("transcript should remain readable")
                .page
                .events
                .iter()
                .all(|event| !matches!(event.payload, ChannelEventPayload::Message(_))),
            "all addresses must validate before the message append"
        );
        assert!(
            repositories::list_queued_agent_jobs(&pool, invitation.session.id)
                .await
                .expect("queued jobs should remain readable")
                .iter()
                .all(|job| job
                    .delivery_reasons
                    .contains(crate::domain::DeliveryReason::Joined)),
            "an invalid later address must not create message delivery work"
        );
    }

    #[tokio::test]
    async fn post_channel_message_rejects_duplicate_targets_without_writes() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let service = ChannelService::new(&pool);
        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should create")
            .channel;
        let agent = insert_test_agent_user(&pool).await;
        let invitation = service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: agent.id,
                },
            )
            .await
            .expect("agent should be invited");

        assert_eq!(
            service
                .post_channel_message(
                    &available_app_state(),
                    PostChannelMessageRequest {
                        channel_id: channel.id,
                        text: "Please review this.".to_owned(),
                        addressed_agent_user_ids: vec![agent.id, agent.id],
                    },
                )
                .await
                .expect_err("duplicate addressed IDs are deliberately rejected"),
            AppError::validation_with_message("Addressed agents must be unique.")
        );
        assert!(service
            .list_channel_events(ListChannelEventsRequest {
                channel_id: channel.id,
                page: EventPageRequest::default(),
            })
            .await
            .expect("transcript should remain readable")
            .page
            .events
            .iter()
            .all(|event| !matches!(event.payload, ChannelEventPayload::Message(_))));
        assert!(
            repositories::list_queued_agent_jobs(&pool, invitation.session.id)
                .await
                .expect("queued jobs should remain readable")
                .iter()
                .all(|job| job
                    .delivery_reasons
                    .contains(crate::domain::DeliveryReason::Joined))
        );
    }

    #[tokio::test]
    async fn post_channel_message_checks_unavailable_codex_before_input_validation_or_writes() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let service = ChannelService::new(&pool);
        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should create")
            .channel;

        assert_eq!(
            service
                .post_channel_message(
                    &unavailable_app_state(),
                    PostChannelMessageRequest {
                        channel_id: channel.id,
                        text: "   ".to_owned(),
                        addressed_agent_user_ids: vec![AgentUserId::new()],
                    },
                )
                .await
                .expect_err("unavailability must take precedence over invalid client input"),
            AppError::unavailable()
        );
        assert!(service
            .list_channel_events(ListChannelEventsRequest {
                channel_id: channel.id,
                page: EventPageRequest::default(),
            })
            .await
            .expect("read-only transcript should remain available")
            .page
            .events
            .is_empty());
    }

    #[tokio::test]
    async fn post_channel_message_allows_a_trimmed_human_only_message_without_jobs() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let service = ChannelService::new(&pool);
        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should create")
            .channel;

        let response = service
            .post_channel_message(
                &available_app_state(),
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "\n  An ordinary human-only note.  \t".to_owned(),
                    addressed_agent_user_ids: Vec::new(),
                },
            )
            .await
            .expect("an empty target list should remain a valid human-only message");

        assert!(response.jobs.is_empty());
        assert_eq!(
            response.event.payload,
            ChannelEventPayload::Message(MessageEventPayload {
                text: "An ordinary human-only note.".to_owned(),
                addressed_agent_user_ids: Vec::new(),
            })
        );
        assert_eq!(
            service
                .list_channel_events(ListChannelEventsRequest {
                    channel_id: channel.id,
                    page: EventPageRequest {
                        cursor: None,
                        direction: EventPageDirection::After,
                        limit: Some(1),
                    },
                })
                .await
                .expect("committed message should be readable")
                .page
                .events,
            vec![response.event]
        );
    }

    #[tokio::test]
    async fn concurrent_posts_from_separate_connections_serialize_with_distinct_events_and_jobs() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let database_path = temporary_directory.path().join("channels.sqlite3");
        let workspace = create_workspace(&temporary_directory, "workspace");
        let setup_pool = crate::database::open_test_database(&database_path)
            .await
            .expect("temporary database should bootstrap");
        let setup_service = ChannelService::new(&setup_pool);
        let channel = setup_service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should create")
            .channel;
        let agent = insert_test_agent_user(&setup_pool).await;
        let invitation = setup_service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: agent.id,
                },
            )
            .await
            .expect("agent should be invited");
        setup_pool.close().await;

        // Separate pools guarantee that concurrent calls use independent SQLite
        // connections rather than one checked-out pool connection.
        let first_pool = crate::database::open_test_database(&database_path)
            .await
            .expect("first posting connection should open");
        let second_pool = crate::database::open_test_database(&database_path)
            .await
            .expect("second posting connection should open");
        let first_service = ChannelService::new(&first_pool);
        let second_service = ChannelService::new(&second_pool);
        let first_app_state = available_app_state();
        let second_app_state = available_app_state();

        // Force both independent connections to finish the same validation
        // reads before either one attempts to append. A deferred transaction
        // cannot safely upgrade both snapshots to writers: one post must fail
        // after the barrier. This directly reproduces the race that the
        // production `BEGIN IMMEDIATE` transaction avoids.
        let deferred_validation_barrier = Arc::new(Barrier::new(2));
        let first_deferred_barrier = Arc::clone(&deferred_validation_barrier);
        let second_deferred_barrier = Arc::clone(&deferred_validation_barrier);
        let (first_deferred_result, second_deferred_result) = tokio::join!(
            first_service.post_channel_message_with_deferred_validation_barrier_for_test(
                &first_app_state,
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "First deferred message".to_owned(),
                    addressed_agent_user_ids: vec![agent.id],
                },
                &first_deferred_barrier,
            ),
            second_service.post_channel_message_with_deferred_validation_barrier_for_test(
                &second_app_state,
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "Second deferred message".to_owned(),
                    addressed_agent_user_ids: vec![agent.id],
                },
                &second_deferred_barrier,
            )
        );
        assert_eq!(
            usize::from(first_deferred_result.is_ok())
                + usize::from(second_deferred_result.is_ok()),
            1,
            "two deferred snapshots cannot both upgrade from validation reads to writers"
        );
        let deferred_error = first_deferred_result
            .as_ref()
            .err()
            .or_else(|| second_deferred_result.as_ref().err())
            .expect("one deferred transaction should fail its read-to-write upgrade");
        assert_eq!(
            *deferred_error,
            AppError::internal(),
            "SQLite's busy snapshot is intentionally translated to the safe internal error"
        );
        let deferred_response = first_deferred_result
            .or(second_deferred_result)
            .expect("the other deferred transaction should commit");
        assert_eq!(deferred_response.event.seq, 2);
        assert_eq!(deferred_response.jobs.len(), 1);

        // The production path acquires the writer slot before validation reads.
        // Both calls therefore serialize safely rather than retaining the
        // incompatible deferred snapshots exercised above.
        let start_barrier = Arc::new(Barrier::new(2));
        let first_barrier = Arc::clone(&start_barrier);
        let second_barrier = Arc::clone(&start_barrier);
        let (first_response, second_response) = tokio::join!(
            async {
                first_barrier.wait().await;
                first_service
                    .post_channel_message(
                        &first_app_state,
                        PostChannelMessageRequest {
                            channel_id: channel.id,
                            text: "First concurrent message".to_owned(),
                            addressed_agent_user_ids: vec![agent.id],
                        },
                    )
                    .await
            },
            async {
                second_barrier.wait().await;
                second_service
                    .post_channel_message(
                        &second_app_state,
                        PostChannelMessageRequest {
                            channel_id: channel.id,
                            text: "Second concurrent message".to_owned(),
                            addressed_agent_user_ids: vec![agent.id],
                        },
                    )
                    .await
            }
        );
        let first_response = first_response.expect("first valid post should commit");
        let second_response = second_response.expect("second valid post should commit");

        assert_ne!(first_response.event.id, second_response.event.id);
        assert_ne!(first_response.event.seq, second_response.event.seq);
        assert_eq!(
            [first_response.event.seq, second_response.event.seq]
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>(),
            [3, 4].into_iter().collect(),
            "both immediate posts allocate a distinct sequence after the deferred regression post"
        );
        assert_eq!(first_response.jobs.len(), 1);
        assert_eq!(second_response.jobs.len(), 1);
        assert_eq!(first_response.jobs[0].id, second_response.jobs[0].id);
        assert_eq!(
            first_response.jobs[0].delivery_through_seq,
            first_response.event.seq
        );
        assert_eq!(
            second_response.jobs[0].delivery_through_seq,
            second_response.event.seq
        );

        let queued_jobs = repositories::list_queued_agent_jobs(&first_pool, invitation.session.id)
            .await
            .expect("all committed jobs should be readable");
        assert_eq!(queued_jobs.len(), 1);
        assert_eq!(queued_jobs[0].id, deferred_response.jobs[0].id);
        assert_eq!(queued_jobs[0].delivery_through_seq, 4);

        first_pool.close().await;
        second_pool.close().await;
    }

    #[tokio::test]
    async fn channels_and_member_summaries_survive_reopening() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let database_path = temporary_directory.path().join("channels.sqlite3");
        let workspace = create_workspace(&temporary_directory, "workspace");
        let pool = crate::database::open_test_database(&database_path)
            .await
            .expect("temporary database should bootstrap");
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
        let event = append_test_event(
            &pool,
            channel.id,
            EventAuthorType::LocalUser,
            None,
            ChannelEventPayload::Message(MessageEventPayload {
                text: "Persisted transcript event".to_owned(),
                addressed_agent_user_ids: Vec::new(),
            }),
        )
        .await;

        pool.close().await;
        let reopened_pool = crate::database::open_test_database(&database_path)
            .await
            .expect("database should reopen");
        let reopened_service = ChannelService::new(&reopened_pool);
        let listed = reopened_service
            .list_channels(ListChannelsRequest {})
            .await
            .expect("channels should remain listable after reopening")
            .channels;

        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].channel.id, channel.id);
        assert_eq!(listed[0].channel.name, channel.name);
        assert_eq!(
            listed[0].channel.working_directory,
            channel.working_directory
        );
        assert_eq!(listed[0].members.len(), 1);
        assert_eq!(listed[0].members[0].member, invited.member);
        assert_eq!(listed[0].members[0].agent_user, (&agent_user).into());
        assert_eq!(listed[0].members[0].agent_session_id, invited.session.id);
        assert_eq!(
            listed[0].members[0].session_status,
            AgentSessionStatus::Idle
        );
        assert_eq!(
            reopened_service
                .list_channel_events(ListChannelEventsRequest {
                    channel_id: channel.id,
                    page: EventPageRequest::default(),
                })
                .await
                .expect("transcript should remain readable after reopening")
                .page
                .events
                .into_iter()
                .filter(|event| matches!(event.payload, ChannelEventPayload::Message(_)))
                .collect::<Vec<_>>(),
            vec![event]
        );
        assert_eq!(
            reopened_service
                .get_agent_session(GetAgentSessionRequest {
                    channel_id: channel.id,
                    agent_user_id: agent_user.id,
                })
                .await
                .expect("session should remain readable after reopening")
                .session,
            invited.session
        );
        reopened_pool.close().await;
    }

    #[tokio::test]
    async fn database_reopen_interrupts_active_jobs_without_replaying_or_changing_queued_jobs() {
        let temporary_directory = tempfile::tempdir().expect("temporary directory should open");
        let database_path = temporary_directory.path().join("recovery.sqlite3");
        let workspace = create_workspace(&temporary_directory, "workspace");
        let pool = crate::database::open_test_database(&database_path)
            .await
            .expect("temporary database should bootstrap");
        let service = ChannelService::new(&pool);
        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should create")
            .channel;
        let first_agent = insert_test_agent_user(&pool).await;
        let second_agent = insert_named_test_agent_user(&pool, "Second agent").await;
        let first_invitation = service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: first_agent.id,
                },
            )
            .await
            .expect("first invitation should persist");
        let second_invitation = service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: second_agent.id,
                },
            )
            .await
            .expect("second invitation should persist");
        let first_active = service
            .post_channel_message(
                &available_app_state(),
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "First active turn".to_owned(),
                    addressed_agent_user_ids: vec![first_agent.id],
                },
            )
            .await
            .expect("first job should queue")
            .jobs
            .into_iter()
            .find(|job| job.agent_session_id == first_invitation.session.id)
            .expect("the first session delivery should be returned");
        let second_active = service
            .post_channel_message(
                &available_app_state(),
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "Second active turn".to_owned(),
                    addressed_agent_user_ids: vec![second_agent.id],
                },
            )
            .await
            .expect("second job should queue")
            .jobs
            .into_iter()
            .find(|job| job.agent_session_id == second_invitation.session.id)
            .expect("the second session delivery should be returned");

        let first_queued_session =
            repositories::get_agent_session_by_id(&pool, first_invitation.session.id)
                .await
                .expect("first queued session should be readable");
        let second_queued_session =
            repositories::get_agent_session_by_id(&pool, second_invitation.session.id)
                .await
                .expect("second queued session should be readable");
        let lifecycle_time = Timestamp::now().expect("current timestamp should persist");
        let mut transaction = pool.begin().await.expect("transaction should begin");
        transition_job_for_test(
            &mut transaction,
            &first_active,
            AgentJobStatus::Starting,
            None,
            Some(lifecycle_time.clone()),
            None,
        )
        .await;
        transition_session_for_test(
            &mut transaction,
            &first_queued_session,
            AgentSessionStatus::Starting,
            lifecycle_time.clone(),
        )
        .await;
        transition_job_for_test(
            &mut transaction,
            &second_active,
            AgentJobStatus::Running,
            None,
            Some(lifecycle_time.clone()),
            None,
        )
        .await;
        transition_session_for_test(
            &mut transaction,
            &second_queued_session,
            AgentSessionStatus::Running,
            lifecycle_time.clone(),
        )
        .await;
        transaction
            .commit()
            .await
            .expect("lifecycle state should commit");

        pool.close().await;
        let initialized_database =
            crate::database::open_test_database_with_startup_recovery(&database_path)
                .await
                .expect("opening the database should run interruption recovery");
        let startup_recovery = initialized_database.startup_recovery.clone();
        let reopened_pool = initialized_database.pool;
        assert_eq!(startup_recovery.len(), 2);

        for active_job in [&first_active, &second_active] {
            let recovered = repositories::get_agent_job(&reopened_pool, active_job.id)
                .await
                .expect("interrupted job should remain readable");
            assert_eq!(recovered.status, AgentJobStatus::Interrupted);
            assert_eq!(recovered.attempt_count, active_job.attempt_count);
            assert_eq!(recovered.started_at, Some(lifecycle_time.clone()));
            assert_eq!(
                recovered.failure,
                Some(SanitizedFailure::new(AgentFailureCode::Interrupted))
            );
            assert!(recovered.finished_at.is_some());
        }
        assert_eq!(
            repositories::get_agent_session_by_id(&reopened_pool, first_invitation.session.id)
                .await
                .expect("first session should remain readable")
                .status,
            AgentSessionStatus::Failed
        );
        assert_eq!(
            repositories::get_agent_session_by_id(&reopened_pool, second_invitation.session.id)
                .await
                .expect("second session should remain readable")
                .status,
            AgentSessionStatus::Failed
        );
        assert!(
            repositories::list_queued_agent_jobs(&reopened_pool, first_invitation.session.id)
                .await
                .expect("queued jobs should remain readable")
                .is_empty(),
            "startup recovery does not invent follow-up work"
        );

        let events = repositories::list_channel_event_page(
            &reopened_pool,
            channel.id,
            &EventPageRequest {
                cursor: None,
                direction: EventPageDirection::After,
                limit: Some(100),
            },
        )
        .await
        .expect("recovery events should be readable")
        .events;
        let mut interrupted_job_ids = events
            .iter()
            .filter_map(|event| match &event.payload {
                ChannelEventPayload::TurnInterrupted(payload) => Some(payload.agent_job_id),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut expected_interrupted_job_ids = vec![first_active.id, second_active.id];
        interrupted_job_ids.sort_by_key(ToString::to_string);
        expected_interrupted_job_ids.sort_by_key(ToString::to_string);
        assert_eq!(interrupted_job_ids, expected_interrupted_job_ids);

        let frontend_events = RecordingFrontendEventEmitter::default();
        let worker_notifier = RecordingWorkerNotifier::default();
        ChannelService::publish_startup_recovery_after_commit(
            &frontend_events,
            &worker_notifier,
            startup_recovery.clone(),
        );
        let mut expected_frontend_events = startup_recovery
            .iter()
            .map(|recovery| {
                RecordedFrontendEvent::ChannelEvent(ChannelEventCreatedEvent {
                    event: recovery.event.clone(),
                })
            })
            .collect::<Vec<_>>();
        expected_frontend_events.extend(startup_recovery.iter().map(|recovery| {
            RecordedFrontendEvent::Job(AgentJobUpdatedEvent {
                channel_id: recovery.event.channel_id,
                job: recovery.job.clone(),
            })
        }));
        expected_frontend_events.extend(startup_recovery.iter().map(|recovery| {
            RecordedFrontendEvent::Session(AgentSessionUpdatedEvent {
                session: recovery.session.clone(),
            })
        }));
        assert_eq!(frontend_events.recorded_events(), expected_frontend_events);
        assert!(
            worker_notifier.woken_session_ids().is_empty(),
            "startup recovery interrupts work and must not wake a worker"
        );
        reopened_pool.close().await;

        let reopened_again_pool = crate::database::open_test_database(&database_path)
            .await
            .expect("reopening an already recovered database should remain safe");
        let events_after_second_reopen = repositories::list_channel_event_page(
            &reopened_again_pool,
            channel.id,
            &EventPageRequest {
                cursor: None,
                direction: EventPageDirection::After,
                limit: Some(100),
            },
        )
        .await
        .expect("second recovery check should leave events readable")
        .events;
        let interrupted_job_ids_after_second_reopen = events_after_second_reopen
            .iter()
            .filter_map(|event| match &event.payload {
                ChannelEventPayload::TurnInterrupted(payload) => Some(payload.agent_job_id),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            interrupted_job_ids_after_second_reopen, interrupted_job_ids,
            "a second startup must not append duplicate interruption events"
        );
        for active_job in [&first_active, &second_active] {
            assert_eq!(
                repositories::get_agent_job(&reopened_again_pool, active_job.id)
                    .await
                    .expect("recovered job should remain readable after a second startup")
                    .status,
                AgentJobStatus::Interrupted
            );
        }
        reopened_again_pool.close().await;
    }

    #[tokio::test]
    async fn retry_reuses_the_failed_job_row_clears_failure_and_restores_its_fifo_position() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let service = ChannelService::new(&pool);
        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should create")
            .channel;
        let agent = insert_test_agent_user(&pool).await;
        let invitation = service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: agent.id,
                },
            )
            .await
            .expect("invitation should create a session");
        let failed_job = service
            .post_channel_message(
                &available_app_state(),
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "Retry me".to_owned(),
                    addressed_agent_user_ids: vec![agent.id],
                },
            )
            .await
            .expect("first job should queue")
            .jobs
            .into_iter()
            .next()
            .expect("one failed job should be returned");
        let failed_at = Timestamp::now().expect("current timestamp should persist");
        let mut transaction = pool.begin().await.expect("transaction should begin");
        transition_job_for_test(
            &mut transaction,
            &failed_job,
            AgentJobStatus::Failed,
            Some(SanitizedFailure::new(AgentFailureCode::ProcessFailed)),
            Some(failed_at.clone()),
            Some(failed_at),
        )
        .await;
        transaction.commit().await.expect("failure should commit");

        let retried = service
            .retry_agent_job(
                &available_app_state(),
                RetryAgentJobRequest {
                    job_id: failed_job.id,
                },
            )
            .await
            .expect("a failed job should be deliberately retryable");
        assert_eq!(retried.job.id, failed_job.id);
        assert_eq!(retried.job.agent_session_id, failed_job.agent_session_id);
        assert_eq!(
            retried.job.delivery_through_seq,
            failed_job.delivery_through_seq
        );
        assert_eq!(retried.job.created_at, failed_job.created_at);
        assert_eq!(retried.job.status, AgentJobStatus::Queued);
        assert_eq!(retried.job.attempt_count, failed_job.attempt_count + 1);
        assert_eq!(retried.job.failure, None);
        assert_eq!(retried.job.started_at, None);
        assert_eq!(retried.job.finished_at, None);
        assert_eq!(retried.session.id, invitation.session.id);
        assert_eq!(retried.session.status, AgentSessionStatus::Queued);
        assert_eq!(
            repositories::list_queued_agent_jobs(&pool, invitation.session.id)
                .await
                .expect("queued jobs should remain readable")
                .iter()
                .map(|job| job.id)
                .collect::<Vec<_>>(),
            vec![failed_job.id],
            "retry restores the coalesced delivery without creating a second queued row"
        );
    }

    #[tokio::test]
    async fn retry_accepts_only_failed_or_interrupted_jobs_and_unavailability_changes_nothing() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let service = ChannelService::new(&pool);
        let channel = service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should create")
            .channel;
        let mut agents = Vec::new();
        for display_name in [
            "Queued agent",
            "Starting agent",
            "Running agent",
            "Completed agent",
            "Failed agent",
            "Interrupted agent",
        ] {
            let agent = insert_named_test_agent_user(&pool, display_name).await;
            let invitation = service
                .invite_agent_to_channel(
                    &available_app_state(),
                    InviteAgentToChannelRequest {
                        channel_id: channel.id,
                        agent_user_id: agent.id,
                    },
                )
                .await
                .expect("agent should be invited");
            agents.push((agent, invitation.session));
        }
        let jobs = service
            .post_channel_message(
                &available_app_state(),
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "Exercise every retry state".to_owned(),
                    addressed_agent_user_ids: agents.iter().map(|(agent, _)| agent.id).collect(),
                },
            )
            .await
            .expect("jobs should queue for every invited agent")
            .jobs;

        let transition_time = Timestamp::now().expect("current timestamp should persist");
        let mut transaction = pool.begin().await.expect("transaction should begin");
        transition_job_for_test(
            &mut transaction,
            &jobs[1],
            AgentJobStatus::Starting,
            None,
            Some(transition_time.clone()),
            None,
        )
        .await;
        transition_job_for_test(
            &mut transaction,
            &jobs[2],
            AgentJobStatus::Running,
            None,
            Some(transition_time.clone()),
            None,
        )
        .await;
        transition_job_for_test(
            &mut transaction,
            &jobs[3],
            AgentJobStatus::Completed,
            None,
            Some(transition_time.clone()),
            Some(transition_time.clone()),
        )
        .await;
        transition_job_for_test(
            &mut transaction,
            &jobs[4],
            AgentJobStatus::Failed,
            Some(SanitizedFailure::new(AgentFailureCode::ProcessFailed)),
            Some(transition_time.clone()),
            Some(transition_time.clone()),
        )
        .await;
        transition_job_for_test(
            &mut transaction,
            &jobs[5],
            AgentJobStatus::Interrupted,
            Some(SanitizedFailure::new(AgentFailureCode::Interrupted)),
            Some(transition_time.clone()),
            Some(transition_time),
        )
        .await;
        transaction
            .commit()
            .await
            .expect("state setup should commit");

        for job in &jobs[..4] {
            assert_eq!(
                service
                    .retry_agent_job(
                        &available_app_state(),
                        RetryAgentJobRequest { job_id: job.id },
                    )
                    .await
                    .expect_err("queued, active, and completed jobs must not be retryable"),
                AppError::conflict()
            );
        }
        let failed_before_unavailable = repositories::get_agent_job(&pool, jobs[4].id)
            .await
            .expect("failed job should remain readable");
        let failed_session_before_unavailable =
            repositories::get_agent_session_by_id(&pool, jobs[4].agent_session_id)
                .await
                .expect("failed job session should remain readable");
        assert_eq!(
            service
                .retry_agent_job(
                    &unavailable_app_state(),
                    RetryAgentJobRequest { job_id: jobs[4].id },
                )
                .await
                .expect_err("unavailable Codex must precede all durable retry work"),
            AppError::unavailable()
        );
        assert_eq!(
            repositories::get_agent_job(&pool, jobs[4].id)
                .await
                .expect("unavailable retry must leave the failed job readable"),
            failed_before_unavailable
        );
        assert_eq!(
            repositories::get_agent_session_by_id(&pool, jobs[4].agent_session_id)
                .await
                .expect("unavailable retry must leave the failed session readable"),
            failed_session_before_unavailable
        );
        for job in &jobs[4..] {
            assert_eq!(
                service
                    .retry_agent_job(
                        &available_app_state(),
                        RetryAgentJobRequest { job_id: job.id },
                    )
                    .await
                    .expect("failed and interrupted jobs must be retryable")
                    .job
                    .status,
                AgentJobStatus::Queued
            );
        }
    }

    #[tokio::test]
    async fn post_commit_collector_emits_only_committed_message_and_job_dtos_then_wakes_each_session_once(
    ) {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let setup_service = ChannelService::new(&pool);
        let channel = setup_service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should create")
            .channel;
        let first_agent = insert_test_agent_user(&pool).await;
        let second_agent = insert_named_test_agent_user(&pool, "Implementer agent").await;
        let first_invitation = setup_service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: first_agent.id,
                },
            )
            .await
            .expect("first agent should be invited");
        let second_invitation = setup_service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: second_agent.id,
                },
            )
            .await
            .expect("second agent should be invited");

        let frontend_events = RecordingFrontendEventEmitter::default();
        let worker_notifier = RecordingWorkerNotifier::default();
        let service = ChannelService::with_post_commit_dependencies(
            &pool,
            &frontend_events,
            &worker_notifier,
        );
        let response = service
            .post_channel_message(
                &available_app_state(),
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "Persist this before notifying anyone.".to_owned(),
                    addressed_agent_user_ids: vec![second_agent.id, first_agent.id],
                },
            )
            .await
            .expect("message and every target job should commit");

        assert_eq!(
            repositories::list_channel_event_page(
                &pool,
                channel.id,
                &EventPageRequest {
                    cursor: None,
                    direction: EventPageDirection::After,
                    limit: Some(10),
                },
            )
            .await
            .expect("committed transcript should be readable")
            .events
            .into_iter()
            .filter(|event| matches!(event.payload, ChannelEventPayload::Message(_)))
            .collect::<Vec<_>>(),
            vec![response.event.clone()],
            "the emitted event DTO is backed by the committed canonical transcript"
        );
        for job in &response.jobs {
            assert_eq!(
                repositories::get_agent_job(&pool, job.id)
                    .await
                    .expect("committed queued job should be readable"),
                *job,
                "the emitted job DTO is backed by the committed row"
            );
        }
        let recorded_events = frontend_events.recorded_events();
        assert_eq!(
            &recorded_events[..3],
            [
                RecordedFrontendEvent::ChannelEvent(ChannelEventCreatedEvent {
                    event: response.event.clone(),
                }),
                RecordedFrontendEvent::Job(AgentJobUpdatedEvent {
                    channel_id: channel.id,
                    job: response.jobs[0].clone(),
                }),
                RecordedFrontendEvent::Job(AgentJobUpdatedEvent {
                    channel_id: channel.id,
                    job: response.jobs[1].clone(),
                }),
            ],
            "message and delivery-job records publish before reconciled session state"
        );
        assert!(recorded_events[3..].iter().all(|event| matches!(
            event,
            RecordedFrontendEvent::Session(AgentSessionUpdatedEvent { session })
                if session.status == AgentSessionStatus::Queued
        )));
        assert_eq!(
            worker_notifier.woken_session_ids(),
            vec![first_invitation.session.id, second_invitation.session.id],
            "each committed coalesced delivery wakes its affected session once"
        );
    }

    #[tokio::test]
    async fn rollback_drops_collected_notifications_and_worker_wakes() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let setup_service = ChannelService::new(&pool);
        let channel = setup_service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should create")
            .channel;
        let invited_agent = insert_test_agent_user(&pool).await;
        let invitation = setup_service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: invited_agent.id,
                },
            )
            .await
            .expect("agent should be invited");

        let frontend_events = RecordingFrontendEventEmitter::default();
        let worker_notifier = RecordingWorkerNotifier::default();
        let service = ChannelService::with_post_commit_dependencies(
            &pool,
            &frontend_events,
            &worker_notifier,
        );
        assert_eq!(
            service
                .post_channel_message(
                    &available_app_state(),
                    PostChannelMessageRequest {
                        channel_id: channel.id,
                        text: "Do not notify this failed post.".to_owned(),
                        addressed_agent_user_ids: vec![invited_agent.id, AgentUserId::new()],
                    },
                )
                .await
                .expect_err("a non-invited target must roll the whole operation back"),
            AppError::not_found()
        );

        assert!(frontend_events.recorded_events().is_empty());
        assert!(worker_notifier.woken_session_ids().is_empty());
        assert!(repositories::list_channel_event_page(
            &pool,
            channel.id,
            &EventPageRequest::default(),
        )
        .await
        .expect("rolled-back transcript should remain readable")
        .events
        .iter()
        .all(|event| !matches!(event.payload, ChannelEventPayload::Message(_))));
        assert!(
            repositories::list_queued_agent_jobs(&pool, invitation.session.id)
                .await
                .expect("rolled-back jobs should remain readable")
                .iter()
                .all(|job| job
                    .delivery_reasons
                    .contains(crate::domain::DeliveryReason::Joined))
        );
    }

    #[tokio::test]
    async fn retry_collector_emits_committed_job_and_session_then_wakes_only_that_session() {
        let (temporary_directory, pool) = open_test_database().await;
        let workspace = create_workspace(&temporary_directory, "workspace");
        let setup_service = ChannelService::new(&pool);
        let channel = setup_service
            .create_channel(
                &available_app_state(),
                create_channel_request("Project", &workspace),
            )
            .await
            .expect("channel should create")
            .channel;
        let agent = insert_test_agent_user(&pool).await;
        let invitation = setup_service
            .invite_agent_to_channel(
                &available_app_state(),
                InviteAgentToChannelRequest {
                    channel_id: channel.id,
                    agent_user_id: agent.id,
                },
            )
            .await
            .expect("agent should be invited");
        let failed_job = setup_service
            .post_channel_message(
                &available_app_state(),
                PostChannelMessageRequest {
                    channel_id: channel.id,
                    text: "Retry this job.".to_owned(),
                    addressed_agent_user_ids: vec![agent.id],
                },
            )
            .await
            .expect("job should be created")
            .jobs
            .into_iter()
            .next()
            .expect("one job should be returned");
        let queued_session = repositories::get_agent_session_by_id(&pool, invitation.session.id)
            .await
            .expect("queued session should be readable");
        let failed_at = Timestamp::now().expect("current timestamp should persist");
        let mut transaction = pool.begin().await.expect("transaction should begin");
        transition_job_for_test(
            &mut transaction,
            &failed_job,
            AgentJobStatus::Failed,
            Some(SanitizedFailure::new(AgentFailureCode::ProcessFailed)),
            Some(failed_at.clone()),
            Some(failed_at.clone()),
        )
        .await;
        transition_session_for_test(
            &mut transaction,
            &queued_session,
            AgentSessionStatus::Failed,
            failed_at,
        )
        .await;
        transaction
            .commit()
            .await
            .expect("failure state should commit");

        let frontend_events = RecordingFrontendEventEmitter::default();
        let worker_notifier = RecordingWorkerNotifier::default();
        let service = ChannelService::with_post_commit_dependencies(
            &pool,
            &frontend_events,
            &worker_notifier,
        );
        let response = service
            .retry_agent_job(
                &available_app_state(),
                RetryAgentJobRequest {
                    job_id: failed_job.id,
                },
            )
            .await
            .expect("failed job should retry");

        assert_eq!(
            repositories::get_agent_job(&pool, response.job.id)
                .await
                .expect("retried job should be readable"),
            response.job
        );
        assert_eq!(
            repositories::get_agent_session_by_id(&pool, response.session.id)
                .await
                .expect("retried session should be readable"),
            response.session
        );
        assert_eq!(
            frontend_events.recorded_events(),
            vec![
                RecordedFrontendEvent::Job(AgentJobUpdatedEvent {
                    channel_id: channel.id,
                    job: response.job.clone(),
                }),
                RecordedFrontendEvent::Session(AgentSessionUpdatedEvent {
                    session: response.session.clone(),
                }),
            ]
        );
        assert_eq!(
            worker_notifier.woken_session_ids(),
            vec![invitation.session.id],
            "a retry wakes only the retried job's session exactly once"
        );
    }

    async fn transition_job_for_test(
        transaction: &mut Transaction<'_, Sqlite>,
        job: &AgentJob,
        next_status: AgentJobStatus,
        failure: Option<SanitizedFailure>,
        started_at: Option<Timestamp>,
        finished_at: Option<Timestamp>,
    ) {
        assert!(repositories::transition_agent_job(
            transaction,
            job.id,
            &repositories::AgentJobTransition {
                expected_status: AgentJobStatus::Queued,
                next_status,
                attempt_count: job.attempt_count,
                failure,
                started_at,
                finished_at,
            },
        )
        .await
        .expect("test lifecycle transition should run"));
    }

    async fn transition_session_for_test(
        transaction: &mut Transaction<'_, Sqlite>,
        session: &crate::domain::AgentSession,
        next_status: AgentSessionStatus,
        updated_at: Timestamp,
    ) {
        assert!(repositories::transition_agent_session(
            transaction,
            session.id,
            &repositories::AgentSessionTransition {
                expected_status: session.status,
                next_status,
                provider_session_id: session.provider_session_id.clone(),
                last_completed_turn_seq: session.last_completed_turn_seq,
                updated_at,
            },
        )
        .await
        .expect("test session transition should run"));
    }

    fn create_channel_request(
        name: &str,
        working_directory: &std::path::Path,
    ) -> CreateChannelRequest {
        CreateChannelRequest {
            name: name.to_owned(),
            working_directory: Some(working_directory.to_string_lossy().into_owned()),
            agent_user_ids: Vec::new(),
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
            .expect("temporary database should bootstrap");

        (temporary_directory, pool)
    }

    async fn insert_test_agent_user(pool: &SqlitePool) -> AgentUser {
        insert_named_test_agent_user(pool, "Review agent").await
    }

    async fn insert_named_test_agent_user(pool: &SqlitePool, display_name: &str) -> AgentUser {
        let agent_user = AgentUser {
            id: AgentUserId::new(),
            display_name: display_name.to_owned(),
            provider: Provider::Codex,
            model: "gpt-5.6-terra".to_owned(),
            role_summary: "Pragmatic implementation partner".to_owned(),
            instructions: "Review the requested changes.".to_owned(),
            created_at: Timestamp::now().expect("current timestamp should be persistable"),
        };
        repositories::insert_agent_user(pool, &agent_user)
            .await
            .expect("test agent user should persist");
        agent_user
    }

    async fn append_test_event(
        pool: &SqlitePool,
        channel_id: ChannelId,
        author_type: EventAuthorType,
        author_agent_user_id: Option<AgentUserId>,
        payload: ChannelEventPayload,
    ) -> crate::domain::ChannelEvent {
        repositories::append_channel_event_atomically(
            pool,
            &repositories::NewChannelEvent {
                id: crate::domain::ChannelEventId::new(),
                channel_id,
                author_type,
                author_agent_user_id,
                payload,
                created_at: Timestamp::now().expect("current timestamp should be persistable"),
            },
        )
        .await
        .expect("test event should persist")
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
