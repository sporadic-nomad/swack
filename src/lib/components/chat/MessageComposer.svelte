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
    onSend: (text: string, targetAgentUserIds: string[]) => Promise<boolean>;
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
  let showEmojiPicker = $state(false);

  const quickEmojis = ["🙂", "👍", "🎯", "💡", "✅", "👀"];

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

  function targetAgentUserIdsForMessage(text: string): string[] {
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

  async function insertDraftText(text: string) {
    if (!canSend) return;

    const selectionStart = composerTextarea?.selectionStart ?? draftCursor;
    const selectionEnd = composerTextarea?.selectionEnd ?? draftCursor;
    const nextCursor = selectionStart + text.length;
    draft = `${draft.slice(0, selectionStart)}${text}${draft.slice(selectionEnd)}`;
    draftCursor = nextCursor;
    mentionSelectionIndex = 0;

    // Keep toolbar actions in the editor so a mention or emoji flows naturally
    // into the surrounding draft instead of stealing the user's typing focus.
    await tick();
    composerTextarea?.focus();
    composerTextarea?.setSelectionRange(nextCursor, nextCursor);
  }

  async function startMention() {
    showEmojiPicker = false;
    await insertDraftText("@");
  }

  async function chooseEmoji(emoji: string) {
    showEmojiPicker = false;
    await insertDraftText(emoji);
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

    const targetAgentUserIds = isDirectMessage && directMessageAgentUserId
      ? [directMessageAgentUserId]
      : targetAgentUserIdsForMessage(text);
    const shouldClearDraft = await onSend(text, targetAgentUserIds);
    if (shouldClearDraft && draft === submittedDraft) {
      draft = "";
      draftCursor = 0;
      composerScrollTop = 0;
      await tick();
      composerTextarea?.scrollTo({ top: 0 });
    }
  }

  function handleKeydown(event: KeyboardEvent) {
    if (event.key === "Escape" && showEmojiPicker) {
      event.preventDefault();
      showEmojiPicker = false;
      return;
    }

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
  <!-- Editable draft with Slack-like utility and dispatch controls. -->
  <div class="composer-container">
    <div class="composer" class:disabled={!canSend}>
      <!-- Rich-text storage is not part of the V1 message contract. Keep the
           limited toolbar visible so the future formatting surface has a home. -->
      <div class="composer-format-toolbar" aria-label="Unavailable rich-text formatting actions">
        <span title="Rich-text editing is unavailable in this V1 prototype"><button class="format-action format-bold" aria-label="Bold is unavailable" disabled>B</button></span>
        <span title="Rich-text editing is unavailable in this V1 prototype"><button class="format-action format-italic" aria-label="Italic is unavailable" disabled>I</button></span>
        <span title="Rich-text editing is unavailable in this V1 prototype"><button class="format-action format-underline" aria-label="Underline is unavailable" disabled>U</button></span>
        <span title="Rich-text editing is unavailable in this V1 prototype"><button class="format-action format-strikethrough" aria-label="Strikethrough is unavailable" disabled>S</button></span>
      </div>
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
          onfocus={() => showEmojiPicker = false}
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
        <div class="composer-left-tools">
          <span title="Attachments are unavailable in this V1 prototype">
            <button class="attachment-button" aria-label="Attachments are unavailable in this V1 prototype" disabled>
              <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14" /></svg>
            </button>
          </span>
          <span title="Rich-text editing is unavailable in this V1 prototype">
            <button class="formatting-button" aria-label="Rich-text editing is unavailable in this V1 prototype" disabled>
              <span aria-hidden="true">Aa</span>
            </button>
          </span>
          <button
            class="composer-icon-button"
            onclick={() => showEmojiPicker = !showEmojiPicker}
            disabled={!canSend}
            aria-label="Choose an emoji"
            aria-haspopup="dialog"
            aria-expanded={showEmojiPicker}
            title="Choose an emoji"
          >
            <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="8.5"/><path d="M8.5 14.5c.9 1.25 2.1 1.9 3.5 1.9s2.6-.65 3.5-1.9"/><path d="M9 10h.01M15 10h.01"/></svg>
          </button>
          {#if !isDirectMessage}
            <button class="composer-icon-button mention-button" onclick={() => void startMention()} disabled={!canSend} aria-label="Mention an invited agent" title="Mention an invited agent">
              <span aria-hidden="true">@</span>
            </button>
          {/if}
        </div>
        <div class="composer-right-tools">
          <button class="send-button" class:ready={draft.trim().length > 0 && canSend} onclick={() => void sendMessage()} disabled={!canSend || draft.trim().length === 0} aria-label="Send message" title="Send message">
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12 14-7-4.6 14-3.1-5.1Z"/><path d="m11.3 13.9 7.7-8.9"/></svg>
          </button>
          <span class="send-divider" aria-hidden="true"></span>
          <span title="Additional send options are unavailable in this V1 prototype">
            <button class="send-options-button" aria-label="Additional send options are unavailable in this V1 prototype" disabled><svg viewBox="0 0 24 24" aria-hidden="true"><path d="m7 10 5 5 5-5"/></svg></button>
          </span>
        </div>
      </div>
    </div>
    {#if showEmojiPicker}
      <div class="emoji-picker" role="dialog" aria-label="Choose an emoji">
        {#each quickEmojis as emoji (emoji)}
          <button type="button" onclick={() => void chooseEmoji(emoji)} onmousedown={(event) => event.preventDefault()} aria-label={`Add ${emoji} to message`}>{emoji}</button>
        {/each}
      </div>
    {/if}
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
</div>
