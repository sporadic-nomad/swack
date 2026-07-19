<script lang="ts">
  import { onMount, tick } from "svelte";
  import {
    listenToFrontendEvents,
    MAX_AGENT_OUTPUT_DELTA_BYTES,
    tauriClient,
    toSafeAppError,
    utf8ByteLength,
    type AgentSession,
    type AgentJob,
    type AgentJobStatus,
    type AgentUser,
    type ChannelEvent,
    type ChannelMemberSummary,
    type ChannelSummary,
    type CodexAvailability,
    type FrontendEvent,
    type AppError,
    type SanitizedFailure
  } from "$lib/tauri-client";

  const selectedChannelStorageKey = "swack.selected-channel-id";
  const avatarColors = ["#f2b25f", "#a77af4", "#f3847e", "#70b6c4", "#dc82aa", "#89a971"];
  const transcriptPageSize = 100;

  type JobDisplay = {
    id: string;
    agentSessionId: string;
    triggerEventSeq: number;
    status: AgentJobStatus;
    failure: SanitizedFailure | null;
    attemptCount: number | null;
  };

  type MentionTrigger = {
    start: number;
    end: number;
    query: string;
  };

  let channels = $state<ChannelSummary[]>([]);
  let agentUsers = $state<AgentUser[]>([]);
  let selectedChannelId = $state<string | null>(null);
  let transcript = $state<ChannelEvent[]>([]);
  let transcriptMembers = $state<ChannelMemberSummary[]>([]);
  let sessions = $state<Record<string, AgentSession>>({});
  let agentOutput = $state<Record<string, string>>({});
  let availability = $state<CodexAvailability | null>(null);
  let appError = $state<AppError | null>(null);
  let createAgentError = $state<AppError | null>(null);
  let createChannelError = $state<AppError | null>(null);
  let inviteError = $state<AppError | null>(null);
  let retryErrors = $state<Record<string, AppError>>({});
  let draft = $state("");
  let draftCursor = $state(0);
  let mentionSelectionIndex = $state(0);
  let composerTextarea = $state<HTMLTextAreaElement | undefined>(undefined);
  let agentDisplayName = $state("");
  let agentModel = $state("");
  let agentInstructions = $state("");
  let channelName = $state("");
  let channelWorkingDirectory = $state("");
  let inviteAgentUserId = $state("");
  let knownJobs = $state<Record<string, JobDisplay>>({});
  let retryingJobIds = $state<string[]>([]);
  let showMembers = $state(true);
  let showWorkspaceSetup = $state(false);
  let workspaceSetupDialog = $state<HTMLDialogElement | null>(null);
  let isLoadingWorkspace = $state(true);
  let isLoadingTranscript = $state(false);
  let isLoadingEarlierTranscript = $state(false);
  let postingChannelIds = $state<string[]>([]);
  let isRechecking = $state(false);
  let isCreatingAgent = $state(false);
  let isCreatingChannel = $state(false);
  let isInvitingAgent = $state(false);
  let hasLoadedChannelDetails = $state(false);
  let olderTranscriptCursor = $state<number | null>(null);
  let hasOlderTranscriptEvents = $state(false);

  let workspaceLoadGeneration = 0;
  let transcriptLoadGeneration = 0;
  let reconcileTimer: ReturnType<typeof setTimeout> | undefined;

  let selectedChannel = $derived(channels.find(({ channel }) => channel.id === selectedChannelId) ?? null);
  let activeMembers = $derived(hasLoadedChannelDetails ? transcriptMembers : selectedChannel?.members ?? []);
  let activeChannelName = $derived(selectedChannel?.channel.name ?? "channel");
  let codexAvailable = $derived(availability?.state === "available");
  let isPosting = $derived(Boolean(selectedChannelId && postingChannelIds.includes(selectedChannelId)));
  let canDispatch = $derived(Boolean(selectedChannel && codexAvailable && !isPosting));
  let activeMention = $derived(findMentionTrigger(draft, draftCursor));
  let mentionSuggestions = $derived(
    activeMention
      ? activeMembers
        .filter(({ agent_user }) => agent_user.display_name.toLocaleLowerCase().includes(activeMention.query.toLocaleLowerCase()))
        .slice(0, 6)
      : []
  );
  let visibleAgentOutput = $derived(Object.entries(agentOutput).filter(([, delta]) => delta.length > 0));
  let availableInvitees = $derived(agentUsers.filter((agentUser) => !activeMembers.some(
    ({ agent_user }) => agent_user.id === agentUser.id
  )));
  let visibleJobs = $derived(
    Object.values({ ...jobsFromTranscript(transcript), ...knownJobs })
      .filter((job) => activeMembers.some(({ agent_session_id }) => agent_session_id === job.agentSessionId))
      .sort((left, right) => right.triggerEventSeq - left.triggerEventSeq)
  );

  function initials(name: string): string {
    return name.split(/\s+/).filter(Boolean).slice(0, 2).map((part) => part[0]).join("").toUpperCase() || "AI";
  }

  function colorFor(identity: string): string {
    let hash = 0;
    for (const character of identity) hash = (hash * 31 + character.charCodeAt(0)) | 0;
    return avatarColors[Math.abs(hash) % avatarColors.length];
  }

  function formatTime(timestamp: string): string {
    const parsed = new Date(timestamp);
    if (Number.isNaN(parsed.getTime())) return "";
    return new Intl.DateTimeFormat("en", { hour: "numeric", minute: "2-digit" }).format(parsed);
  }

  function memberForAgent(agentUserId: string | null): ChannelMemberSummary | undefined {
    return agentUserId ? activeMembers.find(({ agent_user }) => agent_user.id === agentUserId) : undefined;
  }

  function displayAuthor(event: ChannelEvent): string {
    if (event.author_type === "local_user") return "You";
    if (event.author_type === "system") return "Swack";
    return memberForAgent(event.author_agent_user_id)?.agent_user.display_name ?? "Agent";
  }

  function avatarIdentity(event: ChannelEvent): string {
    return event.author_agent_user_id ?? event.author_type;
  }

  function sessionName(sessionId: string): string {
    return activeMembers.find(({ agent_session_id }) => agent_session_id === sessionId)?.agent_user.display_name ?? "Agent";
  }

  function eventSummary(event: ChannelEvent): string {
    switch (event.type) {
      case "tool_started": return `${event.label} started`;
      case "tool_finished": return `${event.label} ${event.outcome}`;
      case "turn_started": return "Agent turn started";
      case "turn_finished": return "Agent turn completed";
      case "turn_failed": return event.failure.message;
      case "turn_interrupted": return "Agent turn was interrupted";
      case "session_rebuilt": return "Saved agent session rebuilt";
      case "message": return event.text;
    }
  }

  function statusCopy(member: ChannelMemberSummary): string {
    return sessions[member.agent_session_id]?.status ?? member.session_status;
  }

  function statusLabel(status: string): string {
    return status.replaceAll("_", " ");
  }

  function jobDisplayFromJob(job: AgentJob): JobDisplay {
    return {
      id: job.id,
      agentSessionId: job.agent_session_id,
      triggerEventSeq: job.trigger_event_seq,
      status: job.status,
      failure: job.failure,
      attemptCount: job.attempt_count
    };
  }

  function jobDisplayFromEvent(event: ChannelEvent): JobDisplay | null {
    if (event.type === "message") return null;

    const base = {
      id: event.agent_job_id,
      agentSessionId: event.agent_session_id,
      triggerEventSeq: "trigger_event_seq" in event ? event.trigger_event_seq : event.seq,
      status: "running" as AgentJobStatus,
      failure: null,
      attemptCount: null
    };
    switch (event.type) {
      case "turn_finished":
        return { ...base, status: "completed" };
      case "turn_failed":
        return { ...base, status: "failed", failure: event.failure };
      case "turn_interrupted":
        return {
          ...base,
          status: "interrupted",
          failure: { code: "interrupted", message: "The turn was interrupted." }
        };
      default:
        return base;
    }
  }

  function jobsFromTranscript(events: ChannelEvent[]): Record<string, JobDisplay> {
    const jobs: Record<string, JobDisplay> = {};
    for (const event of events) {
      const job = jobDisplayFromEvent(event);
      if (job) jobs[job.id] = job;
    }
    return jobs;
  }

  function jobName(job: JobDisplay): string {
    return sessionName(job.agentSessionId);
  }

  function canRetryJob(job: JobDisplay): boolean {
    const session = sessions[job.agentSessionId];
    return codexAvailable
      && session?.status === "failed"
      && (job.status === "failed" || job.status === "interrupted")
      && !retryingJobIds.includes(job.id);
  }

  function clearAgentOutputForSession(sessionId: string) {
    if (!(sessionId in agentOutput)) return;
    const { [sessionId]: _discarded, ...remainingOutput } = agentOutput;
    agentOutput = remainingOutput;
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
    else window.localStorage.removeItem(selectedChannelStorageKey);
  }

  async function loadActiveChannel(
    channelId: string,
    { cursor = null, append = false }: { cursor?: number | null; append?: boolean } = {}
  ) {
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

      transcript = append
        ? mergeTranscriptEvents(transcript, response.page.events)
        : mergeTranscriptEvents([], response.page.events);
      transcriptMembers = response.members;
      sessions = Object.fromEntries(sessionResponses.map(({ session }) => [session.id, session]));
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

  async function selectChannel(channelId: string) {
    const channel = channels.find(({ channel: candidate }) => candidate.id === channelId);
    if (!channel) return;
    if (channelId === selectedChannelId) {
      await loadActiveChannel(channelId);
      return;
    }

    selectedChannelId = channelId;
    transcript = [];
    transcriptMembers = [];
    sessions = {};
    agentOutput = {};
    knownJobs = {};
    retryErrors = {};
    retryingJobIds = [];
    inviteError = null;
    inviteAgentUserId = "";
    hasLoadedChannelDetails = false;
    olderTranscriptCursor = null;
    hasOlderTranscriptEvents = false;
    persistSelectedChannel(channelId);
    await loadActiveChannel(channelId);
  }

  async function loadWorkspace({ resetAgentOutput = true }: { resetAgentOutput?: boolean } = {}) {
    const generation = ++workspaceLoadGeneration;
    isLoadingWorkspace = true;
    if (resetAgentOutput) agentOutput = {};

    try {
      const [availabilityResponse, channelResponse, agentUserResponse] = await Promise.all([
        tauriClient.getCodexAvailability(),
        tauriClient.listChannels(),
        tauriClient.listAgentUsers()
      ]);
      if (generation !== workspaceLoadGeneration) return;

      availability = availabilityResponse.availability;
      channels = channelResponse.channels;
      agentUsers = agentUserResponse.agent_users;
      appError = null;
      const rememberedChannelId = window.localStorage.getItem(selectedChannelStorageKey);
      const usableChannelId = [selectedChannelId, rememberedChannelId, channels[0]?.channel.id]
        .find((channelId): channelId is string => Boolean(channelId && channels.some(({ channel }) => channel.id === channelId)));

      if (usableChannelId) {
        if (usableChannelId !== selectedChannelId) await selectChannel(usableChannelId);
        else await loadActiveChannel(usableChannelId);
      } else {
        selectedChannelId = null;
        transcript = [];
        transcriptMembers = [];
        sessions = {};
        agentOutput = {};
        knownJobs = {};
        retryErrors = {};
        retryingJobIds = [];
        inviteError = null;
        inviteAgentUserId = "";
        hasLoadedChannelDetails = false;
        olderTranscriptCursor = null;
        hasOlderTranscriptEvents = false;
      }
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

  async function createAgentUser() {
    if (!codexAvailable || isCreatingAgent) return;

    isCreatingAgent = true;
    createAgentError = null;
    try {
      const response = await tauriClient.createAgentUser({
        display_name: agentDisplayName,
        model: agentModel,
        instructions: agentInstructions
      });
      agentUsers = [...agentUsers, response.agent_user];
      agentDisplayName = "";
      agentModel = "";
      agentInstructions = "";
    } catch (error) {
      createAgentError = toSafeAppError(error);
    } finally {
      isCreatingAgent = false;
    }
  }

  async function createChannel() {
    if (!codexAvailable || isCreatingChannel) return;

    isCreatingChannel = true;
    createChannelError = null;
    try {
      const response = await tauriClient.createChannel({
        name: channelName,
        working_directory: channelWorkingDirectory
      });
      channelName = "";
      channelWorkingDirectory = "";
      await loadWorkspace({ resetAgentOutput: false });
      await selectChannel(response.channel.id);
    } catch (error) {
      createChannelError = toSafeAppError(error);
    } finally {
      isCreatingChannel = false;
    }
  }

  async function inviteAgentToSelectedChannel() {
    const channelId = selectedChannel?.channel.id;
    if (!channelId || !inviteAgentUserId || !codexAvailable || isInvitingAgent) return;

    isInvitingAgent = true;
    inviteError = null;
    try {
      const response = await tauriClient.inviteAgentToChannel({
        channel_id: channelId,
        agent_user_id: inviteAgentUserId
      });
      sessions = { ...sessions, [response.session.id]: response.session };
      inviteAgentUserId = "";
      await loadWorkspace({ resetAgentOutput: false });
    } catch (error) {
      inviteError = toSafeAppError(error);
    } finally {
      isInvitingAgent = false;
    }
  }

  async function sendMessage() {
    const requestChannelId = selectedChannelId;
    const submittedDraft = draft;
    const text = submittedDraft.trim();
    const submittedTargetAgentUserIds = targetAgentUserIdsForMessage(text);
    if (!requestChannelId || !selectedChannel || selectedChannel.channel.id !== requestChannelId || !text || !canDispatch) return;

    postingChannelIds = [...postingChannelIds, requestChannelId];
    try {
      const response = await tauriClient.postChannelMessage({
        channel_id: requestChannelId,
        text,
        target_agent_user_ids: submittedTargetAgentUserIds
      });
      if (selectedChannelId !== requestChannelId) return;

      knownJobs = {
        ...knownJobs,
        ...Object.fromEntries(response.jobs.map((job) => [job.id, jobDisplayFromJob(job)]))
      };
      if (draft !== submittedDraft) return;

      draft = "";
      await loadActiveChannel(requestChannelId);
    } catch (error) {
      if (selectedChannelId === requestChannelId) appError = toSafeAppError(error);
    } finally {
      postingChannelIds = postingChannelIds.filter((channelId) => channelId !== requestChannelId);
    }
  }

  async function retryAgentJob(job: JobDisplay) {
    if (!canRetryJob(job)) return;

    retryingJobIds = [...retryingJobIds, job.id];
    retryErrors = Object.fromEntries(Object.entries(retryErrors).filter(([jobId]) => jobId !== job.id));
    try {
      const response = await tauriClient.retryAgentJob({ job_id: job.id });
      knownJobs = { ...knownJobs, [response.job.id]: jobDisplayFromJob(response.job) };
      sessions = { ...sessions, [response.session.id]: response.session };
      clearAgentOutputForSession(response.session.id);
      if (selectedChannelId === response.session.channel_id) await loadActiveChannel(response.session.channel_id);
    } catch (error) {
      retryErrors = { ...retryErrors, [job.id]: toSafeAppError(error) };
    } finally {
      retryingJobIds = retryingJobIds.filter((jobId) => jobId !== job.id);
    }
  }

  function clearCreateAgentError() {
    createAgentError = null;
  }

  function clearCreateChannelError() {
    createChannelError = null;
  }

  function clearInviteError() {
    inviteError = null;
  }

  function closeWorkspaceSetup() {
    showWorkspaceSetup = false;
  }

  function isMentionBoundary(character: string): boolean {
    return !character || !/[\p{L}\p{N}_]/u.test(character);
  }

  function findMentionTrigger(text: string, cursor: number): MentionTrigger | null {
    const textBeforeCursor = text.slice(0, cursor);
    const mentionStart = textBeforeCursor.lastIndexOf("@");
    if (mentionStart < 0 || !isMentionBoundary(textBeforeCursor[mentionStart - 1] ?? "")) return null;

    const query = textBeforeCursor.slice(mentionStart + 1);
    if (query.includes("\n") || query.includes("@")) return null;
    return { start: mentionStart, end: cursor, query };
  }

  function targetAgentUserIdsForMessage(text: string): string[] {
    const normalizedText = text.toLocaleLowerCase();
    const membersByLongestName = [...activeMembers]
      .filter(({ agent_user }) => agent_user.display_name.trim().length > 0)
      .sort((left, right) => right.agent_user.display_name.length - left.agent_user.display_name.length);
    const targetAgentUserIds: string[] = [];
    let mentionStart = normalizedText.indexOf("@");

    while (mentionStart >= 0) {
      if (isMentionBoundary(normalizedText[mentionStart - 1] ?? "")) {
        const target = membersByLongestName.find(({ agent_user }) => {
          const mentionName = agent_user.display_name.trim().toLocaleLowerCase();
          const mentionEnd = mentionStart + mentionName.length + 1;
          return normalizedText.startsWith(mentionName, mentionStart + 1)
            && isMentionBoundary(normalizedText[mentionEnd] ?? "");
        });
        if (target && !targetAgentUserIds.includes(target.agent_user.id)) {
          targetAgentUserIds.push(target.agent_user.id);
        }
      }
      mentionStart = normalizedText.indexOf("@", mentionStart + 1);
    }

    return targetAgentUserIds;
  }

  function updateDraftCursor(textarea: HTMLTextAreaElement) {
    draftCursor = textarea.selectionStart;
    mentionSelectionIndex = 0;
  }

  function handleDraftInput(event: Event) {
    updateDraftCursor(event.currentTarget as HTMLTextAreaElement);
  }

  function handleDraftSelection(event: Event) {
    updateDraftCursor(event.currentTarget as HTMLTextAreaElement);
  }

  async function selectMention(member: ChannelMemberSummary) {
    const mention = activeMention;
    if (!mention) return;

    const mentionText = `@${member.agent_user.display_name}`;
    const suffix = draft.slice(mention.end);
    const separator = suffix.startsWith(" ") || suffix.startsWith("\n") ? "" : " ";
    const nextCursor = mention.start + mentionText.length + separator.length;
    draft = `${draft.slice(0, mention.start)}${mentionText}${separator}${suffix}`;
    draftCursor = nextCursor;
    mentionSelectionIndex = 0;

    await tick();
    composerTextarea?.focus();
    composerTextarea?.setSelectionRange(nextCursor, nextCursor);
  }

  function handleKeydown(event: KeyboardEvent) {
    const selectedMention = mentionSuggestions[Math.min(mentionSelectionIndex, mentionSuggestions.length - 1)];
    if (activeMention && selectedMention) {
      if (event.key === "ArrowDown") {
        event.preventDefault();
        mentionSelectionIndex = (mentionSelectionIndex + 1) % mentionSuggestions.length;
        return;
      }
      if (event.key === "ArrowUp") {
        event.preventDefault();
        mentionSelectionIndex = (mentionSelectionIndex - 1 + mentionSuggestions.length) % mentionSuggestions.length;
        return;
      }
      if (!event.shiftKey && (event.key === "Enter" || event.key === "Tab")) {
        event.preventDefault();
        void selectMention(selectedMention);
        return;
      }
    }

    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      void sendMessage();
    }
  }

  function scheduleReconciliation() {
    if (!selectedChannelId || reconcileTimer) return;
    reconcileTimer = setTimeout(() => {
      reconcileTimer = undefined;
      if (selectedChannelId) void loadActiveChannel(selectedChannelId);
    }, 100);
  }

  function handleFrontendEvent(event: FrontendEvent) {
    if (!selectedChannelId) return;

    if (event.name === "agent-output") {
      if (event.payload.channel_id !== selectedChannelId || !isKnownSelectedChannelSession(event.payload.agent_session_id)) return;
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
    if (eventChannelId !== selectedChannelId) return;

    if (event.name === "channel-event-created") {
      const completedSessionId = terminalSessionId(event.payload.event);
      if (completedSessionId) clearAgentOutputForSession(completedSessionId);
    } else if (event.name === "agent-job-updated") {
      const job = jobDisplayFromJob(event.payload.job);
      knownJobs = { ...knownJobs, [job.id]: job };
      if (job.status === "completed" || job.status === "failed" || job.status === "interrupted") {
        clearAgentOutputForSession(job.agentSessionId);
      }
    } else {
      sessions = { ...sessions, [event.payload.session.id]: event.payload.session };
    }
    scheduleReconciliation();
  }

  onMount(() => {
    if (window.matchMedia("(max-width: 680px)").matches) showMembers = false;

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

  $effect(() => {
    const dialog = workspaceSetupDialog;
    if (!dialog) return;

    if (showWorkspaceSetup && !dialog.open) dialog.showModal();
    else if (!showWorkspaceSetup && dialog.open) dialog.close();
  });
</script>

<svelte:head>
  <title>Swack — Team chat</title>
  <meta name="description" content="A calm place for your team to talk." />
</svelte:head>

<main class:members-open={showMembers} class="app-shell">
  <aside class="sidebar" aria-label="Workspace navigation">
    <div class="workspace-heading">
      <button class="workspace-button" aria-label="Open workspace menu">
        <span class="workspace-mark">S</span>
        <span>Swack</span>
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
      </button>
      <button class="new-message" aria-label="Reload durable channel data" onclick={() => void loadWorkspace()}>
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 20h9" /><path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L8 18l-4 1 1-4Z" /></svg>
      </button>
    </div>

    <nav class="primary-nav" aria-label="Primary navigation">
      <button class="nav-item active"><span class="nav-icon">⌂</span>Home</button>
      <button class="nav-item" disabled><span class="nav-icon mention">@</span>Mentions</button>
      <button class="nav-item" disabled><span class="nav-icon">☷</span>Threads</button>
    </nav>

    <div class="sidebar-divider"></div>

    <div class="sidebar-content">
      <section class="channels-section">
        <div class="section-heading">
          <button class="section-title" aria-expanded="true">
            <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
            Channels
          </button>
        </div>
        <div class="channel-list">
          {#if isLoadingWorkspace}
            <p class="sidebar-empty">Loading channels…</p>
          {:else if channels.length === 0}
            <p class="sidebar-empty">No durable channels yet.</p>
          {:else}
            {#each channels as channel (channel.channel.id)}
              <button
                class:active={selectedChannelId === channel.channel.id}
                class="channel"
                onclick={() => void selectChannel(channel.channel.id)}
              >
                <span class="hash">#</span>{channel.channel.name}
                {#if channel.members.length > 0}<span class="unread">{channel.members.length}</span>{/if}
              </button>
            {/each}
          {/if}
        </div>
      </section>

      <section class="direct-section">
        <div class="section-heading">
          <button class="section-title" aria-expanded="true">
            <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
            Agent users
          </button>
        </div>
        <div class="dm current">
          <span class="avatar tiny" style="--avatar: #3d76ef">YO</span>You <span class="presence online"></span>
        </div>
        {#each agentUsers as agentUser (agentUser.id)}
          <div class="dm">
            <span class="avatar tiny" style={`--avatar: ${colorFor(agentUser.id)}`}>{initials(agentUser.display_name)}</span>{agentUser.display_name}
            <span class:online={activeMembers.some(({ agent_user }) => agent_user.id === agentUser.id)} class="presence"></span>
          </div>
        {/each}
        <p class="prototype-note">Direct messages and calls are not available in this V1 prototype.</p>
      </section>
    </div>

    <div class="profile-row">
      <button class="profile-button">
        <span class="avatar profile-avatar" style="--avatar: #3d76ef">YO</span>
        <span class="profile-copy"><strong>You</strong><small>{codexAvailable ? "Codex ready" : "Read-only"}</small></span>
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
      </button>
    </div>
  </aside>

  <section class="conversation" aria-label={`Channel ${activeChannelName}`}>
    <header class="channel-header">
      <div class="channel-title">
        <div>
          <h1><span>#</span>{activeChannelName}</h1>
          <p>{selectedChannel ? `Codex working context: ${selectedChannel.channel.working_directory}` : "Choose a durable channel to read its history."}</p>
        </div>
      </div>
      <div class="header-actions">
        <button
          class="setup-control"
          onclick={() => showWorkspaceSetup = true}
          aria-haspopup="dialog"
          aria-controls="workspace-setup"
        >Set up</button>
        {#if availability?.state === "unavailable"}
          <button class="availability-control" onclick={() => void recheckAvailability()} disabled={isRechecking}>
            {isRechecking ? "Checking…" : "Codex unavailable · Recheck"}
          </button>
        {:else if availability?.state === "available"}
          <span class="availability-ready" title={`Codex ${availability.version}`}>Codex ready</span>
        {/if}
        <button class="member-stack" onclick={() => showMembers = !showMembers} aria-label="Toggle member list">
          {#each activeMembers.slice(0, 3) as member, index (member.agent_user.id)}
            <span class={`mini-avatar a${index + 1}`} style={`background: ${colorFor(member.agent_user.id)}`}>{initials(member.agent_user.display_name)}</span>
          {/each}
          <span>{activeMembers.length}</span>
        </button>
        <div class="header-rule"></div>
        <button class="icon-button" aria-label="Channel details" disabled>
          <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 10v6"/><path d="M12 7h.01"/></svg>
        </button>
        <button class="icon-button" aria-label="More options" disabled>
          <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="5" cy="12" r="1" fill="currentColor"/><circle cx="12" cy="12" r="1" fill="currentColor"/><circle cx="19" cy="12" r="1" fill="currentColor"/></svg>
        </button>
      </div>
    </header>

    <div class="messages-area">
      {#if appError}
        <div class="app-error" role="alert">{appError.message}</div>
      {/if}
      {#if availability?.state === "unavailable"}
        <div class="availability-banner">
          <strong>Codex is unavailable.</strong> Durable channels and history remain available, but sending and dispatch are disabled until a recheck succeeds.
          <button onclick={() => void recheckAvailability()} disabled={isRechecking}>{isRechecking ? "Checking…" : "Recheck Codex"}</button>
        </div>
      {/if}
      <div class="welcome-block">
        <h2>{selectedChannel ? `Welcome to #${activeChannelName}` : "Welcome to Swack"}</h2>
      </div>
      <div class="day-divider"><span>DURABLE TRANSCRIPT</span></div>

      <div class="message-list" aria-busy={isLoadingTranscript}>
        {#if isLoadingTranscript}
          <p class="empty-transcript">Loading saved history…</p>
        {:else if selectedChannel && transcript.length === 0}
          <p class="empty-transcript">No saved events in this channel yet.</p>
        {:else if !selectedChannel}
          <p class="empty-transcript">Select a channel from the sidebar to browse its saved history.</p>
        {:else}
          {#if hasOlderTranscriptEvents}
            <button
              class="load-earlier"
              onclick={() => void loadEarlierTranscript()}
              disabled={isLoadingEarlierTranscript}
              aria-label="Load earlier durable transcript events"
            >{isLoadingEarlierTranscript ? "Loading earlier messages…" : "Load earlier messages"}</button>
          {/if}
          {#each transcript as event (event.id)}
            <article class:system-message={event.type !== "message"} class="message" aria-label={event.type === "message" ? undefined : "System lifecycle event"}>
              <span class="avatar message-avatar" style={`--avatar: ${colorFor(avatarIdentity(event))}`}>{initials(displayAuthor(event))}</span>
              <div class="message-content">
                <div class="message-meta"><strong>{displayAuthor(event)}</strong><time>{formatTime(event.created_at)}</time></div>
                <p>{eventSummary(event)}</p>
              </div>
            </article>
          {/each}
          {#each visibleAgentOutput as [sessionId, delta] (sessionId)}
            <article class="message transient-output">
              <span class="avatar message-avatar" style={`--avatar: ${colorFor(sessionId)}`}>{initials(sessionName(sessionId))}</span>
              <div class="message-content">
                <div class="message-meta"><strong>{sessionName(sessionId)}</strong><time>Live output</time></div>
                <p>{delta}</p>
              </div>
            </article>
          {/each}
        {/if}
      </div>
    </div>

    <div class="composer-wrap">
      <div class="composer-container">
        <div class="composer" class:disabled={!canDispatch}>
          <textarea
            bind:this={composerTextarea}
            bind:value={draft}
            onkeydown={handleKeydown}
            oninput={handleDraftInput}
            onselect={handleDraftSelection}
            disabled={!canDispatch}
            placeholder={codexAvailable ? `Message #${activeChannelName} · use @ to mention an agent` : "Codex is unavailable — history remains readable"}
            aria-label={`Message ${activeChannelName}`}
          ></textarea>
          <div class="composer-toolbar">
            <div class="format-tools">
              <button aria-label="Attachments are unavailable in this V1 prototype" title="Attachments are unavailable in this V1 prototype" disabled><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14" /></svg></button>
              <span class="toolbar-line"></span>
              <button class="format-bold" aria-label="Rich-text editing is unavailable in this V1 prototype" title="Rich-text editing is unavailable in this V1 prototype" disabled>B</button>
              <button class="format-italic" aria-label="Rich-text editing is unavailable in this V1 prototype" title="Rich-text editing is unavailable in this V1 prototype" disabled>I</button>
            </div>
            <div class="send-tools">
              <button aria-label="Emoji" disabled>☺</button>
              <button class="send-button" class:ready={draft.trim().length > 0 && canDispatch} onclick={() => void sendMessage()} disabled={!canDispatch || draft.trim().length === 0} aria-label="Send message">
                <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/></svg>
              </button>
            </div>
          </div>
        </div>
        {#if canDispatch && activeMention}
          <div class="mention-menu" id="agent-mention-menu" role="listbox" aria-label="Mention an invited agent">
            {#each mentionSuggestions as member, index (member.agent_user.id)}
              <button
                type="button"
                class:active={index === mentionSelectionIndex}
                class="mention-option"
                onclick={() => void selectMention(member)}
                onmousedown={(event) => event.preventDefault()}
              >
                <span class="avatar mention-avatar" style={`--avatar: ${colorFor(member.agent_user.id)}`}>{initials(member.agent_user.display_name)}</span>
                <span><strong>{member.agent_user.display_name}</strong><small>Invited agent</small></span>
              </button>
            {:else}
              <p class="mention-empty">No invited agent matches @{activeMention.query}.</p>
            {/each}
          </div>
        {/if}
      </div>
      <p class="compose-hint">
        {#if codexAvailable}
          Type <kbd>@</kbd> to choose an invited agent · <kbd>Enter</kbd> sends · <kbd>Shift + Enter</kbd> adds a new line
        {:else}
          Read-only while Codex is unavailable. Recheck Codex to enable dispatch.
        {/if}
      </p>
    </div>
  </section>

  {#if showMembers}
    <aside class="members-panel" aria-label="Channel members">
      <header><h2>People</h2><button onclick={() => showMembers = false} aria-label="Close people panel">×</button></header>
      <div class="member-search"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="6"/><path d="m16 16 4 4"/></svg><input aria-label="Find an invited agent" placeholder="Find an invited agent" /></div>
      <p class="members-label">IN THIS CHANNEL — {activeMembers.length}</p>
      <div class="people-list">
        {#each activeMembers as member (member.agent_user.id)}
          <div class="person">
            <span class="avatar person-avatar" style={`--avatar: ${colorFor(member.agent_user.id)}`}>{initials(member.agent_user.display_name)}</span>
            <span class="person-copy"><strong>{member.agent_user.display_name}</strong><small>{statusCopy(member)}</small></span>
            <span class:online={statusCopy(member) === "running" || statusCopy(member) === "idle"} class:away={statusCopy(member) === "queued" || statusCopy(member) === "starting"} class="presence"></span>
          </div>
        {:else}
          <p class="empty-transcript">No agents invited.</p>
        {/each}
      </div>
      <p class="members-label">RECENT JOBS — {visibleJobs.length}</p>
      <div class="job-list" aria-label="Recent agent job statuses">
        {#each visibleJobs as job (job.id)}
          <div class="job-row">
            <div>
              <strong>{jobName(job)}</strong>
              <small>Job {statusLabel(job.status)}{job.attemptCount === null ? "" : ` · attempt ${job.attemptCount}`}</small>
              {#if job.failure}<small class="job-failure">{job.failure.message}</small>{/if}
              {#if retryErrors[job.id]}<small class="job-failure" role="alert">{retryErrors[job.id].message}</small>{/if}
            </div>
            {#if canRetryJob(job)}
              <button class="retry-job" onclick={() => void retryAgentJob(job)}>Retry</button>
            {:else if retryingJobIds.includes(job.id)}
              <span class="retrying-job">Retrying…</span>
            {/if}
          </div>
        {:else}
          <p class="empty-transcript">No recent jobs for this channel.</p>
        {/each}
      </div>
    </aside>
  {/if}
</main>

<dialog
  id="workspace-setup"
  class="workspace-setup-dialog"
  bind:this={workspaceSetupDialog}
  aria-labelledby="workspace-setup-title"
  onclose={closeWorkspaceSetup}
>
  <div class="setup-heading">
    <div>
      <h2 id="workspace-setup-title">Set up your workspace</h2>
      <p>Create reusable Codex agents, then create a durable channel and invite them.</p>
    </div>
    <div class="setup-heading-actions">
      {#if !codexAvailable}<span class="setup-read-only">Read-only until Codex is available</span>{/if}
      <button class="close-setup" type="button" onclick={closeWorkspaceSetup} aria-label="Close workspace setup">×</button>
    </div>
  </div>
  <div class="setup-grid">
    <form class="setup-form" onsubmit={(event) => { event.preventDefault(); void createAgentUser(); }}>
      <h3>Create immutable agent user</h3>
      <p class="form-copy">Agent users cannot be edited or deleted in V1. Create a new agent to change its profile.</p>
      <label for="agent-display-name">Display name</label>
      <input id="agent-display-name" bind:value={agentDisplayName} oninput={clearCreateAgentError} disabled={!codexAvailable || isCreatingAgent} autocomplete="off" required />
      <label for="agent-model">Model</label>
      <input id="agent-model" bind:value={agentModel} oninput={clearCreateAgentError} disabled={!codexAvailable || isCreatingAgent} autocomplete="off" required />
      <label for="agent-instructions">Instructions</label>
      <textarea id="agent-instructions" class="form-textarea" bind:value={agentInstructions} oninput={clearCreateAgentError} disabled={!codexAvailable || isCreatingAgent} required></textarea>
      {#if createAgentError}<p class="form-error" role="alert">{createAgentError.message}</p>{/if}
      <button class="form-submit" type="submit" disabled={!codexAvailable || isCreatingAgent}>
        {isCreatingAgent ? "Creating agent…" : "Create agent"}
      </button>
    </form>

    <form class="setup-form" onsubmit={(event) => { event.preventDefault(); void createChannel(); }}>
      <h3>Create channel</h3>
      <label for="channel-name">Channel name</label>
      <input id="channel-name" bind:value={channelName} oninput={clearCreateChannelError} disabled={!codexAvailable || isCreatingChannel} autocomplete="off" required />
      <label for="channel-working-directory">Working directory</label>
      <input
        id="channel-working-directory"
        bind:value={channelWorkingDirectory}
        oninput={clearCreateChannelError}
        disabled={!codexAvailable || isCreatingChannel}
        placeholder="/absolute/path/to/project"
        autocomplete="off"
        aria-describedby="working-directory-note"
        required
      />
      <p class="form-copy" id="working-directory-note">Enter an existing absolute directory. It is Codex's working context, not a sandbox or security boundary.</p>
      {#if createChannelError}<p class="form-error" role="alert">{createChannelError.message}</p>{/if}
      <button class="form-submit" type="submit" disabled={!codexAvailable || isCreatingChannel}>
        {isCreatingChannel ? "Creating channel…" : "Create channel"}
      </button>
    </form>

    {#if selectedChannel}
      <form class="setup-form invite-form" onsubmit={(event) => { event.preventDefault(); void inviteAgentToSelectedChannel(); }}>
        <h3>Invite agent to #{selectedChannel.channel.name}</h3>
        <label for="channel-invitee">Existing agent user</label>
        <select id="channel-invitee" bind:value={inviteAgentUserId} onchange={clearInviteError} disabled={!codexAvailable || isInvitingAgent || availableInvitees.length === 0}>
          <option value="">{availableInvitees.length === 0 ? "No agents available to invite" : "Choose an agent"}</option>
          {#each availableInvitees as agentUser (agentUser.id)}
            <option value={agentUser.id}>{agentUser.display_name} · {agentUser.model}</option>
          {/each}
        </select>
        <p class="form-copy">Inviting creates this agent's durable channel session. It does not start a turn.</p>
        {#if inviteError}<p class="form-error" role="alert">{inviteError.message}</p>{/if}
        <button class="form-submit" type="submit" disabled={!codexAvailable || isInvitingAgent || !inviteAgentUserId}>
          {isInvitingAgent ? "Inviting agent…" : "Invite agent"}
        </button>
      </form>
    {/if}
  </div>
</dialog>

<style>
  :global(*) { box-sizing: border-box; }
  :global(html, body) { margin: 0; min-width: 320px; min-height: 100%; }
  :global(body) { color: #24232b; background: #fff; font-family: Inter, ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; font-size: 14px; -webkit-font-smoothing: antialiased; }
  button, input, textarea { font: inherit; }
  button { border: 0; cursor: pointer; }
  svg { width: 18px; height: 18px; fill: none; stroke: currentColor; stroke-linecap: round; stroke-linejoin: round; stroke-width: 1.8; }

  .app-shell { width: 100vw; height: 100vh; height: 100dvh; min-height: 0; display: grid; grid-template-columns: 252px minmax(440px, 1fr); overflow: hidden; background: #fff; }
  .app-shell.members-open { grid-template-columns: 252px minmax(440px, 1fr) 268px; }

  .sidebar { position: relative; min-height: 0; display: flex; flex-direction: column; overflow: hidden; color: #f7f3fb; background: #3d1f4d; padding: 17px 12px 12px; }
  .workspace-heading { display: flex; align-items: center; justify-content: space-between; padding: 0 4px 17px 6px; }
  .workspace-button, .new-message { color: white; background: transparent; }
  .workspace-button { display: flex; align-items: center; gap: 9px; font-size: 17px; font-weight: 730; letter-spacing: -.02em; }
  .workspace-mark { display: grid; place-items: center; width: 25px; height: 25px; border-radius: 7px; background: #f5a425; color: #40204e; font-size: 14px; font-weight: 850; }
  .workspace-button svg { width: 15px; height: 15px; margin-left: 1px; }
  .new-message { display: grid; place-items: center; width: 30px; height: 30px; border-radius: 7px; background: rgba(255,255,255,.13); }
  .new-message:hover, .sidebar button:hover { background-color: rgba(255,255,255,.12); }
  .new-message svg { width: 16px; }

  .primary-nav { display: grid; gap: 2px; padding: 0 0 14px; }
  .nav-item, .channel, .dm { display: flex; align-items: center; gap: 9px; width: 100%; min-height: 32px; border-radius: 5px; padding: 5px 9px; color: #d7cadc; text-align: left; background: transparent; }
  .nav-item.active { color: white; background: #694076; font-weight: 650; }
  .nav-icon { width: 18px; text-align: center; color: #cbbace; font-size: 20px; line-height: 1; }
  .nav-icon.mention { font-size: 16px; font-weight: 800; }
  .badge, .unread { display: grid; place-items: center; min-width: 18px; height: 18px; margin-left: auto; padding: 0 5px; border-radius: 9px; background: #ef6a71; color: white; font-size: 10px; font-weight: 760; }
  .sidebar-divider { height: 1px; margin: 0 -12px 16px; background: rgba(255,255,255,.12); }
  .sidebar-content { flex: 1; min-height: 0; overflow-y: auto; }
  .channels-section, .direct-section { padding: 0 0 12px; }
  .section-heading { display: flex; align-items: center; justify-content: space-between; padding: 0 5px 5px; }
  .section-title { display: flex; align-items: center; gap: 4px; color: #dfd3e3; background: none; font-size: 12px; font-weight: 700; }
  .section-title svg { width: 12px; height: 12px; }
  .add-button { width: 24px; height: 24px; border-radius: 4px; color: #d9cbdc; background: transparent; font-size: 20px; font-weight: 300; }
  .channel-list { display: grid; gap: 1px; }
  .channel { color: #d1c3d6; padding-left: 12px; }
  .channel.active { color: white; background: #755083; font-weight: 650; }
  .hash { color: #bba9c0; font-size: 17px; font-weight: 420; }
  .channel.active .hash { color: #fff; }
  .dm { color: #d1c3d6; padding-left: 12px; }
  .dm.current { color: #fff; font-weight: 600; }
  .sidebar-empty { margin: 4px 12px; color: #c5b3cb; font-size: 11px; line-height: 1.4; }
  .prototype-note { margin: 7px 12px 0; color: #c5b3cb; font-size: 10px; line-height: 1.4; }

  .avatar { position: relative; flex: none; display: inline-grid; place-items: center; border-radius: 7px; background: var(--avatar); color: white; font-size: 9px; font-weight: 750; letter-spacing: -.03em; }
  .avatar.tiny { width: 20px; height: 20px; border-radius: 5px; font-size: 7px; }
  .presence { flex: none; width: 8px; height: 8px; margin-left: auto; border: 1.5px solid #3d1f4d; border-radius: 50%; background: #8b8891; }
  .presence.online { background: #39b889; }
  .presence.away { background: #e6a938; }
  .profile-row { margin-top: auto; padding-top: 12px; border-top: 1px solid rgba(255,255,255,.12); }
  .profile-button { display: flex; align-items: center; width: 100%; padding: 6px 5px; border-radius: 7px; color: white; background: transparent; text-align: left; }
  .profile-avatar { width: 30px; height: 30px; margin-right: 9px; border-radius: 8px; font-size: 9px; }
  .profile-copy { display: grid; gap: 1px; }
  .profile-copy strong { font-size: 13px; }
  .profile-copy small { color: #c5b3cb; font-size: 11px; }
  .profile-button svg { width: 14px; height: 14px; margin-left: auto; color: #d5c7db; }

  .conversation { display: flex; min-width: 0; min-height: 0; flex-direction: column; }
  .channel-header { z-index: 1; display: flex; min-height: 75px; align-items: center; justify-content: space-between; padding: 0 26px 0 29px; border-bottom: 1px solid #ebe9ee; background: rgba(255,255,255,.94); }
  .channel-title { min-width: 0; flex: 1 1 auto; }
  .channel-title h1 { display: flex; gap: 7px; align-items: center; margin: 0 0 3px; overflow: hidden; color: #25232d; font-size: 17px; font-weight: 760; letter-spacing: -.025em; text-overflow: ellipsis; white-space: nowrap; }
  .channel-title h1 span { color: #6a6770; font-size: 21px; font-weight: 400; }
  .channel-title p { overflow: hidden; margin: 0; color: #77737e; font-size: 12px; text-overflow: ellipsis; white-space: nowrap; }
  .header-actions { display: flex; flex: none; align-items: center; gap: 10px; color: #77737d; }
  .setup-control, .availability-control, .availability-ready { border-radius: 5px; padding: 5px 7px; color: #936133; background: #fff4e6; font-size: 11px; font-weight: 700; white-space: nowrap; }
  .setup-control { color: #5b4267; background: #f1eaf4; }
  .setup-control:hover { background: #e7dbea; }
  .availability-control:hover { background: #ffe7cb; }
  .availability-ready { color: #34764a; background: #eaf7ed; }
  .member-stack { display: flex; align-items: center; padding: 3px 4px 3px 0; color: #68656e; background: transparent; font-size: 12px; font-weight: 650; }
  .mini-avatar { display: grid; place-items: center; width: 24px; height: 24px; margin-left: -6px; border: 2px solid #fff; border-radius: 7px; color: white; font-size: 7px; font-weight: 800; }
  .mini-avatar:first-child { margin-left: 0; }.a1 { background: #f2b25f; }.a2 { background: #a77af4; }.a3 { background: #f3847e; }
  .member-stack > span:last-child { margin-left: 5px; }
  .header-rule { width: 1px; height: 23px; margin: 0 1px; background: #ebe9ee; }
  .icon-button { display: grid; place-items: center; width: 27px; height: 27px; border-radius: 6px; color: #6f6c75; background: transparent; }
  .icon-button:hover { background: #f3f1f5; color: #403d47; }
  .icon-button svg { width: 17px; height: 17px; }

  .messages-area { flex: 1; min-height: 0; overflow-y: auto; padding: 39px 46px 25px; }
  .app-error, .availability-banner { max-width: 760px; margin: 0 0 17px; border-radius: 7px; padding: 10px 12px; font-size: 12px; line-height: 1.45; }
  .app-error { border: 1px solid #f1c5c6; color: #933b41; background: #fff4f4; }
  .availability-banner { border: 1px solid #f0d4b4; color: #815932; background: #fff8ee; }
  .availability-banner button { margin-left: 8px; border-radius: 4px; padding: 3px 6px; color: #815932; background: #f6dfc3; font-size: 11px; font-weight: 700; }
  .workspace-setup-dialog { width: min(920px, calc(100vw - 40px)); max-height: calc(100dvh - 48px); margin: auto; overflow: auto; border: 1px solid #e4dce8; border-radius: 10px; padding: 20px; color: #24232b; background: #fcfbfd; box-shadow: 0 18px 60px rgba(31, 18, 41, .26); }
  .workspace-setup-dialog::backdrop { background: rgba(34, 21, 43, .48); }
  .setup-heading { display: flex; align-items: flex-start; justify-content: space-between; gap: 12px; margin-bottom: 14px; }
  .setup-heading-actions { display: flex; flex: none; align-items: center; gap: 8px; }
  .setup-heading h2 { margin: 0 0 3px; color: #302a35; font-size: 15px; }
  .setup-heading p, .form-copy { margin: 0; color: #77717c; font-size: 11px; line-height: 1.45; }
  .setup-read-only { flex: none; border-radius: 4px; padding: 4px 6px; color: #8a6237; background: #fff0dc; font-size: 10px; font-weight: 700; }
  .close-setup { display: grid; place-items: center; width: 26px; height: 26px; border-radius: 5px; color: #716b76; background: transparent; font-size: 22px; font-weight: 300; line-height: 1; }
  .close-setup:hover { color: #3e3742; background: #eee9f1; }
  .setup-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 12px; }
  .setup-form { display: grid; gap: 7px; align-content: start; border: 1px solid #e7e1e9; border-radius: 7px; padding: 12px; background: #fff; }
  .setup-form.invite-form { grid-column: span 2; }
  .setup-form h3 { margin: 0; color: #423947; font-size: 13px; }
  .setup-form label { color: #5c5562; font-size: 11px; font-weight: 700; }
  .setup-form input, .setup-form select, .form-textarea { width: 100%; border: 1px solid #dcd6e0; border-radius: 5px; padding: 7px 8px; color: #39333d; background: #fff; font-size: 12px; }
  .setup-form input:focus, .setup-form select:focus, .form-textarea:focus { outline: 2px solid rgba(111,72,135,.2); border-color: #8c6c9c; }
  .setup-form input:disabled, .setup-form select:disabled, .form-textarea:disabled { cursor: not-allowed; color: #98929c; background: #f7f5f8; }
  .form-textarea { min-height: 72px; height: 72px; resize: vertical; }
  .form-error { margin: 0; color: #a23d43; font-size: 11px; line-height: 1.4; }
  .form-submit { justify-self: start; border-radius: 5px; padding: 6px 9px; color: #fff; background: #4a895c; font-size: 11px; font-weight: 700; }
  .form-submit:hover:not(:disabled) { background: #39764c; }
  .form-submit:disabled { cursor: default; opacity: .55; }
  .welcome-block { padding: 0 0 18px; }
  .welcome-block h2 { margin: 0; color: #272530; font-size: 18px; letter-spacing: -.025em; }
  .day-divider { display: flex; align-items: center; gap: 12px; margin: 0 -46px 19px; color: #85818a; font-size: 11px; font-weight: 650; }
  .day-divider::before, .day-divider::after { flex: 1; height: 1px; content: ""; background: #eeecf0; }
  .message-list { display: grid; gap: 18px; }
  .message { display: flex; gap: 11px; }
  .message-avatar { width: 34px; height: 34px; margin-top: 1px; border-radius: 8px; font-size: 9px; }
  .message-content { min-width: 0; padding-top: 1px; }
  .message-meta { display: flex; align-items: baseline; gap: 7px; margin-bottom: 3px; }
  .message-meta strong { color: #312e39; font-size: 13px; font-weight: 750; }
  .message-meta time { color: #99959f; font-size: 10px; }
  .message-content p { max-width: 710px; margin: 0; color: #4d4953; font-size: 13px; line-height: 1.48; }
  .system-message .message-content p { color: #77737f; font-size: 12px; font-style: italic; }
  .transient-output { opacity: .82; }
  .transient-output .message-meta time { color: #7b6391; }
  .empty-transcript { margin: 0; color: #918d96; font-size: 12px; line-height: 1.5; }
  .load-earlier { justify-self: start; border: 1px solid #dedbe2; border-radius: 5px; padding: 6px 9px; color: #5c5365; background: #faf9fb; font-size: 11px; font-weight: 700; }
  .load-earlier:hover:not(:disabled) { border-color: #cdbed5; background: #f3edf6; }
  .load-earlier:disabled { cursor: default; opacity: .7; }

  .composer-wrap { padding: 9px 37px 14px; }
  .composer-container { position: relative; }
  .composer { overflow: hidden; border: 1px solid #dcd8e0; border-radius: 8px; box-shadow: 0 1px 2px rgba(25,15,32,.03); transition: border-color .15s, box-shadow .15s; }
  .composer.disabled { background: #f8f7f9; }
  .composer:focus-within { border-color: #7d608d; box-shadow: 0 0 0 2px rgba(111,72,135,.1); }
  textarea { display: block; width: 100%; height: 56px; resize: none; border: 0; outline: none; padding: 14px 15px 6px; color: #37333c; background: #fff; font-size: 13px; }
  textarea:disabled { cursor: not-allowed; color: #96919a; background: #f8f7f9; }
  textarea::placeholder { color: #95919a; }
  .composer-toolbar { display: flex; align-items: center; justify-content: space-between; height: 38px; padding: 0 6px 4px 8px; }
  .format-tools, .send-tools { display: flex; align-items: center; gap: 1px; }
  .composer-toolbar button { display: grid; place-items: center; width: 28px; height: 28px; border-radius: 4px; color: #74717a; background: transparent; }
  .composer-toolbar button:hover { background: #f1eff3; color: #46424d; }
  .composer-toolbar svg { width: 16px; height: 16px; }
  .toolbar-line { width: 1px; height: 17px; margin: 0 4px; background: #e2dfe5; }
  .format-bold { font-family: Georgia, serif; font-size: 16px; font-weight: 800; }.format-italic { font-family: Georgia, serif; font-size: 16px; font-style: italic; font-weight: 700; }
  .send-tools { gap: 3px; }.send-tools > button:nth-child(2) { font-size: 20px; line-height: 1; }
  .send-button { margin-left: 3px; color: #b4b0b8 !important; background: #f1eff3 !important; }.send-button.ready { color: white !important; background: #4a895c !important; }.send-button.ready:hover { background: #39764c !important; }
  .composer-toolbar button:disabled { cursor: default; opacity: .55; }
  .send-button svg { fill: currentColor; stroke: white; stroke-width: 1.4; }
  .compose-hint { margin: 7px 0 0 2px; color: #a09ba5; font-size: 10px; } kbd { padding: 1px 3px; border: 1px solid #dfdbe2; border-radius: 3px; background: #faf9fb; font-family: inherit; font-size: 9px; }
  .mention-menu { position: absolute; z-index: 3; bottom: calc(100% + 7px); left: 0; display: grid; width: min(340px, 100%); overflow: hidden; border: 1px solid #dcd6e0; border-radius: 7px; box-shadow: 0 7px 20px rgba(47,34,56,.15); background: #fff; }
  .mention-option { display: flex; align-items: center; gap: 8px; width: 100%; min-height: 44px; padding: 6px 8px; color: #4a434e; background: #fff; text-align: left; }
  .mention-option:hover, .mention-option.active { background: #f4edf7; }
  .mention-avatar { width: 28px; height: 28px; border-radius: 7px; font-size: 8px; }
  .mention-option > span:last-child { display: grid; gap: 1px; min-width: 0; }
  .mention-option strong { overflow: hidden; color: #403844; font-size: 11px; font-weight: 730; text-overflow: ellipsis; white-space: nowrap; }
  .mention-option small, .mention-empty { color: #8e8792; font-size: 10px; }
  .mention-empty { margin: 0; padding: 10px; line-height: 1.4; }

  .members-panel { min-height: 100vh; border-left: 1px solid #ebe9ee; background: #fff; padding: 23px 17px; }
  .members-panel header { display: flex; align-items: center; justify-content: space-between; margin: 0 5px 22px; }.members-panel h2 { margin: 0; font-size: 15px; letter-spacing: -.01em; }.members-panel header button { width: 23px; height: 23px; color: #79757e; background: transparent; font-size: 23px; font-weight: 300; line-height: 20px; }.members-panel header button:hover { color: #292630; }
  .member-search { display: flex; align-items: center; gap: 7px; height: 34px; padding: 0 9px; border: 1px solid #dedbe2; border-radius: 6px; color: #94909a; }.member-search svg { width: 15px; height: 15px; }.member-search input { width: 100%; border: 0; outline: 0; color: #49454f; font-size: 12px; }.member-search input::placeholder { color: #a29ea6; }
  .members-label { margin: 25px 5px 10px; color: #98949d; font-size: 10px; font-weight: 750; letter-spacing: .04em; }.people-list { display: grid; gap: 3px; }.person { display: flex; align-items: center; width: 100%; min-height: 44px; padding: 5px; border-radius: 6px; background: transparent; text-align: left; }.person:hover { background: #f7f5f8; }.person-avatar { width: 31px; height: 31px; margin-right: 9px; font-size: 8px; }.person-copy { display: grid; gap: 2px; }.person-copy strong { color: #3a3740; font-size: 12px; font-weight: 700; }.person-copy small { color: #98949d; font-size: 10px; }.person .presence { border-color: #fff; }.person:hover .presence { border-color: #f7f5f8; }
  .job-list { display: grid; gap: 6px; }
  .job-row { display: flex; align-items: flex-start; justify-content: space-between; gap: 8px; border-radius: 6px; padding: 7px; background: #faf9fb; }
  .job-row > div { display: grid; gap: 2px; min-width: 0; }
  .job-row strong { color: #49414f; font-size: 11px; }
  .job-row small { color: #8a8490; font-size: 10px; line-height: 1.35; }
  .job-row .job-failure { color: #9c4a4f; }
  .retry-job { flex: none; border-radius: 4px; padding: 4px 6px; color: #633f77; background: #eee3f3; font-size: 10px; font-weight: 700; }
  .retry-job:hover { background: #e2d1ea; }
  .retrying-job { color: #77717d; font-size: 10px; }

  @media (max-width: 1000px) { .app-shell, .app-shell.members-open { grid-template-columns: 225px minmax(0, 1fr); }.members-panel { position: absolute; z-index: 4; right: 0; top: 0; width: 268px; box-shadow: -8px 0 28px rgba(33,20,42,.12); }.messages-area { padding-right: 34px; padding-left: 34px; }.day-divider { margin-right: -34px; margin-left: -34px; } }
  @media (max-width: 680px) { .app-shell, .app-shell.members-open { grid-template-columns: 64px minmax(0, 1fr); }.sidebar { padding: 15px 8px; }.workspace-heading { justify-content: center; padding: 0 0 17px; }.workspace-button > span:not(.workspace-mark), .workspace-button svg, .new-message, .nav-item { display: none; }.primary-nav { display: block; }.sidebar-divider { margin: 0 -8px 16px; }.section-heading { justify-content: center; padding: 0 0 6px; }.section-title { font-size: 0; }.section-title svg { width: 15px; height: 15px; }.add-button { display: none; }.channel, .dm { justify-content: center; padding: 5px; font-size: 0; }.channel .hash { font-size: 20px; }.unread, .presence { display: none; }.direct-section { padding-top: 4px; }.prototype-note { display: none; }.profile-row { padding-top: 9px; }.profile-button { justify-content: center; padding: 6px 0; }.profile-copy, .profile-button svg { display: none; }.channel-header { min-height: 68px; padding: 0 17px; }.channel-title p, .header-rule, .icon-button:nth-of-type(n+2) { display: none; }.channel-title h1 { font-size: 15px; }.messages-area { padding: 30px 19px 15px; }.day-divider { margin: 0 -19px 19px; }.welcome-block h2 { font-size: 19px; }.workspace-setup-dialog { width: calc(100vw - 24px); max-height: calc(100dvh - 24px); padding: 14px; }.setup-grid { grid-template-columns: 1fr; }.setup-form.invite-form { grid-column: auto; }.composer-wrap { padding: 8px 14px 12px; }.format-tools button:nth-of-type(n+3), .toolbar-line { display: none; }.member-stack .mini-avatar:not(:first-child) { display: none; }.members-panel { position: fixed; width: calc(100vw - 64px); } }
</style>
