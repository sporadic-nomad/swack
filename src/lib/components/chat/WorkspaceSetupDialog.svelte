<script lang="ts">
  import type { AgentUser, AppError, ChannelSummary } from "$lib/tauri-client";

  type Props = {
    open: boolean;
    codexAvailable: boolean;
    selectedChannel: ChannelSummary | null;
    availableInvitees: AgentUser[];
    inviteError: AppError | null;
    isInvitingAgent: boolean;
    onClose: () => void;
    onInviteAgent: (agentUserId: string) => Promise<boolean>;
    onClearInviteError: () => void;
  };

  let {
    open,
    codexAvailable,
    selectedChannel,
    availableInvitees,
    inviteError,
    isInvitingAgent,
    onClose,
    onInviteAgent,
    onClearInviteError
  }: Props = $props();

  // The route owns whether the dialog is open; this component synchronizes that
  // declarative state with the imperative native <dialog> API.
  let dialog = $state<HTMLDialogElement | null>(null);
  let inviteAgentUserId = $state("");

  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    else if (!open && dialog.open) dialog.close();
  });

  $effect(() => {
    // An invitation applies only to the current channel, never a previously
    // selected one that happens to remain in this component's local state.
    selectedChannel?.channel.id;
    inviteAgentUserId = "";
  });

  async function inviteAgent() {
    if (!inviteAgentUserId) return;
    if (await onInviteAgent(inviteAgentUserId)) inviteAgentUserId = "";
  }
</script>

<dialog
  id="workspace-setup"
  class="workspace-setup-dialog"
  bind:this={dialog}
  aria-labelledby="workspace-setup-title"
  onclose={onClose}
>
  <!-- Dialog title, read-only availability state, and close control. -->
  <div class="setup-heading">
    <div>
      <h2 id="workspace-setup-title">Set up #{selectedChannel?.channel.name ?? "channel"}</h2>
      <p>Invite existing agents to this durable channel.</p>
    </div>
    <div class="setup-heading-actions">
      {#if !codexAvailable}<span class="setup-read-only">Read-only until Codex is available</span>{/if}
      <button class="close-setup" type="button" onclick={onClose} aria-label="Close workspace setup">×</button>
    </div>
  </div>
  {#if selectedChannel}
    <!-- Invitations create a durable session but do not dispatch a turn. -->
    <form class="setup-form invite-form" onsubmit={(event) => { event.preventDefault(); void inviteAgent(); }}>
      <h3>Invite agent to #{selectedChannel.channel.name}</h3>
      <label for="channel-invitee">Existing agent user</label>
      <select id="channel-invitee" bind:value={inviteAgentUserId} onchange={onClearInviteError} disabled={!codexAvailable || isInvitingAgent || availableInvitees.length === 0}>
        <option value="">{availableInvitees.length === 0 ? "No agents available to invite" : "Choose an agent"}</option>
        {#each availableInvitees as agentUser (agentUser.id)}
          <option value={agentUser.id}>{agentUser.display_name} · {agentUser.model}</option>
        {/each}
      </select>
      <p class="form-copy">Inviting creates this agent's durable channel session. It does not start a turn.</p>
      {#if inviteError}<p class="form-error" role="alert">{inviteError.message}</p>{/if}
      <button class="form-submit" type="submit" disabled={!codexAvailable || isInvitingAgent || !inviteAgentUserId}>
        {isInvitingAgent ? "Inviting agent…" : "Invite agent"}
      </button>
    </form>
  {/if}
</dialog>
