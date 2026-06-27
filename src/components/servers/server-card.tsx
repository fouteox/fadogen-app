import { Link } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Trash2 } from "lucide-react";
import { Card, CardHeader, CardTitle, CardDescription } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { ServerStatusBadge } from "@/components/servers/server-status-badge";
import { getProviderDisplayName } from "@/lib/integrations";
import { useProviders } from "@/hooks/queries/use-integrations";
import { useResolveServerIp } from "@/hooks/queries/use-servers";
import { useCurrentTeam } from "@/hooks/queries/use-teams";
import type { Server } from "@/types";
import { TEAM_ROLE } from "@/types";

interface ServerCardProps {
  server: Server;
  onDelete?: () => void;
}

export function ServerCard({ server, onDelete }: ServerCardProps) {
  const { t } = useTranslation();
  const { data: providers = [] } = useProviders();
  const currentTeam = useCurrentTeam();
  const isAdmin = currentTeam?.role === TEAM_ROLE.ADMIN;

  // Admins poll the provider for the address of a freshly created server so the
  // list reflects the IP even before the server's page is opened.
  useResolveServerIp(server, isAdmin);

  const providerLabel =
    server.provider === null ? t("Custom SSH") : getProviderDisplayName(providers, server.provider);

  return (
    <Link to="/servers/$id" params={{ id: server.id }} className="block">
      <Card className="hover:border-primary/50 p-4 transition-colors">
        <CardHeader className="flex flex-row items-start justify-between gap-3 p-0">
          <div className="flex min-w-0 flex-col gap-1">
            <CardTitle className="truncate text-sm">{server.name}</CardTitle>
            <CardDescription className="text-xs">
              {providerLabel}
              {server.ip && ` — ${server.ip}`}
            </CardDescription>
          </div>
          {onDelete && (
            <Button
              variant="ghost"
              size="icon"
              className="text-muted-foreground hover:text-destructive size-7 shrink-0"
              onClick={(e) => {
                e.preventDefault();
                e.stopPropagation();
                onDelete();
              }}
            >
              <Trash2 className="size-3.5" />
            </Button>
          )}
        </CardHeader>
        <div className="mt-2 flex flex-wrap gap-1.5">
          <ServerStatusBadge status={server.status} managedUsername={server.managedUsername} />
        </div>
      </Card>
    </Link>
  );
}
