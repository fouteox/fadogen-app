import { useState } from "react";
import { Link } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import {
  ChevronRight,
  Globe,
  RefreshCw,
  AlertCircle,
  CheckCircle2,
  Clock,
} from "lucide-react";
import { cn } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { TeamAvatar } from "./team-avatar";
import { TEAM_SYNC_STATUS, type Team, type TeamSyncStatus } from "@/types";

interface TeamCardProps {
  team: Team;
  onSync?: () => void;
  isSyncing?: boolean;
}

export function TeamCard({ team, onSync, isSyncing }: TeamCardProps) {
  const { t } = useTranslation();
  const [isHovered, setIsHovered] = useState(false);
  const isSyncedTeam = team.syncUrl !== null;

  const handleSyncClick = (e: React.MouseEvent) => {
    e.preventDefault();
    e.stopPropagation();
    onSync?.();
  };

  return (
    <Link
      to="/teams/$id"
      params={{ id: team.id }}
      onMouseEnter={() => setIsHovered(true)}
      onMouseLeave={() => setIsHovered(false)}
      className="relative w-full text-left block"
    >
      {/* Hover background */}
      <div
        className={cn(
          "absolute inset-x-2 inset-y-0.5 rounded-md transition-colors duration-150",
          isHovered ? "bg-foreground/5" : "bg-transparent"
        )}
      />

      {/* Content */}
      <div className="relative flex items-center gap-3 px-4 py-3">
        <TeamAvatar name={team.name} />

        <div className="flex flex-col gap-0.5 min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <span className="text-sm font-medium truncate">{team.name}</span>
            {isSyncedTeam && (
              <>
                <Badge variant="outline" className="text-[10px] px-1.5 py-0">
                  <Globe className="size-2.5 mr-1" />
                  {t("Sync")}
                </Badge>
                {team.syncStatus && <SyncStatusBadge status={team.syncStatus} />}
              </>
            )}
          </div>
          <span className="text-xs text-muted-foreground">
            {t("{{count}} member", { count: team.memberCount })}
          </span>
        </div>

        {isSyncedTeam && onSync && (
          <button
            onClick={handleSyncClick}
            disabled={isSyncing}
            className={cn(
              "p-1.5 rounded-md transition-colors",
              "hover:bg-foreground/10",
              "disabled:opacity-50 disabled:cursor-not-allowed"
            )}
            title={t("Synchronize")}
          >
            <RefreshCw
              className={cn("size-4 text-muted-foreground", isSyncing && "animate-spin")}
            />
          </button>
        )}

        <ChevronRight className="size-4 text-foreground/30" />
      </div>
    </Link>
  );
}

function SyncStatusBadge({ status }: { status: TeamSyncStatus }) {
  const { t } = useTranslation();

  switch (status) {
    case TEAM_SYNC_STATUS.SYNCED:
      return (
        <Badge variant="secondary" className="text-[10px] px-1.5 py-0 text-emerald-600">
          <CheckCircle2 className="size-2.5 mr-1" />
          {t("Synced")}
        </Badge>
      );
    case TEAM_SYNC_STATUS.PENDING:
      return (
        <Badge variant="secondary" className="text-[10px] px-1.5 py-0 text-amber-600">
          <Clock className="size-2.5 mr-1" />
          {t("Pending")}
        </Badge>
      );
    case TEAM_SYNC_STATUS.ERROR:
      return (
        <Badge variant="secondary" className="text-[10px] px-1.5 py-0 text-destructive">
          <AlertCircle className="size-2.5 mr-1" />
          {t("Error")}
        </Badge>
      );
    default:
      return null;
  }
}
