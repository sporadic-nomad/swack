<script lang="ts">
  import { Search, X } from "@lucide/svelte";
  import type { AgentSession, ChannelMemberSummary } from "$lib/tauri-client";
  import { colorFor, initials, type AgentAvatarColors } from "./chat-ui";

  type Props = {
    activeMembers: ChannelMemberSummary[];
    sessions: Record<string, AgentSession>;
    agentAvatarColors?: AgentAvatarColors;
    onClose: () => void;
  };

  let {
    activeMembers,
    sessions,
    agentAvatarColors = {},
    onClose
  }: Props = $props();

  function statusCopy(member: ChannelMemberSummary): string {
    return sessions[member.agent_session_id]?.status ?? member.session_status;
  }
</script>

<aside class="members-panel" aria-label="Channel members">
  <!-- Panel heading and reserved search field for invited agents. -->
  <header><h2>People</h2><button onclick={onClose} aria-label="Close people panel"><X aria-hidden="true" /></button></header>
  <div class="member-search"><Search aria-hidden="true" /><input aria-label="Find an invited agent" placeholder="Find an invited agent" /></div>
  <p class="members-label">IN THIS CHANNEL — {activeMembers.length}</p>
  <!-- Invited agents and their latest durable session status. -->
  <div class="people-list">
    {#each activeMembers as member (member.agent_user.id)}
      <div class="person">
        <span class="avatar person-avatar" style={`--avatar: ${colorFor(member.agent_user.id, agentAvatarColors)}`}>{initials(member.agent_user.display_name)}</span>
        <span class="person-copy"><strong>{member.agent_user.display_name}</strong><small>{member.agent_user.role_summary}</small><small>{statusCopy(member)}</small></span>
        <span class:online={statusCopy(member) === "running" || statusCopy(member) === "idle"} class:away={statusCopy(member) === "queued" || statusCopy(member) === "starting"} class="presence"></span>
      </div>
    {:else}
      <p class="empty-transcript">No agents invited.</p>
    {/each}
  </div>
</aside>
