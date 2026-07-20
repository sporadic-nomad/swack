import { render, screen } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";
import type { ComponentProps } from "svelte";
import WorkspaceSetupDialog from "./WorkspaceSetupDialog.svelte";

type Assert<T extends true> = T;

type ExtractedAgentProp =
  | "createAgentError"
  | "isCreatingAgent"
  | "onCreateAgent"
  | "onClearCreateAgentError";

// `keyof` includes optional properties, so this contract cannot be satisfied
// until every agent-creation prop and callback is removed from the component.
type ExtractedAgentPropsAreAbsent = Assert<
  Extract<ExtractedAgentProp, keyof ComponentProps<typeof WorkspaceSetupDialog>> extends never
    ? true
    : false
>;

describe("WorkspaceSetupDialog", () => {
  it("retains channel and invitation controls after agent creation controls are extracted", () => {
    // This exact component contract omits every extracted agent prop/callback.
    const props: ComponentProps<typeof WorkspaceSetupDialog> = {
      open: true,
      codexAvailable: true,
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
      availableInvitees: [],
      createChannelError: null,
      inviteError: null,
      isCreatingChannel: false,
      isInvitingAgent: false,
      onClose: vi.fn(),
      onCreateChannel: vi.fn().mockResolvedValue(true),
      onInviteAgent: vi.fn().mockResolvedValue(true),
      onClearCreateChannelError: vi.fn(),
      onClearInviteError: vi.fn()
    };
    render(WorkspaceSetupDialog, { props });

    expect(screen.queryByRole("heading", { name: "Create immutable agent user" })).toBeNull();
    expect(screen.queryByLabelText("Display name")).toBeNull();
    expect(screen.queryByLabelText("Model")).toBeNull();
    expect(screen.queryByLabelText("Persona instructions")).toBeNull();
    expect(screen.getByRole("heading", { name: "Create channel" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Create channel" })).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Invite agent to #general" })).toBeTruthy();
    expect(screen.getByLabelText("Existing agent user")).toBeTruthy();
  });
});
