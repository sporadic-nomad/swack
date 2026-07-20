import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import DeleteChannelDialog from "./DeleteChannelDialog.svelte";

afterEach(cleanup);

const channel = {
  channel: {
    id: "channel-1",
    name: "architecture",
    working_directory: "/workspace",
    created_at: "2026-07-20T00:00:00Z",
    updated_at: "2026-07-20T00:00:00Z"
  },
  members: []
};

function renderDialog(overrides: Partial<{
  open: boolean;
  isDeletingChannel: boolean;
  onClose: () => void;
  onDeleteChannel: (channelId: string) => Promise<boolean>;
  onDialogDiagnostic: () => void;
}> = {}) {
  const props = {
    open: true,
    channel,
    error: null,
    isDeletingChannel: false,
    onClose: vi.fn(),
    onDeleteChannel: vi.fn().mockResolvedValue(true),
    onDialogDiagnostic: vi.fn(),
    ...overrides
  };

  return { props, ...render(DeleteChannelDialog, { props }) };
}

describe("DeleteChannelDialog", () => {
  it("requires explicit confirmation for the bound workspace channel", async () => {
    const onDeleteChannel = vi.fn().mockResolvedValue(true);
    const onClose = vi.fn();
    renderDialog({ onDeleteChannel, onClose });

    await fireEvent.click(screen.getByRole("button", { name: "Delete channel" }));

    expect(onDeleteChannel).toHaveBeenCalledWith("channel-1");
    expect(onClose).toHaveBeenCalled();
    expect(
      screen.getByText("This cannot be undone. Any active agent turns will be stopped before the channel is deleted.")
    ).toBeTruthy();
  });

  it("prevents Escape dismissal while deletion is in flight", () => {
    const onClose = vi.fn();
    renderDialog({ isDeletingChannel: true, onClose });

    const cancel = new Event("cancel", { cancelable: true });
    screen.getByRole("dialog").dispatchEvent(cancel);

    expect(screen.getByRole("status", { name: "Deleting channel" })).toBeTruthy();
    expect(cancel.defaultPrevented).toBe(true);
    expect(onClose).not.toHaveBeenCalled();
  });
});
