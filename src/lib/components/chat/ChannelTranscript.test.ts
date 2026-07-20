import { render, screen } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";
import ChannelTranscript from "./ChannelTranscript.svelte";

const selectedChannel = {
  channel: {
    id: "channel-1",
    name: "general",
    working_directory: "/workspace",
    created_at: "2026-07-20T00:00:00Z",
    updated_at: "2026-07-20T00:00:00Z"
  },
  members: []
};

const messageEvent = {
  id: "event-1",
  channel_id: "channel-1",
  seq: 1,
  author_type: "local_user" as const,
  author_agent_user_id: null,
  created_at: "2026-07-20T00:00:00Z",
  type: "message" as const,
  text: "Keep this message mounted.",
  target_agent_user_ids: []
};

function props(overrides = {}) {
  return {
    appError: null,
    availability: { state: "available" as const, version: "1.0.0" },
    isRechecking: false,
    selectedChannel,
    activeChannelName: "general",
    isDirectMessage: false,
    activeMembers: [],
    transcript: [messageEvent],
    visibleAgentOutput: [],
    isLoadingTranscript: false,
    hasOlderTranscriptEvents: false,
    isLoadingEarlierTranscript: false,
    onRecheckAvailability: vi.fn(),
    onLoadEarlierTranscript: vi.fn(),
    ...overrides
  };
}

describe("ChannelTranscript", () => {
  it("keeps saved messages mounted during a reconciliation refresh", async () => {
    const initialProps = props();
    const { rerender } = render(ChannelTranscript, { props: initialProps });
    const messageList = document.querySelector<HTMLElement>(".message-list");
    const message = screen.getByText(messageEvent.text).closest("article");

    expect(messageList).not.toBeNull();
    expect(message).not.toBeNull();
    messageList!.scrollTop = 128;

    await rerender(props({ isLoadingTranscript: true }));

    expect(screen.queryByText("Loading saved history…")).toBeNull();
    expect(screen.getByText(messageEvent.text).closest("article")).toBe(message);
    expect(messageList!.scrollTop).toBe(128);
  });

  it("shows loading copy for an initial empty transcript read", () => {
    render(ChannelTranscript, { props: props({ transcript: [], isLoadingTranscript: true }) });

    expect(screen.getByText("Loading saved history…")).toBeTruthy();
  });
});
