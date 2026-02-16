import { Link } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { ChevronRight } from "lucide-react";
import { TeamAvatar } from "./team-avatar";
import type { Team } from "@/types";

interface TeamCardProps {
  team: Team;
}

export function TeamCard({ team }: TeamCardProps) {
  const { t } = useTranslation();

  return (
    <Link
      to="/teams/$id"
      params={{ id: team.id }}
      className="group relative w-full text-left block"
    >
      {/* Hover background */}
      <div
        className="absolute inset-x-2 inset-y-0.5 rounded-md transition-colors duration-150 bg-transparent group-hover:bg-foreground/5"
      />

      {/* Content */}
      <div className="relative flex items-center gap-3 px-4 py-3">
        <TeamAvatar name={team.name} />

        <div className="flex flex-col gap-0.5 min-w-0 flex-1">
          <span className="text-sm font-medium truncate">{team.name}</span>
          <span className="text-xs text-muted-foreground">
            {t("{{count}} member", { count: team.memberCount })}
          </span>
        </div>

        <ChevronRight className="size-4 text-foreground/30" />
      </div>
    </Link>
  );
}
