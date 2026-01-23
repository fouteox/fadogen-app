import { useEffect, useState } from "react";
import { Cloud, CloudOff, RefreshCw } from "lucide-react";

import { Badge } from "@/components/ui/badge";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Skeleton } from "@/components/ui/skeleton";
import { getBlobSyncStatus } from "@/lib/api";
import type { SyncStatus } from "@/types";

const statusConfig: Record<
  SyncStatus,
  {
    label: string;
    description: string;
    icon: typeof Cloud;
    variant: "default" | "secondary" | "outline";
  }
> = {
  local_only: {
    label: "Local uniquement",
    description:
      "Vos données sont stockées sur cet appareil. Configurez la synchronisation pour les sauvegarder.",
    icon: CloudOff,
    variant: "secondary",
  },
  synced: {
    label: "Synchronisé",
    description: "Vos données sont synchronisées et sauvegardées.",
    icon: Cloud,
    variant: "default",
  },
  out_of_sync: {
    label: "Non synchronisé",
    description:
      "Des modifications locales n'ont pas encore été synchronisées.",
    icon: RefreshCw,
    variant: "outline",
  },
};

export function SyncStatusCard() {
  const [syncStatus, setSyncStatus] = useState<SyncStatus | null>(null);
  const [isLoading, setIsLoading] = useState(true);

  useEffect(() => {
    getBlobSyncStatus()
      .then((metadata) => setSyncStatus(metadata.syncStatus))
      .catch(() => setSyncStatus(null))
      .finally(() => setIsLoading(false));
  }, []);

  if (isLoading) {
    return (
      <Card>
        <CardHeader>
          <Skeleton className="h-5 w-32" />
          <Skeleton className="h-4 w-48" />
        </CardHeader>
        <CardContent>
          <Skeleton className="h-6 w-24" />
        </CardContent>
      </Card>
    );
  }

  if (!syncStatus) {
    return null;
  }

  const config = statusConfig[syncStatus];
  const Icon = config.icon;

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Icon className="size-4" />
          Synchronisation
        </CardTitle>
        <CardDescription>{config.description}</CardDescription>
      </CardHeader>
      <CardContent>
        <Badge variant={config.variant}>{config.label}</Badge>
      </CardContent>
    </Card>
  );
}
