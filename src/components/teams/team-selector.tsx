import { Link } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { ChevronDown, Check, Settings } from "lucide-react";
import { useTeamsList, useCurrentTeam, useSelectTeam } from "@/hooks/queries/use-teams";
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
  const { teams, isLoading } = useTeamsList();
  const currentTeam = useCurrentTeam();
  const selectTeam = useSelectTeam();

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
        disabled={selectTeam.isPending}
        className={cn(
          "flex w-full items-center gap-2.5 rounded-lg px-2 py-2",
          "hover:bg-sidebar-accent transition-colors outline-none focus-visible:ring-2 focus-visible:ring-sidebar-ring",
        )}
      >
        <TeamAvatar size="sm" name={currentTeam.name} />
        <span className="flex-1 truncate text-sm font-medium text-left">{currentTeam.name}</span>
        <ChevronDown className="size-4 text-muted-foreground shrink-0" />
      </DropdownMenuTrigger>

      <DropdownMenuContent align="start" className="min-w-full">
        {teams.map((team) => (
          <DropdownMenuItem
            key={team.id}
            aria-current={team.id === currentTeam.id ? "true" : undefined}
            onClick={() => selectTeam.mutate(team.id)}
            className="gap-2.5"
          >
            <TeamAvatar size="sm" name={team.name} />
            <span className="flex-1 truncate">{team.name}</span>
            {team.id === currentTeam.id && <Check className="size-4 text-foreground shrink-0" />}
          </DropdownMenuItem>
        ))}

        <DropdownMenuSeparator />

        <DropdownMenuItem render={<Link to="/teams" />}>
          <Settings className="size-4" />
          <span>{t("Manage teams")}</span>
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
