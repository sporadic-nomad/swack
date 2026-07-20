<script lang="ts">
  import { tick } from "svelte";
  import type { ChannelMemberSummary } from "$lib/tauri-client";
  import { colorFor, initials } from "./chat-ui";

  type MentionTrigger = {
    start: number;
    end: number;
    query: string;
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

  let canSend = $derived(canDispatch && (!isDirectMessage || Boolean(directMessageAgentUserId)));
  let activeMention = $derived(isDirectMessage ? null : findMentionTrigger(draft, draftCursor));
  let mentionSuggestions = $derived(
    activeMention
      ? activeMembers
        .filter(({ agent_user }) => agent_user.display_name.toLocaleLowerCase().includes(activeMention.query.toLocaleLowerCase()))
        .slice(0, 6)
      : []
  );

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
    // Match complete names only, longest first, and preserve first appearance.
    // The backend receives IDs and deliberately never parses message text itself.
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
        if (target && !targetAgentUserIds.includes(target.agent_user.id)) targetAgentUserIds.push(target.agent_user.id);
      }
      mentionStart = normalizedText.indexOf("@", mentionStart + 1);
    }

    return targetAgentUserIds;
  }

  function updateDraftCursor(textarea: HTMLTextAreaElement) {
    draftCursor = textarea.selectionStart;
    mentionSelectionIndex = 0;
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

    // The textarea must render the new draft before selection can be restored.
    await tick();
    composerTextarea?.focus();
    composerTextarea?.setSelectionRange(nextCursor, nextCursor);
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
    if (shouldClearDraft && draft === submittedDraft) draft = "";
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
      <textarea
        bind:this={composerTextarea}
        bind:value={draft}
        onkeydown={handleKeydown}
        oninput={(event) => updateDraftCursor(event.currentTarget)}
        onselect={(event) => updateDraftCursor(event.currentTarget)}
        disabled={!canSend}
        placeholder={codexAvailable
          ? isDirectMessage
            ? `Message ${activeChannelName}`
            : `Message #${activeChannelName} · use @ to mention an agent`
          : "Codex is unavailable — history remains readable"}
        aria-label={`Message ${isDirectMessage ? "directly to " : ""}${activeChannelName}`}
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
  <!-- Dispatch shortcut guidance changes with Codex availability. -->
  <p class="compose-hint">
    {#if codexAvailable && isDirectMessage}
      Messages in this direct conversation are sent to {activeChannelName} · <kbd>Enter</kbd> sends · <kbd>Shift + Enter</kbd> adds a new line
    {:else if codexAvailable}
      Type <kbd>@</kbd> to choose an invited agent · <kbd>Enter</kbd> sends · <kbd>Shift + Enter</kbd> adds a new line
    {:else}
      Read-only while Codex is unavailable. Recheck Codex to enable dispatch.
    {/if}
  </p>
</div>
