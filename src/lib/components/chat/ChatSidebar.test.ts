import { fireEvent, render, screen } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";
import ChatSidebar from "./ChatSidebar.svelte";

describe("ChatSidebar", () => {
  it("places a named native create-agent control before direct-agent entries", async () => {
    const onOpenCreateAgent = vi.fn();
    render(ChatSidebar, {
      props: {
        channels: [],
        agentUsers: [{
          id: "agent-luna",
          display_name: "Luna",
          provider: "codex",
          model: "gpt-5.6-luna",
          instructions: "Review changes.",
          created_at: "2026-07-20T00:00:00Z"
        }],
        activeMembers: [],
        selectedChannelId: null,
        isLoadingWorkspace: false,
        codexAvailable: false,
        onSelectChannel: vi.fn(),
        onReloadWorkspace: vi.fn(),
        onOpenCreateAgent
      }
    });

    const control = screen.getByRole("button", { name: "Create agent" });
    const heading = screen.getByRole("button", { name: "Agent users" });
    const directAgent = screen.getByText("Luna");

    expect(control).toBeInstanceOf(HTMLButtonElement);
    expect(heading.parentElement?.contains(control)).toBe(true);
    expect(control.compareDocumentPosition(directAgent) & Node.DOCUMENT_POSITION_FOLLOWING).toBe(Node.DOCUMENT_POSITION_FOLLOWING);

    await fireEvent.click(control);
    expect(onOpenCreateAgent).toHaveBeenCalledOnce();
  });
});
