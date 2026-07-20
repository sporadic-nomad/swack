<script lang="ts">
  import type { AppError, ChannelSummary } from "$lib/tauri-client";

  type Props = {
    open: boolean;
    channel: ChannelSummary | null;
    error: AppError | null;
    isDeletingChannel: boolean;
    onClose: () => void;
    onDeleteChannel: (channelId: string) => Promise<boolean>;
  };

  let {
    open,
    channel,
    error,
    isDeletingChannel,
    onClose,
    onDeleteChannel
  }: Props = $props();

  // The confirmation dialog contains no durable state. Its channel is supplied
  // by the route so a selection change cannot retarget an open confirmation.
  let dialog = $state<HTMLDialogElement | null>(null);
  let isSubmitting = $state(false);
  let isDeleting = $derived(isDeletingChannel || isSubmitting);

  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    else if (!open && dialog.open) dialog.close();
  });

  function dismiss() {
    if (!isDeleting) onClose();
  }

  function preventInFlightDismissal(event: Event) {
    // Do not let native Escape dismiss confirmation while the deletion request
    // is outstanding; the route remains responsible for its final result.
    if (isDeleting) event.preventDefault();
  }

  async function deleteChannel() {
    if (!channel || isDeleting) return;
    isSubmitting = true;
    try {
      if (await onDeleteChannel(channel.channel.id)) onClose();
    } finally {
      isSubmitting = false;
    }
  }
</script>

<dialog
  id="delete-channel"
  class="delete-channel-dialog"
  bind:this={dialog}
  aria-labelledby="delete-channel-title"
  oncancel={preventInFlightDismissal}
  onclose={onClose}
>
  <div class="setup-heading">
    <div>
      <h2 id="delete-channel-title">Delete #{channel?.channel.name ?? "channel"}?</h2>
      <p>This permanently removes the channel, its messages, invited agents, sessions, and completed job history.</p>
    </div>
    <button
      class="close-setup"
      type="button"
      onclick={dismiss}
      disabled={isDeleting}
      aria-label="Close delete channel"
    >×</button>
  </div>

  <section class="setup-form delete-channel-form" aria-label="Delete channel confirmation">
    <p class="delete-channel-warning">This cannot be undone. Wait for any active agent turns to finish before deleting the channel.</p>
    {#if error}<p class="form-error" role="alert">{error.message}</p>{/if}
    <div class="delete-channel-actions">
      <button class="delete-channel-cancel" type="button" onclick={dismiss} disabled={isDeleting}>Cancel</button>
      <button class="delete-channel-submit" type="button" onclick={() => void deleteChannel()} disabled={isDeleting}>
        {isDeleting ? "Deleting channel…" : "Delete channel"}
      </button>
    </div>
  </section>

  {#if isDeleting}
    <div class="create-agent-overlay" role="status" aria-label="Deleting channel">
      <span class="create-agent-spinner" aria-hidden="true"></span>
      Deleting channel…
    </div>
  {/if}
</dialog>
