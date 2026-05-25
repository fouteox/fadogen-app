import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Trash2 } from "lucide-react";
import { cn } from "@/lib/utils";
import { Card, CardHeader, CardTitle, CardDescription } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ProvisionServerDialog } from "@/components/servers/provision-server-dialog";
import { getProviderDisplayName } from "@/lib/integrations";
import { useProviders } from "@/hooks/queries/use-integrations";
import { useResolveServerIp } from "@/hooks/queries/use-servers";
import { useCurrentTeam } from "@/hooks/queries/use-teams";
import type { Server } from "@/types";
import { SERVER_STATUS, TEAM_ROLE } from "@/types";

const STATUS_COLORS: Record<string, string> = {
  [SERVER_STATUS.READY]: "bg-success/15 text-success",
  [SERVER_STATUS.CREATED]: "bg-info/15 text-info",
  [SERVER_STATUS.WAITING_FOR_IP]: "bg-warning/15 text-warning",
  [SERVER_STATUS.PROVISIONING]: "bg-warning/15 text-warning",
  [SERVER_STATUS.FAILED]: "bg-destructive/15 text-destructive",
};

interface ServerCardProps {
  server: Server;
  onDelete?: () => void;
}

export function ServerCard({ server, onDelete }: ServerCardProps) {
  const { t } = useTranslation();
  const { data: providers = [] } = useProviders();
  const currentTeam = useCurrentTeam();
  const isAdmin = currentTeam?.role === TEAM_ROLE.ADMIN;
  const [provisionOpen, setProvisionOpen] = useState(false);

  const isWaitingForIp = server.status === SERVER_STATUS.WAITING_FOR_IP;
  const isProvisioning = server.status === SERVER_STATUS.PROVISIONING;

  // Static labels so the i18n extractor can see the keys (a dynamic
  // `t(server.status)` would render the raw status string instead).
  const statusLabels: Record<string, string> = {
    [SERVER_STATUS.READY]: t("Ready"),
    [SERVER_STATUS.CREATED]: t("Created"),
    [SERVER_STATUS.WAITING_FOR_IP]: t("Waiting for IP"),
    [SERVER_STATUS.PROVISIONING]: t("Provisioning"),
    [SERVER_STATUS.FAILED]: t("Failed"),
  };

  // Admins poll the provider for the address of a freshly created server.
  useResolveServerIp(server, isAdmin);

  const providerLabel =
    server.provider === null ? t("Custom SSH") : getProviderDisplayName(providers, server.provider);

  return (
    <Card className="p-4">
      <CardHeader className="flex flex-row items-start justify-between gap-3 p-0">
        <div className="flex flex-col gap-1 min-w-0">
          <CardTitle className="text-sm truncate">{server.name}</CardTitle>
          <CardDescription className="text-xs">
            {providerLabel}
            {server.ip && ` — ${server.ip}`}
          </CardDescription>
        </div>
        {onDelete && (
          <Button
            variant="ghost"
            size="icon"
            className="size-7 shrink-0 text-muted-foreground hover:text-destructive"
            onClick={(e) => {
              e.stopPropagation();
              onDelete();
            }}
          >
            <Trash2 className="size-3.5" />
          </Button>
        )}
      </CardHeader>
      <div className="mt-2 flex flex-wrap gap-1.5">
        <Badge variant="secondary" className={cn("text-[11px]", STATUS_COLORS[server.status])}>
          {statusLabels[server.status] ?? server.status}
        </Badge>
        {server.architecture && (
          <Badge variant="outline" className="text-[11px]">
            {server.architecture}
          </Badge>
        )}
      </div>
      <Button
        variant="outline"
        size="sm"
        className="mt-3 w-full"
        disabled={isWaitingForIp || isProvisioning}
        onClick={() => setProvisionOpen(true)}
      >
        {isWaitingForIp
          ? t("Waiting for IP...")
          : isProvisioning
            ? t("Provisioning...")
            : t("Provision")}
      </Button>
      <ProvisionServerDialog server={server} open={provisionOpen} onOpenChange={setProvisionOpen} />
    </Card>
  );
}
