<script lang="ts">
  import type { AppError, ChannelEvent, ChannelMemberSummary, ChannelSummary, CodexAvailability } from "$lib/tauri-client";
  import { colorFor, formatTime, initials } from "./chat-ui";

  type Props = {
    appError: AppError | null;
    availability: CodexAvailability | null;
    isRechecking: boolean;
    selectedChannel: ChannelSummary | null;
    activeChannelName: string;
    isDirectMessage: boolean;
    activeMembers: ChannelMemberSummary[];
    transcript: ChannelEvent[];
    visibleAgentOutput: [string, string][];
    isLoadingTranscript: boolean;
    hasOlderTranscriptEvents: boolean;
    isLoadingEarlierTranscript: boolean;
    onRecheckAvailability: () => void;
    onLoadEarlierTranscript: () => void;
  };

  let {
    appError,
    availability,
    isRechecking,
    selectedChannel,
    activeChannelName,
    isDirectMessage,
    activeMembers,
    transcript,
    visibleAgentOutput,
    isLoadingTranscript,
    hasOlderTranscriptEvents,
    isLoadingEarlierTranscript,
    onRecheckAvailability,
    onLoadEarlierTranscript
  }: Props = $props();

  // This component deliberately performs no reads or reconciliation. Its data
  // is the route coordinator's latest canonical channel snapshot plus transient
  // output that has already passed the route's session and byte-limit checks.

  function memberForAgent(agentUserId: string | null): ChannelMemberSummary | undefined {
    return agentUserId ? activeMembers.find(({ agent_user }) => agent_user.id === agentUserId) : undefined;
  }

  function displayAuthor(event: ChannelEvent): string {
    if (event.author_type === "local_user") return "You";
    if (event.author_type === "system") return "Swack";
    return memberForAgent(event.author_agent_user_id)?.agent_user.display_name ?? "Agent";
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

  function sessionName(sessionId: string): string {
    return activeMembers.find(({ agent_session_id }) => agent_session_id === sessionId)?.agent_user.display_name ?? "Agent";
  }
</script>

<div class="messages-area">
  <!-- Safe request errors and read-only availability guidance. -->
  {#if appError}
    <div class="app-error" role="alert">{appError.message}</div>
  {/if}
  {#if availability?.state === "unavailable"}
    <div class="availability-banner">
      <strong>Codex is unavailable.</strong> Durable channels and history remain available, but sending and dispatch are disabled until a recheck succeeds.
      <button onclick={onRecheckAvailability} disabled={isRechecking}>{isRechecking ? "Checking…" : "Recheck Codex"}</button>
    </div>
  {/if}
  <!-- Conversation introduction remains visible before or after transcript data loads. -->
  <div class="welcome-block">
    <h2>{selectedChannel ? isDirectMessage ? `Direct message with ${activeChannelName}` : `Welcome to #${activeChannelName}` : "Welcome to Swack"}</h2>
  </div>
  <div class="day-divider"><span>DURABLE TRANSCRIPT</span></div>

  <!-- Canonical saved events, followed by non-persisted live agent output. -->
  <div class="message-list" aria-busy={isLoadingTranscript}>
    {#if !selectedChannel}
      <p class="empty-transcript">Select a channel or direct message from the sidebar to browse its saved history.</p>
    {:else if transcript.length === 0 && isLoadingTranscript}
      <!-- Only an initial empty read replaces the empty-state copy. Refreshes
        keep keyed message nodes mounted so their scroll position is stable. -->
      <p class="empty-transcript">Loading saved history…</p>
    {:else if transcript.length === 0}
      <p class="empty-transcript">No saved events in this conversation yet.</p>
    {:else}
      {#if hasOlderTranscriptEvents}
        <button
          class="load-earlier"
          onclick={onLoadEarlierTranscript}
          disabled={isLoadingEarlierTranscript}
          aria-label="Load earlier durable transcript events"
        >{isLoadingEarlierTranscript ? "Loading earlier messages…" : "Load earlier messages"}</button>
      {/if}
      {#each transcript as event (event.id)}
        <!-- A durable message or compact agent lifecycle event. -->
        <article class:system-message={event.type !== "message"} class="message" aria-label={event.type === "message" ? undefined : "System lifecycle event"}>
          <span class="avatar message-avatar" style={`--avatar: ${colorFor(event.author_agent_user_id ?? event.author_type)}`}>{initials(displayAuthor(event))}</span>
          <div class="message-content">
            <div class="message-meta"><strong>{displayAuthor(event)}</strong><time>{formatTime(event.created_at)}</time></div>
            <p>{eventSummary(event)}</p>
          </div>
        </article>
      {/each}
      {#each visibleAgentOutput as [sessionId, delta] (sessionId)}
        <!-- Transient delta: never merged into the durable transcript. -->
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
