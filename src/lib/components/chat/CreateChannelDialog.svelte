<script lang="ts">
  import type { AgentUserSummary, AppError } from "$lib/tauri-client";

  type ChannelDetails = {
    name: string;
    agentUserIds: string[];
  };

  type Props = {
    open: boolean;
    codexAvailable: boolean;
    availableAgentUsers: AgentUserSummary[];
    createChannelError: AppError | null;
    isCreatingChannel: boolean;
    onClose: () => void;
    onCreateChannel: (details: ChannelDetails) => Promise<boolean>;
    onClearCreateChannelError: () => void;
  };

  let {
    open,
    codexAvailable,
    availableAgentUsers,
    createChannelError,
    isCreatingChannel,
    onClose,
    onCreateChannel,
    onClearCreateChannelError
  }: Props = $props();

  // Declarative route state is synchronized with the imperative native dialog API.
  let dialog = $state<HTMLDialogElement | null>(null);
  let name = $state("");
  let agentNameFilter = $state("");
  let selectedAgentUserIds = $state<string[]>([]);
  let isSubmitting = $state(false);
  let isSaving = $derived(isCreatingChannel || isSubmitting);
  let filteredAgentUsers = $derived(availableAgentUsers.filter((agentUser) => (
    agentUser.display_name.toLowerCase().includes(agentNameFilter.trim().toLowerCase())
  )));

  function resetForm() {
    name = "";
    agentNameFilter = "";
    selectedAgentUserIds = [];
  }

  function toggleAgentSelection(agentUserId: string) {
    selectedAgentUserIds = selectedAgentUserIds.includes(agentUserId)
      ? selectedAgentUserIds.filter((selectedAgentUserId) => selectedAgentUserId !== agentUserId)
      : [...selectedAgentUserIds, agentUserId];
    onClearCreateChannelError();
  }

  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) {
      resetForm();
      dialog.showModal();
    } else if (!open && dialog.open) dialog.close();
  });

  function dismiss() {
    if (!isSaving) onClose();
  }

  function preventInFlightDismissal(event: Event) {
    // Native Escape dispatches `cancel`; never allow it to abandon a pending write.
    if (isSaving) event.preventDefault();
  }

  async function createChannel() {
    if (!codexAvailable || isSaving) return;
    isSubmitting = true;
    try {
      const created = await onCreateChannel({
        name,
        agentUserIds: selectedAgentUserIds
      });
      if (created) {
        resetForm();
        onClose();
      }
    } finally {
      isSubmitting = false;
    }
  }
</script>

<dialog
  id="create-channel"
  class="create-channel-dialog"
  bind:this={dialog}
  aria-labelledby="create-channel-title"
  oncancel={preventInFlightDismissal}
  onclose={onClose}
>
  <div class="setup-heading">
    <div>
      <h2 id="create-channel-title">Create channel</h2>
      <p>Create a durable workspace channel and add its initial agents.</p>
    </div>
    <button
      class="close-setup"
      type="button"
      onclick={dismiss}
      disabled={isSaving}
      aria-label="Close create channel"
    >×</button>
  </div>

  <form class="setup-form create-channel-form" onsubmit={(event) => { event.preventDefault(); void createChannel(); }}>
    {#if !codexAvailable}
      <p class="create-agent-advisory">Codex is unavailable. Recheck it before creating a channel.</p>
    {/if}

    <label for="create-channel-name">Channel name</label>
    <input
      id="create-channel-name"
      bind:value={name}
      oninput={onClearCreateChannelError}
      disabled={!codexAvailable || isSaving}
      autocomplete="off"
      required
    />

    {#if open}
      <fieldset class="channel-agent-selection" disabled={!codexAvailable || isSaving}>
        <legend>Initial agents</legend>
        <label for="create-channel-agent-name">Agent name</label>
        <input
          id="create-channel-agent-name"
          bind:value={agentNameFilter}
          oninput={onClearCreateChannelError}
          autocomplete="off"
          aria-describedby="create-channel-agent-name-hint"
        />
        <p class="form-hint" id="create-channel-agent-name-hint">Filter agents to add them when this channel is created.</p>

        {#if availableAgentUsers.length === 0}
          <p class="invite-agent-empty">No agents are available yet. You can add agents after creating the channel.</p>
        {:else if filteredAgentUsers.length === 0}
          <p class="invite-agent-empty">No available agents match “{agentNameFilter}”.</p>
        {:else}
          <ul class="channel-agent-list" aria-label="Available agents">
            {#each filteredAgentUsers as agentUser (agentUser.id)}
              <li>
                <label class="channel-agent-option" for={`create-channel-agent-${agentUser.id}`}>
                  <input
                    id={`create-channel-agent-${agentUser.id}`}
                    class="channel-agent-checkbox"
                    type="checkbox"
                    checked={selectedAgentUserIds.includes(agentUser.id)}
                    onchange={() => toggleAgentSelection(agentUser.id)}
                    aria-label={`Select ${agentUser.display_name}`}
                  />
                  <span class="channel-agent-copy">
                    <strong>{agentUser.display_name}</strong>
                    <small>{agentUser.role_summary}</small>
                  </span>
                </label>
              </li>
            {/each}
          </ul>
        {/if}
      </fieldset>
    {/if}

    {#if createChannelError}<p class="form-error" role="alert">{createChannelError.message}</p>{/if}
    <button class="form-submit" type="submit" disabled={!codexAvailable || isSaving}>
      {isSaving ? "Creating channel…" : "Create channel"}
    </button>
  </form>

  {#if isSaving}
    <div class="create-agent-overlay" role="status" aria-label="Creating channel">
      <span class="create-agent-spinner" aria-hidden="true"></span>
      Creating channel…
    </div>
  {/if}
</dialog>
