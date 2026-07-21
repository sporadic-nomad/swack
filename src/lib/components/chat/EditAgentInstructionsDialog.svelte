<script lang="ts">
  import type { AgentUserSummary, AppError } from "$lib/tauri-client";

  type Props = {
    open: boolean;
    agentUser: AgentUserSummary | null;
    instructions: string;
    error: AppError | null;
    isLoadingInstructions: boolean;
    hasLoadedInstructions: boolean;
    isSaving: boolean;
    onClose: () => void;
    onSaveInstructions: (agentUserId: string, instructions: string) => Promise<boolean>;
    onClearError: () => void;
  };

  let {
    open,
    agentUser,
    instructions,
    error,
    isLoadingInstructions,
    hasLoadedInstructions,
    isSaving,
    onClose,
    onSaveInstructions,
    onClearError
  }: Props = $props();

  let dialog = $state<HTMLDialogElement | null>(null);
  let draft = $state("");
  let loadedInstructions = $state<string | null>(null);
  let isSubmitting = $state(false);
  let isBusy = $derived(isLoadingInstructions || isSaving || isSubmitting);

  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    else if (!open && dialog.open) dialog.close();
  });

  $effect(() => {
    if (!open) {
      loadedInstructions = null;
      return;
    }
    if (!isLoadingInstructions && loadedInstructions !== instructions) {
      draft = instructions;
      loadedInstructions = instructions;
    }
  });

  function dismiss() {
    if (!isBusy) onClose();
  }

  function preventBusyDismissal(event: Event) {
    if (isBusy) event.preventDefault();
  }

  async function saveInstructions() {
    if (!agentUser || !hasLoadedInstructions || isBusy) return;
    isSubmitting = true;
    try {
      if (await onSaveInstructions(agentUser.id, draft)) onClose();
    } finally {
      isSubmitting = false;
    }
  }
</script>

<dialog
  id="edit-agent-instructions"
  class="edit-agent-instructions-dialog"
  bind:this={dialog}
  aria-labelledby="edit-agent-instructions-title"
  oncancel={preventBusyDismissal}
  onclose={onClose}
>
  <div class="setup-heading">
    <div>
      <h2 id="edit-agent-instructions-title">Edit {agentUser?.display_name ?? "agent"} instructions</h2>
      <p>Persona instructions are private to this agent.</p>
    </div>
    <button
      class="close-setup"
      type="button"
      onclick={dismiss}
      disabled={isBusy || !hasLoadedInstructions}
      aria-label="Close edit agent instructions"
    >×</button>
  </div>

  <form class="setup-form edit-agent-instructions-form" onsubmit={(event) => { event.preventDefault(); void saveInstructions(); }}>
    <label for="edit-agent-instructions-text">Agent instructions</label>
    <textarea
      id="edit-agent-instructions-text"
      class="form-textarea"
      bind:value={draft}
      oninput={onClearError}
      disabled={isBusy}
      required
    ></textarea>
    <p class="form-hint">Changes are used when this agent starts a new provider session.</p>

    {#if error}<p class="form-error" role="alert">{error.message}</p>{/if}
    <button class="form-submit" type="submit" disabled={isBusy || !hasLoadedInstructions || !agentUser}>
      {isLoadingInstructions ? "Loading instructions…" : isSaving || isSubmitting ? "Saving instructions…" : "Save instructions"}
    </button>
  </form>
</dialog>
