import { describe, expect, it } from "vitest";
import { assignAgentAvatarColors } from "./chat-ui";

describe("assignAgentAvatarColors", () => {
  it("gives new agents distinct palette colours while colours remain available", () => {
    const colors = assignAgentAvatarColors(["agent-luna", "agent-terra", "agent-sol"]);

    expect(new Set(Object.values(colors)).size).toBe(3);
  });

  it("preserves saved colours and gives a new agent one not used by active agents", () => {
    const colors = assignAgentAvatarColors(
      ["agent-luna", "agent-terra", "agent-sol"],
      { "agent-luna": "#f2b25f", "agent-terra": "#a77af4" }
    );

    expect(colors["agent-luna"]).toBe("#f2b25f");
    expect(colors["agent-terra"]).toBe("#a77af4");
    expect(colors["agent-sol"]).not.toBe("#f2b25f");
    expect(colors["agent-sol"]).not.toBe("#a77af4");
  });

  it("reuses the least-used colour only after the palette is exhausted", () => {
    const colors = assignAgentAvatarColors([
      "agent-1",
      "agent-2",
      "agent-3",
      "agent-4",
      "agent-5",
      "agent-6",
      "agent-7"
    ]);
    const counts = Object.values(colors).reduce<Record<string, number>>((result, color) => {
      result[color] = (result[color] ?? 0) + 1;
      return result;
    }, {});

    expect(Object.keys(counts)).toHaveLength(6);
    expect(Math.max(...Object.values(counts))).toBe(2);
  });
});
