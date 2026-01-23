import { Link } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { ChevronDown, Check, Settings } from "lucide-react";
import { useTeamsStore } from "@/stores/teams";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Skeleton } from "@/components/ui/skeleton";
import { cn } from "@/lib/utils";
import { TeamAvatar } from "./team-avatar";

export function TeamSelector() {
  const { t } = useTranslation();
  const teams = useTeamsStore((s) => s.teams);
  const currentTeamId = useTeamsStore((s) => s.currentTeamId);
  const isLoading = useTeamsStore((s) => s.isLoading);
  const selectTeam = useTeamsStore((s) => s.selectTeam);

  const currentTeam = teams.find((t) => t.id === currentTeamId);

  if (isLoading) {
    return (
      <div className="flex items-center gap-2.5 px-2 py-2">
        <Skeleton className="size-8 rounded-lg" />
        <Skeleton className="h-4 flex-1" />
      </div>
    );
  }

  if (!currentTeam) return null;

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        className={cn(
          "flex w-full items-center gap-2.5 rounded-lg px-2 py-2",
          "hover:bg-sidebar-accent transition-colors outline-none"
        )}
      >
        <TeamAvatar size="sm" name={currentTeam.name} />
        <span className="flex-1 truncate text-sm font-medium text-left">
          {currentTeam.name}
        </span>
        <ChevronDown className="size-4 text-muted-foreground shrink-0" />
      </DropdownMenuTrigger>

      <DropdownMenuContent align="start" className="min-w-full">
        {teams.map((team) => (
          <DropdownMenuItem
            key={team.id}
            onClick={() => selectTeam(team.id)}
            className="gap-2.5"
          >
            <TeamAvatar size="sm" name={team.name} />
            <span className="flex-1 truncate">{team.name}</span>
            {team.id === currentTeamId && (
              <Check className="size-4 text-foreground shrink-0" />
            )}
          </DropdownMenuItem>
        ))}

        <DropdownMenuSeparator />

        <DropdownMenuItem render={<Link to={"/teams" as "/"} />}>
          <Settings className="size-4" />
          <span>{t("Manage teams")}</span>
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
