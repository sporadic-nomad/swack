<script lang="ts">
  import type { AgentSession, AppError, ChannelMemberSummary } from "$lib/tauri-client";
  import type { JobDisplay } from "./chat-types";
  import { colorFor, initials } from "./chat-ui";

  type Props = {
    activeMembers: ChannelMemberSummary[];
    sessions: Record<string, AgentSession>;
    visibleJobs: JobDisplay[];
    retryErrors: Record<string, AppError>;
    retryingJobIds: string[];
    codexAvailable: boolean;
    onClose: () => void;
    onRetryJob: (job: JobDisplay) => void;
  };

  let {
    activeMembers,
    sessions,
    visibleJobs,
    retryErrors,
    retryingJobIds,
    codexAvailable,
    onClose,
    onRetryJob
  }: Props = $props();

  function statusCopy(member: ChannelMemberSummary): string {
    return sessions[member.agent_session_id]?.status ?? member.session_status;
  }

  function statusLabel(status: string): string {
    return status.replaceAll("_", " ");
  }

  function jobName(job: JobDisplay): string {
    return activeMembers.find(({ agent_session_id }) => agent_session_id === job.agentSessionId)?.agent_user.display_name ?? "Agent";
  }

  function canRetryJob(job: JobDisplay): boolean {
    // A retry is valid only when both durable records agree that the prior turn
    // failed. This avoids offering retries for stale or still-running jobs.
    const session = sessions[job.agentSessionId];
    return codexAvailable
      && session?.status === "failed"
      && (job.status === "failed" || job.status === "interrupted")
      && !retryingJobIds.includes(job.id);
  }
</script>

<aside class="members-panel" aria-label="Channel members">
  <!-- Panel heading and reserved search field for invited agents. -->
  <header><h2>People</h2><button onclick={onClose} aria-label="Close people panel">×</button></header>
  <div class="member-search"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="6"/><path d="m16 16 4 4"/></svg><input aria-label="Find an invited agent" placeholder="Find an invited agent" /></div>
  <p class="members-label">IN THIS CHANNEL — {activeMembers.length}</p>
  <!-- Invited agents and their latest durable session status. -->
  <div class="people-list">
    {#each activeMembers as member (member.agent_user.id)}
      <div class="person">
        <span class="avatar person-avatar" style={`--avatar: ${colorFor(member.agent_user.id)}`}>{initials(member.agent_user.display_name)}</span>
        <span class="person-copy"><strong>{member.agent_user.display_name}</strong><small>{member.agent_user.role_summary}</small><small>{statusCopy(member)}</small></span>
        <span class:online={statusCopy(member) === "running" || statusCopy(member) === "idle"} class:away={statusCopy(member) === "queued" || statusCopy(member) === "starting"} class="presence"></span>
      </div>
    {:else}
      <p class="empty-transcript">No agents invited.</p>
    {/each}
  </div>
  <p class="members-label">RECENT JOBS — {visibleJobs.length}</p>
  <!-- Job summaries combine transcript fallbacks with live job updates. -->
  <div class="job-list" aria-label="Recent agent job statuses">
    {#each visibleJobs as job (job.id)}
      <div class="job-row">
        <div>
          <strong>{jobName(job)}</strong>
          <small>Job {statusLabel(job.status)}{job.attemptCount === null ? "" : ` · attempt ${job.attemptCount}`}</small>
          {#if job.failure}<small class="job-failure">{job.failure.message}</small>{/if}
          {#if retryErrors[job.id]}<small class="job-failure" role="alert">{retryErrors[job.id].message}</small>{/if}
        </div>
        {#if canRetryJob(job)}
          <button class="retry-job" onclick={() => onRetryJob(job)}>Retry</button>
        {:else if retryingJobIds.includes(job.id)}
          <span class="retrying-job">Retrying…</span>
        {/if}
      </div>
    {:else}
      <p class="empty-transcript">No recent jobs for this channel.</p>
    {/each}
  </div>
</aside>
