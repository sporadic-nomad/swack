import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import CreateChannelDialog from "./CreateChannelDialog.svelte";

afterEach(() => {
  cleanup();
});

type DialogProps = {
  open: boolean;
  codexAvailable: boolean;
  availableAgentUsers: Array<{
    id: string;
    display_name: string;
    provider: "codex";
    model: string;
    role_summary: string;
  }>;
  createChannelError: { code: "validation"; message: string } | null;
  isCreatingChannel: boolean;
  onClose: () => void;
  onCreateChannel: (details: {
    name: string;
    agentUserIds: string[];
  }) => Promise<boolean>;
  onClearCreateChannelError: () => void;
};

function renderDialog(overrides: Partial<DialogProps> = {}) {
  const props: DialogProps = {
    open: true,
    codexAvailable: true,
    availableAgentUsers: [
      {
        id: "agent-luna",
        display_name: "Luna",
        provider: "codex",
        model: "gpt-5.6-luna",
        role_summary: "Review specialist"
      },
      {
        id: "agent-terra",
        display_name: "Terra",
        provider: "codex",
        model: "gpt-5.6-terra",
        role_summary: "Implementation specialist"
      }
    ],
    createChannelError: null,
    isCreatingChannel: false,
    onClose: vi.fn(),
    onCreateChannel: vi.fn().mockResolvedValue(true),
    onClearCreateChannelError: vi.fn(),
    ...overrides
  };

  return { props, ...render(CreateChannelDialog, { props }) };
}

describe("CreateChannelDialog", () => {
  it("submits the channel name", async () => {
    const onCreateChannel = vi.fn().mockResolvedValue(false);
    renderDialog({ onCreateChannel });

    expect(screen.queryByLabelText("Working directory (optional)")).toBeNull();
    await fireEvent.input(screen.getByLabelText("Channel name"), { target: { value: "architecture" } });
    await fireEvent.click(screen.getByRole("button", { name: "Create channel" }));

    expect(onCreateChannel).toHaveBeenCalledWith({
      name: "architecture",
      agentUserIds: []
    });
  });

  it("filters available agents and includes selected agents in the create request", async () => {
    const onCreateChannel = vi.fn().mockResolvedValue(false);
    renderDialog({ onCreateChannel });

    expect(screen.getByText("Add agents")).toBeTruthy();
    expect(screen.queryByText("Initial agents")).toBeNull();
    expect(screen.queryByText("Agent name")).toBeNull();
    const agentFilter = screen.getByLabelText("Filter agents");
    expect(screen.getByText("Filter agents to add them when this channel is created.")).toBeTruthy();
    expect(screen.getByText("Luna")).toBeTruthy();
    expect(screen.getByText("Review specialist")).toBeTruthy();
    expect(screen.getByText("Terra")).toBeTruthy();
    expect(screen.getByText("Implementation specialist")).toBeTruthy();
    await fireEvent.input(agentFilter, { target: { value: "LU" } });

    expect(screen.getByLabelText("Select Luna")).toBeTruthy();
    expect(screen.getByText("Review specialist")).toBeTruthy();
    expect(screen.queryByLabelText("Select Terra")).toBeNull();
    expect(screen.queryByText("Implementation specialist")).toBeNull();
    await fireEvent.click(screen.getByLabelText("Select Luna"));
    await fireEvent.input(agentFilter, { target: { value: "" } });
    await fireEvent.click(screen.getByLabelText("Select Terra"));
    await fireEvent.input(screen.getByLabelText("Channel name"), { target: { value: "architecture" } });
    await fireEvent.click(screen.getByRole("button", { name: "Create channel" }));

    expect(onCreateChannel).toHaveBeenCalledWith({
      name: "architecture",
      agentUserIds: ["agent-luna", "agent-terra"]
    });
  });

  it("advises and disables creation when Codex is unavailable", () => {
    renderDialog({ codexAvailable: false });

    expect(screen.getByText("Codex is unavailable. Recheck it before creating a channel.")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Create channel" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("resets fields after close and reopen", async () => {
    const { props, rerender } = renderDialog();

    await fireEvent.input(screen.getByLabelText("Channel name"), { target: { value: "architecture" } });
    await rerender({ ...props, open: false });
    await rerender({ ...props, open: true });

    await waitFor(() => expect((screen.getByLabelText("Channel name") as HTMLInputElement).value).toBe(""));
  });

  it("keeps entered fields available after a safe create error", async () => {
    const onCreateChannel = vi.fn().mockResolvedValue(false);
    const { props, rerender } = renderDialog({ onCreateChannel });

    await fireEvent.input(screen.getByLabelText("Channel name"), { target: { value: "architecture" } });
    await fireEvent.click(screen.getByRole("button", { name: "Create channel" }));
    await rerender({
      ...props,
      createChannelError: { code: "validation", message: "The channel name is invalid." }
    });

    expect(screen.getByRole("alert").textContent).toBe("The channel name is invalid.");
    expect((screen.getByLabelText("Channel name") as HTMLInputElement).value).toBe("architecture");
  });

  it("shows a spinner and prevents close or Escape dismissal while saving", () => {
    const onClose = vi.fn();
    renderDialog({ isCreatingChannel: true, onClose });

    const dialog = screen.getByRole("dialog");
    const cancel = new Event("cancel", { cancelable: true });
    dialog.dispatchEvent(cancel);

    expect(screen.getByRole("status", { name: "Creating channel" })).toBeTruthy();
    expect(cancel.defaultPrevented).toBe(true);
    expect(onClose).not.toHaveBeenCalled();
  });
});
