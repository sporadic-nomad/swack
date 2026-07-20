<script lang="ts">
  import type { AppError } from "$lib/tauri-client";

  type ChannelDetails = {
    name: string;
    workingDirectory: string | null;
  };

  type Props = {
    open: boolean;
    codexAvailable: boolean;
    createChannelError: AppError | null;
    isCreatingChannel: boolean;
    onClose: () => void;
    onCreateChannel: (details: ChannelDetails) => Promise<boolean>;
    onClearCreateChannelError: () => void;
  };

  let {
    open,
    codexAvailable,
    createChannelError,
    isCreatingChannel,
    onClose,
    onCreateChannel,
    onClearCreateChannelError
  }: Props = $props();

  // Declarative route state is synchronized with the imperative native dialog API.
  let dialog = $state<HTMLDialogElement | null>(null);
  let name = $state("");
  let workingDirectory = $state("");
  let isSubmitting = $state(false);
  let isSaving = $derived(isCreatingChannel || isSubmitting);

  function resetForm() {
    name = "";
    workingDirectory = "";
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
      const selectedDirectory = workingDirectory.trim();
      const created = await onCreateChannel({
        name,
        workingDirectory: selectedDirectory || null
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
      <p>Create a durable workspace channel with an optional Codex working context.</p>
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

    <label for="create-channel-working-directory">Working directory (optional)</label>
    <input
      id="create-channel-working-directory"
      bind:value={workingDirectory}
      oninput={onClearCreateChannelError}
      disabled={!codexAvailable || isSaving}
      placeholder="/absolute/path/to/project"
      autocomplete="off"
      aria-describedby="create-channel-working-directory-note"
    />
    <p class="form-copy" id="create-channel-working-directory-note">Leave blank and Swack creates a working folder for this channel. A provided directory must exist and is Codex's working context, not a sandbox or security boundary.</p>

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
