import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import ChannelHeader from "./ChannelHeader.svelte";

const openNativeDialog = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: openNativeDialog
}));

afterEach(() => {
  cleanup();
  openNativeDialog.mockReset();
});

describe("ChannelHeader", () => {
  it("offers channel invitations at the top of workspace channels, not direct messages", async () => {
    const onOpenInvite = vi.fn();
    const props = {
      selectedChannel: {
        channel: {
          id: "channel-1",
          name: "general",
          working_directory: "/workspace",
          created_at: "2026-07-20T00:00:00Z",
          updated_at: "2026-07-20T00:00:00Z"
        },
        members: []
      },
      activeChannelName: "general",
      isDirectMessage: false,
      activeMembers: [],
      availability: { state: "available" as const, version: "1.0.0" },
      isRechecking: false,
      onOpenInvite,
      onOpenDelete: vi.fn(),
      onSetDirectMessageWorkingDirectory: vi.fn().mockResolvedValue(true),
      onRecheckAvailability: vi.fn(),
      onToggleMembers: vi.fn()
    };
    const { rerender } = render(ChannelHeader, { props });

    await fireEvent.click(screen.getByRole("button", { name: "Invite agent" }));
    expect(onOpenInvite).toHaveBeenCalledOnce();
    expect(screen.getByRole("button", { name: "Delete channel" })).toBeTruthy();

    await rerender({ ...props, isDirectMessage: true });
    expect(screen.queryByRole("button", { name: "Invite agent" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Delete channel" })).toBeNull();
    expect(screen.getByRole("button", { name: "Change direct message working directory" })).toBeTruthy();
  });

  it("selects and persists a direct message working directory from the header", async () => {
    const onSetDirectMessageWorkingDirectory = vi.fn().mockResolvedValue(true);
    openNativeDialog.mockResolvedValue("/workspace/swack");
    render(ChannelHeader, {
      props: {
        selectedChannel: {
          channel: {
            id: "direct-message-1",
            name: "Terra",
            working_directory: null,
            created_at: "2026-07-20T00:00:00Z",
            updated_at: "2026-07-20T00:00:00Z"
          },
          members: []
        },
        activeChannelName: "Terra",
        isDirectMessage: true,
        activeMembers: [],
        availability: { state: "available" as const, version: "1.0.0" },
        isRechecking: false,
        onOpenInvite: vi.fn(),
        onOpenDelete: vi.fn(),
        onSetDirectMessageWorkingDirectory,
        onRecheckAvailability: vi.fn(),
        onToggleMembers: vi.fn()
      }
    });

    await fireEvent.click(screen.getByRole("button", { name: "Choose direct message working directory" }));

    expect(openNativeDialog).toHaveBeenCalledWith({
      directory: true,
      multiple: false,
      title: "Choose direct message working directory"
    });
    expect(onSetDirectMessageWorkingDirectory).toHaveBeenCalledWith("direct-message-1", "/workspace/swack");
  });
});
