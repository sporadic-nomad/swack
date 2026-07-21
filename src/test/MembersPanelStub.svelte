<script lang="ts">
  type JobSummary = { id: string; status: string };

  // This keeps the route test focused on the state handed to the member panel
  // rather than its visual presentation.
  let { visibleJobs = [] }: { visibleJobs?: JobSummary[] } = $props();
</script>

<div data-testid="job-statuses">{visibleJobs.map((job) => `${job.id}:${job.status}`).join(",")}</div>
