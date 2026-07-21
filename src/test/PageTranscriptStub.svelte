<script lang="ts">
  type EventSummary = { id: string };

  let {
    transcript = [],
    visibleAgentOutput = [],
    workingAgentSessionIds = []
  }: {
    transcript?: EventSummary[];
    visibleAgentOutput?: [string, string][];
    workingAgentSessionIds?: string[];
  } = $props();
</script>

<div data-testid="transcript-events">{transcript.map(({ id }) => id).join(",")}</div>
<div data-testid="agent-output">{visibleAgentOutput.map(([, output]) => output).join("")}</div>
<div data-testid="working-agent-sessions">{workingAgentSessionIds.join(",")}</div>
