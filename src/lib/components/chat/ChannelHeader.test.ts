import { fireEvent, render, screen } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";
import ChannelHeader from "./ChannelHeader.svelte";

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
  });
});
