<script lang="ts">
  import type { ChannelMemberSummary, ChannelSummary, CodexAvailability } from "$lib/tauri-client";
  import { colorFor, initials } from "./chat-ui";

  type Props = {
    selectedChannel: ChannelSummary | null;
    activeChannelName: string;
    isDirectMessage: boolean;
    activeMembers: ChannelMemberSummary[];
    availability: CodexAvailability | null;
    isRechecking: boolean;
    onOpenInvite: () => void;
    onOpenDelete: () => void;
    onRecheckAvailability: () => void;
    onToggleMembers: () => void;
  };

  let {
    selectedChannel,
    activeChannelName,
    isDirectMessage,
    activeMembers,
    availability,
    isRechecking,
    onOpenInvite,
    onOpenDelete,
    onRecheckAvailability,
    onToggleMembers
  }: Props = $props();

  // Header controls emit intent through callbacks; this component has no
  // channel, availability, or panel state of its own.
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
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="8" cy="7" r="4"/>
          <path d="M2 21v-2a4 4 0 0 1 4-4h4a4 4 0 0 1 4 4v2"/>
          <path d="M19 8v6"/>
          <path d="M16 11h6"/>
        </svg>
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
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M4 7h16"/>
          <path d="M9 7V4h6v3"/>
          <path d="M7 7l1 13h8l1-13"/>
          <path d="M10 11v5M14 11v5"/>
        </svg>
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
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="12" cy="12" r="8.5"/>
          <path d="m8.25 12.25 2.35 2.35 5.25-5.9"/>
        </svg>
      </span>
    {/if}
    <button type="button" class="member-stack" onclick={onToggleMembers} aria-label="Toggle member list">
      {#each activeMembers.slice(0, 3) as member, index (member.agent_user.id)}
        <span class={`mini-avatar a${index + 1}`} style={`background: ${colorFor(member.agent_user.id)}`}>{initials(member.agent_user.display_name)}</span>
      {/each}
      <span>{activeMembers.length}</span>
    </button>
    <div class="header-rule"></div>
    <button type="button" class="icon-button" aria-label="Channel details" title="Channel details" disabled>
      <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 10v6"/><path d="M12 7h.01"/></svg>
    </button>
    <button type="button" class="icon-button" aria-label="More options" title="More options" disabled>
      <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="5" cy="12" r="1" fill="currentColor"/><circle cx="12" cy="12" r="1" fill="currentColor"/><circle cx="19" cy="12" r="1" fill="currentColor"/></svg>
    </button>
  </div>
</header>
