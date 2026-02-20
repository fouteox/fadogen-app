import { cn } from "@/lib/utils";
import { getTeamColorForName, getInitials } from "@/lib/avatar-utils";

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
  const colorClass = getTeamColorForName(name);

  return (
    <div
      className={cn(
        "flex shrink-0 items-center justify-center rounded-lg",
        "bg-linear-to-br text-white font-semibold shadow-sm",
        sizeClasses[size],
        colorClass,
      )}
    >
      {initials}
    </div>
  );
}
