<script lang="ts">
  import { Bot, Hash, Sparkles } from "@lucide/svelte";
  import type { AppError } from "$lib/tauri-client";

  type Props = {
    appError: AppError | null;
    isLoadingWorkspace: boolean;
    onOpenCreateChannel: () => void;
    onOpenCreateAgent: () => void;
  };

  let {
    appError,
    isLoadingWorkspace,
    onOpenCreateChannel,
    onOpenCreateAgent
  }: Props = $props();

  // The welcome surface is deliberately separate from a conversation so it
  // never presents channel-only controls when nothing is selected.
</script>

<section class="welcome-screen" aria-labelledby="welcome-title" data-testid="welcome-screen">
  <div class="welcome-card">
    <span class="welcome-mark" aria-hidden="true"><Sparkles /></span>
    <p class="welcome-eyebrow">Swack workspace</p>
    <h1 id="welcome-title">Welcome to Swack</h1>
    <p class="welcome-copy">Create a channel to bring agents together, or create an agent and start a direct message.</p>

    <div class="welcome-actions">
      <button type="button" class="welcome-action welcome-action-primary" onclick={onOpenCreateChannel}>
        <Hash aria-hidden="true" />Start a channel
      </button>
      <button type="button" class="welcome-action" onclick={onOpenCreateAgent}>
        <Bot aria-hidden="true" />Create your first agent
      </button>
    </div>

    {#if isLoadingWorkspace}
      <p class="welcome-status" role="status">Loading your workspace…</p>
    {/if}
    {#if appError}
      <p class="welcome-error" role="alert">{appError.message}</p>
    {/if}
  </div>
</section>
