import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChannelMemberSummary } from "$lib/tauri-client";
import MessageComposer from "./MessageComposer.svelte";

const activeMembers: ChannelMemberSummary[] = [{
  member: { channel_id: "channel-1", agent_user_id: "agent-two", joined_at: "2026-07-20T00:00:00Z" },
  agent_user: { id: "agent-two", display_name: "Manual agent two", provider: "codex", model: "gpt-5.6-terra", role_summary: "General agent" },
  agent_session_id: "session-two",
  session_status: "idle" as const
}];

function props(overrides = {}) {
  return {
    activeChannelName: "general",
    activeMembers,
    isDirectMessage: false,
    directMessageAgentUserId: null,
    canDispatch: true,
    codexAvailable: true,
    onSend: vi.fn().mockResolvedValue(true),
    ...overrides
  };
}

async function enterDraft(text: string) {
  const textarea = screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Message general" });
  textarea.value = text;
  textarea.setSelectionRange(text.length, text.length);
  await fireEvent.input(textarea);
  return textarea;
}

describe("MessageComposer", () => {
  afterEach(cleanup);

  it("finishes a selected mention without showing an empty suggestion menu", async () => {
    render(MessageComposer, { props: props() });
    const textarea = await enterDraft("@Manual");

    expect(screen.getByRole("button", { name: /Manual agent two/i })).toBeTruthy();

    await fireEvent.keyDown(textarea, { key: "Tab" });

    expect(textarea.value).toBe("@Manual agent two ");
    expect(screen.queryByText("No invited agent matches @Manual agent two .")).toBeNull();
    expect(document.querySelector(".mention-token")?.textContent).toBe("@Manual agent two");
  });

  it("sends only IDs retained from explicitly selected address suggestions", async () => {
    const onSend = vi.fn().mockResolvedValue(false);
    render(MessageComposer, { props: props({ onSend }) });
    const textarea = await enterDraft("Please review this, @Manual");

    await fireEvent.keyDown(textarea, { key: "Tab" });
    textarea.value = "Please review this, @Manual agent two thanks.";
    textarea.setSelectionRange(textarea.value.length, textarea.value.length);
    await fireEvent.input(textarea);

    await fireEvent.keyDown(textarea, { key: "Enter" });

    expect(onSend).toHaveBeenCalledWith("Please review this, @Manual agent two thanks.", ["agent-two"]);
  });

  it("inserts a mention from the composer toolbar", async () => {
    render(MessageComposer, { props: props() });
    const textarea = screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Message general" });

    await fireEvent.click(screen.getByRole("button", { name: "Mention an invited agent" }));

    expect(textarea.value).toBe("@");
    expect(screen.getByRole("button", { name: /Manual agent two/i })).toBeTruthy();
  });

  it("adds an emoji from the composer picker", async () => {
    render(MessageComposer, { props: props() });
    const textarea = screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Message general" });

    await fireEvent.click(screen.getByRole("button", { name: "Choose an emoji" }));
    await fireEvent.click(screen.getByRole("button", { name: "Add 👍 to message" }));

    expect(textarea.value).toBe("👍");
    expect(screen.queryByRole("dialog", { name: "Choose an emoji" })).toBeNull();
  });

  it("wraps a selected draft range when a formatting toolbar action is used", async () => {
    render(MessageComposer, { props: props() });
    const textarea = await enterDraft("Review this");
    textarea.setSelectionRange(0, 6);
    await fireEvent.select(textarea);

    await fireEvent.click(screen.getByRole("button", { name: "Bold" }));

    expect(textarea.value).toBe("**Review** this");
    expect(screen.getByRole("toolbar", { name: "Format message" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Bold" }).getAttribute("aria-pressed")).toBe("true");
  });

  it("formats typing from an empty selection and supports keyboard shortcuts", async () => {
    render(MessageComposer, { props: props() });
    const textarea = screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Message general" });
    textarea.setSelectionRange(0, 0);

    await fireEvent.keyDown(textarea, { key: "b", metaKey: true });

    expect(textarea.value).toBe("****");
    expect(textarea.selectionStart).toBe(2);
    expect(textarea.selectionEnd).toBe(2);
  });

  it("sends an empty address list for ordinary workspace activity", async () => {
    const onSend = vi.fn().mockResolvedValue(false);
    render(MessageComposer, { props: props({ onSend }) });
    const textarea = await enterDraft("Please review this without a required reply.");

    await fireEvent.keyDown(textarea, { key: "Enter" });

    expect(onSend).toHaveBeenCalledWith("Please review this without a required reply.", []);
  });

  it("does not infer an address from a manually typed ambiguous display name", async () => {
    const onSend = vi.fn().mockResolvedValue(false);
    const ambiguousMember: ChannelMemberSummary = {
      ...activeMembers[0],
      member: { ...activeMembers[0].member, agent_user_id: "agent-three" },
      agent_user: { ...activeMembers[0].agent_user, id: "agent-three" },
      agent_session_id: "session-three"
    };
    render(MessageComposer, { props: props({ onSend, activeMembers: [...activeMembers, ambiguousMember] }) });
    await enterDraft("Please review this, @Manual agent two.");

    await fireEvent.click(screen.getByRole("button", { name: "Send message" }));

    expect(onSend).toHaveBeenCalledWith("Please review this, @Manual agent two.", []);
  });

  it("keeps direct-message addressing implicit and hides mention interaction", async () => {
    const onSend = vi.fn().mockResolvedValue(false);
    render(MessageComposer, {
      props: props({ isDirectMessage: true, directMessageAgentUserId: "agent-two", onSend })
    });
    const textarea = screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Message directly to general" });
    textarea.value = "@Manual agent two, please review this.";
    textarea.setSelectionRange(textarea.value.length, textarea.value.length);
    await fireEvent.input(textarea);

    expect(screen.queryByRole("listbox", { name: "Mention an invited agent" })).toBeNull();
    await fireEvent.keyDown(textarea, { key: "Enter" });

    expect(onSend).toHaveBeenCalledWith("@Manual agent two, please review this.", ["agent-two"]);
  });
});
