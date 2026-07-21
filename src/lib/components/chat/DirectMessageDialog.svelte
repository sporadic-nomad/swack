<script lang="ts">
  import type { AgentUserSummary, AppError } from "$lib/tauri-client";

  type DirectMessageDetails = {
    agentUserId: string;
    workingDirectory: string | null;
  };

  type Props = {
    open: boolean;
    agentUser: AgentUserSummary | null;
    codexAvailable: boolean;
    error: AppError | null;
    isCreating: boolean;
    onClose: () => void;
    onCreateDirectMessage: (details: DirectMessageDetails) => Promise<boolean>;
    onClearError: () => void;
  };

  let {
    open,
    agentUser,
    codexAvailable,
    error,
    isCreating,
    onClose,
    onCreateDirectMessage,
    onClearError
  }: Props = $props();

  // The route owns selection. This focused dialog optionally collects an
  // initial project context for the agent's first DM.
  let dialog = $state<HTMLDialogElement | null>(null);
  let workingDirectory = $state("");
  let isSubmitting = $state(false);
  let isSaving = $derived(isCreating || isSubmitting);

  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) {
      workingDirectory = "";
      dialog.showModal();
    } else if (!open && dialog.open) dialog.close();
  });

  function dismiss() {
    if (!isSaving) onClose();
  }

  function preventInFlightDismissal(event: Event) {
    if (isSaving) event.preventDefault();
  }

  async function createDirectMessage() {
    if (!agentUser || !codexAvailable || isSaving) return;
    isSubmitting = true;
    try {
      const selectedDirectory = workingDirectory.trim();
      if (await onCreateDirectMessage({
        agentUserId: agentUser.id,
        workingDirectory: selectedDirectory || null
      })) {
        workingDirectory = "";
        onClose();
      }
    } finally {
      isSubmitting = false;
    }
  }
</script>

<dialog
  id="direct-message-setup"
  class="direct-message-dialog"
  bind:this={dialog}
  aria-labelledby="direct-message-title"
  oncancel={preventInFlightDismissal}
  onclose={onClose}
>
  <div class="setup-heading">
    <div>
      <h2 id="direct-message-title">Message {agentUser?.display_name ?? "agent"}</h2>
      <p>Start a private conversation. You can optionally set a project context now.</p>
    </div>
    <button
      class="close-setup"
      type="button"
      onclick={dismiss}
      disabled={isSaving}
      aria-label="Close direct message setup"
    >×</button>
  </div>

  <form class="setup-form direct-message-form" onsubmit={(event) => { event.preventDefault(); void createDirectMessage(); }}>
    {#if !codexAvailable}
      <p class="create-agent-advisory">Codex is unavailable. Recheck it before starting a direct message.</p>
    {/if}
    <label for="direct-message-working-directory">Working directory (optional)</label>
    <input
      id="direct-message-working-directory"
      bind:value={workingDirectory}
      oninput={onClearError}
      disabled={!codexAvailable || isSaving}
      placeholder="/absolute/path/to/project"
      autocomplete="off"
      aria-describedby="direct-message-working-directory-note"
    />
    <p class="form-copy" id="direct-message-working-directory-note">Leave blank for a general conversation. A provided directory must exist and is Codex's working context, not a sandbox or security boundary.</p>
    {#if error}<p class="form-error" role="alert">{error.message}</p>{/if}
    <button class="form-submit" type="submit" disabled={!agentUser || !codexAvailable || isSaving}>
      {isSaving ? "Starting direct message…" : "Start direct message"}
    </button>
  </form>

  {#if isSaving}
    <div class="create-agent-overlay" role="status" aria-label="Starting direct message">
      <span class="create-agent-spinner" aria-hidden="true"></span>
      Starting direct message…
    </div>
  {/if}
</dialog>
