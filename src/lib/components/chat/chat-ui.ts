const avatarColors = ["#f2b25f", "#a77af4", "#f3847e", "#70b6c4", "#dc82aa", "#89a971"];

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

export function colorFor(identity: string): string {
  // IDs, rather than array position, keep colors stable as membership changes.
  let hash = 0;
  for (const character of identity) hash = (hash * 31 + character.charCodeAt(0)) | 0;
  return avatarColors[Math.abs(hash) % avatarColors.length];
}

export function formatTime(timestamp: string): string {
  const parsed = new Date(timestamp);
  if (Number.isNaN(parsed.getTime())) return "";
  return new Intl.DateTimeFormat("en", { hour: "numeric", minute: "2-digit" }).format(parsed);
}
