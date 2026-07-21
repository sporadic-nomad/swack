import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import CreateChannelDialog from "./CreateChannelDialog.svelte";

const openNativeDialog = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: openNativeDialog
}));

afterEach(() => {
  cleanup();
  openNativeDialog.mockReset();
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
    workingDirectory: string | null;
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
  it("submits the channel name and explicit working directory", async () => {
    const onCreateChannel = vi.fn().mockResolvedValue(false);
    renderDialog({ onCreateChannel });

    await fireEvent.input(screen.getByLabelText("Channel name"), { target: { value: "architecture" } });
    await fireEvent.input(screen.getByLabelText("Working directory (optional)"), { target: { value: "/workspace/swack" } });
    await fireEvent.click(screen.getByRole("button", { name: "Create channel" }));

    expect(onCreateChannel).toHaveBeenCalledWith({
      name: "architecture",
      workingDirectory: "/workspace/swack",
      agentUserIds: []
    });
  });

  it("fills the working directory from the native folder picker", async () => {
    const onClearCreateChannelError = vi.fn();
    openNativeDialog.mockResolvedValue("/workspace/swack");
    renderDialog({ onClearCreateChannelError });

    await fireEvent.click(screen.getByRole("button", { name: "Choose folder" }));

    await waitFor(() => expect((screen.getByLabelText("Working directory (optional)") as HTMLInputElement).value).toBe("/workspace/swack"));
    expect(openNativeDialog).toHaveBeenCalledWith({
      directory: true,
      multiple: false,
      title: "Choose channel working directory"
    });
    expect(onClearCreateChannelError).toHaveBeenCalledTimes(1);
  });

  it("submits no directory when the user leaves the working context blank", async () => {
    const onCreateChannel = vi.fn().mockResolvedValue(false);
    renderDialog({ onCreateChannel });

    await fireEvent.input(screen.getByLabelText("Channel name"), { target: { value: "general" } });
    await fireEvent.click(screen.getByRole("button", { name: "Create channel" }));

    expect(onCreateChannel).toHaveBeenCalledWith({
      name: "general",
      workingDirectory: null,
      agentUserIds: []
    });
  });

  it("filters available agents and includes selected agents in the create request", async () => {
    const onCreateChannel = vi.fn().mockResolvedValue(false);
    renderDialog({ onCreateChannel });

    const agentFilter = screen.getByLabelText("Agent name");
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
      workingDirectory: null,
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
    await fireEvent.input(screen.getByLabelText("Working directory (optional)"), { target: { value: "/workspace/swack" } });
    await rerender({ ...props, open: false });
    await rerender({ ...props, open: true });

    await waitFor(() => expect((screen.getByLabelText("Channel name") as HTMLInputElement).value).toBe(""));
    expect((screen.getByLabelText("Working directory (optional)") as HTMLInputElement).value).toBe("");
  });

  it("keeps entered fields available after a safe create error", async () => {
    const onCreateChannel = vi.fn().mockResolvedValue(false);
    const { props, rerender } = renderDialog({ onCreateChannel });

    await fireEvent.input(screen.getByLabelText("Channel name"), { target: { value: "architecture" } });
    await fireEvent.input(screen.getByLabelText("Working directory (optional)"), { target: { value: "/workspace/swack" } });
    await fireEvent.click(screen.getByRole("button", { name: "Create channel" }));
    await rerender({
      ...props,
      createChannelError: { code: "validation", message: "The channel name is invalid." }
    });

    expect(screen.getByRole("alert").textContent).toBe("The channel name is invalid.");
    expect((screen.getByLabelText("Channel name") as HTMLInputElement).value).toBe("architecture");
    expect((screen.getByLabelText("Working directory (optional)") as HTMLInputElement).value).toBe("/workspace/swack");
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
