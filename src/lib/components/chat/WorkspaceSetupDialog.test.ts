import { render, screen } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";
import type { ComponentProps } from "svelte";
import WorkspaceSetupDialog from "./WorkspaceSetupDialog.svelte";

type Assert<T extends true> = T;

type ExtractedCreationProp =
  | "createAgentError"
  | "isCreatingAgent"
  | "onCreateAgent"
  | "onClearCreateAgentError"
  | "createChannelError"
  | "isCreatingChannel"
  | "onCreateChannel"
  | "onClearCreateChannelError";

// `keyof` includes optional properties, so this contract cannot be satisfied
// until every extracted creation prop and callback is removed from the component.
type ExtractedCreationPropsAreAbsent = Assert<
  Extract<ExtractedCreationProp, keyof ComponentProps<typeof WorkspaceSetupDialog>> extends never
    ? true
    : false
>;

describe("WorkspaceSetupDialog", () => {
  it("retains invitation controls after agent and channel creation controls are extracted", () => {
    // This exact component contract omits every extracted creation prop/callback.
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
      inviteError: null,
      isInvitingAgent: false,
      onClose: vi.fn(),
      onInviteAgent: vi.fn().mockResolvedValue(true),
      onClearInviteError: vi.fn()
    };
    render(WorkspaceSetupDialog, { props });

    expect(screen.queryByRole("heading", { name: "Create immutable agent user" })).toBeNull();
    expect(screen.queryByLabelText("Display name")).toBeNull();
    expect(screen.queryByLabelText("Model")).toBeNull();
    expect(screen.queryByLabelText("Persona instructions")).toBeNull();
    expect(screen.queryByRole("heading", { name: "Create channel" })).toBeNull();
    expect(screen.queryByLabelText("Channel name")).toBeNull();
    expect(screen.queryByLabelText("Working directory")).toBeNull();
    expect(screen.getByRole("heading", { name: "Invite agent to #general" })).toBeTruthy();
    expect(screen.getByLabelText("Existing agent user")).toBeTruthy();
  });
});
