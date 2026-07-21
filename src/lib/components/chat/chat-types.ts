import type { AgentJobStatus } from "$lib/tauri-client";

// Minimal job projection used to derive transient transcript activity state.
export type JobActivity = {
  id: string;
  agentSessionId: string;
  deliveryThroughSeq: number;
  status: AgentJobStatus;
};
