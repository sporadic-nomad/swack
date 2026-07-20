import { render, screen } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";
import ChannelTranscript from "./ChannelTranscript.svelte";
import type { ChannelEvent } from "$lib/tauri-client";

const channel = {
  id: "channel-1",
  name: "general",
  working_directory: "/workspace",
  created_at: "2026-07-20T00:00:00Z",
  updated_at: "2026-07-20T00:00:00Z"
};

const transcript: ChannelEvent[] = [
  {
    id: "event-1",
    channel_id: channel.id,
    seq: 1,
    author_type: "local_user",
    author_agent_user_id: null,
    created_at: "2026-07-20T12:00:00Z",
    type: "message",
    text: "Hello",
    target_agent_user_ids: ["agent-1"]
  },
  {
    id: "event-2",
    channel_id: channel.id,
    seq: 2,
    author_type: "system",
    author_agent_user_id: null,
    created_at: "2026-07-20T12:00:01Z",
    type: "turn_finished",
    agent_session_id: "session-1",
    agent_job_id: "job-1",
    trigger_event_seq: 1
  },
  {
    id: "event-3",
    channel_id: channel.id,
    seq: 3,
    author_type: "agent_user",
    author_agent_user_id: "agent-1",
    created_at: "2026-07-20T12:00:02Z",
    type: "message",
    text: "Ready to help.",
    target_agent_user_ids: []
  },
  {
    id: "event-4",
    channel_id: channel.id,
    seq: 4,
    author_type: "system",
    author_agent_user_id: null,
    created_at: "2026-07-20T12:00:03Z",
    type: "tool_started",
    agent_session_id: "session-1",
    agent_job_id: "job-2",
    tool_name: "read_file",
    label: "Read file"
  }
];

describe("ChannelTranscript", () => {
  it("renders chat messages without runtime lifecycle noise", () => {
    render(ChannelTranscript, {
      props: {
        appError: null,
        availability: null,
        isRechecking: false,
        selectedChannel: { channel, members: [] },
        activeChannelName: "general",
        isDirectMessage: false,
        activeMembers: [{
          member: { channel_id: channel.id, agent_user_id: "agent-1", joined_at: "2026-07-20T00:00:00Z" },
          agent_user: { id: "agent-1", display_name: "Atlas", provider: "codex", model: "gpt-5.6-terra" },
          agent_session_id: "session-1",
          session_status: "idle"
        }],
        transcript,
        visibleAgentOutput: [],
        isLoadingTranscript: false,
        hasOlderTranscriptEvents: false,
        isLoadingEarlierTranscript: false,
        onRecheckAvailability: vi.fn(),
        onLoadEarlierTranscript: vi.fn()
      }
    });

    expect(screen.getByText("Hello")).toBeTruthy();
    expect(screen.getByText("Ready to help.")).toBeTruthy();
    expect(screen.queryByText("Agent turn completed")).toBeNull();
    expect(screen.queryByText("Read file started")).toBeNull();
  });
});
