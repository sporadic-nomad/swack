import { fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";

const clientMocks = vi.hoisted(() => ({
  getCodexAvailability: vi.fn(),
  listChannels: vi.fn(),
  listAgentUsers: vi.fn(),
  createAgentUser: vi.fn(),
  listenToFrontendEvents: vi.fn()
}));

vi.mock("$lib/components/chat/ChannelHeader.svelte", async () => import("./ChatChildStub.svelte"));
vi.mock("$lib/components/chat/ChannelTranscript.svelte", async () => import("./ChatChildStub.svelte"));
vi.mock("$lib/components/chat/MembersPanel.svelte", async () => import("./ChatChildStub.svelte"));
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
      createAgentUser: clientMocks.createAgentUser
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
  instructions: "Implement carefully.",
  created_at: "2026-07-20T00:00:00Z"
};

describe("the workspace route", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    clientMocks.listenToFrontendEvents.mockResolvedValue(() => {});
    clientMocks.getCodexAvailability.mockResolvedValue({
      availability: { state: "unavailable", reason: "not_found" }
    });
    clientMocks.listChannels.mockResolvedValue({ channels: [] });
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
});
