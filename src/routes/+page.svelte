<script lang="ts">
  import "./chat.css";
  import { onMount } from "svelte";
  import {
    listenToFrontendEvents,
    MAX_AGENT_OUTPUT_DELTA_BYTES,
    tauriClient,
    toSafeAppError,
    utf8ByteLength,
    type AgentSession,
    type AgentJob,
    type AgentUserSummary,
    type ChannelEvent,
    type ChannelMemberSummary,
    type ChannelSummary,
    type DirectMessageSummary,
    type CodexAvailability,
    type FrontendEvent,
    type DeleteConfirmationDiagnosticStage,
    type DeleteConfirmationTarget,
    type AppError
  } from "$lib/tauri-client";
  import ChannelHeader from "$lib/components/chat/ChannelHeader.svelte";
  import ChannelTranscript from "$lib/components/chat/ChannelTranscript.svelte";
  import ChatSidebar from "$lib/components/chat/ChatSidebar.svelte";
  import CreateAgentDialog from "$lib/components/chat/CreateAgentDialog.svelte";
  import EditAgentInstructionsDialog from "$lib/components/chat/EditAgentInstructionsDialog.svelte";
  import CreateChannelDialog from "$lib/components/chat/CreateChannelDialog.svelte";
  import DeleteAgentDialog from "$lib/components/chat/DeleteAgentDialog.svelte";
  import DeleteChannelDialog from "$lib/components/chat/DeleteChannelDialog.svelte";
  import MembersPanel from "$lib/components/chat/MembersPanel.svelte";
  import MessageComposer from "$lib/components/chat/MessageComposer.svelte";
  import InviteAgentDialog from "$lib/components/chat/InviteAgentDialog.svelte";
  import WelcomeScreen from "$lib/components/chat/WelcomeScreen.svelte";
  import {
    assignAgentAvatarColors,
    type AgentAvatarColors
  } from "$lib/components/chat/chat-ui";
  import type { JobActivity } from "$lib/components/chat/chat-types";

  // This route is the UI coordinator: it owns Tauri calls, canonical durable
  // state, and event reconciliation. Child components render typed inputs and
  // report user intent through callbacks; they do not talk to Tauri directly.
  const selectedChannelStorageKey = "swack.selected-channel-id";
  const noSelectedChannelStorageValue = "__swack-no-selected-channel__";
  const channelReadSequencesStorageKey = "swack.channel-read-sequences";
  const sidebarWidthStorageKey = "swack.sidebar-width";
  const agentAvatarColorsStorageKey = "swack.agent-avatar-colors";
  const transcriptPageSize = 100;
  const defaultSidebarWidth = 252;
  const minimumSidebarWidth = 200;
  const maximumSidebarWidth = 480;

  // Canonical data returned by Tauri commands. `transcriptMembers`,
  // `historicalAgentUsers`, and `sessions` are valid only after the selected
  // channel has loaded. Historical identities retain former authors' public
  // labels without making them active participants.
  let channels = $state<ChannelSummary[]>([]);
  let directMessages = $state<DirectMessageSummary[]>([]);
  let agentUsers = $state<AgentUserSummary[]>([]);
  // Avatar colours are a device-local presentation preference. Agent identity
  // remains durable, while this map avoids new active agents sharing a colour.
  let agentAvatarColors = $state<AgentAvatarColors>({});
  let selectedChannelId = $state<string | null>(null);
  // Read markers are deliberately local to this desktop. The shared SQLite
  // transcript stays canonical while each device independently tracks what its
  // local user has already viewed.
  let channelReadSequences = $state<Record<string, number>>({});
  let unreadMessageCounts = $state<Record<string, number>>({});
  let transcript = $state<ChannelEvent[]>([]);
  let transcriptMembers = $state<ChannelMemberSummary[]>([]);
  let historicalAgentUsers = $state<AgentUserSummary[]>([]);
  let sessions = $state<Record<string, AgentSession>>({});
  let agentOutput = $state<Record<string, string>>({});
  // A terminal event can arrive before the canonical transcript request it
  // triggers has applied the final durable message. Keep that session's live
  // bubble until the next requested snapshot can replace it without a gap.
  let pendingAgentOutputClearGenerations = $state<Record<string, number>>({});
  // A channel's runtime can emit output after its creation transaction commits
  // but before the route has loaded navigation and selected it. Keep that
  // short-lived output bounded until the create response identifies the new
  // channel and sessions that may safely consume it.
  let pendingCreatedChannelOutput = $state<Record<string, Record<string, string>>>({});
  let pendingCreatedChannelJobs = $state<Record<string, Record<string, AgentJob>>>({});
  let pendingCreatedChannelSessions = $state<Record<string, Record<string, AgentSession>>>({});
  let seededChannelOutputSessionIds = $state<string[]>([]);
  let availability = $state<CodexAvailability | null>(null);
  let appError = $state<AppError | null>(null);
  let createAgentError = $state<AppError | null>(null);
  let editAgentInstructionsError = $state<AppError | null>(null);
  let deleteAgentError = $state<AppError | null>(null);
  let createChannelError = $state<AppError | null>(null);
  let deleteChannelError = $state<AppError | null>(null);
  let inviteError = $state<AppError | null>(null);
  let knownJobs = $state<Record<string, JobActivity>>({});

  // Route-local presentation and request state. None of this is durable.
  let showMembers = $state(true);
  let showCreateAgentDialog = $state(false);
  let showEditAgentInstructionsDialog = $state(false);
  let editInstructionsDialogAgentUserId = $state<string | null>(null);
  let editAgentInstructions = $state("");
  let hasLoadedEditAgentInstructions = $state(false);
  let showDeleteAgentDialog = $state(false);
  let deleteDialogAgentUserId = $state<string | null>(null);
  let showCreateChannelDialog = $state(false);
  let showDeleteChannelDialog = $state(false);
  let deleteDialogChannelId = $state<string | null>(null);
  let showInviteAgentDialog = $state(false);
  let inviteDialogChannelId = $state<string | null>(null);
  let isLoadingWorkspace = $state(true);
  let isLoadingTranscript = $state(false);
  let isLoadingEarlierTranscript = $state(false);
  let postingChannelIds = $state<string[]>([]);
  let isRechecking = $state(false);
  let isCreatingAgent = $state(false);
  let isLoadingEditAgentInstructions = $state(false);
  let isSavingAgentInstructions = $state(false);
  let isDeletingAgent = $state(false);
  let isCreatingDirectMessage = $state(false);
  let isCreatingChannel = $state(false);
  let isDeletingChannel = $state(false);
  let isInvitingAgent = $state(false);
  let hasLoadedChannelDetails = $state(false);
  let olderTranscriptCursor = $state<number | null>(null);
  let hasOlderTranscriptEvents = $state(false);
  let sidebarWidth = $state(defaultSidebarWidth);

  // Generations discard late async responses after reconnects or channel switches.
  let workspaceLoadGeneration = 0;
  let transcriptLoadGeneration = 0;
  let editAgentInstructionsLoadGeneration = 0;
  let unreadCountLoadGeneration = 0;
  let unreadCountUpdateGeneration = 0;
  let reconcileTimer: ReturnType<typeof setTimeout> | undefined;

  let selectedDirectMessage = $derived(directMessages.find(
    ({ channel }) => channel.channel.id === selectedChannelId
  ) ?? null);
  let conversations = $derived([...channels, ...directMessages.map(({ channel }) => channel)]);
  let selectedChannel = $derived(conversations.find(({ channel }) => channel.id === selectedChannelId) ?? null);
  let activeMembers = $derived(hasLoadedChannelDetails ? transcriptMembers : selectedChannel?.members ?? []);
  let isDirectMessage = $derived(selectedDirectMessage !== null);
  let activeChannelName = $derived(selectedDirectMessage?.agent_user.display_name ?? selectedChannel?.channel.name ?? "conversation");
  // The dialog remains bound to the agent selected from the context menu rather
  // than following sidebar changes while a confirmation is visible.
  let deleteDialogAgentUser = $derived(deleteDialogAgentUserId
    ? agentUsers.find(({ id }) => id === deleteDialogAgentUserId) ?? null
    : null
  );
  let editInstructionsDialogAgentUser = $derived(editInstructionsDialogAgentUserId
    ? agentUsers.find(({ id }) => id === editInstructionsDialogAgentUserId) ?? null
    : null
  );
  let codexAvailable = $derived(availability?.state === "available");
  let isPosting = $derived(Boolean(selectedChannelId && postingChannelIds.includes(selectedChannelId)));
  let canDispatch = $derived(Boolean(selectedChannel && codexAvailable && !isPosting));
  let visibleAgentOutput = $derived(Object.entries(agentOutput).filter(([, delta]) => delta.length > 0));
  // Invitations stay bound to the channel that opened the dialog. This avoids
  // accidentally applying a delayed action to whichever channel is selected later.
  let inviteDialogChannel = $derived(inviteDialogChannelId
    ? channels.find(({ channel }) => channel.id === inviteDialogChannelId) ?? null
    : null
  );
  // Like invitations, deletion remains bound to the workspace channel that
  // opened its confirmation dialog instead of following later selection changes.
  let deleteDialogChannel = $derived(deleteDialogChannelId
    ? channels.find(({ channel }) => channel.id === deleteDialogChannelId) ?? null
    : null
  );
  let availableInvitees = $derived(inviteDialogChannel
    ? agentUsers.filter((agentUser) => !inviteDialogChannel.members.some(
      ({ agent_user }) => agent_user.id === agentUser.id
    ))
    : []
  );
  let activityJobs = $derived(
    Object.values({ ...knownJobs, ...jobActivitiesFromTranscript(transcript) })
      .filter((job) => activeMembers.some(({ agent_session_id }) => agent_session_id === job.agentSessionId))
      .sort((left, right) => right.deliveryThroughSeq - left.deliveryThroughSeq)
  );
  // A queued job gives immediate feedback after send; starting and running jobs
  // keep it visible until the agent reaches a terminal durable outcome.
  let workingAgentSessionIds = $derived([
    ...new Set(
      activityJobs
        .filter(({ status }) => status === "queued" || status === "starting" || status === "running")
        .map(({ agentSessionId }) => agentSessionId)
    )
  ]);

  type ChannelSelectionSeed = {
    initialJobs: AgentJob[];
    initialSessions: AgentSession[];
  };

  function jobActivityFromJob(job: AgentJob): JobActivity {
    return {
      id: job.id,
      agentSessionId: job.agent_session_id,
      deliveryThroughSeq: job.delivery_through_seq,
      status: job.status
    };
  }

  function restoreAgentAvatarColors(): AgentAvatarColors {
    try {
      const savedValue = window.localStorage.getItem(agentAvatarColorsStorageKey);
      if (!savedValue) return {};

      const parsedValue: unknown = JSON.parse(savedValue);
      if (!parsedValue || typeof parsedValue !== "object" || Array.isArray(parsedValue)) return {};

      return Object.fromEntries(
        Object.entries(parsedValue).filter(
          ([agentUserId, color]) => agentUserId.length > 0 && typeof color === "string"
        )
      );
    } catch {
      return {};
    }
  }

  function synchronizeAgentAvatarColors(users: AgentUserSummary[]) {
    agentAvatarColors = assignAgentAvatarColors(
      users.map(({ id }) => id),
      agentAvatarColors
    );
    window.localStorage.setItem(agentAvatarColorsStorageKey, JSON.stringify(agentAvatarColors));
  }

  // Lifecycle events are a compact fallback when a live job notification was missed.
  function jobActivityFromEvent(event: ChannelEvent): JobActivity | null {
    switch (event.type) {
      case "turn_started":
      case "session_rebuilt":
        return {
          id: event.agent_job_id,
          agentSessionId: event.agent_session_id,
          deliveryThroughSeq: event.delivery_through_seq,
          status: "running"
        };
      case "turn_finished":
        return {
          id: event.agent_job_id,
          agentSessionId: event.agent_session_id,
          deliveryThroughSeq: event.delivery_through_seq,
          status: "completed"
        };
      case "turn_failed":
        return {
          id: event.agent_job_id,
          agentSessionId: event.agent_session_id,
          deliveryThroughSeq: event.delivery_through_seq,
          status: "failed"
        };
      case "turn_interrupted":
        return {
          id: event.agent_job_id,
          agentSessionId: event.agent_session_id,
          deliveryThroughSeq: event.delivery_through_seq,
          status: "interrupted"
        };
      default:
        return null;
    }
  }

  function jobActivitiesFromTranscript(events: ChannelEvent[]): Record<string, JobActivity> {
    const jobs: Record<string, JobActivity> = {};
    for (const event of events) {
      const job = jobActivityFromEvent(event);
      if (job) jobs[job.id] = job;
    }
    return jobs;
  }

  function reconcileKnownJobs(events: ChannelEvent[], currentSessions: Record<string, AgentSession>) {
    const canonicalJobs = jobActivitiesFromTranscript(events);
    // Keep transient queued/running notifications only while the session is
    // active and no durable lifecycle entry supersedes them. A full transcript
    // read is canonical, so a missed terminal event cannot leave a cached job
    // spinning indefinitely.
    const retainedJobs = Object.fromEntries(
      Object.entries(knownJobs).filter(([jobId, job]) => {
        const session = currentSessions[job.agentSessionId];
        if (!session || jobId in canonicalJobs) return false;
        if (job.status === "queued") return session.status === "queued" || session.status === "running";
        if (job.status === "starting") return session.status === "starting";
        if (job.status === "running") return session.status === "running";
        return true;
      })
    );
    knownJobs = { ...retainedJobs, ...canonicalJobs };
  }

  function clearAllAgentOutput() {
    agentOutput = {};
    pendingAgentOutputClearGenerations = {};
    seededChannelOutputSessionIds = [];
  }

  function bufferCreatedChannelOutput(channelId: string, sessionId: string, delta: string) {
    const channelOutput = pendingCreatedChannelOutput[channelId] ?? {};
    const currentOutput = channelOutput[sessionId] ?? "";
    if (utf8ByteLength(currentOutput) + utf8ByteLength(delta) > MAX_AGENT_OUTPUT_DELTA_BYTES) return;
    pendingCreatedChannelOutput = {
      ...pendingCreatedChannelOutput,
      [channelId]: {
        ...channelOutput,
        [sessionId]: `${currentOutput}${delta}`
      }
    };
  }

  function bufferCreatedChannelJob(channelId: string, job: AgentJob) {
    pendingCreatedChannelJobs = {
      ...pendingCreatedChannelJobs,
      [channelId]: {
        ...(pendingCreatedChannelJobs[channelId] ?? {}),
        [job.id]: job
      }
    };
  }

  function bufferCreatedChannelSession(channelId: string, session: AgentSession) {
    pendingCreatedChannelSessions = {
      ...pendingCreatedChannelSessions,
      [channelId]: {
        ...(pendingCreatedChannelSessions[channelId] ?? {}),
        [session.id]: session
      }
    };
  }

  function consumeCreatedChannelState(channelId: string, seed: ChannelSelectionSeed): {
    initialJobs: AgentJob[];
    initialSessions: AgentSession[];
    output: Record<string, string>;
  } {
    const channelOutput = pendingCreatedChannelOutput[channelId] ?? {};
    const initialSessionIds = new Set(seed.initialSessions.map(({ id }) => id));
    const output = Object.fromEntries(
      Object.entries(channelOutput).filter(([sessionId]) => initialSessionIds.has(sessionId))
    );
    const jobs = new Map(seed.initialJobs.map((job) => [job.id, job]));
    for (const job of Object.values(pendingCreatedChannelJobs[channelId] ?? {})) {
      if (initialSessionIds.has(job.agent_session_id)) jobs.set(job.id, job);
    }
    const sessions = new Map(seed.initialSessions.map((session) => [session.id, session]));
    for (const session of Object.values(pendingCreatedChannelSessions[channelId] ?? {})) {
      if (initialSessionIds.has(session.id)) sessions.set(session.id, session);
    }
    const { [channelId]: _consumedOutput, ...remainingOutput } = pendingCreatedChannelOutput;
    const { [channelId]: _consumedJobs, ...remainingJobs } = pendingCreatedChannelJobs;
    const { [channelId]: _consumedSessions, ...remainingSessions } = pendingCreatedChannelSessions;
    pendingCreatedChannelOutput = remainingOutput;
    pendingCreatedChannelJobs = remainingJobs;
    pendingCreatedChannelSessions = remainingSessions;
    return {
      initialJobs: [...jobs.values()],
      initialSessions: [...sessions.values()],
      output
    };
  }

  function clearAgentOutputAfterReconciliation(sessionId: string) {
    // The request scheduled for this terminal notification always receives the
    // next generation. Waiting for it also avoids clearing during an older
    // in-flight read that began before the terminal transaction committed.
    if (!(sessionId in agentOutput)) return;
    pendingAgentOutputClearGenerations = {
      ...pendingAgentOutputClearGenerations,
      [sessionId]: transcriptLoadGeneration + 1
    };
  }

  function clearReconciledAgentOutput(generation: number) {
    const sessionIds = Object.entries(pendingAgentOutputClearGenerations)
      .filter(([, clearGeneration]) => generation >= clearGeneration)
      .map(([sessionId]) => sessionId);
    if (sessionIds.length === 0) return;

    const sessionsToClear = new Set(sessionIds);
    agentOutput = Object.fromEntries(
      Object.entries(agentOutput).filter(([sessionId]) => !sessionsToClear.has(sessionId))
    );
    pendingAgentOutputClearGenerations = Object.fromEntries(
      Object.entries(pendingAgentOutputClearGenerations)
        .filter(([sessionId]) => !sessionsToClear.has(sessionId))
    );
  }

  function terminalSessionId(event: ChannelEvent): string | null {
    switch (event.type) {
      case "turn_finished":
      case "turn_failed":
      case "turn_interrupted":
        return event.agent_session_id;
      default:
        return null;
    }
  }

  function mergeTranscriptEvents(existingEvents: ChannelEvent[], incomingEvents: ChannelEvent[]): ChannelEvent[] {
    const eventsById = new Map(existingEvents.map((event) => [event.id, event]));
    for (const event of incomingEvents) eventsById.set(event.id, event);
    return [...eventsById.values()].sort((left, right) => left.seq - right.seq);
  }

  function isKnownSelectedChannelSession(sessionId: string): boolean {
    return activeMembers.some(({ agent_session_id }) => agent_session_id === sessionId);
  }

  function persistSelectedChannel(channelId: string | null) {
    if (channelId) window.localStorage.setItem(selectedChannelStorageKey, channelId);
    // Preserve an explicit Home choice. A missing key remains the legacy
    // first-launch state, which selects the first available conversation.
    else window.localStorage.setItem(selectedChannelStorageKey, noSelectedChannelStorageValue);
  }

  function restoreChannelReadSequences(): Record<string, number> {
    const savedSequences = window.localStorage.getItem(channelReadSequencesStorageKey);
    if (!savedSequences) return {};

    try {
      const parsed = JSON.parse(savedSequences);
      if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return {};

      return Object.fromEntries(
        Object.entries(parsed).filter(([, sequence]) => (
          typeof sequence === "number" && Number.isSafeInteger(sequence) && sequence >= 0
        ))
      ) as Record<string, number>;
    } catch {
      return {};
    }
  }

  function persistChannelReadSequences() {
    window.localStorage.setItem(channelReadSequencesStorageKey, JSON.stringify(channelReadSequences));
  }

  function markChannelRead(channelId: string, events: ChannelEvent[]) {
    const newestSequence = events.reduce((highestSequence, event) => Math.max(highestSequence, event.seq), 0);
    if (newestSequence > (channelReadSequences[channelId] ?? 0)) {
      channelReadSequences = { ...channelReadSequences, [channelId]: newestSequence };
      persistChannelReadSequences();
    }
    // A selected, visible transcript has no unread replies even when it has no
    // events yet. Invalidate an in-flight count that used the prior cursor.
    unreadCountUpdateGeneration += 1;
    unreadMessageCounts = { ...unreadMessageCounts, [channelId]: 0 };
  }

  function forgetChannelReadState(channelId: string) {
    const { [channelId]: _discardedReadSequence, ...remainingReadSequences } = channelReadSequences;
    const { [channelId]: _discardedUnreadCount, ...remainingUnreadCounts } = unreadMessageCounts;
    channelReadSequences = remainingReadSequences;
    unreadMessageCounts = remainingUnreadCounts;
    unreadCountUpdateGeneration += 1;
    persistChannelReadSequences();
  }

  async function refreshUnreadMessageCounts(channelSummaries: ChannelSummary[]) {
    const generation = ++unreadCountLoadGeneration;
    const observedUpdateGeneration = unreadCountUpdateGeneration;
    const channelIds = channelSummaries.map(({ channel }) => channel.id);
    const readSequences = Object.fromEntries(channelIds.map((channelId) => [
      channelId,
      channelReadSequences[channelId] ?? 0
    ]));

    try {
      const counts = await Promise.all(channelIds.map(async (channelId) => [
        channelId,
        (await tauriClient.getChannelUnreadCount({
          channel_id: channelId,
          after_seq: readSequences[channelId]
        })).unread_count
      ] as const));
      if (generation !== unreadCountLoadGeneration) return;
      if (observedUpdateGeneration !== unreadCountUpdateGeneration) {
        void refreshUnreadMessageCounts(channelSummaries);
        return;
      }

      unreadMessageCounts = Object.fromEntries(counts.map(([channelId, unreadCount]) => [
        channelId,
        channelId === selectedChannelId && document.visibilityState === "visible" ? 0 : unreadCount
      ]));
    } catch {
      // The conversation remains usable when the nonessential badge query is
      // unavailable. The next workspace reconciliation retries it.
    }
  }

  function resizeSidebar(width: number) {
    const constrainedWidth = Math.min(maximumSidebarWidth, Math.max(minimumSidebarWidth, width));
    sidebarWidth = constrainedWidth;
    window.localStorage.setItem(sidebarWidthStorageKey, String(constrainedWidth));
  }

  function clearActiveChannelSelection() {
    // Invalidate detail reads before emptying route state so a late response
    // cannot repopulate a conversation after the user returns Home.
    transcriptLoadGeneration += 1;
    selectedChannelId = null;
    transcript = [];
    transcriptMembers = [];
    historicalAgentUsers = [];
    sessions = {};
    clearAllAgentOutput();
    knownJobs = {};
    inviteError = null;
    showInviteAgentDialog = false;
    inviteDialogChannelId = null;
    isLoadingTranscript = false;
    isLoadingEarlierTranscript = false;
    hasLoadedChannelDetails = false;
    olderTranscriptCursor = null;
    hasOlderTranscriptEvents = false;
    showMembers = false;
    persistSelectedChannel(null);
  }

  async function loadActiveChannel(
    channelId: string,
    { cursor = null, append = false }: { cursor?: number | null; append?: boolean } = {}
  ) {
    // Only the newest request may update visible channel state. This prevents a
    // slow response for a previous channel or page from replacing current data.
    const generation = ++transcriptLoadGeneration;
    if (append) isLoadingEarlierTranscript = true;
    else {
      isLoadingTranscript = true;
      isLoadingEarlierTranscript = false;
    }

    try {
      const response = await tauriClient.listChannelEvents({
        channel_id: channelId,
        page: { cursor, direction: "before", limit: transcriptPageSize }
      });
      const sessionResponses = await Promise.all(response.members.map(({ agent_user }) => tauriClient.getAgentSession({
        channel_id: channelId,
        agent_user_id: agent_user.id
      })));

      if (generation !== transcriptLoadGeneration || channelId !== selectedChannelId) return;

      const canonicalTranscript = append
        ? mergeTranscriptEvents(transcript, response.page.events)
        : mergeTranscriptEvents([], response.page.events);
      transcript = canonicalTranscript;
      transcriptMembers = response.members;
      // The backend directory includes deactivated profiles. The active-member
      // fallback only protects an already-open development WebView during a
      // code reload; every current backend response supplies the full list.
      historicalAgentUsers = response.historical_agent_users
        ?? response.members.map(({ agent_user }) => agent_user);
      const canonicalSessions = Object.fromEntries(sessionResponses.map(({ session }) => [session.id, session]));
      sessions = canonicalSessions;
      if (!append) reconcileKnownJobs(canonicalTranscript, canonicalSessions);
      if (!append && seededChannelOutputSessionIds.length > 0) {
        const terminalSeededOutputSessionIds = seededChannelOutputSessionIds.filter((sessionId) => {
          const status = canonicalSessions[sessionId]?.status;
          return status === "idle" || status === "failed";
        });
        if (terminalSeededOutputSessionIds.length > 0) {
          const terminalSessionIds = new Set(terminalSeededOutputSessionIds);
          agentOutput = Object.fromEntries(
            Object.entries(agentOutput).filter(([sessionId]) => !terminalSessionIds.has(sessionId))
          );
          seededChannelOutputSessionIds = seededChannelOutputSessionIds.filter(
            (sessionId) => !terminalSessionIds.has(sessionId)
          );
        }
      }
      // Apply the saved message and remove its streaming predecessor in the
      // same Svelte update, rather than briefly leaving a blank transcript.
      // An older-page request cannot contain the final message at the newest
      // end of the transcript, so it must not consume this handoff.
      if (!append) clearReconciledAgentOutput(generation);
      if (!append && document.visibilityState === "visible") markChannelRead(channelId, response.page.events);
      hasLoadedChannelDetails = true;
      olderTranscriptCursor = response.page.next_cursor;
      hasOlderTranscriptEvents = response.page.has_more;
      appError = null;
    } catch (error) {
      if (generation === transcriptLoadGeneration && channelId === selectedChannelId) appError = toSafeAppError(error);
    } finally {
      if (generation === transcriptLoadGeneration) {
        if (append) isLoadingEarlierTranscript = false;
        else isLoadingTranscript = false;
      }
    }
  }

  async function loadEarlierTranscript() {
    if (!selectedChannelId || !hasOlderTranscriptEvents || olderTranscriptCursor === null || isLoadingEarlierTranscript) return;
    await loadActiveChannel(selectedChannelId, { cursor: olderTranscriptCursor, append: true });
  }

  async function selectChannel(channelId: string, seed: ChannelSelectionSeed | null = null) {
    const channel = conversations.find(({ channel: candidate }) => candidate.id === channelId);
    if (!channel) return;
    if (channelId === selectedChannelId) {
      await loadActiveChannel(channelId);
      return;
    }

    // Clear every channel-scoped cache before loading the next canonical snapshot.
    selectedChannelId = channelId;
    showInviteAgentDialog = false;
    inviteDialogChannelId = null;
    transcript = [];
    transcriptMembers = [];
    historicalAgentUsers = [];
    sessions = {};
    clearAllAgentOutput();
    knownJobs = {};
    if (seed) {
      const createdChannelState = consumeCreatedChannelState(channelId, seed);
      sessions = Object.fromEntries(createdChannelState.initialSessions.map((session) => [session.id, session]));
      knownJobs = Object.fromEntries(createdChannelState.initialJobs.map((job) => [job.id, jobActivityFromJob(job)]));
      agentOutput = createdChannelState.output;
      seededChannelOutputSessionIds = Object.keys(agentOutput);
    }
    inviteError = null;
    hasLoadedChannelDetails = false;
    olderTranscriptCursor = null;
    hasOlderTranscriptEvents = false;
    persistSelectedChannel(channelId);
    await loadActiveChannel(channelId);
  }

  async function loadWorkspace({
    resetAgentOutput = true,
    preferredChannelId = null,
    preferredChannelSeed = null
  }: {
    resetAgentOutput?: boolean;
    preferredChannelId?: string | null;
    preferredChannelSeed?: ChannelSelectionSeed | null;
  } = {}) {
    // Workspace reads are intentionally independent of Codex availability so the
    // user can still browse durable data while dispatch is unavailable.
    const generation = ++workspaceLoadGeneration;
    isLoadingWorkspace = true;
    if (resetAgentOutput) clearAllAgentOutput();

    try {
      const [availabilityResponse, channelResponse, agentUserResponse] = await Promise.all([
        tauriClient.getCodexAvailability(),
        tauriClient.listChannels(),
        tauriClient.listAgentUsers()
      ]);
      if (generation !== workspaceLoadGeneration) return;

      availability = availabilityResponse.availability;
      channels = channelResponse.channels;
      directMessages = channelResponse.direct_messages ?? [];
      const workspaceChannelIds = new Set(channelResponse.channels.map(({ channel }) => channel.id));
      unreadMessageCounts = Object.fromEntries(
        Object.entries(unreadMessageCounts).filter(([channelId]) => workspaceChannelIds.has(channelId))
      );
      agentUsers = agentUserResponse.agent_users;
      synchronizeAgentAvatarColors(agentUsers);
      appError = null;
      const workspaceConversations = [
        ...channelResponse.channels,
        ...(channelResponse.direct_messages ?? []).map(({ channel }) => channel)
      ];
      const savedChannelPreference = window.localStorage.getItem(selectedChannelStorageKey);
      const hasExplicitWelcomePreference = savedChannelPreference === noSelectedChannelStorageValue;
      const rememberedChannelId = hasExplicitWelcomePreference ? null : savedChannelPreference;
      const usableChannelId = [
        preferredChannelId,
        selectedChannelId,
        rememberedChannelId,
        ...(hasExplicitWelcomePreference ? [] : [workspaceConversations[0]?.channel.id])
      ]
        .find((channelId): channelId is string => Boolean(channelId && workspaceConversations.some(({ channel }) => channel.id === channelId)));

      if (usableChannelId) {
        const selectionSeed = usableChannelId === preferredChannelId ? preferredChannelSeed : null;
        if (usableChannelId !== selectedChannelId) await selectChannel(usableChannelId, selectionSeed);
        else await loadActiveChannel(usableChannelId);
      } else {
        clearActiveChannelSelection();
      }
      void refreshUnreadMessageCounts(channelResponse.channels);
    } catch (error) {
      if (generation === workspaceLoadGeneration) appError = toSafeAppError(error);
    } finally {
      if (generation === workspaceLoadGeneration) isLoadingWorkspace = false;
    }
  }

  async function recheckAvailability() {
    isRechecking = true;
    try {
      availability = (await tauriClient.recheckCodexAvailability()).availability;
      appError = null;
    } catch (error) {
      appError = toSafeAppError(error);
    } finally {
      isRechecking = false;
    }
  }

  async function createAgentUser(details: { displayName: string; model: string; roleSummary: string; instructions: string }): Promise<boolean> {
    // Profile persistence is safe while Codex is unavailable. Channel and
    // invitation writes retain their availability gates because they create
    // runnable workspace state.
    if (isCreatingAgent) return false;

    isCreatingAgent = true;
    createAgentError = null;
    try {
      const response = await tauriClient.createAgentUser({
        display_name: details.displayName,
        model: details.model,
        role_summary: details.roleSummary,
        instructions: details.instructions
      });
      // A workspace response started before this write must not overwrite the
      // returned canonical user. The successor read owns loading completion.
      workspaceLoadGeneration += 1;
      agentUsers = [...agentUsers, response.agent_user];
      synchronizeAgentAvatarColors(agentUsers);
      void loadWorkspace({ resetAgentOutput: false });
      // The dialog uses this result to decide whether local form fields may clear.
      return true;
    } catch (error) {
      createAgentError = toSafeAppError(error);
      return false;
    } finally {
      isCreatingAgent = false;
    }
  }

  async function deleteAgentUser(agentUserId: string): Promise<boolean> {
    if (!agentUserId || isDeletingAgent || !agentUsers.some(({ id }) => id === agentUserId)) return false;

    isDeletingAgent = true;
    deleteAgentError = null;
    try {
      await tauriClient.deleteAgentUser({ agent_user_id: agentUserId });

      // Discard reads that began before deletion, then remove navigation state
      // immediately so an old direct-message selection cannot remain visible.
      workspaceLoadGeneration += 1;
      transcriptLoadGeneration += 1;
      const deletedDirectMessage = directMessages.find(({ agent_user }) => agent_user.id === agentUserId);
      agentUsers = agentUsers.filter(({ id }) => id !== agentUserId);
      synchronizeAgentAvatarColors(agentUsers);
      directMessages = directMessages.filter(({ agent_user }) => agent_user.id !== agentUserId);

      if (deletedDirectMessage && selectedChannelId === deletedDirectMessage.channel.channel.id) {
        clearActiveChannelSelection();
      }

      await loadWorkspace({ resetAgentOutput: false });
      return true;
    } catch (error) {
      deleteAgentError = toSafeAppError(error);
      return false;
    } finally {
      isDeletingAgent = false;
    }
  }

  async function saveAgentInstructions(agentUserId: string, instructions: string): Promise<boolean> {
    if (
      !agentUserId
      || isSavingAgentInstructions
      || editInstructionsDialogAgentUserId !== agentUserId
      || !hasLoadedEditAgentInstructions
      || !agentUsers.some(({ id }) => id === agentUserId)
    ) return false;

    isSavingAgentInstructions = true;
    editAgentInstructionsError = null;
    try {
      await tauriClient.updateAgentUserInstructions({
        agent_user_id: agentUserId,
        instructions
      });
      // Keep the private text only while the focused editor is open. Public
      // navigation summaries never include persona instructions.
      editAgentInstructions = instructions;
      return true;
    } catch (error) {
      editAgentInstructionsError = toSafeAppError(error);
      return false;
    } finally {
      isSavingAgentInstructions = false;
    }
  }

  function openDirectMessage(agentUserId: string) {
    const existingDirectMessage = directMessages.find(
      ({ agent_user }) => agent_user.id === agentUserId
    );
    if (existingDirectMessage) {
      void selectChannel(existingDirectMessage.channel.channel.id);
      return;
    }

    void createDirectMessage(agentUserId);
  }

  async function createDirectMessage(agentUserId: string): Promise<boolean> {
    if (isCreatingDirectMessage || !agentUsers.some(({ id }) => id === agentUserId)) return false;
    if (!codexAvailable) {
      appError = { code: "unavailable", message: "Codex is currently unavailable." };
      return false;
    }

    isCreatingDirectMessage = true;
    appError = null;
    try {
      const response = await tauriClient.createDirectMessage({
        agent_user_id: agentUserId,
        working_directory: null
      });
      // Invalidate any workspace read that began before the direct-message
      // write so it cannot erase the returned durable conversation.
      workspaceLoadGeneration += 1;
      directMessages = [
        ...directMessages.filter(({ agent_user }) => agent_user.id !== response.direct_message.agent_user.id),
        response.direct_message
      ];
      await loadWorkspace({ resetAgentOutput: false });
      await selectChannel(response.direct_message.channel.channel.id);
      return true;
    } catch (error) {
      appError = toSafeAppError(error);
      return false;
    } finally {
      isCreatingDirectMessage = false;
    }
  }

  async function setDirectMessageWorkingDirectory(
    channelId: string,
    workingDirectory: string
  ): Promise<boolean> {
    if (!directMessages.some(({ channel }) => channel.channel.id === channelId)) return false;

    appError = null;
    try {
      const response = await tauriClient.setDirectMessageWorkingDirectory({
        channel_id: channelId,
        working_directory: workingDirectory
      });
      // Discard stale navigation reads before replacing this one changed
      // canonical channel. The follow-up read retains member summaries too.
      workspaceLoadGeneration += 1;
      directMessages = directMessages.map((directMessage) => (
        directMessage.channel.channel.id === channelId
          ? {
              ...directMessage,
              channel: { ...directMessage.channel, channel: response.channel }
            }
          : directMessage
      ));
      void loadWorkspace({ resetAgentOutput: false });
      return true;
    } catch (error) {
      if (selectedChannelId === channelId) appError = toSafeAppError(error);
      return false;
    }
  }

  async function createChannel(details: {
    name: string;
    agentUserIds: string[];
  }): Promise<boolean> {
    if (!codexAvailable || isCreatingChannel) return false;

    isCreatingChannel = true;
    createChannelError = null;
    try {
      const response = await tauriClient.createChannel({
        name: details.name,
        // Workspace channels use the app-managed default directory.
        working_directory: null,
        agent_user_ids: details.agentUserIds
      });
      await loadWorkspace({
        resetAgentOutput: false,
        preferredChannelId: response.channel.id,
        preferredChannelSeed: {
          initialJobs: response.initial_jobs,
          initialSessions: response.initial_sessions
        }
      });
      return true;
    } catch (error) {
      createChannelError = toSafeAppError(error);
      return false;
    } finally {
      isCreatingChannel = false;
      pendingCreatedChannelOutput = {};
      pendingCreatedChannelJobs = {};
      pendingCreatedChannelSessions = {};
    }
  }

  async function deleteChannel(channelId: string): Promise<boolean> {
    if (!channelId || isDeletingChannel || !channels.some(({ channel }) => channel.id === channelId)) return false;

    isDeletingChannel = true;
    deleteChannelError = null;
    try {
      await tauriClient.deleteChannel({ channel_id: channelId });

      // Invalidate in-flight detail reads before the deletion is reflected in
      // navigation. A late transcript response must not restore erased data.
      transcriptLoadGeneration += 1;
      workspaceLoadGeneration += 1;
      forgetChannelReadState(channelId);
      if (selectedChannelId === channelId) {
        clearActiveChannelSelection();
      }
      await loadWorkspace({ resetAgentOutput: false });
      return true;
    } catch (error) {
      deleteChannelError = toSafeAppError(error);
      return false;
    } finally {
      isDeletingChannel = false;
    }
  }

  async function inviteAgentToChannel(channelId: string, agentUserId: string): Promise<boolean> {
    if (!channelId || !agentUserId || !codexAvailable || isInvitingAgent) return false;

    isInvitingAgent = true;
    inviteError = null;
    try {
      const response = await tauriClient.inviteAgentToChannel({
        channel_id: channelId,
        agent_user_id: agentUserId
      });
      if (selectedChannelId === channelId) {
        sessions = { ...sessions, [response.session.id]: response.session };
      }
      await loadWorkspace({ resetAgentOutput: false });
      return true;
    } catch (error) {
      inviteError = toSafeAppError(error);
      return false;
    } finally {
      isInvitingAgent = false;
    }
  }

  async function sendMessage(text: string, addressedAgentUserIds: string[]): Promise<boolean> {
    // Capture the selected channel before awaiting. A response for a channel the
    // user has left must not clear the composer now shown for another channel.
    const requestChannelId = selectedChannelId;
    if (!requestChannelId || !selectedChannel || selectedChannel.channel.id !== requestChannelId || !text || !canDispatch) return false;

    postingChannelIds = [...postingChannelIds, requestChannelId];
    try {
      const response = await tauriClient.postChannelMessage({
        channel_id: requestChannelId,
        text,
        addressed_agent_user_ids: addressedAgentUserIds
      });
      if (selectedChannelId !== requestChannelId) return false;

      knownJobs = {
        ...knownJobs,
        ...Object.fromEntries(response.jobs.map((job) => [job.id, jobActivityFromJob(job)]))
      };
      await loadActiveChannel(requestChannelId);
      if (selectedChannelId !== requestChannelId) return false;

      return true;
    } catch (error) {
      if (selectedChannelId === requestChannelId) appError = toSafeAppError(error);
      return false;
    } finally {
      postingChannelIds = postingChannelIds.filter((channelId) => channelId !== requestChannelId);
    }
  }

  function clearCreateAgentError() {
    createAgentError = null;
  }

  // This temporary trace writes only the selected durable ID and native dialog
  // state to the local Rust log. It never includes chat text. The command
  // safely fails in browser tests, where no Tauri backend exists.
  function logDeleteConfirmationDiagnostic(
    target: DeleteConfirmationTarget,
    targetId: string | null,
    stage: DeleteConfirmationDiagnosticStage,
    dialogOpen: boolean
  ) {
    if (!targetId) return;
    void tauriClient.logDeleteConfirmationDiagnostic({
      target,
      target_id: targetId,
      stage,
      dialog_open: dialogOpen
    }).catch((error: unknown) => {
      console.debug("Delete confirmation diagnostic could not reach Tauri.", error);
    });
  }

  function closeCreateAgentDialog() {
    showCreateAgentDialog = false;
    clearCreateAgentError();
  }

  function clearEditAgentInstructionsError() {
    editAgentInstructionsError = null;
  }

  function openEditAgentInstructionsDialog(agentUserId: string) {
    if (isLoadingEditAgentInstructions || !agentUsers.some(({ id }) => id === agentUserId)) return;

    const generation = ++editAgentInstructionsLoadGeneration;
    editInstructionsDialogAgentUserId = agentUserId;
    editAgentInstructions = "";
    hasLoadedEditAgentInstructions = false;
    editAgentInstructionsError = null;
    isLoadingEditAgentInstructions = true;
    showEditAgentInstructionsDialog = true;

    void tauriClient.getAgentUserInstructions({ agent_user_id: agentUserId })
      .then((response) => {
        if (generation !== editAgentInstructionsLoadGeneration) return;
        editAgentInstructions = response.instructions;
        hasLoadedEditAgentInstructions = true;
      })
      .catch((error: unknown) => {
        if (generation === editAgentInstructionsLoadGeneration) {
          editAgentInstructionsError = toSafeAppError(error);
        }
      })
      .finally(() => {
        if (generation === editAgentInstructionsLoadGeneration) {
          isLoadingEditAgentInstructions = false;
        }
      });
  }

  function closeEditAgentInstructionsDialog() {
    editAgentInstructionsLoadGeneration += 1;
    showEditAgentInstructionsDialog = false;
    editInstructionsDialogAgentUserId = null;
    editAgentInstructions = "";
    hasLoadedEditAgentInstructions = false;
    editAgentInstructionsError = null;
    isLoadingEditAgentInstructions = false;
  }

  function openDeleteAgentDialog(agentUserId: string) {
    logDeleteConfirmationDiagnostic("agent", agentUserId, "context_action_selected", false);
    if (!agentUsers.some(({ id }) => id === agentUserId)) {
      logDeleteConfirmationDiagnostic("agent", agentUserId, "route_rejected_missing_target", false);
      return;
    }
    deleteDialogAgentUserId = agentUserId;
    deleteAgentError = null;
    showDeleteAgentDialog = true;
    logDeleteConfirmationDiagnostic("agent", agentUserId, "route_opening", false);
  }

  function closeDeleteAgentDialog() {
    logDeleteConfirmationDiagnostic("agent", deleteDialogAgentUserId, "route_closing", false);
    showDeleteAgentDialog = false;
    deleteDialogAgentUserId = null;
    deleteAgentError = null;
  }

  function openCreateChannelDialog() {
    clearCreateChannelError();
    showCreateChannelDialog = true;
  }

  function closeCreateChannelDialog() {
    showCreateChannelDialog = false;
    clearCreateChannelError();
  }

  function openDeleteChannelDialog(channelId: string) {
    logDeleteConfirmationDiagnostic("channel", channelId, "context_action_selected", false);
    if (!channels.some(({ channel }) => channel.id === channelId)) {
      logDeleteConfirmationDiagnostic("channel", channelId, "route_rejected_missing_target", false);
      return;
    }
    deleteDialogChannelId = channelId;
    deleteChannelError = null;
    showDeleteChannelDialog = true;
    logDeleteConfirmationDiagnostic("channel", channelId, "route_opening", false);
  }

  function openSelectedChannelDeleteDialog() {
    if (!selectedChannel || isDirectMessage) return;
    openDeleteChannelDialog(selectedChannel.channel.id);
  }

  function closeDeleteChannelDialog() {
    logDeleteConfirmationDiagnostic("channel", deleteDialogChannelId, "route_closing", false);
    showDeleteChannelDialog = false;
    deleteDialogChannelId = null;
    deleteChannelError = null;
  }

  function clearCreateChannelError() {
    createChannelError = null;
  }

  function clearInviteError() {
    inviteError = null;
  }

  function openInviteAgentDialog() {
    if (!selectedChannel || isDirectMessage) return;
    inviteDialogChannelId = selectedChannel.channel.id;
    clearInviteError();
    showInviteAgentDialog = true;
  }

  function closeInviteAgentDialog() {
    showInviteAgentDialog = false;
    inviteDialogChannelId = null;
    clearInviteError();
  }

  function scheduleReconciliation() {
    if (!selectedChannelId || reconcileTimer) return;
    reconcileTimer = setTimeout(() => {
      reconcileTimer = undefined;
      if (selectedChannelId) void loadActiveChannel(selectedChannelId);
    }, 100);
  }

  function handleFrontendEvent(event: FrontendEvent) {
    if (event.name === "agent-output") {
      // Agent output is transient display data, not a durable transcript event.
      if (!selectedChannelId
        || event.payload.channel_id !== selectedChannelId
        || !isKnownSelectedChannelSession(event.payload.agent_session_id)) {
        if (isCreatingChannel && event.payload.channel_id !== selectedChannelId) {
          bufferCreatedChannelOutput(
            event.payload.channel_id,
            event.payload.agent_session_id,
            event.payload.delta
          );
        }
        return;
      }
      const currentOutput = agentOutput[event.payload.agent_session_id] ?? "";
      if (utf8ByteLength(currentOutput) + utf8ByteLength(event.payload.delta) > MAX_AGENT_OUTPUT_DELTA_BYTES) return;
      agentOutput = {
        ...agentOutput,
        [event.payload.agent_session_id]: `${currentOutput}${event.payload.delta}`
      };
      return;
    }

    const eventChannelId = event.name === "channel-event-created"
      ? event.payload.event.channel_id
      : event.name === "agent-job-updated"
        ? event.payload.channel_id
        : event.payload.session.channel_id;
    if (event.name === "channel-event-created"
      && event.payload.event.type === "message"
      && event.payload.event.author_type === "agent_user"
      && channels.some(({ channel }) => channel.id === eventChannelId)) {
      const isVisibleSelectedChannel = eventChannelId === selectedChannelId
        && document.visibilityState === "visible";
      if (isVisibleSelectedChannel) {
        // This event is emitted only after its durable commit. Record it as
        // read now so switching channels before the scheduled reconciliation
        // cannot turn a reply the user was viewing into a lost badge update.
        markChannelRead(eventChannelId, [event.payload.event]);
      } else {
        // A selected channel is not read while the desktop window is hidden.
        // Keep its reply unread until a visible transcript refresh observes it.
        unreadCountUpdateGeneration += 1;
        unreadMessageCounts = {
          ...unreadMessageCounts,
          [eventChannelId]: (unreadMessageCounts[eventChannelId] ?? 0) + 1
        };
      }
    }
    if (!selectedChannelId || eventChannelId !== selectedChannelId) {
      if (isCreatingChannel) {
        if (event.name === "agent-job-updated") {
          bufferCreatedChannelJob(eventChannelId, event.payload.job);
        } else if (event.name === "agent-session-updated") {
          bufferCreatedChannelSession(eventChannelId, event.payload.session);
        }
      }
      return;
    }

    if (event.name === "channel-event-created") {
      // A lifecycle record is the durable fallback when its matching live job
      // notification was missed. Remember its terminal state so an older
      // queued update cannot keep the activity indicator alive after the
      // canonical reconciliation completes.
      const lifecycleJob = jobActivityFromEvent(event.payload.event);
      if (lifecycleJob) knownJobs = { ...knownJobs, [lifecycleJob.id]: lifecycleJob };
      const completedSessionId = terminalSessionId(event.payload.event);
      if (completedSessionId) clearAgentOutputAfterReconciliation(completedSessionId);
    } else if (event.name === "agent-job-updated") {
      const job = jobActivityFromJob(event.payload.job);
      knownJobs = { ...knownJobs, [job.id]: job };
      if (job.status === "completed" || job.status === "failed" || job.status === "interrupted") {
        clearAgentOutputAfterReconciliation(job.agentSessionId);
      }
    } else {
      sessions = { ...sessions, [event.payload.session.id]: event.payload.session };
    }
    // Durable notifications are hints only; re-read canonical data rather than
    // reconstructing history from event-delivery order.
    scheduleReconciliation();
  }

  onMount(() => {
    // Reconnect and visibility changes both re-read the durable source of truth.
    if (window.matchMedia("(max-width: 680px)").matches) showMembers = false;

    const savedSidebarWidth = window.localStorage.getItem(sidebarWidthStorageKey);
    if (savedSidebarWidth !== null) {
      const parsedSidebarWidth = Number(savedSidebarWidth);
      if (Number.isFinite(parsedSidebarWidth)) resizeSidebar(parsedSidebarWidth);
    }
    channelReadSequences = restoreChannelReadSequences();
    agentAvatarColors = restoreAgentAvatarColors();

    let disposed = false;
    let unlisten: (() => void) | undefined;
    const reconnect = () => void loadWorkspace();
    const visibilityReconnect = () => {
      if (document.visibilityState === "visible") reconnect();
    };
    void listenToFrontendEvents(handleFrontendEvent)
      .then((cleanup) => {
        if (disposed) cleanup();
        else unlisten = cleanup;
      })
      .catch((error) => {
        if (!disposed) appError = toSafeAppError(error);
      });
    window.addEventListener("online", reconnect);
    document.addEventListener("visibilitychange", visibilityReconnect);
    void loadWorkspace();

    return () => {
      disposed = true;
      window.removeEventListener("online", reconnect);
      document.removeEventListener("visibilitychange", visibilityReconnect);
      if (reconcileTimer) clearTimeout(reconcileTimer);
      unlisten?.();
    };
  });

</script>

<svelte:head>
  <title>Swack — Team chat</title>
  <meta name="description" content="A calm place for your team to talk." />
</svelte:head>

<main
  class:members-open={showMembers && selectedChannel !== null}
  class="app-shell"
  style={`--sidebar-width: ${sidebarWidth}px`}
>
  <!-- Workspace navigation: channel selection and agent-user overview. -->
  <ChatSidebar
    {channels}
    {unreadMessageCounts}
    {directMessages}
    {agentUsers}
    {agentAvatarColors}
    {selectedChannelId}
    {isLoadingWorkspace}
    {codexAvailable}
    {sidebarWidth}
    sidebarMinWidth={minimumSidebarWidth}
    sidebarMaxWidth={maximumSidebarWidth}
    onShowWelcome={clearActiveChannelSelection}
    onSelectChannel={(channelId) => void selectChannel(channelId)}
    onResizeSidebar={resizeSidebar}
    onOpenCreateChannel={openCreateChannelDialog}
    onOpenCreateAgent={() => showCreateAgentDialog = true}
    onOpenDirectMessage={openDirectMessage}
    onOpenEditAgent={openEditAgentInstructionsDialog}
    onDeleteContextMenuDiagnostic={(target, targetId, stage) => logDeleteConfirmationDiagnostic(
      target, targetId, stage, false
    )}
    onOpenDeleteAgent={openDeleteAgentDialog}
    onOpenDeleteChannel={openDeleteChannelDialog}
  />

  {#if selectedChannel}
    <!-- Main channel surface: header, durable transcript, and local composer. -->
    <section class="conversation" aria-label={"Conversation " + activeChannelName}>
      <!-- Channel identity, availability, invitation, and member-panel controls. -->
      <ChannelHeader
        {selectedChannel}
        {activeChannelName}
        {isDirectMessage}
        {activeMembers}
        {agentAvatarColors}
        {availability}
        {isRechecking}
        onOpenInvite={openInviteAgentDialog}
        onOpenDelete={openSelectedChannelDeleteDialog}
        onSetDirectMessageWorkingDirectory={setDirectMessageWorkingDirectory}
        onRecheckAvailability={() => void recheckAvailability()}
        onToggleMembers={() => showMembers = !showMembers}
      />
      <!-- Canonical persisted events plus already-validated transient output. -->
      <ChannelTranscript
        {appError}
        {availability}
        {isRechecking}
        {selectedChannel}
        {activeChannelName}
        {isDirectMessage}
        {activeMembers}
        {historicalAgentUsers}
        {agentAvatarColors}
        {transcript}
        {visibleAgentOutput}
        {workingAgentSessionIds}
        {isLoadingTranscript}
        {hasOlderTranscriptEvents}
        {isLoadingEarlierTranscript}
        onRecheckAvailability={() => void recheckAvailability()}
        onLoadEarlierTranscript={() => void loadEarlierTranscript()}
      />
      <!-- Local draft and @-mention interaction; submits typed intent to the route. -->
      <MessageComposer
        {activeChannelName}
        {activeMembers}
        {agentAvatarColors}
        {isDirectMessage}
        directMessageAgentUserId={selectedDirectMessage?.agent_user.id ?? null}
        {canDispatch}
        {codexAvailable}
        onSend={sendMessage}
      />
    </section>
  {:else}
    <WelcomeScreen
      {appError}
      {isLoadingWorkspace}
      onOpenCreateChannel={openCreateChannelDialog}
      onOpenCreateAgent={() => showCreateAgentDialog = true}
    />
  {/if}

  {#if showMembers && selectedChannel}
    <!-- Optional channel-member side panel. -->
    <MembersPanel
      {activeMembers}
      {sessions}
      {agentAvatarColors}
      onClose={() => showMembers = false}
    />
  {/if}
</main>

<!-- Focused persona-creation flow; all command and canonical state stay here. -->
<CreateAgentDialog
  open={showCreateAgentDialog}
  {codexAvailable}
  {createAgentError}
  {isCreatingAgent}
  onClose={closeCreateAgentDialog}
  onCreateAgent={createAgentUser}
  onClearCreateAgentError={clearCreateAgentError}
/>

<!-- Private persona editing stays focused to one active agent profile. -->
<EditAgentInstructionsDialog
  open={showEditAgentInstructionsDialog}
  agentUser={editInstructionsDialogAgentUser}
  instructions={editAgentInstructions}
  error={editAgentInstructionsError}
  isLoadingInstructions={isLoadingEditAgentInstructions}
  hasLoadedInstructions={hasLoadedEditAgentInstructions}
  isSaving={isSavingAgentInstructions}
  onClose={closeEditAgentInstructionsDialog}
  onSaveInstructions={saveAgentInstructions}
  onClearError={clearEditAgentInstructionsError}
/>

<!-- Agent deletion is opened only from the sidebar's agent context menu. -->
<DeleteAgentDialog
  open={showDeleteAgentDialog}
  agentUser={deleteDialogAgentUser}
  error={deleteAgentError}
  {isDeletingAgent}
  onClose={closeDeleteAgentDialog}
  onDeleteAgent={deleteAgentUser}
  onDialogDiagnostic={(stage, dialogOpen) => logDeleteConfirmationDiagnostic(
    "agent", deleteDialogAgentUserId, stage, dialogOpen
  )}
/>

<!-- A durable channel gets its own focused creation form. -->
<CreateChannelDialog
  open={showCreateChannelDialog}
  {codexAvailable}
  availableAgentUsers={agentUsers}
  {createChannelError}
  {isCreatingChannel}
  onClose={closeCreateChannelDialog}
  onCreateChannel={createChannel}
  onClearCreateChannelError={clearCreateChannelError}
/>

<!-- Permanent workspace-channel removal always requires focused confirmation. -->
<DeleteChannelDialog
  open={showDeleteChannelDialog}
  channel={deleteDialogChannel}
  error={deleteChannelError}
  {isDeletingChannel}
  onClose={closeDeleteChannelDialog}
  onDeleteChannel={deleteChannel}
  onDialogDiagnostic={(stage, dialogOpen) => logDeleteConfirmationDiagnostic(
    "channel", deleteDialogChannelId, stage, dialogOpen
  )}
/>

<!-- Route-controlled native dialog for invitations to one workspace channel. -->
<InviteAgentDialog
  open={showInviteAgentDialog}
  {codexAvailable}
  channel={inviteDialogChannel}
  {availableInvitees}
  {inviteError}
  {isInvitingAgent}
  onClose={closeInviteAgentDialog}
  onInviteAgent={inviteAgentToChannel}
  onClearInviteError={clearInviteError}
/>
