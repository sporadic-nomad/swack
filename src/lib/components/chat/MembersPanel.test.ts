import { cleanup, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import MembersPanel from "./MembersPanel.svelte";

afterEach(cleanup);

describe("MembersPanel", () => {
  it("shows an invited agent's public role summary without exposing private instructions", () => {
    render(MembersPanel, {
      props: {
        activeMembers: [{
          member: { channel_id: "channel-1", agent_user_id: "agent-1", joined_at: "2026-07-20T00:00:00Z" },
          agent_user: {
            id: "agent-1",
            display_name: "Atlas",
            provider: "codex",
            model: "gpt-5.6-terra",
            role_summary: "Architecture reviewer"
          },
          agent_session_id: "session-1",
          session_status: "idle"
        }],
        sessions: {},
        visibleJobs: [],
        retryErrors: {},
        retryingJobIds: [],
        codexAvailable: true,
        onClose: vi.fn(),
        onRetryJob: vi.fn()
      }
    });

    expect(screen.getByText("Architecture reviewer")).toBeTruthy();
    expect(screen.queryByText("Keep this private.")).toBeNull();
  });
});
