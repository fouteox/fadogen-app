import { useTranslation } from "react-i18next";
import { Trash2 } from "lucide-react";
import { cn } from "@/lib/utils";
import { Card, CardHeader, CardTitle, CardDescription } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { getProviderDisplayName } from "@/lib/integrations";
import { useProviders } from "@/hooks/queries/use-integrations";
import type { Server } from "@/types";
import { SERVER_STATUS } from "@/types";

const STATUS_COLORS: Record<string, string> = {
  [SERVER_STATUS.READY]: "bg-green-500/15 text-green-600 dark:text-green-400",
  [SERVER_STATUS.CREATED]: "bg-blue-500/15 text-blue-600 dark:text-blue-400",
  [SERVER_STATUS.WAITING_FOR_IP]: "bg-orange-500/15 text-orange-600 dark:text-orange-400",
  [SERVER_STATUS.PROVISIONING]: "bg-orange-500/15 text-orange-600 dark:text-orange-400",
  [SERVER_STATUS.FAILED]: "bg-red-500/15 text-red-600 dark:text-red-400",
};

interface ServerCardProps {
  server: Server;
  onDelete?: () => void;
}

export function ServerCard({ server, onDelete }: ServerCardProps) {
  const { t } = useTranslation();
  const { data: providers = [] } = useProviders();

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
          {t(server.status)}
        </Badge>
        {server.architecture && (
          <Badge variant="outline" className="text-[11px]">
            {server.architecture}
          </Badge>
        )}
      </div>
    </Card>
  );
}
