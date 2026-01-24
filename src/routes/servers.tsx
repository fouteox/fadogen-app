import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Server, Info } from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
import { Badge } from "@/components/ui/badge";
import {
  Empty,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  EmptyDescription,
} from "@/components/ui/empty";
import { useCurrentTeamStore } from "@/stores/current-team";
import { useTeamsStore } from "@/stores/teams";

export const Route = createFileRoute("/servers")({
  component: ServersPage,
});

function ServersPage() {
  const { t } = useTranslation();
  const team = useCurrentTeamStore((s) => s.team);
  const currentTeamId = useTeamsStore((s) => s.currentTeamId);
  const isLoading = useCurrentTeamStore((s) => s.isLoading);

  if (!currentTeamId) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title={t("Servers")} />
        <Empty className="flex-1">
          <EmptyHeader>
            <EmptyMedia variant="icon">
              <Server />
            </EmptyMedia>
            <EmptyTitle>{t("No team selected")}</EmptyTitle>
            <EmptyDescription>
              {t("Select a team to view its servers.")}
            </EmptyDescription>
          </EmptyHeader>
        </Empty>
      </div>
    );
  }

  if (isLoading || !team) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title={t("Servers")} />
        <div className="flex-1 px-2">
          <p className="text-muted-foreground">{t("Loading...")}</p>
        </div>
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Servers")} />
      <div className="flex-1 overflow-y-auto px-2">
        {/* TODO: Remove demo banner */}
        <div className="mb-4 flex items-center gap-2 rounded-lg border border-blue-200 bg-blue-50 p-3 text-sm text-blue-800 dark:border-blue-800 dark:bg-blue-950 dark:text-blue-200">
          <Info className="size-4 shrink-0" />
          <span>{t("Demo: These servers are randomly generated.")}</span>
        </div>

        {team.servers.length === 0 ? (
          <Empty>
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <Server />
              </EmptyMedia>
              <EmptyTitle>{t("No servers")}</EmptyTitle>
              <EmptyDescription>
                {t("This team has no deployed servers yet.")}
              </EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : (
          <div className="space-y-2">
            {team.servers.map((server) => (
              <div
                key={server.id}
                className="flex items-center justify-between rounded-lg border p-4"
              >
                <div className="flex flex-col gap-1">
                  <span className="font-medium">{server.name}</span>
                  <span className="text-xs text-muted-foreground font-mono">
                    {server.ip}
                  </span>
                </div>
                <Badge variant="outline">{server.provider}</Badge>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
