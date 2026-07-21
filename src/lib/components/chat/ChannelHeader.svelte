<script lang="ts">
  import { open as openNativeDialog } from "@tauri-apps/plugin-dialog";
  import { CircleCheckBig, Ellipsis, FolderOpen, Info, Trash2, UserPlus } from "@lucide/svelte";
  import type { ChannelMemberSummary, ChannelSummary, CodexAvailability } from "$lib/tauri-client";
  import { colorFor, initials, type AgentAvatarColors } from "./chat-ui";

  type Props = {
    selectedChannel: ChannelSummary | null;
    activeChannelName: string;
    isDirectMessage: boolean;
    activeMembers: ChannelMemberSummary[];
    agentAvatarColors?: AgentAvatarColors;
    availability: CodexAvailability | null;
    isRechecking: boolean;
    onOpenInvite: () => void;
    onOpenDelete: () => void;
    onSetDirectMessageWorkingDirectory: (channelId: string, workingDirectory: string) => Promise<boolean>;
    onRecheckAvailability: () => void;
    onToggleMembers: () => void;
  };

  let {
    selectedChannel,
    activeChannelName,
    isDirectMessage,
    activeMembers,
    agentAvatarColors = {},
    availability,
    isRechecking,
    onOpenInvite,
    onOpenDelete,
    onSetDirectMessageWorkingDirectory,
    onRecheckAvailability,
    onToggleMembers
  }: Props = $props();

  // Header controls emit intent through callbacks; only the native picker
  // lifecycle is local so a repeated click cannot open concurrent pickers.
  let isPickingWorkingDirectory = $state(false);

  async function chooseDirectMessageWorkingDirectory() {
    if (!selectedChannel || !isDirectMessage || isPickingWorkingDirectory) return;

    const channelId = selectedChannel.channel.id;
    const hasWorkingDirectory = Boolean(selectedChannel.channel.working_directory);
    isPickingWorkingDirectory = true;
    try {
      const selectedDirectory = await openNativeDialog({
        directory: true,
        multiple: false,
        title: hasWorkingDirectory
          ? "Change direct message working directory"
          : "Choose direct message working directory"
      });
      if (typeof selectedDirectory === "string") {
        await onSetDirectMessageWorkingDirectory(channelId, selectedDirectory);
      }
    } finally {
      isPickingWorkingDirectory = false;
    }
  }
</script>

<header class="channel-header">
  <!-- Selected durable conversation identity and working-context hint. -->
  <div class="channel-title">
    <div>
      <h1>{#if selectedChannel}<span>{isDirectMessage ? "@" : "#"}</span>{/if}{activeChannelName}</h1>
      <p>{selectedChannel
        ? selectedChannel.channel.working_directory
          ? `Codex working context: ${selectedChannel.channel.working_directory}`
          : "No project context selected. Codex uses Swack's neutral general-chat directory."
        : "Choose a channel or direct message to read its history."}</p>
    </div>
  </div>
  <!-- Route-backed invitation, availability, and member-panel controls. -->
  <div class="header-actions">
    {#if selectedChannel && !isDirectMessage}
      <button
        type="button"
        class="invite-control"
        onclick={onOpenInvite}
        aria-label="Invite agent"
        aria-haspopup="dialog"
        aria-controls="channel-invite"
        title="Invite agent"
      >
        <UserPlus aria-hidden="true" />
      </button>
      <button
        type="button"
        class="delete-channel-control"
        onclick={onOpenDelete}
        aria-label="Delete channel"
        aria-haspopup="dialog"
        aria-controls="delete-channel"
        title="Delete channel"
      >
        <Trash2 aria-hidden="true" />
      </button>
    {/if}
    {#if selectedChannel && isDirectMessage}
      <button
        type="button"
        class="direct-message-working-directory-control"
        onclick={() => void chooseDirectMessageWorkingDirectory()}
        disabled={isPickingWorkingDirectory}
        aria-label={selectedChannel.channel.working_directory
          ? "Change direct message working directory"
          : "Choose direct message working directory"}
        title={selectedChannel.channel.working_directory
          ? "Change Codex working directory"
          : "Choose Codex working directory"}
      >
        <FolderOpen aria-hidden="true" />
      </button>
    {/if}
    {#if availability?.state === "unavailable"}
      <button class="availability-control" onclick={onRecheckAvailability} disabled={isRechecking}>
        {isRechecking ? "Checking…" : "Codex unavailable · Recheck"}
      </button>
    {:else if availability?.state === "available"}
      <span
        class="availability-ready"
        role="status"
        aria-label={`Codex ready, version ${availability.version}`}
        title={`Codex ${availability.version} ready`}
      >
        <CircleCheckBig aria-hidden="true" />
      </span>
    {/if}
    <button type="button" class="member-stack" onclick={onToggleMembers} aria-label="Toggle member list">
      {#each activeMembers.slice(0, 3) as member, index (member.agent_user.id)}
        <span class={`mini-avatar a${index + 1}`} style={`background: ${colorFor(member.agent_user.id, agentAvatarColors)}`}>{initials(member.agent_user.display_name)}</span>
      {/each}
      <span>{activeMembers.length}</span>
    </button>
    <div class="header-rule"></div>
    <button type="button" class="icon-button" aria-label="Channel details" title="Channel details" disabled>
      <Info aria-hidden="true" />
    </button>
    <button type="button" class="icon-button" aria-label="More options" title="More options" disabled>
      <Ellipsis aria-hidden="true" />
    </button>
  </div>
</header>
