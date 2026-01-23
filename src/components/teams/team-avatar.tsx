import { cn } from "@/lib/utils";

const GRADIENT_COLORS = [
  "from-blue-500 to-blue-600",
  "from-violet-500 to-violet-600",
  "from-emerald-500 to-emerald-600",
  "from-amber-500 to-amber-600",
  "from-rose-500 to-rose-600",
  "from-cyan-500 to-cyan-600",
  "from-indigo-500 to-indigo-600",
  "from-fuchsia-500 to-fuchsia-600",
];

export function getColorForName(name: string): string {
  let hash = 0;
  for (let i = 0; i < name.length; i++) {
    hash = name.charCodeAt(i) + ((hash << 5) - hash);
  }
  return GRADIENT_COLORS[Math.abs(hash) % GRADIENT_COLORS.length];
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

type AvatarSize = "sm" | "md" | "lg";

const sizeClasses: Record<AvatarSize, string> = {
  sm: "size-8 text-xs",
  md: "size-10 text-sm",
  lg: "size-14 text-lg rounded-xl",
};

interface TeamAvatarProps {
  name: string;
  size?: AvatarSize;
}

export function TeamAvatar({ name, size = "md" }: TeamAvatarProps) {
  const initials = getInitials(name);
  const colorClass = getColorForName(name);

  return (
    <div
      className={cn(
        "flex shrink-0 items-center justify-center rounded-lg",
        "bg-linear-to-br text-white font-semibold shadow-sm",
        sizeClasses[size],
        colorClass
      )}
    >
      {initials}
    </div>
  );
}
