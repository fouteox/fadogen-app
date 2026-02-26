import { useTranslation } from "react-i18next";
import { ArrowDownCircle, ChevronRight } from "lucide-react";
import { GlassIconButton } from "@/components/glass-icon-button";
import { Badge } from "@/components/ui/badge";
import { Progress } from "@/components/ui/progress";
import { useServiceOpsStore } from "@/stores/service-operations";
import { useModeStatus } from "@/hooks/queries/use-mode";
import { cn } from "@/lib/utils";
import {
  getServiceStatusLabel,
  getServiceStatusBadgeClasses,
  getServiceStatusBadgeVariant,
  isTransientStatus,
} from "@/lib/service-status";
import { DEV_MODE, type ServiceVersionInfo } from "@/types";

interface ServiceRowProps {
  service: ServiceVersionInfo;
  onUpdate: () => void;
  onClick: () => void;
}

export function ServiceRow({ service, onUpdate, onClick }: ServiceRowProps) {
  const downloadProgress = useServiceOpsStore((s) => s.downloadProgress[service.id] ?? null);
  const isOperating = useServiceOpsStore((s) => s.operatingServices.has(service.id));
  const modeStatus = useModeStatus();
  const { t } = useTranslation();
  const isDockerMode = modeStatus?.currentMode === DEV_MODE.DOCKER;
  const isInstalling = isTransientStatus(service.status);
  const isDownloading = downloadProgress !== null;

  return (
    <div
      onClick={onClick}
      className={cn(
        "flex items-center justify-between rounded-lg border p-4 h-14 cursor-pointer hover:bg-muted/50 transition-colors",
        isInstalling && "opacity-80",
      )}
    >
      <div className="flex items-center gap-3">
        <span className="font-mono font-medium">
          {service.displayName} {service.major}
        </span>
        <Badge
          variant={getServiceStatusBadgeVariant(service.status)}
          className={getServiceStatusBadgeClasses(service.status, isInstalling)}
        >
          {getServiceStatusLabel(service.status)}
        </Badge>
        {service.updateAvailable && !isInstalling && (
          <span className="text-xs italic text-muted-foreground">
            ({service.minor} &rarr; {service.latestMinor})
          </span>
        )}
      </div>

      <div className="flex items-center gap-2">
        {isInstalling || isDownloading ? (
          <Progress
            value={isDownloading ? downloadProgress.percentage : 30}
            className={cn(
              "w-32",
              !isDownloading &&
                "**:data-[slot=progress-indicator]:bg-blue-500 **:data-[slot=progress-indicator]:animate-pulse",
            )}
          />
        ) : (
          <>
            {service.updateAvailable && (
              <div onClick={(e) => e.stopPropagation()}>
                <GlassIconButton
                  onClick={onUpdate}
                  disabled={isOperating || isDockerMode}
                  title={t("Update")}
                >
                  <ArrowDownCircle className="size-4 text-warning" />
                </GlassIconButton>
              </div>
            )}
            <ChevronRight className="size-4 text-muted-foreground" />
          </>
        )}
      </div>
    </div>
  );
}
