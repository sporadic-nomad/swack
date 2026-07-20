<script lang="ts">
  import type { AppError } from "$lib/tauri-client";

  type AgentDetails = {
    displayName: string;
    model: string;
    roleSummary: string;
    instructions: string;
  };

  type Props = {
    open: boolean;
    codexAvailable: boolean;
    createAgentError: AppError | null;
    isCreatingAgent: boolean;
    onClose: () => void;
    onCreateAgent: (details: AgentDetails) => Promise<boolean>;
    onClearCreateAgentError: () => void;
  };

  const agentModels = ["gpt-5.6-luna", "gpt-5.6-terra", "gpt-5.6-sol"] as const;
  const defaultAgentModel = "gpt-5.6-terra";

  let {
    open,
    codexAvailable,
    createAgentError,
    isCreatingAgent,
    onClose,
    onCreateAgent,
    onClearCreateAgentError
  }: Props = $props();

  // Declarative route state is synchronized with the imperative native dialog API.
  let dialog = $state<HTMLDialogElement | null>(null);
  let displayName = $state("");
  let model = $state<string>(defaultAgentModel);
  let roleSummary = $state("");
  let instructions = $state("");
  let isSubmitting = $state(false);
  let isSaving = $derived(isCreatingAgent || isSubmitting);

  function resetForm() {
    displayName = "";
    model = defaultAgentModel;
    roleSummary = "";
    instructions = "";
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

  async function createAgent() {
    if (isSaving) return;
    isSubmitting = true;
    try {
      const created = await onCreateAgent({ displayName, model, roleSummary, instructions });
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
  id="create-agent"
  class="create-agent-dialog"
  bind:this={dialog}
  aria-labelledby="create-agent-title"
  oncancel={preventInFlightDismissal}
  onclose={onClose}
>
  <div class="setup-heading">
    <div>
      <h2 id="create-agent-title">Create agent</h2>
      <p>Create an immutable agent persona for use in your workspace.</p>
    </div>
    <button
      class="close-setup"
      type="button"
      onclick={dismiss}
      disabled={isSaving}
      aria-label="Close create agent"
    >×</button>
  </div>

  <form class="setup-form create-agent-form" onsubmit={(event) => { event.preventDefault(); void createAgent(); }}>
    {#if !codexAvailable}
      <p class="create-agent-advisory">Codex is unavailable. You can still create an agent persona.</p>
    {/if}

    <label for="create-agent-display-name">Display name</label>
    <input
      id="create-agent-display-name"
      bind:value={displayName}
      oninput={onClearCreateAgentError}
      disabled={isSaving}
      autocomplete="off"
      required
    />

    <label for="create-agent-model">Model</label>
    <select
      id="create-agent-model"
      bind:value={model}
      onchange={onClearCreateAgentError}
      disabled={isSaving}
    >
      {#each agentModels as agentModel}
        <option value={agentModel}>{agentModel}</option>
      {/each}
    </select>

    <label for="create-agent-role-summary">Public role summary</label>
    <input
      id="create-agent-role-summary"
      bind:value={roleSummary}
      oninput={onClearCreateAgentError}
      disabled={isSaving}
      maxlength="160"
      required
      autocomplete="off"
      aria-describedby="create-agent-role-summary-help"
    />
    <small id="create-agent-role-summary-help">A short, public description shown to collaborators. Persona instructions remain private.</small>

    <label for="create-agent-instructions">Persona instructions</label>
    <textarea
      id="create-agent-instructions"
      class="form-textarea"
      bind:value={instructions}
      oninput={onClearCreateAgentError}
      disabled={isSaving}
      required
    ></textarea>

    {#if createAgentError}<p class="form-error" role="alert">{createAgentError.message}</p>{/if}
    <button class="form-submit" type="submit" disabled={isSaving}>
      {isSaving ? "Creating agent…" : "Create agent"}
    </button>
  </form>

  {#if isSaving}
    <div class="create-agent-overlay" role="status" aria-label="Creating agent">
      <span class="create-agent-spinner" aria-hidden="true"></span>
      Creating agent…
    </div>
  {/if}
</dialog>
