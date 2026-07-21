import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import CreateAgentDialog from "./CreateAgentDialog.svelte";

afterEach(cleanup);

type DialogProps = {
  open: boolean;
  codexAvailable: boolean;
  createAgentError: { code: "validation"; message: string } | null;
  isCreatingAgent: boolean;
  onClose: () => void;
  onCreateAgent: (details: { displayName: string; model: string; roleSummary: string; instructions: string }) => Promise<boolean>;
  onClearCreateAgentError: () => void;
};

function renderDialog(overrides: Partial<DialogProps> = {}) {
  const props: DialogProps = {
    open: true,
    codexAvailable: true,
    createAgentError: null,
    isCreatingAgent: false,
    onClose: vi.fn(),
    onCreateAgent: vi.fn().mockResolvedValue(true),
    onClearCreateAgentError: vi.fn(),
    ...overrides
  };

  return { props, ...render(CreateAgentDialog, { props }) };
}

describe("CreateAgentDialog", () => {
  it("offers only persisted model slugs and defaults to terra", () => {
    renderDialog();

    const model = screen.getByLabelText("Model") as HTMLSelectElement;
    expect([...model.options].map((option) => option.value)).toEqual([
      "gpt-5.6-luna",
      "gpt-5.6-terra",
      "gpt-5.6-sol"
    ]);
    expect(model.value).toBe("gpt-5.6-terra");
  });

  it("advises when Codex is unavailable without disabling persona creation", () => {
    renderDialog({ codexAvailable: false });

    expect(screen.getByText("Codex is unavailable. You can still create an agent persona.")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Create agent" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("loads a selected instructions file into the private instructions field", async () => {
    const onClearCreateAgentError = vi.fn();
    const { container } = renderDialog({ onClearCreateAgentError });
    const fileInput = container.querySelector<HTMLInputElement>("#create-agent-instructions-file");
    const fileInputClick = vi.spyOn(fileInput!, "click");
    const instructionsFile = new File(["Review every change."], "reviewer.md", { type: "text/markdown" });
    Object.defineProperty(instructionsFile, "text", { value: vi.fn().mockResolvedValue("Review every change.") });

    await fireEvent.click(screen.getByRole("button", { name: "Load instructions from file" }));
    expect(fileInputClick).toHaveBeenCalledTimes(1);

    await fireEvent.change(fileInput!, { target: { files: [instructionsFile] } });

    await waitFor(() => expect((screen.getByLabelText("Persona instructions") as HTMLTextAreaElement).value).toBe("Review every change."));
    expect(onClearCreateAgentError).toHaveBeenCalledTimes(1);
  });

  it("resets fields and restores terra after close and reopen", async () => {
    const { props, rerender } = renderDialog();
    const name = screen.getByLabelText("Display name") as HTMLInputElement;
    const model = screen.getByLabelText("Model") as HTMLSelectElement;
    const roleSummary = screen.getByLabelText("Public role summary") as HTMLInputElement;
    const instructions = screen.getByLabelText("Persona instructions") as HTMLTextAreaElement;

    await fireEvent.input(name, { target: { value: "Review agent" } });
    await fireEvent.change(model, { target: { value: "gpt-5.6-sol" } });
    await fireEvent.input(roleSummary, { target: { value: "Code reviewer" } });
    await fireEvent.input(instructions, { target: { value: "Review every change." } });
    await rerender({ ...props, open: false });
    await rerender({ ...props, open: true });

    await waitFor(() => expect((screen.getByLabelText("Display name") as HTMLInputElement).value).toBe(""));
    expect((screen.getByLabelText("Model") as HTMLSelectElement).value).toBe("gpt-5.6-terra");
    expect((screen.getByLabelText("Public role summary") as HTMLInputElement).value).toBe("");
    expect((screen.getByLabelText("Persona instructions") as HTMLTextAreaElement).value).toBe("");
  });

  it("keeps entered fields available after a safe create error", async () => {
    const onCreateAgent = vi.fn().mockResolvedValue(false);
    const { props, rerender } = renderDialog({ onCreateAgent });
    const name = screen.getByLabelText("Display name") as HTMLInputElement;
    const roleSummary = screen.getByLabelText("Public role summary") as HTMLInputElement;
    const instructions = screen.getByLabelText("Persona instructions") as HTMLTextAreaElement;

    await fireEvent.input(name, { target: { value: "Review agent" } });
    await fireEvent.input(roleSummary, { target: { value: "Code reviewer" } });
    await fireEvent.input(instructions, { target: { value: "Review every change." } });
    await fireEvent.click(screen.getByRole("button", { name: "Create agent" }));

    expect(onCreateAgent).toHaveBeenCalledWith({
      displayName: "Review agent",
      model: "gpt-5.6-terra",
      roleSummary: "Code reviewer",
      instructions: "Review every change."
    });
    await rerender({
      ...props,
      createAgentError: { code: "validation", message: "The agent user model is invalid." }
    });

    expect(screen.getByRole("alert").textContent).toBe("The agent user model is invalid.");
    expect((screen.getByLabelText("Display name") as HTMLInputElement).value).toBe("Review agent");
    expect((screen.getByLabelText("Persona instructions") as HTMLTextAreaElement).value).toBe("Review every change.");
  });

  it("shows a spinner and prevents close or Escape dismissal while saving", () => {
    const onClose = vi.fn();
    renderDialog({ isCreatingAgent: true, onClose });

    const dialog = screen.getByRole("dialog");
    const cancel = new Event("cancel", { cancelable: true });
    dialog.dispatchEvent(cancel);

    expect(screen.getByRole("status", { name: "Creating agent" })).toBeTruthy();
    expect(cancel.defaultPrevented).toBe(true);
    expect(onClose).not.toHaveBeenCalled();
  });
});
