<script lang="ts">
  import { Plus, SendHorizontal, Smile } from "@lucide/svelte";
  import { tick } from "svelte";
  import type { ChannelMemberSummary } from "$lib/tauri-client";
  import { colorFor, initials } from "./chat-ui";
  import {
    isTextFormatActive,
    toggleTextFormat,
    type TextFormat
  } from "./message-formatting";

  type MentionTrigger = {
    start: number;
    end: number;
    query: string;
  };

  type ResolvedAddress = {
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
  let draftSelectionEnd = $state(0);
  let mentionSelectionIndex = $state(0);
  let composerTextarea = $state<HTMLTextAreaElement | undefined>(undefined);
  let composerScrollTop = $state(0);
  let showEmojiPicker = $state(false);
  let showFormattingToolbar = $state(true);

  const quickEmojis = ["🙂", "👍", "🎯", "💡", "✅", "👀"];
  // Only an explicit suggestion selection creates an address. The visible
  // draft remains plain text, so it must never be used to infer an agent ID.
  let resolvedAddresses = $state<ResolvedAddress[]>([]);

  let canSend = $derived(canDispatch && (!isDirectMessage || Boolean(directMessageAgentUserId)));
  let activeMention = $derived(isDirectMessage ? null : findMentionTrigger(draft, draftCursor, resolvedAddresses));
  let mentionSuggestions = $derived(
    activeMention
      ? activeMembers
        .filter((member) => displayNameForMention(member).length > 0
          && member.agent_user.display_name.toLocaleLowerCase().includes(activeMention.query.toLocaleLowerCase()))
        .slice(0, 6)
      : []
  );
  let highlightedDraftSegments = $derived(draftSegments(draft, isDirectMessage ? [] : resolvedAddresses));
  let hasResolvedAddresses = $derived(!isDirectMessage && resolvedAddresses.length > 0);

  function isMentionBoundary(character: string): boolean {
    return !character || !/[\p{L}\p{N}_]/u.test(character);
  }

  function displayNameForMention(member: ChannelMemberSummary): string {
    return member.agent_user.display_name.trim();
  }

  function findMentionTrigger(
    text: string,
    cursor: number,
    addresses: ResolvedAddress[]
  ): MentionTrigger | null {
    const textBeforeCursor = text.slice(0, cursor);
    const mentionStart = textBeforeCursor.lastIndexOf("@");
    if (mentionStart < 0 || !isMentionBoundary(textBeforeCursor[mentionStart - 1] ?? "")) return null;

    // A selected suggestion is already an explicit address. Do not reopen its
    // menu merely because the user moves the caret through its visible text.
    if (addresses.some(({ start }) => start === mentionStart)) return null;

    const query = textBeforeCursor.slice(mentionStart + 1);
    if (query.includes("\n") || query.includes("@")) return null;
    return { start: mentionStart, end: cursor, query };
  }

  function draftSegments(text: string, addresses: ResolvedAddress[]): DraftSegment[] {
    if (addresses.length === 0) return [{ text, isMention: false }];

    const segments: DraftSegment[] = [];
    let previousEnd = 0;
    for (const address of addresses) {
      if (address.start > previousEnd) segments.push({ text: text.slice(previousEnd, address.start), isMention: false });
      segments.push({ text: text.slice(address.start, address.end), isMention: true });
      previousEnd = address.end;
    }
    if (previousEnd < text.length) segments.push({ text: text.slice(previousEnd), isMention: false });
    return segments;
  }

  function sortAddresses(addresses: ResolvedAddress[]): ResolvedAddress[] {
    return [...addresses].sort((left, right) => left.start - right.start || left.end - right.end);
  }

  function adjustedAddressesForDraft(nextDraft: string): ResolvedAddress[] {
    // Transform known address ranges through one text edit. Any edit that
    // touches a selected token invalidates it instead of guessing an ID from
    // the resulting display-name text.
    let sharedPrefixLength = 0;
    while (
      sharedPrefixLength < draft.length
      && sharedPrefixLength < nextDraft.length
      && draft[sharedPrefixLength] === nextDraft[sharedPrefixLength]
    ) {
      sharedPrefixLength += 1;
    }

    let previousSuffixStart = draft.length;
    let nextSuffixStart = nextDraft.length;
    while (
      previousSuffixStart > sharedPrefixLength
      && nextSuffixStart > sharedPrefixLength
      && draft[previousSuffixStart - 1] === nextDraft[nextSuffixStart - 1]
    ) {
      previousSuffixStart -= 1;
      nextSuffixStart -= 1;
    }

    const offset = nextSuffixStart - previousSuffixStart;
    return resolvedAddresses.flatMap((address) => {
      if (previousSuffixStart <= address.start) {
        return [{ ...address, start: address.start + offset, end: address.end + offset }];
      }
      if (sharedPrefixLength >= address.end) return [address];
      return [];
    });
  }

  function handleDraftInput(textarea: HTMLTextAreaElement) {
    const nextDraft = textarea.value;
    resolvedAddresses = adjustedAddressesForDraft(nextDraft);
    draft = nextDraft;
    updateDraftCursor(textarea);
  }

  function addressedAgentUserIdsForMessage(): string[] {
    // Preserve selected-address order and omit duplicates. Manually typed
    // lookalikes remain text-only, including ambiguous display names.
    return [...new Set(sortAddresses(resolvedAddresses).map(({ agentUserId }) => agentUserId))];
  }

  function updateDraftCursor(textarea: HTMLTextAreaElement) {
    draftCursor = textarea.selectionStart;
    draftSelectionEnd = textarea.selectionEnd;
    mentionSelectionIndex = 0;
  }

  function updateComposerScroll(textarea: HTMLTextAreaElement) {
    composerScrollTop = textarea.scrollTop;
  }

  async function restoreDraftSelection(selectionStart: number, selectionEnd = selectionStart) {
    draftCursor = selectionStart;
    draftSelectionEnd = selectionEnd;
    await tick();
    composerTextarea?.focus();
    composerTextarea?.setSelectionRange(selectionStart, selectionEnd);
    if (composerTextarea) updateComposerScroll(composerTextarea);
  }

  async function insertDraftText(text: string) {
    if (!canSend) return;

    const selectionStart = composerTextarea?.selectionStart ?? draftCursor;
    const selectionEnd = composerTextarea?.selectionEnd ?? draftSelectionEnd;
    const nextCursor = selectionStart + text.length;
    const nextDraft = `${draft.slice(0, selectionStart)}${text}${draft.slice(selectionEnd)}`;
    resolvedAddresses = adjustedAddressesForDraft(nextDraft);
    draft = nextDraft;
    draftCursor = nextCursor;
    mentionSelectionIndex = 0;

    // Keep toolbar actions in the editor so a mention or emoji flows naturally
    // into the surrounding draft instead of stealing the user's typing focus.
    await restoreDraftSelection(nextCursor);
  }

  async function applyTextFormat(format: TextFormat) {
    if (!canSend) return;

    const selectionStart = composerTextarea?.selectionStart ?? draftCursor;
    const selectionEnd = composerTextarea?.selectionEnd ?? draftSelectionEnd;
    const formattedDraft = toggleTextFormat(draft, selectionStart, selectionEnd, format);
    resolvedAddresses = adjustedAddressesForDraft(formattedDraft.text);
    draft = formattedDraft.text;
    draftCursor = formattedDraft.selectionEnd;
    mentionSelectionIndex = 0;
    await restoreDraftSelection(formattedDraft.selectionStart, formattedDraft.selectionEnd);
  }

  function isFormatActive(format: TextFormat): boolean {
    return isTextFormatActive(
      draft,
      draftCursor,
      draftSelectionEnd,
      format
    );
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
    const nextDraft = `${draft.slice(0, mention.start)}${mentionText}${separator}${suffix}`;
    resolvedAddresses = sortAddresses([
      ...adjustedAddressesForDraft(nextDraft),
      { start: mention.start, end: mention.start + mentionText.length, agentUserId: member.agent_user.id }
    ]);
    draft = nextDraft;
    draftCursor = nextCursor;
    mentionSelectionIndex = 0;

    // The textarea must render the new draft before selection can be restored.
    await restoreDraftSelection(nextCursor);
  }

  async function sendMessage() {
    // Keep the original draft so a late response cannot erase text entered after
    // submission (or a draft that now belongs to a different selected channel).
    const submittedDraft = draft;
    const text = submittedDraft.trim();
    if (!text || !canSend) return;

    const addressedAgentUserIds = isDirectMessage && directMessageAgentUserId
      ? [directMessageAgentUserId]
      : addressedAgentUserIdsForMessage();
    const shouldClearDraft = await onSend(text, addressedAgentUserIds);
    if (shouldClearDraft && draft === submittedDraft) {
      draft = "";
      draftCursor = 0;
      draftSelectionEnd = 0;
      composerScrollTop = 0;
      resolvedAddresses = [];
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

    if ((event.metaKey || event.ctrlKey) && !event.altKey) {
      const format = event.key.toLocaleLowerCase() === "b"
        ? "bold"
        : event.key.toLocaleLowerCase() === "i"
          ? "italic"
          : event.key.toLocaleLowerCase() === "u"
            ? "underline"
            : event.shiftKey && event.key.toLocaleLowerCase() === "x"
              ? "strikethrough"
              : null;
      if (format) {
        event.preventDefault();
        void applyTextFormat(format);
        return;
      }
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
      {#if showFormattingToolbar}
        <!-- Formatting is stored as portable text markers and rendered safely in the transcript. -->
        <div class="composer-format-toolbar" role="toolbar" aria-label="Format message">
          <button type="button" class="format-action format-bold" onclick={() => void applyTextFormat("bold")} onmousedown={(event) => event.preventDefault()} aria-label="Bold" aria-pressed={isFormatActive("bold")} disabled={!canSend} title="Bold (⌘B)">B</button>
          <button type="button" class="format-action format-italic" onclick={() => void applyTextFormat("italic")} onmousedown={(event) => event.preventDefault()} aria-label="Italic" aria-pressed={isFormatActive("italic")} disabled={!canSend} title="Italic (⌘I)">I</button>
          <button type="button" class="format-action format-underline" onclick={() => void applyTextFormat("underline")} onmousedown={(event) => event.preventDefault()} aria-label="Underline" aria-pressed={isFormatActive("underline")} disabled={!canSend} title="Underline (⌘U)">U</button>
          <button type="button" class="format-action format-strikethrough" onclick={() => void applyTextFormat("strikethrough")} onmousedown={(event) => event.preventDefault()} aria-label="Strikethrough" aria-pressed={isFormatActive("strikethrough")} disabled={!canSend} title="Strikethrough (⌘⇧X)">S</button>
        </div>
      {/if}
      <div class="composer-input-layer">
        {#if hasResolvedAddresses}
          <!-- The textarea remains the accessible editor; this layer only paints resolved tokens. -->
          <div class="composer-text-layer" aria-hidden="true" style:transform={`translateY(-${composerScrollTop}px)`}>
            {#each highlightedDraftSegments as segment, index (`${index}-${segment.text}`)}
              <span class:mention-token={segment.isMention}>{segment.text}</span>
            {/each}
          </div>
        {/if}
        <textarea
          bind:this={composerTextarea}
          value={draft}
          class="composer-input"
          class:mention-overlay={hasResolvedAddresses}
          onkeydown={handleKeydown}
          oninput={(event) => handleDraftInput(event.currentTarget)}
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
              <Plus aria-hidden="true" />
            </button>
          </span>
          <button
            type="button"
            class="formatting-button"
            onclick={() => showFormattingToolbar = !showFormattingToolbar}
            disabled={!canSend}
            aria-label={showFormattingToolbar ? "Hide formatting toolbar" : "Show formatting toolbar"}
            aria-expanded={showFormattingToolbar}
            title={showFormattingToolbar ? "Hide formatting toolbar" : "Show formatting toolbar"}
          ><span aria-hidden="true">Aa</span></button>
          <button
            class="composer-icon-button"
            onclick={() => showEmojiPicker = !showEmojiPicker}
            disabled={!canSend}
            aria-label="Choose an emoji"
            aria-haspopup="dialog"
            aria-expanded={showEmojiPicker}
            title="Choose an emoji"
          >
            <Smile aria-hidden="true" />
          </button>
          {#if !isDirectMessage}
            <button class="composer-icon-button mention-button" onclick={() => void startMention()} disabled={!canSend} aria-label="Mention an invited agent" title="Mention an invited agent">
              <span aria-hidden="true">@</span>
            </button>
          {/if}
        </div>
        <div class="composer-right-tools">
          <button class="send-button" class:ready={draft.trim().length > 0 && canSend} onclick={() => void sendMessage()} disabled={!canSend || draft.trim().length === 0} aria-label="Send message" title="Send message">
            <SendHorizontal aria-hidden="true" />
          </button>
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
