import { fireEvent, render, screen } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";
import ChatSidebar from "./ChatSidebar.svelte";

describe("ChatSidebar", () => {
  it("opens an agent's direct-message flow from the direct-message list", async () => {
    const onOpenCreateChannel = vi.fn();
    const onOpenCreateAgent = vi.fn();
    const onOpenDirectMessage = vi.fn();
    render(ChatSidebar, {
      props: {
        channels: [],
        directMessages: [],
        agentUsers: [{
          id: "agent-luna",
          display_name: "Luna",
          provider: "codex",
          model: "gpt-5.6-luna",
          instructions: "Review changes.",
          created_at: "2026-07-20T00:00:00Z"
        }],
        selectedChannelId: null,
        isLoadingWorkspace: false,
        codexAvailable: false,
        onSelectChannel: vi.fn(),
        onReloadWorkspace: vi.fn(),
        onOpenCreateChannel,
        onOpenCreateAgent,
        onOpenDirectMessage
      }
    });

    const channelControl = screen.getByRole("button", { name: "Create channel" });
    const control = screen.getByRole("button", { name: "Create agent" });
    const channelHeading = screen.getByRole("button", { name: "Channels" });
    const heading = screen.getByRole("button", { name: "Direct messages" });
    const directAgent = screen.getByText("Luna");

    expect(channelControl).toBeInstanceOf(HTMLButtonElement);
    expect(channelHeading.parentElement?.contains(channelControl)).toBe(true);
    expect(control).toBeInstanceOf(HTMLButtonElement);
    expect(heading.parentElement?.contains(control)).toBe(true);
    expect(control.compareDocumentPosition(directAgent) & Node.DOCUMENT_POSITION_FOLLOWING).toBe(Node.DOCUMENT_POSITION_FOLLOWING);

    await fireEvent.click(channelControl);
    expect(onOpenCreateChannel).toHaveBeenCalledOnce();

    await fireEvent.click(control);
    expect(onOpenCreateAgent).toHaveBeenCalledOnce();

    await fireEvent.click(screen.getByRole("button", { name: "Message Luna" }));
    expect(onOpenDirectMessage).toHaveBeenCalledWith("agent-luna");
  });
});
