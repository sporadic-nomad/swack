<script lang="ts">
  type EventSummary = { id: string };

  let {
    transcript = [],
    workingAgentSessionIds = []
  }: {
    transcript?: EventSummary[];
    workingAgentSessionIds?: string[];
  } = $props();
</script>

<div data-testid="transcript-events">{transcript.map(({ id }) => id).join(",")}</div>
<div data-testid="working-agent-sessions">{workingAgentSessionIds.join(",")}</div>
