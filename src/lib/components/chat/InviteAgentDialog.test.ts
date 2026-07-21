import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import InviteAgentDialog from "./InviteAgentDialog.svelte";

afterEach(cleanup);

function renderDialog() {
  const onInviteAgent = vi.fn().mockResolvedValue(true);
  render(InviteAgentDialog, {
    props: {
      open: true,
      codexAvailable: true,
      channel: {
        channel: {
          id: "channel-1",
          name: "general",
          working_directory: "/workspace",
          created_at: "2026-07-20T00:00:00Z",
          updated_at: "2026-07-20T00:00:00Z"
        },
        members: []
      },
      availableInvitees: [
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
      inviteError: null,
      isInvitingAgent: false,
      onClose: vi.fn(),
      onInviteAgent,
      onClearInviteError: vi.fn()
    }
  });

  return { onInviteAgent };
}

describe("InviteAgentDialog", () => {
  it("filters available agents by name and invites the selected agent to its channel", async () => {
    const { onInviteAgent } = renderDialog();
    const nameFilter = screen.getByLabelText("Agent name");

    expect(screen.getByRole("heading", { name: "Invite agent to #general" })).toBeTruthy();
    expect(nameFilter.getAttribute("aria-describedby")).toBe("channel-invite-name-hint");
    expect(screen.getByText("Start typing to filter available agents.")).toBeTruthy();
    await fireEvent.input(nameFilter, { target: { value: "LU" } });

    expect(screen.getByRole("button", { name: "Invite Luna" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Invite Terra" })).toBeNull();
    expect(screen.getByText("Review specialist")).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "Invite Luna" }));
    expect(onInviteAgent).toHaveBeenCalledWith("channel-1", "agent-luna");
  });
});
