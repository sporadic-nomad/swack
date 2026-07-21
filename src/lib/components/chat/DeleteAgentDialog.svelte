<script lang="ts">
  import type { AgentUserSummary, AppError, DeleteConfirmationDiagnosticStage } from "$lib/tauri-client";

  type Props = {
    open: boolean;
    agentUser: AgentUserSummary | null;
    error: AppError | null;
    isDeletingAgent: boolean;
    onClose: () => void;
    onDeleteAgent: (agentUserId: string) => Promise<boolean>;
    onDialogDiagnostic: (stage: DeleteConfirmationDiagnosticStage, dialogOpen: boolean) => void;
  };

  let {
    open,
    agentUser,
    error,
    isDeletingAgent,
    onClose,
    onDeleteAgent,
    onDialogDiagnostic
  }: Props = $props();

  // The route fixes the target profile when opening this dialog so a later
  // sidebar update cannot redirect an irreversible action to another agent.
  let dialog = $state<HTMLElement | null>(null);
  let isSubmitting = $state(false);
  let isDeleting = $derived(isDeletingAgent || isSubmitting);

  function reportDialogDiagnostic(stage: DeleteConfirmationDiagnosticStage, dialogOpen = open) {
    onDialogDiagnostic(stage, dialogOpen);
  }

  $effect(() => {
    if (open) {
      reportDialogDiagnostic("dialog_opened", true);
      queueMicrotask(() => dialog?.focus());
    } else {
      reportDialogDiagnostic("native_closed", false);
    }
  });

  function dismiss() {
    if (!isDeleting) onClose();
  }

  function preventInFlightDismissal(event: Event) {
    if (isDeleting) event.preventDefault();
  }

  function dismissFromKeyboard(event: KeyboardEvent) {
    if (!open || event.key !== "Escape" || isDeleting) return;
    event.preventDefault();
    onClose();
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

<svelte:window onkeydown={dismissFromKeyboard} />

{#if open}
  <div class="delete-confirmation-backdrop">
    <dialog
      id="delete-agent"
      class="delete-agent-dialog"
      bind:this={dialog}
      aria-labelledby="delete-agent-title"
      open
      oncancel={preventInFlightDismissal}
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
  </div>
{/if}
