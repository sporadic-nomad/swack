<script lang="ts">
  import type { AgentUser, AppError } from "$lib/tauri-client";

  type Props = {
    open: boolean;
    agentUser: AgentUser | null;
    error: AppError | null;
    isDeletingAgent: boolean;
    onClose: () => void;
    onDeleteAgent: (agentUserId: string) => Promise<boolean>;
  };

  let {
    open,
    agentUser,
    error,
    isDeletingAgent,
    onClose,
    onDeleteAgent
  }: Props = $props();

  // The route fixes the target profile when opening this dialog so a later
  // sidebar update cannot redirect an irreversible action to another agent.
  let dialog = $state<HTMLDialogElement | null>(null);
  let isSubmitting = $state(false);
  let isDeleting = $derived(isDeletingAgent || isSubmitting);

  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    else if (!open && dialog.open) dialog.close();
  });

  function dismiss() {
    if (!isDeleting) onClose();
  }

  function preventInFlightDismissal(event: Event) {
    if (isDeleting) event.preventDefault();
  }

  async function deleteAgent() {
    if (!agentUser || isDeleting) return;
    isSubmitting = true;
    try {
      if (await onDeleteAgent(agentUser.id)) onClose();
    } finally {
      isSubmitting = false;
    }
  }
</script>

<dialog
  id="delete-agent"
  class="delete-agent-dialog"
  bind:this={dialog}
  aria-labelledby="delete-agent-title"
  oncancel={preventInFlightDismissal}
  onclose={onClose}
>
  <div class="setup-heading">
    <div>
      <h2 id="delete-agent-title">Delete {agentUser?.display_name ?? "agent"}?</h2>
      <p>This removes the agent from direct messages and prevents new turns. Existing channel history is retained.</p>
    </div>
    <button
      class="close-setup"
      type="button"
      onclick={dismiss}
      disabled={isDeleting}
      aria-label="Close delete agent"
    >×</button>
  </div>

  <section class="setup-form delete-agent-form" aria-label="Delete agent confirmation">
    <p class="delete-channel-warning">This cannot be undone. Wait for any active agent turn to finish before deleting the agent.</p>
    {#if error}<p class="form-error" role="alert">{error.message}</p>{/if}
    <div class="delete-channel-actions">
      <button class="delete-channel-cancel" type="button" onclick={dismiss} disabled={isDeleting}>Cancel</button>
      <button class="delete-channel-submit" type="button" onclick={() => void deleteAgent()} disabled={isDeleting}>
        {isDeleting ? "Deleting agent…" : "Delete agent"}
      </button>
    </div>
  </section>

  {#if isDeleting}
    <div class="create-agent-overlay" role="status" aria-label="Deleting agent">
      <span class="create-agent-spinner" aria-hidden="true"></span>
      Deleting agent…
    </div>
  {/if}
</dialog>
