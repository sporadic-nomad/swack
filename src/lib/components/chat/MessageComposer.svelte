<script lang="ts">
  import { Plus, SendHorizontal, Smile, Square } from "@lucide/svelte";
  import { tick } from "svelte";
  import type { ChannelMemberSummary } from "$lib/tauri-client";
  import { colorFor, initials, type AgentAvatarColors } from "./chat-ui";
  import {
    markerFor,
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

  type Props = {
    activeChannelName: string;
    activeMembers: ChannelMemberSummary[];
    agentAvatarColors?: AgentAvatarColors;
    isDirectMessage: boolean;
    directMessageAgentUserId: string | null;
    canDispatch: boolean;
    codexAvailable: boolean;
    isStoppingAgents: boolean;
    onSend: (text: string, addressedAgentUserIds: string[]) => Promise<boolean>;
    onStopAgents: () => Promise<boolean>;
  };

  let {
    activeChannelName,
    activeMembers,
    agentAvatarColors = {},
    isDirectMessage,
    directMessageAgentUserId,
    canDispatch,
    codexAvailable,
    isStoppingAgents,
    onSend,
    onStopAgents
  }: Props = $props();

  // Draft and keyboard-navigation state belong here because they are purely
  // local UI concerns. The route receives only a submitted, resolved request.
  let draft = $state("");
  let editorText = $state("");
  let draftCursor = $state(0);
  let draftSelectionEnd = $state(0);
  let selectionRevision = $state(0);
  let mentionSelectionIndex = $state(0);
  let composerEditor = $state<HTMLDivElement | undefined>(undefined);
  let showEmojiPicker = $state(false);
  let showFormattingToolbar = $state(true);

  const quickEmojis = ["🙂", "👍", "🎯", "💡", "✅", "👀"];
  // Only an explicit suggestion selection creates an address. The visible
  // draft remains plain text, so it must never be used to infer an agent ID.
  let resolvedAddresses = $state<ResolvedAddress[]>([]);

  let canSend = $derived(canDispatch && (!isDirectMessage || Boolean(directMessageAgentUserId)));
  let activeMention = $derived(isDirectMessage ? null : findMentionTrigger(editorText, draftCursor, resolvedAddresses));
  let mentionSuggestions = $derived(
    activeMention
      ? activeMembers
        .filter((member) => displayNameForMention(member).length > 0
          && member.agent_user.display_name.toLocaleLowerCase().includes(activeMention.query.toLocaleLowerCase()))
        .slice(0, 6)
      : []
  );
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

  function sortAddresses(addresses: ResolvedAddress[]): ResolvedAddress[] {
    return [...addresses].sort((left, right) => left.start - right.start || left.end - right.end);
  }

  function adjustedAddressesForText(nextText: string): ResolvedAddress[] {
    // Transform known address ranges through one text edit. Any edit that
    // touches a selected token invalidates it instead of guessing an ID from
    // the resulting display-name text.
    let sharedPrefixLength = 0;
    while (
      sharedPrefixLength < editorText.length
      && sharedPrefixLength < nextText.length
      && editorText[sharedPrefixLength] === nextText[sharedPrefixLength]
    ) {
      sharedPrefixLength += 1;
    }

    let previousSuffixStart = editorText.length;
    let nextSuffixStart = nextText.length;
    while (
      previousSuffixStart > sharedPrefixLength
      && nextSuffixStart > sharedPrefixLength
      && editorText[previousSuffixStart - 1] === nextText[nextSuffixStart - 1]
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

  function addressedAgentUserIdsForMessage(): string[] {
    // Preserve selected-address order and omit duplicates. Manually typed
    // lookalikes remain text-only, including ambiguous display names.
    return [...new Set(sortAddresses(resolvedAddresses).map(({ agentUserId }) => agentUserId))];
  }

  function updateEditorSelection() {
    const selection = document.getSelection();
    if (!composerEditor || !selection?.rangeCount || !composerEditor.contains(selection.anchorNode)) return;

    const range = selection.getRangeAt(0);
    const { start, end } = editorOffsetsForRange(range);
    draftCursor = start;
    draftSelectionEnd = end;
    mentionSelectionIndex = 0;
    selectionRevision += 1;
  }

  function editorOffsetsForRange(range: Range): { start: number; end: number } {
    if (!composerEditor) return { start: 0, end: 0 };
    const startRange = document.createRange();
    startRange.selectNodeContents(composerEditor);
    startRange.setEnd(range.startContainer, range.startOffset);
    const endRange = document.createRange();
    endRange.selectNodeContents(composerEditor);
    endRange.setEnd(range.endContainer, range.endOffset);
    return {
      start: editorTextForNode(startRange.cloneContents()).length,
      end: editorTextForNode(endRange.cloneContents()).length
    };
  }

  function editorTextForNode(node: Node): string {
    if (node.nodeType === Node.TEXT_NODE) return (node.textContent ?? "").replaceAll("\u200B", "");
    if (node.nodeType !== Node.ELEMENT_NODE && node.nodeType !== Node.DOCUMENT_FRAGMENT_NODE) return "";
    if (node.nodeType === Node.ELEMENT_NODE && (node as Element).tagName === "BR") return "\n";

    let text = "";
    for (const child of node.childNodes) {
      const childText = editorTextForNode(child);
      const isBlock = child.nodeType === Node.ELEMENT_NODE
        && /^(DIV|P|LI)$/.test((child as Element).tagName);
      if (isBlock && text && !text.endsWith("\n")) text += "\n";
      text += childText;
    }
    return text;
  }

  function serializedEditorNode(node: Node): string {
    if (node.nodeType === Node.TEXT_NODE) return (node.textContent ?? "").replaceAll("\u200B", "");
    if (node.nodeType !== Node.ELEMENT_NODE && node.nodeType !== Node.DOCUMENT_FRAGMENT_NODE) return "";
    if (node.nodeType === Node.ELEMENT_NODE && (node as Element).tagName === "BR") return "\n";

    let text = "";
    for (const child of node.childNodes) {
      const childText = serializedEditorNode(child);
      const isBlock = child.nodeType === Node.ELEMENT_NODE
        && /^(DIV|P|LI)$/.test((child as Element).tagName);
      if (isBlock && text && !text.endsWith("\n")) text += "\n";
      text += childText;
    }

    if (node.nodeType !== Node.ELEMENT_NODE) return text;
    const tagName = (node as Element).tagName;
    const format = tagName === "B" || tagName === "STRONG"
      ? "bold"
      : tagName === "I" || tagName === "EM"
        ? "italic"
        : tagName === "U"
          ? "underline"
          : tagName === "S" || tagName === "STRIKE" || tagName === "DEL"
            ? "strikethrough"
            : null;
    return format ? `${markerFor(format)}${text}${markerFor(format)}` : text;
  }

  function pointForTextOffset(offset: number): { node: Node; offset: number } {
    if (!composerEditor) throw new Error("The message editor is not mounted.");
    const walker = document.createTreeWalker(composerEditor, NodeFilter.SHOW_TEXT);
    let remaining = offset;
    let current = walker.nextNode();
    while (current) {
      const rawText = current.textContent ?? "";
      const text = rawText.replaceAll("\u200B", "");
      if (remaining <= text.length) {
        let visibleOffset = 0;
        for (let index = 0; index < rawText.length; index += 1) {
          if (visibleOffset === remaining) return { node: current, offset: index };
          if (rawText[index] !== "\u200B") visibleOffset += 1;
        }
        return { node: current, offset: rawText.length };
      }
      remaining -= text.length;
      current = walker.nextNode();
    }
    return { node: composerEditor, offset: composerEditor.childNodes.length };
  }

  function setEditorSelection(selectionStart: number, selectionEnd = selectionStart) {
    if (!composerEditor) return;
    const range = document.createRange();
    const start = pointForTextOffset(selectionStart);
    const end = pointForTextOffset(selectionEnd);
    range.setStart(start.node, start.offset);
    range.setEnd(end.node, end.offset);
    const selection = document.getSelection();
    selection?.removeAllRanges();
    selection?.addRange(range);
  }

  async function restoreEditorSelection(selectionStart: number, selectionEnd = selectionStart) {
    draftCursor = selectionStart;
    draftSelectionEnd = selectionEnd;
    await tick();
    composerEditor?.focus();
    setEditorSelection(selectionStart, selectionEnd);
  }

  function selectedEditorRange(): Range | null {
    const selection = document.getSelection();
    if (!composerEditor || !selection?.rangeCount || !composerEditor.contains(selection.anchorNode)) return null;
    return selection.getRangeAt(0);
  }

  function replaceEditorRange(start: number, end: number, node: Node): void {
    if (!composerEditor) return;
    const range = document.createRange();
    const rangeStart = pointForTextOffset(start);
    const rangeEnd = pointForTextOffset(end);
    range.setStart(rangeStart.node, rangeStart.offset);
    range.setEnd(rangeEnd.node, rangeEnd.offset);
    range.deleteContents();
    range.insertNode(node);
  }

  function syncEditorState() {
    if (!composerEditor) return;
    const nextText = editorTextForNode(composerEditor);
    resolvedAddresses = adjustedAddressesForText(nextText);
    editorText = nextText;
    draft = serializedEditorNode(composerEditor);
    clearInvalidMentionTokens();
    updateEditorSelection();
  }

  function clearInvalidMentionTokens() {
    if (!composerEditor) return;
    for (const token of composerEditor.querySelectorAll<HTMLElement>("[data-agent-user-id]")) {
      const range = document.createRange();
      range.selectNodeContents(composerEditor);
      range.setEndBefore(token);
      const start = editorTextForNode(range.cloneContents()).length;
      const end = start + editorTextForNode(token).length;
      const isResolved = resolvedAddresses.some((address) => address.agentUserId === token.dataset.agentUserId
        && address.start === start && address.end === end);
      if (!isResolved) {
        token.classList.remove("mention-token");
        delete token.dataset.agentUserId;
      }
    }
  }

  async function insertDraftText(text: string) {
    if (!canSend) return;

    const selectionStart = draftCursor;
    const selectionEnd = draftSelectionEnd;
    const nextCursor = selectionStart + text.length;
    const nextText = `${editorText.slice(0, selectionStart)}${text}${editorText.slice(selectionEnd)}`;
    replaceEditorRange(selectionStart, selectionEnd, document.createTextNode(text));
    resolvedAddresses = adjustedAddressesForText(nextText);
    editorText = nextText;
    draft = composerEditor ? serializedEditorNode(composerEditor) : text;
    mentionSelectionIndex = 0;

    // Keep toolbar actions in the editor so a mention or emoji flows naturally
    // into the surrounding draft instead of stealing the user's typing focus.
    await restoreEditorSelection(nextCursor);
  }

  async function applyTextFormat(format: TextFormat) {
    if (!canSend) return;

    const range = selectedEditorRange();
    if (!range) return;
    const { start, end } = editorOffsetsForRange(range);
    if (start !== end) {
      // Formatting a resolved address removes its dispatch authority. Its text
      // remains visible, but the user must explicitly select it again.
      resolvedAddresses = resolvedAddresses.filter((address) => address.end <= start || address.start >= end);
    }
    const command = format === "bold"
      ? "bold"
      : format === "italic"
        ? "italic"
        : format === "underline"
          ? "underline"
          : "strikeThrough";
    const appliedNatively = typeof document.execCommand === "function"
      && document.execCommand(command, false);

    if (!appliedNatively) {
      const element = document.createElement(format === "bold" ? "strong" : format === "italic" ? "em" : format === "underline" ? "u" : "s");
      if (range.collapsed) {
        // A zero-width placeholder retains the active style until the next
        // keystroke without becoming part of the serialized message.
        const placeholder = document.createTextNode("\u200B");
        element.append(placeholder);
        range.insertNode(element);
        const selection = document.getSelection();
        const caret = document.createRange();
        caret.setStart(placeholder, 1);
        caret.collapse(true);
        selection?.removeAllRanges();
        selection?.addRange(caret);
      } else {
        element.append(range.extractContents());
        range.insertNode(element);
        const selection = document.getSelection();
        const selected = document.createRange();
        selected.selectNodeContents(element);
        selection?.removeAllRanges();
        selection?.addRange(selected);
      }
    }

    syncEditorState();
    mentionSelectionIndex = 0;
  }

  function isFormatActive(format: TextFormat): boolean {
    // Browser selection is not reactive by itself; this revision changes on
    // keyboard and pointer selection updates so toolbar state follows it.
    selectionRevision;
    const range = selectedEditorRange();
    if (!range) return false;
    const tagNames = format === "bold"
      ? ["B", "STRONG"]
      : format === "italic"
        ? ["I", "EM"]
        : format === "underline"
          ? ["U"]
          : ["S", "STRIKE", "DEL"];
    let node: Node | null = range.startContainer;
    while (node && node !== composerEditor) {
      if (node.nodeType === Node.ELEMENT_NODE && tagNames.includes((node as Element).tagName)) return true;
      node = node.parentNode;
    }
    return false;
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
    const suffix = editorText.slice(mention.end);
    const separator = suffix.startsWith(" ") || suffix.startsWith("\n") ? "" : " ";
    const nextCursor = mention.start + mentionText.length + separator.length;
    const nextText = `${editorText.slice(0, mention.start)}${mentionText}${separator}${suffix}`;
    const mentionNode = document.createElement("span");
    mentionNode.className = "mention-token";
    mentionNode.dataset.agentUserId = member.agent_user.id;
    mentionNode.textContent = mentionText;
    const replacement = document.createDocumentFragment();
    replacement.append(mentionNode, document.createTextNode(separator));
    replaceEditorRange(mention.start, mention.end, replacement);
    resolvedAddresses = sortAddresses([
      ...adjustedAddressesForText(nextText),
      { start: mention.start, end: mention.start + mentionText.length, agentUserId: member.agent_user.id }
    ]);
    editorText = nextText;
    draft = composerEditor ? serializedEditorNode(composerEditor) : nextText;
    mentionSelectionIndex = 0;

    await restoreEditorSelection(nextCursor);
  }

  function handleEditorInput() {
    syncEditorState();
  }

  async function sendMessage() {
    // Keep the original draft so a late response cannot erase text entered after
    // submission (or a draft that now belongs to a different selected channel).
    const submittedDraft = draft;
    const text = submittedDraft.trim();
    if (!editorText.trim() || !text || !canSend) return;

    const addressedAgentUserIds = isDirectMessage && directMessageAgentUserId
      ? [directMessageAgentUserId]
      : addressedAgentUserIdsForMessage();
    const shouldClearDraft = await onSend(text, addressedAgentUserIds);
    if (shouldClearDraft && draft === submittedDraft) {
      draft = "";
      editorText = "";
      draftCursor = 0;
      draftSelectionEnd = 0;
      resolvedAddresses = [];
      await tick();
      if (composerEditor) {
        composerEditor.replaceChildren();
        composerEditor.scrollTo({ top: 0 });
      }
    }
  }

  async function stopAgents() {
    if (isStoppingAgents) return;
    showEmojiPicker = false;
    await onStopAgents();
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
          <span class="composer-format-spacer"></span>
          <button
            type="button"
            class="stop-agents-button"
            onclick={() => void stopAgents()}
            disabled={isStoppingAgents}
            aria-label="Stop agents"
            title="Stop agents that are responding in this conversation"
          >
            <Square aria-hidden="true" />
            <span>{isStoppingAgents ? "Stopping agents…" : "Stop agents"}</span>
          </button>
        </div>
      {/if}
      <div class="composer-input-layer">
        <!-- A native contenteditable surface gives the draft real semantic text
          styles while serialization keeps the persisted message text-only. -->
        <div
          bind:this={composerEditor}
          class="composer-input"
          contenteditable={canSend}
          role="textbox"
          aria-multiline="true"
          aria-disabled={!canSend}
          tabindex={canSend ? 0 : -1}
          onkeydown={handleKeydown}
          oninput={handleEditorInput}
          onkeyup={updateEditorSelection}
          onmouseup={updateEditorSelection}
          onfocus={() => showEmojiPicker = false}
          data-placeholder={codexAvailable
            ? isDirectMessage
              ? `Message ${activeChannelName}`
              : `Message #${activeChannelName} · use @ to mention an agent`
            : "Codex is unavailable — history remains readable"}
          aria-label={`Message ${isDirectMessage ? "directly to " : ""}${activeChannelName}`}
        ></div>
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
          <button class="send-button" class:ready={editorText.trim().length > 0 && canSend} onclick={() => void sendMessage()} disabled={!canSend || editorText.trim().length === 0} aria-label="Send message" title="Send message">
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
            <span class="avatar mention-avatar" style={`--avatar: ${colorFor(member.agent_user.id, agentAvatarColors)}`}>{initials(member.agent_user.display_name)}</span>
            <span><strong>{member.agent_user.display_name}</strong><small>Invited agent</small></span>
          </button>
        {:else}
          <p class="mention-empty">No invited agent matches @{activeMention.query}.</p>
        {/each}
      </div>
    {/if}
  </div>
</div>
