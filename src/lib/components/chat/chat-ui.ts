const avatarColors = ["#f2b25f", "#a77af4", "#f3847e", "#70b6c4", "#dc82aa", "#89a971"];

/** Device-local CSS colours assigned to public agent identities. */
export type AgentAvatarColors = Record<string, string>;

/**
 * Retains existing assignments and gives each active agent an unused palette
 * colour where possible. Once every colour is in use, the least-used colour is
 * chosen so a larger workspace remains visually balanced.
 */
export function assignAgentAvatarColors(
  agentIds: readonly string[],
  savedColors: AgentAvatarColors = {}
): AgentAvatarColors {
  const activeAgentIds = [...new Set(agentIds)];
  const assignments: AgentAvatarColors = { ...savedColors };
  const colorCounts = new Map(avatarColors.map((color) => [color, 0]));

  for (const agentId of activeAgentIds) {
    const savedColor = assignments[agentId];
    if (!savedColor || !colorCounts.has(savedColor)) continue;
    colorCounts.set(savedColor, (colorCounts.get(savedColor) ?? 0) + 1);
  }

  for (const agentId of activeAgentIds) {
    if (colorCounts.has(assignments[agentId])) continue;

    const preferredColor = hashedColorFor(agentId);
    const unusedColor = [preferredColor, ...avatarColors].find(
      (color) => colorCounts.get(color) === 0
    );
    const lowestUseCount = Math.min(...colorCounts.values());
    const assignedColor = unusedColor ?? [preferredColor, ...avatarColors].find(
      (color) => colorCounts.get(color) === lowestUseCount
    ) ?? preferredColor;

    assignments[agentId] = assignedColor;
    colorCounts.set(assignedColor, (colorCounts.get(assignedColor) ?? 0) + 1);
  }

  return assignments;
}

/** Deterministic avatar labels keep agent identity recognizable across panels. */
export function initials(name: string): string {
  return name
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0])
    .join("")
    .toUpperCase() || "AI";
}

export function colorFor(identity: string, agentAvatarColors: AgentAvatarColors = {}): string {
  return agentAvatarColors[identity] ?? hashedColorFor(identity);
}

function hashedColorFor(identity: string): string {
  // This fallback keeps non-agent UI identities and old local records stable.
  let hash = 0;
  for (const character of identity) hash = (hash * 31 + character.charCodeAt(0)) | 0;
  return avatarColors[Math.abs(hash) % avatarColors.length];
}

export function formatTime(timestamp: string): string {
  const parsed = new Date(timestamp);
  if (Number.isNaN(parsed.getTime())) return "";
  return new Intl.DateTimeFormat("en", { hour: "numeric", minute: "2-digit" }).format(parsed);
}

export function formatDateDivider(timestamp: string): string {
  const parsed = new Date(timestamp);
  if (Number.isNaN(parsed.getTime())) return "";

  const weekday = new Intl.DateTimeFormat("en", { weekday: "long" }).format(parsed);
  const month = new Intl.DateTimeFormat("en", { month: "long" }).format(parsed);
  const day = parsed.getDate();

  return `${weekday}, ${month} ${day}${ordinalSuffix(day)}`;
}

function ordinalSuffix(day: number): string {
  const lastTwoDigits = day % 100;
  if (lastTwoDigits >= 11 && lastTwoDigits <= 13) return "th";

  switch (day % 10) {
    case 1:
      return "st";
    case 2:
      return "nd";
    case 3:
      return "rd";
    default:
      return "th";
  }
}
