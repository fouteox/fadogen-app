import { useEffect, useState } from "react";
import { Cloud, CloudOff, RefreshCw } from "lucide-react";
import { useTranslation } from "react-i18next";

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
import { SYNC_STATUS, type SyncStatus } from "@/types";

const statusIcons: Record<SyncStatus, typeof Cloud> = {
  [SYNC_STATUS.LOCAL_ONLY]: CloudOff,
  [SYNC_STATUS.SYNCED]: Cloud,
  [SYNC_STATUS.OUT_OF_SYNC]: RefreshCw,
};

const statusVariants: Record<SyncStatus, "default" | "secondary" | "outline"> = {
  [SYNC_STATUS.LOCAL_ONLY]: "secondary",
  [SYNC_STATUS.SYNCED]: "default",
  [SYNC_STATUS.OUT_OF_SYNC]: "outline",
};

export function SyncStatusCard() {
  const { t } = useTranslation();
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

  const Icon = statusIcons[syncStatus];
  const variant = statusVariants[syncStatus];

  const translationKeys: Record<SyncStatus, { label: string; description: string }> = {
    [SYNC_STATUS.LOCAL_ONLY]: { label: t("Local only"), description: t("Your data is stored on this device. Configure sync to back it up.") },
    [SYNC_STATUS.SYNCED]: { label: t("Synced"), description: t("Your data is synchronized and backed up.") },
    [SYNC_STATUS.OUT_OF_SYNC]: { label: t("Not synced"), description: t("Local changes have not been synchronized yet.") },
  };

  const { label, description } = translationKeys[syncStatus];

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Icon className="size-4" />
          {t("Synchronization")}
        </CardTitle>
        <CardDescription>{description}</CardDescription>
      </CardHeader>
      <CardContent>
        <Badge variant={variant}>{label}</Badge>
      </CardContent>
    </Card>
  );
}
