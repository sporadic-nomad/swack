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
    isStoppingAgents: false,
    onSend: vi.fn().mockResolvedValue(true),
    onStopAgents: vi.fn().mockResolvedValue(true),
    ...overrides
  };
}

function setEditorSelection(editor: HTMLDivElement, start: number, end = start) {
  const pointForOffset = (offset: number): { node: Node; offset: number } => {
    const walker = document.createTreeWalker(editor, NodeFilter.SHOW_TEXT);
    let remaining = offset;
    let textNode = walker.nextNode();
    while (textNode) {
      const length = textNode.textContent?.length ?? 0;
      if (remaining <= length) return { node: textNode, offset: remaining };
      remaining -= length;
      textNode = walker.nextNode();
    }
    return { node: editor, offset: editor.childNodes.length };
  };
  const range = document.createRange();
  const startPoint = pointForOffset(start);
  const endPoint = pointForOffset(end);
  range.setStart(startPoint.node, startPoint.offset);
  range.setEnd(endPoint.node, endPoint.offset);
  const selection = document.getSelection();
  selection?.removeAllRanges();
  selection?.addRange(range);
}

async function enterDraft(text: string, label = "Message general") {
  const editor = screen.getByRole<HTMLDivElement>("textbox", { name: label });
  editor.replaceChildren(document.createTextNode(text));
  setEditorSelection(editor, text.length);
  await fireEvent.input(editor);
  return editor;
}

describe("MessageComposer", () => {
  afterEach(cleanup);

  it("finishes a selected mention without showing an empty suggestion menu", async () => {
    render(MessageComposer, { props: props() });
    const editor = await enterDraft("@Manual");

    expect(screen.getByRole("button", { name: /Manual agent two/i })).toBeTruthy();

    await fireEvent.keyDown(editor, { key: "Tab" });

    expect(editor.textContent).toBe("@Manual agent two ");
    expect(screen.queryByText("No invited agent matches @Manual agent two .")).toBeNull();
    expect(document.querySelector(".mention-token")?.textContent).toBe("@Manual agent two");
  });

  it("sends only IDs retained from explicitly selected address suggestions", async () => {
    const onSend = vi.fn().mockResolvedValue(false);
    render(MessageComposer, { props: props({ onSend }) });
    const editor = await enterDraft("Please review this, @Manual");

    await fireEvent.keyDown(editor, { key: "Tab" });
    editor.replaceChildren(document.createTextNode("Please review this, @Manual agent two thanks."));
    setEditorSelection(editor, editor.textContent?.length ?? 0);
    await fireEvent.input(editor);

    await fireEvent.keyDown(editor, { key: "Enter" });

    expect(onSend).toHaveBeenCalledWith("Please review this, @Manual agent two thanks.", ["agent-two"]);
  });

  it("inserts a mention from the composer toolbar", async () => {
    render(MessageComposer, { props: props() });
    const editor = screen.getByRole<HTMLDivElement>("textbox", { name: "Message general" });

    await fireEvent.click(screen.getByRole("button", { name: "Mention an invited agent" }));

    expect(editor.textContent).toBe("@");
    expect(screen.getByRole("button", { name: /Manual agent two/i })).toBeTruthy();
  });

  it("adds an emoji from the composer picker", async () => {
    render(MessageComposer, { props: props() });
    const editor = screen.getByRole<HTMLDivElement>("textbox", { name: "Message general" });

    await fireEvent.click(screen.getByRole("button", { name: "Choose an emoji" }));
    await fireEvent.click(screen.getByRole("button", { name: "Add 👍 to message" }));

    expect(editor.textContent).toBe("👍");
    expect(screen.queryByRole("dialog", { name: "Choose an emoji" })).toBeNull();
  });

  it("interrupts the currently active agent replies", async () => {
    const onStopAgents = vi.fn().mockResolvedValue(true);
    render(MessageComposer, { props: props({ onStopAgents }) });

    await fireEvent.click(screen.getByRole("button", { name: "Stop agents" }));

    expect(onStopAgents).toHaveBeenCalledOnce();
  });

  it("renders a selected draft range as rich text while sending portable markers", async () => {
    const onSend = vi.fn().mockResolvedValue(false);
    render(MessageComposer, { props: props({ onSend }) });
    const editor = await enterDraft("Review this");
    setEditorSelection(editor, 0, 6);

    await fireEvent.click(screen.getByRole("button", { name: "Bold" }));

    expect(editor.textContent).toBe("Review this");
    expect(editor.querySelector("strong")?.textContent).toBe("Review");
    expect(screen.getByRole("toolbar", { name: "Format message" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Bold" }).getAttribute("aria-pressed")).toBe("true");

    await fireEvent.click(screen.getByRole("button", { name: "Send message" }));

    expect(onSend).toHaveBeenCalledWith("**Review** this", []);
  });

  it("formats typing from an empty selection and supports keyboard shortcuts", async () => {
    render(MessageComposer, { props: props() });
    const editor = screen.getByRole<HTMLDivElement>("textbox", { name: "Message general" });
    setEditorSelection(editor, 0);

    await fireEvent.keyDown(editor, { key: "b", metaKey: true });

    expect(editor.querySelector("strong")?.textContent).toBe("\u200B");
    expect(document.getSelection()?.anchorNode).toBe(editor.querySelector("strong")?.firstChild);
  });

  it("removes an address when formatting changes the selected mention", async () => {
    const onSend = vi.fn().mockResolvedValue(false);
    render(MessageComposer, { props: props({ onSend }) });
    const editor = await enterDraft("@Manual");

    await fireEvent.keyDown(editor, { key: "Tab" });
    setEditorSelection(editor, 0, "@Manual agent two".length);
    await fireEvent.click(screen.getByRole("button", { name: "Bold" }));
    await fireEvent.click(screen.getByRole("button", { name: "Send message" }));

    expect(onSend.mock.calls[0]?.[1]).toEqual([]);
  });

  it("sends an empty address list for ordinary workspace activity", async () => {
    const onSend = vi.fn().mockResolvedValue(false);
    render(MessageComposer, { props: props({ onSend }) });
    const editor = await enterDraft("Please review this without a required reply.");

    await fireEvent.keyDown(editor, { key: "Enter" });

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
    const editor = await enterDraft("@Manual agent two, please review this.", "Message directly to general");

    expect(screen.queryByRole("listbox", { name: "Mention an invited agent" })).toBeNull();
    await fireEvent.keyDown(editor, { key: "Enter" });

    expect(onSend).toHaveBeenCalledWith("@Manual agent two, please review this.", ["agent-two"]);
  });
});
