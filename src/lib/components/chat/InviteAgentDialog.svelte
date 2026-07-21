<script lang="ts">
  import type { AgentUserSummary, AppError, ChannelSummary } from "$lib/tauri-client";

  type Props = {
    open: boolean;
    codexAvailable: boolean;
    channel: ChannelSummary | null;
    availableInvitees: AgentUserSummary[];
    inviteError: AppError | null;
    isInvitingAgent: boolean;
    onClose: () => void;
    onInviteAgent: (channelId: string, agentUserId: string) => Promise<boolean>;
    onClearInviteError: () => void;
  };

  let {
    open,
    codexAvailable,
    channel,
    availableInvitees,
    inviteError,
    isInvitingAgent,
    onClose,
    onInviteAgent,
    onClearInviteError
  }: Props = $props();

  // The route binds the dialog to one durable channel; this component owns only
  // its transient name filter and native dialog synchronization.
  let dialog = $state<HTMLDialogElement | null>(null);
  let nameFilter = $state("");
  let isSubmitting = $state(false);
  let isSaving = $derived(isInvitingAgent || isSubmitting);
  let filteredInvitees = $derived(availableInvitees.filter((agentUser) => (
    agentUser.display_name.toLowerCase().includes(nameFilter.trim().toLowerCase())
  )));

  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) {
      nameFilter = "";
      dialog.showModal();
    } else if (!open && dialog.open) dialog.close();
  });

  function dismiss() {
    if (!isSaving) onClose();
  }

  function preventInFlightDismissal(event: Event) {
    if (isSaving) event.preventDefault();
  }

  async function inviteAgent(agentUserId: string) {
    if (!channel || !codexAvailable || isSaving) return;
    isSubmitting = true;
    try {
      await onInviteAgent(channel.channel.id, agentUserId);
    } finally {
      isSubmitting = false;
    }
  }
</script>

<dialog
  id="channel-invite"
  class="invite-agent-dialog"
  bind:this={dialog}
  aria-labelledby="channel-invite-title"
  oncancel={preventInFlightDismissal}
  onclose={onClose}
>
  <div class="setup-heading">
    <div>
      <h2 id="channel-invite-title">Invite agent to #{channel?.channel.name ?? "channel"}</h2>
      <p>Add an existing agent to this durable channel.</p>
    </div>
    <button
      class="close-setup"
      type="button"
      onclick={dismiss}
      disabled={isSaving}
      aria-label="Close invite dialog"
    >×</button>
  </div>

  <section class="setup-form invite-form" aria-label="Available agents">
    {#if !codexAvailable}
      <p class="create-agent-advisory">Codex is unavailable. Recheck it before inviting an agent.</p>
    {/if}

    <label for="channel-invite-name">Agent name</label>
    <input
      id="channel-invite-name"
      bind:value={nameFilter}
      oninput={onClearInviteError}
      disabled={isSaving}
      autocomplete="off"
      aria-describedby="channel-invite-name-hint"
    />
    <p class="form-hint" id="channel-invite-name-hint">Start typing to filter available agents.</p>

    {#if availableInvitees.length === 0}
      <p class="invite-agent-empty">All existing agents are already in this channel.</p>
    {:else if filteredInvitees.length === 0}
      <p class="invite-agent-empty">No available agents match “{nameFilter}”.</p>
    {:else}
      <ul class="invite-agent-list" aria-label="Available agents">
        {#each filteredInvitees as agentUser (agentUser.id)}
          <li>
            <button
              class="invite-agent-option"
              type="button"
              onclick={() => void inviteAgent(agentUser.id)}
              disabled={!codexAvailable || isSaving}
              aria-label={`Invite ${agentUser.display_name}`}
            >
              <span class="invite-agent-copy">
                <strong>{agentUser.display_name}</strong>
                <small>{agentUser.role_summary}</small>
              </span>
              <span class="invite-agent-action">Invite</span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}

    {#if inviteError}<p class="form-error" role="alert">{inviteError.message}</p>{/if}
  </section>

  {#if isSaving}
    <div class="create-agent-overlay" role="status" aria-label="Inviting agent">
      <span class="create-agent-spinner" aria-hidden="true"></span>
      Inviting agent…
    </div>
  {/if}
</dialog>
