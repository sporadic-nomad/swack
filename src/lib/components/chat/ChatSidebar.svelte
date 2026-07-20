<script lang="ts">
  import type { AgentUser, ChannelSummary, DirectMessageSummary } from "$lib/tauri-client";
  import { colorFor, initials } from "./chat-ui";

  type Props = {
    channels: ChannelSummary[];
    directMessages: DirectMessageSummary[];
    agentUsers: AgentUser[];
    selectedChannelId: string | null;
    isLoadingWorkspace: boolean;
    codexAvailable: boolean;
    sidebarWidth: number;
    sidebarMinWidth: number;
    sidebarMaxWidth: number;
    onSelectChannel: (channelId: string) => void;
    onResizeSidebar: (width: number) => void;
    onReloadWorkspace: () => void;
    onOpenCreateChannel: () => void;
    onOpenCreateAgent: () => void;
    onOpenDirectMessage: (agentUserId: string) => void;
    onOpenDeleteAgent: (agentUserId: string) => void;
  };

  let {
    channels,
    directMessages,
    agentUsers,
    selectedChannelId,
    isLoadingWorkspace,
    codexAvailable,
    sidebarWidth,
    sidebarMinWidth,
    sidebarMaxWidth,
    onSelectChannel,
    onResizeSidebar,
    onReloadWorkspace,
    onOpenCreateChannel,
    onOpenCreateAgent,
    onOpenDirectMessage,
    onOpenDeleteAgent
  }: Props = $props();

  // Navigation only: durable selection and reload behavior stay in the route.
  let sidebarElement = $state<HTMLElement | undefined>(undefined);
  let isResizing = $state(false);
  let agentContextMenu = $state<{ agentUserId: string; x: number; y: number } | null>(null);
  let agentContextMenuElement = $state<HTMLElement | undefined>(undefined);
  let agentContextMenuItem = $state<HTMLButtonElement | undefined>(undefined);
  let agentContextMenuTrigger = $state<HTMLButtonElement | undefined>(undefined);

  $effect(() => {
    if (agentContextMenu) agentContextMenuItem?.focus();
  });

  function openAgentContextMenu(event: MouseEvent, agentUserId: string) {
    event.preventDefault();
    agentContextMenuTrigger = event.currentTarget as HTMLButtonElement;
    agentContextMenu = { agentUserId, x: event.clientX, y: event.clientY };
  }

  function openAgentContextMenuFromKeyboard(event: KeyboardEvent, agentUserId: string) {
    if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
    event.preventDefault();
    const target = event.currentTarget as HTMLElement;
    const bounds = target.getBoundingClientRect();
    agentContextMenuTrigger = target as HTMLButtonElement;
    agentContextMenu = { agentUserId, x: bounds.right, y: bounds.bottom };
  }

  function closeAgentContextMenu(returnFocus = false) {
    agentContextMenu = null;
    if (returnFocus) agentContextMenuTrigger?.focus();
  }

  function dismissAgentContextMenuFromPointer(event: PointerEvent) {
    if (!agentContextMenu || agentContextMenuElement?.contains(event.target as Node)) return;
    closeAgentContextMenu();
  }

  function dismissAgentContextMenuFromFocus(event: FocusEvent) {
    if (!agentContextMenu || agentContextMenuElement?.contains(event.relatedTarget as Node | null)) return;
    closeAgentContextMenu();
  }

  function dismissAgentContextMenuFromKeyboard(event: KeyboardEvent) {
    if (event.key !== "Escape" || !agentContextMenu) return;
    event.preventDefault();
    closeAgentContextMenu(true);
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
</script>

<svelte:window
  onpointerdown={dismissAgentContextMenuFromPointer}
  onkeydown={dismissAgentContextMenuFromKeyboard}
/>

<aside class="sidebar" aria-label="Workspace navigation" bind:this={sidebarElement}>
  <!-- Workspace identity and durable workspace reload control. -->
  <div class="workspace-heading">
    <button class="workspace-button" aria-label="Open workspace menu">
      <span class="workspace-mark">S</span>
      <span>Swack</span>
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
    </button>
    <button class="new-message" aria-label="Reload durable channel data" onclick={onReloadWorkspace}>
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 20h9" /><path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L8 18l-4 1 1-4Z" /></svg>
    </button>
  </div>

  <!-- V1 navigation placeholders remain disabled until their workflows exist. -->
  <nav class="primary-nav" aria-label="Primary navigation">
    <button class="nav-item active"><span class="nav-icon">⌂</span>Home</button>
    <button class="nav-item" disabled><span class="nav-icon mention">@</span>Mentions</button>
    <button class="nav-item" disabled><span class="nav-icon">☷</span>Threads</button>
  </nav>

  <div class="sidebar-divider"></div>

  <!-- Scrollable channel and agent-user navigation. -->
  <div class="sidebar-content">
    <!-- Durable channels; selecting one asks the route to load its snapshot. -->
    <section class="channels-section">
      <div class="section-heading">
        <button class="section-title" aria-expanded="true">
          <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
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
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14" /><path d="M5 12h14" /></svg>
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
              onclick={() => onSelectChannel(channel.channel.id)}
            >
              <span class="hash">#</span>{channel.channel.name}
              {#if channel.members.length > 0}<span class="unread">{channel.members.length}</span>{/if}
            </button>
          {/each}
        {/if}
      </div>
    </section>

    <!-- Every agent has at most one durable direct message; selecting an agent
      reopens it or offers an optional initial Codex project context. -->
    <section class="direct-section">
      <div class="section-heading">
        <button class="section-title" aria-expanded="true">
          <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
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
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14" /><path d="M5 12h14" /></svg>
        </button>
      </div>
      <div class="dm current">
        <span class="avatar tiny" style="--avatar: #3d76ef">YO</span>You <span class="presence online"></span>
      </div>
      {#each agentUsers as agentUser (agentUser.id)}
        {@const directMessage = directMessages.find(({ agent_user }) => agent_user.id === agentUser.id)}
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
          <span class="avatar tiny" style={`--avatar: ${colorFor(agentUser.id)}`}>{initials(agentUser.display_name)}</span>{agentUser.display_name}
          <span class:online={Boolean(directMessage)} class="presence"></span>
        </button>
      {:else}
        <p class="sidebar-empty">Create an agent to start a direct message.</p>
      {/each}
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
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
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
