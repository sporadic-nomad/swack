import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import DeleteAgentDialog from "./DeleteAgentDialog.svelte";

afterEach(cleanup);

const agentUser = {
  id: "agent-1",
  display_name: "Luna",
  provider: "codex" as const,
  model: "gpt-5.6-luna",
  instructions: "Review changes.",
  created_at: "2026-07-20T00:00:00Z"
};

function renderDialog(overrides: Partial<{
  open: boolean;
  isDeletingAgent: boolean;
  onClose: () => void;
  onDeleteAgent: (agentUserId: string) => Promise<boolean>;
  onDialogDiagnostic: () => void;
}> = {}) {
  const props = {
    open: true,
    agentUser,
    error: null,
    isDeletingAgent: false,
    onClose: vi.fn(),
    onDeleteAgent: vi.fn().mockResolvedValue(true),
    onDialogDiagnostic: vi.fn(),
    ...overrides
  };

  return { props, ...render(DeleteAgentDialog, { props }) };
}

describe("DeleteAgentDialog", () => {
  it("explains that deletion interrupts active turns", () => {
    renderDialog();

    expect(screen.getByText("This cannot be undone. Deleting the agent interrupts any active turns.")).toBeTruthy();
  });

  it("requires explicit confirmation for the bound agent", async () => {
    const onDeleteAgent = vi.fn().mockResolvedValue(true);
    const onClose = vi.fn();
    renderDialog({ onDeleteAgent, onClose });

    await fireEvent.click(screen.getByRole("button", { name: "Delete agent" }));

    expect(onDeleteAgent).toHaveBeenCalledWith("agent-1");
    expect(onClose).toHaveBeenCalled();
  });

  it("prevents Escape dismissal while deletion is in flight", () => {
    const onClose = vi.fn();
    renderDialog({ isDeletingAgent: true, onClose });

    const cancel = new Event("cancel", { cancelable: true });
    screen.getByRole("dialog").dispatchEvent(cancel);

    expect(screen.getByRole("status", { name: "Deleting agent" })).toBeTruthy();
    expect(cancel.defaultPrevented).toBe(true);
    expect(onClose).not.toHaveBeenCalled();
  });
});
