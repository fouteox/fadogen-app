const TEAM_GRADIENT_COLORS = [
  "from-blue-500 to-blue-600",
  "from-violet-500 to-violet-600",
  "from-emerald-500 to-emerald-600",
  "from-amber-500 to-amber-600",
  "from-rose-500 to-rose-600",
  "from-cyan-500 to-cyan-600",
  "from-indigo-500 to-indigo-600",
  "from-fuchsia-500 to-fuchsia-600",
];

const MEMBER_GRADIENT_COLORS = [
  "from-slate-500 to-slate-600",
  "from-zinc-500 to-zinc-600",
  "from-neutral-500 to-neutral-600",
  "from-stone-500 to-stone-600",
];

function hashString(str: string): number {
  let hash = 0;
  for (let i = 0; i < str.length; i++) {
    hash = str.charCodeAt(i) + ((hash << 5) - hash);
  }
  return hash;
}

export function getTeamColorForName(name: string): string {
  return TEAM_GRADIENT_COLORS[Math.abs(hashString(name)) % TEAM_GRADIENT_COLORS.length];
}

export function getMemberColorForKey(publicKey: string): string {
  return MEMBER_GRADIENT_COLORS[Math.abs(hashString(publicKey)) % MEMBER_GRADIENT_COLORS.length];
}

export function getInitials(name: string): string {
  return name
    .split(" ")
    .map((word) => word[0])
    .filter(Boolean)
    .join("")
    .toUpperCase()
    .slice(0, 2);
}

const MEMBER_KEY_PREFIX = "age1pq1";

/** Two characters of a member's key, read past the prefix every key shares. */
export function getKeyInitials(publicKey: string): string {
  const data = publicKey.startsWith(MEMBER_KEY_PREFIX)
    ? publicKey.slice(MEMBER_KEY_PREFIX.length)
    : publicKey;
  return data.slice(0, 2).toUpperCase();
}
