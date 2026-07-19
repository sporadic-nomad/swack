import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

/** UUID values are allocated and validated by the Rust domain layer. */
export type Uuid = string;

/** RFC 3339 timestamps serialized by Rust's `Timestamp` wrapper. */
export type Timestamp = string;

export type Provider = "codex";
export type EventAuthorType = "local_user" | "agent_user" | "system";
export type AgentSessionStatus = "idle" | "queued" | "starting" | "running" | "failed" | "needs_rebuild";
export type AgentJobStatus = "queued" | "starting" | "running" | "completed" | "interrupted" | "failed";
export type ToolOutcome = "completed" | "failed";
export type AgentFailureCode =
  | "provider_unavailable"
  | "session_unavailable"
  | "process_failed"
  | "output_invalid"
  | "output_limit_exceeded"
  | "interrupted"
  | "internal";
export type CodexUnavailableReason = "not_found" | "version_check_failed" | "version_check_timed_out";
export type EventPageDirection = "before" | "after";
export type AppErrorCode = "validation" | "not_found" | "conflict" | "unavailable" | "internal";

export type AppError = {
  code: AppErrorCode;
  message: string;
};

export type AgentUser = {
  id: Uuid;
  display_name: string;
  provider: Provider;
  model: string;
  instructions: string;
  created_at: Timestamp;
};

export type AgentUserSummary = {
  id: Uuid;
  display_name: string;
  provider: Provider;
  model: string;
};

export type Channel = {
  id: Uuid;
  name: string;
  working_directory: string;
  created_at: Timestamp;
  updated_at: Timestamp;
};

export type ChannelMember = {
  channel_id: Uuid;
  agent_user_id: Uuid;
  joined_at: Timestamp;
};

export type ChannelMemberSummary = {
  member: ChannelMember;
  agent_user: AgentUserSummary;
  agent_session_id: Uuid;
  session_status: AgentSessionStatus;
};

export type ChannelSummary = {
  channel: Channel;
  members: ChannelMemberSummary[];
};

export type SanitizedFailure = {
  code: AgentFailureCode;
  message: string;
};

export type MessageEventPayload = {
  type: "message";
  text: string;
  target_agent_user_ids: Uuid[];
};

export type ToolStartedEventPayload = {
  type: "tool_started";
  agent_session_id: Uuid;
  agent_job_id: Uuid;
  tool_name: string;
  label: string;
};

export type ToolFinishedEventPayload = {
  type: "tool_finished";
  agent_session_id: Uuid;
  agent_job_id: Uuid;
  tool_name: string;
  label: string;
  outcome: ToolOutcome;
};

export type TurnStartedEventPayload = {
  type: "turn_started";
  agent_session_id: Uuid;
  agent_job_id: Uuid;
  trigger_event_seq: number;
};

export type TurnFinishedEventPayload = {
  type: "turn_finished";
  agent_session_id: Uuid;
  agent_job_id: Uuid;
  trigger_event_seq: number;
};

export type TurnFailedEventPayload = {
  type: "turn_failed";
  agent_session_id: Uuid;
  agent_job_id: Uuid;
  trigger_event_seq: number;
  failure: SanitizedFailure;
};

export type TurnInterruptedEventPayload = {
  type: "turn_interrupted";
  agent_session_id: Uuid;
  agent_job_id: Uuid;
  trigger_event_seq: number;
};

export type SessionRebuiltEventPayload = {
  type: "session_rebuilt";
  agent_session_id: Uuid;
  agent_job_id: Uuid;
  trigger_event_seq: number;
};

/** This mirrors Rust's flattened, internally tagged `ChannelEventPayload`. */
export type ChannelEventPayload =
  | MessageEventPayload
  | ToolStartedEventPayload
  | ToolFinishedEventPayload
  | TurnStartedEventPayload
  | TurnFinishedEventPayload
  | TurnFailedEventPayload
  | TurnInterruptedEventPayload
  | SessionRebuiltEventPayload;

export type ChannelEvent = {
  id: Uuid;
  channel_id: Uuid;
  seq: number;
  author_type: EventAuthorType;
  author_agent_user_id: Uuid | null;
  created_at: Timestamp;
} & ChannelEventPayload;

export type AgentSession = {
  id: Uuid;
  channel_id: Uuid;
  agent_user_id: Uuid;
  status: AgentSessionStatus;
  last_delivered_seq: number;
  last_completed_turn_seq: number | null;
  created_at: Timestamp;
  updated_at: Timestamp;
};

export type AgentJob = {
  id: Uuid;
  agent_session_id: Uuid;
  trigger_event_seq: number;
  status: AgentJobStatus;
  attempt_count: number;
  failure: SanitizedFailure | null;
  started_at: Timestamp | null;
  finished_at: Timestamp | null;
  created_at: Timestamp;
};

export type CodexAvailability =
  | { state: "available"; version: string }
  | { state: "unavailable"; reason: CodexUnavailableReason };

export type EventPageRequest = {
  cursor: number | null;
  direction: EventPageDirection;
  limit: number | null;
};

export type ChannelEventPage = {
  events: ChannelEvent[];
  next_cursor: number | null;
  has_more: boolean;
};

export type CreateAgentUserRequest = {
  display_name: string;
  model: string;
  instructions: string;
};
export type CreateAgentUserResponse = { agent_user: AgentUser };
export type ListAgentUsersRequest = Record<string, never>;
export type ListAgentUsersResponse = { agent_users: AgentUser[] };
export type CreateChannelRequest = { name: string; working_directory: string };
export type CreateChannelResponse = { channel: Channel };
export type ListChannelsRequest = Record<string, never>;
export type ListChannelsResponse = { channels: ChannelSummary[] };
export type InviteAgentToChannelRequest = { channel_id: Uuid; agent_user_id: Uuid };
export type InviteAgentToChannelResponse = { member: ChannelMember; session: AgentSession };
export type ListChannelEventsRequest = { channel_id: Uuid; page: EventPageRequest };
export type ListChannelEventsResponse = { page: ChannelEventPage; members: ChannelMemberSummary[] };
export type PostChannelMessageRequest = { channel_id: Uuid; text: string; target_agent_user_ids: Uuid[] };
export type PostChannelMessageResponse = { event: ChannelEvent; jobs: AgentJob[] };
export type GetAgentSessionRequest = { channel_id: Uuid; agent_user_id: Uuid };
export type GetAgentSessionResponse = { session: AgentSession };
export type RetryAgentJobRequest = { job_id: Uuid };
export type RetryAgentJobResponse = { job: AgentJob; session: AgentSession };
export type GetCodexAvailabilityRequest = Record<string, never>;
export type GetCodexAvailabilityResponse = { availability: CodexAvailability };
export type RecheckCodexAvailabilityRequest = Record<string, never>;
export type RecheckCodexAvailabilityResponse = { availability: CodexAvailability };

export type ChannelEventCreatedEvent = { event: ChannelEvent };
export type AgentJobUpdatedEvent = { channel_id: Uuid; job: AgentJob };
export type AgentSessionUpdatedEvent = { session: AgentSession };
export type AgentOutputEvent = { channel_id: Uuid; agent_session_id: Uuid; delta: string };

export type FrontendEvent =
  | { name: "channel-event-created"; payload: ChannelEventCreatedEvent }
  | { name: "agent-job-updated"; payload: AgentJobUpdatedEvent }
  | { name: "agent-session-updated"; payload: AgentSessionUpdatedEvent }
  | { name: "agent-output"; payload: AgentOutputEvent };

const safeFallbackError: AppError = {
  code: "internal",
  message: "Swack could not complete that request. Please try again."
};

/** A command error that has been reduced to the backend's safe wire contract. */
export class SwackCommandError extends Error {
  constructor(public readonly appError: AppError) {
    super(appError.message);
    this.name = "SwackCommandError";
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isString(value: unknown): value is string {
  return typeof value === "string";
}

function isFiniteNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function isOneOf<T extends string>(value: unknown, values: readonly T[]): value is T {
  return isString(value) && values.includes(value as T);
}

function isUuidList(value: unknown): value is Uuid[] {
  return Array.isArray(value) && value.every(isString);
}

function isSafeAppError(value: unknown): value is AppError {
  return isRecord(value)
    && isOneOf(value.code, ["validation", "not_found", "conflict", "unavailable", "internal"] as const)
    && isString(value.message);
}

function readSafeAppError(cause: unknown): AppError {
  if (isSafeAppError(cause)) return cause;

  if (isString(cause)) {
    try {
      const parsed: unknown = JSON.parse(cause);
      if (isSafeAppError(parsed)) return parsed;
    } catch {
      // Tauri can reject with a plain string; never display it because it may be diagnostic data.
    }
  }

  return safeFallbackError;
}

export function toSafeAppError(error: unknown): AppError {
  return error instanceof SwackCommandError ? error.appError : safeFallbackError;
}

async function invokeCommand<Request, Response>(command: string, request: Request): Promise<Response> {
  try {
    return await invoke<Response>(command, { request });
  } catch (cause) {
    throw new SwackCommandError(readSafeAppError(cause));
  }
}

/** Typed wrappers for the complete implemented Rust command surface. */
export const tauriClient = {
  getCodexAvailability: () => invokeCommand<GetCodexAvailabilityRequest, GetCodexAvailabilityResponse>("get_codex_availability", {}),
  recheckCodexAvailability: () => invokeCommand<RecheckCodexAvailabilityRequest, RecheckCodexAvailabilityResponse>("recheck_codex_availability", {}),
  createAgentUser: (request: CreateAgentUserRequest) => invokeCommand<CreateAgentUserRequest, CreateAgentUserResponse>("create_agent_user", request),
  listAgentUsers: () => invokeCommand<ListAgentUsersRequest, ListAgentUsersResponse>("list_agent_users", {}),
  createChannel: (request: CreateChannelRequest) => invokeCommand<CreateChannelRequest, CreateChannelResponse>("create_channel", request),
  listChannels: () => invokeCommand<ListChannelsRequest, ListChannelsResponse>("list_channels", {}),
  listChannelEvents: (request: ListChannelEventsRequest) => invokeCommand<ListChannelEventsRequest, ListChannelEventsResponse>("list_channel_events", request),
  getAgentSession: (request: GetAgentSessionRequest) => invokeCommand<GetAgentSessionRequest, GetAgentSessionResponse>("get_agent_session", request),
  inviteAgentToChannel: (request: InviteAgentToChannelRequest) => invokeCommand<InviteAgentToChannelRequest, InviteAgentToChannelResponse>("invite_agent_to_channel", request),
  postChannelMessage: (request: PostChannelMessageRequest) => invokeCommand<PostChannelMessageRequest, PostChannelMessageResponse>("post_channel_message", request),
  retryAgentJob: (request: RetryAgentJobRequest) => invokeCommand<RetryAgentJobRequest, RetryAgentJobResponse>("retry_agent_job", request)
};

function isSanitizedFailure(value: unknown): value is SanitizedFailure {
  return isRecord(value)
    && isOneOf(value.code, [
      "provider_unavailable",
      "session_unavailable",
      "process_failed",
      "output_invalid",
      "output_limit_exceeded",
      "interrupted",
      "internal"
    ] as const)
    && isString(value.message);
}

function isChannelEvent(value: unknown): value is ChannelEvent {
  if (!isRecord(value)
    || !isString(value.id)
    || !isString(value.channel_id)
    || !isFiniteNumber(value.seq)
    || !isOneOf(value.author_type, ["local_user", "agent_user", "system"] as const)
    || !(value.author_agent_user_id === null || isString(value.author_agent_user_id))
    || !isString(value.created_at)
    || !isString(value.type)) return false;

  const hasTurnFields = () => isString(value.agent_session_id) && isString(value.agent_job_id) && isFiniteNumber(value.trigger_event_seq);
  switch (value.type) {
    case "message":
      return isString(value.text) && isUuidList(value.target_agent_user_ids);
    case "tool_started":
      return isString(value.agent_session_id) && isString(value.agent_job_id) && isString(value.tool_name) && isString(value.label);
    case "tool_finished":
      return isString(value.agent_session_id) && isString(value.agent_job_id) && isString(value.tool_name) && isString(value.label)
        && isOneOf(value.outcome, ["completed", "failed"] as const);
    case "turn_started":
    case "turn_finished":
    case "turn_interrupted":
    case "session_rebuilt":
      return hasTurnFields();
    case "turn_failed":
      return hasTurnFields() && isSanitizedFailure(value.failure);
    default:
      return false;
  }
}

function isAgentJob(value: unknown): value is AgentJob {
  return isRecord(value)
    && isString(value.id)
    && isString(value.agent_session_id)
    && isFiniteNumber(value.trigger_event_seq)
    && isOneOf(value.status, ["queued", "starting", "running", "completed", "interrupted", "failed"] as const)
    && isFiniteNumber(value.attempt_count)
    && (value.failure === null || isSanitizedFailure(value.failure))
    && (value.started_at === null || isString(value.started_at))
    && (value.finished_at === null || isString(value.finished_at))
    && isString(value.created_at);
}

function isAgentSession(value: unknown): value is AgentSession {
  return isRecord(value)
    && isString(value.id)
    && isString(value.channel_id)
    && isString(value.agent_user_id)
    && isOneOf(value.status, ["idle", "queued", "starting", "running", "failed", "needs_rebuild"] as const)
    && isFiniteNumber(value.last_delivered_seq)
    && (value.last_completed_turn_seq === null || isFiniteNumber(value.last_completed_turn_seq))
    && isString(value.created_at)
    && isString(value.updated_at);
}

function decodeFrontendEvent(name: FrontendEvent["name"], payload: unknown): FrontendEvent | null {
  if (!isRecord(payload)) return null;

  if (name === "channel-event-created" && isChannelEvent(payload.event)) {
    return { name, payload: { event: payload.event } };
  }
  if (name === "agent-job-updated" && isString(payload.channel_id) && isAgentJob(payload.job)) {
    return { name, payload: { channel_id: payload.channel_id, job: payload.job } };
  }
  if (name === "agent-session-updated" && isAgentSession(payload.session)) {
    return { name, payload: { session: payload.session } };
  }
  if (name === "agent-output" && isString(payload.channel_id) && isString(payload.agent_session_id) && isString(payload.delta)) {
    return { name, payload: { channel_id: payload.channel_id, agent_session_id: payload.agent_session_id, delta: payload.delta } };
  }

  return null;
}

/**
 * Subscribes through one typed, validated event boundary. A malformed event is
 * ignored rather than becoming UI state. The caller owns the returned cleanup.
 */
export async function listenToFrontendEvents(onEvent: (event: FrontendEvent) => void): Promise<UnlistenFn> {
  const names: FrontendEvent["name"][] = [
    "channel-event-created",
    "agent-job-updated",
    "agent-session-updated",
    "agent-output"
  ];

  const unlisteners: UnlistenFn[] = [];
  try {
    for (const name of names) {
      const unlisten = await listen<unknown>(name, (event) => {
        const decoded = decodeFrontendEvent(name, event.payload);
        if (decoded) onEvent(decoded);
      });
      unlisteners.push(unlisten);
    }
  } catch (error) {
    for (const unlisten of unlisteners) unlisten();
    throw error;
  }

  return () => unlisteners.forEach((unlisten) => unlisten());
}
