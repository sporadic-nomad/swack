import { cleanup, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChannelEvent } from "$lib/tauri-client";
import ChannelTranscript from "./ChannelTranscript.svelte";

type MessageChannelEvent = Extract<ChannelEvent, { type: "message" }>;

const channel = {
  id: "channel-1",
  name: "general",
  working_directory: "/workspace",
  created_at: "2026-07-20T00:00:00Z",
  updated_at: "2026-07-20T00:00:00Z"
};

const selectedChannel = { channel, members: [] };

const agentMember = {
  member: { channel_id: channel.id, agent_user_id: "agent-1", joined_at: "2026-07-20T00:00:00Z" },
  agent_user: { id: "agent-1", display_name: "Atlas", provider: "codex" as const, model: "gpt-5.6-terra", role_summary: "General agent" },
  agent_session_id: "session-1",
  session_status: "idle" as const
};

const messageEvent: MessageChannelEvent = {
  id: "event-1",
  channel_id: channel.id,
  seq: 1,
  author_type: "local_user",
  author_agent_user_id: null,
  created_at: "2026-07-20T12:00:00Z",
  type: "message",
  text: "Keep this message mounted.",
  addressed_agent_user_ids: ["agent-1"]
};

const transcript: ChannelEvent[] = [
  messageEvent,
  {
    id: "event-2",
    channel_id: channel.id,
    seq: 2,
    author_type: "system",
    author_agent_user_id: null,
    created_at: "2026-07-20T12:00:01Z",
    type: "member_joined",
    agent_user_id: "agent-1"
  },
  {
    id: "event-3",
    channel_id: channel.id,
    seq: 3,
    author_type: "system",
    author_agent_user_id: null,
    created_at: "2026-07-20T12:00:02Z",
    type: "turn_finished",
    agent_session_id: "session-1",
    agent_job_id: "job-1",
    delivery_through_seq: 1
  },
  {
    id: "event-4",
    channel_id: channel.id,
    seq: 4,
    author_type: "agent_user",
    author_agent_user_id: "agent-1",
    created_at: "2026-07-20T12:00:03Z",
    type: "message",
    text: "Ready to help.",
    addressed_agent_user_ids: []
  },
  {
    id: "event-5",
    channel_id: channel.id,
    seq: 5,
    author_type: "system",
    author_agent_user_id: null,
    created_at: "2026-07-20T12:00:04Z",
    type: "tool_started",
    agent_session_id: "session-1",
    agent_job_id: "job-2",
    tool_name: "read_file",
    label: "Read file"
  }
];

function props(overrides = {}) {
  return {
    appError: null,
    availability: { state: "available" as const, version: "1.0.0" },
    isRechecking: false,
    selectedChannel,
    activeChannelName: "general",
    isDirectMessage: false,
    activeMembers: [],
    historicalAgentUsers: [],
    transcript: [messageEvent],
    workingAgentSessionIds: [],
    isLoadingTranscript: false,
    hasOlderTranscriptEvents: false,
    isLoadingEarlierTranscript: false,
    onRecheckAvailability: vi.fn(),
    onLoadEarlierTranscript: vi.fn(),
    ...overrides
  };
}

describe("ChannelTranscript", () => {
  afterEach(cleanup);

  it("renders chat messages without runtime lifecycle noise", () => {
    render(ChannelTranscript, {
      props: props({
        transcript,
        activeMembers: [agentMember]
      })
    });

    expect(screen.getByText(messageEvent.text)).toBeTruthy();
    expect(screen.getByText("Ready to help.")).toBeTruthy();
    expect(document.querySelectorAll("article.message")).toHaveLength(2);
    expect(document.querySelector('.message-avatar.local-user-avatar img[src="/local-user-avatar.png"]')).toBeTruthy();
    expect(screen.queryByText("Agent turn completed")).toBeNull();
    expect(screen.queryByText("Read file started")).toBeNull();
  });

  it("uses the first visible message date as the transcript divider label", () => {
    render(ChannelTranscript, { props: props() });

    expect(screen.getByText("Monday, July 20th")).toBeTruthy();
    expect(screen.queryByText("DURABLE TRANSCRIPT")).toBeNull();
  });

  it("uses durable addressed IDs, not visible @text, to highlight an address", async () => {
    const addressedText = "@Atlas, please review this.";
    const unaddressedLookalike: MessageChannelEvent = {
      ...messageEvent,
      text: addressedText,
      addressed_agent_user_ids: []
    };
    const { rerender } = render(ChannelTranscript, {
      props: props({ transcript: [unaddressedLookalike], activeMembers: [agentMember] })
    });

    expect(screen.getByText(addressedText)).toBeTruthy();
    expect(document.querySelector(".message .mention-token")).toBeNull();

    await rerender(props({
      transcript: [{ ...unaddressedLookalike, addressed_agent_user_ids: [agentMember.agent_user.id] }],
      activeMembers: [agentMember],
      historicalAgentUsers: [agentMember.agent_user]
    }));

    expect(document.querySelector(".message .mention-token")?.textContent).toBe("@Atlas");
  });

  it("renders persisted lightweight formatting without interpreting HTML", () => {
    const formattedMessage: MessageChannelEvent = {
      ...messageEvent,
      text: "**Bold** _italic_ __underline__ ~~removed~~\nnext line"
    };
    render(ChannelTranscript, { props: props({ transcript: [formattedMessage] }) });

    expect(document.querySelector(".message-bold")?.textContent).toBe("Bold");
    expect(document.querySelector(".message-italic")?.textContent).toBe("italic");
    expect(document.querySelector(".message-underline")?.textContent).toBe("underline");
    expect(document.querySelector(".message-strikethrough")?.textContent).toBe("removed");
    expect(screen.getByText(/next line/)).toBeTruthy();
  });

  it("uses compact paragraph blocks for double line breaks", () => {
    const multiParagraphMessage: MessageChannelEvent = {
      ...messageEvent,
      text: "First paragraph.\n\nSecond paragraph."
    };
    render(ChannelTranscript, { props: props({ transcript: [multiParagraphMessage] }) });

    const paragraphs = document.querySelectorAll("article.message .message-copy p");
    expect(paragraphs).toHaveLength(2);
    expect(paragraphs[0]?.textContent).toBe("First paragraph.");
    expect(paragraphs[1]?.textContent).toBe("Second paragraph.");
  });

  it("retains a deactivated agent's historical label and resolved mention highlighting", () => {
    const historicalAgentMessage: MessageChannelEvent = {
      ...messageEvent,
      id: "event-former-agent",
      seq: 2,
      author_type: "agent_user",
      author_agent_user_id: agentMember.agent_user.id,
      text: "I reviewed the design.",
      addressed_agent_user_ids: []
    };
    const addressedHistoricalMessage: MessageChannelEvent = {
      ...messageEvent,
      id: "event-addressed-former-agent",
      seq: 3,
      text: "@Atlas, please preserve the transcript label.",
      addressed_agent_user_ids: [agentMember.agent_user.id]
    };

    render(ChannelTranscript, {
      props: props({
        transcript: [historicalAgentMessage, addressedHistoricalMessage],
        activeMembers: [],
        historicalAgentUsers: [agentMember.agent_user]
      })
    });

    expect(screen.getByText("I reviewed the design.")).toBeTruthy();
    expect(screen.getByText("Atlas")).toBeTruthy();
    expect(document.querySelector(".message .mention-token")?.textContent).toBe("@Atlas");
  });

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

  it("follows an arriving agent message when the reader is at the bottom", async () => {
    const { rerender } = render(ChannelTranscript, { props: props() });
    const messagesArea = document.querySelector<HTMLElement>(".messages-area");
    const scrollTo = vi.fn();
    const agentReply: MessageChannelEvent = {
      ...messageEvent,
      id: "event-agent-reply",
      seq: 2,
      author_type: "agent_user",
      author_agent_user_id: agentMember.agent_user.id,
      text: "The requested reply arrived."
    };
    const localReply: MessageChannelEvent = {
      ...messageEvent,
      id: "event-local-reply",
      seq: 3,
      text: "The local reply arrived."
    };

    expect(messagesArea).not.toBeNull();
    Object.defineProperties(messagesArea!, {
      clientHeight: { configurable: true, value: 320 },
      scrollHeight: { configurable: true, value: 480 },
      scrollTop: { configurable: true, value: 160 }
    });
    messagesArea!.scrollTo = scrollTo;

    await rerender(props({ transcript: [messageEvent, agentReply] }));

    expect(scrollTo).toHaveBeenCalledWith({ top: 480, behavior: "smooth" });

    scrollTo.mockClear();
    Object.defineProperty(messagesArea!, "scrollTop", { configurable: true, value: 160 });
    await rerender(props({ transcript: [messageEvent, agentReply, localReply] }));

    expect(scrollTo).toHaveBeenCalledWith({ top: 480, behavior: "smooth" });
  });

  it("follows the first message that arrives after an empty transcript has loaded", async () => {
    const { rerender } = render(ChannelTranscript, {
      props: props({ transcript: [], isLoadingTranscript: true })
    });
    const messagesArea = document.querySelector<HTMLElement>(".messages-area");
    const scrollTo = vi.fn();

    expect(messagesArea).not.toBeNull();
    Object.defineProperties(messagesArea!, {
      clientHeight: { configurable: true, value: 320 },
      scrollHeight: { configurable: true, value: 480 },
      scrollTop: { configurable: true, value: 160 }
    });
    messagesArea!.scrollTo = scrollTo;

    await rerender(props({ transcript: [], isLoadingTranscript: false }));
    await rerender(props({ transcript: [messageEvent] }));

    expect(scrollTo).toHaveBeenCalledWith({ top: 480, behavior: "smooth" });
  });

  it("stays pinned when agent activity begins before its reply is saved", async () => {
    const { rerender } = render(ChannelTranscript, { props: props() });
    const messagesArea = document.querySelector<HTMLElement>(".messages-area");
    const scrollTo = vi.fn();
    const agentReply: MessageChannelEvent = {
      ...messageEvent,
      id: "event-agent-reply",
      seq: 2,
      author_type: "agent_user",
      author_agent_user_id: agentMember.agent_user.id,
      text: "The completed agent reply."
    };

    expect(messagesArea).not.toBeNull();
    Object.defineProperties(messagesArea!, {
      clientHeight: { configurable: true, value: 320 },
      scrollHeight: { configurable: true, value: 480 },
      scrollTop: { configurable: true, value: 160 }
    });
    messagesArea!.scrollTo = scrollTo;

    await rerender(props({
      activeMembers: [agentMember],
      workingAgentSessionIds: [agentMember.agent_session_id]
    }));

    expect(scrollTo).toHaveBeenCalledWith({ top: 480, behavior: "auto" });

    scrollTo.mockClear();
    Object.defineProperties(messagesArea!, {
      scrollHeight: { configurable: true, value: 640 },
      scrollTop: { configurable: true, value: 320 }
    });
    await rerender(props({
      activeMembers: [agentMember],
      transcript: [messageEvent, agentReply]
    }));

    expect(scrollTo).toHaveBeenCalledWith({ top: 640, behavior: "smooth" });
  });

  it("does not move a reader who has scrolled up when a local message arrives", async () => {
    const { rerender } = render(ChannelTranscript, { props: props() });
    const messagesArea = document.querySelector<HTMLElement>(".messages-area");
    const scrollTo = vi.fn();
    const localMessage: MessageChannelEvent = {
      ...messageEvent,
      id: "event-second-local-message",
      seq: 2,
      text: "A new local message."
    };
    const agentMessage: MessageChannelEvent = {
      ...messageEvent,
      id: "event-second-agent-message",
      seq: 3,
      author_type: "agent_user",
      author_agent_user_id: agentMember.agent_user.id,
      text: "A new agent message."
    };

    expect(messagesArea).not.toBeNull();
    Object.defineProperties(messagesArea!, {
      clientHeight: { configurable: true, value: 320 },
      scrollHeight: { configurable: true, value: 480 },
      scrollTop: { configurable: true, value: 80 }
    });
    messagesArea!.scrollTo = scrollTo;

    await rerender(props({ transcript: [messageEvent, localMessage] }));
    await rerender(props({ transcript: [messageEvent, localMessage, agentMessage] }));

    expect(scrollTo).not.toHaveBeenCalled();
  });

  it("shows loading copy for an initial empty transcript read", () => {
    render(ChannelTranscript, { props: props({ transcript: [], isLoadingTranscript: true }) });

    expect(screen.getByText("Loading saved history…")).toBeTruthy();
  });

  it("shows an avatar-free thinking indicator while an invited agent has work", () => {
    render(ChannelTranscript, {
      props: props({
        transcript: [],
        activeMembers: [{ ...agentMember, session_status: "running" }],
        workingAgentSessionIds: ["session-1"]
      })
    });

    const indicator = screen.getByRole("status");

    expect(indicator.textContent).toContain("Atlas is thinking");
    expect(indicator.querySelector(".message-avatar")).toBeNull();
  });
});
