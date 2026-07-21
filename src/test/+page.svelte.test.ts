import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FrontendEvent } from "$lib/tauri-client";

const clientMocks = vi.hoisted(() => ({
  getCodexAvailability: vi.fn(),
  listChannels: vi.fn(),
  listAgentUsers: vi.fn(),
  listChannelEvents: vi.fn(),
  getChannelUnreadCount: vi.fn(),
  getAgentSession: vi.fn(),
  createAgentUser: vi.fn(),
  getAgentUserInstructions: vi.fn(),
  updateAgentUserInstructions: vi.fn(),
  createChannel: vi.fn(),
  deleteAgentUser: vi.fn(),
  deleteChannel: vi.fn(),
  logDeleteConfirmationDiagnostic: vi.fn(),
  listenToFrontendEvents: vi.fn()
}));

vi.mock("$lib/components/chat/ChannelHeader.svelte", async () => import("./ChatChildStub.svelte"));
vi.mock("$lib/components/chat/ChannelTranscript.svelte", async () => import("./PageTranscriptStub.svelte"));
vi.mock("$lib/components/chat/MembersPanel.svelte", async () => import("./MembersPanelStub.svelte"));
vi.mock("$lib/components/chat/MessageComposer.svelte", async () => import("./ChatChildStub.svelte"));
vi.mock("$lib/tauri-client", async (importOriginal) => {
  const actual = await importOriginal<typeof import("$lib/tauri-client")>();
  return {
    ...actual,
    listenToFrontendEvents: clientMocks.listenToFrontendEvents,
    tauriClient: {
      getCodexAvailability: clientMocks.getCodexAvailability,
      listChannels: clientMocks.listChannels,
      listAgentUsers: clientMocks.listAgentUsers,
      listChannelEvents: clientMocks.listChannelEvents,
      getChannelUnreadCount: clientMocks.getChannelUnreadCount,
      getAgentSession: clientMocks.getAgentSession,
      createAgentUser: clientMocks.createAgentUser,
      getAgentUserInstructions: clientMocks.getAgentUserInstructions,
      updateAgentUserInstructions: clientMocks.updateAgentUserInstructions,
      createChannel: clientMocks.createChannel,
      deleteAgentUser: clientMocks.deleteAgentUser,
      deleteChannel: clientMocks.deleteChannel,
      logDeleteConfirmationDiagnostic: clientMocks.logDeleteConfirmationDiagnostic
    }
  };
});

import Page from "../routes/+page.svelte";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((resolvePromise) => {
    resolve = resolvePromise;
  });
  return { promise, resolve };
}

const createdAgent = {
  id: "agent-terra",
  display_name: "Terra",
  provider: "codex" as const,
  model: "gpt-5.6-terra",
  role_summary: "General agent"
};

describe("the workspace route", () => {
  afterEach(cleanup);

  beforeEach(() => {
    vi.clearAllMocks();
    window.localStorage.clear();
    Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
    clientMocks.listenToFrontendEvents.mockResolvedValue(() => {});
    clientMocks.logDeleteConfirmationDiagnostic.mockResolvedValue(undefined);
    clientMocks.getCodexAvailability.mockResolvedValue({
      availability: { state: "unavailable", reason: "not_found" }
    });
    clientMocks.listChannels.mockResolvedValue({ channels: [] });
    clientMocks.listChannelEvents.mockResolvedValue({ page: { events: [], next_cursor: null, has_more: false }, members: [] });
    clientMocks.getChannelUnreadCount.mockResolvedValue({ unread_count: 0 });
  });

  it("shows the welcome screen instead of conversation controls when nothing is selected", async () => {
    clientMocks.listAgentUsers.mockResolvedValue({ agent_users: [] });

    render(Page);

    expect(await screen.findByRole("heading", { name: "Welcome to Swack" })).toBeTruthy();
    expect(screen.getByTestId("welcome-screen")).toBeTruthy();
    expect(screen.queryByTestId("chat-child-stub")).toBeNull();
    expect(screen.queryByTestId("transcript-events")).toBeNull();
    expect(screen.queryByTestId("working-agent-sessions")).toBeNull();
  });

  it("keeps the welcome screen selected after returning Home and refreshing", async () => {
    clientMocks.listChannels.mockResolvedValue({ channels: [channel], direct_messages: [] });
    clientMocks.listAgentUsers.mockResolvedValue({ agent_users: [agent] });
    clientMocks.getAgentSession.mockResolvedValue({ session });

    render(Page);
    await waitFor(() => expect(clientMocks.listChannelEvents).toHaveBeenCalledTimes(1));

    await fireEvent.click(screen.getByRole("button", { name: "Show welcome screen" }));
    expect(await screen.findByRole("heading", { name: "Welcome to Swack" })).toBeTruthy();

    window.dispatchEvent(new Event("online"));
    await waitFor(() => expect(clientMocks.listChannels).toHaveBeenCalledTimes(2));
    expect(clientMocks.listChannelEvents).toHaveBeenCalledTimes(1);
  });

  it("keeps a created agent visible when an older workspace read resolves later", async () => {
    const startupAgentUsers = deferred<{ agent_users: typeof createdAgent[] }>();
    const successorAgentUsers = deferred<{ agent_users: typeof createdAgent[] }>();
    clientMocks.listAgentUsers
      .mockReturnValueOnce(startupAgentUsers.promise)
      .mockReturnValueOnce(successorAgentUsers.promise);
    clientMocks.createAgentUser.mockResolvedValue({ agent_user: createdAgent });

    render(Page);

    await fireEvent.click(screen.getByRole("button", { name: "Create agent" }));
    await fireEvent.input(screen.getByLabelText("Display name"), { target: { value: "Terra" } });
    await fireEvent.input(screen.getByLabelText("Public role summary"), { target: { value: "Implementation partner" } });
    await fireEvent.input(screen.getByLabelText("Persona instructions"), { target: { value: "Implement carefully." } });
    await fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Create agent" }));

    await waitFor(() => expect(screen.getByText("Terra")).toBeTruthy());
    // The successor read is part of the reconciliation contract, not just a
    // deferred promise supplied by this test.
    await waitFor(() => expect(clientMocks.listAgentUsers).toHaveBeenCalledTimes(2));
    startupAgentUsers.resolve({ agent_users: [] });
    await Promise.resolve();
    expect(screen.getByText("Terra")).toBeTruthy();

    successorAgentUsers.resolve({ agent_users: [createdAgent] });
    await waitFor(() => expect(screen.queryByText("Loading channels…")).toBeNull());
    expect(screen.getByText("Terra")).toBeTruthy();
  });

  it("keeps a new channel's initial activity and early output through selection", async () => {
    let onFrontendEvent: ((event: FrontendEvent) => void) | undefined;
    const startingSession = {
      ...createdSession,
      status: "starting" as const,
      updated_at: "2026-07-21T12:00:02Z"
    };
    const startingJob = {
      ...createdJob,
      status: "starting" as const,
      started_at: "2026-07-21T12:00:02Z"
    };
    const creation = deferred<{
      channel: typeof createdChannel.channel;
      initial_jobs: [typeof createdJob];
      initial_sessions: [typeof createdSession];
    }>();
    clientMocks.getCodexAvailability.mockResolvedValue({ availability: { state: "available", version: "1.0.0" } });
    clientMocks.listChannels
      .mockResolvedValueOnce({ channels: [], direct_messages: [] })
      .mockResolvedValue({ channels: [createdChannel], direct_messages: [] });
    clientMocks.listAgentUsers.mockResolvedValue({ agent_users: [agent] });
    clientMocks.listChannelEvents.mockResolvedValue({
      page: { events: [], next_cursor: null, has_more: false },
      members: createdChannel.members
    });
    clientMocks.getAgentSession.mockResolvedValue({ session: startingSession });
    clientMocks.createChannel.mockReturnValue(creation.promise);
    clientMocks.listenToFrontendEvents.mockImplementation((listener: (event: FrontendEvent) => void) => {
      onFrontendEvent = listener;
      return Promise.resolve(() => {});
    });

    render(Page);
    await waitFor(() => expect(onFrontendEvent).toBeDefined());

    await fireEvent.click(screen.getByRole("button", { name: "Create channel" }));
    await fireEvent.input(screen.getByLabelText("Channel name"), { target: { value: "architecture" } });
    await fireEvent.click(screen.getByLabelText("Select Atlas"));
    await fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Create channel" }));
    await waitFor(() => expect(clientMocks.createChannel).toHaveBeenCalledWith({
      name: "architecture",
      working_directory: null,
      agent_user_ids: [agent.id]
    }));

    // The runtime may publish its starting state and output before the command
    // response gives the route the new channel ID. Both must survive selection.
    onFrontendEvent?.({
      name: "agent-job-updated",
      payload: { channel_id: createdChannel.channel.id, job: startingJob }
    });
    onFrontendEvent?.({
      name: "agent-session-updated",
      payload: { session: startingSession }
    });
    onFrontendEvent?.({
      name: "agent-output",
      payload: {
        channel_id: createdChannel.channel.id,
        agent_session_id: createdSession.id,
        delta: "I am ready."
      }
    });
    creation.resolve({
      channel: createdChannel.channel,
      initial_jobs: [createdJob],
      initial_sessions: [createdSession]
    });

    await waitFor(() => {
      expect(screen.getByTestId("working-agent-sessions").textContent).toContain(createdSession.id);
      expect(screen.getByTestId("agent-output").textContent).toBe("I am ready.");
    });
  });

  it("opens an agent confirmation from the sidebar action menu", async () => {
    clientMocks.listChannels.mockResolvedValue({ channels: [], direct_messages: [] });
    clientMocks.listAgentUsers.mockResolvedValue({ agent_users: [agent] });

    render(Page);

    const agentEntry = await screen.findByRole("button", { name: "Message Atlas" });
    await fireEvent.contextMenu(agentEntry, { clientX: 120, clientY: 80 });
    const deleteAgent = await screen.findByRole("menuitem", { name: "Delete agent" });
    const agentMenu = deleteAgent.closest('[role="menu"]');
    deleteAgent.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0 }));
    await Promise.resolve();
    agentMenu?.dispatchEvent(new FocusEvent("focusout", { bubbles: true, relatedTarget: null }));
    deleteAgent.dispatchEvent(new MouseEvent("pointerup", { bubbles: true, button: 0 }));
    await fireEvent.click(deleteAgent);

    const confirmation = await screen.findByRole("dialog", { name: "Delete Atlas?" });
    expect(confirmation).toHaveProperty("open", true);
  });

  it("edits an agent's private instructions from the sidebar control", async () => {
    clientMocks.listChannels.mockResolvedValue({ channels: [], direct_messages: [] });
    clientMocks.listAgentUsers.mockResolvedValue({ agent_users: [agent] });
    clientMocks.getAgentUserInstructions.mockResolvedValue({
      instructions: "Review changes carefully."
    });
    clientMocks.updateAgentUserInstructions.mockResolvedValue({ agent_user_id: agent.id });

    render(Page);

    await fireEvent.click(await screen.findByRole("button", { name: "Edit Atlas instructions" }));
    const dialog = await screen.findByRole("dialog", { name: "Edit Atlas instructions" });
    const instructions = await screen.findByLabelText("Agent instructions") as HTMLTextAreaElement;
    expect(instructions.value).toBe("Review changes carefully.");

    await fireEvent.input(instructions, { target: { value: "Focus on tests first." } });
    await fireEvent.click(within(dialog).getByRole("button", { name: "Save instructions" }));

    await waitFor(() => expect(clientMocks.updateAgentUserInstructions).toHaveBeenCalledWith({
      agent_user_id: agent.id,
      instructions: "Focus on tests first."
    }));
    expect(screen.queryByRole("dialog", { name: "Edit Atlas instructions" })).toBeNull();
  });

  it("opens a channel confirmation from the sidebar action menu", async () => {
    clientMocks.listChannels.mockResolvedValue({ channels: [channel], direct_messages: [] });
    clientMocks.listAgentUsers.mockResolvedValue({ agent_users: [agent] });

    render(Page);

    const channelEntry = await screen.findByRole("button", { name: "Open channel general" });
    await fireEvent.contextMenu(channelEntry, { clientX: 120, clientY: 80 });
    const deleteChannel = await screen.findByRole("menuitem", { name: "Delete channel" });
    const channelMenu = deleteChannel.closest('[role="menu"]');
    deleteChannel.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0 }));
    await Promise.resolve();
    channelMenu?.dispatchEvent(new FocusEvent("focusout", { bubbles: true, relatedTarget: null }));
    deleteChannel.dispatchEvent(new MouseEvent("pointerup", { bubbles: true, button: 0 }));
    await fireEvent.click(deleteChannel);

    const confirmation = await screen.findByRole("dialog", { name: "Delete #general?" });
    expect(confirmation).toHaveProperty("open", true);
  });

  it("keeps live agent output visible until its saved replacement is reconciled", async () => {
    let onFrontendEvent: ((event: FrontendEvent) => void) | undefined;
    const reconciliation = deferred<{
      page: { events: Array<typeof userMessage | typeof agentMessage | typeof turnFinished>; next_cursor: null; has_more: false };
      members: typeof channel.members;
    }>();

    clientMocks.getCodexAvailability.mockResolvedValue({ availability: { state: "available", version: "1.0.0" } });
    clientMocks.listChannels.mockResolvedValue({ channels: [channel], direct_messages: [] });
    clientMocks.listAgentUsers.mockResolvedValue({ agent_users: [agent] });
    clientMocks.listChannelEvents
      .mockResolvedValueOnce({ page: { events: [userMessage], next_cursor: null, has_more: false }, members: channel.members })
      .mockReturnValueOnce(reconciliation.promise);
    clientMocks.getAgentSession.mockResolvedValue({ session });
    clientMocks.listenToFrontendEvents.mockImplementation((listener: (event: FrontendEvent) => void) => {
      onFrontendEvent = listener;
      return Promise.resolve(() => {});
    });

    render(Page);
    await waitFor(() => expect(clientMocks.listChannelEvents).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(onFrontendEvent).toBeDefined());

    onFrontendEvent?.({
      name: "agent-output",
      payload: { channel_id: channel.channel.id, agent_session_id: session.id, delta: agentMessage.text }
    });
    await waitFor(() => expect(screen.getByTestId("agent-output").textContent).toBe(agentMessage.text));

    onFrontendEvent?.({ name: "channel-event-created", payload: { event: turnFinished } });
    expect(screen.getByTestId("agent-output").textContent).toBe(agentMessage.text);

    await waitFor(() => expect(clientMocks.listChannelEvents).toHaveBeenCalledTimes(2));
    reconciliation.resolve({
      page: { events: [userMessage, agentMessage, turnFinished], next_cursor: null, has_more: false },
      members: channel.members
    });

    await waitFor(() => {
      expect(screen.getByTestId("transcript-events").textContent).toContain(agentMessage.id);
      expect(screen.getByTestId("agent-output").textContent).toBe("");
    });
  });

  it("keeps a queued delivery visible through its quiet window and reconciles a silent terminal boundary", async () => {
    let onFrontendEvent: ((event: FrontendEvent) => void) | undefined;
    const reconciliation = deferred<{
      page: { events: Array<typeof userMessage | typeof turnFinished>; next_cursor: null; has_more: false };
      members: typeof channel.members;
    }>();

    clientMocks.getCodexAvailability.mockResolvedValue({ availability: { state: "available", version: "1.0.0" } });
    clientMocks.listChannels.mockResolvedValue({ channels: [channel], direct_messages: [] });
    clientMocks.listAgentUsers.mockResolvedValue({ agent_users: [agent] });
    clientMocks.listChannelEvents
      .mockResolvedValueOnce({ page: { events: [userMessage], next_cursor: null, has_more: false }, members: channel.members })
      .mockReturnValueOnce(reconciliation.promise);
    clientMocks.getAgentSession.mockResolvedValue({ session });
    clientMocks.listenToFrontendEvents.mockImplementation((listener: (event: FrontendEvent) => void) => {
      onFrontendEvent = listener;
      return Promise.resolve(() => {});
    });

    render(Page);
    await waitFor(() => expect(clientMocks.listChannelEvents).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(onFrontendEvent).toBeDefined());

    onFrontendEvent?.({
      name: "agent-job-updated",
      payload: { channel_id: channel.channel.id, job: queuedJob }
    });
    await waitFor(() => expect(screen.getByTestId("working-agent-sessions").textContent).toContain(session.id));

    onFrontendEvent?.({
      name: "agent-output",
      payload: { channel_id: channel.channel.id, agent_session_id: session.id, delta: agentMessage.text }
    });
    await waitFor(() => expect(screen.getByTestId("agent-output").textContent).toBe(agentMessage.text));

    // A no-reply or cap-suppressed completion emits only this durable terminal
    // boundary: it must replace the queued state without inventing a message.
    onFrontendEvent?.({ name: "channel-event-created", payload: { event: turnFinished } });
    await waitFor(() => expect(screen.getByTestId("working-agent-sessions").textContent).toBe(""));
    expect(screen.getByTestId("agent-output").textContent).toBe(agentMessage.text);

    await waitFor(() => expect(clientMocks.listChannelEvents).toHaveBeenCalledTimes(2));
    reconciliation.resolve({
      page: { events: [userMessage, turnFinished], next_cursor: null, has_more: false },
      members: channel.members
    });

    await waitFor(() => {
      expect(screen.getByTestId("transcript-events").textContent).toBe(`${userMessage.id},${turnFinished.id}`);
      expect(screen.getByTestId("agent-output").textContent).toBe("");
      expect(screen.getByTestId("working-agent-sessions").textContent).toBe("");
    });
  });

  it("lets a canonical terminal lifecycle event replace a missed live terminal update", async () => {
    let onFrontendEvent: ((event: FrontendEvent) => void) | undefined;
    const reconciliation = deferred<{
      page: { events: Array<typeof userMessage | typeof turnFinished>; next_cursor: null; has_more: false };
      members: typeof channel.members;
    }>();

    clientMocks.getCodexAvailability.mockResolvedValue({ availability: { state: "available", version: "1.0.0" } });
    clientMocks.listChannels.mockResolvedValue({ channels: [channel], direct_messages: [] });
    clientMocks.listAgentUsers.mockResolvedValue({ agent_users: [agent] });
    clientMocks.listChannelEvents
      .mockResolvedValueOnce({ page: { events: [userMessage], next_cursor: null, has_more: false }, members: channel.members })
      .mockReturnValueOnce(reconciliation.promise);
    clientMocks.getAgentSession.mockResolvedValue({ session });
    clientMocks.listenToFrontendEvents.mockImplementation((listener: (event: FrontendEvent) => void) => {
      onFrontendEvent = listener;
      return Promise.resolve(() => {});
    });

    render(Page);
    await waitFor(() => expect(clientMocks.listChannelEvents).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(onFrontendEvent).toBeDefined());

    onFrontendEvent?.({
      name: "agent-job-updated",
      payload: { channel_id: channel.channel.id, job: queuedJob }
    });
    await waitFor(() => expect(screen.getByTestId("working-agent-sessions").textContent).toContain(session.id));

    // The terminal notification is deliberately absent. The next canonical
    // transcript read must still replace the cached queued lifecycle state.
    await waitFor(() => expect(clientMocks.listChannelEvents).toHaveBeenCalledTimes(2));
    reconciliation.resolve({
      page: { events: [userMessage, turnFinished], next_cursor: null, has_more: false },
      members: channel.members
    });

    await waitFor(() => {
      expect(screen.getByTestId("working-agent-sessions").textContent).toBe("");
    });
  });

  it("shows agent replies in unselected channel badges and clears them when opened", async () => {
    let onFrontendEvent: ((event: FrontendEvent) => void) | undefined;
    clientMocks.listChannels.mockResolvedValue({ channels: [channel, secondChannel], direct_messages: [] });
    clientMocks.listAgentUsers.mockResolvedValue({ agent_users: [agent] });
    clientMocks.listChannelEvents.mockResolvedValue({
      page: { events: [], next_cursor: null, has_more: false },
      members: channel.members
    });
    clientMocks.getAgentSession.mockResolvedValue({ session });
    clientMocks.getChannelUnreadCount.mockImplementation(({ channel_id }: { channel_id: string }) => Promise.resolve({
      unread_count: channel_id === secondChannel.channel.id ? 2 : 0
    }));
    clientMocks.listenToFrontendEvents.mockImplementation((listener: (event: FrontendEvent) => void) => {
      onFrontendEvent = listener;
      return Promise.resolve(() => {});
    });

    render(Page);
    await waitFor(() => expect(screen.getByText("2").classList.contains("unread")).toBe(true));
    await waitFor(() => expect(onFrontendEvent).toBeDefined());

    onFrontendEvent?.({
      name: "channel-event-created",
      payload: {
        event: {
          ...agentMessage,
          id: "event-unread",
          channel_id: secondChannel.channel.id,
          seq: 1
        }
      }
    });
    await waitFor(() => expect(screen.getByText("3").classList.contains("unread")).toBe(true));

    await fireEvent.click(screen.getByRole("button", { name: "Open channel manual-verification" }));
    await waitFor(() => expect(document.querySelector(".unread")).toBeNull());
  });

  it("keeps selected-channel replies unread while the desktop window is hidden", async () => {
    let onFrontendEvent: ((event: FrontendEvent) => void) | undefined;
    Object.defineProperty(document, "visibilityState", { configurable: true, value: "hidden" });
    clientMocks.listChannels.mockResolvedValue({ channels: [channel], direct_messages: [] });
    clientMocks.listAgentUsers.mockResolvedValue({ agent_users: [agent] });
    clientMocks.listChannelEvents.mockResolvedValue({
      page: { events: [], next_cursor: null, has_more: false },
      members: channel.members
    });
    clientMocks.getAgentSession.mockResolvedValue({ session });
    clientMocks.getChannelUnreadCount.mockResolvedValue({ unread_count: 2 });
    clientMocks.listenToFrontendEvents.mockImplementation((listener: (event: FrontendEvent) => void) => {
      onFrontendEvent = listener;
      return Promise.resolve(() => {});
    });

    render(Page);
    await waitFor(() => expect(screen.getByText("2").classList.contains("unread")).toBe(true));
    await waitFor(() => expect(onFrontendEvent).toBeDefined());
    onFrontendEvent?.({ name: "channel-event-created", payload: { event: agentMessage } });

    await waitFor(() => expect(screen.getByText("3").classList.contains("unread")).toBe(true));
    expect(window.localStorage.getItem("swack.channel-read-sequences")).toBeNull();
  });
});

const agent = {
  id: "agent-1",
  display_name: "Atlas",
  provider: "codex" as const,
  model: "gpt-5.6-terra",
  role_summary: "General agent"
};

const session = {
  id: "session-1",
  channel_id: "channel-1",
  agent_user_id: agent.id,
  status: "idle" as const,
  last_delivered_message_seq: 1,
  last_processed_activity_seq: 1,
  last_completed_turn_seq: 1,
  created_at: "2026-07-20T00:00:00Z",
  updated_at: "2026-07-20T00:00:00Z"
};

const channel = {
  channel: {
    id: "channel-1",
    name: "general",
    working_directory: "/workspace",
    created_at: "2026-07-20T00:00:00Z",
    updated_at: "2026-07-20T00:00:00Z"
  },
  members: [{
    member: { channel_id: "channel-1", agent_user_id: agent.id, joined_at: "2026-07-20T00:00:00Z" },
    agent_user: agent,
    agent_session_id: session.id,
    session_status: "idle" as const
  }]
};

const secondChannel = {
  channel: {
    id: "channel-2",
    name: "manual-verification",
    working_directory: "/workspace/manual-verification",
    created_at: "2026-07-20T00:00:00Z",
    updated_at: "2026-07-20T00:00:00Z"
  },
  members: []
};

const createdSession = {
  id: "session-created",
  channel_id: "channel-created",
  agent_user_id: agent.id,
  status: "queued" as const,
  last_delivered_message_seq: 0,
  last_processed_activity_seq: 0,
  last_completed_turn_seq: null,
  created_at: "2026-07-21T12:00:00Z",
  updated_at: "2026-07-21T12:00:00Z"
};

const createdChannel = {
  channel: {
    id: "channel-created",
    name: "architecture",
    working_directory: "/workspace/architecture",
    created_at: "2026-07-21T12:00:00Z",
    updated_at: "2026-07-21T12:00:01Z"
  },
  members: [{
    member: {
      channel_id: "channel-created",
      agent_user_id: agent.id,
      joined_at: "2026-07-21T12:00:01Z"
    },
    agent_user: agent,
    agent_session_id: createdSession.id,
    session_status: "queued" as const
  }]
};

const createdJob = {
  id: "job-created",
  agent_session_id: createdSession.id,
  delivery_through_seq: 1,
  delivery_reasons: ["joined" as const],
  bootstrap_history_through_seq: null,
  eligible_at: "2026-07-21T12:00:02Z",
  status: "queued" as const,
  attempt_count: 0,
  failure: null,
  started_at: null,
  finished_at: null,
  created_at: "2026-07-21T12:00:01Z",
  updated_at: "2026-07-21T12:00:01Z"
};

const userMessage = {
  id: "event-1",
  channel_id: channel.channel.id,
  seq: 1,
  author_type: "local_user" as const,
  author_agent_user_id: null,
  created_at: "2026-07-20T12:00:00Z",
  type: "message" as const,
  text: "@Atlas can you help?",
  addressed_agent_user_ids: [agent.id]
};

const agentMessage = {
  id: "event-2",
  channel_id: channel.channel.id,
  seq: 2,
  author_type: "agent_user" as const,
  author_agent_user_id: agent.id,
  created_at: "2026-07-20T12:00:01Z",
  type: "message" as const,
  text: "I fixed it.",
  addressed_agent_user_ids: []
};

const turnFinished = {
  id: "event-3",
  channel_id: channel.channel.id,
  seq: 3,
  author_type: "system" as const,
  author_agent_user_id: null,
  created_at: "2026-07-20T12:00:02Z",
  type: "turn_finished" as const,
  agent_session_id: session.id,
  agent_job_id: "job-1",
  delivery_through_seq: userMessage.seq
};

const queuedJob = {
  id: "job-1",
  agent_session_id: session.id,
  delivery_through_seq: userMessage.seq,
  delivery_reasons: ["messages" as const],
  bootstrap_history_through_seq: null,
  eligible_at: "2026-07-20T12:00:01Z",
  status: "queued" as const,
  attempt_count: 0,
  failure: null,
  started_at: null,
  finished_at: null,
  created_at: "2026-07-20T12:00:00Z",
  updated_at: "2026-07-20T12:00:00Z"
};
