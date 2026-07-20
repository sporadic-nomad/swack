<script lang="ts">
  import { tick } from "svelte";
  import type { ChannelMemberSummary } from "$lib/tauri-client";
  import { colorFor, initials } from "./chat-ui";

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
  let mentionSelectionIndex = $state(0);
  let composerTextarea = $state<HTMLTextAreaElement | undefined>(undefined);
  let composerScrollTop = $state(0);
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
    const nextDraft = `${draft.slice(0, mention.start)}${mentionText}${separator}${suffix}`;
    resolvedAddresses = sortAddresses([
      ...adjustedAddressesForDraft(nextDraft),
      { start: mention.start, end: mention.start + mentionText.length, agentUserId: member.agent_user.id }
    ]);
    draft = nextDraft;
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
      : addressedAgentUserIdsForMessage();
    const shouldClearDraft = await onSend(text, addressedAgentUserIds);
    if (shouldClearDraft && draft === submittedDraft) {
      draft = "";
      draftCursor = 0;
      composerScrollTop = 0;
      resolvedAddresses = [];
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
