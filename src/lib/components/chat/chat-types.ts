import type { AgentJobStatus, SanitizedFailure } from "$lib/tauri-client";

// UI-friendly projection shared by transcript lifecycle fallbacks and live jobs.
export type JobDisplay = {
  id: string;
  agentSessionId: string;
  deliveryThroughSeq: number;
  status: AgentJobStatus;
  failure: SanitizedFailure | null;
  attemptCount: number | null;
};
