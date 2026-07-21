<script lang="ts">
  import { ChevronDown, House, Pencil, Plus } from "@lucide/svelte";
  import type {
    AgentUserSummary,
    ChannelSummary,
    DeleteConfirmationDiagnosticStage,
    DirectMessageSummary
  } from "$lib/tauri-client";
  import { colorFor, initials, type AgentAvatarColors } from "./chat-ui";

  type Props = {
    channels: ChannelSummary[];
    unreadMessageCounts: Record<string, number>;
    directMessages: DirectMessageSummary[];
    agentUsers: AgentUserSummary[];
    agentAvatarColors?: AgentAvatarColors;
    selectedChannelId: string | null;
    isLoadingWorkspace: boolean;
    codexAvailable: boolean;
    sidebarWidth: number;
    sidebarMinWidth: number;
    sidebarMaxWidth: number;
    onShowWelcome: () => void;
    onSelectChannel: (channelId: string) => void;
    onResizeSidebar: (width: number) => void;
    onOpenCreateChannel: () => void;
    onOpenCreateAgent: () => void;
    onOpenDirectMessage: (agentUserId: string) => void;
    onOpenEditAgent: (agentUserId: string) => void;
    onDeleteContextMenuDiagnostic: (
      target: "agent" | "channel",
      targetId: string,
      stage: DeleteConfirmationDiagnosticStage
    ) => void;
    onOpenDeleteAgent: (agentUserId: string) => void;
    onOpenDeleteChannel: (channelId: string) => void;
  };

  let {
    channels,
    unreadMessageCounts,
    directMessages,
    agentUsers,
    agentAvatarColors = {},
    selectedChannelId,
    isLoadingWorkspace,
    codexAvailable,
    sidebarWidth,
    sidebarMinWidth,
    sidebarMaxWidth,
    onShowWelcome,
    onSelectChannel,
    onResizeSidebar,
    onOpenCreateChannel,
    onOpenCreateAgent,
    onOpenDirectMessage,
    onOpenEditAgent,
    onDeleteContextMenuDiagnostic,
    onOpenDeleteAgent,
    onOpenDeleteChannel
  }: Props = $props();

  // Navigation only: durable selection and reload behavior stay in the route.
  let sidebarElement = $state<HTMLElement | undefined>(undefined);
  let isResizing = $state(false);
  let agentContextMenu = $state<{ agentUserId: string; x: number; y: number } | null>(null);
  let agentContextMenuElement = $state<HTMLElement | undefined>(undefined);
  let agentContextMenuItem = $state<HTMLButtonElement | undefined>(undefined);
  let agentContextMenuTrigger = $state<HTMLButtonElement | undefined>(undefined);
  let channelContextMenu = $state<{ channelId: string; x: number; y: number } | null>(null);
  let channelContextMenuElement = $state<HTMLElement | undefined>(undefined);
  let channelContextMenuItem = $state<HTMLButtonElement | undefined>(undefined);
  let channelContextMenuTrigger = $state<HTMLButtonElement | undefined>(undefined);
  let channelsExpanded = $state(true);
  let directMessagesExpanded = $state(true);
  // WebKit can move focus away from a button during pointer-down. Keep the
  // menu mounted until that pointer activation can deliver its click event.
  let contextMenuItemPointerActivation: "agent" | "channel" | null = null;

  $effect(() => {
    if (agentContextMenu) agentContextMenuItem?.focus();
  });

  $effect(() => {
    if (channelContextMenu) channelContextMenuItem?.focus();
  });

  function clearTextSelection() {
    window.getSelection()?.removeAllRanges();
  }

  function openAgentContextMenu(event: MouseEvent, agentUserId: string) {
    event.preventDefault();
    clearTextSelection();
    closeChannelContextMenu();
    agentContextMenuTrigger = event.currentTarget as HTMLButtonElement;
    agentContextMenu = { agentUserId, x: event.clientX, y: event.clientY };
    onDeleteContextMenuDiagnostic("agent", agentUserId, "context_menu_opened");
  }

  function openChannelContextMenu(event: MouseEvent, channelId: string) {
    event.preventDefault();
    clearTextSelection();
    closeAgentContextMenu();
    channelContextMenuTrigger = event.currentTarget as HTMLButtonElement;
    channelContextMenu = { channelId, x: event.clientX, y: event.clientY };
    onDeleteContextMenuDiagnostic("channel", channelId, "context_menu_opened");
  }

  function preventSecondaryClickSelection(event: MouseEvent) {
    if (event.button === 2) event.preventDefault();
  }

  function openAgentContextMenuFromKeyboard(event: KeyboardEvent, agentUserId: string) {
    if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
    event.preventDefault();
    const target = event.currentTarget as HTMLElement;
    const bounds = target.getBoundingClientRect();
    agentContextMenuTrigger = target as HTMLButtonElement;
    agentContextMenu = { agentUserId, x: bounds.right, y: bounds.bottom };
    onDeleteContextMenuDiagnostic("agent", agentUserId, "context_menu_opened");
  }

  function openChannelContextMenuFromKeyboard(event: KeyboardEvent, channelId: string) {
    if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
    event.preventDefault();
    const target = event.currentTarget as HTMLElement;
    const bounds = target.getBoundingClientRect();
    closeAgentContextMenu();
    channelContextMenuTrigger = target as HTMLButtonElement;
    channelContextMenu = { channelId, x: bounds.right, y: bounds.bottom };
    onDeleteContextMenuDiagnostic("channel", channelId, "context_menu_opened");
  }

  function closeAgentContextMenu(returnFocus = false) {
    agentContextMenu = null;
    if (contextMenuItemPointerActivation === "agent") contextMenuItemPointerActivation = null;
    if (returnFocus) agentContextMenuTrigger?.focus();
  }

  function closeChannelContextMenu(returnFocus = false) {
    channelContextMenu = null;
    if (contextMenuItemPointerActivation === "channel") contextMenuItemPointerActivation = null;
    if (returnFocus) channelContextMenuTrigger?.focus();
  }

  function beginContextMenuItemPointerActivation(
    target: "agent" | "channel",
    targetId: string
  ) {
    contextMenuItemPointerActivation = target;
    onDeleteContextMenuDiagnostic(target, targetId, "context_menu_item_pointer_down");
  }

  function finishContextMenuItemPointerActivation() {
    contextMenuItemPointerActivation = null;
  }

  function dismissAgentContextMenuFromPointer(event: PointerEvent) {
    if (event.button === 2) event.preventDefault();
    if (!agentContextMenu || agentContextMenuElement?.contains(event.target as Node)) return;
    onDeleteContextMenuDiagnostic(
      "agent", agentContextMenu.agentUserId, "context_menu_dismissed_by_pointer"
    );
    closeAgentContextMenu();
  }

  function dismissChannelContextMenuFromPointer(event: PointerEvent) {
    if (!channelContextMenu || channelContextMenuElement?.contains(event.target as Node)) return;
    onDeleteContextMenuDiagnostic(
      "channel", channelContextMenu.channelId, "context_menu_dismissed_by_pointer"
    );
    closeChannelContextMenu();
  }

  function dismissAgentContextMenuFromFocus(event: FocusEvent) {
    if (!agentContextMenu || agentContextMenuElement?.contains(event.relatedTarget as Node | null)) return;
    if (contextMenuItemPointerActivation === "agent") return;
    onDeleteContextMenuDiagnostic(
      "agent", agentContextMenu.agentUserId, "context_menu_dismissed_by_focus"
    );
    closeAgentContextMenu();
  }

  function dismissChannelContextMenuFromFocus(event: FocusEvent) {
    if (!channelContextMenu || channelContextMenuElement?.contains(event.relatedTarget as Node | null)) return;
    if (contextMenuItemPointerActivation === "channel") return;
    onDeleteContextMenuDiagnostic(
      "channel", channelContextMenu.channelId, "context_menu_dismissed_by_focus"
    );
    closeChannelContextMenu();
  }

  function dismissAgentContextMenuFromKeyboard(event: KeyboardEvent) {
    if (event.key !== "Escape" || !agentContextMenu) return;
    event.preventDefault();
    closeAgentContextMenu(true);
  }

  function dismissChannelContextMenuFromKeyboard(event: KeyboardEvent) {
    if (event.key !== "Escape" || !channelContextMenu) return;
    event.preventDefault();
    closeChannelContextMenu(true);
  }

  function dismissContextMenusFromPointer(event: PointerEvent) {
    // Pointer events precede mouse events in the desktop webview. Cancel the
    // secondary press here so it cannot begin a text selection before its
    // context-menu event opens the relevant action menu.
    preventSecondaryClickSelection(event);
    dismissAgentContextMenuFromPointer(event);
    dismissChannelContextMenuFromPointer(event);
  }

  function dismissContextMenusFromKeyboard(event: KeyboardEvent) {
    dismissAgentContextMenuFromKeyboard(event);
    if (!event.defaultPrevented) dismissChannelContextMenuFromKeyboard(event);
  }

  function clampSidebarWidth(width: number): number {
    return Math.min(sidebarMaxWidth, Math.max(sidebarMinWidth, width));
  }

  function resizeFromPointer(event: PointerEvent) {
    if (!sidebarElement) return;
    const sidebarLeft = sidebarElement.getBoundingClientRect().left;
    onResizeSidebar(clampSidebarWidth(event.clientX - sidebarLeft));
  }

  function startResize(event: PointerEvent) {
    if (event.pointerType === "mouse" && event.button !== 0) return;
    const resizeHandle = event.currentTarget as HTMLElement | null;
    if (!resizeHandle) return;
    isResizing = true;
    resizeHandle.setPointerCapture(event.pointerId);
    resizeFromPointer(event);
    event.preventDefault();
  }

  function moveResize(event: PointerEvent) {
    if (isResizing) resizeFromPointer(event);
  }

  function finishResize(event: PointerEvent) {
    const resizeHandle = event.currentTarget as HTMLElement | null;
    isResizing = false;
    if (resizeHandle?.hasPointerCapture(event.pointerId)) {
      resizeHandle.releasePointerCapture(event.pointerId);
    }
  }

  function resizeFromKeyboard(event: KeyboardEvent) {
    const step = 20;
    let nextWidth: number | null = null;

    if (event.key === "ArrowLeft") nextWidth = sidebarWidth - step;
    else if (event.key === "ArrowRight") nextWidth = sidebarWidth + step;
    else if (event.key === "Home") nextWidth = sidebarMinWidth;
    else if (event.key === "End") nextWidth = sidebarMaxWidth;
    else return;

    event.preventDefault();
    onResizeSidebar(clampSidebarWidth(nextWidth));
  }

  function resizeFromRange(event: Event) {
    const resizeHandle = event.currentTarget as HTMLInputElement | null;
    if (resizeHandle) onResizeSidebar(clampSidebarWidth(Number(resizeHandle.value)));
  }

  function toggleChannels() {
    channelsExpanded = !channelsExpanded;
    if (!channelsExpanded) closeChannelContextMenu();
  }

  function toggleDirectMessages() {
    directMessagesExpanded = !directMessagesExpanded;
    if (!directMessagesExpanded) closeAgentContextMenu();
  }
</script>

<svelte:window
  onmousedown={preventSecondaryClickSelection}
  onpointerdown={dismissContextMenusFromPointer}
  onpointerup={finishContextMenuItemPointerActivation}
  onpointercancel={finishContextMenuItemPointerActivation}
  onkeydown={dismissContextMenusFromKeyboard}
/>

<aside class="sidebar" aria-label="Workspace navigation" bind:this={sidebarElement}>
  <!-- Workspace identity. -->
  <div class="workspace-heading">
    <div class="workspace-identity">
      <span class="workspace-mark">S</span>
      <span>Swack</span>
    </div>
  </div>

  <nav class="primary-nav" aria-label="Primary navigation">
    <button class="nav-item active" type="button" onclick={onShowWelcome} aria-label="Show welcome screen">
      <House class="nav-icon" aria-hidden="true" />Home
    </button>
  </nav>

  <div class="sidebar-divider"></div>

  <!-- Scrollable channel and agent-user navigation. -->
  <div class="sidebar-content">
    <!-- Durable channels; selecting one asks the route to load its snapshot. -->
    <section class="channels-section">
      <div class="section-heading">
        <button
          class:collapsed={!channelsExpanded}
          class="section-title"
          type="button"
          aria-expanded={channelsExpanded}
          aria-controls="channel-list"
          onclick={toggleChannels}
        >
          <ChevronDown aria-hidden="true" />
          Channels
        </button>
        <button
          class="add-channel-control"
          type="button"
          aria-label="Create channel"
          aria-haspopup="dialog"
          aria-controls="create-channel"
          onclick={onOpenCreateChannel}
        >
          <Plus aria-hidden="true" />
        </button>
      </div>
      {#if channelsExpanded}
        <div class="channel-list" id="channel-list">
          {#if isLoadingWorkspace}
            <p class="sidebar-empty">Loading channels…</p>
          {:else if channels.length === 0}
            <p class="sidebar-empty">No durable channels yet.</p>
          {:else}
            {#each channels as channel (channel.channel.id)}
              {@const unreadMessageCount = unreadMessageCounts[channel.channel.id] ?? 0}
              <button
                class:active={selectedChannelId === channel.channel.id}
                class="channel"
                type="button"
                onclick={() => {
                  closeChannelContextMenu();
                  onSelectChannel(channel.channel.id);
                }}
                oncontextmenu={(event) => openChannelContextMenu(event, channel.channel.id)}
                onkeydown={(event) => openChannelContextMenuFromKeyboard(event, channel.channel.id)}
                aria-label={`Open channel ${channel.channel.name}`}
                aria-haspopup="menu"
              >
                <span class="hash">#</span>{channel.channel.name}
                {#if unreadMessageCount > 0}<span class="unread">{unreadMessageCount}</span>{/if}
              </button>
            {/each}
          {/if}
        </div>
      {/if}
      {#if channelContextMenu}
        <div
          class="agent-context-menu"
          role="menu"
          aria-label="Channel actions"
          style={`left: ${channelContextMenu.x}px; top: ${channelContextMenu.y}px`}
          bind:this={channelContextMenuElement}
          onfocusout={dismissChannelContextMenuFromFocus}
        >
          <button
            type="button"
            role="menuitem"
            bind:this={channelContextMenuItem}
            onpointerdown={() => beginContextMenuItemPointerActivation(
              "channel", channelContextMenu!.channelId
            )}
            onclick={() => {
              onOpenDeleteChannel(channelContextMenu!.channelId);
              closeChannelContextMenu();
            }}
          >Delete channel</button>
        </div>
      {/if}
    </section>

    <!-- Every agent has at most one durable direct message; selecting an agent
      reopens it or, when Codex is ready, starts a general conversation immediately. -->
    <section class="direct-section">
      <div class="section-heading">
        <button
          class:collapsed={!directMessagesExpanded}
          class="section-title"
          type="button"
          aria-expanded={directMessagesExpanded}
          aria-controls="direct-message-list"
          onclick={toggleDirectMessages}
        >
          <ChevronDown aria-hidden="true" />
          Direct messages
        </button>
        <button
          class="add-agent-control"
          type="button"
          aria-label="Create agent"
          aria-haspopup="dialog"
          aria-controls="create-agent"
          onclick={onOpenCreateAgent}
        >
          <Plus aria-hidden="true" />
        </button>
      </div>
      {#if directMessagesExpanded}
        <div class="direct-message-list" id="direct-message-list">
          <div class="dm current">
            <span class="avatar tiny" style="--avatar: #3d76ef">YO</span>You <span class="presence online"></span>
          </div>
          {#each agentUsers as agentUser (agentUser.id)}
            {@const directMessage = directMessages.find(({ agent_user }) => agent_user.id === agentUser.id)}
            <div class="dm-agent-row">
              <button
                class:active={selectedChannelId === directMessage?.channel.channel.id}
                class="dm"
                type="button"
                onclick={() => {
                  closeAgentContextMenu();
                  onOpenDirectMessage(agentUser.id);
                }}
                oncontextmenu={(event) => openAgentContextMenu(event, agentUser.id)}
                onkeydown={(event) => openAgentContextMenuFromKeyboard(event, agentUser.id)}
                aria-label={`Message ${agentUser.display_name}`}
                aria-haspopup="menu"
              >
                <span class="avatar tiny" style={`--avatar: ${colorFor(agentUser.id, agentAvatarColors)}`}>{initials(agentUser.display_name)}</span>{agentUser.display_name}
                <span class:online={Boolean(directMessage)} class="presence"></span>
              </button>
              <button
                class="edit-agent-instructions-control"
                type="button"
                aria-label={`Edit ${agentUser.display_name} instructions`}
                aria-haspopup="dialog"
                onclick={() => {
                  closeAgentContextMenu();
                  onOpenEditAgent(agentUser.id);
                }}
              ><Pencil aria-hidden="true" /></button>
            </div>
          {:else}
            <p class="sidebar-empty">Create an agent to start a direct message.</p>
          {/each}
        </div>
      {/if}
      {#if agentContextMenu}
        <div
          class="agent-context-menu"
          role="menu"
          aria-label="Agent actions"
          style={`left: ${agentContextMenu.x}px; top: ${agentContextMenu.y}px`}
          bind:this={agentContextMenuElement}
          onfocusout={dismissAgentContextMenuFromFocus}
        >
          <button
            type="button"
            role="menuitem"
            bind:this={agentContextMenuItem}
            onpointerdown={() => beginContextMenuItemPointerActivation(
              "agent", agentContextMenu!.agentUserId
            )}
            onclick={() => {
              onOpenDeleteAgent(agentContextMenu!.agentUserId);
              closeAgentContextMenu();
            }}
          >Delete agent</button>
        </div>
      {/if}
    </section>
  </div>

  <!-- Local-user identity and current dispatch availability. -->
  <div class="profile-row">
    <button class="profile-button">
      <span class="avatar profile-avatar" style="--avatar: #3d76ef">YO</span>
      <span class="profile-copy"><strong>You</strong><small>{codexAvailable ? "Codex ready" : "Read-only"}</small></span>
      <ChevronDown aria-hidden="true" />
    </button>
  </div>

  <!-- Pointer and keyboard resize control for the desktop navigation column. -->
  <input
    class:resizing={isResizing}
    class="sidebar-resize-handle"
    type="range"
    aria-label="Resize sidebar"
    aria-valuetext={`${sidebarWidth} pixels`}
    min={sidebarMinWidth}
    max={sidebarMaxWidth}
    step="1"
    value={sidebarWidth}
    onpointerdown={startResize}
    onpointermove={moveResize}
    onpointerup={finishResize}
    onpointercancel={finishResize}
    onkeydown={resizeFromKeyboard}
    oninput={resizeFromRange}
  />
</aside>
