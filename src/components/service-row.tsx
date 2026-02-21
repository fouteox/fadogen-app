import { useTranslation } from "react-i18next";
import { ArrowDownCircle, ChevronRight } from "lucide-react";
import { GlassIconButton } from "@/components/glass-icon-button";
import { Badge } from "@/components/ui/badge";
import { Progress } from "@/components/ui/progress";
import { useDatastoreOpsStore } from "@/stores/datastore-operations";
import { useModeStatus } from "@/hooks/queries/use-mode";
import { cn } from "@/lib/utils";
import { DEV_MODE, SERVICE_STATUS, type ServiceVersionInfo } from "@/types";

interface ServiceRowProps {
  service: ServiceVersionInfo;
  onUpdate: () => void;
  onClick: () => void;
}

export function ServiceRow({ service, onUpdate, onClick }: ServiceRowProps) {
  const downloadProgress = useDatastoreOpsStore((s) => s.downloadProgress);
  const isOperating = useDatastoreOpsStore((s) => s.operatingServices.has(service.id));
  const modeStatus = useModeStatus();
  const { t } = useTranslation();
  const isDockerMode = modeStatus?.currentMode === DEV_MODE.DOCKER;
  const isInstalling = service.status === SERVICE_STATUS.INSTALLING;
  const isDownloading = downloadProgress?.serviceId === service.id;

  const getStatusLabel = () => {
    if (isInstalling) return t("Installing");
    if (service.status === SERVICE_STATUS.RUNNING) return t("Running");
    if (service.status === SERVICE_STATUS.ERROR) return t("Error");
    return t("Stopped");
  };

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
          variant={service.status === SERVICE_STATUS.RUNNING ? "default" : "secondary"}
          className={cn(
            service.status === SERVICE_STATUS.RUNNING &&
              "bg-green-500/15 text-green-600 dark:text-green-400",
            service.status === SERVICE_STATUS.ERROR && "bg-destructive/15 text-destructive",
            isInstalling && "bg-blue-500/15 text-blue-600 dark:text-blue-400",
          )}
        >
          {getStatusLabel()}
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
