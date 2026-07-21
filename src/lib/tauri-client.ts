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
export type DeliveryReason = "messages" | "membership_changed" | "joined";
export type ToolOutcome = "completed" | "failed";
export type AgentFailureCode =
  | "provider_unavailable"
  | "session_unavailable"
  | "process_failed"
  | "input_limit_exceeded"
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

/** Public agent identity safe to render in the desktop UI. */
export type AgentUserSummary = {
  id: Uuid;
  display_name: string;
  provider: Provider;
  model: string;
  role_summary: string;
};

export type Channel = {
  id: Uuid;
  name: string;
  working_directory: string | null;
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

/** One agent's private channel-backed conversation. */
export type DirectMessageSummary = {
  channel: ChannelSummary;
  agent_user: AgentUserSummary;
};

export type SanitizedFailure = {
  code: AgentFailureCode;
  message: string;
};

export type MessageEventPayload = {
  type: "message";
  text: string;
  addressed_agent_user_ids: Uuid[];
};

export type MemberJoinedEventPayload = {
  type: "member_joined";
  agent_user_id: Uuid;
};

export type MemberLeftEventPayload = {
  type: "member_left";
  agent_user_id: Uuid;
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
  delivery_through_seq: number;
};

export type TurnFinishedEventPayload = {
  type: "turn_finished";
  agent_session_id: Uuid;
  agent_job_id: Uuid;
  delivery_through_seq: number;
};

export type TurnFailedEventPayload = {
  type: "turn_failed";
  agent_session_id: Uuid;
  agent_job_id: Uuid;
  delivery_through_seq: number;
  failure: SanitizedFailure;
};

export type TurnInterruptedEventPayload = {
  type: "turn_interrupted";
  agent_session_id: Uuid;
  agent_job_id: Uuid;
  delivery_through_seq: number;
};

export type SessionRebuiltEventPayload = {
  type: "session_rebuilt";
  agent_session_id: Uuid;
  agent_job_id: Uuid;
  delivery_through_seq: number;
};

/** This mirrors Rust's flattened, internally tagged `ChannelEventPayload`. */
export type ChannelEventPayload =
  | MessageEventPayload
  | MemberJoinedEventPayload
  | MemberLeftEventPayload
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
  last_delivered_message_seq: number;
  last_processed_activity_seq: number;
  last_completed_turn_seq: number | null;
  created_at: Timestamp;
  updated_at: Timestamp;
};

export type AgentJob = {
  id: Uuid;
  agent_session_id: Uuid;
  delivery_through_seq: number;
  delivery_reasons: DeliveryReason[];
  bootstrap_history_through_seq: number | null;
  eligible_at: Timestamp;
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
  role_summary: string;
  instructions: string;
};
export type CreateAgentUserResponse = { agent_user: AgentUserSummary };
export type ListAgentUsersRequest = Record<string, never>;
export type ListAgentUsersResponse = { agent_users: AgentUserSummary[] };
/** Private text used only by the focused local agent-instructions editor. */
export type GetAgentUserInstructionsRequest = { agent_user_id: Uuid };
export type GetAgentUserInstructionsResponse = { instructions: string };
export type UpdateAgentUserInstructionsRequest = { agent_user_id: Uuid; instructions: string };
export type UpdateAgentUserInstructionsResponse = { agent_user_id: Uuid };
export type DeleteAgentUserRequest = { agent_user_id: Uuid };
export type DeleteAgentUserResponse = { agent_user_id: Uuid };
export type CreateChannelRequest = {
  name: string;
  working_directory?: string | null;
  agent_user_ids?: Uuid[];
};
export type CreateChannelResponse = {
  channel: Channel;
  initial_jobs: AgentJob[];
  initial_sessions: AgentSession[];
};
export type DeleteChannelRequest = { channel_id: Uuid };
export type DeleteChannelResponse = { channel_id: Uuid };
export type CreateDirectMessageRequest = { agent_user_id: Uuid; working_directory?: string | null };
export type CreateDirectMessageResponse = { direct_message: DirectMessageSummary };
export type SetDirectMessageWorkingDirectoryRequest = { channel_id: Uuid; working_directory?: string | null };
export type SetDirectMessageWorkingDirectoryResponse = { channel: Channel };
export type ListChannelsRequest = Record<string, never>;
export type ListChannelsResponse = { channels: ChannelSummary[]; direct_messages: DirectMessageSummary[] };
export type InviteAgentToChannelRequest = { channel_id: Uuid; agent_user_id: Uuid };
export type InviteAgentToChannelResponse = { member: ChannelMember; session: AgentSession };
export type ListChannelEventsRequest = { channel_id: Uuid; page: EventPageRequest };
export type ListChannelEventsResponse = {
  page: ChannelEventPage;
  members: ChannelMemberSummary[];
  historical_agent_users: AgentUserSummary[];
};
export type GetChannelUnreadCountRequest = { channel_id: Uuid; after_seq: number };
export type GetChannelUnreadCountResponse = { unread_count: number };
export type PostChannelMessageRequest = { channel_id: Uuid; text: string; addressed_agent_user_ids: Uuid[] };
export type PostChannelMessageResponse = { event: ChannelEvent; jobs: AgentJob[] };
export type StopChannelAgentsRequest = { channel_id: Uuid };
export type StopChannelAgentsResponse = Record<string, never>;
export type GetAgentSessionRequest = { channel_id: Uuid; agent_user_id: Uuid };
export type GetAgentSessionResponse = { session: AgentSession };
export type RetryAgentJobRequest = { job_id: Uuid };
export type RetryAgentJobResponse = { job: AgentJob; session: AgentSession };
export type GetCodexAvailabilityRequest = Record<string, never>;
export type GetCodexAvailabilityResponse = { availability: CodexAvailability };
export type RecheckCodexAvailabilityRequest = Record<string, never>;
export type RecheckCodexAvailabilityResponse = { availability: CodexAvailability };
export type DeleteConfirmationTarget = "agent" | "channel";
export type DeleteConfirmationDiagnosticStage =
  | "context_menu_opened"
  | "context_menu_item_pointer_down"
  | "context_menu_dismissed_by_pointer"
  | "context_menu_dismissed_by_focus"
  | "context_action_selected"
  | "route_opening"
  | "route_rejected_missing_target"
  | "dialog_effect"
  | "dialog_opened"
  | "dialog_show_failed"
  | "route_closing"
  | "native_closed";
export type LogDeleteConfirmationDiagnosticRequest = {
  target: DeleteConfirmationTarget;
  target_id: Uuid;
  stage: DeleteConfirmationDiagnosticStage;
  dialog_open: boolean;
};

export type ChannelEventCreatedEvent = { event: ChannelEvent };
export type AgentJobUpdatedEvent = { channel_id: Uuid; job: AgentJob };
export type AgentSessionUpdatedEvent = { session: AgentSession };
export type AgentOutputEvent = { channel_id: Uuid; agent_session_id: Uuid; delta: string };

export type FrontendEvent =
  | { name: "channel-event-created"; payload: ChannelEventCreatedEvent }
  | { name: "agent-job-updated"; payload: AgentJobUpdatedEvent }
  | { name: "agent-session-updated"; payload: AgentSessionUpdatedEvent }
  | { name: "agent-output"; payload: AgentOutputEvent };

/** Matches Rust's 32 KiB UTF-8 bound for one transient agent-output delta. */
export const MAX_AGENT_OUTPUT_DELTA_BYTES = 32_000;
const MAX_DURABLE_MESSAGE_TEXT_BYTES = 32_000;
const MAX_COMPACT_TOOL_TEXT_BYTES = 160;
const MAX_MESSAGE_ADDRESSEES = 32;
const utf8Encoder = typeof TextEncoder === "undefined" ? null : new TextEncoder();

/**
 * Returns the UTF-8 payload length used by the Rust command and event limits.
 *
 * Tauri runs this UI in a modern WebView with `TextEncoder`. If a host ever
 * lacks that API, the client rejects bounded dynamic payloads rather than
 * accidentally treating UTF-16 code units as bytes.
 */
export function utf8ByteLength(value: string): number {
  return utf8Encoder?.encode(value).byteLength ?? Number.POSITIVE_INFINITY;
}

const safeFallbackError: AppError = {
  code: "internal",
  message: "Swack could not complete that request. Please try again."
};

const safeAppErrorMessages: Record<AppErrorCode, readonly string[]> = {
  validation: [
    "The request contains invalid data.",
    "The agent user display name is invalid.",
    "The agent user model is invalid.",
    "The agent user role summary is invalid.",
    "The agent user instructions are invalid.",
    "The channel name is invalid.",
    "The working directory is invalid.",
    "A direct message must address its agent.",
    "The message text is invalid.",
    "Too many addressed agents were requested.",
    "Addressed agents must be unique.",
    "Agent addresses must be unique.",
    "The event page size is invalid.",
    "The event sequence cursor is invalid.",
    "The timestamp is outside the supported persistence range.",
    "The delivery reasons are invalid.",
    "The failure payload is invalid.",
    "The event sequence is invalid.",
    "Only local-user messages can address agents.",
    "The event author is invalid for its payload.",
    "The compact tool event is invalid.",
    "The session cursors are invalid.",
    "The delivery range is invalid.",
    "The prepared delivery is invalid.",
    "The message range is invalid.",
    "The activity range is invalid.",
    "The delivery sequence is invalid.",
    "The pending agent context exceeded safety limits.",
    "The provider session ID is invalid.",
    "The delivery activity is invalid.",
    "The delivery cursor is invalid.",
    "The sequence is invalid."
  ],
  not_found: ["The requested resource was not found."],
  conflict: ["The requested change conflicts with existing data."],
  unavailable: ["Codex is currently unavailable."],
  internal: [
    "An unexpected application error occurred.",
    "Swack could not initialize its local database. Check that application storage is available and try again."
  ]
};

const safeFailureMessages: Record<AgentFailureCode, string> = {
  provider_unavailable: "Codex is unavailable.",
  session_unavailable: "The saved Codex session is unavailable.",
  process_failed: "Codex could not complete the turn.",
  input_limit_exceeded: "The pending agent context exceeded safety limits.",
  output_invalid: "Codex returned invalid output.",
  output_limit_exceeded: "Codex output exceeded safety limits.",
  interrupted: "The turn was interrupted.",
  internal: "The turn failed unexpectedly."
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
  return Array.isArray(value) && value.length <= MAX_MESSAGE_ADDRESSEES && value.every(isString);
}

function isDeliveryReasons(value: unknown): value is DeliveryReason[] {
  return Array.isArray(value)
    && value.length > 0
    && value.length <= 3
    && new Set(value).size === value.length
    && value.every((reason) => isOneOf(reason, ["messages", "membership_changed", "joined"] as const));
}

function isBoundedUtf8String(value: unknown, maximumBytes: number): value is string {
  return isString(value) && utf8ByteLength(value) <= maximumBytes;
}

function isSafeAppError(value: unknown): value is AppError {
  return isRecord(value)
    && isOneOf(value.code, ["validation", "not_found", "conflict", "unavailable", "internal"] as const)
    && isString(value.message)
    && safeAppErrorMessages[value.code].includes(value.message);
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
  getAgentUserInstructions: (request: GetAgentUserInstructionsRequest) => invokeCommand<GetAgentUserInstructionsRequest, GetAgentUserInstructionsResponse>("get_agent_user_instructions", request),
  updateAgentUserInstructions: (request: UpdateAgentUserInstructionsRequest) => invokeCommand<UpdateAgentUserInstructionsRequest, UpdateAgentUserInstructionsResponse>("update_agent_user_instructions", request),
  deleteAgentUser: (request: DeleteAgentUserRequest) => invokeCommand<DeleteAgentUserRequest, DeleteAgentUserResponse>("delete_agent_user", request),
  createChannel: (request: CreateChannelRequest) => invokeCommand<CreateChannelRequest, CreateChannelResponse>("create_channel", request),
  deleteChannel: (request: DeleteChannelRequest) => invokeCommand<DeleteChannelRequest, DeleteChannelResponse>("delete_channel", request),
  logDeleteConfirmationDiagnostic: (request: LogDeleteConfirmationDiagnosticRequest) => invokeCommand<LogDeleteConfirmationDiagnosticRequest, void>("log_delete_confirmation_diagnostic", request),
  createDirectMessage: (request: CreateDirectMessageRequest) => invokeCommand<CreateDirectMessageRequest, CreateDirectMessageResponse>("create_direct_message", request),
  setDirectMessageWorkingDirectory: (request: SetDirectMessageWorkingDirectoryRequest) => invokeCommand<SetDirectMessageWorkingDirectoryRequest, SetDirectMessageWorkingDirectoryResponse>("set_direct_message_working_directory", request),
  listChannels: () => invokeCommand<ListChannelsRequest, ListChannelsResponse>("list_channels", {}),
  listChannelEvents: (request: ListChannelEventsRequest) => invokeCommand<ListChannelEventsRequest, ListChannelEventsResponse>("list_channel_events", request),
  getChannelUnreadCount: (request: GetChannelUnreadCountRequest) => invokeCommand<GetChannelUnreadCountRequest, GetChannelUnreadCountResponse>("get_channel_unread_count", request),
  getAgentSession: (request: GetAgentSessionRequest) => invokeCommand<GetAgentSessionRequest, GetAgentSessionResponse>("get_agent_session", request),
  inviteAgentToChannel: (request: InviteAgentToChannelRequest) => invokeCommand<InviteAgentToChannelRequest, InviteAgentToChannelResponse>("invite_agent_to_channel", request),
  postChannelMessage: (request: PostChannelMessageRequest) => invokeCommand<PostChannelMessageRequest, PostChannelMessageResponse>("post_channel_message", request),
  stopChannelAgents: (request: StopChannelAgentsRequest) => invokeCommand<StopChannelAgentsRequest, StopChannelAgentsResponse>("stop_channel_agents", request),
  retryAgentJob: (request: RetryAgentJobRequest) => invokeCommand<RetryAgentJobRequest, RetryAgentJobResponse>("retry_agent_job", request)
};

function isSanitizedFailure(value: unknown): value is SanitizedFailure {
  if (!isRecord(value) || !isOneOf(value.code, [
      "provider_unavailable",
      "session_unavailable",
      "process_failed",
      "input_limit_exceeded",
      "output_invalid",
      "output_limit_exceeded",
      "interrupted",
      "internal"
    ] as const)) return false;

  return value.message === safeFailureMessages[value.code];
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

  const hasTurnFields = () => isString(value.agent_session_id) && isString(value.agent_job_id) && isFiniteNumber(value.delivery_through_seq);
  switch (value.type) {
    case "message":
      return isBoundedUtf8String(value.text, MAX_DURABLE_MESSAGE_TEXT_BYTES) && isUuidList(value.addressed_agent_user_ids);
    case "member_joined":
    case "member_left":
      return isString(value.agent_user_id);
    case "tool_started":
      return isString(value.agent_session_id) && isString(value.agent_job_id)
        && isBoundedUtf8String(value.tool_name, MAX_COMPACT_TOOL_TEXT_BYTES)
        && isBoundedUtf8String(value.label, MAX_COMPACT_TOOL_TEXT_BYTES);
    case "tool_finished":
      return isString(value.agent_session_id) && isString(value.agent_job_id)
        && isBoundedUtf8String(value.tool_name, MAX_COMPACT_TOOL_TEXT_BYTES)
        && isBoundedUtf8String(value.label, MAX_COMPACT_TOOL_TEXT_BYTES)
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
    && isFiniteNumber(value.delivery_through_seq)
    && isDeliveryReasons(value.delivery_reasons)
    && (value.bootstrap_history_through_seq === null || isFiniteNumber(value.bootstrap_history_through_seq))
    && isString(value.eligible_at)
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
    && isFiniteNumber(value.last_delivered_message_seq)
    && isFiniteNumber(value.last_processed_activity_seq)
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
  if (name === "agent-output" && isString(payload.channel_id) && isString(payload.agent_session_id) && isBoundedUtf8String(payload.delta, MAX_AGENT_OUTPUT_DELTA_BYTES)) {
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
