//! Post-commit Tauri event emission for durable state and transient agent output.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Runtime};

use crate::domain::{AgentJob, AgentSession, AgentSessionId, ChannelEvent, ChannelId};

/// The complete set of backend-to-frontend event names.
///
/// Keeping names here prevents services from inventing ad-hoc string literals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrontendEventName {
    ChannelEventCreated,
    AgentJobUpdated,
    AgentOutput,
    AgentSessionUpdated,
}

impl FrontendEventName {
    /// Returns the stable Tauri event name used at the frontend boundary.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ChannelEventCreated => "channel-event-created",
            Self::AgentJobUpdated => "agent-job-updated",
            Self::AgentOutput => "agent-output",
            Self::AgentSessionUpdated => "agent-session-updated",
        }
    }
}

/// Durable event emitted after a canonical channel event has committed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelEventCreatedEvent {
    pub event: ChannelEvent,
}

/// Durable event emitted after an agent job state transition has committed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentJobUpdatedEvent {
    /// Identifies the channel containing the job's agent session for frontend routing.
    pub channel_id: ChannelId,
    pub job: AgentJob,
}

/// Transient text delta emitted while Codex is running an agent turn.
///
/// This payload is intentionally not a [`ChannelEvent`]. It is never written
/// to SQLite and must never be replayed as transcript history after a restart
/// or listener reconnect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentOutputEvent {
    pub channel_id: ChannelId,
    pub agent_session_id: AgentSessionId,
    pub delta: String,
}

/// Durable event emitted after an agent session state transition has committed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSessionUpdatedEvent {
    pub session: AgentSession,
}

/// The local outcome of a best-effort frontend event emission.
///
/// This receipt is observability only. In particular, a [`Self::Dropped`]
/// receipt after a durable transaction commits must not make its command fail,
/// cause its transaction to be retried, or change the durable result returned
/// to the caller. An [`Self::Emitted`] receipt only means Tauri accepted the
/// event for delivery; listeners still reload canonical state after a reconnect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use = "event-emission outcomes are telemetry only; they must not change a committed operation's result"]
pub enum FrontendEventEmission {
    /// Tauri accepted the event for frontend delivery.
    Emitted,
    /// Tauri could not accept the event, so the notification was dropped.
    Dropped,
}

/// Emits committed durable-state notifications to frontend listeners.
///
/// Services depend on this narrow interface rather than on Tauri directly so
/// their transaction boundaries can be tested with an in-process recorder.
/// Implementations must treat delivery as best effort: a dropped notification
/// is observable but can never invalidate an already committed SQLite write.
pub trait FrontendEventEmitter: Send + Sync {
    /// Emits one canonical channel event that has already committed.
    fn emit_channel_event_created(
        &self,
        payload: ChannelEventCreatedEvent,
    ) -> FrontendEventEmission;

    /// Emits one agent-job state that has already committed.
    fn emit_agent_job_updated(&self, payload: AgentJobUpdatedEvent) -> FrontendEventEmission;

    /// Emits a non-durable text delta while a running agent turn produces it.
    ///
    /// Implementations that only observe durable state can retain the default
    /// dropped receipt. Runtime-owned emitters override this to forward the
    /// value without inserting it into the canonical transcript.
    fn emit_agent_output(&self, _payload: AgentOutputEvent) -> FrontendEventEmission {
        FrontendEventEmission::Dropped
    }

    /// Emits one agent-session state that has already committed.
    fn emit_agent_session_updated(
        &self,
        payload: AgentSessionUpdatedEvent,
    ) -> FrontendEventEmission;
}

impl<R: Runtime> FrontendEventEmitter for AppHandle<R> {
    fn emit_channel_event_created(
        &self,
        payload: ChannelEventCreatedEvent,
    ) -> FrontendEventEmission {
        emit_channel_event_created_after_commit(self, payload)
    }

    fn emit_agent_job_updated(&self, payload: AgentJobUpdatedEvent) -> FrontendEventEmission {
        emit_agent_job_updated_after_commit(self, payload)
    }

    fn emit_agent_output(&self, payload: AgentOutputEvent) -> FrontendEventEmission {
        emit_agent_output(self, payload)
    }

    fn emit_agent_session_updated(
        &self,
        payload: AgentSessionUpdatedEvent,
    ) -> FrontendEventEmission {
        emit_agent_session_updated_after_commit(self, payload)
    }
}

impl FrontendEventEmission {
    /// Returns whether Tauri accepted this event for frontend delivery.
    pub const fn was_emitted(self) -> bool {
        matches!(self, Self::Emitted)
    }
}

/// Emits a newly committed canonical event to frontend listeners.
///
/// Call this only after the transaction that persisted `event` commits. A
/// frontend that misses it reloads the canonical transcript from SQLite. A
/// failed emission is logged without the payload and cannot change the result
/// of the committed operation.
pub fn emit_channel_event_created_after_commit<R: Runtime>(
    app: &AppHandle<R>,
    payload: ChannelEventCreatedEvent,
) -> FrontendEventEmission {
    record_event_emission(
        FrontendEventName::ChannelEventCreated,
        app.emit(FrontendEventName::ChannelEventCreated.as_str(), payload),
    )
}

/// Emits a newly committed agent-job state to frontend listeners.
///
/// Call this only after the job transition's database transaction commits. A
/// failed emission is logged without the payload and cannot change the result
/// of the committed operation.
pub fn emit_agent_job_updated_after_commit<R: Runtime>(
    app: &AppHandle<R>,
    payload: AgentJobUpdatedEvent,
) -> FrontendEventEmission {
    record_event_emission(
        FrontendEventName::AgentJobUpdated,
        app.emit(FrontendEventName::AgentJobUpdated.as_str(), payload),
    )
}

/// Emits a live Codex text delta without persisting or replaying it.
///
/// A failed emission is logged without the payload, then the delta is dropped.
/// It must not be retried by persisting it or exposed as a command failure.
pub fn emit_agent_output<R: Runtime>(
    app: &AppHandle<R>,
    payload: AgentOutputEvent,
) -> FrontendEventEmission {
    record_event_emission(
        FrontendEventName::AgentOutput,
        app.emit(FrontendEventName::AgentOutput.as_str(), payload),
    )
}

/// Emits a newly committed agent-session state to frontend listeners.
///
/// Call this only after the session transition's database transaction commits.
/// A failed emission is logged without the payload and cannot change the result
/// of the committed operation.
pub fn emit_agent_session_updated_after_commit<R: Runtime>(
    app: &AppHandle<R>,
    payload: AgentSessionUpdatedEvent,
) -> FrontendEventEmission {
    record_event_emission(
        FrontendEventName::AgentSessionUpdated,
        app.emit(FrontendEventName::AgentSessionUpdated.as_str(), payload),
    )
}

/// Converts a Tauri emission result into a non-fatal delivery receipt.
///
/// The log intentionally includes only the stable event name: event payloads
/// can contain room messages or provider text and must not reach diagnostics.
fn record_event_emission<E>(
    event_name: FrontendEventName,
    emission: Result<(), E>,
) -> FrontendEventEmission {
    match emission {
        Ok(()) => FrontendEventEmission::Emitted,
        Err(_) => {
            tracing::warn!(
                event_name = event_name.as_str(),
                "Frontend event emission failed; notification was dropped"
            );
            FrontendEventEmission::Dropped
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};
    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::domain::{
        AgentJobId, AgentJobStatus, AgentSessionStatus, ChannelEventId, ChannelEventPayload,
        DeliveryReason, DeliveryReasons, EventAuthorType, MessageEventPayload, Timestamp,
    };

    #[test]
    fn event_names_have_one_stable_source_of_truth() {
        assert_eq!(
            [
                FrontendEventName::ChannelEventCreated.as_str(),
                FrontendEventName::AgentJobUpdated.as_str(),
                FrontendEventName::AgentOutput.as_str(),
                FrontendEventName::AgentSessionUpdated.as_str(),
            ],
            [
                "channel-event-created",
                "agent-job-updated",
                "agent-output",
                "agent-session-updated",
            ]
        );
    }

    #[test]
    fn emission_failures_are_non_fatal_and_observable_without_payload_logging() {
        let outcome = std::panic::catch_unwind(|| {
            record_event_emission(
                FrontendEventName::ChannelEventCreated,
                Err(SimulatedEmissionFailure),
            )
        });

        assert_eq!(outcome.unwrap(), FrontendEventEmission::Dropped);
        assert!(!FrontendEventEmission::Dropped.was_emitted());
        assert!(FrontendEventEmission::Emitted.was_emitted());
    }

    #[test]
    fn event_envelopes_serialize_only_typed_known_fields() {
        let timestamp = timestamp();
        let channel_id = ChannelId::from_uuid(uuid(1));
        let session_id = AgentSessionId::from_uuid(uuid(2));
        let job_id = AgentJobId::from_uuid(uuid(3));
        let channel_event = ChannelEvent {
            id: ChannelEventId::from_uuid(uuid(4)),
            channel_id,
            seq: 7,
            author_type: EventAuthorType::LocalUser,
            author_agent_user_id: None,
            payload: ChannelEventPayload::Message(MessageEventPayload {
                text: "Please investigate this failure.".to_owned(),
                addressed_agent_user_ids: vec![],
            }),
            created_at: timestamp.clone(),
        };
        let job = AgentJob {
            id: job_id,
            agent_session_id: session_id,
            delivery_through_seq: 7,
            delivery_reasons: DeliveryReasons::single(DeliveryReason::Messages),
            bootstrap_history_through_seq: None,
            eligible_at: timestamp.clone(),
            status: AgentJobStatus::Queued,
            attempt_count: 0,
            failure: None,
            started_at: None,
            finished_at: None,
            created_at: timestamp.clone(),
        };
        let session = AgentSession {
            id: session_id,
            channel_id,
            agent_user_id: crate::domain::AgentUserId::from_uuid(uuid(5)),
            provider_session_id: Some("provider-session-not-serialized".to_owned()),
            status: AgentSessionStatus::Queued,
            last_delivered_message_seq: 6,
            last_processed_activity_seq: 6,
            last_completed_turn_seq: Some(3),
            created_at: timestamp.clone(),
            updated_at: timestamp,
        };

        assert_eq!(
            serde_json::to_value(ChannelEventCreatedEvent {
                event: channel_event,
            })
            .unwrap(),
            json!({
                "event": {
                    "id": "00000000-0000-4000-8000-000000000004",
                    "channel_id": "00000000-0000-4000-8000-000000000001",
                    "seq": 7,
                    "author_type": "local_user",
                    "author_agent_user_id": null,
                    "type": "message",
                    "text": "Please investigate this failure.",
                    "addressed_agent_user_ids": [],
                    "created_at": "2026-07-19T00:00:00Z"
                }
            })
        );
        assert_eq!(
            serde_json::to_value(AgentJobUpdatedEvent { channel_id, job }).unwrap(),
            json!({
                "channel_id": "00000000-0000-4000-8000-000000000001",
                "job": {
                    "id": "00000000-0000-4000-8000-000000000003",
                    "agent_session_id": "00000000-0000-4000-8000-000000000002",
                    "delivery_through_seq": 7,
                    "delivery_reasons": ["messages"],
                    "bootstrap_history_through_seq": null,
                    "eligible_at": "2026-07-19T00:00:00Z",
                    "status": "queued",
                    "attempt_count": 0,
                    "failure": null,
                    "started_at": null,
                    "finished_at": null,
                    "created_at": "2026-07-19T00:00:00Z"
                }
            })
        );
        assert_eq!(
            serde_json::to_value(AgentOutputEvent {
                channel_id,
                agent_session_id: session_id,
                delta: "Working on it...".to_owned(),
            })
            .unwrap(),
            json!({
                "channel_id": "00000000-0000-4000-8000-000000000001",
                "agent_session_id": "00000000-0000-4000-8000-000000000002",
                "delta": "Working on it..."
            })
        );
        assert_eq!(
            serde_json::to_value(AgentSessionUpdatedEvent { session }).unwrap(),
            json!({
                "session": {
                    "id": "00000000-0000-4000-8000-000000000002",
                    "channel_id": "00000000-0000-4000-8000-000000000001",
                    "agent_user_id": "00000000-0000-4000-8000-000000000005",
                    "status": "queued",
                    "last_delivered_message_seq": 6,
                    "last_processed_activity_seq": 6,
                    "last_completed_turn_seq": 3,
                    "created_at": "2026-07-19T00:00:00Z",
                    "updated_at": "2026-07-19T00:00:00Z"
                }
            })
        );
    }

    fn timestamp() -> Timestamp {
        Timestamp::try_from(Utc.with_ymd_and_hms(2026, 7, 19, 0, 0, 0).unwrap()).unwrap()
    }

    fn uuid(value: u128) -> Uuid {
        Uuid::from_u128(0x00000000000040008000000000000000 | value)
    }

    struct SimulatedEmissionFailure;
}
