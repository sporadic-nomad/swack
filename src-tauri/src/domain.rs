//! Shared identifiers, data-transfer objects, status values, and safe application errors.

use std::{collections::HashSet, fmt, str::FromStr};

use chrono::{DateTime, Datelike, Utc};
use serde::{de, Deserialize, Serialize};
use sqlx::error::{DatabaseError, ErrorKind};
use uuid::Uuid;

/// The first year supported by the V1 SQLite timestamp representation.
pub const MIN_PERSISTED_TIMESTAMP_YEAR: i32 = 0;
/// The last year supported by the V1 SQLite timestamp representation.
pub const MAX_PERSISTED_TIMESTAMP_YEAR: i32 = 9_999;

/// A UTC timestamp that can be persisted by the V1 SQLite schema.
///
/// Chrono supports years outside the V1 range. This type deliberately rejects
/// them so command and repository APIs cannot accept timestamps the schema
/// cannot store. Frontend Serde remains Chrono's UTC RFC 3339 form ending in
/// `Z`; SQLx binds the contained [`DateTime<Utc>`] as the separate database
/// representation ending in `+00:00`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Timestamp(DateTime<Utc>);

impl Timestamp {
    /// Captures the current time after validating it against the V1 persistence range.
    pub fn now() -> AppResult<Self> {
        Self::try_from(Utc::now())
    }

    /// Returns the Chrono timestamp to bind with SQLx at the repository boundary.
    pub fn as_datetime(&self) -> &DateTime<Utc> {
        &self.0
    }

    /// Consumes this wrapper and returns its Chrono timestamp for a typed SQLx bind.
    pub fn into_datetime(self) -> DateTime<Utc> {
        self.0
    }
}

impl TryFrom<DateTime<Utc>> for Timestamp {
    type Error = AppError;

    fn try_from(value: DateTime<Utc>) -> Result<Self, Self::Error> {
        if (MIN_PERSISTED_TIMESTAMP_YEAR..=MAX_PERSISTED_TIMESTAMP_YEAR).contains(&value.year()) {
            Ok(Self(value))
        } else {
            Err(AppError::validation_with_message(
                "The timestamp is outside the supported persistence range.",
            ))
        }
    }
}

impl From<Timestamp> for DateTime<Utc> {
    fn from(value: Timestamp) -> Self {
        value.into_datetime()
    }
}

impl Serialize for Timestamp {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        DateTime::<Utc>::deserialize(deserializer)
            .and_then(|timestamp| Self::try_from(timestamp).map_err(de::Error::custom))
    }
}

/// The default number of canonical events returned in one page.
pub const DEFAULT_EVENT_PAGE_SIZE: u32 = 50;
/// The largest canonical event page accepted by the command boundary.
pub const MAX_EVENT_PAGE_SIZE: u32 = 100;

/// Largest UTF-8 payload accepted for one durable chat message or live text delta.
pub const MAX_MESSAGE_TEXT_LENGTH: usize = 32_000;
const MAX_MESSAGE_ADDRESSEES: usize = 32;
const MAX_COMPACT_TOOL_TEXT_LENGTH: usize = 160;

macro_rules! uuid_identifier {
    ($name:ident, $description:literal) => {
        #[doc = $description]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            /// Creates a new random identifier suitable for a newly persisted record.
            pub fn new() -> Self {
                Self(Uuid::new_v4())
            }

            /// Creates this identifier from a UUID read from durable storage.
            pub const fn from_uuid(value: Uuid) -> Self {
                Self(value)
            }

            /// Returns the UUID representation used by storage adapters.
            pub const fn as_uuid(self) -> Uuid {
                self.0
            }
        }

        impl From<Uuid> for $name {
            fn from(value: Uuid) -> Self {
                Self::from_uuid(value)
            }
        }

        impl From<$name> for Uuid {
            fn from(value: $name) -> Self {
                value.as_uuid()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(formatter)
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(value).map(Self::from_uuid)
            }
        }
    };
}

uuid_identifier!(
    AgentUserId,
    "The UUID identity of a reusable global agent user."
);
uuid_identifier!(ChannelId, "The UUID identity of a durable channel.");
uuid_identifier!(
    ChannelEventId,
    "The UUID identity of a canonical channel event."
);
uuid_identifier!(
    AgentSessionId,
    "The UUID identity of one agent's channel session."
);
uuid_identifier!(AgentJobId, "The UUID identity of a durable agent turn job.");

/// The only coding-agent provider supported by the V1 backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Codex,
}

/// The source category for a canonical channel event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventAuthorType {
    LocalUser,
    AgentUser,
    System,
}

/// The finite set of persisted channel-event payload kinds in V1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelEventType {
    Message,
    MemberJoined,
    MemberLeft,
    ToolStarted,
    ToolFinished,
    TurnStarted,
    TurnFinished,
    TurnFailed,
    TurnInterrupted,
    SessionRebuilt,
}

/// The durable state of an agent's Codex session for a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentSessionStatus {
    Idle,
    Queued,
    Starting,
    Running,
    Failed,
    NeedsRebuild,
}

/// The durable state of one coalesced agent delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentJobStatus {
    Queued,
    Starting,
    Running,
    Completed,
    Interrupted,
    Failed,
}

/// One canonical reason why a session has pending delivery work.
///
/// This is deliberately closed. Persisted work must never acquire an
/// application-defined fallback meaning when a newer client or database value
/// is encountered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryReason {
    Messages,
    MembershipChanged,
    Joined,
}

/// A nonempty, duplicate-free set of coalesced delivery reasons.
///
/// The internal order is canonical so equivalent sets serialize identically.
/// SQLite also enforces this shape for raw writers, while this type protects
/// every Rust DTO and repository boundary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct DeliveryReasons(Vec<DeliveryReason>);

impl DeliveryReasons {
    /// Creates a validated reason set from one or more distinct reasons.
    pub fn new(reasons: impl IntoIterator<Item = DeliveryReason>) -> AppResult<Self> {
        let mut reasons = reasons.into_iter().collect::<Vec<_>>();
        reasons.sort_unstable();

        if reasons.is_empty() || reasons.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(AppError::validation_with_message(
                "The delivery reasons are invalid.",
            ));
        }

        Ok(Self(reasons))
    }

    /// Creates a reason set containing exactly one delivery cause.
    pub fn single(reason: DeliveryReason) -> Self {
        Self(vec![reason])
    }

    /// Returns whether this set contains one canonical delivery cause.
    pub fn contains(&self, reason: DeliveryReason) -> bool {
        self.0.binary_search(&reason).is_ok()
    }

    /// Returns the canonical reason values for persistence or prompt rendering.
    pub fn as_slice(&self) -> &[DeliveryReason] {
        &self.0
    }

    /// Returns the validated union of two delivery-reason sets.
    pub fn union(&self, other: &Self) -> Self {
        let mut reasons = self.0.clone();
        reasons.extend(other.0.iter().copied());
        reasons.sort_unstable();
        reasons.dedup();
        Self(reasons)
    }
}

impl TryFrom<Vec<DeliveryReason>> for DeliveryReasons {
    type Error = AppError;

    fn try_from(reasons: Vec<DeliveryReason>) -> Result<Self, Self::Error> {
        Self::new(reasons)
    }
}

impl<'de> Deserialize<'de> for DeliveryReasons {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Vec::<DeliveryReason>::deserialize(deserializer)
            .and_then(|reasons| Self::try_from(reasons).map_err(de::Error::custom))
    }
}

/// The sanitized outcome of a compact tool lifecycle event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutcome {
    Completed,
    Failed,
}

/// A safe, finite category for a persisted agent-turn failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentFailureCode {
    ProviderUnavailable,
    SessionUnavailable,
    ProcessFailed,
    InputLimitExceeded,
    OutputInvalid,
    OutputLimitExceeded,
    Interrupted,
    Internal,
}

impl AgentFailureCode {
    /// Returns the fixed safe message persisted and shown for this failure category.
    pub const fn safe_message(self) -> &'static str {
        match self {
            Self::ProviderUnavailable => "Codex is unavailable.",
            Self::SessionUnavailable => "The saved Codex session is unavailable.",
            Self::ProcessFailed => "Codex could not complete the turn.",
            Self::InputLimitExceeded => "The pending agent context exceeded safety limits.",
            Self::OutputInvalid => "Codex returned invalid output.",
            Self::OutputLimitExceeded => "Codex output exceeded safety limits.",
            Self::Interrupted => "The turn was interrupted.",
            Self::Internal => "The turn failed unexpectedly.",
        }
    }
}

/// A persisted failure that contains no process diagnostic, command output, or provider stderr.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SanitizedFailure {
    pub code: AgentFailureCode,
    message: String,
}

impl SanitizedFailure {
    /// Builds a failure with the fixed safe message for its category.
    pub fn new(code: AgentFailureCode) -> Self {
        Self {
            code,
            message: code.safe_message().to_owned(),
        }
    }

    /// Returns the human-readable, safe failure message.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Verifies that this failure retains the fixed safe message for its category.
    pub fn validate(&self) -> AppResult<()> {
        if self.message == self.code.safe_message() {
            Ok(())
        } else {
            Err(AppError::validation_with_message(
                "The failure payload is invalid.",
            ))
        }
    }
}

#[derive(Deserialize)]
struct SanitizedFailureWire {
    code: AgentFailureCode,
    message: String,
}

impl<'de> Deserialize<'de> for SanitizedFailure {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let wire = SanitizedFailureWire::deserialize(deserializer)?;
        let failure = Self::new(wire.code);

        if wire.message == failure.message {
            Ok(failure)
        } else {
            Err(de::Error::custom("The failure payload is invalid."))
        }
    }
}

/// A reusable Codex configuration with private, editable persona instructions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentUser {
    pub id: AgentUserId,
    pub display_name: String,
    pub provider: Provider,
    pub model: String,
    /// A short, immutable coordination role visible to other channel participants.
    pub role_summary: String,
    /// Detailed persona instructions, private to this agent's provider session.
    pub instructions: String,
    pub created_at: Timestamp,
}

/// The public, non-sensitive agent data allowed to cross the frontend boundary.
///
/// Provider-session persona instructions deliberately do not appear here. They
/// remain available only through the private [`AgentUser`] repository record
/// used when Swack prepares a provider turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentUserSummary {
    pub id: AgentUserId,
    pub display_name: String,
    pub provider: Provider,
    pub model: String,
    pub role_summary: String,
}

impl From<&AgentUser> for AgentUserSummary {
    fn from(agent_user: &AgentUser) -> Self {
        Self {
            id: agent_user.id,
            display_name: agent_user.display_name.clone(),
            provider: agent_user.provider,
            model: agent_user.model.clone(),
            role_summary: agent_user.role_summary.clone(),
        }
    }
}

/// A durable conversation with an optional Codex working context.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub id: ChannelId,
    pub name: String,
    pub working_directory: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// The durable invitation record for an agent user in a channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelMember {
    pub channel_id: ChannelId,
    pub agent_user_id: AgentUserId,
    pub joined_at: Timestamp,
}

/// Data needed to render one invited agent in a channel summary or transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelMemberSummary {
    pub member: ChannelMember,
    pub agent_user: AgentUserSummary,
    pub agent_session_id: AgentSessionId,
    pub session_status: AgentSessionStatus,
}

/// A channel plus the stable summary data needed by the channel sidebar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelSummary {
    pub channel: Channel,
    pub members: Vec<ChannelMemberSummary>,
}

/// A private one-agent conversation backed by a durable channel transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessageSummary {
    pub channel: ChannelSummary,
    pub agent_user: AgentUserSummary,
}

/// A canonical local-user or agent-user chat message payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageEventPayload {
    pub text: String,
    /// Durable IDs resolved by the frontend before it posts a local-user message.
    ///
    /// These IDs describe reply obligation only; they never select the
    /// recipients of a delivery. The backend does not derive them from text.
    pub addressed_agent_user_ids: Vec<AgentUserId>,
}

/// A system-authored record that an agent user joined the channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberJoinedEventPayload {
    pub agent_user_id: AgentUserId,
}

/// A system-authored record that an agent user left the channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberLeftEventPayload {
    pub agent_user_id: AgentUserId,
}

/// A compact, sanitized notification that Codex started a tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolStartedEventPayload {
    pub agent_session_id: AgentSessionId,
    pub agent_job_id: AgentJobId,
    pub tool_name: String,
    pub label: String,
}

/// A compact, sanitized notification that Codex finished a tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolFinishedEventPayload {
    pub agent_session_id: AgentSessionId,
    pub agent_job_id: AgentJobId,
    pub tool_name: String,
    pub label: String,
    pub outcome: ToolOutcome,
}

/// A notification that a queued agent turn began execution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnStartedEventPayload {
    pub agent_session_id: AgentSessionId,
    pub agent_job_id: AgentJobId,
    pub delivery_through_seq: u64,
}

/// A notification that an agent turn completed successfully.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnFinishedEventPayload {
    pub agent_session_id: AgentSessionId,
    pub agent_job_id: AgentJobId,
    pub delivery_through_seq: u64,
}

/// A notification that an agent turn failed with a safe failure summary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnFailedEventPayload {
    pub agent_session_id: AgentSessionId,
    pub agent_job_id: AgentJobId,
    pub delivery_through_seq: u64,
    pub failure: SanitizedFailure,
}

/// A notification that application restart interrupted an in-flight turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnInterruptedEventPayload {
    pub agent_session_id: AgentSessionId,
    pub agent_job_id: AgentJobId,
    pub delivery_through_seq: u64,
}

/// A notification that a missing Codex provider session was rebuilt from transcript history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRebuiltEventPayload {
    pub agent_session_id: AgentSessionId,
    pub agent_job_id: AgentJobId,
    pub delivery_through_seq: u64,
}

/// The complete, closed set of body JSON shapes allowed in the V1 transcript.
///
/// This enum is persisted as `channel_events.body_json`. It deliberately has no
/// catch-all JSON variant: unknown provider output is never canonical history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChannelEventPayload {
    Message(MessageEventPayload),
    MemberJoined(MemberJoinedEventPayload),
    MemberLeft(MemberLeftEventPayload),
    ToolStarted(ToolStartedEventPayload),
    ToolFinished(ToolFinishedEventPayload),
    TurnStarted(TurnStartedEventPayload),
    TurnFinished(TurnFinishedEventPayload),
    TurnFailed(TurnFailedEventPayload),
    TurnInterrupted(TurnInterruptedEventPayload),
    SessionRebuilt(SessionRebuiltEventPayload),
}

impl ChannelEventPayload {
    /// Returns the stable persisted kind for this payload.
    pub const fn event_type(&self) -> ChannelEventType {
        match self {
            Self::Message(_) => ChannelEventType::Message,
            Self::MemberJoined(_) => ChannelEventType::MemberJoined,
            Self::MemberLeft(_) => ChannelEventType::MemberLeft,
            Self::ToolStarted(_) => ChannelEventType::ToolStarted,
            Self::ToolFinished(_) => ChannelEventType::ToolFinished,
            Self::TurnStarted(_) => ChannelEventType::TurnStarted,
            Self::TurnFinished(_) => ChannelEventType::TurnFinished,
            Self::TurnFailed(_) => ChannelEventType::TurnFailed,
            Self::TurnInterrupted(_) => ChannelEventType::TurnInterrupted,
            Self::SessionRebuilt(_) => ChannelEventType::SessionRebuilt,
        }
    }

    /// Returns whether this payload is a completed chat message for Codex context.
    pub const fn is_chat_message(&self) -> bool {
        matches!(self, Self::Message(_))
    }

    /// Returns whether this payload is canonical activity that can wake a delivery.
    ///
    /// Membership activity is deliberately not transcript content, but it is
    /// retained so delivery reconciliation can refresh participant state.
    pub const fn is_delivery_activity(&self) -> bool {
        matches!(
            self,
            Self::Message(_) | Self::MemberJoined(_) | Self::MemberLeft(_)
        )
    }

    /// Validates the compact, typed JSON shape before it is written to SQLite.
    pub fn validate(&self) -> AppResult<()> {
        match self {
            Self::Message(payload) => validate_message_payload(payload),
            Self::MemberJoined(_) | Self::MemberLeft(_) => Ok(()),
            Self::ToolStarted(payload) => {
                validate_compact_tool_text(&payload.tool_name)?;
                validate_compact_tool_text(&payload.label)
            }
            Self::ToolFinished(payload) => {
                validate_compact_tool_text(&payload.tool_name)?;
                validate_compact_tool_text(&payload.label)
            }
            Self::TurnStarted(payload) => validate_delivery_sequence(payload.delivery_through_seq),
            Self::TurnFinished(payload) => validate_delivery_sequence(payload.delivery_through_seq),
            Self::TurnFailed(payload) => {
                validate_delivery_sequence(payload.delivery_through_seq)?;
                payload.failure.validate()
            }
            Self::TurnInterrupted(payload) => {
                validate_delivery_sequence(payload.delivery_through_seq)
            }
            Self::SessionRebuilt(payload) => {
                validate_delivery_sequence(payload.delivery_through_seq)
            }
        }
    }
}

/// One immutable, ordered event in a channel's canonical transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelEvent {
    pub id: ChannelEventId,
    pub channel_id: ChannelId,
    pub seq: u64,
    pub author_type: EventAuthorType,
    pub author_agent_user_id: Option<AgentUserId>,
    #[serde(flatten)]
    pub payload: ChannelEventPayload,
    pub created_at: Timestamp,
}

impl ChannelEvent {
    /// Returns the stable persisted event kind embedded in the typed payload.
    pub const fn event_type(&self) -> ChannelEventType {
        self.payload.event_type()
    }

    /// Validates event authorship and its typed body before durable insertion.
    pub fn validate(&self) -> AppResult<()> {
        if self.seq == 0 {
            return Err(AppError::validation_with_message(
                "The event sequence is invalid.",
            ));
        }

        self.payload.validate()?;

        match &self.payload {
            ChannelEventPayload::Message(payload) => {
                match (self.author_type, self.author_agent_user_id) {
                    (EventAuthorType::LocalUser, None) => Ok(()),
                    (EventAuthorType::AgentUser, Some(_))
                        if payload.addressed_agent_user_ids.is_empty() =>
                    {
                        Ok(())
                    }
                    (EventAuthorType::AgentUser, Some(_)) => {
                        Err(AppError::validation_with_message(
                            "Only local-user messages can address agents.",
                        ))
                    }
                    _ => Err(AppError::validation_with_message(
                        "The event author is invalid for its payload.",
                    )),
                }
            }
            ChannelEventPayload::MemberJoined(_) | ChannelEventPayload::MemberLeft(_)
                if self.author_type == EventAuthorType::System
                    && self.author_agent_user_id.is_none() =>
            {
                Ok(())
            }
            _ if self.author_type == EventAuthorType::System
                && self.author_agent_user_id.is_none() =>
            {
                Ok(())
            }
            _ => Err(AppError::validation_with_message(
                "The event author is invalid for its payload.",
            )),
        }
    }
}

/// The durable Codex context and lifecycle state for one invited agent user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentSession {
    pub id: AgentSessionId,
    pub channel_id: ChannelId,
    pub agent_user_id: AgentUserId,
    #[serde(skip)]
    pub(crate) provider_session_id: Option<String>,
    pub status: AgentSessionStatus,
    /// The last canonical chat message the provider accepted for this session.
    pub last_delivered_message_seq: u64,
    /// The last canonical activity item the provider accepted for this session.
    ///
    /// Unlike the message cursor, this advances for membership-only updates.
    pub last_processed_activity_seq: u64,
    pub last_completed_turn_seq: Option<u64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl AgentSession {
    /// Builds a session only when both durable cursors remain ordered.
    pub fn new(
        id: AgentSessionId,
        channel_id: ChannelId,
        agent_user_id: AgentUserId,
        provider_session_id: Option<String>,
        status: AgentSessionStatus,
        last_delivered_message_seq: u64,
        last_processed_activity_seq: u64,
        last_completed_turn_seq: Option<u64>,
        created_at: Timestamp,
        updated_at: Timestamp,
    ) -> AppResult<Self> {
        let session = Self {
            id,
            channel_id,
            agent_user_id,
            provider_session_id,
            status,
            last_delivered_message_seq,
            last_processed_activity_seq,
            last_completed_turn_seq,
            created_at,
            updated_at,
        };
        session.validate()?;
        Ok(session)
    }

    /// Validates the cursor relationships guaranteed by the durable schema.
    pub fn validate(&self) -> AppResult<()> {
        if self.last_delivered_message_seq > self.last_processed_activity_seq
            || self
                .last_completed_turn_seq
                .is_some_and(|sequence| sequence > self.last_processed_activity_seq)
        {
            return Err(AppError::validation_with_message(
                "The session cursors are invalid.",
            ));
        }

        Ok(())
    }
}

#[derive(Deserialize)]
struct AgentSessionWire {
    id: AgentSessionId,
    channel_id: ChannelId,
    agent_user_id: AgentUserId,
    #[serde(default)]
    provider_session_id: Option<String>,
    status: AgentSessionStatus,
    last_delivered_message_seq: u64,
    last_processed_activity_seq: u64,
    last_completed_turn_seq: Option<u64>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl<'de> Deserialize<'de> for AgentSession {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let wire = AgentSessionWire::deserialize(deserializer)?;
        Self::new(
            wire.id,
            wire.channel_id,
            wire.agent_user_id,
            wire.provider_session_id,
            wire.status,
            wire.last_delivered_message_seq,
            wire.last_processed_activity_seq,
            wire.last_completed_turn_seq,
            wire.created_at,
            wire.updated_at,
        )
        .map_err(de::Error::custom)
    }
}

/// One durable coalesced delivery for an invited agent session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentJob {
    pub id: AgentJobId,
    pub agent_session_id: AgentSessionId,
    /// The latest canonical activity sequence covered by this delivery.
    pub delivery_through_seq: u64,
    /// The coalesced causes represented by this delivery.
    pub delivery_reasons: DeliveryReasons,
    /// The message boundary that is historical bootstrap context for a joined session.
    pub bootstrap_history_through_seq: Option<u64>,
    /// The durable quiet-window deadline after which this delivery may run.
    pub eligible_at: Timestamp,
    pub status: AgentJobStatus,
    pub attempt_count: u32,
    pub failure: Option<SanitizedFailure>,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

impl AgentJob {
    /// Builds one coalesced delivery after validating its durable range rules.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: AgentJobId,
        agent_session_id: AgentSessionId,
        delivery_through_seq: u64,
        delivery_reasons: DeliveryReasons,
        bootstrap_history_through_seq: Option<u64>,
        eligible_at: Timestamp,
        status: AgentJobStatus,
        attempt_count: u32,
        failure: Option<SanitizedFailure>,
        started_at: Option<Timestamp>,
        finished_at: Option<Timestamp>,
        created_at: Timestamp,
    ) -> AppResult<Self> {
        let job = Self {
            id,
            agent_session_id,
            delivery_through_seq,
            delivery_reasons,
            bootstrap_history_through_seq,
            eligible_at,
            status,
            attempt_count,
            failure,
            started_at,
            finished_at,
            created_at,
        };
        job.validate()?;
        Ok(job)
    }

    /// Validates the high-water sequence and joined-history relationship.
    pub fn validate(&self) -> AppResult<()> {
        validate_delivery_sequence(self.delivery_through_seq)?;
        if self
            .bootstrap_history_through_seq
            .is_some_and(|sequence| sequence == 0 || sequence >= self.delivery_through_seq)
            || (self.bootstrap_history_through_seq.is_some()
                && !self.delivery_reasons.contains(DeliveryReason::Joined))
        {
            return Err(AppError::validation_with_message(
                "The delivery range is invalid.",
            ));
        }
        if let Some(failure) = &self.failure {
            failure.validate()?;
        }

        Ok(())
    }
}

#[derive(Deserialize)]
struct AgentJobWire {
    id: AgentJobId,
    agent_session_id: AgentSessionId,
    delivery_through_seq: u64,
    delivery_reasons: DeliveryReasons,
    bootstrap_history_through_seq: Option<u64>,
    eligible_at: Timestamp,
    status: AgentJobStatus,
    attempt_count: u32,
    failure: Option<SanitizedFailure>,
    started_at: Option<Timestamp>,
    finished_at: Option<Timestamp>,
    created_at: Timestamp,
}

impl<'de> Deserialize<'de> for AgentJob {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let wire = AgentJobWire::deserialize(deserializer)?;
        Self::new(
            wire.id,
            wire.agent_session_id,
            wire.delivery_through_seq,
            wire.delivery_reasons,
            wire.bootstrap_history_through_seq,
            wire.eligible_at,
            wire.status,
            wire.attempt_count,
            wire.failure,
            wire.started_at,
            wire.finished_at,
            wire.created_at,
        )
        .map_err(de::Error::custom)
    }
}

/// Provider-neutral immutable input for one coalesced agent delivery.
///
/// This is deliberately an internal Rust value rather than a command DTO. The
/// runtime creates it from durable state immediately before a provider delivery,
/// and adapters receive the rendered prompt through their stdin path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedDelivery {
    pub session_id: AgentSessionId,
    pub channel: PreparedDeliveryChannel,
    pub agent: PreparedDeliveryAgent,
    pub delivery_through_seq: u64,
    pub delivery_reasons: DeliveryReasons,
    pub bootstrap_history_through_seq: Option<u64>,
    pub historical_message_range: PreparedDeliveryMessageRange,
    pub delivered_activity_range: PreparedDeliveryActivityRange,
    /// Earlier chat messages supplied only as non-actionable session history.
    pub historical_messages: Vec<PreparedDeliveryMessage>,
    /// Newly delivered messages and membership changes in canonical sequence order.
    pub delivered_activity: Vec<PreparedDeliveryActivity>,
    pub participant_directory: ParticipantDirectory,
    pub is_direct_message: bool,
    pub requires_visible_reply: bool,
    pub consecutive_agent_message_count: u8,
}

impl PreparedDelivery {
    /// Validates ranges and fixed ceiling state before a provider can receive them.
    pub fn validate(&self) -> AppResult<()> {
        validate_delivery_sequence(self.delivery_through_seq)?;
        self.historical_message_range.validate()?;
        self.delivered_activity_range.validate()?;
        if self.delivered_activity_range.through_sequence != self.delivery_through_seq
            || self.consecutive_agent_message_count > 10
            || (self.bootstrap_history_through_seq.is_some()
                && (!self.delivery_reasons.contains(DeliveryReason::Joined)
                    || self.bootstrap_history_through_seq >= Some(self.delivery_through_seq)))
        {
            return Err(AppError::validation_with_message(
                "The prepared delivery is invalid.",
            ));
        }

        Ok(())
    }
}

/// Durable channel metadata supplied to a provider-neutral prepared delivery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedDeliveryChannel {
    pub id: ChannelId,
    pub name: String,
    pub working_directory: Option<String>,
}

/// Immutable agent-user configuration supplied to a prepared delivery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedDeliveryAgent {
    pub id: AgentUserId,
    pub display_name: String,
    pub model: String,
    pub instructions: String,
}

/// The inclusive range of completed chat messages in one prepared-delivery section.
///
/// Sequence gaps are expected because lifecycle and tool events are excluded
/// from chat-message context. `first_message_seq` and `last_message_seq` are
/// both `None` for an empty range.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreparedDeliveryMessageRange {
    pub after_sequence: u64,
    pub first_message_seq: Option<u64>,
    pub last_message_seq: Option<u64>,
}

impl PreparedDeliveryMessageRange {
    /// Builds a message range after checking its cursor ordering.
    pub fn new(
        after_sequence: u64,
        first_message_seq: Option<u64>,
        last_message_seq: Option<u64>,
    ) -> AppResult<Self> {
        let range = Self {
            after_sequence,
            first_message_seq,
            last_message_seq,
        };
        range.validate()?;
        Ok(range)
    }

    /// Verifies that an empty range has no boundaries and a nonempty range is ordered.
    pub fn validate(&self) -> AppResult<()> {
        match (self.first_message_seq, self.last_message_seq) {
            (None, None) => Ok(()),
            (Some(first), Some(last)) if first > self.after_sequence && first <= last => Ok(()),
            _ => Err(AppError::validation_with_message(
                "The message range is invalid.",
            )),
        }
    }
}

#[derive(Deserialize)]
struct PreparedDeliveryMessageRangeWire {
    after_sequence: u64,
    first_message_seq: Option<u64>,
    last_message_seq: Option<u64>,
}

impl<'de> Deserialize<'de> for PreparedDeliveryMessageRange {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let wire = PreparedDeliveryMessageRangeWire::deserialize(deserializer)?;
        Self::new(
            wire.after_sequence,
            wire.first_message_seq,
            wire.last_message_seq,
        )
        .map_err(de::Error::custom)
    }
}

/// The inclusive canonical activity range covered by a prepared delivery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreparedDeliveryActivityRange {
    pub after_sequence: u64,
    pub through_sequence: u64,
    pub first_activity_seq: Option<u64>,
    pub last_activity_seq: Option<u64>,
}

impl PreparedDeliveryActivityRange {
    /// Builds an activity range after checking high-water and item boundaries.
    pub fn new(
        after_sequence: u64,
        through_sequence: u64,
        first_activity_seq: Option<u64>,
        last_activity_seq: Option<u64>,
    ) -> AppResult<Self> {
        let range = Self {
            after_sequence,
            through_sequence,
            first_activity_seq,
            last_activity_seq,
        };
        range.validate()?;
        Ok(range)
    }

    /// Verifies that an activity range cannot run backwards or beyond its high-water.
    pub fn validate(&self) -> AppResult<()> {
        if self.through_sequence == 0 || self.after_sequence > self.through_sequence {
            return Err(AppError::validation_with_message(
                "The activity range is invalid.",
            ));
        }

        match (self.first_activity_seq, self.last_activity_seq) {
            (None, None) => Ok(()),
            (Some(first), Some(last))
                if first > self.after_sequence
                    && first <= last
                    && last <= self.through_sequence =>
            {
                Ok(())
            }
            _ => Err(AppError::validation_with_message(
                "The activity range is invalid.",
            )),
        }
    }
}

#[derive(Deserialize)]
struct PreparedDeliveryActivityRangeWire {
    after_sequence: u64,
    through_sequence: u64,
    first_activity_seq: Option<u64>,
    last_activity_seq: Option<u64>,
}

impl<'de> Deserialize<'de> for PreparedDeliveryActivityRange {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let wire = PreparedDeliveryActivityRangeWire::deserialize(deserializer)?;
        Self::new(
            wire.after_sequence,
            wire.through_sequence,
            wire.first_activity_seq,
            wire.last_activity_seq,
        )
        .map_err(de::Error::custom)
    }
}

/// One completed canonical chat message quoted in a prepared delivery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedDeliveryMessage {
    pub sequence: u64,
    pub author: PreparedDeliveryMessageAuthor,
    pub text: String,
    pub addressed_agent_user_ids: Vec<AgentUserId>,
}

/// The trusted identity attached to a prepared chat message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreparedDeliveryMessageAuthor {
    LocalUser,
    AgentUser(AgentUserId),
}

/// One newly delivered activity item in canonical sequence order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreparedDeliveryActivity {
    Message(PreparedDeliveryMessage),
    MemberJoined {
        sequence: u64,
        agent_user_id: AgentUserId,
    },
    MemberLeft {
        sequence: u64,
        agent_user_id: AgentUserId,
    },
}

impl PreparedDeliveryActivity {
    /// Returns the canonical channel sequence owned by this activity item.
    pub const fn sequence(&self) -> u64 {
        match self {
            Self::Message(message) => message.sequence,
            Self::MemberJoined { sequence, .. } | Self::MemberLeft { sequence, .. } => *sequence,
        }
    }
}

/// The current public participant directory for a prepared delivery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParticipantDirectory {
    pub version: u64,
    pub participants: Vec<ParticipantDirectoryParticipant>,
}

/// Public, non-sensitive data for one active channel participant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParticipantDirectoryParticipant {
    pub agent_user_id: AgentUserId,
    pub display_name: String,
    pub role_summary: String,
}

/// A safe, finite reason why the fixed Codex availability check is unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodexUnavailableReason {
    NotFound,
    VersionCheckFailed,
    VersionCheckTimedOut,
}

/// Launch-scoped availability of the fixed local Codex installation.
///
/// It intentionally contains no executable path and no raw process output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CodexAvailability {
    Available { version: String },
    Unavailable { reason: CodexUnavailableReason },
}

/// Input direction for a keyset page of canonical channel events.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventPageDirection {
    /// Return older events, starting with the latest event when no cursor is supplied.
    #[default]
    Before,
    /// Return newer events after the supplied sequence cursor.
    After,
}

/// A keyset pagination request. Offset paging is deliberately not represented.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventPageRequest {
    pub cursor: Option<u64>,
    #[serde(default)]
    pub direction: EventPageDirection,
    pub limit: Option<u32>,
}

impl EventPageRequest {
    /// Returns a bounded page size or a safe validation error.
    pub fn page_size(&self) -> AppResult<u32> {
        let page_size = self.limit.unwrap_or(DEFAULT_EVENT_PAGE_SIZE);
        if page_size == 0 || page_size > MAX_EVENT_PAGE_SIZE {
            return Err(AppError::validation_with_message(
                "The event page size is invalid.",
            ));
        }

        if matches!(self.cursor, Some(0)) {
            return Err(AppError::validation_with_message(
                "The event sequence cursor is invalid.",
            ));
        }

        Ok(page_size)
    }
}

/// A page of canonical transcript events with an opaque-by-convention sequence cursor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelEventPage {
    pub events: Vec<ChannelEvent>,
    pub next_cursor: Option<u64>,
    pub has_more: bool,
}

/// Request to create one agent user. The provider is always Codex.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateAgentUserRequest {
    pub display_name: String,
    pub model: String,
    pub role_summary: String,
    pub instructions: String,
}

/// Response returned after an agent user is stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateAgentUserResponse {
    pub agent_user: AgentUserSummary,
}

/// Typed empty input for listing global agent users.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListAgentUsersRequest {}

/// Response containing globally reusable agent users in service-defined stable order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListAgentUsersResponse {
    pub agent_users: Vec<AgentUserSummary>,
}

/// Requests the private instructions for one active agent-user profile.
///
/// This is deliberately separate from the public directory reads. It is used
/// only to prefill the local desktop's focused instructions editor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetAgentUserInstructionsRequest {
    pub agent_user_id: AgentUserId,
}

/// The private persona text shown only in the focused local editor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetAgentUserInstructionsResponse {
    pub instructions: String,
}

/// Replaces one active agent-user profile's private persona instructions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateAgentUserInstructionsRequest {
    pub agent_user_id: AgentUserId,
    pub instructions: String,
}

/// Confirms that the selected agent's private instructions were saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateAgentUserInstructionsResponse {
    pub agent_user_id: AgentUserId,
}

/// Request to remove one agent configuration from active workspace use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteAgentUserRequest {
    pub agent_user_id: AgentUserId,
}

/// Response confirming the agent configuration removed from active use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteAgentUserResponse {
    pub agent_user_id: AgentUserId,
}

/// Request to create a durable channel with an optional Codex working directory
/// and its initial agent participants.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateChannelRequest {
    pub name: String,
    #[serde(default)]
    pub working_directory: Option<String>,
    /// Existing active agent profiles to invite atomically as the channel is created.
    #[serde(default)]
    pub agent_user_ids: Vec<AgentUserId>,
}

/// Response returned after a channel and its initial agent work are persisted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateChannelResponse {
    pub channel: Channel,
    /// Canonical queued work created for the selected initial participants.
    pub initial_jobs: Vec<AgentJob>,
    /// Canonical sessions created for the selected initial participants.
    pub initial_sessions: Vec<AgentSession>,
}

/// Request to permanently remove one workspace channel and its durable contents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteChannelRequest {
    pub channel_id: ChannelId,
}

/// Response confirming the workspace channel that was permanently removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteChannelResponse {
    pub channel_id: ChannelId,
}

/// Request to create or reopen one durable direct message with an agent user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateDirectMessageRequest {
    pub agent_user_id: AgentUserId,
    #[serde(default)]
    pub working_directory: Option<String>,
}

/// Response containing the agent's unique direct-message conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateDirectMessageResponse {
    pub direct_message: DirectMessageSummary,
}

/// Request to replace the optional Codex working directory of one direct message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetDirectMessageWorkingDirectoryRequest {
    pub channel_id: ChannelId,
    #[serde(default)]
    pub working_directory: Option<String>,
}

/// Response containing the direct-message channel after its context changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetDirectMessageWorkingDirectoryResponse {
    pub channel: Channel,
}

/// Typed empty input for listing channels and their member summaries.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListChannelsRequest {}

/// Response containing channels and invited-agent summaries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListChannelsResponse {
    pub channels: Vec<ChannelSummary>,
    pub direct_messages: Vec<DirectMessageSummary>,
}

/// Request to invite one reusable agent user to one existing channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteAgentToChannelRequest {
    pub channel_id: ChannelId,
    pub agent_user_id: AgentUserId,
}

/// Response from the atomic membership and idle-session creation workflow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteAgentToChannelResponse {
    pub member: ChannelMember,
    pub session: AgentSession,
}

/// Request to list canonical events by their durable sequence rather than an offset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListChannelEventsRequest {
    pub channel_id: ChannelId,
    pub page: EventPageRequest,
}

/// Response containing one canonical event page plus active and historical identities.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListChannelEventsResponse {
    pub page: ChannelEventPage,
    /// Current active participants, including session state for UI controls.
    pub members: Vec<ChannelMemberSummary>,
    /// Immutable public identities for all agents ever invited to this channel.
    ///
    /// This directory is distinct from current participants: it lets a
    /// transcript retain former authors' labels and resolved-address rendering
    /// after an agent profile has been deactivated.
    pub historical_agent_users: Vec<AgentUserSummary>,
}

/// Device-scoped unread-message lookup after the frontend's last read sequence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetChannelUnreadCountRequest {
    pub channel_id: ChannelId,
    #[serde(default)]
    pub after_seq: u64,
}

/// Number of agent-authored messages after a device's last read sequence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetChannelUnreadCountResponse {
    pub unread_count: u64,
}

/// Request to persist one local-user message and its resolved address metadata.
///
/// Addressing determines an agent's reply obligation; it never narrows the
/// channel-wide delivery recipient snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostChannelMessageRequest {
    pub channel_id: ChannelId,
    pub text: String,
    pub addressed_agent_user_ids: Vec<AgentUserId>,
}

/// Response from the atomic message-and-jobs transaction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostChannelMessageResponse {
    pub event: ChannelEvent,
    pub jobs: Vec<AgentJob>,
}

/// Request to interrupt the currently active automatic agent work in one channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopChannelAgentsRequest {
    pub channel_id: ChannelId,
}

/// Response confirming that the current automatic agent work was interrupted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopChannelAgentsResponse {}

/// Request for a session identified by its channel and invited agent user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetAgentSessionRequest {
    pub channel_id: ChannelId,
    pub agent_user_id: AgentUserId,
}

/// Response containing the requested durable session state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetAgentSessionResponse {
    pub session: AgentSession,
}

/// Request to retry one failed or interrupted job deliberately.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryAgentJobRequest {
    pub job_id: AgentJobId,
}

/// Response containing the updated queued job and its session state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryAgentJobResponse {
    pub job: AgentJob,
    pub session: AgentSession,
}

/// Typed empty input for reading the current Codex availability state.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetCodexAvailabilityRequest {}

/// Response containing the current launch-scoped Codex availability state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetCodexAvailabilityResponse {
    pub availability: CodexAvailability,
}

/// Typed empty input for rerunning the fixed Codex availability check.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecheckCodexAvailabilityRequest {}

/// Identifies the durable record bound to a delete-confirmation diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeleteConfirmationTarget {
    Agent,
    Channel,
}

/// Marks the frontend lifecycle stage captured for delete-dialog troubleshooting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeleteConfirmationDiagnosticStage {
    ContextMenuOpened,
    ContextMenuItemPointerDown,
    ContextMenuDismissedByPointer,
    ContextMenuDismissedByFocus,
    ContextActionSelected,
    RouteOpening,
    RouteRejectedMissingTarget,
    DialogEffect,
    DialogOpened,
    DialogShowFailed,
    RouteClosing,
    NativeClosed,
}

/// Development-only frontend diagnostic for a delete-confirmation lifecycle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogDeleteConfirmationDiagnosticRequest {
    pub target: DeleteConfirmationTarget,
    pub target_id: String,
    pub stage: DeleteConfirmationDiagnosticStage,
    pub dialog_open: bool,
}

/// Response containing the availability state after the recheck.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecheckCodexAvailabilityResponse {
    pub availability: CodexAvailability,
}

/// A stable error category returned to the Tauri frontend boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AppErrorCode {
    Validation,
    NotFound,
    Conflict,
    Unavailable,
    Internal,
}

/// A deliberately small frontend-safe error.
///
/// Its message can only be an application-owned static string, so SQLite,
/// filesystem, process, and provider diagnostic details cannot be serialized by
/// converting their errors directly to this type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct AppError {
    pub code: AppErrorCode,
    pub message: &'static str,
}

/// The application result used by command, repository, and service boundaries.
pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    /// Returns a generic safe validation error.
    pub const fn validation() -> Self {
        Self::validation_with_message("The request contains invalid data.")
    }

    /// Returns a safe static validation error for a known application rule.
    pub const fn validation_with_message(message: &'static str) -> Self {
        Self {
            code: AppErrorCode::Validation,
            message,
        }
    }

    /// Returns a safe not-found error without exposing database details.
    pub const fn not_found() -> Self {
        Self {
            code: AppErrorCode::NotFound,
            message: "The requested resource was not found.",
        }
    }

    /// Returns a safe conflict error without exposing constraint details.
    pub const fn conflict() -> Self {
        Self {
            code: AppErrorCode::Conflict,
            message: "The requested change conflicts with existing data.",
        }
    }

    /// Returns a safe unavailable error for a disabled mutable/dispatch operation.
    pub const fn unavailable() -> Self {
        Self {
            code: AppErrorCode::Unavailable,
            message: "Codex is currently unavailable.",
        }
    }

    /// Returns a safe internal error without exposing implementation diagnostics.
    pub const fn internal() -> Self {
        Self {
            code: AppErrorCode::Internal,
            message: "An unexpected application error occurred.",
        }
    }

    /// Identifies a durable backlog that cannot be rendered into a bounded provider prompt.
    pub const fn prepared_turn_context_limit() -> Self {
        Self::validation_with_message("The pending agent context exceeded safety limits.")
    }

    /// Returns a safe, actionable error when local durable storage cannot start.
    pub const fn database_initialization() -> Self {
        Self {
            code: AppErrorCode::Internal,
            message: "Swack could not initialize its local database. Check that application storage is available and try again.",
        }
    }

    /// Maps expected SQLite constraint classes to stable application errors.
    pub fn from_database_error(error: &(dyn DatabaseError + 'static)) -> Self {
        if error.is_unique_violation() {
            Self::conflict()
        } else if error.is_foreign_key_violation() {
            Self::not_found()
        } else if error.is_check_violation() || matches!(error.kind(), ErrorKind::NotNullViolation)
        {
            Self::validation()
        } else {
            Self::internal()
        }
    }

    /// Converts SQLx errors without ever carrying their diagnostics to the frontend.
    pub fn from_sqlx_error(error: &sqlx::Error) -> Self {
        match error {
            sqlx::Error::RowNotFound => Self::not_found(),
            _ => error
                .as_database_error()
                .map_or_else(Self::internal, Self::from_database_error),
        }
    }
}

impl From<sqlx::Error> for AppError {
    fn from(error: sqlx::Error) -> Self {
        Self::from_sqlx_error(&error)
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message)
    }
}

impl std::error::Error for AppError {}

fn validate_message_payload(payload: &MessageEventPayload) -> AppResult<()> {
    if payload.text.trim().is_empty() || payload.text.len() > MAX_MESSAGE_TEXT_LENGTH {
        return Err(AppError::validation_with_message(
            "The message text is invalid.",
        ));
    }

    if payload.addressed_agent_user_ids.len() > MAX_MESSAGE_ADDRESSEES {
        return Err(AppError::validation_with_message(
            "Too many addressed agents were requested.",
        ));
    }

    let unique_addressed_agent_count = payload
        .addressed_agent_user_ids
        .iter()
        .copied()
        .collect::<HashSet<_>>()
        .len();
    if unique_addressed_agent_count != payload.addressed_agent_user_ids.len() {
        return Err(AppError::validation_with_message(
            "Addressed agents must be unique.",
        ));
    }

    Ok(())
}

fn validate_compact_tool_text(value: &str) -> AppResult<()> {
    if value.trim().is_empty()
        || value.len() > MAX_COMPACT_TOOL_TEXT_LENGTH
        || value.chars().any(char::is_control)
    {
        return Err(AppError::validation_with_message(
            "The compact tool event is invalid.",
        ));
    }

    Ok(())
}

fn validate_delivery_sequence(sequence: u64) -> AppResult<()> {
    if sequence == 0 {
        Err(AppError::validation_with_message(
            "The delivery sequence is invalid.",
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{error::Error, fmt};

    use chrono::TimeZone;

    use super::*;

    #[test]
    fn timestamps_enforce_the_v1_persistence_range_without_changing_frontend_serde() {
        let supported_timestamp =
            Timestamp::try_from(Utc.with_ymd_and_hms(2026, 7, 19, 0, 0, 0).single().unwrap())
                .expect("a four-digit UTC year should be persistable");
        assert_eq!(
            serde_json::to_string(&supported_timestamp).unwrap(),
            "\"2026-07-19T00:00:00Z\""
        );

        for boundary_year in [MIN_PERSISTED_TIMESTAMP_YEAR, MAX_PERSISTED_TIMESTAMP_YEAR] {
            Timestamp::try_from(
                Utc.with_ymd_and_hms(boundary_year, 1, 1, 0, 0, 0)
                    .single()
                    .unwrap(),
            )
            .expect("both V1 persistence-range boundaries should be accepted");
        }

        for extended_timestamp in [
            Utc.with_ymd_and_hms(-1, 1, 1, 0, 0, 0).single().unwrap(),
            Utc.with_ymd_and_hms(10_000, 1, 1, 0, 0, 0)
                .single()
                .unwrap(),
        ] {
            assert_eq!(
                Timestamp::try_from(extended_timestamp).unwrap_err(),
                AppError::validation_with_message(
                    "The timestamp is outside the supported persistence range."
                )
            );
        }
    }

    #[test]
    fn v1_enum_wire_values_are_stable() {
        assert_eq!(
            serde_json::to_string(&EventAuthorType::LocalUser).unwrap(),
            "\"local_user\""
        );
        assert_eq!(
            serde_json::to_string(&EventAuthorType::AgentUser).unwrap(),
            "\"agent_user\""
        );
        assert_eq!(
            serde_json::to_string(&EventAuthorType::System).unwrap(),
            "\"system\""
        );
        assert_eq!(
            serde_json::to_string(&Provider::Codex).unwrap(),
            "\"codex\""
        );

        let event_types = [
            (ChannelEventType::Message, "message"),
            (ChannelEventType::MemberJoined, "member_joined"),
            (ChannelEventType::MemberLeft, "member_left"),
            (ChannelEventType::ToolStarted, "tool_started"),
            (ChannelEventType::ToolFinished, "tool_finished"),
            (ChannelEventType::TurnStarted, "turn_started"),
            (ChannelEventType::TurnFinished, "turn_finished"),
            (ChannelEventType::TurnFailed, "turn_failed"),
            (ChannelEventType::TurnInterrupted, "turn_interrupted"),
            (ChannelEventType::SessionRebuilt, "session_rebuilt"),
        ];
        for (event_type, wire_value) in event_types {
            assert_eq!(
                serde_json::to_string(&event_type).unwrap(),
                format!("\"{wire_value}\"")
            );
        }

        let session_statuses = [
            (AgentSessionStatus::Idle, "idle"),
            (AgentSessionStatus::Queued, "queued"),
            (AgentSessionStatus::Starting, "starting"),
            (AgentSessionStatus::Running, "running"),
            (AgentSessionStatus::Failed, "failed"),
            (AgentSessionStatus::NeedsRebuild, "needs_rebuild"),
        ];
        for (status, wire_value) in session_statuses {
            assert_eq!(
                serde_json::to_string(&status).unwrap(),
                format!("\"{wire_value}\"")
            );
        }

        let job_statuses = [
            (AgentJobStatus::Queued, "queued"),
            (AgentJobStatus::Starting, "starting"),
            (AgentJobStatus::Running, "running"),
            (AgentJobStatus::Completed, "completed"),
            (AgentJobStatus::Interrupted, "interrupted"),
            (AgentJobStatus::Failed, "failed"),
        ];
        for (status, wire_value) in job_statuses {
            assert_eq!(
                serde_json::to_string(&status).unwrap(),
                format!("\"{wire_value}\"")
            );
        }

        assert_eq!(
            serde_json::to_value(CodexAvailability::Available {
                version: "codex-cli 1.2.3".to_owned(),
            })
            .unwrap(),
            serde_json::json!({
                "state": "available",
                "version": "codex-cli 1.2.3"
            })
        );
        assert_eq!(
            serde_json::to_value(CodexAvailability::Unavailable {
                reason: CodexUnavailableReason::VersionCheckTimedOut,
            })
            .unwrap(),
            serde_json::json!({
                "state": "unavailable",
                "reason": "version_check_timed_out"
            })
        );
    }

    #[test]
    fn coalesced_delivery_reasons_are_closed_canonical_and_duplicate_free() {
        let reasons = DeliveryReasons::new([DeliveryReason::Joined, DeliveryReason::Messages])
            .expect("distinct known reasons should form a delivery set");
        assert_eq!(
            serde_json::to_value(&reasons).unwrap(),
            serde_json::json!(["messages", "joined"])
        );
        assert!(reasons.contains(DeliveryReason::Messages));
        assert!(reasons.contains(DeliveryReason::Joined));
        assert!(!reasons.contains(DeliveryReason::MembershipChanged));

        for invalid_reasons in [
            serde_json::json!([]),
            serde_json::json!(["messages", "messages"]),
            serde_json::json!(["messages", "unknown_reason"]),
        ] {
            assert!(serde_json::from_value::<DeliveryReasons>(invalid_reasons).is_err());
        }
    }

    #[test]
    fn delivery_models_reject_invalid_cursor_and_range_states() {
        let timestamp = Timestamp::now().unwrap();
        let reasons = DeliveryReasons::single(DeliveryReason::Messages);
        assert!(AgentSession::new(
            AgentSessionId::new(),
            ChannelId::new(),
            AgentUserId::new(),
            None,
            AgentSessionStatus::Idle,
            2,
            1,
            None,
            timestamp.clone(),
            timestamp.clone(),
        )
        .is_err());
        let valid_session = AgentSession::new(
            AgentSessionId::new(),
            ChannelId::new(),
            AgentUserId::new(),
            Some("private-provider-session".to_owned()),
            AgentSessionStatus::Idle,
            2,
            3,
            Some(3),
            timestamp.clone(),
            timestamp.clone(),
        )
        .expect("ordered cursors should form a valid session");
        let decoded_session =
            serde_json::from_value::<AgentSession>(serde_json::to_value(&valid_session).unwrap())
                .expect("the non-serialized provider ID should default on a DTO round trip");
        assert_eq!(decoded_session.provider_session_id, None);
        assert_eq!(decoded_session.last_processed_activity_seq, 3);
        assert!(AgentJob::new(
            AgentJobId::new(),
            AgentSessionId::new(),
            3,
            reasons,
            Some(2),
            timestamp.clone(),
            AgentJobStatus::Queued,
            0,
            None,
            None,
            None,
            timestamp.clone(),
        )
        .is_err());
        assert!(PreparedDeliveryMessageRange::new(4, Some(4), Some(5)).is_err());
        assert!(PreparedDeliveryActivityRange::new(4, 3, None, None).is_err());

        let session_json = serde_json::json!({
            "id": AgentSessionId::new(),
            "channel_id": ChannelId::new(),
            "agent_user_id": AgentUserId::new(),
            "provider_session_id": null,
            "status": "idle",
            "last_delivered_message_seq": 4,
            "last_processed_activity_seq": 3,
            "last_completed_turn_seq": null,
            "created_at": timestamp,
            "updated_at": timestamp,
        });
        assert!(serde_json::from_value::<AgentSession>(session_json).is_err());

        assert!(
            serde_json::from_value::<PreparedDeliveryActivityRange>(serde_json::json!({
                "after_sequence": 1,
                "through_sequence": 4,
                "first_activity_seq": 3,
                "last_activity_seq": 5,
            }))
            .is_err()
        );
    }

    #[test]
    fn event_page_requests_use_the_documented_default_and_maximum_sizes() {
        assert_eq!(
            EventPageRequest::default().page_size().unwrap(),
            DEFAULT_EVENT_PAGE_SIZE
        );
        assert_eq!(
            EventPageRequest {
                cursor: Some(1),
                direction: EventPageDirection::After,
                limit: Some(MAX_EVENT_PAGE_SIZE),
            }
            .page_size()
            .unwrap(),
            MAX_EVENT_PAGE_SIZE
        );

        for invalid_request in [
            EventPageRequest {
                cursor: None,
                direction: EventPageDirection::Before,
                limit: Some(0),
            },
            EventPageRequest {
                cursor: None,
                direction: EventPageDirection::Before,
                limit: Some(MAX_EVENT_PAGE_SIZE + 1),
            },
        ] {
            assert_eq!(
                invalid_request.page_size().unwrap_err(),
                AppError::validation_with_message("The event page size is invalid.")
            );
        }
        assert_eq!(
            EventPageRequest {
                cursor: Some(0),
                direction: EventPageDirection::Before,
                limit: None,
            }
            .page_size()
            .unwrap_err(),
            AppError::validation_with_message("The event sequence cursor is invalid.")
        );
    }

    #[test]
    fn event_payloads_are_typed_and_validate_their_safe_shapes() {
        let duplicate_addressee = AgentUserId::new();
        let payload = ChannelEventPayload::Message(MessageEventPayload {
            text: "Please review this change".to_owned(),
            addressed_agent_user_ids: vec![duplicate_addressee, duplicate_addressee],
        });

        assert_eq!(payload.event_type(), ChannelEventType::Message);
        assert!(payload.is_chat_message());
        assert_eq!(
            payload.validate().unwrap_err().code,
            AppErrorCode::Validation
        );

        let failure = SanitizedFailure::new(AgentFailureCode::ProcessFailed);
        assert_eq!(
            serde_json::to_value(&failure).unwrap(),
            serde_json::json!({
                "code": "process_failed",
                "message": "Codex could not complete the turn."
            })
        );

        let decoded_failure = serde_json::from_value::<SanitizedFailure>(serde_json::json!({
            "code": "process_failed",
            "message": "provider stderr must not reach the UI"
        }));
        let error = decoded_failure.unwrap_err().to_string();
        assert_eq!(error, "The failure payload is invalid.");
        assert!(!error.contains("provider stderr"));

        let decoded_failure = serde_json::from_value::<SanitizedFailure>(serde_json::json!({
            "code": "process_failed",
            "message": "Codex could not complete the turn."
        }))
        .unwrap();
        assert_eq!(decoded_failure, failure);
    }

    #[test]
    fn channel_activity_shapes_round_trip_and_keep_membership_out_of_transcript_content() {
        let channel_id = ChannelId::new();
        let member_id = AgentUserId::new();
        let timestamp = Timestamp::now().unwrap();
        let events = [
            ChannelEvent {
                id: ChannelEventId::new(),
                channel_id,
                seq: 1,
                author_type: EventAuthorType::LocalUser,
                author_agent_user_id: None,
                payload: ChannelEventPayload::Message(MessageEventPayload {
                    text: "Please review this change".to_owned(),
                    addressed_agent_user_ids: vec![member_id],
                }),
                created_at: timestamp.clone(),
            },
            ChannelEvent {
                id: ChannelEventId::new(),
                channel_id,
                seq: 2,
                author_type: EventAuthorType::System,
                author_agent_user_id: None,
                payload: ChannelEventPayload::MemberJoined(MemberJoinedEventPayload {
                    agent_user_id: member_id,
                }),
                created_at: timestamp.clone(),
            },
            ChannelEvent {
                id: ChannelEventId::new(),
                channel_id,
                seq: 3,
                author_type: EventAuthorType::System,
                author_agent_user_id: None,
                payload: ChannelEventPayload::MemberLeft(MemberLeftEventPayload {
                    agent_user_id: member_id,
                }),
                created_at: timestamp,
            },
        ];

        for event in &events {
            event.validate().unwrap();
            let serialized = serde_json::to_value(event).unwrap();
            assert_eq!(
                serde_json::from_value::<ChannelEvent>(serialized).unwrap(),
                event.clone()
            );
            assert!(event.payload.is_delivery_activity());
        }

        assert!(events[0].payload.is_chat_message());
        assert!(!events[1].payload.is_chat_message());
        assert!(!events[2].payload.is_chat_message());
    }

    #[test]
    fn stale_message_target_metadata_and_invalid_membership_shapes_are_rejected() {
        let member_id = AgentUserId::new();
        assert!(
            serde_json::from_value::<ChannelEventPayload>(serde_json::json!({
                "type": "message",
                "text": "Please review this change",
                "target_agent_user_ids": [member_id],
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<ChannelEventPayload>(serde_json::json!({
                "type": "member_joined",
                "agent_user_id": member_id,
                "unexpected": true,
            }))
            .is_err()
        );

        let invalid_author = ChannelEvent {
            id: ChannelEventId::new(),
            channel_id: ChannelId::new(),
            seq: 1,
            author_type: EventAuthorType::LocalUser,
            author_agent_user_id: None,
            payload: ChannelEventPayload::MemberJoined(MemberJoinedEventPayload {
                agent_user_id: member_id,
            }),
            created_at: Timestamp::now().unwrap(),
        };
        assert_eq!(
            invalid_author.validate().unwrap_err(),
            AppError::validation_with_message("The event author is invalid for its payload.")
        );
    }

    #[test]
    fn canonical_events_serialize_the_payload_kind_without_untyped_body_json() {
        let channel_event = ChannelEvent {
            id: ChannelEventId::new(),
            channel_id: ChannelId::new(),
            seq: 1,
            author_type: EventAuthorType::LocalUser,
            author_agent_user_id: None,
            payload: ChannelEventPayload::Message(MessageEventPayload {
                text: "Please review this change".to_owned(),
                addressed_agent_user_ids: vec![AgentUserId::new()],
            }),
            created_at: Timestamp::now().unwrap(),
        };

        channel_event.validate().unwrap();
        let serialized = serde_json::to_value(&channel_event).unwrap();
        assert_eq!(serialized["type"], "message");
        assert_eq!(serialized["text"], "Please review this change");
        assert!(serialized.get("body").is_none());
        assert_eq!(
            serde_json::from_value::<ChannelEvent>(serialized).unwrap(),
            channel_event
        );
    }

    #[test]
    fn agent_authored_messages_cannot_address_agents() {
        let channel_event = ChannelEvent {
            id: ChannelEventId::new(),
            channel_id: ChannelId::new(),
            seq: 1,
            author_type: EventAuthorType::AgentUser,
            author_agent_user_id: Some(AgentUserId::new()),
            payload: ChannelEventPayload::Message(MessageEventPayload {
                text: "Please review this change".to_owned(),
                addressed_agent_user_ids: vec![AgentUserId::new()],
            }),
            created_at: Timestamp::now().unwrap(),
        };

        assert_eq!(
            channel_event.validate().unwrap_err(),
            AppError::validation_with_message("Only local-user messages can address agents.")
        );
    }

    #[test]
    fn sqlite_constraint_mapping_returns_safe_stable_errors() {
        assert_eq!(
            AppError::from_database_error(&FakeDatabaseError::new(FakeConstraint::Unique)),
            AppError::conflict()
        );
        assert_eq!(
            AppError::from_database_error(&FakeDatabaseError::new(FakeConstraint::ForeignKey)),
            AppError::not_found()
        );
        assert_eq!(
            AppError::from_database_error(&FakeDatabaseError::new(FakeConstraint::Check)),
            AppError::validation()
        );
        assert_eq!(
            AppError::from_database_error(&FakeDatabaseError::new(FakeConstraint::NotNull)),
            AppError::validation()
        );

        let internal =
            AppError::from_database_error(&FakeDatabaseError::new(FakeConstraint::Other));
        assert_eq!(internal, AppError::internal());
        assert!(!serde_json::to_string(&internal)
            .unwrap()
            .contains("sensitive SQLite diagnostic"));

        let error = AppError::from_sqlx_error(&sqlx::Error::RowNotFound);
        assert_eq!(error, AppError::not_found());
        assert_eq!(
            serde_json::to_value(error).unwrap(),
            serde_json::json!({
                "code": "not_found",
                "message": "The requested resource was not found."
            })
        );
    }

    #[derive(Clone, Copy, Debug)]
    enum FakeConstraint {
        Unique,
        ForeignKey,
        Check,
        NotNull,
        Other,
    }

    #[derive(Debug)]
    struct FakeDatabaseError {
        constraint: FakeConstraint,
    }

    impl FakeDatabaseError {
        fn new(constraint: FakeConstraint) -> Self {
            Self { constraint }
        }
    }

    impl fmt::Display for FakeDatabaseError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("sensitive SQLite diagnostic")
        }
    }

    impl Error for FakeDatabaseError {}

    impl DatabaseError for FakeDatabaseError {
        fn message(&self) -> &str {
            "sensitive SQLite diagnostic"
        }

        fn as_error(&self) -> &(dyn Error + Send + Sync + 'static) {
            self
        }

        fn as_error_mut(&mut self) -> &mut (dyn Error + Send + Sync + 'static) {
            self
        }

        fn into_error(self: Box<Self>) -> Box<dyn Error + Send + Sync + 'static> {
            self
        }

        fn kind(&self) -> ErrorKind {
            match self.constraint {
                FakeConstraint::Unique => ErrorKind::UniqueViolation,
                FakeConstraint::ForeignKey => ErrorKind::ForeignKeyViolation,
                FakeConstraint::Check => ErrorKind::CheckViolation,
                FakeConstraint::NotNull => ErrorKind::NotNullViolation,
                FakeConstraint::Other => ErrorKind::Other,
            }
        }
    }
}
