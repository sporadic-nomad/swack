<script lang="ts">
  import { onMount } from "svelte";
  import {
    listenToFrontendEvents,
    tauriClient,
    toSafeAppError,
    type AgentSession,
    type AgentUser,
    type ChannelEvent,
    type ChannelMemberSummary,
    type ChannelSummary,
    type CodexAvailability,
    type FrontendEvent,
    type AppError
  } from "$lib/tauri-client";

  const selectedChannelStorageKey = "swack.selected-channel-id";
  const avatarColors = ["#f2b25f", "#a77af4", "#f3847e", "#70b6c4", "#dc82aa", "#89a971"];
  const transcriptPageSize = 100;

  let channels = $state<ChannelSummary[]>([]);
  let agentUsers = $state<AgentUser[]>([]);
  let selectedChannelId = $state<string | null>(null);
  let transcript = $state<ChannelEvent[]>([]);
  let transcriptMembers = $state<ChannelMemberSummary[]>([]);
  let sessions = $state<Record<string, AgentSession>>({});
  let agentOutput = $state<Record<string, string>>({});
  let availability = $state<CodexAvailability | null>(null);
  let appError = $state<AppError | null>(null);
  let draft = $state("");
  let targetAgentUserIds = $state<string[]>([]);
  let excludedTargetAgentUserIds = $state<string[]>([]);
  let showMembers = $state(true);
  let isLoadingWorkspace = $state(true);
  let isLoadingTranscript = $state(false);
  let isLoadingEarlierTranscript = $state(false);
  let isPosting = $state(false);
  let isRechecking = $state(false);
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
  let canDispatch = $derived(Boolean(selectedChannel && codexAvailable && !isPosting));
  let visibleAgentOutput = $derived(Object.entries(agentOutput).filter(([, delta]) => delta.length > 0));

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

  function mergeTranscriptEvents(existingEvents: ChannelEvent[], incomingEvents: ChannelEvent[]): ChannelEvent[] {
    const eventsById = new Map(existingEvents.map((event) => [event.id, event]));
    for (const event of incomingEvents) eventsById.set(event.id, event);
    return [...eventsById.values()].sort((left, right) => left.seq - right.seq);
  }

  function reconcileDispatchTargets(members: ChannelMemberSummary[]) {
    const memberIds = members.map(({ agent_user }) => agent_user.id);
    const currentMemberIds = new Set(memberIds);
    excludedTargetAgentUserIds = excludedTargetAgentUserIds.filter((agentUserId) => currentMemberIds.has(agentUserId));
    const excludedIds = new Set(excludedTargetAgentUserIds);
    targetAgentUserIds = memberIds.filter((agentUserId) => !excludedIds.has(agentUserId));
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
    agentOutput = {};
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
      reconcileDispatchTargets(response.members);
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

    selectedChannelId = channelId;
    transcript = [];
    transcriptMembers = [];
    sessions = {};
    agentOutput = {};
    hasLoadedChannelDetails = false;
    olderTranscriptCursor = null;
    hasOlderTranscriptEvents = false;
    excludedTargetAgentUserIds = [];
    reconcileDispatchTargets(channel.members);
    persistSelectedChannel(channelId);
    await loadActiveChannel(channelId);
  }

  async function loadWorkspace() {
    const generation = ++workspaceLoadGeneration;
    isLoadingWorkspace = true;
    agentOutput = {};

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
        hasLoadedChannelDetails = false;
        olderTranscriptCursor = null;
        hasOlderTranscriptEvents = false;
        excludedTargetAgentUserIds = [];
        targetAgentUserIds = [];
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

  async function sendMessage() {
    const text = draft.trim();
    if (!selectedChannel || !text || !canDispatch) return;

    isPosting = true;
    try {
      await tauriClient.postChannelMessage({
        channel_id: selectedChannel.channel.id,
        text,
        target_agent_user_ids: targetAgentUserIds
      });
      draft = "";
      await loadActiveChannel(selectedChannel.channel.id);
    } catch (error) {
      appError = toSafeAppError(error);
    } finally {
      isPosting = false;
    }
  }

  function toggleTarget(agentUserId: string) {
    if (targetAgentUserIds.includes(agentUserId)) {
      targetAgentUserIds = targetAgentUserIds.filter((targetId) => targetId !== agentUserId);
      excludedTargetAgentUserIds = [...excludedTargetAgentUserIds, agentUserId];
    } else {
      targetAgentUserIds = [...targetAgentUserIds, agentUserId];
      excludedTargetAgentUserIds = excludedTargetAgentUserIds.filter((excludedId) => excludedId !== agentUserId);
    }
  }

  function handleKeydown(event: KeyboardEvent) {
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
      agentOutput = {
        ...agentOutput,
        [event.payload.agent_session_id]: `${agentOutput[event.payload.agent_session_id] ?? ""}${event.payload.delta}`
      };
      return;
    }

    const eventChannelId = event.name === "channel-event-created"
      ? event.payload.event.channel_id
      : event.name === "agent-job-updated"
        ? event.payload.channel_id
        : event.payload.session.channel_id;
    if (eventChannelId === selectedChannelId) scheduleReconciliation();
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
</script>

<svelte:head>
  <title>Swack — Team chat</title>
  <meta name="description" content="A calm place for your team to talk." />
</svelte:head>

<main class="app-shell">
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
    </section>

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
        <div class="channel-symbol">#</div>
        <h2>{selectedChannel ? `Welcome to #${activeChannelName}!` : "Welcome to Swack"}</h2>
        <p>{selectedChannel ? "This transcript is loaded from Swack's durable local history." : "Create a channel and invite an agent to begin a durable conversation."}</p>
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
            <article class:system-message={event.type !== "message"} class="message">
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
      {#if selectedChannel && activeMembers.length > 0}
        <div class="target-picker" aria-label="Agent dispatch targets">
          <span>Dispatch to:</span>
          {#each activeMembers as member (member.agent_user.id)}
            <button
              class:targeted={targetAgentUserIds.includes(member.agent_user.id)}
              onclick={() => toggleTarget(member.agent_user.id)}
              disabled={!codexAvailable}
              aria-pressed={targetAgentUserIds.includes(member.agent_user.id)}
            >{member.agent_user.display_name}</button>
          {/each}
        </div>
      {/if}
      <div class="composer" class:disabled={!canDispatch}>
        <textarea
          bind:value={draft}
          onkeydown={handleKeydown}
          disabled={!canDispatch}
          placeholder={codexAvailable ? `Message #${activeChannelName}` : "Codex is unavailable — history remains readable"}
          aria-label={`Message ${activeChannelName}`}
        ></textarea>
        <div class="composer-toolbar">
          <div class="format-tools">
            <button aria-label="Add attachment" disabled><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14" /></svg></button>
            <span class="toolbar-line"></span>
            <button class="format-bold" aria-label="Bold" disabled>B</button>
            <button class="format-italic" aria-label="Italic" disabled>I</button>
          </div>
          <div class="send-tools">
            <button aria-label="Emoji" disabled>☺</button>
            <button class="send-button" class:ready={draft.trim().length > 0 && canDispatch} onclick={() => void sendMessage()} disabled={!canDispatch || draft.trim().length === 0} aria-label="Send message">
              <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/></svg>
            </button>
          </div>
        </div>
      </div>
      <p class="compose-hint">
        {#if codexAvailable}
          Press <kbd>Enter</kbd> to send · <kbd>Shift + Enter</kbd> for a new line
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
    </aside>
  {/if}
</main>

<style>
  :global(*) { box-sizing: border-box; }
  :global(html, body) { margin: 0; min-width: 320px; min-height: 100%; }
  :global(body) { color: #24232b; background: #fff; font-family: Inter, ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; font-size: 14px; -webkit-font-smoothing: antialiased; }
  button, input, textarea { font: inherit; }
  button { border: 0; cursor: pointer; }
  svg { width: 18px; height: 18px; fill: none; stroke: currentColor; stroke-linecap: round; stroke-linejoin: round; stroke-width: 1.8; }

  .app-shell { width: 100vw; min-height: 100vh; display: grid; grid-template-columns: 252px minmax(440px, 1fr) 268px; overflow: hidden; background: #fff; }

  .sidebar { position: relative; min-height: 100vh; display: flex; flex-direction: column; color: #f7f3fb; background: #3d1f4d; padding: 17px 12px 12px; }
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

  .conversation { display: flex; min-width: 0; min-height: 100vh; flex-direction: column; }
  .channel-header { z-index: 1; display: flex; min-height: 75px; align-items: center; justify-content: space-between; padding: 0 26px 0 29px; border-bottom: 1px solid #ebe9ee; background: rgba(255,255,255,.94); }
  .channel-title h1 { display: flex; gap: 7px; align-items: center; margin: 0 0 3px; color: #25232d; font-size: 17px; font-weight: 760; letter-spacing: -.025em; }
  .channel-title h1 span { color: #6a6770; font-size: 21px; font-weight: 400; }
  .channel-title p { margin: 0; color: #77737e; font-size: 12px; }
  .header-actions { display: flex; align-items: center; gap: 10px; color: #77737d; }
  .availability-control, .availability-ready { border-radius: 5px; padding: 5px 7px; color: #936133; background: #fff4e6; font-size: 11px; font-weight: 700; }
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
  .welcome-block { padding: 0 0 27px; }
  .channel-symbol { display: grid; place-items: center; width: 47px; height: 47px; margin-bottom: 12px; border-radius: 11px; background: #f2eef5; color: #5d5363; font-size: 31px; font-weight: 340; }
  .welcome-block h2 { margin: 0 0 5px; color: #272530; font-size: 22px; letter-spacing: -.035em; }
  .welcome-block p { margin: 0; color: #77737f; font-size: 13px; }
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
  .target-picker { display: flex; flex-wrap: wrap; align-items: center; gap: 5px; margin: 0 0 7px 2px; color: #88838d; font-size: 10px; }
  .target-picker button { border: 1px solid #dfdbe2; border-radius: 10px; padding: 3px 7px; color: #77717d; background: #faf9fb; font-size: 10px; }
  .target-picker button.targeted { border-color: #a58bb4; color: #553469; background: #f2eaf6; }
  .target-picker button:disabled { cursor: default; opacity: .65; }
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

  .members-panel { min-height: 100vh; border-left: 1px solid #ebe9ee; background: #fff; padding: 23px 17px; }
  .members-panel header { display: flex; align-items: center; justify-content: space-between; margin: 0 5px 22px; }.members-panel h2 { margin: 0; font-size: 15px; letter-spacing: -.01em; }.members-panel header button { width: 23px; height: 23px; color: #79757e; background: transparent; font-size: 23px; font-weight: 300; line-height: 20px; }.members-panel header button:hover { color: #292630; }
  .member-search { display: flex; align-items: center; gap: 7px; height: 34px; padding: 0 9px; border: 1px solid #dedbe2; border-radius: 6px; color: #94909a; }.member-search svg { width: 15px; height: 15px; }.member-search input { width: 100%; border: 0; outline: 0; color: #49454f; font-size: 12px; }.member-search input::placeholder { color: #a29ea6; }
  .members-label { margin: 25px 5px 10px; color: #98949d; font-size: 10px; font-weight: 750; letter-spacing: .04em; }.people-list { display: grid; gap: 3px; }.person { display: flex; align-items: center; width: 100%; min-height: 44px; padding: 5px; border-radius: 6px; background: transparent; text-align: left; }.person:hover { background: #f7f5f8; }.person-avatar { width: 31px; height: 31px; margin-right: 9px; font-size: 8px; }.person-copy { display: grid; gap: 2px; }.person-copy strong { color: #3a3740; font-size: 12px; font-weight: 700; }.person-copy small { color: #98949d; font-size: 10px; }.person .presence { border-color: #fff; }.person:hover .presence { border-color: #f7f5f8; }

  @media (max-width: 1000px) { .app-shell { grid-template-columns: 225px minmax(0, 1fr); }.members-panel { position: absolute; z-index: 4; right: 0; top: 0; width: 268px; box-shadow: -8px 0 28px rgba(33,20,42,.12); }.messages-area { padding-right: 34px; padding-left: 34px; }.day-divider { margin-right: -34px; margin-left: -34px; } }
  @media (max-width: 680px) { .app-shell { grid-template-columns: 64px minmax(0, 1fr); }.sidebar { padding: 15px 8px; }.workspace-heading { justify-content: center; padding: 0 0 17px; }.workspace-button > span:not(.workspace-mark), .workspace-button svg, .new-message, .nav-item { display: none; }.primary-nav { display: block; }.sidebar-divider { margin: 0 -8px 16px; }.section-heading { justify-content: center; padding: 0 0 6px; }.section-title { font-size: 0; }.section-title svg { width: 15px; height: 15px; }.add-button { display: none; }.channel, .dm { justify-content: center; padding: 5px; font-size: 0; }.channel .hash { font-size: 20px; }.unread, .presence { display: none; }.direct-section { padding-top: 4px; }.profile-row { padding-top: 9px; }.profile-button { justify-content: center; padding: 6px 0; }.profile-copy, .profile-button svg { display: none; }.channel-header { min-height: 68px; padding: 0 17px; }.channel-title p, .header-rule, .icon-button:nth-of-type(n+2) { display: none; }.channel-title h1 { font-size: 15px; }.messages-area { padding: 30px 19px 15px; }.day-divider { margin: 0 -19px 19px; }.welcome-block h2 { font-size: 19px; }.composer-wrap { padding: 8px 14px 12px; }.format-tools button:nth-of-type(n+3), .toolbar-line { display: none; }.member-stack .mini-avatar:not(:first-child) { display: none; }.members-panel { position: fixed; width: calc(100vw - 64px); } }
</style>
