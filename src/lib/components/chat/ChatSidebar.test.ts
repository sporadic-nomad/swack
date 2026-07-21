import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import ChatSidebar from "./ChatSidebar.svelte";

describe("ChatSidebar", () => {
  afterEach(cleanup);

  it("opens an agent's direct-message flow from the direct-message list", async () => {
    const onOpenCreateChannel = vi.fn();
    const onOpenCreateAgent = vi.fn();
    const onOpenDirectMessage = vi.fn();
    const onOpenEditAgent = vi.fn();
    const onShowWelcome = vi.fn();
    const onDeleteContextMenuDiagnostic = vi.fn();
    const onOpenDeleteAgent = vi.fn();
    const onOpenDeleteChannel = vi.fn();
    render(ChatSidebar, {
      props: {
        channels: [{
          channel: {
            id: "channel-general",
            name: "general",
            working_directory: null,
            created_at: "2026-07-20T00:00:00Z",
            updated_at: "2026-07-20T00:00:00Z"
          },
          members: []
        }],
        unreadMessageCounts: { "channel-general": 2 },
        directMessages: [],
        agentUsers: [{
          id: "agent-luna",
          display_name: "Luna",
          provider: "codex",
          model: "gpt-5.6-luna",
          role_summary: "General agent"
        }],
        selectedChannelId: null,
        isLoadingWorkspace: false,
        sidebarWidth: 252,
        sidebarMinWidth: 200,
        sidebarMaxWidth: 480,
        onShowWelcome,
        onSelectChannel: vi.fn(),
        onResizeSidebar: vi.fn(),
        onOpenCreateChannel,
        onOpenCreateAgent,
        onOpenDirectMessage,
        onOpenEditAgent,
        onDeleteContextMenuDiagnostic,
        onOpenDeleteAgent,
        onOpenDeleteChannel
      }
    });

    const channelControl = screen.getByRole("button", { name: "Create channel" });
    const control = screen.getByRole("button", { name: "Create agent" });
    const channelHeading = screen.getByRole("button", { name: "Channels" });
    const heading = screen.getByRole("button", { name: "Direct messages" });
    const directAgent = screen.getByText("Luna");
    const unreadBadge = screen.getByText("2");

    expect(channelControl).toBeInstanceOf(HTMLButtonElement);
    expect(channelHeading.parentElement?.contains(channelControl)).toBe(true);
    expect(control).toBeInstanceOf(HTMLButtonElement);
    expect(heading.parentElement?.contains(control)).toBe(true);
    expect(control.compareDocumentPosition(directAgent) & Node.DOCUMENT_POSITION_FOLLOWING).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    expect(unreadBadge.classList.contains("unread")).toBe(true);
    expect(screen.queryByRole("button", { name: "Open workspace menu" })).toBeNull();
    expect(document.querySelectorAll('.local-user-avatar img[src="/local-user-avatar.png"]')).toHaveLength(1);
    expect(screen.queryByText("YO")).toBeNull();

    await fireEvent.click(channelControl);
    expect(onOpenCreateChannel).toHaveBeenCalledOnce();

    await fireEvent.click(control);
    expect(onOpenCreateAgent).toHaveBeenCalledOnce();

    await fireEvent.click(screen.getByRole("button", { name: "Show welcome screen" }));
    expect(onShowWelcome).toHaveBeenCalledOnce();

    await fireEvent.click(screen.getByRole("button", { name: "Message Luna" }));
    expect(onOpenDirectMessage).toHaveBeenCalledWith("agent-luna");

    const editAgent = screen.getByRole("button", { name: "Edit Luna instructions" });
    expect(editAgent.classList.contains("edit-agent-instructions-control")).toBe(true);
    const agentRow = editAgent.closest(".dm-agent-row");
    expect(agentRow?.contains(screen.getByRole("button", { name: "Message Luna" }))).toBe(true);
    expect(agentRow?.closest(".direct-message-list")?.querySelector(".presence")).toBeNull();
    await fireEvent.click(editAgent);
    expect(onOpenEditAgent).toHaveBeenCalledWith("agent-luna");

    const directMessageButton = screen.getByRole("button", { name: "Message Luna" });
    const secondaryMouseDown = new MouseEvent("mousedown", { bubbles: true, button: 2, cancelable: true });
    expect(document.body.dispatchEvent(secondaryMouseDown)).toBe(false);
    const secondaryPointerDown = new MouseEvent("pointerdown", { bubbles: true, button: 2, cancelable: true });
    expect(document.body.dispatchEvent(secondaryPointerDown)).toBe(false);
    const primaryMouseDown = new MouseEvent("mousedown", { bubbles: true, button: 0, cancelable: true });
    expect(document.body.dispatchEvent(primaryMouseDown)).toBe(true);

    document.getSelection()?.selectAllChildren(directMessageButton);
    expect(document.getSelection()?.toString()).toContain("Luna");
    await fireEvent.contextMenu(directMessageButton, { clientX: 120, clientY: 80 });
    expect(onDeleteContextMenuDiagnostic).toHaveBeenLastCalledWith(
      "agent", "agent-luna", "context_menu_opened"
    );
    expect(document.getSelection()?.toString()).toBe("");
    const deleteAgent = screen.getByRole("menuitem", { name: "Delete agent" });
    expect(document.activeElement).toBe(deleteAgent);

    await fireEvent.keyDown(deleteAgent, { key: "Escape" });
    expect(screen.queryByRole("menuitem", { name: "Delete agent" })).toBeNull();

    await fireEvent.contextMenu(directMessageButton, { clientX: 120, clientY: 80 });
    await fireEvent.pointerDown(document.body);
    expect(screen.queryByRole("menuitem", { name: "Delete agent" })).toBeNull();

    await fireEvent.contextMenu(directMessageButton, { clientX: 120, clientY: 80 });
    const agentDeleteItem = screen.getByRole("menuitem", { name: "Delete agent" });
    const agentMenu = agentDeleteItem.closest('[role="menu"]');
    agentDeleteItem.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0 }));
    await Promise.resolve();
    agentMenu?.dispatchEvent(new FocusEvent("focusout", { bubbles: true, relatedTarget: null }));
    expect(screen.getByRole("menuitem", { name: "Delete agent" })).toBe(agentDeleteItem);
    agentDeleteItem.dispatchEvent(new MouseEvent("pointerup", { bubbles: true, button: 0 }));
    await fireEvent.click(agentDeleteItem);
    expect(onOpenDeleteAgent).toHaveBeenCalledWith("agent-luna");

    const workspaceChannel = screen.getByRole("button", { name: "Open channel general" });
    await fireEvent.contextMenu(workspaceChannel, { clientX: 120, clientY: 80 });
    expect(onDeleteContextMenuDiagnostic).toHaveBeenLastCalledWith(
      "channel", "channel-general", "context_menu_opened"
    );
    const deleteChannel = screen.getByRole("menuitem", { name: "Delete channel" });
    expect(document.activeElement).toBe(deleteChannel);

    const channelMenu = deleteChannel.closest('[role="menu"]');
    deleteChannel.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0 }));
    await Promise.resolve();
    channelMenu?.dispatchEvent(new FocusEvent("focusout", { bubbles: true, relatedTarget: null }));
    expect(screen.getByRole("menuitem", { name: "Delete channel" })).toBe(deleteChannel);
    deleteChannel.dispatchEvent(new MouseEvent("pointerup", { bubbles: true, button: 0 }));
    await fireEvent.click(deleteChannel);
    expect(onOpenDeleteChannel).toHaveBeenCalledWith("channel-general");
  });

  it("resizes from its keyboard-accessible range control", async () => {
    const onResizeSidebar = vi.fn();
    render(ChatSidebar, {
      props: {
        channels: [],
        unreadMessageCounts: {},
        directMessages: [],
        agentUsers: [],
        selectedChannelId: null,
        isLoadingWorkspace: false,
        sidebarWidth: 252,
        sidebarMinWidth: 200,
        sidebarMaxWidth: 480,
        onShowWelcome: vi.fn(),
        onSelectChannel: vi.fn(),
        onResizeSidebar,
        onOpenCreateChannel: vi.fn(),
        onOpenCreateAgent: vi.fn(),
        onOpenDirectMessage: vi.fn(),
        onOpenEditAgent: vi.fn(),
        onDeleteContextMenuDiagnostic: vi.fn(),
        onOpenDeleteAgent: vi.fn(),
        onOpenDeleteChannel: vi.fn()
      }
    });

    const resizeControl = screen.getByRole("slider", { name: "Resize sidebar" });
    expect((resizeControl as HTMLInputElement).value).toBe("252");

    await fireEvent.keyDown(resizeControl, { key: "ArrowRight" });
    await fireEvent.keyDown(resizeControl, { key: "Home" });
    await fireEvent.keyDown(resizeControl, { key: "End" });

    expect(onResizeSidebar).toHaveBeenNthCalledWith(1, 272);
    expect(onResizeSidebar).toHaveBeenNthCalledWith(2, 200);
    expect(onResizeSidebar).toHaveBeenNthCalledWith(3, 480);

    const sidebar = resizeControl.closest("aside");
    expect(sidebar).not.toBeNull();
    Object.defineProperty(sidebar!, "getBoundingClientRect", {
      configurable: true,
      value: () => ({ left: 0 })
    });
    Object.defineProperties(resizeControl, {
      setPointerCapture: { configurable: true, value: vi.fn() },
      hasPointerCapture: { configurable: true, value: vi.fn(() => true) },
      releasePointerCapture: { configurable: true, value: vi.fn() }
    });

    resizeControl.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0, clientX: 300 }));
    resizeControl.dispatchEvent(new MouseEvent("pointermove", { bubbles: true, clientX: 360 }));
    resizeControl.dispatchEvent(new MouseEvent("pointerup", { bubbles: true }));

    expect(onResizeSidebar).toHaveBeenNthCalledWith(4, 300);
    expect(onResizeSidebar).toHaveBeenNthCalledWith(5, 360);
  });

  it("collapses and expands channel and direct-message sections", async () => {
    render(ChatSidebar, {
      props: {
        channels: [{
          channel: {
            id: "channel-general",
            name: "general",
            working_directory: null,
            created_at: "2026-07-20T00:00:00Z",
            updated_at: "2026-07-20T00:00:00Z"
          },
          members: []
        }],
        unreadMessageCounts: {},
        directMessages: [],
        agentUsers: [{
          id: "agent-luna",
          display_name: "Luna",
          provider: "codex",
          model: "gpt-5.6-luna",
          role_summary: "General agent"
        }],
        selectedChannelId: null,
        isLoadingWorkspace: false,
        sidebarWidth: 252,
        sidebarMinWidth: 200,
        sidebarMaxWidth: 480,
        onShowWelcome: vi.fn(),
        onSelectChannel: vi.fn(),
        onResizeSidebar: vi.fn(),
        onOpenCreateChannel: vi.fn(),
        onOpenCreateAgent: vi.fn(),
        onOpenDirectMessage: vi.fn(),
        onOpenEditAgent: vi.fn(),
        onDeleteContextMenuDiagnostic: vi.fn(),
        onOpenDeleteAgent: vi.fn(),
        onOpenDeleteChannel: vi.fn()
      }
    });

    const channelsHeading = screen.getByRole("button", { name: "Channels" });
    const directMessagesHeading = screen.getByRole("button", { name: "Direct messages" });

    expect(channelsHeading.getAttribute("aria-expanded")).toBe("true");
    expect(directMessagesHeading.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByRole("button", { name: "Open channel general" })).not.toBeNull();
    expect(screen.getByRole("button", { name: "Message Luna" })).not.toBeNull();

    await fireEvent.click(channelsHeading);
    expect(channelsHeading.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByRole("button", { name: "Open channel general" })).toBeNull();
    expect(screen.getByRole("button", { name: "Create channel" })).not.toBeNull();

    await fireEvent.click(directMessagesHeading);
    expect(directMessagesHeading.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByRole("button", { name: "Message Luna" })).toBeNull();
    expect(screen.getByRole("button", { name: "Create agent" })).not.toBeNull();

    await fireEvent.click(channelsHeading);
    await fireEvent.click(directMessagesHeading);
    expect(channelsHeading.getAttribute("aria-expanded")).toBe("true");
    expect(directMessagesHeading.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByRole("button", { name: "Open channel general" })).not.toBeNull();
    expect(screen.getByRole("button", { name: "Message Luna" })).not.toBeNull();
  });
});
