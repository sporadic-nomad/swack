<script lang="ts">
  import { tick } from "svelte";
  import type {
    AgentUserSummary,
    AppError,
    ChannelEvent,
    ChannelMemberSummary,
    ChannelSummary,
    CodexAvailability
  } from "$lib/tauri-client";
  import { colorFor, formatDateDivider, formatTime, initials, type AgentAvatarColors } from "./chat-ui";
  import { richTextSegments, type RichTextSegment } from "./message-formatting";

  type Props = {
    appError: AppError | null;
    availability: CodexAvailability | null;
    isRechecking: boolean;
    selectedChannel: ChannelSummary | null;
    activeChannelName: string;
    isDirectMessage: boolean;
    activeMembers: ChannelMemberSummary[];
    historicalAgentUsers?: AgentUserSummary[];
    agentAvatarColors?: AgentAvatarColors;
    transcript: ChannelEvent[];
    visibleAgentOutput: [string, string][];
    workingAgentSessionIds: string[];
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
    historicalAgentUsers = [],
    agentAvatarColors = {},
    transcript,
    visibleAgentOutput,
    workingAgentSessionIds,
    isLoadingTranscript,
    hasOlderTranscriptEvents,
    isLoadingEarlierTranscript,
    onRecheckAvailability,
    onLoadEarlierTranscript
  }: Props = $props();

  // This component deliberately performs no reads or reconciliation. Its data
  // is the route coordinator's latest canonical channel snapshot plus transient
  // output that has already passed the route's session and byte-limit checks.

  // Runtime lifecycle records remain durable for job reconciliation, but they
  // are implementation detail rather than conversation content.
  let visibleTranscript = $derived(transcript.filter((event) => event.type === "message"));
  let dateDividerLabel = $derived(formatDateDivider(
    visibleTranscript[0]?.created_at ?? selectedChannel?.channel.created_at ?? new Date().toISOString()
  ));

  function memberForAgent(agentUserId: string | null): ChannelMemberSummary | undefined {
    return agentUserId ? activeMembers.find(({ agent_user }) => agent_user.id === agentUserId) : undefined;
  }

  // Active members drive sessions and composer controls. The separate public
  // historical directory labels immutable events after an agent is deactivated
  // without restoring it as a live participant.
  function historicalAgentFor(agentUserId: string | null): AgentUserSummary | undefined {
    return agentUserId
      ? historicalAgentUsers.find(({ id }) => id === agentUserId)
      : undefined;
  }

  function displayAuthor(event: ChannelEvent): string {
    if (event.author_type === "local_user") return "You";
    if (event.author_type === "system") return "Swack";
    return historicalAgentFor(event.author_agent_user_id)?.display_name ?? "Agent";
  }

  function sessionName(sessionId: string): string {
    return activeMembers.find(({ agent_session_id }) => agent_session_id === sessionId)?.agent_user.display_name ?? "Agent";
  }

  function eventAvatarColor(event: ChannelEvent): string {
    return colorFor(event.author_agent_user_id ?? event.author_type, agentAvatarColors);
  }

  function sessionAvatarColor(sessionId: string): string {
    const member = activeMembers.find(({ agent_session_id }) => agent_session_id === sessionId);
    return colorFor(member?.agent_user.id ?? sessionId, agentAvatarColors);
  }

  type TextSegment = RichTextSegment & { isAddressed: boolean };

  function formattedSegments(text: string, isAddressed: boolean): TextSegment[] {
    return richTextSegments(text).map((segment) => ({ ...segment, isAddressed }));
  }

  // Highlight only IDs that arrived in canonical durable metadata. The visible
  // text is used solely to locate that already-authorized display name; typing
  // a lookalike `@name` can never create an addressed state in the UI.
  function messageSegments(text: string, addressedAgentUserIds: string[]): TextSegment[] {
    if (addressedAgentUserIds.length === 0) return formattedSegments(text, false);

    const names = addressedAgentUserIds
      .map((agentUserId) => historicalAgentFor(agentUserId)?.display_name)
      .filter((name): name is string => Boolean(name))
      .sort((left, right) => right.length - left.length);
    if (names.length === 0) return formattedSegments(text, false);

    const expression = new RegExp(`@(?:${names.map(escapeRegex).join("|")})(?![\\p{L}\\p{N}_])`, "gu");
    const segments: TextSegment[] = [];
    let offset = 0;
    for (const match of text.matchAll(expression)) {
      const index = match.index ?? 0;
      if (index > offset) segments.push(...formattedSegments(text.slice(offset, index), false));
      segments.push(...formattedSegments(match[0], true));
      offset = index + match[0].length;
    }
    if (offset < text.length) segments.push(...formattedSegments(text.slice(offset), false));
    return segments.length > 0 ? segments : formattedSegments(text, false);
  }

  // Double line breaks represent paragraphs in the text-only message format.
  // Render them as separate blocks so their rhythm is intentional rather than
  // borrowing a whole text line's height from `white-space: pre-wrap`.
  function messageParagraphs(text: string, addressedAgentUserIds: string[]): TextSegment[][] {
    return text
      .split(/\r?\n[ \t]*\r?\n/)
      .map((paragraph) => messageSegments(paragraph, addressedAgentUserIds));
  }

  function escapeRegex(value: string): string {
    return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  }

  function workingLabel(sessionIds: string[]): string {
    const names = sessionIds
      .map((sessionId) => activeMembers.find(({ agent_session_id }) => agent_session_id === sessionId)?.agent_user.display_name)
      .filter((name): name is string => Boolean(name));
    if (names.length === 1) return `${names[0]} is thinking`;
    if (names.length === 2) return `${names[0]} and ${names[1]} are thinking`;
    if (names.length > 2) return `${names[0]}, ${names[1]}, and ${names.length - 2} others are thinking`;
    return "";
  }

  let workingAgentLabel = $derived(workingLabel(workingAgentSessionIds));
  let messagesArea = $state<HTMLElement | undefined>(undefined);
  let observedChannelId = $state<string | null>(null);
  let lastVisibleMessageId = $state<string | null>(null);
  let lastVisibleAgentOutputSignature = $state("");
  let lastWorkingAgentLabel = $state("");
  let hasEstablishedTranscript = $state(false);
  let followLatestMessageRequest = $state(0);
  let followLatestMessageBehavior = $state<ScrollBehavior>("smooth");

  function isScrolledToBottom(element: HTMLElement): boolean {
    // WebKit may report fractional scroll offsets against integer dimensions.
    return element.scrollHeight - element.scrollTop - element.clientHeight <= 8;
  }

  function agentOutputSignature(output: [string, string][]): string {
    // Output only appends or is removed, so session IDs and text lengths are a
    // compact signal for every transient height-changing update.
    return output.map(([sessionId, delta]) => `${sessionId}:${delta.length}`).join("|");
  }

  async function followLatestMessage(request: number, behavior: ScrollBehavior) {
    // Wait for Svelte to render the newly received message before reading the
    // expanded scroll height. A later request supersedes this one.
    await tick();
    if (request !== followLatestMessageRequest || !messagesArea) return;
    messagesArea.scrollTo({ top: messagesArea.scrollHeight, behavior });
  }

  $effect.pre(() => {
    const channelId = selectedChannel?.channel.id ?? null;
    const newestMessageId = visibleTranscript.at(-1)?.id ?? null;
    const visibleAgentOutputSignature = agentOutputSignature(visibleAgentOutput);

    // Loading a newly selected channel establishes a baseline without moving
    // the reader. Only messages appended to an already-rendered transcript
    // may follow the viewport.
    if (channelId !== observedChannelId) {
      observedChannelId = channelId;
      lastVisibleMessageId = newestMessageId;
      lastVisibleAgentOutputSignature = visibleAgentOutputSignature;
      lastWorkingAgentLabel = workingAgentLabel;
      hasEstablishedTranscript = !isLoadingTranscript;
      return;
    }

    if (!hasEstablishedTranscript) {
      lastVisibleMessageId = newestMessageId;
      lastVisibleAgentOutputSignature = visibleAgentOutputSignature;
      lastWorkingAgentLabel = workingAgentLabel;
      if (!isLoadingTranscript) hasEstablishedTranscript = true;
      return;
    }

    const appendedMessage = newestMessageId !== lastVisibleMessageId;
    const changedAgentActivity = visibleAgentOutputSignature !== lastVisibleAgentOutputSignature
      || workingAgentLabel !== lastWorkingAgentLabel;
    if (!appendedMessage && !changedAgentActivity) return;

    const shouldFollow = messagesArea && isScrolledToBottom(messagesArea);
    lastVisibleMessageId = newestMessageId;
    lastVisibleAgentOutputSignature = visibleAgentOutputSignature;
    lastWorkingAgentLabel = workingAgentLabel;
    if (shouldFollow) {
      // Streaming output can update several times during a smooth animation,
      // so keep transient activity pinned immediately. Saved messages retain
      // the gentler one-shot motion.
      followLatestMessageBehavior = appendedMessage ? "smooth" : "auto";
      followLatestMessageRequest += 1;
    }
  });

  $effect(() => {
    if (followLatestMessageRequest > 0) {
      void followLatestMessage(followLatestMessageRequest, followLatestMessageBehavior);
    }
  });
</script>

<div class="messages-area" bind:this={messagesArea}>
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
  <div class="day-divider">
    <span class="day-divider-pill">
      {dateDividerLabel}
    </span>
  </div>

  <!-- Canonical saved events, followed by non-persisted live agent activity. -->
  <div class="message-list" aria-busy={isLoadingTranscript}>
    {#if !selectedChannel}
      <p class="empty-transcript">Select a channel or direct message from the sidebar to browse its saved history.</p>
    {:else if visibleTranscript.length === 0 && isLoadingTranscript}
      <!-- Only an initial empty read replaces the empty-state copy. Refreshes
        keep keyed message nodes mounted so their scroll position is stable. -->
      <p class="empty-transcript">Loading saved history…</p>
    {:else if visibleTranscript.length === 0}
      <p class="empty-transcript">No saved messages in this conversation yet.</p>
    {:else}
      {#if hasOlderTranscriptEvents}
        <button
          class="load-earlier"
          onclick={onLoadEarlierTranscript}
          disabled={isLoadingEarlierTranscript}
          aria-label="Load earlier durable transcript events"
        >{isLoadingEarlierTranscript ? "Loading earlier messages…" : "Load earlier messages"}</button>
      {/if}
      {#each visibleTranscript as event (event.id)}
        <!-- Lifecycle records stay available to the route, but do not interrupt the conversation. -->
        <article class="message">
          <span class="avatar message-avatar" style={`--avatar: ${eventAvatarColor(event)}`}>{initials(displayAuthor(event))}</span>
          <div class="message-content">
            <div class="message-meta"><strong>{displayAuthor(event)}</strong><time>{formatTime(event.created_at)}</time></div>
            <div class="message-copy">
              {#each messageParagraphs(event.text, event.addressed_agent_user_ids) as paragraph, paragraphIndex (`${paragraphIndex}-${paragraph.map(({ text }) => text).join("")}`)}
                <p>{#each paragraph as segment, index (`${index}-${segment.text}`)}<span class:mention-token={segment.isAddressed} class:message-bold={segment.bold} class:message-italic={segment.italic} class:message-underline={segment.underline} class:message-strikethrough={segment.strikethrough}>{segment.text}</span>{/each}</p>
              {/each}
            </div>
          </div>
        </article>
      {/each}
    {/if}
    {#each visibleAgentOutput as [sessionId, delta] (sessionId)}
      <!-- Transient delta: never merged into the durable transcript. -->
      <article class="message transient-output">
        <span class="avatar message-avatar" style={`--avatar: ${sessionAvatarColor(sessionId)}`}>{initials(sessionName(sessionId))}</span>
        <div class="message-content">
          <div class="message-meta"><strong>{sessionName(sessionId)}</strong><time>Live output</time></div>
          <div class="message-copy">
            {#each messageParagraphs(delta, []) as paragraph, paragraphIndex (`${paragraphIndex}-${paragraph.map(({ text }) => text).join("")}`)}
              <p>{#each paragraph as segment, index (`${index}-${segment.text}`)}<span class:message-bold={segment.bold} class:message-italic={segment.italic} class:message-underline={segment.underline} class:message-strikethrough={segment.strikethrough}>{segment.text}</span>{/each}</p>
            {/each}
          </div>
        </div>
      </article>
    {/each}
    {#if workingAgentLabel}
      <!-- Job state creates immediate, Slack-like activity feedback before text arrives. -->
      <div class="typing-indicator" role="status" aria-live="polite">
        <div class="typing-copy">
          <strong>{workingAgentLabel}</strong>
          <span class="typing-dots" aria-hidden="true"><span></span><span></span><span></span></span>
        </div>
      </div>
    {/if}
  </div>
</div>
