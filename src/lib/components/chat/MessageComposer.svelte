<script lang="ts">
  import { tick } from "svelte";
  import type { ChannelMemberSummary } from "$lib/tauri-client";
  import { colorFor, initials } from "./chat-ui";

  type MentionTrigger = {
    start: number;
    end: number;
    query: string;
  };

  type ResolvedMention = {
    start: number;
    end: number;
    agentUserId: string;
  };

  type DraftSegment = {
    text: string;
    isMention: boolean;
  };

  type Props = {
    activeChannelName: string;
    activeMembers: ChannelMemberSummary[];
    isDirectMessage: boolean;
    directMessageAgentUserId: string | null;
    canDispatch: boolean;
    codexAvailable: boolean;
    onSend: (text: string, addressedAgentUserIds: string[]) => Promise<boolean>;
  };

  let {
    activeChannelName,
    activeMembers,
    isDirectMessage,
    directMessageAgentUserId,
    canDispatch,
    codexAvailable,
    onSend
  }: Props = $props();

  // Draft and keyboard-navigation state belong here because they are purely
  // local UI concerns. The route receives only a submitted, resolved request.
  let draft = $state("");
  let draftCursor = $state(0);
  let mentionSelectionIndex = $state(0);
  let composerTextarea = $state<HTMLTextAreaElement | undefined>(undefined);
  let composerScrollTop = $state(0);

  let canSend = $derived(canDispatch && (!isDirectMessage || Boolean(directMessageAgentUserId)));
  let activeMention = $derived(isDirectMessage ? null : findMentionTrigger(draft, draftCursor));
  let mentionSuggestions = $derived(
    activeMention
      ? activeMembers
        .filter(({ agent_user }) => agent_user.display_name.toLocaleLowerCase().includes(activeMention.query.toLocaleLowerCase()))
        .slice(0, 6)
      : []
  );
  let resolvedMentions = $derived(isDirectMessage ? [] : resolvedMentionsIn(draft));
  let highlightedDraftSegments = $derived(draftSegments(draft, resolvedMentions));
  let hasResolvedMentions = $derived(resolvedMentions.length > 0);

  function isMentionBoundary(character: string): boolean {
    return !character || !/[\p{L}\p{N}_]/u.test(character);
  }

  function displayNameForMention(member: ChannelMemberSummary): string {
    return member.agent_user.display_name.trim();
  }

  function membersByLongestName(): ChannelMemberSummary[] {
    return [...activeMembers]
      .filter((member) => displayNameForMention(member).length > 0)
      .sort((left, right) => displayNameForMention(right).length - displayNameForMention(left).length);
  }

  function memberForMentionAt(text: string, mentionStart: number): ChannelMemberSummary | null {
    const normalizedText = text.toLocaleLowerCase();
    return membersByLongestName().find((member) => {
      const mentionName = displayNameForMention(member).toLocaleLowerCase();
      const mentionEnd = mentionStart + mentionName.length + 1;
      return normalizedText.startsWith(mentionName, mentionStart + 1)
        && isMentionBoundary(normalizedText[mentionEnd] ?? "");
    }) ?? null;
  }

  function findMentionTrigger(text: string, cursor: number): MentionTrigger | null {
    const textBeforeCursor = text.slice(0, cursor);
    const mentionStart = textBeforeCursor.lastIndexOf("@");
    if (mentionStart < 0 || !isMentionBoundary(textBeforeCursor[mentionStart - 1] ?? "")) return null;

    // A completed mention remains in the draft after a separator or additional
    // prose. It is no longer an active query, so the empty-state menu must not
    // appear beneath an already-resolved channel member.
    const completedMember = memberForMentionAt(text, mentionStart);
    if (completedMember) {
      const mentionEnd = mentionStart + displayNameForMention(completedMember).length + 1;
      if (mentionEnd <= cursor) return null;
    }

    const query = textBeforeCursor.slice(mentionStart + 1);
    if (query.includes("\n") || query.includes("@")) return null;
    return { start: mentionStart, end: cursor, query };
  }

  function resolvedMentionsIn(text: string): ResolvedMention[] {
    const mentions: ResolvedMention[] = [];
    let mentionStart = text.indexOf("@");

    while (mentionStart >= 0) {
      if (isMentionBoundary(text[mentionStart - 1] ?? "")) {
        const member = memberForMentionAt(text, mentionStart);
        if (member) {
          const mentionEnd = mentionStart + displayNameForMention(member).length + 1;
          mentions.push({ start: mentionStart, end: mentionEnd, agentUserId: member.agent_user.id });
          mentionStart = text.indexOf("@", mentionEnd);
          continue;
        }
      }
      mentionStart = text.indexOf("@", mentionStart + 1);
    }

    return mentions;
  }

  function draftSegments(text: string, mentions: ResolvedMention[]): DraftSegment[] {
    if (mentions.length === 0) return [{ text, isMention: false }];

    const segments: DraftSegment[] = [];
    let previousEnd = 0;
    for (const mention of mentions) {
      if (mention.start > previousEnd) segments.push({ text: text.slice(previousEnd, mention.start), isMention: false });
      segments.push({ text: text.slice(mention.start, mention.end), isMention: true });
      previousEnd = mention.end;
    }
    if (previousEnd < text.length) segments.push({ text: text.slice(previousEnd), isMention: false });
    return segments;
  }

  function addressedAgentUserIdsForMessage(text: string): string[] {
    // The backend receives resolved IDs and deliberately never parses message
    // text itself. Preserve first appearance and omit duplicate mentions.
    return [...new Set(resolvedMentionsIn(text).map(({ agentUserId }) => agentUserId))];
  }

  function updateDraftCursor(textarea: HTMLTextAreaElement) {
    draftCursor = textarea.selectionStart;
    mentionSelectionIndex = 0;
  }

  function updateComposerScroll(textarea: HTMLTextAreaElement) {
    composerScrollTop = textarea.scrollTop;
  }

  async function selectMention(member: ChannelMemberSummary) {
    const mention = activeMention;
    if (!mention) return;

    const mentionText = `@${displayNameForMention(member)}`;
    const suffix = draft.slice(mention.end);
    const separator = suffix.startsWith(" ") || suffix.startsWith("\n") ? "" : " ";
    const nextCursor = mention.start + mentionText.length + separator.length;
    draft = `${draft.slice(0, mention.start)}${mentionText}${separator}${suffix}`;
    draftCursor = nextCursor;
    mentionSelectionIndex = 0;

    // The textarea must render the new draft before selection can be restored.
    await tick();
    composerTextarea?.focus();
    composerTextarea?.setSelectionRange(nextCursor, nextCursor);
    if (composerTextarea) updateComposerScroll(composerTextarea);
  }

  async function sendMessage() {
    // Keep the original draft so a late response cannot erase text entered after
    // submission (or a draft that now belongs to a different selected channel).
    const submittedDraft = draft;
    const text = submittedDraft.trim();
    if (!text || !canSend) return;

    const addressedAgentUserIds = isDirectMessage && directMessageAgentUserId
      ? [directMessageAgentUserId]
      : addressedAgentUserIdsForMessage(text);
    const shouldClearDraft = await onSend(text, addressedAgentUserIds);
    if (shouldClearDraft && draft === submittedDraft) {
      draft = "";
      draftCursor = 0;
      composerScrollTop = 0;
      await tick();
      composerTextarea?.scrollTo({ top: 0 });
    }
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
</script>

<div class="composer-wrap">
  <!-- Editable draft and V1-limited formatting/send controls. -->
  <div class="composer-container">
    <div class="composer" class:disabled={!canSend}>
      <div class="composer-input-layer">
        {#if hasResolvedMentions}
          <!-- The textarea remains the accessible editor; this layer only paints resolved tokens. -->
          <div class="composer-text-layer" aria-hidden="true" style:transform={`translateY(-${composerScrollTop}px)`}>
            {#each highlightedDraftSegments as segment, index (`${index}-${segment.text}`)}
              <span class:mention-token={segment.isMention}>{segment.text}</span>
            {/each}
          </div>
        {/if}
        <textarea
          bind:this={composerTextarea}
          bind:value={draft}
          class="composer-input"
          class:mention-overlay={hasResolvedMentions}
          onkeydown={handleKeydown}
          oninput={(event) => updateDraftCursor(event.currentTarget)}
          onselect={(event) => updateDraftCursor(event.currentTarget)}
          onscroll={(event) => updateComposerScroll(event.currentTarget)}
          disabled={!canSend}
          placeholder={codexAvailable
            ? isDirectMessage
              ? `Message ${activeChannelName}`
              : `Message #${activeChannelName} · use @ to mention an agent`
            : "Codex is unavailable — history remains readable"}
          aria-label={`Message ${isDirectMessage ? "directly to " : ""}${activeChannelName}`}
        ></textarea>
      </div>
      <div class="composer-toolbar">
        <div class="format-tools">
          <button aria-label="Attachments are unavailable in this V1 prototype" title="Attachments are unavailable in this V1 prototype" disabled><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14" /></svg></button>
          <span class="toolbar-line"></span>
          <button class="format-bold" aria-label="Rich-text editing is unavailable in this V1 prototype" title="Rich-text editing is unavailable in this V1 prototype" disabled>B</button>
          <button class="format-italic" aria-label="Rich-text editing is unavailable in this V1 prototype" title="Rich-text editing is unavailable in this V1 prototype" disabled>I</button>
        </div>
        <div class="send-tools">
          <button aria-label="Emoji" disabled>☺</button>
          <button class="send-button" class:ready={draft.trim().length > 0 && canSend} onclick={() => void sendMessage()} disabled={!canSend || draft.trim().length === 0} aria-label="Send message">
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/></svg>
          </button>
        </div>
      </div>
    </div>
    {#if canSend && activeMention}
      <!-- Keyboard- and pointer-selectable invited-agent mention suggestions. -->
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
  <!-- Addressing guidance changes with Codex availability. -->
  <p class="compose-hint">
    {#if codexAvailable && isDirectMessage}
      Messages in this direct conversation address {activeChannelName} · <kbd>Enter</kbd> sends · <kbd>Shift + Enter</kbd> adds a new line
    {:else if codexAvailable}
      All invited agents receive activity. Type <kbd>@</kbd> to address an agent and require its visible reply · <kbd>Enter</kbd> sends · <kbd>Shift + Enter</kbd> adds a new line
    {:else}
      Read-only while Codex is unavailable. Recheck Codex to enable dispatch.
    {/if}
  </p>
</div>
