import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import DirectMessageDialog from "./DirectMessageDialog.svelte";

const agentUser = {
  id: "agent-terra",
  display_name: "Terra",
  provider: "codex" as const,
  model: "gpt-5.6-terra",
  instructions: "Implement carefully.",
  created_at: "2026-07-20T00:00:00Z"
};

afterEach(cleanup);

describe("DirectMessageDialog", () => {
  it("creates a direct message without requiring a Codex working context", async () => {
    const onCreateDirectMessage = vi.fn().mockResolvedValue(true);
    render(DirectMessageDialog, {
      props: {
        open: true,
        agentUser,
        codexAvailable: true,
        error: null,
        isCreating: false,
        onClose: vi.fn(),
        onCreateDirectMessage,
        onClearError: vi.fn()
      }
    });

    await fireEvent.click(screen.getByRole("button", { name: "Start direct message" }));

    expect(onCreateDirectMessage).toHaveBeenCalledWith({
      agentUserId: "agent-terra",
      workingDirectory: null
    });
  });

  it("includes an optional working context when provided", async () => {
    const onCreateDirectMessage = vi.fn().mockResolvedValue(true);
    render(DirectMessageDialog, {
      props: {
        open: true,
        agentUser,
        codexAvailable: true,
        error: null,
        isCreating: false,
        onClose: vi.fn(),
        onCreateDirectMessage,
        onClearError: vi.fn()
      }
    });

    await fireEvent.input(screen.getByLabelText("Working directory (optional)"), {
      target: { value: " /projects/swack " }
    });
    await fireEvent.click(screen.getByRole("button", { name: "Start direct message" }));

    expect(onCreateDirectMessage).toHaveBeenCalledWith({
      agentUserId: "agent-terra",
      workingDirectory: "/projects/swack"
    });
  });

  it("keeps direct-message creation unavailable until Codex is ready", () => {
    render(DirectMessageDialog, {
      props: {
        open: true,
        agentUser,
        codexAvailable: false,
        error: null,
        isCreating: false,
        onClose: vi.fn(),
        onCreateDirectMessage: vi.fn(),
        onClearError: vi.fn()
      }
    });

    expect(screen.getByText("Codex is unavailable. Recheck it before starting a direct message.")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Start direct message" }) as HTMLButtonElement).disabled).toBe(true);
  });
});
