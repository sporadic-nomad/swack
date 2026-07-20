<script lang="ts">
  import type { AgentUser, AppError, ChannelSummary } from "$lib/tauri-client";

  type ChannelDetails = {
    name: string;
    workingDirectory: string;
  };

  type Props = {
    open: boolean;
    codexAvailable: boolean;
    selectedChannel: ChannelSummary | null;
    availableInvitees: AgentUser[];
    createChannelError: AppError | null;
    inviteError: AppError | null;
    isCreatingChannel: boolean;
    isInvitingAgent: boolean;
    onClose: () => void;
    onCreateChannel: (details: ChannelDetails) => Promise<boolean>;
    onInviteAgent: (agentUserId: string) => Promise<boolean>;
    onClearCreateChannelError: () => void;
    onClearInviteError: () => void;
  };

  let {
    open,
    codexAvailable,
    selectedChannel,
    availableInvitees,
    createChannelError,
    inviteError,
    isCreatingChannel,
    isInvitingAgent,
    onClose,
    onCreateChannel,
    onInviteAgent,
    onClearCreateChannelError,
    onClearInviteError
  }: Props = $props();

  // The route owns whether the dialog is open; this component synchronizes that
  // declarative state with the imperative native <dialog> API.
  let dialog = $state<HTMLDialogElement | null>(null);
  let channelName = $state("");
  let channelWorkingDirectory = $state("");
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

  async function createChannel() {
    const created = await onCreateChannel({ name: channelName, workingDirectory: channelWorkingDirectory });
    if (created) {
      channelName = "";
      channelWorkingDirectory = "";
    }
  }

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
      <h2 id="workspace-setup-title">Set up your workspace</h2>
      <p>Create reusable Codex agents, then create a durable channel and invite them.</p>
    </div>
    <div class="setup-heading-actions">
      {#if !codexAvailable}<span class="setup-read-only">Read-only until Codex is available</span>{/if}
      <button class="close-setup" type="button" onclick={onClose} aria-label="Close workspace setup">×</button>
    </div>
  </div>
  <!-- Channel and selected-channel invitation forms remain in this setup dialog. -->
  <div class="setup-grid">
    <!-- A channel pairs its name with Codex's explicit working context. -->
    <form class="setup-form" onsubmit={(event) => { event.preventDefault(); void createChannel(); }}>
      <h3>Create channel</h3>
      <label for="channel-name">Channel name</label>
      <input id="channel-name" bind:value={channelName} oninput={onClearCreateChannelError} disabled={!codexAvailable || isCreatingChannel} autocomplete="off" required />
      <label for="channel-working-directory">Working directory</label>
      <input
        id="channel-working-directory"
        bind:value={channelWorkingDirectory}
        oninput={onClearCreateChannelError}
        disabled={!codexAvailable || isCreatingChannel}
        placeholder="/absolute/path/to/project"
        autocomplete="off"
        aria-describedby="working-directory-note"
        required
      />
      <p class="form-copy" id="working-directory-note">Enter an existing absolute directory. It is Codex's working context, not a sandbox or security boundary.</p>
      {#if createChannelError}<p class="form-error" role="alert">{createChannelError.message}</p>{/if}
      <button class="form-submit" type="submit" disabled={!codexAvailable || isCreatingChannel}>
        {isCreatingChannel ? "Creating channel…" : "Create channel"}
      </button>
    </form>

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
  </div>
</dialog>
